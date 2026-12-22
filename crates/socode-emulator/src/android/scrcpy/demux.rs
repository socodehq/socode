//! The scrcpy v5.1 video socket, framed by a state machine that takes bytes
//! in any split (written after scrcpy's `app/src/demuxer.c`, Apache-2.0).
//!
//! ```text
//! dummy byte 0x00 | device name (64, NUL padded) | codec id (u32)
//! then 12-byte headers, the top bit of the first byte telling them apart:
//!   session: u32 flags (bit 31 set), u32 width, u32 height   (no payload)
//!   media:   u64 pts_flags (bit 63 clear; 62 config, 61 key frame), u32 size, payload
//! ```

/// `"h264"`.
pub const CODEC_H264: u32 = 0x6832_3634;
/// The stream is disabled.
pub const CODEC_DISABLED: u32 = 0;
/// The encoder could not be configured; stop.
pub const CODEC_CONFIG_ERROR: u32 = 1;

/// A payload above this means the stream is out of step.
pub const MAX_PACKET_SIZE: u32 = 16 << 20;
/// A session size above this means the stream is out of step.
pub const MAX_DIMENSION: u32 = 16384;

const SESSION_FLAG: u64 = 1 << 63;
const CONFIG_FLAG: u64 = 1 << 62;
const KEY_FRAME_FLAG: u64 = 1 << 61;
const PTS_MASK: u64 = KEY_FRAME_FLAG - 1;
const DEVICE_NAME_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Disabled,
    ConfigError,
}

/// One encoded packet; owns its bytes.
pub use crate::video::EncodedPacket as MediaPacket;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoEvent {
    /// The device name and codec, once per stream.
    Meta {
        device_name: String,
        codec: Codec,
    },
    /// The video size touches must carry; first and after every encoder
    /// restart (rotation, fold, `RESET_VIDEO`).
    Session {
        width: u32,
        height: u32,
    },
    Packet(MediaPacket),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Dummy,
    Name,
    Codec,
    Header,
    Payload {
        pts_flags: u64,
        size: usize,
    },
    /// The stream is disabled or failed to configure; nothing follows.
    Ended,
    Failed,
}

/// Feeds the video socket's bytes through the framing.
#[derive(Debug)]
pub struct VideoDemuxer {
    state: State,
    /// Bytes of the fixed-size part being read (name, codec, header).
    head: Vec<u8>,
    payload: Vec<u8>,
    device_name: String,
}

impl Default for VideoDemuxer {
    fn default() -> Self {
        VideoDemuxer::new(true)
    }
}

impl VideoDemuxer {
    /// `dummy_byte`: the video socket is the first socket, so the server
    /// sends one 0x00 before the device meta.
    pub fn new(dummy_byte: bool) -> Self {
        VideoDemuxer {
            state: if dummy_byte {
                State::Dummy
            } else {
                State::Name
            },
            head: Vec::with_capacity(DEVICE_NAME_LEN),
            payload: Vec::new(),
            device_name: String::new(),
        }
    }

    /// Whether the meta was read and media may follow.
    pub fn started(&self) -> bool {
        matches!(self.state, State::Header | State::Payload { .. })
    }

    fn fail(&mut self, why: String) -> Result<(), String> {
        self.state = State::Failed;
        self.payload = Vec::new();
        Err(why)
    }

    /// Feeds `bytes`, pushing every complete event to `out`. An error means
    /// the stream is out of step (desync) and nothing more will parse.
    pub fn feed(&mut self, mut bytes: &[u8], out: &mut Vec<VideoEvent>) -> Result<(), String> {
        while !bytes.is_empty() {
            match self.state.clone() {
                State::Failed => return Err("the video stream already failed".into()),
                State::Ended => return Ok(()),
                State::Dummy => {
                    if bytes[0] != 0 {
                        return self.fail(format!("dummy byte is {:#04x}, not 0", bytes[0]));
                    }
                    bytes = &bytes[1..];
                    self.state = State::Name;
                }
                State::Name | State::Codec | State::Header => {
                    let want = match self.state {
                        State::Name => DEVICE_NAME_LEN,
                        State::Codec => 4,
                        _ => 12,
                    };
                    let take = (want - self.head.len()).min(bytes.len());
                    self.head.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    if self.head.len() < want {
                        continue;
                    }
                    let head = std::mem::take(&mut self.head);
                    match self.state {
                        State::Name => {
                            let end = head.iter().position(|&b| b == 0).unwrap_or(head.len());
                            self.device_name = String::from_utf8_lossy(&head[..end]).into_owned();
                            self.state = State::Codec;
                        }
                        State::Codec => {
                            let id = u32::from_be_bytes(head[..4].try_into().unwrap());
                            let codec = match id {
                                CODEC_H264 => Codec::H264,
                                CODEC_DISABLED => Codec::Disabled,
                                CODEC_CONFIG_ERROR => Codec::ConfigError,
                                other => {
                                    return self.fail(format!("unexpected codec id {other:#010x}"))
                                }
                            };
                            out.push(VideoEvent::Meta {
                                device_name: std::mem::take(&mut self.device_name),
                                codec,
                            });
                            self.state = if codec == Codec::H264 {
                                State::Header
                            } else {
                                State::Ended
                            };
                        }
                        _ => {
                            let first = u64::from_be_bytes(head[..8].try_into().unwrap());
                            if first & SESSION_FLAG != 0 {
                                let width = u32::from_be_bytes(head[4..8].try_into().unwrap());
                                let height = u32::from_be_bytes(head[8..12].try_into().unwrap());
                                if width == 0
                                    || height == 0
                                    || width > MAX_DIMENSION
                                    || height > MAX_DIMENSION
                                {
                                    return self.fail(format!(
                                        "session packet with size {width}x{height}"
                                    ));
                                }
                                out.push(VideoEvent::Session { width, height });
                            } else {
                                let size = u32::from_be_bytes(head[8..12].try_into().unwrap());
                                if size == 0 || size > MAX_PACKET_SIZE {
                                    return self.fail(format!("media packet of {size} bytes"));
                                }
                                self.payload = Vec::with_capacity(size as usize);
                                self.state = State::Payload {
                                    pts_flags: first,
                                    size: size as usize,
                                };
                            }
                        }
                    }
                }
                State::Payload { pts_flags, size } => {
                    let take = (size - self.payload.len()).min(bytes.len());
                    self.payload.extend_from_slice(&bytes[..take]);
                    bytes = &bytes[take..];
                    if self.payload.len() == size {
                        let data = std::mem::take(&mut self.payload);
                        out.push(VideoEvent::Packet(MediaPacket {
                            config: pts_flags & CONFIG_FLAG != 0,
                            key_frame: pts_flags & KEY_FRAME_FLAG != 0,
                            pts_us: pts_flags & PTS_MASK,
                            data,
                        }));
                        self.state = State::Header;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Test and fixture helpers: the bytes the server would send.
pub mod encode {
    use super::*;

    pub fn meta(name: &str, codec: u32) -> Vec<u8> {
        let mut out = vec![0u8];
        let mut field = [0u8; DEVICE_NAME_LEN];
        let bytes = name.as_bytes();
        let n = bytes.len().min(DEVICE_NAME_LEN - 1);
        field[..n].copy_from_slice(&bytes[..n]);
        out.extend_from_slice(&field);
        out.extend_from_slice(&codec.to_be_bytes());
        out
    }

    pub fn session(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&(1u32 << 31).to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out
    }

    pub fn packet(config: bool, key_frame: bool, pts_us: u64, data: &[u8]) -> Vec<u8> {
        let mut flags = pts_us & PTS_MASK;
        if config {
            flags |= CONFIG_FLAG;
        }
        if key_frame {
            flags |= KEY_FRAME_FLAG;
        }
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::encode::*;
    use super::*;

    fn stream() -> Vec<u8> {
        let mut bytes = meta("sdk_gphone64_arm64", CODEC_H264);
        bytes.extend(session(1080, 2400));
        bytes.extend(packet(
            true,
            false,
            0,
            &[0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3],
        ));
        bytes.extend(packet(false, true, 16_666, &[0, 0, 0, 1, 0x65, 9, 9, 9]));
        bytes.extend(session(2400, 1080));
        bytes.extend(packet(false, false, (1 << 61) - 1, &[0, 0, 1, 0x41, 7]));
        bytes
    }

    fn expected() -> Vec<VideoEvent> {
        vec![
            VideoEvent::Meta {
                device_name: "sdk_gphone64_arm64".into(),
                codec: Codec::H264,
            },
            VideoEvent::Session {
                width: 1080,
                height: 2400,
            },
            VideoEvent::Packet(MediaPacket {
                config: true,
                key_frame: false,
                pts_us: 0,
                data: vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3],
            }),
            VideoEvent::Packet(MediaPacket {
                config: false,
                key_frame: true,
                pts_us: 16_666,
                data: vec![0, 0, 0, 1, 0x65, 9, 9, 9],
            }),
            VideoEvent::Session {
                width: 2400,
                height: 1080,
            },
            VideoEvent::Packet(MediaPacket {
                config: false,
                key_frame: false,
                pts_us: (1 << 61) - 1,
                data: vec![0, 0, 1, 0x41, 7],
            }),
        ]
    }

    #[test]
    fn whole_stream_at_once() {
        let mut demuxer = VideoDemuxer::default();
        let mut out = Vec::new();
        demuxer.feed(&stream(), &mut out).unwrap();
        assert_eq!(out, expected());
        assert!(demuxer.started());
    }

    #[test]
    fn one_byte_at_a_time_with_empty_chunks() {
        let mut demuxer = VideoDemuxer::default();
        let mut out = Vec::new();
        for byte in stream() {
            demuxer.feed(&[], &mut out).unwrap();
            demuxer.feed(&[byte], &mut out).unwrap();
        }
        assert_eq!(out, expected());
    }

    #[test]
    fn every_split_point() {
        let bytes = stream();
        for split in 0..=bytes.len() {
            let mut demuxer = VideoDemuxer::default();
            let mut out = Vec::new();
            demuxer.feed(&bytes[..split], &mut out).unwrap();
            demuxer.feed(&bytes[split..], &mut out).unwrap();
            assert_eq!(out, expected(), "split at {split}");
        }
    }

    #[test]
    fn a_large_packet_owns_exactly_its_bytes() {
        let big = vec![0xAB; 3 << 20];
        let mut bytes = meta("x", CODEC_H264);
        bytes.extend(packet(false, true, 1, &big));
        bytes.push(0x00); // one byte of the next header
        let mut demuxer = VideoDemuxer::default();
        let mut out = Vec::new();
        demuxer.feed(&bytes, &mut out).unwrap();
        let VideoEvent::Packet(packet) = &out[1] else {
            panic!("no packet")
        };
        assert_eq!(packet.data.len(), big.len());
        assert_eq!(packet.data.capacity(), big.len());
        assert_eq!(demuxer.payload.capacity(), 0, "no buffer kept alive");
    }

    #[test]
    fn desync_is_detected_and_sticks() {
        let mut bytes = meta("x", CODEC_H264);
        bytes.extend_from_slice(&0u64.to_be_bytes());
        bytes.extend_from_slice(&(MAX_PACKET_SIZE + 1).to_be_bytes());
        let mut demuxer = VideoDemuxer::default();
        let mut out = Vec::new();
        let err = demuxer.feed(&bytes, &mut out).unwrap_err();
        assert!(err.contains("bytes"), "{err}");
        assert!(demuxer.feed(&[0], &mut out).is_err());

        let mut out = Vec::new();
        assert!(
            VideoDemuxer::default().feed(&[1], &mut out).is_err(),
            "dummy byte"
        );
        let bad_codec = meta("x", 0x1234_5678);
        assert!(VideoDemuxer::default().feed(&bad_codec, &mut out).is_err());
        let mut bad_session = meta("x", CODEC_H264);
        bad_session.extend(session(0, 100));
        assert!(VideoDemuxer::default()
            .feed(&bad_session, &mut out)
            .is_err());
        let mut empty_packet = meta("x", CODEC_H264);
        empty_packet.extend(packet(false, false, 0, &[]));
        assert!(VideoDemuxer::default()
            .feed(&empty_packet, &mut out)
            .is_err());
    }

    #[test]
    fn disabled_and_failed_codecs_end_the_stream() {
        for (id, codec) in [
            (CODEC_DISABLED, Codec::Disabled),
            (CODEC_CONFIG_ERROR, Codec::ConfigError),
        ] {
            let mut demuxer = VideoDemuxer::default();
            let mut out = Vec::new();
            let mut bytes = meta("dev", id);
            bytes.extend_from_slice(&[1, 2, 3]);
            demuxer.feed(&bytes, &mut out).unwrap();
            assert_eq!(
                out,
                vec![VideoEvent::Meta {
                    device_name: "dev".into(),
                    codec
                }]
            );
            assert!(!demuxer.started());
        }
    }

    #[test]
    fn long_device_names_are_cut_at_63_bytes() {
        let name = "n".repeat(80);
        let mut out = Vec::new();
        VideoDemuxer::default()
            .feed(&meta(&name, CODEC_H264), &mut out)
            .unwrap();
        assert_eq!(
            out[0],
            VideoEvent::Meta {
                device_name: "n".repeat(63),
                codec: Codec::H264
            }
        );
    }
}
