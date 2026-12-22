//! The camera feed's shared-memory control region (L1).
//!
//! Ported from serve-sim 0.1.47
//! `Sources/SimCameraInjector/include/SimCamShared.h`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0. Modified for SOCode: the C layout as Rust
//! types, and the writer's slot choice as a pure function.
//!
//! Frames travel over a ring of [`RING`] BGRA IOSurfaces shared by global
//! id. A POSIX shared-memory region ([`CONTROL_SIZE`] bytes: a 64-byte
//! [`Header`] and a [`SurfaceTable`]) tells the injected dylib the surface
//! ids, which one holds the newest frame and the frame sequence number. The
//! writer renders into a surface the reader neither holds nor last
//! published, points `latest_index` at it, then bumps `frame_seq` last with
//! release ordering; the reader samples `frame_seq` before and after
//! wrapping the surface and retries when they differ.
//!
//! The dylib's copy of this layout is
//! `crates/socode-sim-guest/camera/include/SimCamShared.h`.

use std::sync::atomic::AtomicU64;

/// `'SCM1'`.
pub const MAGIC: u32 = 0x5343_4D31;
/// The layout version the host writes (serve-sim's helper writes 2).
pub const VERSION: u32 = 2;
pub const PIXEL_BGRA: u32 = 0;
pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 720;
/// Surfaces in the ring.
pub const RING: usize = 4;

/// `Header::mirror_mode` values.
pub const MIRROR_UNSET: u8 = 0xFF;
pub const MIRROR_AUTO: u8 = 0;
pub const MIRROR_ON: u8 = 1;
pub const MIRROR_OFF: u8 = 2;

/// The 64-byte control header (`SimCamShmHeader`).
#[repr(C)]
pub struct Header {
    pub magic: u32,
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    /// The surfaces' real row stride (may exceed `width * 4`).
    pub bytes_per_row: u32,
    /// `width * height * 4`.
    pub pixel_byte_size: u64,
    /// Written last, with release ordering.
    pub frame_seq: AtomicU64,
    /// Host monotonic nanoseconds of the newest frame.
    pub timestamp_ns: u64,
    pub mirror_mode: u8,
    pub reserved: [u8; 15],
}

/// The surface table right after the header (`SimCamSurfaceTable`, packed;
/// every field is 4-byte aligned at offset 64 anyway).
#[repr(C)]
pub struct SurfaceTable {
    pub surface_count: u32,
    pub latest_index: u32,
    pub ids: [u32; RING],
}

pub const HEADER_SIZE: usize = std::mem::size_of::<Header>();
pub const CONTROL_SIZE: usize = HEADER_SIZE + std::mem::size_of::<SurfaceTable>();

const _: () = assert!(HEADER_SIZE == 64);
const _: () = assert!(std::mem::offset_of!(Header, frame_seq) == 32);
const _: () = assert!(std::mem::offset_of!(Header, mirror_mode) == 48);
const _: () = assert!(CONTROL_SIZE == 88);

/// The ring slot to render the next frame into: the first slot after
/// `last_written` that is neither `latest` (the one the reader may be
/// wrapping) nor in use by a reader; `None` when every slot is busy (the
/// frame is dropped).
pub fn next_slot(
    last_written: usize,
    latest: usize,
    count: usize,
    in_use: impl Fn(usize) -> bool,
) -> Option<usize> {
    let mut idx = last_written;
    for _ in 0..count {
        idx = (idx + 1) % count;
        if idx != latest && !in_use(idx) {
            return Some(idx);
        }
    }
    None
}

/// A POSIX shared-memory name (macOS allows 31 bytes with the slash):
/// the process id and a serial, in hex.
pub fn shm_name(pid: u32, serial: u32) -> String {
    format!("/socode-cam-{pid:x}-{serial:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_matches_the_c_header() {
        assert_eq!(HEADER_SIZE, 64);
        assert_eq!(std::mem::offset_of!(Header, bytes_per_row), 20);
        assert_eq!(std::mem::offset_of!(Header, pixel_byte_size), 24);
        assert_eq!(std::mem::offset_of!(Header, timestamp_ns), 40);
        assert_eq!(std::mem::size_of::<SurfaceTable>(), 24);
        assert_eq!(CONTROL_SIZE, 88);
        assert_eq!(&MAGIC.to_be_bytes(), b"SCM1");
    }

    #[test]
    fn the_writer_skips_the_published_and_busy_slots() {
        assert_eq!(next_slot(0, 0, 4, |_| false), Some(1));
        assert_eq!(next_slot(3, 0, 4, |_| false), Some(1));
        assert_eq!(next_slot(1, 2, 4, |_| false), Some(3));
        assert_eq!(next_slot(1, 2, 4, |i| i == 3), Some(0));
        assert_eq!(next_slot(0, 1, 4, |i| i != 1), None);
        assert_eq!(next_slot(0, 0, 1, |_| false), None);
    }

    #[test]
    fn shm_names_fit_macos() {
        let name = shm_name(u32::MAX, u32::MAX);
        assert!(name.len() <= 31, "{name}");
        assert!(name.starts_with('/'));
    }
}
