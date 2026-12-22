//! SOCode's in-simulator helpers (task.md "Round 2 → R3").
//!
//! The binaries in `src/bin/` run inside an iOS Simulator through
//! `xcrun simctl spawn`; the camera injector is the Objective-C dylib under
//! `camera/`. This library holds their pure parts (command lines, wire
//! payloads), which the host-side tests check on any Mac:
//!
//! - [`ax`]: the accessibility settings program's keys, values and answers
//!   (L6, after serve-sim's `sim-ax-settings`).
//! - [`duo`]: the iPhone Duo HID service's line protocol and HID payloads
//!   (L5, after serve-sim's `SimDuoHID`).
//! - [`ffi`]: the few C and Objective-C runtime calls both programs make.

pub mod ax;
pub mod duo;
#[cfg(target_vendor = "apple")]
pub mod ffi;
