//! H.264 decoding for the Android screen (decision 6, H6, H7): Annex-B to
//! length-prefixed NAL units, a queue the socket reader fills without
//! waiting, and a VideoToolbox decoder producing IOSurface-backed NV12
//! full-range ('420f') [`PixelBuffer`](crate::contract::PixelBuffer)s, which
//! the stream publishes into its [`FrameSource`](crate::contract::FrameSource).

pub mod annexb;
pub mod pipeline;
#[cfg(target_os = "macos")]
pub mod videotoolbox;

pub use pipeline::{DecodeError, DecodeLoop, EncodedPacket, FrameDecoder, PacketQueue, Push, Step};
#[cfg(target_os = "macos")]
pub use videotoolbox::VtDecoder;
