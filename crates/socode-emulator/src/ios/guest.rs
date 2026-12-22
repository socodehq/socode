//! Programs SOCode runs inside the iOS Simulator, and their host side
//! (task.md "Round 2 → R3").
//!
//! The programs are built from `crates/socode-sim-guest/` by
//! `scripts/build-sim-guest.sh` for `aarch64-apple-ios-sim` and embedded
//! here as pinned assets ([`assets`]); the app build never compiles them.
//! They run from a folder the app writes them to: `simctl spawn` starts the
//! two programs, `DYLD_INSERT_LIBRARIES` loads the camera dylib into an app.
//!
//! Host API (for the tools, bridge and UI; every call takes a booted
//! simulator's UDID):
//!
//! - L6 accessibility settings ([`ax`]):
//!   `ax::ax_settings(&Simctl, udid) -> Result<AxSettings>`,
//!   `ax::set_ax_setting(&Simctl, udid, key, value) -> Result<AxSettings>`
//!   (keys and values in `ax::SETTINGS`).
//! - L1 camera fixture injection (`camera`, macOS):
//!   `camera::camera_inject(&Simctl, udid, bundle_id, CameraSource) ->
//!   Result<CameraStatus>`, `camera::camera_set_source(udid, CameraSource)`,
//!   `camera::camera_status(udid) -> Option<CameraStatus>`,
//!   `camera::camera_error(udid) -> Option<String>`,
//!   `camera::camera_stop(&Simctl, udid, relaunch)`,
//!   `camera::camera_stop_all()`.
//! - L5 iPhone Duo ([`duo`], Unix): `duo::poses()`, `duo::pose(name)`,
//!   `duo::set_pose(&Simctl, udid, &Pose)`,
//!   `duo::set_hinge_angle(&Simctl, udid, degrees)`,
//!   `duo::set_orientation(&Simctl, udid, 1..=4)`, `duo::hinge_angle(udid)`,
//!   `duo::stop(udid)`, `duo::is_duo(device_type)`,
//!   `duo::touch_target(width, height)`.

pub mod assets;
pub mod ax;
pub mod camera_shm;
pub mod frames;

#[cfg(target_os = "macos")]
pub mod camera;
#[cfg(unix)]
pub mod duo;

#[cfg(all(test, target_os = "macos"))]
mod device_tests;
