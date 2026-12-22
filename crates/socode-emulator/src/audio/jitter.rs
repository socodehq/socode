//! A bounded jitter buffer for interleaved 16-bit PCM (L7).
//!
//! The device sends blocks of 1024 frames (21.3 ms at 48 kHz) as it
//! captures them; the output pulls whatever its I/O cycle needs. The buffer
//! waits for `target` frames before it plays (and again after every
//! underrun), and when more than `max` frames pile up (the output stalled,
//! or the device's clock runs fast) it drops the oldest down to `target`
//! instead of letting the latency grow.

use std::collections::VecDeque;

/// Sizes in milliseconds, turned into frames for one format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitterConfig {
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames buffered before playback starts or resumes.
    pub target_ms: u32,
    /// Above this the oldest frames are dropped down to `target_ms`.
    pub max_ms: u32,
}

impl Default for JitterConfig {
    /// scrcpy's raw audio: 48 kHz stereo; about two device blocks of delay,
    /// at most about seven.
    fn default() -> Self {
        JitterConfig {
            sample_rate: 48_000,
            channels: 2,
            target_ms: 50,
            max_ms: 150,
        }
    }
}

impl JitterConfig {
    fn frames(&self, ms: u32) -> usize {
        (self.sample_rate as u64 * ms as u64 / 1000) as usize
    }
}

/// Counters since the buffer was made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitterStats {
    /// Frames pushed (whole frames only).
    pub frames_received: u64,
    /// Frames dropped because the buffer was over `max`.
    pub frames_dropped: u64,
    /// Frames handed to the output (silence not counted).
    pub frames_played: u64,
    /// Pulls that ran dry while playing.
    pub underruns: u64,
    /// The largest absolute sample pushed since the last
    /// [`take_peak`](JitterBuffer::take_peak).
    pub peak: u16,
}

#[derive(Debug)]
pub struct JitterBuffer {
    config: JitterConfig,
    samples: VecDeque<i16>,
    /// An odd byte, or the bytes of a frame split across packets.
    partial: Vec<u8>,
    playing: bool,
    stats: JitterStats,
}

impl JitterBuffer {
    pub fn new(config: JitterConfig) -> Self {
        let channels = config.channels.max(1) as usize;
        JitterBuffer {
            samples: VecDeque::with_capacity((config.frames(config.max_ms) + 1024) * channels),
            config,
            partial: Vec::new(),
            playing: false,
            stats: JitterStats::default(),
        }
    }

    pub fn config(&self) -> JitterConfig {
        self.config
    }

    fn channels(&self) -> usize {
        self.config.channels.max(1) as usize
    }

    /// Buffered whole frames.
    pub fn buffered_frames(&self) -> usize {
        self.samples.len() / self.channels()
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn stats(&self) -> JitterStats {
        self.stats
    }

    /// Answers the peak since the last call and resets it.
    pub fn take_peak(&mut self) -> u16 {
        std::mem::take(&mut self.stats.peak)
    }

    /// Appends little-endian 16-bit PCM bytes in any split; an incomplete
    /// frame waits for the next push.
    pub fn push_bytes(&mut self, bytes: &[u8]) {
        let frame_bytes = 2 * self.channels();
        let mut bytes = bytes;
        if !self.partial.is_empty() {
            let take = (frame_bytes - self.partial.len()).min(bytes.len());
            self.partial.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.partial.len() < frame_bytes {
                return;
            }
            let frame = std::mem::take(&mut self.partial);
            self.append(&frame);
        }
        let whole = bytes.len() / frame_bytes * frame_bytes;
        self.append(&bytes[..whole]);
        self.partial.extend_from_slice(&bytes[whole..]);
        self.trim();
    }

    fn append(&mut self, bytes: &[u8]) {
        let mut peak = self.stats.peak;
        for pair in bytes.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes(*pair);
            peak = peak.max(sample.unsigned_abs());
            self.samples.push_back(sample);
        }
        self.stats.peak = peak;
        self.stats.frames_received += (bytes.len() / (2 * self.channels())) as u64;
    }

    /// Drop rather than grow: over `max`, keep the newest `target`.
    fn trim(&mut self) {
        let max = self.config.frames(self.config.max_ms);
        let buffered = self.buffered_frames();
        if buffered > max {
            let keep = self.config.frames(self.config.target_ms);
            let drop = buffered - keep;
            self.samples.drain(..drop * self.channels());
            self.stats.frames_dropped += drop as u64;
        }
    }

    /// Fills `out` (interleaved) with buffered samples, silence while
    /// filling up and after running dry. Answers the frames that were real.
    pub fn pull(&mut self, out: &mut [i16]) -> usize {
        let channels = self.channels();
        let want = out.len() / channels;
        if !self.playing {
            if self.buffered_frames() < self.config.frames(self.config.target_ms) {
                out.fill(0);
                return 0;
            }
            self.playing = true;
        }
        let have = self.buffered_frames().min(want);
        for (slot, sample) in out.iter_mut().zip(self.samples.drain(..have * channels)) {
            *slot = sample;
        }
        out[have * channels..].fill(0);
        self.stats.frames_played += have as u64;
        if have < want {
            self.stats.underruns += 1;
            self.playing = false;
        }
        have
    }

    /// Forgets the buffered audio (the stream restarted).
    pub fn clear(&mut self) {
        self.samples.clear();
        self.partial.clear();
        self.playing = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> JitterConfig {
        // 1 kHz mono keeps the numbers readable: 1 frame per ms.
        JitterConfig {
            sample_rate: 1000,
            channels: 1,
            target_ms: 4,
            max_ms: 10,
        }
    }

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn waits_for_the_target_before_playing() {
        let mut buffer = JitterBuffer::new(small());
        buffer.push_bytes(&pcm(&[1, 2, 3]));
        let mut out = [9i16; 2];
        assert_eq!(buffer.pull(&mut out), 0);
        assert_eq!(out, [0, 0]);
        assert!(!buffer.is_playing());
        buffer.push_bytes(&pcm(&[4]));
        assert_eq!(buffer.pull(&mut out), 2);
        assert_eq!(out, [1, 2]);
        assert!(buffer.is_playing());
        // Below target while playing: keeps playing what is there.
        assert_eq!(buffer.pull(&mut out), 2);
        assert_eq!(out, [3, 4]);
    }

    #[test]
    fn an_underrun_pads_with_silence_and_refills() {
        let mut buffer = JitterBuffer::new(small());
        buffer.push_bytes(&pcm(&[1, 2, 3, 4, 5]));
        let mut out = [9i16; 3];
        assert_eq!(buffer.pull(&mut out), 3);
        assert_eq!(buffer.pull(&mut out), 2);
        assert_eq!(out, [4, 5, 0]);
        assert_eq!(buffer.stats().underruns, 1);
        assert!(!buffer.is_playing());
        buffer.push_bytes(&pcm(&[6, 7]));
        assert_eq!(buffer.pull(&mut out), 0, "refilling to the target first");
        assert_eq!(buffer.stats().frames_played, 5);
    }

    #[test]
    fn drops_the_oldest_rather_than_growing() {
        let mut buffer = JitterBuffer::new(small());
        let samples: Vec<i16> = (0..11).collect();
        buffer.push_bytes(&pcm(&samples));
        // 11 > max 10: keep the newest 4.
        assert_eq!(buffer.buffered_frames(), 4);
        assert_eq!(buffer.stats().frames_dropped, 7);
        assert_eq!(buffer.stats().frames_received, 11);
        let mut out = [0i16; 4];
        buffer.pull(&mut out);
        assert_eq!(out, [7, 8, 9, 10]);
        // At max exactly nothing is dropped.
        buffer.push_bytes(&pcm(&[0; 10]));
        assert_eq!(buffer.buffered_frames(), 10);
        assert_eq!(buffer.stats().frames_dropped, 7);
    }

    #[test]
    fn frames_split_across_pushes_stay_whole() {
        let config = JitterConfig {
            sample_rate: 1000,
            channels: 2,
            target_ms: 1,
            max_ms: 100,
        };
        let mut buffer = JitterBuffer::new(config);
        let bytes = pcm(&[1, -2, 3, -4, 5, -6]);
        // One byte at a time, with empty pushes.
        for byte in &bytes {
            buffer.push_bytes(&[]);
            buffer.push_bytes(std::slice::from_ref(byte));
        }
        assert_eq!(buffer.buffered_frames(), 3);
        assert_eq!(buffer.stats().frames_received, 3);
        let mut out = [0i16; 6];
        assert_eq!(buffer.pull(&mut out), 3);
        assert_eq!(out, [1, -2, 3, -4, 5, -6]);
        // A packet ending mid-frame.
        buffer.push_bytes(&bytes[..5]);
        assert_eq!(buffer.buffered_frames(), 1);
        buffer.push_bytes(&bytes[5..]);
        assert_eq!(buffer.buffered_frames(), 3);
    }

    #[test]
    fn peak_tracks_loudness_and_resets() {
        let mut buffer = JitterBuffer::new(small());
        buffer.push_bytes(&pcm(&[0, 0, 0]));
        assert_eq!(buffer.take_peak(), 0);
        buffer.push_bytes(&pcm(&[100, i16::MIN, 5]));
        assert_eq!(buffer.take_peak(), 32768);
        assert_eq!(buffer.take_peak(), 0);
    }

    #[test]
    fn default_is_scrcpy_raw_audio() {
        let config = JitterConfig::default();
        assert_eq!((config.sample_rate, config.channels), (48_000, 2));
        assert_eq!(config.frames(config.target_ms), 2400);
        assert_eq!(config.frames(config.max_ms), 7200);
        let mut buffer = JitterBuffer::new(config);
        buffer.push_bytes(&vec![0u8; 4096]);
        buffer.clear();
        assert_eq!(buffer.buffered_frames(), 0);
    }
}
