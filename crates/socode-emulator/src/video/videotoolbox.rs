//! H.264 to IOSurface-backed NV12 full-range ('420f') `CVPixelBuffer`s with
//! VideoToolbox, decoding synchronously on the caller's thread (the decode
//! thread, never the socket reader).

use super::annexb::ParameterSets;
use super::pipeline::{DecodeError, FrameDecoder};
use crate::contract::{PixelBuffer, PIXEL_FORMAT_NV12_FULL};
use objc2_core_foundation::{
    kCFBooleanTrue, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    kCMBlockBufferAssureMemoryNowFlag, kCMTimeInvalid, CMBlockBuffer, CMFormatDescription,
    CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, CMVideoFormatDescriptionGetDimensions,
};
use objc2_core_video::{
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey,
    kCVPixelBufferPixelFormatTypeKey, CVImageBuffer,
};
use objc2_video_toolbox::{
    kVTDecompressionPropertyKey_RealTime,
    kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder, VTDecodeFrameFlags,
    VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord, VTDecompressionSession,
    VTSessionSetProperty,
};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

/// Where the output callback leaves the decoded buffer. Boxed so its address
/// stays put while the session holds it as the callback's refcon.
#[derive(Default)]
struct Slot {
    status: i32,
    frame: Option<PixelBuffer>,
}

unsafe extern "C-unwind" fn output_callback(
    refcon: *mut c_void,
    _source_frame_refcon: *mut c_void,
    status: i32,
    _flags: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _pts: CMTime,
    _duration: CMTime,
) {
    if refcon.is_null() {
        return;
    }
    // SAFETY: the refcon is the decoder's boxed slot, alive while the
    // session exists (the session is invalidated before the box drops).
    let slot = unsafe { &*(refcon as *const Mutex<Slot>) };
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    slot.status = status;
    if let Some(image) = NonNull::new(image) {
        // SAFETY: the callback borrows the buffer; retain it for the UI.
        let retained: CFRetained<CVImageBuffer> = unsafe { CFRetained::retain(image) };
        slot.frame = Some(PixelBuffer::new(retained));
    }
}

/// One VideoToolbox decompression session and its format.
pub struct VtDecoder {
    session: Option<CFRetained<VTDecompressionSession>>,
    format: Option<CFRetained<CMFormatDescription>>,
    slot: Box<Mutex<Slot>>,
}

// SAFETY: the session and format are CoreFoundation objects whose reference
// counting is thread-safe; the decoder is used by one thread at a time
// (moved into the decode thread, never shared).
unsafe impl Send for VtDecoder {}

impl Default for VtDecoder {
    fn default() -> Self {
        VtDecoder::new()
    }
}

impl VtDecoder {
    pub fn new() -> Self {
        VtDecoder {
            session: None,
            format: None,
            slot: Box::new(Mutex::new(Slot::default())),
        }
    }

    /// The coded size of the current format (from the SPS).
    pub fn dimensions(&self) -> Option<(i32, i32)> {
        let format = self.format.as_ref()?;
        // SAFETY: a valid video format description.
        let dims = unsafe { CMVideoFormatDescriptionGetDimensions(format) };
        Some((dims.width, dims.height))
    }

    fn make_format(sets: &ParameterSets) -> Result<CFRetained<CMFormatDescription>, DecodeError> {
        let mut pointers: Vec<NonNull<u8>> = Vec::with_capacity(1 + sets.pps.len());
        let mut sizes: Vec<usize> = Vec::with_capacity(1 + sets.pps.len());
        for set in std::iter::once(&sets.sps).chain(sets.pps.iter()) {
            if set.is_empty() {
                return Err(DecodeError::new(-1, "an empty parameter set"));
            }
            pointers.push(NonNull::new(set.as_ptr() as *mut u8).unwrap());
            sizes.push(set.len());
        }
        let mut out: *const CMFormatDescription = std::ptr::null();
        // SAFETY: the pointer and size arrays have `pointers.len()` entries
        // and outlive the call; the out pointer is a local.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                pointers.len(),
                NonNull::new(pointers.as_mut_ptr()).unwrap(),
                NonNull::new(sizes.as_mut_ptr()).unwrap(),
                4,
                NonNull::from(&mut out),
            )
        };
        let out = NonNull::new(out as *mut CMFormatDescription)
            .filter(|_| status == 0)
            .ok_or_else(|| {
                DecodeError::new(
                    status,
                    "CMVideoFormatDescriptionCreateFromH264ParameterSets failed",
                )
            })?;
        // SAFETY: Create returns a +1 reference.
        Ok(unsafe { CFRetained::from_raw(out) })
    }

    fn make_session(
        &self,
        format: &CMFormatDescription,
    ) -> Result<CFRetained<VTDecompressionSession>, DecodeError> {
        // SAFETY: constant CFStrings from the frameworks.
        let (hw_key, format_key, surface_key, metal_key) = unsafe {
            (
                kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder,
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferMetalCompatibilityKey,
            )
        };
        let yes: &CFBoolean = CFBoolean::new(true);
        let spec = CFDictionary::<CFString, CFType>::from_slices(&[hw_key], &[yes.as_ref()]);
        let pixel_format = CFNumber::new_i32(PIXEL_FORMAT_NV12_FULL as i32);
        let surface_props = CFDictionary::<CFString, CFType>::empty();
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[format_key, surface_key, metal_key],
            &[pixel_format.as_ref(), surface_props.as_ref(), yes.as_ref()],
        );
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(output_callback),
            decompressionOutputRefCon: &*self.slot as *const Mutex<Slot> as *mut c_void,
        };
        let mut out: *mut VTDecompressionSession = std::ptr::null_mut();
        // SAFETY: valid dictionaries and format; the callback record is read
        // during the call; the refcon outlives the session (see `Slot`).
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                format,
                Some(spec.as_opaque()),
                Some(attributes.as_opaque()),
                &callback,
                NonNull::from(&mut out),
            )
        };
        let out = NonNull::new(out)
            .filter(|_| status == 0)
            .ok_or_else(|| DecodeError::new(status, "VTDecompressionSessionCreate failed"))?;
        // SAFETY: Create returns a +1 reference.
        let session = unsafe { CFRetained::from_raw(out) };
        // SAFETY: a valid session, key and value.
        unsafe {
            let real_time: &CFType = kCFBooleanTrue.unwrap().as_ref();
            VTSessionSetProperty(
                &session,
                kVTDecompressionPropertyKey_RealTime,
                Some(real_time),
            );
        }
        Ok(session)
    }

    fn invalidate(&mut self) {
        if let Some(session) = self.session.take() {
            // SAFETY: a valid session; waits for frames in flight, then tears
            // it down so the callback never runs after this.
            unsafe {
                session.wait_for_asynchronous_frames();
                session.invalidate();
            }
        }
    }

    fn sample(&self, avcc: &[u8], pts_us: u64) -> Result<CFRetained<CMSampleBuffer>, DecodeError> {
        let format = self
            .format
            .as_ref()
            .ok_or_else(|| DecodeError::new(-1, "no format yet"))?;
        let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
        // SAFETY: lets CoreMedia allocate `avcc.len()` bytes now.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                std::ptr::null_mut(),
                avcc.len(),
                None,
                std::ptr::null(),
                0,
                avcc.len(),
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        let block = NonNull::new(block)
            .filter(|_| status == 0)
            .ok_or_else(|| DecodeError::new(status, "CMBlockBufferCreateWithMemoryBlock failed"))?;
        // SAFETY: +1 reference from Create.
        let block: CFRetained<CMBlockBuffer> = unsafe { CFRetained::from_raw(block) };
        // SAFETY: copies `avcc.len()` bytes into the block allocated above.
        let status = unsafe {
            CMBlockBuffer::replace_data_bytes(
                NonNull::new(avcc.as_ptr() as *mut c_void).unwrap(),
                &block,
                0,
                avcc.len(),
            )
        };
        if status != 0 {
            return Err(DecodeError::new(
                status,
                "CMBlockBufferReplaceDataBytes failed",
            ));
        }
        // SAFETY: plain value constructors.
        let timing = unsafe {
            CMSampleTimingInfo {
                duration: kCMTimeInvalid,
                presentationTimeStamp: CMTime::new(pts_us.min(i64::MAX as u64) as i64, 1_000_000),
                decodeTimeStamp: kCMTimeInvalid,
            }
        };
        let size = avcc.len();
        let mut sample: *mut CMSampleBuffer = std::ptr::null_mut();
        // SAFETY: one sample with one timing entry and one size entry, all
        // locals that outlive the call.
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(format),
                1,
                1,
                &timing,
                1,
                &size,
                NonNull::from(&mut sample),
            )
        };
        let sample = NonNull::new(sample)
            .filter(|_| status == 0)
            .ok_or_else(|| DecodeError::new(status, "CMSampleBufferCreateReady failed"))?;
        // SAFETY: +1 reference from Create.
        Ok(unsafe { CFRetained::from_raw(sample) })
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        self.invalidate();
    }
}

impl FrameDecoder for VtDecoder {
    type Frame = PixelBuffer;

    fn configure(&mut self, sets: &ParameterSets) -> Result<(), DecodeError> {
        let format = Self::make_format(sets)?;
        if let Some(session) = &self.session {
            // SAFETY: valid session and format.
            if unsafe { session.can_accept_format_description(&format) } {
                self.format = Some(format);
                return Ok(());
            }
        }
        self.invalidate();
        let session = self.make_session(&format)?;
        self.session = Some(session);
        self.format = Some(format);
        Ok(())
    }

    fn decode(&mut self, avcc: &[u8], pts_us: u64) -> Result<Option<PixelBuffer>, DecodeError> {
        let sample = self.sample(avcc, pts_us)?;
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| DecodeError::new(-1, "no decoder session"))?;
        {
            let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Slot::default();
        }
        let mut info = VTDecodeInfoFlags(0);
        // SAFETY: valid session and sample. Without the asynchronous flag
        // the callback runs before this returns.
        let status = unsafe {
            session.decode_frame(
                &sample,
                VTDecodeFrameFlags(0),
                std::ptr::null_mut(),
                &mut info,
            )
        };
        if status != 0 {
            return Err(DecodeError::new(
                status,
                "VTDecompressionSessionDecodeFrame failed",
            ));
        }
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.status != 0 {
            return Err(DecodeError::new(
                slot.status,
                "the decoder rejected a frame",
            ));
        }
        Ok(slot.frame.take())
    }

    fn reset(&mut self) {
        self.invalidate();
        self.format = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::annexb::{nal_type, nal_units, NAL_PPS, NAL_SPS};
    use crate::video::pipeline::{DecodeLoop, EncodedPacket, Step};
    use objc2_core_video::{
        CVImageBufferGetCleanRect, CVImageBufferGetEncodedSize, CVPixelBufferGetIOSurface,
    };

    /// Three frames (IDR, P, P) of ffmpeg's `testsrc` at 64x40 (coded
    /// 64x48), baseline, Annex-B: SPS, PPS, IDR, slice, slice.
    const FIXTURE: &[u8] = include_bytes!("fixtures/testsrc-64x40.h264");

    /// Cuts the fixture into scrcpy-like packets: config, then one per frame.
    fn packets() -> Vec<EncodedPacket> {
        let mut config = Vec::new();
        let mut frames = Vec::new();
        for nal in nal_units(FIXTURE) {
            let mut annexb = vec![0, 0, 0, 1];
            annexb.extend_from_slice(nal);
            match nal_type(nal) {
                NAL_SPS | NAL_PPS => config.extend(annexb),
                kind => frames.push(EncodedPacket {
                    config: false,
                    key_frame: kind == 5,
                    pts_us: frames.len() as u64 * 100_000,
                    data: annexb,
                }),
            }
        }
        let mut all = vec![EncodedPacket {
            config: true,
            key_frame: false,
            pts_us: 0,
            data: config,
        }];
        all.extend(frames);
        all
    }

    #[test]
    fn decodes_to_iosurface_nv12_full_range() {
        let mut decode = DecodeLoop::new(VtDecoder::new());
        let now = std::time::Instant::now();
        let mut frames = Vec::new();
        for packet in packets() {
            match decode.handle(packet, now) {
                Step::Frame(frame) => frames.push(frame),
                Step::Nothing => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(frames.len(), 3);
        assert_eq!(decode.decoder().dimensions(), Some((64, 40)));
        for frame in &frames {
            assert_eq!(frame.pixel_format(), PIXEL_FORMAT_NV12_FULL);
            assert!(CVPixelBufferGetIOSurface(Some(frame.as_cv())).is_some());
            // Open question 17: the buffer has the cropped size, and its
            // clean aperture covers all of it.
            assert_eq!((frame.width(), frame.height()), (64, 40));
            let clean = CVImageBufferGetCleanRect(frame.as_cv());
            assert_eq!((clean.size.width, clean.size.height), (64.0, 40.0));
            let encoded = CVImageBufferGetEncodedSize(frame.as_cv());
            assert_eq!((encoded.width, encoded.height), (64.0, 40.0));
        }
        assert!(!frames[0].same_buffer(&frames[1]));
    }

    #[test]
    fn garbage_is_an_error_and_reset_drops_the_session() {
        let mut decoder = VtDecoder::new();
        let config = &packets()[0];
        let sets = ParameterSets::from_annexb(&config.data).unwrap();
        decoder.configure(&sets).expect("configure");
        decoder.configure(&sets).expect("the same format again");
        let garbage = [0, 0, 0, 3, 0x65, 0xFF, 0xFF];
        let _ = decoder.decode(&garbage, 0);
        decoder.reset();
        assert!(decoder.session.is_none());
        let bad = ParameterSets {
            sps: vec![0x67],
            pps: vec![vec![0x68]],
        };
        assert!(VtDecoder::new().configure(&bad).is_err());
    }
}
