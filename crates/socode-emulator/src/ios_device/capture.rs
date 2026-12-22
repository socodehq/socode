//! A physical iPhone's or iPad's screen over USB through AVFoundation, the
//! way QuickTime Player mirrors it.
//!
//! macOS hides iOS devices from AVFoundation until a process sets
//! CoreMediaIO's `kCMIOHardwarePropertyAllowScreenCaptureDevices` on the
//! system object. The device then shows up (after a moment, and only while
//! the main run loop runs) as an external muxed `AVCaptureDevice` with the
//! model id "iOS Device". Its `uniqueID` is not the device's UDID on macOS
//! 27 (it is a separate UUID), so [`pick_capture_device`] matches the UDID
//! when it can and otherwise takes the only iOS screen connected. An `AVCaptureSession` with an `AVCaptureVideoDataOutput` asking
//! for BGRA (the screen device offers no '420f'; checked on an iPhone 16 Pro,
//! 1206x2622 at about 36 frames a second) hands every frame to a delegate built with `define_class!`,
//! which publishes the `CVPixelBuffer` straight into the session's
//! [`FrameSource`] (no copy; GPUI's `surface()` draws it).
//!
//! AVFoundation, CoreMediaIO and CoreMedia are opened with `dlopen` and
//! their symbols looked up with `dlsym`, so the crate links nothing new and
//! a missing symbol on another macOS is an error instead of a launch
//! failure. Capture devices need camera access: the first capture asks for
//! it (the bundle's `NSCameraUsageDescription` is the prompt's text).

use super::devicectl::normalized_udid;
use crate::contract::{FrameSource, PixelBuffer, PIXEL_FORMAT_BGRA};
use crate::error::{EmulatorError, ErrorCode};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, NSObject};
use objc2::{define_class, msg_send, AnyThread, ClassType, DefinedClass};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use std::ffi::{c_void, CStr};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const AV_FOUNDATION: &CStr = c"/System/Library/Frameworks/AVFoundation.framework/AVFoundation";
const CORE_MEDIA_IO: &CStr = c"/System/Library/Frameworks/CoreMediaIO.framework/CoreMediaIO";
const CORE_MEDIA: &CStr = c"/System/Library/Frameworks/CoreMedia.framework/CoreMedia";
const CORE_VIDEO: &CStr = c"/System/Library/Frameworks/CoreVideo.framework/CoreVideo";

/// How long a device may take to appear after screen capture devices are
/// allowed (QuickTime shows it after one to three seconds).
pub const APPEAR_TIMEOUT: Duration = Duration::from_secs(6);
/// How long the camera prompt may wait for the user.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(60);
/// How often the watcher checks that the device is still connected.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

fn capture_error(message: impl Into<String>) -> EmulatorError {
    EmulatorError::new(ErrorCode::HelperFailed, message)
}

// ---------------------------------------------------------------------------
// Symbols

/// A framework's symbol, opened once per process.
fn symbol(library: &CStr, name: &CStr) -> Option<NonNull<c_void>> {
    // SAFETY: dlopen and dlsym take NUL-terminated strings; a system
    // framework that is already loaded is only referenced again.
    unsafe {
        let handle = libc::dlopen(library.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
        if handle.is_null() {
            return None;
        }
        NonNull::new(libc::dlsym(handle, name.as_ptr()))
    }
}

/// An exported `NSString *const` (AVMediaTypeMuxed and friends).
fn constant(library: &CStr, name: &CStr) -> Option<&'static AnyObject> {
    let address = symbol(library, name)?;
    // SAFETY: the symbol is a pointer to an immortal NSString constant.
    unsafe { address.cast::<*const AnyObject>().read().as_ref() }
}

fn required_constant(library: &CStr, name: &CStr) -> Result<&'static AnyObject, EmulatorError> {
    constant(library, name).ok_or_else(|| {
        capture_error(format!(
            "This macOS lacks {}, which mirroring a device's screen needs.",
            name.to_string_lossy()
        ))
    })
}

fn class(name: &CStr) -> Result<&'static AnyClass, EmulatorError> {
    // Loading AVFoundation registers its classes.
    let _ = symbol(AV_FOUNDATION, c"AVMediaTypeMuxed");
    AnyClass::get(name).ok_or_else(|| {
        capture_error(format!(
            "This macOS lacks {}, which mirroring a device's screen needs.",
            name.to_string_lossy()
        ))
    })
}

fn rust_string(object: Option<&AnyObject>) -> Option<String> {
    let object = object?;
    // SAFETY: called on NSStrings only; the bytes live as long as the
    // string, which outlives this call.
    let bytes: *const std::ffi::c_char = unsafe { msg_send![object, UTF8String] };
    (!bytes.is_null()).then(|| {
        // SAFETY: UTF8String is NUL-terminated.
        unsafe { CStr::from_ptr(bytes) }
            .to_string_lossy()
            .into_owned()
    })
}

// ---------------------------------------------------------------------------
// CoreMediaIO

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

/// `kCMIOObjectSystemObject`.
const CMIO_SYSTEM_OBJECT: u32 = 1;
/// `kCMIOHardwarePropertyAllowScreenCaptureDevices`.
const CMIO_ALLOW_SCREEN_CAPTURE_DEVICES: u32 = fourcc(b"yes ");
/// `kCMIOObjectPropertyScopeGlobal`.
const CMIO_SCOPE_GLOBAL: u32 = fourcc(b"glob");
/// `kCMIOObjectPropertyElementMain`.
const CMIO_ELEMENT_MAIN: u32 = 0;

type SetPropertyData = unsafe extern "C" fn(
    object: u32,
    address: *const PropertyAddress,
    qualifier_size: u32,
    qualifier: *const c_void,
    data_size: u32,
    data: *const c_void,
) -> i32;

/// Lets AVFoundation see iOS devices connected over USB (once per process).
///
/// The property only takes effect when set on the main thread while its run
/// loop runs (set from another thread, the device never appears), so a call
/// from another thread hands the work to the main queue and returns; the
/// callers then wait for the device to appear.
pub fn allow_screen_capture_devices() -> Result<(), EmulatorError> {
    static QUEUED: OnceLock<()> = OnceLock::new();
    // SAFETY: plain libc query.
    if unsafe { libc::pthread_main_np() } != 0 {
        return set_allow_screen_capture_devices();
    }
    QUEUED.get_or_init(|| {
        DispatchQueue::main().exec_async(|| {
            if let Err(error) = set_allow_screen_capture_devices() {
                eprintln!("socode-emulator: {error}");
            }
        });
    });
    Ok(())
}

fn set_allow_screen_capture_devices() -> Result<(), EmulatorError> {
    static DONE: OnceLock<Result<(), String>> = OnceLock::new();
    DONE.get_or_init(|| {
        let set = symbol(CORE_MEDIA_IO, c"CMIOObjectSetPropertyData")
            .ok_or("CoreMediaIO's CMIOObjectSetPropertyData is missing.")?;
        // SAFETY: the symbol has this C signature (CMIOHardwareObject.h).
        let set: SetPropertyData = unsafe { std::mem::transmute(set.as_ptr()) };
        let address = PropertyAddress {
            selector: CMIO_ALLOW_SCREEN_CAPTURE_DEVICES,
            scope: CMIO_SCOPE_GLOBAL,
            element: CMIO_ELEMENT_MAIN,
        };
        let allow: u32 = 1;
        // SAFETY: a valid address and a 4-byte UInt32 value.
        let status = unsafe {
            set(
                CMIO_SYSTEM_OBJECT,
                &address,
                0,
                std::ptr::null(),
                std::mem::size_of::<u32>() as u32,
                (&allow as *const u32).cast(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(format!(
                "CoreMediaIO refused to show screen capture devices (status {status})."
            ))
        }
    })
    .clone()
    .map_err(capture_error)
}

// ---------------------------------------------------------------------------
// Devices

/// An Objective-C object handed between threads. AVFoundation's capture
/// devices and sessions may be used from any thread (their documentation
/// asks only that `startRunning` stay off the main thread).
struct Shared(Retained<AnyObject>);

// SAFETY: see the type's documentation.
unsafe impl Send for Shared {}
// SAFETY: see the type's documentation.
unsafe impl Sync for Shared {}

/// One capture device AVFoundation offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureDeviceInfo {
    pub unique_id: String,
    pub name: String,
    pub model_id: String,
}

/// The external muxed capture devices: iOS screens, and a few capture
/// cards. Needs [`allow_screen_capture_devices`] first to include iPhones.
fn muxed_devices() -> Result<Vec<Retained<AnyObject>>, EmulatorError> {
    let muxed = required_constant(AV_FOUNDATION, c"AVMediaTypeMuxed")?;
    let external = constant(AV_FOUNDATION, c"AVCaptureDeviceTypeExternal")
        .or_else(|| constant(AV_FOUNDATION, c"AVCaptureDeviceTypeExternalUnknown"));
    let array_class = class(c"NSArray")?;
    let devices: Option<Retained<AnyObject>> =
        match (external, AnyClass::get(c"AVCaptureDeviceDiscoverySession")) {
            (Some(external), Some(discovery)) => {
                // SAFETY: public AVFoundation API with these signatures.
                unsafe {
                    let types: Retained<AnyObject> =
                        msg_send![array_class, arrayWithObject: external];
                    let session: Option<Retained<AnyObject>> = msg_send![
                        discovery,
                        discoverySessionWithDeviceTypes: &*types,
                        mediaType: muxed,
                        position: 0isize
                    ];
                    match session {
                        Some(session) => msg_send![&*session, devices],
                        None => None,
                    }
                }
            }
            _ => {
                let device_class = class(c"AVCaptureDevice")?;
                // SAFETY: the deprecated class method still answers an NSArray.
                unsafe { msg_send![device_class, devicesWithMediaType: muxed] }
            }
        };
    let Some(devices) = devices else {
        return Ok(Vec::new());
    };
    // SAFETY: an NSArray of AVCaptureDevice.
    let count: usize = unsafe { msg_send![&*devices, count] };
    Ok((0..count)
        .filter_map(|i| {
            // SAFETY: `i` is in range.
            unsafe { msg_send![&*devices, objectAtIndex: i] }
        })
        .collect())
}

fn describe(device: &AnyObject) -> CaptureDeviceInfo {
    // SAFETY: AVCaptureDevice properties answering NSStrings.
    unsafe {
        let unique: Option<Retained<AnyObject>> = msg_send![device, uniqueID];
        let name: Option<Retained<AnyObject>> = msg_send![device, localizedName];
        let model: Option<Retained<AnyObject>> = msg_send![device, modelID];
        CaptureDeviceInfo {
            unique_id: rust_string(unique.as_deref()).unwrap_or_default(),
            name: rust_string(name.as_deref()).unwrap_or_default(),
            model_id: rust_string(model.as_deref()).unwrap_or_default(),
        }
    }
}

/// The muxed capture devices AVFoundation offers now (for diagnostics).
pub fn list_capture_devices() -> Result<Vec<CaptureDeviceInfo>, EmulatorError> {
    allow_screen_capture_devices()?;
    autoreleasepool(|_| Ok(muxed_devices()?.iter().map(|d| describe(d)).collect()))
}

/// Which listed device mirrors the device with `udid`: its unique id is
/// the UDID without dashes (any case). Exposed for tests.
pub fn matches_udid(info: &CaptureDeviceInfo, udid: &str) -> bool {
    let wanted = normalized_udid(udid);
    !wanted.is_empty() && normalized_udid(&info.unique_id) == wanted
}

/// The model id AVFoundation gives an iPhone's or iPad's screen.
const IOS_SCREEN_MODEL: &str = "iOS Device";

/// Picks the capture device that mirrors `udid`: one whose unique id is the
/// UDID, else the only iOS screen listed. Several iOS screens without a
/// UDID match are ambiguous and pick nothing. Exposed for tests.
pub fn pick_capture_device(infos: &[CaptureDeviceInfo], udid: &str) -> Option<usize> {
    if let Some(index) = infos.iter().position(|info| matches_udid(info, udid)) {
        return Some(index);
    }
    let mut screens = infos
        .iter()
        .enumerate()
        .filter(|(_, info)| info.model_id == IOS_SCREEN_MODEL);
    match (screens.next(), screens.next()) {
        (Some((index, _)), None) => Some(index),
        _ => None,
    }
}

/// Waits up to `timeout` for the capture device of `udid` to appear.
fn find_device(udid: &str, timeout: Duration) -> Result<Retained<AnyObject>, EmulatorError> {
    allow_screen_capture_devices()?;
    let deadline = Instant::now() + timeout;
    loop {
        let found = autoreleasepool(|_| -> Result<_, EmulatorError> {
            let devices = muxed_devices()?;
            let infos: Vec<CaptureDeviceInfo> = devices.iter().map(|d| describe(d)).collect();
            Ok(pick_capture_device(&infos, udid).map(|index| devices[index].clone()))
        })?;
        if let Some(device) = found {
            return Ok(device);
        }
        if Instant::now() >= deadline {
            return Err(EmulatorError::new(
                ErrorCode::DeviceUnavailable,
                "The device's screen did not appear on this Mac. Unlock it, tap Trust if it asks, \
                 make sure no other app (QuickTime Player, Xcode) is mirroring it, and connect \
                 only one iPhone or iPad by cable.",
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// ---------------------------------------------------------------------------
// Camera access

/// `AVAuthorizationStatus`.
const AUTHORIZED: isize = 3;
const NOT_DETERMINED: isize = 0;

/// Camera access, asking the user once if nobody has decided yet.
fn ensure_camera_access() -> Result<(), EmulatorError> {
    let video = required_constant(AV_FOUNDATION, c"AVMediaTypeVideo")?;
    let device_class = class(c"AVCaptureDevice")?;
    // SAFETY: public class method answering an NSInteger.
    let status: isize = unsafe { msg_send![device_class, authorizationStatusForMediaType: video] };
    if status == AUTHORIZED {
        return Ok(());
    }
    let denied = || {
        EmulatorError::new(
            ErrorCode::DeviceUnavailable,
            "SOCode may not use the camera, which mirroring a device's screen needs: allow it in \
             System Settings → Privacy & Security → Camera.",
        )
    };
    if status != NOT_DETERMINED {
        return Err(denied());
    }
    let answer: Arc<(Mutex<Option<bool>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
    let reply = answer.clone();
    let block = RcBlock::new(move |granted: Bool| {
        let (slot, ready) = &*reply;
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(granted.as_bool());
        ready.notify_all();
    });
    // SAFETY: the handler is a `void (^)(BOOL)` block, called once on an
    // arbitrary queue.
    unsafe {
        let _: () = msg_send![
            device_class,
            requestAccessForMediaType: video,
            completionHandler: &*block
        ];
    }
    let (slot, ready) = &*answer;
    let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    let (guard, _) = ready
        .wait_timeout_while(guard, PERMISSION_TIMEOUT, |granted| granted.is_none())
        .unwrap_or_else(|e| e.into_inner());
    match *guard {
        Some(true) => Ok(()),
        Some(false) => Err(denied()),
        None => Err(EmulatorError::new(
            ErrorCode::Timeout,
            "Nobody answered the camera prompt, which mirroring a device's screen needs.",
        )),
    }
}

// ---------------------------------------------------------------------------
// The frame delegate

type GetImageBuffer = unsafe extern "C" fn(sample: *mut c_void) -> *mut CVPixelBuffer;

fn get_image_buffer() -> Option<GetImageBuffer> {
    static FUNCTION: OnceLock<Option<usize>> = OnceLock::new();
    FUNCTION
        .get_or_init(|| {
            symbol(CORE_MEDIA, c"CMSampleBufferGetImageBuffer").map(|p| p.as_ptr() as usize)
        })
        .map(|address| {
            // SAFETY: CMSampleBufferGetImageBuffer has this C signature.
            unsafe { std::mem::transmute::<usize, GetImageBuffer>(address) }
        })
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has
    // no Drop; the ivar is thread-safe.
    #[unsafe(super(NSObject))]
    #[name = "SOCodeIosDeviceFrameDelegate"]
    #[ivars = FrameSource]
    struct FrameDelegate;

    impl FrameDelegate {
        /// AVCaptureVideoDataOutputSampleBufferDelegate: one frame, on the
        /// output's queue.
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: *mut AnyObject,
            sample: *mut c_void,
            _connection: *mut AnyObject,
        ) {
            let Some(get) = get_image_buffer() else {
                return;
            };
            if sample.is_null() {
                return;
            }
            // SAFETY: a valid CMSampleBufferRef for the call's duration.
            let Some(buffer) = NonNull::new(unsafe { get(sample) }) else {
                return;
            };
            // SAFETY: the image buffer lives while the sample does; the
            // retain keeps it past the call.
            let buffer = unsafe { CFRetained::retain(buffer) };
            self.ivars().publish(PixelBuffer::new(buffer));
        }
    }
);

impl FrameDelegate {
    fn new(frames: FrameSource) -> Retained<Self> {
        let class = Self::class();
        if let Some(protocol) = AnyProtocol::get(c"AVCaptureVideoDataOutputSampleBufferDelegate") {
            // SAFETY: adding a protocol the class implements; repeated
            // calls are no-ops.
            unsafe {
                objc2::ffi::class_addProtocol(class as *const AnyClass as *mut AnyClass, protocol);
            }
        }
        let this = Self::alloc().set_ivars(frames);
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

// ---------------------------------------------------------------------------
// The capture

/// A running mirror of one device's screen; dropping it stops the capture.
pub struct ScreenCapture {
    session: Shared,
    output: Shared,
    _delegate: Shared,
    _queue: DispatchRetained<DispatchQueue>,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    watcher: Option<JoinHandle<()>>,
    /// The capture device's facts.
    pub info: CaptureDeviceInfo,
}

// SAFETY: the Objective-C objects are `Shared`; the queue is thread-safe.
unsafe impl Send for ScreenCapture {}
// SAFETY: as above; no method mutates through `&self`.
unsafe impl Sync for ScreenCapture {}

impl ScreenCapture {
    /// Mirrors the device with `udid` into `frames`. Blocks while the
    /// device appears (up to `appear_timeout`), while the camera prompt
    /// waits for the user, and while the session starts; never call it on
    /// the main thread.
    pub fn start(
        udid: &str,
        frames: FrameSource,
        appear_timeout: Duration,
    ) -> Result<ScreenCapture, EmulatorError> {
        ensure_camera_access()?;
        let device = find_device(udid, appear_timeout)?;
        autoreleasepool(|_| Self::start_with(Shared(device), frames))
    }

    fn start_with(device: Shared, frames: FrameSource) -> Result<ScreenCapture, EmulatorError> {
        let info = describe(&device.0);
        let input_class = class(c"AVCaptureDeviceInput")?;
        let session_class = class(c"AVCaptureSession")?;
        let output_class = class(c"AVCaptureVideoDataOutput")?;
        let dictionary_class = class(c"NSDictionary")?;
        let number_class = class(c"NSNumber")?;
        let format_key =
            constant(CORE_VIDEO, c"kCVPixelBufferPixelFormatTypeKey").ok_or_else(|| {
                capture_error("CoreVideo's kCVPixelBufferPixelFormatTypeKey is missing.")
            })?;

        // SAFETY: public AVFoundation API; every `can…` check runs before
        // the call that would throw.
        unsafe {
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let input: Option<Retained<AnyObject>> = msg_send![
                input_class,
                deviceInputWithDevice: &*device.0,
                error: &mut error
            ];
            let Some(input) = input else {
                let reason = if error.is_null() {
                    None
                } else {
                    let text: Option<Retained<AnyObject>> =
                        msg_send![&*error, localizedDescription];
                    rust_string(text.as_deref())
                };
                return Err(capture_error(format!(
                    "The device's screen could not be opened{}",
                    reason
                        .map(|r| format!(": {r}"))
                        .unwrap_or_else(|| ".".into())
                )));
            };
            let session: Retained<AnyObject> = msg_send![session_class, new];
            let can: Bool = msg_send![&*session, canAddInput: &*input];
            if !can.as_bool() {
                return Err(capture_error(
                    "The device's screen is in use by another app (QuickTime Player or Xcode?).",
                ));
            }
            let _: () = msg_send![&*session, addInput: &*input];

            let output: Retained<AnyObject> = msg_send![output_class, new];
            let format: Retained<AnyObject> =
                msg_send![number_class, numberWithUnsignedInt: PIXEL_FORMAT_BGRA];
            let settings: Retained<AnyObject> = msg_send![
                dictionary_class,
                dictionaryWithObject: &*format,
                forKey: format_key
            ];
            let _: () = msg_send![&*output, setVideoSettings: &*settings];
            let _: () = msg_send![&*output, setAlwaysDiscardsLateVideoFrames: Bool::YES];
            let queue = DispatchQueue::new("dev.socode.ios-device.frames", None);
            let delegate = FrameDelegate::new(frames.clone());
            let queue_object = &*queue as *const DispatchQueue as *mut AnyObject;
            let _: () = msg_send![
                &*output,
                setSampleBufferDelegate: &*delegate,
                queue: queue_object
            ];
            let can: Bool = msg_send![&*session, canAddOutput: &*output];
            if !can.as_bool() {
                return Err(capture_error(
                    "The device's screen cannot be read as video frames.",
                ));
            }
            let _: () = msg_send![&*session, addOutput: &*output];
            let _: () = msg_send![&*session, startRunning];
            let running: Bool = msg_send![&*session, isRunning];
            if !running.as_bool() {
                return Err(capture_error("The device's screen capture did not start."));
            }

            let stop = Arc::new(AtomicBool::new(false));
            let alive = Arc::new(AtomicBool::new(true));
            let session = Shared(session);
            let watcher = {
                let stop = stop.clone();
                let alive = alive.clone();
                let watched = Shared(device.0.clone());
                let running = Shared(session.0.clone());
                std::thread::Builder::new()
                    .name("socode-ios-device-watch".into())
                    .spawn(move || watch(watched, running, frames, stop, alive))
                    .ok()
            };
            let delegate: Retained<AnyObject> = Retained::cast_unchecked(delegate);
            Ok(ScreenCapture {
                session,
                output: Shared(output),
                _delegate: Shared(delegate),
                _queue: queue,
                stop,
                alive,
                watcher,
                info,
            })
        }
    }

    /// Whether the device is still connected and the session runs.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

/// Marks the frames disconnected once the cable is pulled or the session
/// stops, and connected again if it comes back.
fn watch(
    device: Shared,
    session: Shared,
    frames: FrameSource,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
) {
    while !stop.load(Ordering::Acquire) {
        let ok = autoreleasepool(|_| {
            // SAFETY: BOOL properties of AVCaptureDevice and AVCaptureSession.
            unsafe {
                let connected: Bool = msg_send![&*device.0, isConnected];
                let running: Bool = msg_send![&*session.0, isRunning];
                connected.as_bool() && running.as_bool()
            }
        });
        if alive.swap(ok, Ordering::AcqRel) != ok {
            frames.set_disconnected(!ok);
        }
        std::thread::sleep(WATCH_INTERVAL);
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        autoreleasepool(|_| {
            // SAFETY: stopping a session and clearing the delegate are
            // allowed from any thread.
            unsafe {
                let _: () = msg_send![&*self.session.0, stopRunning];
                let nil: *mut AnyObject = std::ptr::null_mut();
                let _: () = msg_send![&*self.output.0, setSampleBufferDelegate: nil, queue: nil];
            }
        });
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}
