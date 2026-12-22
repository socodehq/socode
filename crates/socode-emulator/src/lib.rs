//! SOCode's mobile emulator: iOS Simulators and Android emulators or devices
//! shown live in an emulator tab and driven by the user and by agents through
//! the `socode_emulator` MCP server.
//!
//! The plan, decisions and protocols live in `task.md` at the repository
//! root. This crate depends on no other SOCode crate, so the
//! `socode-sim-helper` binary stays small and the hub is testable alone.
//!
//! - [`contract`]: the backend trait every platform implements, the device and
//!   session types, and the frame and input channels the tab uses.
//! - [`error`]: stable error codes (`emulator_*`) and [`EmulatorError`].
//! - [`hub_api`]: what the UI and the agent job runner call on the hub, plus
//!   the fake backend behind the `fake` feature.
//! - [`tools`]: the `socode_emulator` tool names, arguments and answers.
//! - [`command`]: running `adb`, `emulator` and `xcrun simctl` with a time
//!   limit and an output cap.

pub mod contract;
pub mod error;
pub mod hub_api;
pub mod tools;

pub mod android;
pub mod audio;
pub mod ax;
pub mod command;
pub mod hub;
pub mod ios;
pub mod ios_device;
pub mod keyboard;
pub mod mach;
pub mod recording;
pub mod video;

pub use error::{EmulatorError, ErrorCode};
