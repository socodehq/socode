//! The Mac's default output through CoreAudio's default output unit, with
//! plain `extern "C"` declarations (AudioToolbox; no C build step and no
//! binding crate). The unit converts our 48 kHz interleaved 16-bit PCM to
//! the device's format; its render callback pulls from the jitter buffer.

use super::PlayerShared;
use std::ffi::c_void;
use std::sync::Arc;

type OsStatus = i32;
type AudioComponent = *mut c_void;
type AudioUnit = *mut c_void;

#[repr(C)]
struct AudioComponentDescription {
    component_type: u32,
    component_sub_type: u32,
    component_manufacturer: u32,
    component_flags: u32,
    component_flags_mask: u32,
}

#[repr(C)]
struct AudioStreamBasicDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    number_channels: u32,
    data_byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    number_buffers: u32,
    buffers: [AudioBuffer; 1],
}

type RenderCallback = unsafe extern "C" fn(
    refcon: *mut c_void,
    action_flags: *mut u32,
    time_stamp: *const c_void,
    bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OsStatus;

#[repr(C)]
struct RenderCallbackStruct {
    input_proc: RenderCallback,
    input_proc_ref_con: *mut c_void,
}

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioComponentFindNext(
        component: AudioComponent,
        description: *const AudioComponentDescription,
    ) -> AudioComponent;
    fn AudioComponentInstanceNew(component: AudioComponent, out: *mut AudioUnit) -> OsStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OsStatus;
    fn AudioUnitSetProperty(
        unit: AudioUnit,
        id: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> OsStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OsStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OsStatus;
    fn AudioOutputUnitStart(unit: AudioUnit) -> OsStatus;
    fn AudioOutputUnitStop(unit: AudioUnit) -> OsStatus;
}

const fn four_cc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const UNIT_TYPE_OUTPUT: u32 = four_cc(b"auou");
const UNIT_SUB_TYPE_DEFAULT_OUTPUT: u32 = four_cc(b"def ");
const MANUFACTURER_APPLE: u32 = four_cc(b"appl");
const FORMAT_LINEAR_PCM: u32 = four_cc(b"lpcm");
const FORMAT_FLAG_SIGNED_INTEGER: u32 = 1 << 2;
const FORMAT_FLAG_PACKED: u32 = 1 << 3;
const PROPERTY_STREAM_FORMAT: u32 = 8;
const PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
const SCOPE_INPUT: u32 = 1;
/// `kAudioUnitRenderAction_OutputIsSilence`.
const RENDER_OUTPUT_IS_SILENCE: u32 = 1 << 4;

/// A started default output unit; stopped and disposed on drop.
pub struct Output {
    unit: AudioUnit,
    /// The callback's reference, released after the unit is gone.
    refcon: *const PlayerShared,
}

// SAFETY: the unit is only started, stopped and disposed through `&mut`
// or drop; CoreAudio's calls are thread-safe for those.
unsafe impl Send for Output {}
unsafe impl Sync for Output {}

fn check(status: OsStatus, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (OSStatus {status})"))
    }
}

impl Output {
    /// Opens and starts the default output for `channels` × 16-bit PCM at
    /// `sample_rate`.
    pub fn start(
        shared: &Arc<PlayerShared>,
        sample_rate: u32,
        channels: u16,
    ) -> Result<Self, String> {
        let description = AudioComponentDescription {
            component_type: UNIT_TYPE_OUTPUT,
            component_sub_type: UNIT_SUB_TYPE_DEFAULT_OUTPUT,
            component_manufacturer: MANUFACTURER_APPLE,
            component_flags: 0,
            component_flags_mask: 0,
        };
        // SAFETY: plain CoreAudio calls with valid pointers; the unit is
        // disposed on every error path, and `refcon` stays alive (one Arc
        // count) until after the unit is disposed.
        unsafe {
            let component = AudioComponentFindNext(std::ptr::null_mut(), &description);
            if component.is_null() {
                return Err("No default audio output was found".into());
            }
            let mut unit: AudioUnit = std::ptr::null_mut();
            check(
                AudioComponentInstanceNew(component, &mut unit),
                "Opening the audio output",
            )?;
            let refcon = Arc::into_raw(shared.clone());
            let output = Output { unit, refcon };
            let format = AudioStreamBasicDescription {
                sample_rate: sample_rate as f64,
                format_id: FORMAT_LINEAR_PCM,
                format_flags: FORMAT_FLAG_SIGNED_INTEGER | FORMAT_FLAG_PACKED,
                bytes_per_packet: 2 * channels as u32,
                frames_per_packet: 1,
                bytes_per_frame: 2 * channels as u32,
                channels_per_frame: channels as u32,
                bits_per_channel: 16,
                reserved: 0,
            };
            check(
                AudioUnitSetProperty(
                    unit,
                    PROPERTY_STREAM_FORMAT,
                    SCOPE_INPUT,
                    0,
                    (&format as *const AudioStreamBasicDescription).cast(),
                    std::mem::size_of::<AudioStreamBasicDescription>() as u32,
                ),
                "Setting the audio format",
            )?;
            let callback = RenderCallbackStruct {
                input_proc: render,
                input_proc_ref_con: refcon as *mut c_void,
            };
            check(
                AudioUnitSetProperty(
                    unit,
                    PROPERTY_SET_RENDER_CALLBACK,
                    SCOPE_INPUT,
                    0,
                    (&callback as *const RenderCallbackStruct).cast(),
                    std::mem::size_of::<RenderCallbackStruct>() as u32,
                ),
                "Setting the audio callback",
            )?;
            check(AudioUnitInitialize(unit), "Initializing the audio output")?;
            check(AudioOutputUnitStart(unit), "Starting the audio output")?;
            Ok(output)
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: our unit; after dispose the callback no longer runs, so
        // the reference it used can be released.
        unsafe {
            AudioOutputUnitStop(self.unit);
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
            drop(Arc::from_raw(self.refcon));
        }
    }
}

/// The real-time callback: never blocks; a contended buffer plays silence.
unsafe extern "C" fn render(
    refcon: *mut c_void,
    action_flags: *mut u32,
    _time_stamp: *const c_void,
    _bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OsStatus {
    // SAFETY: `refcon` is the PlayerShared the Output keeps alive; `data`
    // is the interleaved buffer list CoreAudio hands us for our format.
    let shared = &*(refcon as *const PlayerShared);
    let Some(list) = data.as_mut() else {
        return 0;
    };
    if list.number_buffers == 0 || list.buffers[0].data.is_null() {
        return 0;
    }
    let buffer = &mut list.buffers[0];
    let samples =
        (buffer.data_byte_size as usize / 2).min(frames as usize * shared.channels as usize);
    let out = std::slice::from_raw_parts_mut(buffer.data.cast::<i16>(), samples);
    let real = shared.render(out);
    if real == 0 && !action_flags.is_null() {
        *action_flags |= RENDER_OUTPUT_IS_SILENCE;
    }
    0
}
