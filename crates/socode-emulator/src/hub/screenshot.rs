//! `emulator_screenshot` from the live frame (D9; open question 22).
//!
//! The frame is a `CVPixelBuffer` in BGRA (the iOS framebuffer) or NV12
//! (Android through VideoToolbox, the fake backend). Its pixels are read
//! under a read-only lock and scaled down in Rust with a box filter to the
//! asked long edge (never up), then ImageIO encodes the RGB result as JPEG
//! (quality 80 by default) or PNG. ImageIO, CoreGraphics and CoreFoundation
//! are system frameworks reached through a few `extern "C"` declarations,
//! so nothing is added to the build.
//!
//! NV12 is converted with BT.601 coefficients, full range for '420f' and
//! video range for '420v'; the buffer's colour attachments are not read.

use crate::contract::{Image, PixelBuffer, PIXEL_FORMAT_BGRA};
use crate::error::{EmulatorError, ErrorCode};

/// How the image is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    /// Quality 1..=100.
    Jpeg {
        quality: u8,
    },
    Png,
}

/// RGB pixels as RGBX (4 bytes per pixel, the fourth unused).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgbx {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// `(width, height)` scaled so the long edge is at most `max_long_edge`,
/// keeping the aspect; never larger than the source, never zero.
pub fn scaled_size(width: u32, height: u32, max_long_edge: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= max_long_edge || long == 0 {
        return (width.max(1), height.max(1));
    }
    let scale = f64::from(max_long_edge) / f64::from(long);
    let w = (f64::from(width) * scale).round().max(1.0) as u32;
    let h = (f64::from(height) * scale).round().max(1.0) as u32;
    (w.min(max_long_edge), h.min(max_long_edge))
}

/// Scales `width` x `height` pixels read through `sample` to `out_w` x
/// `out_h` with a box filter (at most 4 x 4 samples per output pixel).
pub fn downscale(
    width: u32,
    height: u32,
    out_w: u32,
    out_h: u32,
    sample: impl Fn(u32, u32) -> [u8; 3],
) -> Rgbx {
    let mut pixels = vec![0u8; out_w as usize * out_h as usize * 4];
    let span = |out: u32, out_len: u32, len: u32| -> (u32, u32) {
        let start = (u64::from(out) * u64::from(len) / u64::from(out_len)) as u32;
        let end = ((u64::from(out) + 1) * u64::from(len) / u64::from(out_len)) as u32;
        (start.min(len - 1), end.max(start + 1).min(len))
    };
    for oy in 0..out_h {
        let (y0, y1) = span(oy, out_h, height);
        let y_step = (y1 - y0).div_ceil(4).max(1);
        for ox in 0..out_w {
            let (x0, x1) = span(ox, out_w, width);
            let x_step = (x1 - x0).div_ceil(4).max(1);
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    let [r, g, b] = sample(x, y);
                    sum[0] += u32::from(r);
                    sum[1] += u32::from(g);
                    sum[2] += u32::from(b);
                    count += 1;
                    x += x_step;
                }
                y += y_step;
            }
            let at = (oy as usize * out_w as usize + ox as usize) * 4;
            for channel in 0..3 {
                pixels[at + channel] = ((sum[channel] + count / 2) / count) as u8;
            }
            pixels[at + 3] = 255;
        }
    }
    Rgbx {
        width: out_w,
        height: out_h,
        pixels,
    }
}

/// One BGRA pixel as RGB.
pub fn bgra_pixel(plane: &[u8], stride: usize, x: u32, y: u32) -> [u8; 3] {
    let at = y as usize * stride + x as usize * 4;
    [plane[at + 2], plane[at + 1], plane[at]]
}

/// One NV12 pixel as RGB (BT.601).
pub fn nv12_pixel(
    y_plane: &[u8],
    y_stride: usize,
    uv_plane: &[u8],
    uv_stride: usize,
    full_range: bool,
    x: u32,
    y: u32,
) -> [u8; 3] {
    let luma = f64::from(y_plane[y as usize * y_stride + x as usize]);
    let at = (y / 2) as usize * uv_stride + (x / 2) as usize * 2;
    let (cb, cr) = (f64::from(uv_plane[at]), f64::from(uv_plane[at + 1]));
    let (luma, cb, cr) = if full_range {
        (luma, cb - 128.0, cr - 128.0)
    } else {
        (
            (luma - 16.0) * 255.0 / 219.0,
            (cb - 128.0) * 255.0 / 224.0,
            (cr - 128.0) * 255.0 / 224.0,
        )
    };
    let r = luma + 1.402 * cr;
    let g = luma - 0.344_136 * cb - 0.714_136 * cr;
    let b = luma + 1.772 * cb;
    [r, g, b].map(|v| v.round().clamp(0.0, 255.0) as u8)
}

fn failed(what: &str) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::NotReady,
        format!("The screenshot could not be made: {what}. Try again in a moment."),
    )
}

/// The frame scaled to `max_long_edge` as RGBX.
#[cfg(target_os = "macos")]
pub fn read_frame(buffer: &PixelBuffer, max_long_edge: u32) -> Result<Rgbx, EmulatorError> {
    use crate::contract::{PIXEL_FORMAT_NV12_FULL, PIXEL_FORMAT_NV12_VIDEO};
    use objc2_core_video::{
        kCVReturnSuccess, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
        CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };

    let cv = buffer.as_cv();
    let (width, height) = (buffer.width(), buffer.height());
    if width == 0 || height == 0 {
        return Err(failed("the frame is empty"));
    }
    let format = buffer.pixel_format();
    if !matches!(
        format,
        PIXEL_FORMAT_BGRA | PIXEL_FORMAT_NV12_FULL | PIXEL_FORMAT_NV12_VIDEO
    ) {
        let fourcc = format.to_be_bytes();
        return Err(EmulatorError::unsupported(format!(
            "Frames in the pixel format '{}' cannot be read.",
            String::from_utf8_lossy(&fourcc)
        )));
    }
    let (out_w, out_h) = scaled_size(width, height, max_long_edge);
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: the buffer is valid; locked read-only and unlocked below.
    if unsafe { CVPixelBufferLockBaseAddress(cv, read_only) } != kCVReturnSuccess {
        return Err(failed("the frame could not be locked"));
    }
    let result = if format == PIXEL_FORMAT_BGRA {
        let base = CVPixelBufferGetBaseAddress(cv) as *const u8;
        let stride = CVPixelBufferGetBytesPerRow(cv);
        if base.is_null() || stride < width as usize * 4 {
            Err(failed("the frame has no pixels"))
        } else {
            // SAFETY: while locked the buffer spans stride x height bytes.
            let plane = unsafe { std::slice::from_raw_parts(base, stride * height as usize) };
            Ok(downscale(width, height, out_w, out_h, |x, y| {
                bgra_pixel(plane, stride, x, y)
            }))
        }
    } else {
        let y_base = CVPixelBufferGetBaseAddressOfPlane(cv, 0) as *const u8;
        let uv_base = CVPixelBufferGetBaseAddressOfPlane(cv, 1) as *const u8;
        let y_stride = CVPixelBufferGetBytesPerRowOfPlane(cv, 0);
        let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(cv, 1);
        if y_base.is_null() || uv_base.is_null() || y_stride < width as usize {
            Err(failed("the frame has no pixels"))
        } else {
            // SAFETY: while locked each plane spans stride x rows bytes.
            let (y_plane, uv_plane) = unsafe {
                (
                    std::slice::from_raw_parts(y_base, y_stride * height as usize),
                    std::slice::from_raw_parts(uv_base, uv_stride * height.div_ceil(2) as usize),
                )
            };
            let full = format == PIXEL_FORMAT_NV12_FULL;
            Ok(downscale(width, height, out_w, out_h, |x, y| {
                nv12_pixel(y_plane, y_stride, uv_plane, uv_stride, full, x, y)
            }))
        }
    };
    // SAFETY: matches the lock above.
    unsafe { CVPixelBufferUnlockBaseAddress(cv, read_only) };
    result
}

/// The frame scaled to `max_long_edge` and encoded.
#[cfg(target_os = "macos")]
pub fn encode_frame(
    buffer: &PixelBuffer,
    max_long_edge: u32,
    format: ImageFormat,
) -> Result<Image, EmulatorError> {
    encode(&read_frame(buffer, max_long_edge)?, format)
}

#[cfg(not(target_os = "macos"))]
pub fn encode_frame(
    buffer: &PixelBuffer,
    _max_long_edge: u32,
    _format: ImageFormat,
) -> Result<Image, EmulatorError> {
    let _ = buffer.width();
    Err(EmulatorError::unsupported("Screenshots need macOS."))
}

#[cfg(not(target_os = "macos"))]
pub fn encode(_image: &Rgbx, _format: ImageFormat) -> Result<Image, EmulatorError> {
    Err(EmulatorError::unsupported("Screenshots need macOS."))
}

#[cfg(target_os = "macos")]
pub use imageio::{decode_size, encode};

#[cfg(target_os = "macos")]
mod imageio {
    use super::{failed, ImageFormat, Rgbx};
    use crate::contract::Image;
    use crate::error::EmulatorError;
    use std::ffi::{c_char, c_void};

    type Ref = *const c_void;

    #[repr(C)]
    struct Opaque {
        _private: [u8; 0],
    }

    const UTF8: u32 = 0x0800_0100;
    const FLOAT64: isize = 6;
    /// `kCGImageAlphaNoneSkipLast`: RGBX.
    const ALPHA_NONE_SKIP_LAST: u32 = 5;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeDictionaryKeyCallBacks: Opaque;
        static kCFTypeDictionaryValueCallBacks: Opaque;
        fn CFRelease(value: Ref);
        fn CFDataCreateMutable(allocator: Ref, capacity: isize) -> Ref;
        fn CFDataCreate(allocator: Ref, bytes: *const u8, length: isize) -> Ref;
        fn CFDataGetLength(data: Ref) -> isize;
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
        fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
        fn CFNumberCreate(allocator: Ref, kind: isize, value: *const c_void) -> Ref;
        fn CFDictionaryCreate(
            allocator: Ref,
            keys: *const Ref,
            values: *const Ref,
            count: isize,
            key_callbacks: *const Opaque,
            value_callbacks: *const Opaque,
        ) -> Ref;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGDataProviderCreateWithData(
            info: *mut c_void,
            data: *const c_void,
            size: usize,
            release: Option<unsafe extern "C" fn(*mut c_void, *const c_void, usize)>,
        ) -> Ref;
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: Ref,
            bitmap_info: u32,
            provider: Ref,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> Ref;
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
    }

    #[link(name = "ImageIO", kind = "framework")]
    extern "C" {
        static kCGImageDestinationLossyCompressionQuality: Ref;
        fn CGImageDestinationCreateWithData(
            data: Ref,
            kind: Ref,
            count: usize,
            options: Ref,
        ) -> Ref;
        fn CGImageDestinationAddImage(destination: Ref, image: Ref, properties: Ref);
        fn CGImageDestinationFinalize(destination: Ref) -> bool;
        fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
        fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    }

    /// Releases a CoreFoundation object when dropped.
    struct Owned(Ref);

    impl Owned {
        fn new(value: Ref, what: &str) -> Result<Owned, EmulatorError> {
            if value.is_null() {
                Err(failed(what))
            } else {
                Ok(Owned(value))
            }
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a +1 reference from a Create call.
            unsafe { CFRelease(self.0) };
        }
    }

    /// Encodes RGBX pixels with ImageIO.
    pub fn encode(image: &Rgbx, format: ImageFormat) -> Result<Image, EmulatorError> {
        let expected = image.width as usize * image.height as usize * 4;
        if image.width == 0 || image.height == 0 || image.pixels.len() != expected {
            return Err(failed("the image has no pixels"));
        }
        let (uti, mime): (&[u8], &'static str) = match format {
            ImageFormat::Jpeg { .. } => (b"public.jpeg\0", "image/jpeg"),
            ImageFormat::Png => (b"public.png\0", "image/png"),
        };
        // SAFETY: plain CoreFoundation, CoreGraphics and ImageIO calls on
        // objects created here; `image.pixels` outlives the CGImage, which
        // is released (with its provider) before this returns.
        unsafe {
            let space = Owned::new(CGColorSpaceCreateDeviceRGB(), "no colour space")?;
            let provider = Owned::new(
                CGDataProviderCreateWithData(
                    std::ptr::null_mut(),
                    image.pixels.as_ptr().cast(),
                    image.pixels.len(),
                    None,
                ),
                "no data provider",
            )?;
            let cg_image = Owned::new(
                CGImageCreate(
                    image.width as usize,
                    image.height as usize,
                    8,
                    32,
                    image.width as usize * 4,
                    space.0,
                    ALPHA_NONE_SKIP_LAST,
                    provider.0,
                    std::ptr::null(),
                    false,
                    0,
                ),
                "no image",
            )?;
            let data = Owned::new(CFDataCreateMutable(std::ptr::null(), 0), "no data")?;
            let kind = Owned::new(
                CFStringCreateWithCString(std::ptr::null(), uti.as_ptr().cast(), UTF8),
                "no type",
            )?;
            let destination = Owned::new(
                CGImageDestinationCreateWithData(data.0, kind.0, 1, std::ptr::null()),
                "no image destination",
            )?;
            let properties = match format {
                ImageFormat::Jpeg { quality } => {
                    let quality = f64::from(quality.clamp(1, 100)) / 100.0;
                    let number = Owned::new(
                        CFNumberCreate(std::ptr::null(), FLOAT64, (&quality as *const f64).cast()),
                        "no number",
                    )?;
                    let keys = [kCGImageDestinationLossyCompressionQuality];
                    let values = [number.0];
                    Some(Owned::new(
                        CFDictionaryCreate(
                            std::ptr::null(),
                            keys.as_ptr(),
                            values.as_ptr(),
                            1,
                            &kCFTypeDictionaryKeyCallBacks,
                            &kCFTypeDictionaryValueCallBacks,
                        ),
                        "no properties",
                    )?)
                }
                ImageFormat::Png => None,
            };
            CGImageDestinationAddImage(
                destination.0,
                cg_image.0,
                properties.as_ref().map_or(std::ptr::null(), |p| p.0),
            );
            if !CGImageDestinationFinalize(destination.0) {
                return Err(failed("ImageIO could not encode it"));
            }
            let length = CFDataGetLength(data.0).max(0) as usize;
            let bytes = CFDataGetBytePtr(data.0);
            if bytes.is_null() || length == 0 {
                return Err(failed("ImageIO wrote nothing"));
            }
            Ok(Image {
                mime,
                bytes: std::slice::from_raw_parts(bytes, length).to_vec(),
                width: image.width,
                height: image.height,
            })
        }
    }

    /// The pixel size of an encoded image, `None` when ImageIO cannot read
    /// it.
    pub fn decode_size(bytes: &[u8]) -> Option<(u32, u32)> {
        // SAFETY: the data is copied by CFDataCreate; every object is
        // released by `Owned`.
        unsafe {
            let data = Owned::new(
                CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize),
                "",
            )
            .ok()?;
            let source =
                Owned::new(CGImageSourceCreateWithData(data.0, std::ptr::null()), "").ok()?;
            let image = Owned::new(
                CGImageSourceCreateImageAtIndex(source.0, 0, std::ptr::null()),
                "",
            )
            .ok()?;
            Some((
                CGImageGetWidth(image.0) as u32,
                CGImageGetHeight(image.0) as u32,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_keep_the_aspect_and_never_grow() {
        assert_eq!(scaled_size(1206, 2622, 1280), (589, 1280));
        assert_eq!(scaled_size(2622, 1206, 1280), (1280, 589));
        assert_eq!(scaled_size(390, 844, 1280), (390, 844));
        assert_eq!(scaled_size(4000, 1, 320), (320, 1));
    }

    #[test]
    fn box_filter_averages() {
        // A 4x2 image, left half black, right half white, down to 2x1.
        let out = downscale(4, 2, 2, 1, |x, _| if x < 2 { [0; 3] } else { [255; 3] });
        assert_eq!(out.pixels, vec![0, 0, 0, 255, 255, 255, 255, 255]);
        // Halves average to grey.
        let grey = downscale(8, 8, 1, 1, |x, _| if x < 4 { [0; 3] } else { [255; 3] });
        assert!((120..=135).contains(&grey.pixels[0]), "{}", grey.pixels[0]);
    }

    #[test]
    fn nv12_and_bgra_pixels() {
        use crate::hub_api::fake::{fill_nv12, rgb_to_ycbcr};
        let (w, h) = (16u32, 32u32);
        let mut y_plane = vec![0u8; 16 * 32];
        let mut uv_plane = vec![0u8; 16 * 16];
        fill_nv12(&mut y_plane, 16, &mut uv_plane, 16, w, h, 30);
        // Bars: white at x 0..2, blue at x 12..14.
        let white = nv12_pixel(&y_plane, 16, &uv_plane, 16, true, 0, 0);
        assert!(white.iter().all(|&v| v >= 250), "{white:?}");
        let blue = nv12_pixel(&y_plane, 16, &uv_plane, 16, true, 12, 0);
        assert!(blue[2] > 240 && blue[0] < 15 && blue[1] < 15, "{blue:?}");
        // Video range: 16 is black, 235 white.
        let black = nv12_pixel(&[16], 1, &[128, 128], 2, false, 0, 0);
        assert_eq!(black, [0, 0, 0]);
        let white = nv12_pixel(&[235], 1, &[128, 128], 2, false, 0, 0);
        assert_eq!(white, [255, 255, 255]);
        assert_eq!(rgb_to_ycbcr([255, 255, 255])[0], 255);
        let bgra = [10u8, 20, 30, 255, 40, 50, 60, 255];
        assert_eq!(bgra_pixel(&bgra, 8, 1, 0), [60, 50, 40]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn frames_encode_as_jpeg_and_png() {
        use crate::hub_api::fake::nv12_test_pattern;
        let buffer = nv12_test_pattern(390, 844, 0).unwrap();
        let jpeg = encode_frame(&buffer, 640, ImageFormat::Jpeg { quality: 80 }).unwrap();
        assert_eq!(jpeg.mime, "image/jpeg");
        assert_eq!((jpeg.width, jpeg.height), (296, 640));
        assert_eq!(&jpeg.bytes[..3], &[0xFF, 0xD8, 0xFF]);
        assert_eq!(decode_size(&jpeg.bytes), Some((296, 640)));
        let png = encode_frame(&buffer, 2048, ImageFormat::Png).unwrap();
        assert_eq!(&png.bytes[..4], b"\x89PNG");
        assert_eq!(decode_size(&png.bytes), Some((390, 844)));
        let pixels = read_frame(&buffer, 2048).unwrap();
        // Below the moving band the first bar is white and the last black.
        let row = 100 * 390 * 4;
        assert!(pixels.pixels[row..row + 3].iter().all(|&v| v >= 250));
        let last = row + 389 * 4;
        assert!(pixels.pixels[last..last + 3].iter().all(|&v| v <= 5));
        assert!(decode_size(b"not an image").is_none());
    }
}
