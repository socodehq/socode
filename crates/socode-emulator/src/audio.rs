//! Device audio on the Mac (L7): raw PCM from a device (scrcpy's
//! `audio_codec=raw`: 48 kHz, stereo, 16-bit little-endian) through a
//! bounded [`jitter`] buffer to CoreAudio's default output.
//!
//! The socket reader only [`push`](AudioPlayer::push)es (a short lock, no
//! waiting on the output), so a slow output never stalls the device's
//! stream; CoreAudio's callback pulls with `try_lock` and plays silence
//! when it would have to wait.

pub mod jitter;

#[cfg(target_os = "macos")]
mod coreaudio;

pub use jitter::{JitterBuffer, JitterConfig, JitterStats};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the output callback shares with the producer.
pub(crate) struct PlayerShared {
    buffer: Mutex<JitterBuffer>,
    muted: AtomicBool,
    channels: u16,
}

impl PlayerShared {
    /// Fills `out` (interleaved); answers the frames that were real audio.
    /// Muted output still drains the buffer, so unmuting plays the present,
    /// not what piled up.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn render(&self, out: &mut [i16]) -> usize {
        let real = match self.buffer.try_lock() {
            Ok(mut buffer) => buffer.pull(out),
            Err(_) => {
                out.fill(0);
                0
            }
        };
        if self.muted.load(Ordering::Relaxed) {
            out.fill(0);
            return 0;
        }
        real
    }
}

/// One device's audio playing on the Mac. Dropping it stops the output.
pub struct AudioPlayer {
    shared: Arc<PlayerShared>,
    #[cfg(target_os = "macos")]
    output: Option<coreaudio::Output>,
    output_error: Option<String>,
}

impl std::fmt::Debug for AudioPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioPlayer")
            .field("muted", &self.is_muted())
            .field("output_error", &self.output_error)
            .finish_non_exhaustive()
    }
}

impl AudioPlayer {
    /// Starts the Mac's default output. Without one (no audio device, not
    /// macOS) the player still counts what arrives and
    /// [`output_error`](Self::output_error) says why nothing plays.
    pub fn new(config: JitterConfig, muted: bool) -> Self {
        let shared = Arc::new(PlayerShared {
            buffer: Mutex::new(JitterBuffer::new(config)),
            muted: AtomicBool::new(muted),
            channels: config.channels.max(1),
        });
        #[cfg(target_os = "macos")]
        {
            let (output, output_error) =
                match coreaudio::Output::start(&shared, config.sample_rate, shared.channels) {
                    Ok(output) => (Some(output), None),
                    Err(why) => (None, Some(why)),
                };
            AudioPlayer {
                shared,
                output,
                output_error,
            }
        }
        #[cfg(not(target_os = "macos"))]
        AudioPlayer {
            shared,
            output_error: Some("Device audio plays only on macOS".into()),
        }
    }

    /// A player that only buffers and counts, with no Mac output.
    pub fn without_output(config: JitterConfig, muted: bool) -> Self {
        AudioPlayer {
            shared: Arc::new(PlayerShared {
                buffer: Mutex::new(JitterBuffer::new(config)),
                muted: AtomicBool::new(muted),
                channels: config.channels.max(1),
            }),
            #[cfg(target_os = "macos")]
            output: None,
            output_error: Some("No output was requested".into()),
        }
    }

    /// Queues little-endian PCM bytes from the device.
    pub fn push(&self, pcm: &[u8]) {
        self.shared
            .buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_bytes(pcm);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    /// Whether the Mac's output is running.
    pub fn is_playing_out(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.output.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Why the Mac's output could not start, if it did not.
    pub fn output_error(&self) -> Option<&str> {
        self.output_error.as_deref()
    }

    pub fn stats(&self) -> JitterStats {
        self.shared
            .buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stats()
    }

    /// The loudest sample since the last call (0 = silence).
    pub fn take_peak(&self) -> u16 {
        self.shared
            .buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_peak()
    }

    /// Drains `out` as the output would (tests, and a manual pull without
    /// an output).
    pub fn pull(&self, out: &mut [i16]) -> usize {
        self.shared.render(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize) -> Vec<u8> {
        (0..frames)
            .flat_map(|i| {
                let s = if i % 2 == 0 { 1000i16 } else { -1000 };
                [s.to_le_bytes(), s.to_le_bytes()].concat()
            })
            .collect()
    }

    #[test]
    fn mute_drains_but_plays_silence() {
        let player = AudioPlayer::without_output(JitterConfig::default(), true);
        player.push(&tone(4800));
        let mut out = vec![1i16; 960];
        assert_eq!(player.pull(&mut out), 0);
        assert!(out.iter().all(|&s| s == 0));
        assert_eq!(player.stats().frames_played, 480);
        player.set_muted(false);
        assert!(!player.is_muted());
        assert_eq!(player.take_peak(), 1000);
    }

    #[test]
    fn a_player_without_output_still_counts() {
        let player = AudioPlayer::without_output(JitterConfig::default(), false);
        assert!(player.output_error().is_some());
        assert!(!player.is_playing_out());
        player.push(&tone(1024));
        assert_eq!(player.stats().frames_received, 1024);
    }
}
