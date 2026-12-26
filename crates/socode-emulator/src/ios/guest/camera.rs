//! Camera fixture injection (L1): an app on the simulator sees frames from
//! the Mac as its camera.
//!
//! The injected dylib (`libsocode-sim-camera.dylib`, Objective-C ported
//! from serve-sim's SimCameraInjector, `crates/socode-sim-guest/camera/`)
//! fakes AVFoundation's capture devices, sessions and outputs inside the
//! app and feeds them frames read from a ring of global BGRA IOSurfaces
//! (`camera_shm` has the layout). This module is the host side, after
//! serve-sim 0.1.47's `Sources/SimCameraHelper/main.m`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0; modified for SOCode: Rust, in the calling
//! process instead of a helper with a control socket, and the sources are a
//! still image, a looping video file or a generated test pattern (no Mac
//! webcam).
//!
//! Host API: [`camera_inject`] relaunches an app with the dylib and starts
//! the feed, [`camera_set_source`] swaps the source without a relaunch,
//! [`camera_status`] reports it, [`camera_stop`] ends the feed and
//! relaunches the app without the dylib.

use super::assets;
use super::camera_shm::{
    self, next_slot, Header, SurfaceTable, CONTROL_SIZE, DEFAULT_HEIGHT, DEFAULT_WIDTH, MAGIC,
    MIRROR_AUTO, PIXEL_BGRA, RING, VERSION,
};
use super::frames::{scale_aspect_fill, test_pattern, Frame};
use crate::command;
use crate::error::{EmulatorError, ErrorCode};
use crate::ios::objc::{self, send};
use crate::ios::simctl::{Simctl, LAUNCH_TIMEOUT, OUTPUT_CAP, SHORT_TIMEOUT};
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType};
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The environment the dylib reads (`SimCamFrameSource.m`).
pub const ENV_SHM: &str = "SOCODE_CAMERA_SHM";
pub const ENV_IMAGE: &str = "SOCODE_CAMERA_IMAGE";
pub const ENV_MIRROR: &str = "SOCODE_CAMERA_MIRROR";
/// The generated test pattern's frame rate.
pub const PATTERN_FPS: u32 = 30;

/// What the camera shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "path", rename_all = "snake_case")]
pub enum CameraSource {
    /// A PNG, JPEG, HEIC or anything else ImageIO reads, held still.
    Image(PathBuf),
    /// A movie AVFoundation reads, looped at its own pace.
    Video(PathBuf),
    /// Colour bars with a moving block and the frame number.
    TestPattern,
}

/// A running injection.
#[derive(Clone, Debug, Serialize)]
pub struct CameraStatus {
    pub udid: String,
    pub bundle_id: String,
    pub source: CameraSource,
    pub width: u32,
    pub height: u32,
    /// Frames published so far.
    pub frames: u64,
    /// The shared-memory name the app reads.
    pub shm: String,
    /// The app's process id after the relaunch, when simctl printed it.
    pub pid: Option<u32>,
}

// ---------------------------------------------------------------------------
// IOSurface and shared memory

#[link(name = "IOSurface", kind = "framework")]
extern "C" {
    fn IOSurfaceCreate(properties: *const c_void) -> *mut c_void;
    fn IOSurfaceGetID(surface: *mut c_void) -> u32;
    fn IOSurfaceLock(surface: *mut c_void, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceUnlock(surface: *mut c_void, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceGetBaseAddress(surface: *mut c_void) -> *mut c_void;
    fn IOSurfaceGetBytesPerRow(surface: *mut c_void) -> usize;
    fn IOSurfaceIsInUse(surface: *mut c_void) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFURLCreateFromFileSystemRepresentation(
        alloc: *const c_void,
        path: *const u8,
        len: isize,
        is_dir: u8,
    ) -> *const c_void;
}

/// `kCVPixelFormatType_32BGRA`.
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");

fn helper_failed(message: impl Into<String>) -> EmulatorError {
    EmulatorError::new(ErrorCode::HelperFailed, message)
}

/// The control region and the IOSurface ring the dylib reads.
pub struct Ring {
    name: String,
    map: *mut c_void,
    surfaces: [*mut c_void; RING],
    width: u32,
    height: u32,
    last_written: usize,
    published: u64,
}

// SAFETY: the raw pointers are owned by the ring (an mmap and retained
// IOSurfaces) and used by one thread at a time behind a mutex.
unsafe impl Send for Ring {}

impl Ring {
    /// Creates `name` (replacing a stale one) and four global BGRA
    /// surfaces of `width` x `height`.
    pub fn create(name: &str, width: u32, height: u32) -> Result<Ring, EmulatorError> {
        let cname = std::ffi::CString::new(name).expect("no NUL in a shm name");
        // SAFETY: plain POSIX calls on our own name; the mapping is checked.
        let map = unsafe {
            libc::shm_unlink(cname.as_ptr());
            let fd = libc::shm_open(
                cname.as_ptr(),
                libc::O_CREAT | libc::O_RDWR,
                0o644 as libc::c_uint,
            );
            if fd < 0 {
                return Err(helper_failed(format!(
                    "shm_open({name}) failed: {}.",
                    std::io::Error::last_os_error()
                )));
            }
            if libc::ftruncate(fd, CONTROL_SIZE as libc::off_t) < 0 {
                let err = std::io::Error::last_os_error();
                libc::close(fd);
                libc::shm_unlink(cname.as_ptr());
                return Err(helper_failed(format!("ftruncate({name}) failed: {err}.")));
            }
            let map = libc::mmap(
                std::ptr::null_mut(),
                CONTROL_SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            libc::close(fd);
            if map == libc::MAP_FAILED {
                libc::shm_unlink(cname.as_ptr());
                return Err(helper_failed(format!(
                    "mmap({name}) failed: {}.",
                    std::io::Error::last_os_error()
                )));
            }
            std::ptr::write_bytes(map.cast::<u8>(), 0, CONTROL_SIZE);
            map
        };
        let mut ring = Ring {
            name: name.to_string(),
            map,
            surfaces: [std::ptr::null_mut(); RING],
            width,
            height,
            last_written: 0,
            published: 0,
        };
        let keys = [
            CFString::from_static_str("IOSurfaceWidth"),
            CFString::from_static_str("IOSurfaceHeight"),
            CFString::from_static_str("IOSurfaceBytesPerElement"),
            CFString::from_static_str("IOSurfacePixelFormat"),
            // Global (deprecated, still honoured) so the app in the
            // simulator can look the surface up by id.
            CFString::from_static_str("IOSurfaceIsGlobal"),
        ];
        let numbers = [
            CFNumber::new_i32(width as i32),
            CFNumber::new_i32(height as i32),
            CFNumber::new_i32(4),
            CFNumber::new_i64(BGRA as i64),
        ];
        let mut values: Vec<&CFType> = numbers.iter().map(|n| -> &CFType { n }).collect();
        values.push(CFBoolean::new(true));
        let key_refs: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
        let properties = CFDictionary::<CFString, CFType>::from_slices(&key_refs, &values);
        for slot in ring.surfaces.iter_mut() {
            // SAFETY: a valid CFDictionary of surface properties.
            let surface = unsafe {
                IOSurfaceCreate((&*properties as *const CFDictionary<CFString, CFType>).cast())
            };
            if surface.is_null() {
                return Err(helper_failed("IOSurfaceCreate failed for the camera ring."));
            }
            *slot = surface;
        }
        // SAFETY: the mapping is CONTROL_SIZE bytes, zeroed, page aligned;
        // the dylib only reads after `magic` is set (frame_seq stays 0
        // until the first frame).
        unsafe {
            let table = &mut *ring.table();
            table.surface_count = RING as u32;
            table.latest_index = 0;
            for (i, surface) in ring.surfaces.iter().enumerate() {
                table.ids[i] = IOSurfaceGetID(*surface);
            }
            let header = &mut *ring.header();
            header.version = VERSION;
            header.width = width;
            header.height = height;
            header.pixel_format = PIXEL_BGRA;
            header.bytes_per_row = IOSurfaceGetBytesPerRow(ring.surfaces[0]) as u32;
            header.pixel_byte_size = width as u64 * height as u64 * 4;
            header.mirror_mode = MIRROR_AUTO;
            std::sync::atomic::fence(Ordering::Release);
            header.magic = MAGIC;
        }
        Ok(ring)
    }

    fn header(&self) -> *mut Header {
        self.map.cast()
    }

    fn table(&self) -> *mut SurfaceTable {
        // SAFETY: the table follows the 64-byte header inside the mapping.
        unsafe { self.map.cast::<u8>().add(camera_shm::HEADER_SIZE).cast() }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn published(&self) -> u64 {
        self.published
    }

    /// The global IOSurface ids, for tests.
    pub fn surface_ids(&self) -> [u32; RING] {
        // SAFETY: written once in `create`.
        unsafe { (*self.table()).ids }
    }

    /// Copies `frame` (already `width` x `height`) into a free surface and
    /// publishes it; answers false when every surface is busy (dropped).
    pub fn publish(&mut self, frame: &Frame) -> bool {
        debug_assert_eq!((frame.width, frame.height), (self.width, self.height));
        // SAFETY: the table lives as long as the ring.
        let latest = unsafe { (*self.table()).latest_index } as usize;
        let surfaces = self.surfaces;
        let Some(idx) = next_slot(self.last_written, latest, RING, |i| {
            // SAFETY: a retained surface.
            unsafe { IOSurfaceIsInUse(surfaces[i]) != 0 }
        }) else {
            return false;
        };
        let surface = self.surfaces[idx];
        self.last_written = idx;
        // SAFETY: locked for writing; the surface spans stride x height bytes.
        unsafe {
            if IOSurfaceLock(surface, 0, std::ptr::null_mut()) != 0 {
                return false;
            }
            let dst = IOSurfaceGetBaseAddress(surface).cast::<u8>();
            let dst_stride = IOSurfaceGetBytesPerRow(surface);
            let src_stride = frame.stride();
            for y in 0..self.height as usize {
                std::ptr::copy_nonoverlapping(
                    frame.pixels.as_ptr().add(y * src_stride),
                    dst.add(y * dst_stride),
                    src_stride,
                );
            }
            IOSurfaceUnlock(surface, 0, std::ptr::null_mut());
            (*self.table()).latest_index = idx as u32;
            let header = &mut *self.header();
            header.timestamp_ns = monotonic_ns();
            std::sync::atomic::fence(Ordering::Release);
            self.published += 1;
            header.frame_seq.store(self.published, Ordering::Release);
        }
        true
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: releases what `create` made; the name is ours.
        unsafe {
            for surface in self.surfaces {
                if !surface.is_null() {
                    CFRelease(surface);
                }
            }
            libc::munmap(self.map, CONTROL_SIZE);
            if let Ok(name) = std::ffi::CString::new(self.name.as_str()) {
                libc::shm_unlink(name.as_ptr());
            }
        }
    }
}

fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: fills a local timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

// ---------------------------------------------------------------------------
// Sources

// CoreGraphics objects as `*const c_void`, as `hub::screenshot` declares
// the same functions.
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *const c_void;
    fn CGColorSpaceRelease(space: *const c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        bytes_per_row: usize,
        space: *const c_void,
        info: u32,
    ) -> *const c_void;
    fn CGContextRelease(context: *const c_void);
    fn CGContextDrawImage(context: *const c_void, rect: Rect, image: *const c_void);
    fn CGImageGetWidth(image: *const c_void) -> usize;
    fn CGImageGetHeight(image: *const c_void) -> usize;
    fn CGImageRelease(image: *const c_void);
}

#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    fn CGImageSourceCreateWithURL(url: *const c_void, options: *const c_void) -> *const c_void;
    fn CGImageSourceCreateImageAtIndex(
        source: *const c_void,
        index: usize,
        options: *const c_void,
    ) -> *const c_void;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// `kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little`: BGRA bytes.
const BITMAP_BGRX: u32 = 6 | (2 << 12);

/// The aspect-fill rectangle for an image of `iw` x `ih` in `w` x `h`.
fn fill_rect(iw: f64, ih: f64, w: f64, h: f64) -> Rect {
    let scale = (w / iw).max(h / ih);
    let (dw, dh) = (iw * scale, ih * scale);
    Rect {
        x: (w - dw) / 2.0,
        y: (h - dh) / 2.0,
        w: dw,
        h: dh,
    }
}

/// Decodes `path` with ImageIO and draws it, aspect-filled, into a
/// `width` x `height` frame.
pub fn load_image(path: &Path, width: u32, height: u32) -> Result<Frame, EmulatorError> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let unreadable = || {
        EmulatorError::invalid_argument(format!("Could not read an image from {}.", path.display()))
    };
    if !path.is_file() {
        return Err(unreadable());
    }
    let mut frame = Frame::new(width, height);
    // SAFETY: CoreFoundation/ImageIO/CoreGraphics calls on objects created
    // here, each released; the context draws into `frame`'s buffer, which
    // outlives it.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            0,
        );
        if url.is_null() {
            return Err(unreadable());
        }
        let source = CGImageSourceCreateWithURL(url, std::ptr::null());
        CFRelease(url);
        if source.is_null() {
            return Err(unreadable());
        }
        let image = CGImageSourceCreateImageAtIndex(source, 0, std::ptr::null());
        CFRelease(source);
        if image.is_null() {
            return Err(unreadable());
        }
        let space = CGColorSpaceCreateDeviceRGB();
        let context = CGBitmapContextCreate(
            frame.pixels.as_mut_ptr().cast(),
            width as usize,
            height as usize,
            8,
            frame.stride(),
            space,
            BITMAP_BGRX,
        );
        CGColorSpaceRelease(space);
        if context.is_null() {
            CGImageRelease(image);
            return Err(helper_failed("CGBitmapContextCreate failed."));
        }
        let rect = fill_rect(
            CGImageGetWidth(image) as f64,
            CGImageGetHeight(image) as f64,
            width as f64,
            height as f64,
        );
        CGContextDrawImage(context, rect, image);
        CGContextRelease(context);
        CGImageRelease(image);
    }
    // Skip-first leaves alpha undefined; make it opaque.
    for px in frame.pixels.as_chunks_mut::<4>().0 {
        px[3] = 0xff;
    }
    Ok(frame)
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    fn CMSampleBufferGetImageBuffer(buffer: *mut c_void) -> *mut c_void;
    fn CMSampleBufferGetPresentationTimeStamp(buffer: *mut c_void) -> CMTime;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(buffer: *mut c_void) -> *mut c_void;
    fn CVPixelBufferGetBytesPerRow(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetWidth(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetPixelFormatType(buffer: *mut c_void) -> u32;
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

impl CMTime {
    fn seconds(self) -> Option<f64> {
        // kCMTimeFlags_Valid
        (self.flags & 1 == 1 && self.timescale > 0)
            .then_some(self.value as f64 / self.timescale as f64)
    }
}

/// Reads a movie's video track as BGRA frames with AVAssetReader, from the
/// start again at the end.
struct VideoReader {
    path: PathBuf,
    reader: objc2::rc::Retained<AnyObject>,
    output: objc2::rc::Retained<AnyObject>,
}

// SAFETY: used by the feed thread only, after being made there.
unsafe impl Send for VideoReader {}

fn api(error: objc::ApiError) -> EmulatorError {
    helper_failed(format!("AVFoundation: {error}."))
}

impl VideoReader {
    fn open(path: &Path) -> Result<VideoReader, EmulatorError> {
        static LOADED: OnceLock<bool> = OnceLock::new();
        let loaded = *LOADED.get_or_init(|| {
            // SAFETY: loading a system framework.
            !unsafe {
                libc::dlopen(
                    c"/System/Library/Frameworks/AVFoundation.framework/AVFoundation".as_ptr(),
                    libc::RTLD_NOW,
                )
            }
            .is_null()
        });
        if !loaded {
            return Err(helper_failed("AVFoundation could not be loaded."));
        }
        if !path.is_file() {
            return Err(EmulatorError::invalid_argument(format!(
                "No video file at {}.",
                path.display()
            )));
        }
        let text = path.to_string_lossy();
        let ns_path = objc::ns_string(&text).ok_or_else(|| helper_failed("NSString failed."))?;
        let url: *mut AnyObject = send!(
            objc::class(c"NSURL").map_err(api)?,
            c"fileURLWithPath:",
            "@@:@",
            fn(*mut AnyObject) -> *mut AnyObject,
            (objc::ptr(&ns_path))
        )
        .map_err(api)?;
        let asset: *mut AnyObject = send!(
            objc::class(c"AVURLAsset").map_err(api)?,
            c"URLAssetWithURL:options:",
            "@@:@@",
            fn(*mut AnyObject, *mut AnyObject) -> *mut AnyObject,
            (url, std::ptr::null_mut())
        )
        .map_err(api)?;
        let vide = objc::ns_string("vide").ok_or_else(|| helper_failed("NSString failed."))?;
        let tracks: *mut AnyObject = send!(
            asset,
            c"tracksWithMediaType:",
            "@@:@",
            fn(*mut AnyObject) -> *mut AnyObject,
            (objc::ptr(&vide))
        )
        .map_err(api)?;
        // SAFETY: +0 results kept alive by the autorelease pool / retained.
        let tracks = unsafe { objc::retain(tracks) }
            .ok_or_else(|| EmulatorError::invalid_argument("The file has no video track."))?;
        let track = objc::array(&tracks)
            .map_err(api)?
            .into_iter()
            .next()
            .ok_or_else(|| {
                EmulatorError::invalid_argument(format!(
                    "{} has no video track AVFoundation can read.",
                    path.display()
                ))
            })?;
        let mut error: *mut AnyObject = std::ptr::null_mut();
        let reader: *mut AnyObject = send!(
            objc::class(c"AVAssetReader").map_err(api)?,
            c"assetReaderWithAsset:error:",
            "@@:@^@",
            fn(*mut AnyObject, *mut *mut AnyObject) -> *mut AnyObject,
            (asset, &mut error)
        )
        .map_err(api)?;
        // SAFETY: +0 result.
        let reader = unsafe { objc::retain(reader) }.ok_or_else(|| {
            helper_failed(format!(
                "AVAssetReader failed: {}.",
                objc::error_text(error)
            ))
        })?;
        let key = objc::ns_string("PixelFormatType").ok_or_else(|| helper_failed("NSString"))?;
        let value: *mut AnyObject = send!(
            objc::class(c"NSNumber").map_err(api)?,
            c"numberWithUnsignedInt:",
            "@@:I",
            fn(u32) -> *mut AnyObject,
            (BGRA)
        )
        .map_err(api)?;
        let settings: *mut AnyObject = send!(
            objc::class(c"NSDictionary").map_err(api)?,
            c"dictionaryWithObject:forKey:",
            "@@:@@",
            fn(*mut AnyObject, *mut AnyObject) -> *mut AnyObject,
            (value, objc::ptr(&key))
        )
        .map_err(api)?;
        let output: *mut AnyObject = send!(
            objc::class(c"AVAssetReaderTrackOutput").map_err(api)?,
            c"assetReaderTrackOutputWithTrack:outputSettings:",
            "@@:@@",
            fn(*mut AnyObject, *mut AnyObject) -> *mut AnyObject,
            (objc::ptr(&track), settings)
        )
        .map_err(api)?;
        // SAFETY: +0 result.
        let output = unsafe { objc::retain(output) }
            .ok_or_else(|| helper_failed("AVAssetReaderTrackOutput failed."))?;
        send!(
            objc::ptr(&reader),
            c"addOutput:",
            "v@:@",
            fn(*mut AnyObject) -> (),
            (objc::ptr(&output))
        )
        .map_err(api)?;
        let started: bool =
            send!(objc::ptr(&reader), c"startReading", "B@:", fn() -> bool, ()).map_err(api)?;
        if !started {
            return Err(EmulatorError::invalid_argument(format!(
                "AVFoundation cannot read {}.",
                path.display()
            )));
        }
        Ok(VideoReader {
            path: path.to_path_buf(),
            reader,
            output,
        })
    }

    /// The next frame scaled to `width` x `height` and its presentation
    /// time in seconds; `Ok(None)` at the end of the movie.
    fn next(&mut self, width: u32, height: u32) -> Result<Option<(Frame, f64)>, EmulatorError> {
        objc2::rc::autoreleasepool(|_| {
            let sample: *mut c_void = send!(
                objc::ptr(&self.output),
                c"copyNextSampleBuffer",
                "^v@:",
                fn() -> *mut c_void,
                ()
            )
            .map_err(api)?;
            if sample.is_null() {
                return Ok(None);
            }
            // SAFETY: a +1 sample buffer, released below; its image buffer
            // is locked read-only while copied.
            unsafe {
                let time = CMSampleBufferGetPresentationTimeStamp(sample)
                    .seconds()
                    .unwrap_or(0.0);
                let image = CMSampleBufferGetImageBuffer(sample);
                let mut frame = None;
                if !image.is_null() && CVPixelBufferGetPixelFormatType(image) == BGRA {
                    CVPixelBufferLockBaseAddress(image, 1);
                    let base = CVPixelBufferGetBaseAddress(image).cast::<u8>();
                    let stride = CVPixelBufferGetBytesPerRow(image);
                    let (w, h) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
                    if !base.is_null() {
                        let src = std::slice::from_raw_parts(base, stride * h);
                        frame = Some(scale_aspect_fill(
                            src, w as u32, h as u32, stride, width, height,
                        ));
                    }
                    CVPixelBufferUnlockBaseAddress(image, 1);
                }
                CFRelease(sample);
                match frame {
                    Some(frame) => Ok(Some((frame, time))),
                    None => Err(helper_failed("A video frame was not BGRA.")),
                }
            }
        })
    }

    fn rewind(&mut self) -> Result<(), EmulatorError> {
        let _ = send!(
            objc::ptr(&self.reader),
            c"cancelReading",
            "v@:",
            fn() -> (),
            ()
        );
        *self = VideoReader::open(&self.path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The feed

struct Feed {
    ring: Arc<Mutex<Ring>>,
    source: Arc<Mutex<(CameraSource, u64)>>,
    stop: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    error: Arc<Mutex<Option<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Feed {
    fn start(ring: Ring, source: CameraSource) -> Result<Feed, EmulatorError> {
        // Fail early on a bad file, before the app is relaunched.
        check_source(&source, ring.width, ring.height)?;
        let ring = Arc::new(Mutex::new(ring));
        let source = Arc::new(Mutex::new((source, 0u64)));
        let stop = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicU64::new(0));
        let error = Arc::new(Mutex::new(None));
        let thread = {
            let (ring, source, stop, frames, error) = (
                ring.clone(),
                source.clone(),
                stop.clone(),
                frames.clone(),
                error.clone(),
            );
            std::thread::Builder::new()
                .name("socode-camera-feed".into())
                .spawn(move || run_feed(&ring, &source, &stop, &frames, &error))
                .map_err(|err| helper_failed(format!("Could not start the camera feed: {err}.")))?
        };
        Ok(Feed {
            ring,
            source,
            stop,
            frames,
            error,
            thread: Some(thread),
        })
    }

    fn set_source(&self, source: CameraSource) -> Result<(), EmulatorError> {
        let (width, height) = {
            let ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
            (ring.width, ring.height)
        };
        check_source(&source, width, height)?;
        let mut current = self.source.lock().unwrap_or_else(|e| e.into_inner());
        current.0 = source;
        current.1 += 1;
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Opens an image or video once to report a bad path before anything runs.
fn check_source(source: &CameraSource, width: u32, height: u32) -> Result<(), EmulatorError> {
    match source {
        CameraSource::TestPattern => Ok(()),
        CameraSource::Image(path) => load_image(path, width, height).map(|_| ()),
        CameraSource::Video(path) => VideoReader::open(path).map(|_| ()),
    }
}

fn sleep_until(deadline: Instant, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}

fn run_feed(
    ring: &Mutex<Ring>,
    source: &Mutex<(CameraSource, u64)>,
    stop: &AtomicBool,
    frames: &AtomicU64,
    error: &Mutex<Option<String>>,
) {
    let (width, height) = {
        let ring = ring.lock().unwrap_or_else(|e| e.into_inner());
        (ring.width, ring.height)
    };
    let publish = |frame: &Frame| {
        let mut ring = ring.lock().unwrap_or_else(|e| e.into_inner());
        if ring.publish(frame) {
            frames.store(ring.published(), Ordering::Relaxed);
        }
    };
    let fail = |message: String| {
        *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
    };
    let mut generation = u64::MAX;
    let mut still: Option<Frame> = None;
    let mut video: Option<VideoReader> = None;
    let mut pattern_index = 0u64;
    let mut clock = Instant::now();
    // The movie time that `clock` stands for (its first frame's).
    let mut clock_offset: Option<f64> = None;
    while !stop.load(Ordering::Relaxed) {
        let current = source.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if current.1 != generation {
            generation = current.1;
            still = None;
            video = None;
            clock_offset = None;
            pattern_index = 0;
            match &current.0 {
                CameraSource::Image(path) => match load_image(path, width, height) {
                    Ok(frame) => still = Some(frame),
                    Err(err) => fail(err.message),
                },
                CameraSource::Video(path) => match VideoReader::open(path) {
                    Ok(reader) => video = Some(reader),
                    Err(err) => fail(err.message),
                },
                CameraSource::TestPattern => {}
            }
        }
        match &current.0 {
            CameraSource::TestPattern => {
                if pattern_index == 0 {
                    clock = Instant::now();
                }
                publish(&test_pattern(width, height, pattern_index));
                pattern_index += 1;
                let next =
                    clock + Duration::from_secs_f64(pattern_index as f64 / PATTERN_FPS as f64);
                sleep_until(next, stop);
            }
            CameraSource::Image(_) => {
                // Republished twice a second so a reader that missed it (or
                // an app launched later) still finds a fresh frame.
                if let Some(frame) = &still {
                    publish(frame);
                }
                sleep_until(Instant::now() + Duration::from_millis(500), stop);
            }
            CameraSource::Video(_) => {
                let Some(reader) = video.as_mut() else {
                    sleep_until(Instant::now() + Duration::from_millis(500), stop);
                    continue;
                };
                match reader.next(width, height) {
                    Ok(Some((frame, time))) => {
                        let start = *clock_offset.get_or_insert_with(|| {
                            clock = Instant::now();
                            time
                        });
                        let due = clock + Duration::from_secs_f64((time - start).max(0.0));
                        sleep_until(due, stop);
                        publish(&frame);
                    }
                    Ok(None) => {
                        if let Err(err) = reader.rewind() {
                            fail(err.message);
                            video = None;
                        }
                        clock_offset = None;
                    }
                    Err(err) => {
                        fail(err.message);
                        video = None;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Injection

struct Injection {
    bundle_id: String,
    feed: Feed,
    pid: Option<u32>,
}

fn injections() -> &'static Mutex<HashMap<String, Injection>> {
    static MAP: OnceLock<Mutex<HashMap<String, Injection>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_shm_name() -> String {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    camera_shm::shm_name(std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed))
}

/// `simctl launch` with extra environment for the app
/// (`SIMCTL_CHILD_<name>` reaches the launched process as `<name>`).
fn launch(
    simctl: &Simctl,
    udid: &str,
    bundle_id: &str,
    env: &[(&str, &str)],
) -> Result<Option<u32>, EmulatorError> {
    let mut cmd = std::process::Command::new(&simctl.xcrun);
    cmd.args([
        "simctl",
        "launch",
        "--terminate-running-process",
        udid,
        bundle_id,
    ]);
    for (name, value) in env {
        cmd.env(format!("SIMCTL_CHILD_{name}"), value);
    }
    let output = command::run_command(cmd, LAUNCH_TIMEOUT, OUTPUT_CAP)?;
    if !output.success() {
        return Err(output.failure(&format!("simctl launch {bundle_id}")));
    }
    Ok(crate::ios::simctl::launched_pid(&output.stdout_text()))
}

/// Relaunches `bundle_id` on the booted simulator `udid` with the camera
/// injector and starts feeding it `source` (1280 x 720 BGRA). A second call
/// for the same device replaces the first injection.
pub fn camera_inject(
    simctl: &Simctl,
    udid: &str,
    bundle_id: &str,
    source: CameraSource,
) -> Result<CameraStatus, EmulatorError> {
    if bundle_id.trim().is_empty() {
        return Err(EmulatorError::invalid_argument("bundle_id is empty."));
    }
    let dylib = assets::CAMERA.ensure_installed()?;
    // End an earlier injection on this device first (its app keeps running
    // until the relaunch below replaces it).
    let earlier = injections()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(udid);
    drop(earlier);
    let shm = next_shm_name();
    let ring = Ring::create(&shm, DEFAULT_WIDTH, DEFAULT_HEIGHT)?;
    let feed = Feed::start(ring, source.clone())?;
    // Camera access is granted up front; the fake device needs no prompt,
    // but apps check the authorization status first. Best effort: older
    // runtimes answer an error for some services.
    let _ = simctl.run(
        &["privacy", udid, "grant", "camera", bundle_id],
        SHORT_TIMEOUT,
    );
    let dylib_text = dylib.to_string_lossy().into_owned();
    let pid = launch(
        simctl,
        udid,
        bundle_id,
        &[
            ("DYLD_INSERT_LIBRARIES", dylib_text.as_str()),
            (ENV_SHM, shm.as_str()),
        ],
    )?;
    injections()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(
            udid.to_string(),
            Injection {
                bundle_id: bundle_id.to_string(),
                feed,
                pid,
            },
        );
    camera_status(udid).ok_or_else(|| helper_failed("The camera injection vanished."))
}

/// Swaps what the injected camera shows, without relaunching the app.
pub fn camera_set_source(udid: &str, source: CameraSource) -> Result<(), EmulatorError> {
    let map = injections().lock().unwrap_or_else(|e| e.into_inner());
    let injection = map.get(udid).ok_or_else(|| {
        EmulatorError::new(
            ErrorCode::NotReady,
            "No camera injection runs on this device; call camera_inject first.",
        )
    })?;
    injection.feed.set_source(source)
}

/// The running injection on `udid`, if any.
pub fn camera_status(udid: &str) -> Option<CameraStatus> {
    let map = injections().lock().unwrap_or_else(|e| e.into_inner());
    let injection = map.get(udid)?;
    let ring = injection
        .feed
        .ring
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let status = CameraStatus {
        udid: udid.to_string(),
        bundle_id: injection.bundle_id.clone(),
        source: injection
            .feed
            .source
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone(),
        width: ring.width,
        height: ring.height,
        frames: injection.feed.frames.load(Ordering::Relaxed),
        shm: ring.name().to_string(),
        pid: injection.pid,
    };
    Some(status)
}

/// The feed's last error (a source that stopped working), if any.
pub fn camera_error(udid: &str) -> Option<String> {
    let map = injections().lock().unwrap_or_else(|e| e.into_inner());
    let injection = map.get(udid)?;
    let error = injection
        .feed
        .error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    error
}

/// Stops the feed on `udid`; with `relaunch`, starts the app again without
/// the injector (otherwise it keeps showing the last frame until it quits).
pub fn camera_stop(simctl: &Simctl, udid: &str, relaunch: bool) -> Result<(), EmulatorError> {
    let injection = injections()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(udid);
    let Some(injection) = injection else {
        return Ok(());
    };
    let bundle_id = injection.bundle_id.clone();
    drop(injection);
    if relaunch {
        launch(simctl, udid, &bundle_id, &[])?;
    }
    Ok(())
}

/// Ends every injection without relaunching (the app quitting).
pub fn camera_stop_all() {
    injections()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_rect_centres_and_covers() {
        let r = fill_rect(100.0, 100.0, 200.0, 100.0);
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, -50.0, 200.0, 200.0));
        let r = fill_rect(400.0, 100.0, 200.0, 100.0);
        assert_eq!((r.x, r.y, r.w, r.h), (-100.0, 0.0, 400.0, 100.0));
    }

    #[test]
    fn the_ring_publishes_frames_a_reader_can_find() {
        let name = camera_shm::shm_name(std::process::id(), 900_000 + line!());
        let mut ring = Ring::create(&name, 64, 48).unwrap();
        let ids = ring.surface_ids();
        assert!(ids.iter().all(|id| *id != 0));
        // A second mapping, as the dylib makes it.
        let cname = std::ffi::CString::new(name.as_str()).unwrap();
        // SAFETY: maps the region read-only and reads its fields.
        unsafe {
            let fd = libc::shm_open(cname.as_ptr(), libc::O_RDONLY, 0);
            assert!(fd >= 0);
            let map = libc::mmap(
                std::ptr::null_mut(),
                CONTROL_SIZE,
                libc::PROT_READ,
                libc::MAP_SHARED,
                fd,
                0,
            );
            libc::close(fd);
            assert_ne!(map, libc::MAP_FAILED);
            let header = &*(map as *const Header);
            assert_eq!(header.magic, MAGIC);
            assert_eq!((header.width, header.height), (64, 48));
            assert!(header.bytes_per_row >= 64 * 4);
            assert_eq!(header.frame_seq.load(Ordering::Acquire), 0);
            for i in 0..3 {
                assert!(ring.publish(&test_pattern(64, 48, i)));
            }
            assert_eq!(header.frame_seq.load(Ordering::Acquire), 3);
            let table = &*(map.cast::<u8>().add(64) as *const SurfaceTable);
            assert_eq!(table.surface_count, 4);
            assert_eq!(table.ids, ids);
            // Three frames went to slots 1, 2, 3.
            assert_eq!(table.latest_index, 3);
            // The newest surface holds frame 2's pixels.
            let surface = ring.surfaces[3];
            IOSurfaceLock(surface, 1, std::ptr::null_mut());
            let base = IOSurfaceGetBaseAddress(surface).cast::<u8>();
            let stride = IOSurfaceGetBytesPerRow(surface);
            let mut copy = Frame::new(64, 48);
            for y in 0..48 {
                std::ptr::copy_nonoverlapping(
                    base.add(y * stride),
                    copy.pixels.as_mut_ptr().add(y * 256),
                    256,
                );
            }
            IOSurfaceUnlock(surface, 1, std::ptr::null_mut());
            assert_eq!(super::super::frames::read_pattern_index(&copy), 2);
            libc::munmap(map, CONTROL_SIZE);
        }
        drop(ring);
        // SAFETY: the name is gone after the drop.
        let gone = unsafe { libc::shm_open(cname.as_ptr(), libc::O_RDONLY, 0) };
        assert!(gone < 0);
    }

    /// `SOCODE_CAMERA_TEST_VIDEO=<movie>`: the feed decodes and paces it
    /// on the host, no simulator needed.
    #[test]
    #[ignore = "needs a movie file (SOCODE_CAMERA_TEST_VIDEO)"]
    fn a_video_feeds_the_ring_at_its_pace() {
        let video = std::env::var("SOCODE_CAMERA_TEST_VIDEO").expect("a movie path");
        let mut reader = VideoReader::open(Path::new(&video)).unwrap();
        let started = Instant::now();
        let mut times = Vec::new();
        while let Some((frame, time)) = reader.next(320, 180).unwrap() {
            assert_eq!(frame.pixels.len(), 320 * 180 * 4);
            times.push(time);
        }
        eprintln!(
            "decoded {} frames in {:?}, last at {:?}",
            times.len(),
            started.elapsed(),
            times.last()
        );
        assert!(times.len() > 10);
        assert!(times.windows(2).all(|w| w[1] > w[0]));
        let name = camera_shm::shm_name(std::process::id(), 900_000 + line!());
        let ring = Ring::create(&name, 640, 360).unwrap();
        let feed = Feed::start(ring, CameraSource::Video(video.into())).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let frames = feed.frames.load(Ordering::Relaxed);
        eprintln!("published {frames} frames in 2 s");
        assert!(frames >= 20, "{frames}");
        assert!(feed.error.lock().unwrap().is_none());
    }

    #[test]
    fn a_missing_image_is_an_argument_error() {
        let err = load_image(Path::new("/nonexistent/socode.png"), 64, 48).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }
}
