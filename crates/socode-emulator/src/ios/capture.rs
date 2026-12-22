//! The simulator's framebuffer IOSurface, in the helper (B1).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimNative/FrameCapture.swift`
//! (Apache-2.0, github.com/EvanBacon/serve-sim); modified for SOCode: no
//! copy and no encoder (the surface itself goes to the app over Mach), the
//! screen callbacks have their real block types, a new surface is told
//! apart by `IOSurfaceGetID` and a new frame by `IOSurfaceGetSeed`, the
//! properties callback reports orientation and size, and every private
//! selector is checked before it is called.

use super::frameworks::{self, Loaded};
use super::objc::{self, send, ApiError};
use super::selector::{self, SurfaceSize};
use block2::{ManualBlockEncoding, RcBlock};
use dispatch2::{DispatchQoS, DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

pub const FRAMEBUFFER_PORT: &str = "com.apple.framebuffer.display";

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

// The screen callbacks' block signatures. SimulatorKit's descriptors are
// remote-object proxies that forward blocks across processes, which needs
// the signature in the block (serve-sim's Swift blocks carry one).

/// `void (^)(void)`
struct FrameBlockEncoding;
// SAFETY: the string is the encoding of `void (^)(void)`.
unsafe impl ManualBlockEncoding for FrameBlockEncoding {
    type Arguments = ();
    type Return = ();
    const ENCODING_CSTR: &'static std::ffi::CStr = c"v8@?0";
}

/// `void (^)(IOSurface *, IOSurface *)`
struct SurfacesBlockEncoding;
// SAFETY: two object arguments, no return value.
unsafe impl ManualBlockEncoding for SurfacesBlockEncoding {
    type Arguments = (*mut AnyObject, *mut AnyObject);
    type Return = ();
    const ENCODING_CSTR: &'static std::ffi::CStr = c"v24@?0@8@16";
}

/// `void (^)(id<SimScreenProperties>)`
struct PropertiesBlockEncoding;
// SAFETY: one object argument, no return value.
unsafe impl ManualBlockEncoding for PropertiesBlockEncoding {
    type Arguments = (*mut AnyObject,);
    type Return = ();
    const ENCODING_CSTR: &'static std::ffi::CStr = c"v16@?0@8";
}

/// What a surface is, for logs and `start_capture`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceInfo {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub bytes_per_row: u32,
}

impl SurfaceInfo {
    pub fn of(surface: &IOSurfaceRef) -> Self {
        SurfaceInfo {
            id: surface.id(),
            width: surface.width() as u32,
            height: surface.height() as u32,
            pixel_format: surface.pixel_format(),
            bytes_per_row: surface.bytes_per_row() as u32,
        }
    }
}

impl std::fmt::Display for SurfaceInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "surface {} {}x{} {} {} bytes/row",
            self.id,
            self.width,
            self.height,
            super::helper_ipc::fourcc(self.pixel_format),
            self.bytes_per_row
        )
    }
}

extern "C" {
    fn IOSurfaceCopyAllValues(buffer: &IOSurfaceRef) -> *mut AnyObject;
}

/// Logs a surface's attachments (colour space) and a corner and a centre
/// pixel (BGRA), for open questions 1, 7 and 8.
pub fn log_surface_details(label: &str, surface: &IOSurfaceRef) {
    autoreleasepool(|_| {
        // SAFETY: a valid surface; Copy answers +1 (a CFDictionary, which is
        // an NSDictionary) or null.
        let values = unsafe { objc::retain(IOSurfaceCopyAllValues(surface)) };
        // Balance the +1 Copy gave (retain added one more).
        if let Some(values) = &values {
            // SAFETY: releasing the Copy rule's reference.
            unsafe { objc2::ffi::objc_release(objc::ptr(values)) };
        }
        let text = values
            .as_ref()
            .and_then(|v| {
                let d: *mut AnyObject = send!(
                    objc::ptr(v),
                    c"description",
                    "@@:",
                    fn() -> *mut AnyObject,
                    ()
                )
                .ok()?;
                // SAFETY: an NSString or null.
                (!d.is_null())
                    .then(|| objc::string(unsafe { &*d }))
                    .flatten()
            })
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let (w, h, stride) = (surface.width(), surface.height(), surface.bytes_per_row());
        let lock = objc2_io_surface::IOSurfaceLockOptions::ReadOnly;
        // SAFETY: a read-only lock, released below.
        let locked = unsafe { surface.lock(lock, std::ptr::null_mut()) } == 0;
        let mut pixels = Vec::new();
        if locked && surface.pixel_format() == crate::contract::PIXEL_FORMAT_BGRA {
            let base = surface.base_address().as_ptr().cast::<u8>();
            for (x, y) in [(0, 0), (8, 8), (w / 2, h / 2), (w / 2, 4)] {
                if x < w && y < h {
                    // SAFETY: inside the locked surface's rows.
                    let p = unsafe { std::slice::from_raw_parts(base.add(y * stride + x * 4), 4) };
                    pixels.push(format!("({x},{y})=BGRA{p:?}"));
                }
            }
        }
        if locked {
            // SAFETY: matches the lock above.
            unsafe { surface.unlock(lock, std::ptr::null_mut()) };
        }
        eprintln!(
            "socode-sim-helper: {label} {}; pixels {}; values {}",
            SurfaceInfo::of(surface),
            pixels.join(" "),
            text.chars().take(800).collect::<String>()
        );
    });
}

/// What capture reports, on its dispatch queue.
pub enum CaptureEvent<'a> {
    /// A new surface (first, or the display was rebuilt). Send it as a port.
    Surface {
        surface: &'a IOSurfaceRef,
        generation: u64,
    },
    /// The current surface was redrawn in place.
    Frame { generation: u64 },
    /// The screen's properties changed.
    Properties {
        orientation: Option<u32>,
        pixel_size: Option<CGSize>,
    },
}

/// Receives capture events on the capture queue; must not block long.
pub type Sink = Box<dyn FnMut(&CaptureEvent<'_>) + Send>;

struct Wired {
    descriptor: Retained<AnyObject>,
    uuid: Retained<AnyObject>,
}

struct State {
    io: Retained<AnyObject>,
    expected: Vec<SurfaceSize>,
    wired: Vec<Wired>,
    /// Index into `wired` of the main screen, re-picked when surfaces change.
    chosen: Option<usize>,
    current: Option<(CFRetained<IOSurfaceRef>, SurfaceInfo)>,
    last_seed: u32,
    generation: u64,
    frames: u64,
    wired_at: Instant,
    repick_at: Instant,
    sink: Sink,
    stopped: bool,
    orientation: Option<u32>,
    /// Frame callbacks so far (logged with `SOCODE_SIM_HELPER_TRACE`).
    callbacks: u64,
}

/// `State` holds Objective-C objects; it is only touched under the mutex,
/// on the capture queue or the command thread.
struct Locked(Mutex<State>);
// SAFETY: see above; the objects are thread-safe proxies or immutable.
unsafe impl Send for Locked {}
// SAFETY: see above.
unsafe impl Sync for Locked {}

/// A running capture. Dropping it unregisters the callbacks.
pub struct Capture {
    shared: Arc<Locked>,
    first: Arc<(Mutex<Option<SurfaceInfo>>, Condvar)>,
    queue: DispatchRetained<DispatchQueue>,
    // Kept alive for as long as SimulatorKit may call them.
    _blocks: Vec<Box<dyn std::any::Any>>,
    watchdog: Option<std::thread::JoinHandle<()>>,
}

// SAFETY: the blocks are only dropped with the capture, after the callbacks
// are unregistered; everything else is Send.
unsafe impl Send for Capture {}

/// Why capture could not start.
#[derive(Debug)]
pub enum CaptureError {
    Api(ApiError),
    NotBooted(String),
    FramebufferMissing(String),
}

impl From<ApiError> for CaptureError {
    fn from(error: ApiError) -> Self {
        CaptureError::Api(error)
    }
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CaptureError::Api(error) => {
                write!(f, "a private simulator API is unavailable: {error}")
            }
            CaptureError::NotBooted(state) => {
                write!(f, "the device is not booted (state: {state})")
            }
            CaptureError::FramebufferMissing(why) => write!(f, "no framebuffer display: {why}"),
        }
    }
}

fn obj_ptr(object: &AnyObject) -> *mut AnyObject {
    objc::ptr(object)
}

/// `-[SimDeviceType mainScreenSize]` and the capabilities plist's displays.
pub fn expected_sizes(device: &AnyObject) -> Vec<SurfaceSize> {
    let device_type: *mut AnyObject = match send!(
        obj_ptr(device),
        c"deviceType",
        "@@:",
        fn() -> *mut AnyObject,
        ()
    ) {
        Ok(t) if !t.is_null() => t,
        _ => return Vec::new(),
    };
    // SAFETY: a valid object.
    let device_type = unsafe { &*device_type };
    if let Some(bundle) = frameworks::device_string(device_type, c"bundlePath") {
        let plist = std::path::Path::new(&bundle).join("Contents/Resources/capabilities.plist");
        if let Some(value) = super::plist::read(&plist) {
            let sizes = selector::native_sizes(&value);
            if !sizes.is_empty() {
                return sizes;
            }
        }
    }
    match send!(
        obj_ptr(device_type),
        c"mainScreenSize",
        "{CGSize}@:",
        fn() -> CGSize,
        ()
    ) {
        Ok(size)
            if size.width.is_finite()
                && size.height.is_finite()
                && size.width >= 1.0
                && size.height >= 1.0 =>
        {
            vec![SurfaceSize::new(
                size.width.round() as u32,
                size.height.round() as u32,
            )]
        }
        _ => Vec::new(),
    }
}

/// The framebuffer surface a descriptor shows now, retained.
fn framebuffer_surface(
    descriptor: &AnyObject,
    sel: &'static std::ffi::CStr,
) -> Option<CFRetained<IOSurfaceRef>> {
    let surface: *mut AnyObject =
        send!(obj_ptr(descriptor), sel, "@@:", fn() -> *mut AnyObject, ()).ok()?;
    // SAFETY: an IOSurface object is an IOSurfaceRef (toll-free bridged);
    // retained before the autorelease pool drains.
    NonNull::new(surface.cast::<IOSurfaceRef>()).map(|s| unsafe { CFRetained::retain(s) })
}

fn find_descriptors(io: &AnyObject) -> Result<Vec<Retained<AnyObject>>, CaptureError> {
    send!(obj_ptr(io), c"updateIOPorts", "v@:", fn() -> (), ())?;
    let ports = objc::value_for_key(io, "deviceIOPorts")?
        .ok_or_else(|| CaptureError::FramebufferMissing("the device has no IO ports".into()))?;
    let mut out = Vec::new();
    for port in objc::array(&ports)? {
        if !objc::responds(&port, c"portIdentifier") || !objc::responds(&port, c"descriptor") {
            continue;
        }
        let identifier: *mut AnyObject = send!(
            obj_ptr(&port),
            c"portIdentifier",
            "@@:",
            fn() -> *mut AnyObject,
            ()
        )?;
        // SAFETY: an NSString or null.
        let is_framebuffer = !identifier.is_null()
            && objc::string(unsafe { &*identifier }).as_deref() == Some(FRAMEBUFFER_PORT);
        if !is_framebuffer {
            continue;
        }
        let descriptor: *mut AnyObject = send!(
            obj_ptr(&port),
            c"descriptor",
            "@@:",
            fn() -> *mut AnyObject,
            ()
        )?;
        // SAFETY: a +0 result.
        let Some(descriptor) = (unsafe { objc::retain(descriptor) }) else {
            continue;
        };
        if objc::responds(&descriptor, c"framebufferSurface") {
            out.push(descriptor);
        }
    }
    if out.is_empty() {
        return Err(CaptureError::FramebufferMissing(
            "No framebuffer display descriptor found".into(),
        ));
    }
    Ok(out)
}

fn new_uuid() -> Result<Retained<AnyObject>, ApiError> {
    let class = objc::class(c"NSUUID")?;
    let uuid: *mut AnyObject = send!(class, c"UUID", "@@:", fn() -> *mut AnyObject, ())?;
    // SAFETY: a +0 result.
    unsafe { objc::retain(uuid) }.ok_or_else(|| ApiError::missing("+[NSUUID UUID]"))
}

fn unregister(wired: &[Wired]) {
    for w in wired {
        let _ = send!(
            obj_ptr(&w.descriptor),
            c"unregisterScreenCallbacksWithUUID:",
            "v@:@",
            fn(*mut AnyObject) -> (),
            (obj_ptr(&w.uuid))
        );
    }
}

impl State {
    /// Re-picks the main screen among the descriptors.
    fn pick(&mut self) {
        let sizes: Vec<SurfaceSize> = self
            .wired
            .iter()
            .map(|w| {
                framebuffer_surface(&w.descriptor, c"framebufferSurface")
                    .map(|s| SurfaceSize::new(s.width() as u32, s.height() as u32))
                    .unwrap_or_default()
            })
            .collect();
        let selection = selector::select(&sizes, &self.expected, None);
        if selection.map(|s| s.index) != self.chosen {
            eprintln!(
                "socode-sim-helper: framebuffers {:?}, expected {:?}, main screen {:?}",
                sizes
                    .iter()
                    .map(|s| (s.width, s.height))
                    .collect::<Vec<_>>(),
                self.expected
                    .iter()
                    .map(|s| (s.width, s.height))
                    .collect::<Vec<_>>(),
                selection
            );
        }
        self.chosen = selection.map(|s| s.index);
        self.repick_at = Instant::now();
    }

    /// One framebuffer callback.
    fn on_frame(&mut self, first: &(Mutex<Option<SurfaceInfo>>, Condvar)) {
        if self.stopped {
            return;
        }
        self.callbacks += 1;
        if self.chosen.is_none() || self.repick_at.elapsed() > Duration::from_secs(1) {
            self.pick();
        }
        let Some(index) = self.chosen else {
            return;
        };
        let Some(surface) =
            framebuffer_surface(&self.wired[index].descriptor, c"framebufferSurface")
        else {
            return;
        };
        let info = SurfaceInfo::of(&surface);
        if info.width == 0 || info.height == 0 {
            return;
        }
        let seed = surface.seed();
        let same = self.current.as_ref().is_some_and(|(_, c)| c.id == info.id);
        if same {
            if seed == self.last_seed {
                return;
            }
            self.last_seed = seed;
            self.generation += 1;
            self.frames += 1;
            let generation = self.generation;
            (self.sink)(&CaptureEvent::Frame { generation });
            return;
        }
        log_surface_details("new framebuffer", &surface);
        if self.current.is_none() {
            // Open question 8: what the masked surface is.
            if let Some(masked) =
                framebuffer_surface(&self.wired[index].descriptor, c"maskedFramebufferSurface")
            {
                log_surface_details("masked framebuffer", &masked);
            }
        }
        self.last_seed = seed;
        self.generation += 1;
        self.frames += 1;
        let generation = self.generation;
        (self.sink)(&CaptureEvent::Surface {
            surface: &surface,
            generation,
        });
        self.current = Some((surface, info));
        let (lock, ready) = first;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
        ready.notify_all();
    }

    fn on_properties(&mut self, properties: *mut AnyObject) {
        if properties.is_null() || self.stopped {
            return;
        }
        let orientation: Option<u32> =
            send!(properties, c"uiOrientation", "I@:", fn() -> u32, ()).ok();
        let pixel_size: Option<CGSize> =
            send!(properties, c"pixelSize", "{CGSize}@:", fn() -> CGSize, ()).ok();
        eprintln!("socode-sim-helper: screen properties: orientation {orientation:?}, pixel size {pixel_size:?}");
        if orientation.is_some() {
            self.orientation = orientation;
        }
        (self.sink)(&CaptureEvent::Properties {
            orientation,
            pixel_size,
        });
        self.chosen = None;
    }
}

impl Capture {
    /// Wires the display pipeline of a booted device and starts sending
    /// events to `sink` on a user-interactive serial queue.
    pub fn start(
        _loaded: &Loaded,
        device: &AnyObject,
        sink: Sink,
    ) -> Result<Capture, CaptureError> {
        autoreleasepool(|_| Self::start_inner(device, sink))
    }

    fn start_inner(device: &AnyObject, sink: Sink) -> Result<Capture, CaptureError> {
        let state =
            frameworks::device_string(device, c"stateString").unwrap_or_else(|| "unknown".into());
        if state != "Booted" {
            return Err(CaptureError::NotBooted(state));
        }
        let io: *mut AnyObject = send!(obj_ptr(device), c"io", "@@:", fn() -> *mut AnyObject, ())?;
        // SAFETY: a +0 result.
        let io = unsafe { objc::retain(io) }.ok_or_else(|| {
            CaptureError::FramebufferMissing("the device has no IO client".into())
        })?;
        let expected = expected_sizes(device);
        let attr = DispatchQueueAttr::with_qos_class(
            DispatchQueueAttr::SERIAL,
            DispatchQoS::UserInteractive,
            0,
        );
        let queue = DispatchQueue::new("dev.socode.sim-helper.capture", Some(&attr));
        let shared = Arc::new(Locked(Mutex::new(State {
            io,
            expected,
            wired: Vec::new(),
            chosen: None,
            current: None,
            last_seed: 0,
            generation: 0,
            frames: 0,
            wired_at: Instant::now(),
            repick_at: Instant::now(),
            sink,
            stopped: false,
            orientation: None,
            callbacks: 0,
        })));
        let first = Arc::new((Mutex::new(None), Condvar::new()));
        let mut capture = Capture {
            shared,
            first,
            queue,
            _blocks: Vec::new(),
            watchdog: None,
        };
        capture.wire()?;
        // Until frames flow, re-wire about once a second (serve-sim's
        // self-heal); then keep re-picking once a second.
        let weak = Arc::downgrade(&capture.shared);
        let first = capture.first.clone();
        capture.watchdog = Some(std::thread::spawn(move || watchdog(weak, first)));
        Ok(capture)
    }

    /// Registers the screen callbacks on every framebuffer descriptor.
    /// Registering is what makes SimulatorKit fill `framebufferSurface`.
    fn wire(&mut self) -> Result<(), CaptureError> {
        let descriptors = {
            let state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            find_descriptors(&state.io)?
        };
        let mut wired = Vec::new();
        for descriptor in descriptors {
            let uuid = new_uuid()?;
            let weak: Weak<Locked> = Arc::downgrade(&self.shared);
            let first = self.first.clone();
            let frame_block = RcBlock::with_encoding::<_, _, _, FrameBlockEncoding>(move || {
                if let Some(shared) = weak.upgrade() {
                    autoreleasepool(|_| {
                        shared
                            .0
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .on_frame(&first);
                    });
                }
            });
            let weak: Weak<Locked> = Arc::downgrade(&self.shared);
            let first = self.first.clone();
            let surfaces_block = RcBlock::with_encoding::<_, _, _, SurfacesBlockEncoding>(
                move |a: *mut AnyObject, b: *mut AnyObject| {
                    for (label, s) in [("first", a), ("second", b)] {
                        if let Some(s) = NonNull::new(s.cast::<IOSurfaceRef>()) {
                            // SAFETY: an IOSurface object for the call's duration.
                            let info = SurfaceInfo::of(unsafe { s.as_ref() });
                            eprintln!("socode-sim-helper: surfaces changed, {label}: {info}");
                        } else {
                            eprintln!("socode-sim-helper: surfaces changed, {label}: none");
                        }
                    }
                    if let Some(shared) = weak.upgrade() {
                        autoreleasepool(|_| {
                            let mut state = shared.0.lock().unwrap_or_else(|e| e.into_inner());
                            state.chosen = None;
                            state.on_frame(&first);
                        });
                    }
                },
            );
            let weak: Weak<Locked> = Arc::downgrade(&self.shared);
            let properties_block = RcBlock::with_encoding::<_, _, _, PropertiesBlockEncoding>(
                move |properties: *mut AnyObject| {
                    if let Some(shared) = weak.upgrade() {
                        autoreleasepool(|_| {
                            shared
                                .0
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .on_properties(properties);
                        });
                    }
                },
            );
            let queue_ptr = &*self.queue as *const DispatchQueue as *mut AnyObject;
            send!(
                obj_ptr(&descriptor),
                c"registerScreenCallbacksWithUUID:callbackQueue:frameCallback:surfacesChangedCallback:propertiesChangedCallback:",
                "v@:@@@?@?@?",
                fn(*mut AnyObject, *mut AnyObject, *const c_void, *const c_void, *const c_void) -> (),
                (
                    obj_ptr(&uuid),
                    queue_ptr,
                    RcBlock::as_ptr(&frame_block) as *const c_void,
                    RcBlock::as_ptr(&surfaces_block) as *const c_void,
                    RcBlock::as_ptr(&properties_block) as *const c_void
                )
            )?;
            self._blocks.push(Box::new(frame_block));
            self._blocks.push(Box::new(surfaces_block));
            self._blocks.push(Box::new(properties_block));
            wired.push(Wired { descriptor, uuid });
        }
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        unregister(&state.wired);
        state.wired = wired;
        state.chosen = None;
        state.wired_at = Instant::now();
        // A first look right away, as serve-sim does after wiring.
        let first = self.first.clone();
        state.on_frame(&first);
        Ok(())
    }

    /// Waits for the first surface.
    pub fn wait_first(&self, timeout: Duration) -> Option<SurfaceInfo> {
        let (lock, ready) = &*self.first;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = ready
            .wait_timeout_while(guard, timeout, |info| info.is_none())
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }

    pub fn orientation(&self) -> Option<u32> {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .orientation
    }

    /// The current surface's description.
    pub fn current(&self) -> Option<SurfaceInfo> {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .current
            .as_ref()
            .map(|(_, info)| *info)
    }

    /// Calls `f` with the current surface (to send it again).
    pub fn with_current<R>(&self, f: impl FnOnce(&IOSurfaceRef, u64) -> R) -> Option<R> {
        let state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        state
            .current
            .as_ref()
            .map(|(surface, _)| f(surface, state.generation))
    }
}

fn watchdog(weak: Weak<Locked>, first: Arc<(Mutex<Option<SurfaceInfo>>, Condvar)>) {
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let mut state = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return;
        }
        if std::env::var_os("SOCODE_SIM_HELPER_TRACE").is_some() {
            let seed = state.current.as_ref().map(|(s, _)| s.seed());
            eprintln!(
                "socode-sim-helper: {} callbacks, {} frames, seed {seed:?}",
                state.callbacks, state.frames
            );
        }
        if state.frames == 0 && state.wired_at.elapsed() > Duration::from_secs(1) {
            // Not re-registering here (the blocks live in `Capture`); a
            // fresh look often finds the surface once SimulatorKit wired it.
            state.wired_at = Instant::now();
            state.chosen = None;
            autoreleasepool(|_| state.on_frame(&first));
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        {
            let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            autoreleasepool(|_| unregister(&state.wired));
            state.wired.clear();
        }
        // Let callbacks already queued run (they see `stopped`) before the
        // blocks go.
        self.queue.exec_sync(|| {});
        if let Some(thread) = self.watchdog.take() {
            let _ = thread.join();
        }
    }
}
