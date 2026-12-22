//! The iOS simulator: the helper's private-API code and the app's side of
//! the helper (P1 and P3).
//!
//! - [`helper_ipc`]: the length-prefixed JSON protocol on the helper's
//!   stdin and stdout (both sides).
//! - [`selector`]: which framebuffer is the main screen (pure).
//! - `objc`, `plist`, `frameworks`: checked Objective-C calls, property
//!   lists, loading CoreSimulator and SimulatorKit, and `probe`.
//! - `capture`, `hid`: the framebuffer IOSurface and touch input, run in
//!   the helper only (decision 5).
//! - `serve`: the helper's `serve` and `probe` commands.
//! - `client`: the app's side: spawning the helper, its control channel and
//!   the Mach receiver feeding a [`FrameSource`](crate::contract::FrameSource).
//! - `accessibility`, `chrome`: the AX tree through `AXPTranslator` (helper)
//!   and the hardware buttons from DeviceKit's chrome (P3).
//! - [`device_hub_keyboard`]: typing through Xcode 27's Device Hub while it
//!   holds a simulator's input (helper; routing pure and tested anywhere).
//! - [`simctl`], [`logs`]: `xcrun simctl` and its answers (pure parts
//!   tested on any host).
//! - `backend`: [`IosBackend`](backend::IosBackend), the
//!   [`EmulatorBackend`](crate::contract::EmulatorBackend) for iOS (P3).

pub mod helper_ipc;
pub mod selector;

pub mod chrome;
pub mod device_hub_keyboard;
pub mod guest;
pub mod logs;
pub mod simctl;

#[cfg(target_os = "macos")]
pub mod accessibility;
#[cfg(target_os = "macos")]
pub mod backend;
#[cfg(target_os = "macos")]
pub mod capture;
#[cfg(target_os = "macos")]
pub mod client;
#[cfg(target_os = "macos")]
pub mod frameworks;
#[cfg(target_os = "macos")]
pub mod hid;
#[cfg(target_os = "macos")]
pub mod objc;
#[cfg(target_os = "macos")]
pub mod plist;
#[cfg(target_os = "macos")]
pub mod serve;

#[cfg(all(test, target_os = "macos"))]
mod device_tests;
