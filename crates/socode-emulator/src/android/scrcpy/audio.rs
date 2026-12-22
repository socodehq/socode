//! The scrcpy v5.1 audio socket with `audio_codec=raw` (L7).
//!
//! The socket is the second one accepted (video, audio, control), with no
//! dummy byte, as the video socket already carried it
//! (`DesktopConnection.java`). The server writes:
//!
//! ```text
//! codec id (u32): 0x00726177 "raw"; 0 = audio disabled (Android < 11, or
//!                 the capture could not start), 1 = configuration error
//! then per packet: u64 pts_flags (bit 62 config, 61 key frame; raw sends
//!                  neither), u32 size, size bytes of PCM
//! ```
//!
//! PCM is 48 kHz, stereo, 16-bit little-endian (`AudioConfig.java`), read in
//! blocks of at most 1024 frames (4096 bytes) (`AudioRawRecorder.java`).
//! Audio has no session packets.

/// `"raw"` (`AudioCodec.RAW`).
pub const CODEC_RAW: u32 = 0x0072_6177;
pub const CODEC_DISABLED: u32 = 0;
pub const CODEC_CONFIG_ERROR: u32 = 1;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// Raw packets are at most 4096 bytes; anything near this is a desync.
pub const MAX_AUDIO_PACKET: u32 = 1 << 20;

const SESSION_FLAG: u64 = 1 << 63;
const CONFIG_FLAG: u64 = 1 << 62;
const PTS_MASK: u64 = (1 << 61) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCodec {
    Raw,
    /// The device turned audio off; video goes on.
    Disabled,
    ConfigError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    Codec(AudioCodec),
    /// PCM bytes and their presentation time (µs, device monotonic).
    Pcm {
        pts_us: u64,
        data: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Codec,
    Header,
    Payload { pts_flags: u64, size: usize },
    Ended,
    Failed,
}

/// Feeds the audio socket's bytes in any split.
#[derive(Debug)]
pub struct AudioDemuxer {
    state: State,
    head: Vec<u8>,
    payload: Vec<u8>,
}

impl Default for AudioDemuxer {
    fn default() -> Self {
        AudioDemuxer::new()
    }
}

impl AudioDemuxer {
    pub fn new() -> Self {
        AudioDemuxer {
            state: State::Codec,
            head: Vec::with_capacity(12),
            payload: Vec::new(),
        }
    }

    fn fail(&mut self, why: String) -> Result<(), String> {
        self.state = State::Failed;
        self.payload = Vec::new();
        Err(why)
    }

    /// Feeds `bytes`, pushing complete events to `out`. An error means the
    /// stream is out of step.
    pub fn feed(&mut self, mut bytes: &[u8], out: &mut Vec<AudioEvent>) -> Result<(), String> {
        while !bytes.is_empty() {
            match self.state.clone() {
                State::Failed => return Err("the audio stream already failed".into()),
                State::Ended => return Ok(()),
                State::Codec | State::Header => {
                    let want = if self.state == State::Codec { 4 } else { 12 };
                    let take = (want - self.head.len()).min(bytes.len());
                    self.head.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    if self.head.len() < want {
                        continue;
                    }
                    let head = std::mem::take(&mut self.head);
                    if self.state == State::Codec {
                        let codec = match u32::from_be_bytes(head[..4].try_into().unwrap()) {
                            CODEC_RAW => AudioCodec::Raw,
                            CODEC_DISABLED => AudioCodec::Disabled,
                            CODEC_CONFIG_ERROR => AudioCodec::ConfigError,
                            other => {
                                return self
                                    .fail(format!("unexpected audio codec id {other:#010x}"))
                            }
                        };
                        out.push(AudioEvent::Codec(codec));
                        self.state = if codec == AudioCodec::Raw {
                            State::Header
                        } else {
                            State::Ended
                        };
                        continue;
                    }
                    let pts_flags = u64::from_be_bytes(head[..8].try_into().unwrap());
                    if pts_flags & SESSION_FLAG != 0 {
                        return self.fail("a session packet on the audio socket".into());
                    }
                    let size = u32::from_be_bytes(head[8..12].try_into().unwrap());
                    if size > MAX_AUDIO_PACKET {
                        return self.fail(format!("audio packet of {size} bytes"));
                    }
                    if size == 0 {
                        continue;
                    }
                    self.payload = Vec::with_capacity(size as usize);
                    self.state = State::Payload {
                        pts_flags,
                        size: size as usize,
                    };
                }
                State::Payload { pts_flags, size } => {
                    let take = (size - self.payload.len()).min(bytes.len());
                    self.payload.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    if self.payload.len() == size {
                        let data = std::mem::take(&mut self.payload);
                        self.state = State::Header;
                        // Raw audio has no config; skip one if it ever comes.
                        if pts_flags & CONFIG_FLAG == 0 {
                            out.push(AudioEvent::Pcm {
                                pts_us: pts_flags & PTS_MASK,
                                data,
                            });
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(pts_flags: u64, size: u32) -> Vec<u8> {
        [pts_flags.to_be_bytes().as_slice(), &size.to_be_bytes()].concat()
    }

    fn stream() -> Vec<u8> {
        let mut bytes = CODEC_RAW.to_be_bytes().to_vec();
        bytes.extend(header(1_000, 8));
        bytes.extend([1, 0, 2, 0, 3, 0, 4, 0]);
        // A key-frame flag is masked out of the PTS.
        bytes.extend(header((1 << 61) | 22_333, 4));
        bytes.extend([0xff, 0x7f, 0x00, 0x80]);
        // An empty packet is skipped.
        bytes.extend(header(30_000, 0));
        // A config packet is dropped.
        bytes.extend(header(1 << 62, 2));
        bytes.extend([9, 9]);
        bytes
    }

    fn expected() -> Vec<AudioEvent> {
        vec![
            AudioEvent::Codec(AudioCodec::Raw),
            AudioEvent::Pcm {
                pts_us: 1_000,
                data: vec![1, 0, 2, 0, 3, 0, 4, 0],
            },
            AudioEvent::Pcm {
                pts_us: 22_333,
                data: vec![0xff, 0x7f, 0x00, 0x80],
            },
        ]
    }

    #[test]
    fn parses_raw_audio_in_one_read() {
        let mut demuxer = AudioDemuxer::new();
        let mut out = Vec::new();
        demuxer.feed(&stream(), &mut out).unwrap();
        assert_eq!(out, expected());
    }

    #[test]
    fn parses_raw_audio_one_byte_at_a_time() {
        let mut demuxer = AudioDemuxer::new();
        let mut out = Vec::new();
        for byte in stream() {
            demuxer.feed(&[], &mut out).unwrap();
            demuxer.feed(&[byte], &mut out).unwrap();
        }
        assert_eq!(out, expected());
    }

    #[test]
    fn disabled_and_error_codecs_end_the_stream() {
        for (id, codec) in [
            (CODEC_DISABLED, AudioCodec::Disabled),
            (CODEC_CONFIG_ERROR, AudioCodec::ConfigError),
        ] {
            let mut demuxer = AudioDemuxer::new();
            let mut out = Vec::new();
            let mut bytes = id.to_be_bytes().to_vec();
            bytes.extend([0xde, 0xad]);
            demuxer.feed(&bytes, &mut out).unwrap();
            assert_eq!(out, vec![AudioEvent::Codec(codec)]);
        }
    }

    #[test]
    fn desyncs_are_errors() {
        let mut out = Vec::new();
        assert!(AudioDemuxer::new()
            .feed(&0x6f70_7573u32.to_be_bytes(), &mut out)
            .is_err());

        let mut demuxer = AudioDemuxer::new();
        let mut bytes = CODEC_RAW.to_be_bytes().to_vec();
        bytes.extend(header(0, MAX_AUDIO_PACKET + 1));
        assert!(demuxer.feed(&bytes, &mut out).is_err());
        assert!(demuxer.feed(&[0], &mut out).is_err(), "stays failed");

        let mut demuxer = AudioDemuxer::new();
        let mut bytes = CODEC_RAW.to_be_bytes().to_vec();
        bytes.extend(header(1 << 63, 0));
        assert!(demuxer.feed(&bytes, &mut out).is_err());
    }
}
