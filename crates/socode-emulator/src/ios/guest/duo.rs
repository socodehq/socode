//! iPhone Duo (L5): hinge poses, panel touch targets and the guest HID
//! service that moves the hinge.
//!
//! Poses and panel sizes are ported from serve-sim 0.1.47
//! `Sources/SimNativeSupport/DevicePose.swift`, the bridge from
//! `Sources/SimNative/DuoHIDBridge.swift`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0. Modified for SOCode: Rust, one guest process
//! per simulator kept in a registry, sweeps from the last angle.
//!
//! The guest program `socode-sim-duo` (`crates/socode-sim-guest`) is
//! started lazily with `simctl spawn` and kept running; each command is one
//! line on its stdin, acknowledged by `OK` within [`REPLY_TIMEOUT`]. A
//! failed or late answer stops the process (the next command starts a new
//! one).
//!
//! The Duo has two framebuffers (cover and inner panel); which one is live
//! is the surface selector's call (`ios::selector`). Touches go to the
//! panel whose pixel size the capture shows ([`touch_target`]). Never power
//! a panel off: FrontBoard asserts when a foldable panel is missing at
//! SpringBoard launch.

use super::assets;
use crate::error::{EmulatorError, ErrorCode};
use crate::ios::simctl::Simctl;
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The device type (Xcode 27.2; needs an iOS 27.1 or later runtime).
pub const DEVICE_TYPE: &str = "com.apple.CoreSimulator.SimDeviceType.iPhone-Duo";
/// The oldest runtime the device type accepts.
pub const MIN_RUNTIME: &str = "27.1";

/// Panel pixel sizes (portrait).
pub const COVER_SIZE: (u32, u32) = (1398, 2034);
pub const INNER_SIZE: (u32, u32) = (2007, 2853);
/// The Duo's own integrated screen registrations, with SimulatorHID's mask
/// (the touch target id for each panel).
pub const COVER_TARGET: u32 = 0x4000_0001;
pub const INNER_TARGET: u32 = 0x4000_0003;

/// How long the guest has to acknowledge a command.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
/// A pose change sweeps the hinge over this long.
pub const SWEEP_MS: u32 = 300;

/// A named hinge angle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pose {
    pub name: &'static str,
    pub hinge_degrees: f64,
}

/// The presets, closed to open.
pub const POSES: [Pose; 5] = [
    Pose {
        name: "closed",
        hinge_degrees: 0.0,
    },
    Pose {
        name: "tent",
        hinge_degrees: 80.0,
    },
    Pose {
        name: "tabletop",
        hinge_degrees: 100.0,
    },
    Pose {
        name: "book",
        hinge_degrees: 130.0,
    },
    Pose {
        name: "open",
        hinge_degrees: 180.0,
    },
];

/// Every preset pose.
pub fn poses() -> &'static [Pose] {
    &POSES
}

/// A preset by name (`cover` is closed; `inner`, `flat` and `openflat` are
/// open).
pub fn pose(name: &str) -> Option<Pose> {
    let name = name.trim().to_ascii_lowercase();
    let name = match name.as_str() {
        "cover" => "closed",
        "inner" | "flat" | "openflat" => "open",
        other => other,
    };
    POSES.iter().copied().find(|p| p.name == name)
}

/// Whether a simulator's device type is the iPhone Duo.
pub fn is_duo(device_type_identifier: &str) -> bool {
    device_type_identifier == DEVICE_TYPE
}

/// The touch target for a captured panel of `width` x `height` pixels
/// (either orientation); `None` for any other screen.
pub fn touch_target(width: u32, height: u32) -> Option<u32> {
    let size = (width.min(height), width.max(height));
    if size == COVER_SIZE {
        Some(COVER_TARGET)
    } else if size == INNER_SIZE {
        Some(INNER_TARGET)
    } else {
        None
    }
}

/// The guest command that moves the hinge to `to`: an eased sweep from the
/// last known angle, or a jump when none is known.
pub fn hinge_command(from: Option<f64>, to: f64) -> String {
    match from {
        Some(from) if from != to => format!("sweep {from} {to} {SWEEP_MS}"),
        _ => format!("angle {to}"),
    }
}

/// The guest command for a screen orientation (1 portrait, 2 upside down,
/// 3 landscape left, 4 landscape right).
pub fn orientation_command(orientation: u32) -> Result<String, EmulatorError> {
    if (1..=4).contains(&orientation) {
        Ok(format!("orientation {orientation}"))
    } else {
        Err(EmulatorError::invalid_argument(
            "orientation is 1 (portrait), 2 (upside down), 3 (landscape left) or 4 (landscape right).",
        ))
    }
}

fn check_angle(degrees: f64) -> Result<(), EmulatorError> {
    if degrees.is_finite() && (0.0..=180.0).contains(&degrees) {
        Ok(())
    } else {
        Err(EmulatorError::invalid_argument(
            "The hinge angle is between 0 and 180 degrees.",
        ))
    }
}

/// One running guest service.
struct Bridge {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    angle: Option<f64>,
}

impl Bridge {
    fn start(simctl: &Simctl, udid: &str) -> Result<Bridge, EmulatorError> {
        let program = assets::DUO.ensure_installed()?;
        let mut child = Command::new(&simctl.xcrun)
            .arg("simctl")
            .arg("spawn")
            .arg(udid)
            .arg(&program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| {
                EmulatorError::new(
                    ErrorCode::HelperFailed,
                    format!("Could not start the iPhone Duo service: {err}."),
                )
            })?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        Ok(Bridge {
            child,
            stdin,
            stdout,
            angle: None,
        })
    }

    /// Sends one line and waits for `OK`.
    fn send(&mut self, line: &str) -> Result<(), EmulatorError> {
        let failed = |what: String| EmulatorError::new(ErrorCode::HelperFailed, what);
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|err| failed(format!("The iPhone Duo service stopped: {err}.")))?;
        let reply = read_line(&mut self.stdout, REPLY_TIMEOUT)
            .map_err(|err| failed(format!("The iPhone Duo service did not answer: {err}.")))?;
        if reply == "OK" {
            Ok(())
        } else {
            Err(failed(format!(
                "The iPhone Duo service refused {line:?} ({reply}); is this an iPhone Duo?"
            )))
        }
    }

    fn stop(mut self) {
        drop(self.stdin);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads one line (without its newline) within `timeout`.
fn read_line(stdout: &mut ChildStdout, timeout: Duration) -> std::io::Result<String> {
    use std::os::fd::AsRawFd;
    let deadline = Instant::now() + timeout;
    let mut line = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || line.len() > 64 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "no answer in time",
            ));
        }
        let mut fd = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as libc::c_int) };
        if ready < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if ready == 0 {
            continue;
        }
        let mut byte = [0u8; 1];
        if stdout.read(&mut byte)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the service exited",
            ));
        }
        if byte[0] == b'\n' {
            return Ok(String::from_utf8_lossy(&line).into_owned());
        }
        line.push(byte[0]);
    }
}

fn bridges() -> &'static Mutex<HashMap<String, Bridge>> {
    static BRIDGES: OnceLock<Mutex<HashMap<String, Bridge>>> = OnceLock::new();
    BRIDGES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Sends `line` (built from the last angle) to `udid`'s service, starting
/// it when needed; a failure stops the service.
fn send(
    simctl: &Simctl,
    udid: &str,
    line: impl FnOnce(Option<f64>) -> String,
    new_angle: Option<f64>,
) -> Result<(), EmulatorError> {
    let mut map = bridges().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(bridge) = map.get_mut(udid) {
        if !matches!(bridge.child.try_wait(), Ok(None)) {
            if let Some(dead) = map.remove(udid) {
                dead.stop();
            }
        }
    }
    if !map.contains_key(udid) {
        map.insert(udid.to_string(), Bridge::start(simctl, udid)?);
    }
    let bridge = map.get_mut(udid).expect("inserted above");
    let command = line(bridge.angle);
    match bridge.send(&command) {
        Ok(()) => {
            if new_angle.is_some() {
                bridge.angle = new_angle;
            }
            Ok(())
        }
        Err(err) => {
            if let Some(dead) = map.remove(udid) {
                dead.stop();
            }
            Err(err)
        }
    }
}

/// Moves `udid`'s hinge to a preset pose.
pub fn set_pose(simctl: &Simctl, udid: &str, pose: &Pose) -> Result<(), EmulatorError> {
    set_hinge_angle(simctl, udid, pose.hinge_degrees)
}

/// Moves `udid`'s hinge to `degrees` (0 closed to 180 open).
pub fn set_hinge_angle(simctl: &Simctl, udid: &str, degrees: f64) -> Result<(), EmulatorError> {
    check_angle(degrees)?;
    send(
        simctl,
        udid,
        |from| hinge_command(from, degrees),
        Some(degrees),
    )
}

/// Sets the Duo's physical orientation (its motion controller ignores the
/// PurpleWorkspace orientation event the other devices use).
pub fn set_orientation(simctl: &Simctl, udid: &str, orientation: u32) -> Result<(), EmulatorError> {
    let line = orientation_command(orientation)?;
    send(simctl, udid, |_| line, None)
}

/// The last hinge angle SOCode set on `udid`, if any.
pub fn hinge_angle(udid: &str) -> Option<f64> {
    let map = bridges().lock().unwrap_or_else(|e| e.into_inner());
    map.get(udid).and_then(|b| b.angle)
}

/// Stops `udid`'s guest service (on detach or shutdown).
pub fn stop(udid: &str) {
    let bridge = bridges()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(udid);
    if let Some(bridge) = bridge {
        bridge.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_aliases() {
        let names: Vec<_> = poses().iter().map(|p| (p.name, p.hinge_degrees)).collect();
        assert_eq!(
            names,
            [
                ("closed", 0.0),
                ("tent", 80.0),
                ("tabletop", 100.0),
                ("book", 130.0),
                ("open", 180.0)
            ]
        );
        assert_eq!(pose(" Cover ").unwrap().name, "closed");
        assert_eq!(pose("flat").unwrap().hinge_degrees, 180.0);
        assert_eq!(pose("inner").unwrap().name, "open");
        assert!(pose("half").is_none());
    }

    #[test]
    fn touch_targets_follow_the_panel_size() {
        assert_eq!(touch_target(1398, 2034), Some(COVER_TARGET));
        assert_eq!(touch_target(2034, 1398), Some(COVER_TARGET));
        assert_eq!(touch_target(2007, 2853), Some(INNER_TARGET));
        assert_eq!(touch_target(1206, 2622), None);
        assert!(is_duo(DEVICE_TYPE));
        assert!(!is_duo("com.apple.CoreSimulator.SimDeviceType.iPhone-17"));
    }

    #[test]
    fn commands() {
        assert_eq!(hinge_command(None, 90.0), "angle 90");
        assert_eq!(hinge_command(Some(90.0), 90.0), "angle 90");
        assert_eq!(hinge_command(Some(0.0), 130.0), "sweep 0 130 300");
        assert_eq!(hinge_command(Some(12.5), 180.0), "sweep 12.5 180 300");
        assert_eq!(orientation_command(3).unwrap(), "orientation 3");
        assert_eq!(
            orientation_command(0).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert!(check_angle(180.0).is_ok());
        assert!(check_angle(180.1).is_err());
        assert!(check_angle(f64::NAN).is_err());
    }
}
