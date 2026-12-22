//! The app's side: the rendezvous name and the receive thread that feeds a
//! [`FrameSource`].

use super::messages::{
    DeadNameMsg, ReceiveBuffer, SurfaceMsg, MSG_FRAME_READY, MSG_STOP, MSG_SURFACE, RECEIVE_BUFFER,
};
use super::sys::{
    mach_port_request_notification, mach_task_self, trailer_audit_option, MACH_NOTIFY_DEAD_NAME,
};
use crate::contract::{FrameSource, PixelBuffer};
use mach2::bootstrap::{bootstrap_check_in, bootstrap_port};
use mach2::kern_return::KERN_SUCCESS;
use mach2::message::{
    mach_msg, mach_msg_destroy, mach_msg_header_t, MACH_MSG_SUCCESS, MACH_MSG_TYPE_MAKE_SEND,
    MACH_MSG_TYPE_MAKE_SEND_ONCE, MACH_RCV_MSG, MACH_SEND_MSG, MACH_SEND_TIMEOUT,
};
use mach2::port::{mach_port_t, MACH_PORT_DEAD, MACH_PORT_NULL};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{kCVReturnSuccess, CVPixelBuffer, CVPixelBufferCreateWithIOSurface};
use objc2_io_surface::IOSurfaceRef;
use std::ffi::CString;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

/// The app's receive right under a unique bootstrap name. The name lives as
/// long as this right; a crashed app takes it along and the helper's next
/// send fails.
pub struct Rendezvous {
    name: String,
    port: mach_port_t,
}

impl Rendezvous {
    pub fn check_in(name: &str) -> Result<Self, String> {
        let cname = CString::new(name).map_err(|e| e.to_string())?;
        let mut port: mach_port_t = MACH_PORT_NULL;
        // SAFETY: our bootstrap port and a NUL-terminated name.
        let kr = unsafe { bootstrap_check_in(bootstrap_port, cname.as_ptr(), &mut port) };
        if kr != KERN_SUCCESS {
            return Err(format!("bootstrap_check_in({name}) failed with {kr:#x}"));
        }
        Ok(Rendezvous {
            name: name.to_string(),
            port,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Starts the receive thread; messages count only when they come from
    /// `helper_pid` (see [`Receiver::set_helper_pid`]).
    pub fn start(self, helper_pid: i32, frames: FrameSource) -> Receiver {
        let shared = Arc::new(Shared {
            helper_pid: AtomicI32::new(helper_pid),
            stopping: AtomicBool::new(false),
            stats: Stats::default(),
        });
        let port = self.port;
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("socode-sim-frames".into())
            .spawn(move || receive_loop(port, &thread_shared, &frames))
            .expect("spawning the frame receive thread");
        // The thread owns the right now; `Receiver::drop` destroys it after
        // joining.
        std::mem::forget(self);
        Receiver {
            port,
            shared,
            thread: Some(thread),
        }
    }
}

impl Drop for Rendezvous {
    fn drop(&mut self) {
        // SAFETY: our own receive right.
        unsafe {
            mach2::mach_port::mach_port_mod_refs(
                mach_task_self(),
                self.port,
                mach2::port::MACH_PORT_RIGHT_RECEIVE,
                -1,
            )
        };
    }
}

#[derive(Default)]
struct Stats {
    surfaces: AtomicU64,
    ticks: AtomicU64,
    rejected: AtomicU64,
    dead: AtomicU64,
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReceiverStats {
    pub surfaces: u64,
    pub ticks: u64,
    /// Messages from another pid, or malformed.
    pub rejected: u64,
    /// Dead-name notifications.
    pub dead: u64,
}

struct Shared {
    helper_pid: AtomicI32,
    stopping: AtomicBool,
    stats: Stats,
}

/// The running receive thread. Dropping it stops the thread and gives the
/// name up.
pub struct Receiver {
    port: mach_port_t,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Receiver {
    /// The helper is being replaced (a repair): its death no longer marks
    /// the shared frame source disconnected.
    pub fn retire(&self) {
        self.shared.stopping.store(true, Ordering::Release);
    }

    /// A restarted helper has a new pid.
    pub fn set_helper_pid(&self, pid: i32) {
        self.shared.helper_pid.store(pid, Ordering::Release);
    }

    pub fn stats(&self) -> ReceiverStats {
        let s = &self.shared.stats;
        ReceiverStats {
            surfaces: s.surfaces.load(Ordering::Acquire),
            ticks: s.ticks.load(Ordering::Acquire),
            rejected: s.rejected.load(Ordering::Acquire),
            dead: s.dead.load(Ordering::Acquire),
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        // Wake the thread with a message to ourselves.
        let mut stop = mach_msg_header_t {
            msgh_bits: MACH_MSG_TYPE_MAKE_SEND,
            msgh_size: std::mem::size_of::<mach_msg_header_t>() as u32,
            msgh_remote_port: self.port,
            msgh_local_port: MACH_PORT_NULL,
            msgh_voucher_port: MACH_PORT_NULL,
            msgh_id: MSG_STOP,
        };
        // SAFETY: a header-only message to our own receive right.
        let kr = unsafe {
            mach_msg(
                &mut stop,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                stop.msgh_size,
                0,
                MACH_PORT_NULL,
                1000,
                MACH_PORT_NULL,
            )
        };
        if kr == MACH_MSG_SUCCESS {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
        // SAFETY: our own receive right; the thread has stopped using it
        // (or is blocked on it and gets MACH_RCV_PORT_DIED).
        unsafe {
            mach2::mach_port::mach_port_mod_refs(
                mach_task_self(),
                self.port,
                mach2::port::MACH_PORT_RIGHT_RECEIVE,
                -1,
            )
        };
    }
}

/// Wraps a looked-up surface for GPUI. CoreVideo takes the pixel format
/// from the surface.
fn pixel_buffer(surface: &IOSurfaceRef) -> Option<PixelBuffer> {
    let mut out: *mut CVPixelBuffer = std::ptr::null_mut();
    // SAFETY: a valid surface and an out pointer to a local.
    let status =
        unsafe { CVPixelBufferCreateWithIOSurface(None, surface, None, NonNull::from(&mut out)) };
    if status != kCVReturnSuccess {
        eprintln!("socode-emulator: CVPixelBufferCreateWithIOSurface failed with {status}");
        return None;
    }
    // SAFETY: Create answered a +1 buffer.
    NonNull::new(out).map(|out| PixelBuffer::new(unsafe { CFRetained::from_raw(out) }))
}

fn receive_loop(port: mach_port_t, shared: &Shared, frames: &FrameSource) {
    let stats = &shared.stats;
    let own_pid = std::process::id() as i32;
    // The helper's port we watch for death, and the newest generations.
    let mut watched: mach_port_t = MACH_PORT_NULL;
    let mut generation = 0u64;
    let mut surface_generation = 0u64;
    loop {
        let mut buf = ReceiveBuffer::new();
        // SAFETY: a receive into a buffer of the size given.
        let kr = unsafe {
            mach_msg(
                buf.0.as_mut_ptr().cast(),
                MACH_RCV_MSG | trailer_audit_option(),
                0,
                RECEIVE_BUFFER as u32,
                port,
                0,
                MACH_PORT_NULL,
            )
        };
        if kr != MACH_MSG_SUCCESS {
            if !shared.stopping.load(Ordering::Acquire) {
                eprintln!(
                    "socode-emulator: the simulator frame receiver stopped: mach_msg {kr:#x}"
                );
                frames.set_disconnected(true);
            }
            return;
        }
        let header = buf.header();
        let id = header.msgh_id;
        let pid = buf.sender_pid();
        let expected = shared.helper_pid.load(Ordering::Acquire);
        let mut consumed = false;
        match (id, pid) {
            (MSG_STOP, Some(p)) if p == own_pid && shared.stopping.load(Ordering::Acquire) => {
                return
            }
            (MACH_NOTIFY_DEAD_NAME, Some(0)) => {
                if let Some(msg) = buf.read::<DeadNameMsg>() {
                    let name = msg.name;
                    let current = name == watched;
                    // SAFETY: the dead name's reference the notification
                    // carried, plus the one we held.
                    unsafe {
                        mach2::mach_port::mach_port_deallocate(mach_task_self(), name);
                        if current {
                            mach2::mach_port::mach_port_deallocate(mach_task_self(), name);
                            watched = MACH_PORT_NULL;
                        }
                    }
                    // A helper that was already replaced (a restart, a
                    // repair) dying says nothing about the stream.
                    if current && !shared.stopping.load(Ordering::Acquire) {
                        stats.dead.fetch_add(1, Ordering::AcqRel);
                        frames.set_disconnected(true);
                    }
                    consumed = true;
                }
            }
            (MSG_SURFACE, Some(p)) if p == expected && buf.is_complex() => {
                if let Some(msg) = buf.read::<SurfaceMsg>() {
                    if { msg.body.msgh_descriptor_count } == 1 {
                        consumed = true;
                        let surface_port = msg.surface.name;
                        let surface = IOSurfaceRef::lookup_from_mach_port(surface_port);
                        // SAFETY: the moved send right is ours; the lookup
                        // does not consume it.
                        unsafe {
                            mach2::mach_port::mach_port_deallocate(mach_task_self(), surface_port)
                        };
                        let alive = watch_helper(header.msgh_remote_port, port, &mut watched);
                        let msg_generation = msg.generation;
                        match surface.as_deref().and_then(pixel_buffer) {
                            Some(buffer) if msg_generation >= surface_generation => {
                                surface_generation = msg_generation;
                                generation = generation.max(msg_generation);
                                stats.surfaces.fetch_add(1, Ordering::AcqRel);
                                frames.publish(buffer);
                                if !alive {
                                    stats.dead.fetch_add(1, Ordering::AcqRel);
                                    frames.set_disconnected(true);
                                }
                            }
                            Some(_) => {}
                            None => {
                                stats.rejected.fetch_add(1, Ordering::AcqRel);
                                eprintln!(
                                    "socode-emulator: a simulator surface could not be looked up"
                                );
                            }
                        }
                    }
                }
            }
            (MSG_FRAME_READY, Some(p)) if p == expected && !buf.is_complex() => {
                if let Some(msg) = buf.read::<super::messages::FrameReadyMsg>() {
                    consumed = true;
                    let tick = msg.generation;
                    if tick > generation {
                        generation = tick;
                        stats.ticks.fetch_add(1, Ordering::AcqRel);
                        // A tick from the live helper proves the stream is
                        // up. After a repair (backboardd restarted, a fresh
                        // helper, the old one stopped) a dead-name notice for
                        // the fresh helper's port arrived while it kept
                        // running and ticking (seen on Xcode 27.2; cause not
                        // found), which left the tab "Disconnected".
                        if frames.is_disconnected() {
                            frames.set_disconnected(false);
                        }
                        frames.bump();
                    }
                }
            }
            _ => {}
        }
        if !consumed {
            stats.rejected.fetch_add(1, Ordering::AcqRel);
            // Free whatever rights the message carried.
            // SAFETY: a received message in our buffer.
            unsafe { mach_msg_destroy(buf.0.as_mut_ptr().cast()) };
        }
    }
}

/// Asks for a dead-name notification on the helper's port `reply` (a
/// send right the message carried), delivered to `notify`. A message from
/// the same helper only adds a reference, which is dropped; a new helper
/// port replaces the watched one. False when the helper's port died
/// before the message was read (`MACH_PORT_DEAD`, or a dead name).
/// `MACH_PORT_TYPE(MACH_PORT_RIGHT_DEAD_NAME)`.
const MACH_PORT_TYPE_DEAD_NAME: u32 = 1 << 20;

unsafe extern "C" {
    fn mach_port_type(task: mach_port_t, name: mach_port_t, kind: *mut u32) -> i32;
}

fn watch_helper(reply: mach_port_t, notify: mach_port_t, watched: &mut mach_port_t) -> bool {
    if reply == MACH_PORT_DEAD {
        return false;
    }
    if reply == MACH_PORT_NULL {
        return true;
    }
    let task = mach_task_self();
    if reply == *watched {
        // SAFETY: the extra reference this message added.
        unsafe { mach2::mach_port::mach_port_deallocate(task, reply) };
        return true;
    }
    if *watched != MACH_PORT_NULL {
        // SAFETY: the reference we held on the old helper's port.
        unsafe { mach2::mach_port::mach_port_deallocate(task, *watched) };
        *watched = MACH_PORT_NULL;
    }
    // The helper died between sending and our receive (a killed helper's
    // last message): the right is a dead name already, on which XNU
    // refuses a notification with KERN_INVALID_ARGUMENT (0x4), the log P3
    // saw around helper restarts. That is the death itself.
    let mut kind: u32 = 0;
    // SAFETY: a name in our own space and an out pointer to a local.
    let typed = unsafe { mach_port_type(task, reply, &mut kind) };
    if typed == KERN_SUCCESS && kind & MACH_PORT_TYPE_DEAD_NAME != 0 {
        // SAFETY: the dead name's reference the message carried.
        unsafe { mach2::mach_port::mach_port_deallocate(task, reply) };
        return false;
    }
    let mut previous: mach_port_t = MACH_PORT_NULL;
    // SAFETY: a send right we hold; the notification goes to our own
    // receive right as a send-once right.
    let kr = unsafe {
        mach_port_request_notification(
            task,
            reply,
            MACH_NOTIFY_DEAD_NAME,
            0,
            notify,
            MACH_MSG_TYPE_MAKE_SEND_ONCE,
            &mut previous,
        )
    };
    if kr == KERN_SUCCESS {
        *watched = reply;
        true
    } else {
        eprintln!(
            "socode-emulator: the dead-name request for the simulator helper failed with {kr:#x}"
        );
        // SAFETY: our right from the message.
        unsafe { mach2::mach_port::mach_port_deallocate(task, reply) };
        true
    }
}
