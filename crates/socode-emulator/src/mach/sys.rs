//! Mach calls `mach2` does not declare.

use mach2::kern_return::kern_return_t;
use mach2::port::mach_port_t;

/// `mach_task_self()`: our task's port name.
pub fn mach_task_self() -> mach_port_t {
    // SAFETY: reads a process-wide constant set up by libSystem.
    unsafe { mach2::traps::mach_task_self() }
}

/// `MACH_NOTIFY_DEAD_NAME`'s message id.
pub const MACH_NOTIFY_DEAD_NAME: i32 = mach2::notify::MACH_NOTIFY_DEAD_NAME;

extern "C" {
    pub fn mach_port_request_notification(
        task: mach_port_t,
        name: mach_port_t,
        msgid: i32,
        sync: u32,
        notify: mach_port_t,
        notify_poly: u32,
        previous: *mut mach_port_t,
    ) -> kern_return_t;
}

/// `MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT)`.
pub const fn trailer_audit_option() -> i32 {
    (mach2::message::MACH_RCV_TRAILER_AUDIT as i32 & 0xf) << 24
}
