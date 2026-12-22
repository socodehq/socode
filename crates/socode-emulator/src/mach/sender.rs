//! The helper's side: look the app's name up and send surfaces and frame
//! ticks.

use super::messages::{FrameReadyMsg, SurfaceMsg, MSG_FRAME_READY, MSG_SURFACE};
use super::sys::mach_task_self;
use mach2::bootstrap::{bootstrap_look_up, bootstrap_port};
use mach2::kern_return::KERN_SUCCESS;
use mach2::message::{
    mach_msg, mach_msg_body_t, mach_msg_header_t, mach_msg_port_descriptor_t,
    MACH_MSGH_BITS_COMPLEX, MACH_MSG_SUCCESS, MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND,
    MACH_MSG_TYPE_MOVE_SEND, MACH_SEND_INVALID_DEST, MACH_SEND_MSG, MACH_SEND_TIMED_OUT,
    MACH_SEND_TIMEOUT,
};
use mach2::port::{mach_port_t, MACH_PORT_NULL, MACH_PORT_RIGHT_RECEIVE};
use objc2_io_surface::IOSurfaceRef;
use std::ffi::CString;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Sent,
    /// The app's queue was full; the tick was dropped (frames coalesce).
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The app is gone (its receive right died with it); the helper exits.
    AppGone,
    Failed(String),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::AppGone => f.write_str("the app's rendezvous port is gone"),
            SendError::Failed(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for SendError {}

/// The helper's connection to the app's rendezvous port.
pub struct HelperLink {
    service: mach_port_t,
    /// A receive right of our own: the app holds a send right to it and
    /// learns of our death through a dead-name notification.
    own: mach_port_t,
}

// SAFETY: Mach port names are plain integers valid for the whole task.
unsafe impl Send for HelperLink {}
// SAFETY: mach_msg is thread-safe.
unsafe impl Sync for HelperLink {}

impl HelperLink {
    pub fn look_up(name: &str) -> Result<Self, SendError> {
        let cname = CString::new(name).map_err(|e| SendError::Failed(e.to_string()))?;
        let mut service: mach_port_t = MACH_PORT_NULL;
        // SAFETY: the inherited bootstrap port and a NUL-terminated name.
        let kr = unsafe { bootstrap_look_up(bootstrap_port, cname.as_ptr(), &mut service) };
        if kr != KERN_SUCCESS {
            return Err(SendError::Failed(format!(
                "bootstrap_look_up({name}) failed with {kr:#x}"
            )));
        }
        let mut own: mach_port_t = MACH_PORT_NULL;
        // SAFETY: allocating a receive right in our own task.
        let kr = unsafe {
            mach2::mach_port::mach_port_allocate(
                mach_task_self(),
                MACH_PORT_RIGHT_RECEIVE,
                &mut own,
            )
        };
        if kr != KERN_SUCCESS {
            return Err(SendError::Failed(format!(
                "mach_port_allocate failed with {kr:#x}"
            )));
        }
        Ok(HelperLink { service, own })
    }

    fn check(kr: i32) -> Result<Sent, SendError> {
        match kr {
            MACH_MSG_SUCCESS => Ok(Sent::Sent),
            MACH_SEND_TIMED_OUT => Ok(Sent::Dropped),
            MACH_SEND_INVALID_DEST => Err(SendError::AppGone),
            other => Err(SendError::Failed(format!(
                "mach_msg send failed with {other:#x}"
            ))),
        }
    }

    /// Sends `surface` as a port right. Blocks up to a second when the
    /// app's queue is full: a surface must not be dropped.
    pub fn send_surface(&self, surface: &IOSurfaceRef, generation: u64) -> Result<Sent, SendError> {
        let port = surface.create_mach_port();
        if port == MACH_PORT_NULL {
            return Err(SendError::Failed(
                "IOSurfaceCreateMachPort returned no port".into(),
            ));
        }
        let mut msg = SurfaceMsg {
            header: mach_msg_header_t {
                msgh_bits: MACH_MSGH_BITS_COMPLEX
                    | MACH_MSG_TYPE_COPY_SEND
                    | (MACH_MSG_TYPE_MAKE_SEND << 8),
                msgh_size: std::mem::size_of::<SurfaceMsg>() as u32,
                msgh_remote_port: self.service,
                msgh_local_port: self.own,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: MSG_SURFACE,
            },
            body: mach_msg_body_t {
                msgh_descriptor_count: 1,
            },
            surface: mach_msg_port_descriptor_t::new(port, MACH_MSG_TYPE_MOVE_SEND),
            width: surface.width() as u32,
            height: surface.height() as u32,
            pixel_format: surface.pixel_format(),
            generation,
        };
        // SAFETY: a fully initialized message of the size given.
        let kr = unsafe {
            mach_msg(
                &mut msg.header,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                msg.header.msgh_size,
                0,
                MACH_PORT_NULL,
                1000,
                MACH_PORT_NULL,
            )
        };
        if kr != MACH_MSG_SUCCESS {
            // The moved right was not consumed.
            // SAFETY: our own send right from IOSurfaceCreateMachPort.
            unsafe { mach2::mach_port::mach_port_deallocate(mach_task_self(), port) };
            if kr == MACH_SEND_TIMED_OUT {
                return Err(SendError::Failed(
                    "the app did not take the surface within 1 s".into(),
                ));
            }
        }
        Self::check(kr)
    }

    /// Sends a frame tick without waiting: a full queue drops it.
    pub fn send_frame_ready(&self, generation: u64) -> Result<Sent, SendError> {
        let mut msg = FrameReadyMsg {
            header: mach_msg_header_t {
                msgh_bits: MACH_MSG_TYPE_COPY_SEND,
                msgh_size: std::mem::size_of::<FrameReadyMsg>() as u32,
                msgh_remote_port: self.service,
                msgh_local_port: MACH_PORT_NULL,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: MSG_FRAME_READY,
            },
            generation,
        };
        // SAFETY: a fully initialized message of the size given.
        let kr = unsafe {
            mach_msg(
                &mut msg.header,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                msg.header.msgh_size,
                0,
                MACH_PORT_NULL,
                0,
                MACH_PORT_NULL,
            )
        };
        Self::check(kr)
    }

    /// Destroys our own port, as if this helper had died (tests).
    pub fn destroy_own_port(&mut self) {
        if self.own != MACH_PORT_NULL {
            // SAFETY: our own receive right.
            unsafe { mach2::mach_port::mach_port_destroy(mach_task_self(), self.own) };
            self.own = MACH_PORT_NULL;
        }
    }
}

impl Drop for HelperLink {
    fn drop(&mut self) {
        self.destroy_own_port();
        // SAFETY: our send right from bootstrap_look_up.
        unsafe { mach2::mach_port::mach_port_deallocate(mach_task_self(), self.service) };
    }
}
