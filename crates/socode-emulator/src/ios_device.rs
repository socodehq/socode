//! Physical iPhones and iPads (L4 in task.md, round 2 R4).
//!
//! - [`devicectl`]: `xcrun devicectl` calls and the JSON they write: paired
//!   devices, apps, processes, lock state, errors.
//! - [`capture`] (macOS): the screen over USB through AVFoundation's screen
//!   capture devices, published straight into the session's `FrameSource`.
//! - [`IosDeviceBackend`]: the `EmulatorBackend` for these devices, a second
//!   `Platform::Ios` backend beside the simulator one. Its devices are
//!   `DeviceKind::Physical` with the hardware UDID as id.
//!
//! What a physical device cannot do from the Mac without an on-device test
//! runner signed with the user's team (WebDriverAgent and the like): touch,
//! typing, hardware buttons, the accessibility tree. Those answer
//! `emulator_unsupported` with [`TOUCH_UNSUPPORTED`]. Over the network
//! (no cable) there is no screen: the session's frames stay empty and
//! [`IosDeviceBackend::screen_note`] answers [`SCREEN_NEEDS_CABLE`].

mod backend;
#[cfg(target_os = "macos")]
pub mod capture;
pub mod devicectl;
#[cfg(test)]
mod tests;

pub use backend::{
    stream_kind, touch_unsupported, AvCaptureScreens, IosDeviceBackend, ScreenOpener, ScreenStream,
};

/// What every input call on a physical device answers.
pub const TOUCH_UNSUPPORTED: &str =
    "Touch and typing on a physical iPhone are not supported; use a simulator.";

/// Why a device on the network shows no screen.
pub const SCREEN_NEEDS_CABLE: &str =
    "This device is connected over the network: connect it with a cable to see the screen.";
