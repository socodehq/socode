//! The two messages on the rendezvous port and how a received buffer is
//! read (audit trailer included).

use mach2::message::{
    mach_msg_body_t, mach_msg_header_t, mach_msg_port_descriptor_t, MACH_MSGH_BITS_COMPLEX,
};
use mach2::port::mach_port_t;

/// Helper to app: a new framebuffer surface (first, and whenever the
/// surface itself changes).
pub const MSG_SURFACE: i32 = 1;
/// Helper to app: the surface already shared has a new frame.
pub const MSG_FRAME_READY: i32 = 2;
/// App to itself: stop the receive thread.
pub const MSG_STOP: i32 = 3;

/// `SurfaceMsg`: complex, one port descriptor (the IOSurface's port, moved),
/// then the surface's size, FourCC and the generation. `msgh_local_port`
/// carries a send right to the helper's own port, so the app can ask for a
/// dead-name notification on it.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct SurfaceMsg {
    pub header: mach_msg_header_t,
    pub body: mach_msg_body_t,
    pub surface: mach_msg_port_descriptor_t,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub generation: u64,
}

/// `FrameReadyMsg`: header and the generation, 32 bytes.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct FrameReadyMsg {
    pub header: mach_msg_header_t,
    pub generation: u64,
}

/// The kernel's dead-name notification (`mach_dead_name_notification_t`).
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct DeadNameMsg {
    pub header: mach_msg_header_t,
    pub ndr: [u8; 8],
    pub name: mach_port_t,
}

/// Room for the largest message plus the audit trailer.
pub(crate) const RECEIVE_BUFFER: usize = 256;

#[repr(C, align(8))]
pub(crate) struct ReceiveBuffer(pub [u8; RECEIVE_BUFFER]);

impl ReceiveBuffer {
    pub fn new() -> Self {
        ReceiveBuffer([0; RECEIVE_BUFFER])
    }

    pub fn header(&self) -> mach_msg_header_t {
        // SAFETY: the buffer is larger than a header and 8-byte aligned.
        unsafe { std::ptr::read(self.0.as_ptr().cast()) }
    }

    /// The message as `T` when it is at least that large.
    pub fn read<T: Copy>(&self) -> Option<T> {
        let size = self.header().msgh_size as usize;
        if size < std::mem::size_of::<T>() || size > RECEIVE_BUFFER {
            return None;
        }
        // SAFETY: in bounds (checked), and T is a plain packed C struct.
        Some(unsafe { std::ptr::read_unaligned(self.0.as_ptr().cast()) })
    }

    pub fn is_complex(&self) -> bool {
        self.header().msgh_bits & MACH_MSGH_BITS_COMPLEX != 0
    }

    /// The sender's pid from the audit trailer (`audit_token_t.val[5]`);
    /// 0 for the kernel. `None` without an audit trailer.
    pub fn sender_pid(&self) -> Option<i32> {
        let size = (self.header().msgh_size as usize + 3) & !3;
        // trailer: type u32, size u32, seqno u32, sender [u32; 2], audit [u32; 8]
        let trailer = self.0.get(size..size + 52)?;
        let trailer_size = u32::from_ne_bytes(trailer[4..8].try_into().ok()?);
        if trailer_size < 52 {
            return None;
        }
        Some(i32::from_ne_bytes(trailer[40..44].try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn layouts_match_the_wire() {
        assert_eq!(size_of::<mach_msg_header_t>(), 24);
        assert_eq!(size_of::<SurfaceMsg>(), 60);
        assert_eq!(offset_of!(SurfaceMsg, body), 24);
        assert_eq!(offset_of!(SurfaceMsg, surface), 28);
        assert_eq!(offset_of!(SurfaceMsg, width), 40);
        assert_eq!(offset_of!(SurfaceMsg, pixel_format), 48);
        assert_eq!(offset_of!(SurfaceMsg, generation), 52);
        assert_eq!(size_of::<FrameReadyMsg>(), 32);
        assert_eq!(offset_of!(FrameReadyMsg, generation), 24);
        assert_eq!(size_of::<DeadNameMsg>(), 36);
        assert!(size_of::<SurfaceMsg>() + 52 <= RECEIVE_BUFFER);
    }

    #[test]
    fn reads_the_audit_pid() {
        let mut buf = ReceiveBuffer::new();
        let header = mach_msg_header_t {
            msgh_bits: 0,
            msgh_size: 32,
            msgh_remote_port: 0,
            msgh_local_port: 0,
            msgh_voucher_port: 0,
            msgh_id: MSG_FRAME_READY,
        };
        // SAFETY: the buffer holds a header.
        unsafe { std::ptr::write(buf.0.as_mut_ptr().cast(), header) };
        assert_eq!(buf.sender_pid(), None, "no trailer size yet");
        buf.0[32 + 4..32 + 8].copy_from_slice(&52u32.to_ne_bytes());
        buf.0[32 + 40..32 + 44].copy_from_slice(&4242i32.to_ne_bytes());
        assert_eq!(buf.sender_pid(), Some(4242));
        let ready: FrameReadyMsg = buf.read().unwrap();
        assert_eq!({ ready.header.msgh_id }, MSG_FRAME_READY);
        assert!(
            buf.read::<SurfaceMsg>().is_none(),
            "too small for a surface"
        );
    }
}
