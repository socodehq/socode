//! Stable error codes for the mobile emulator (D16 in task.md).
//!
//! Every failure an agent or the tab sees is an [`EmulatorError`]: a code from
//! [`ErrorCode`] and a sentence. It displays as `"<code>: <sentence>"`, the
//! format of the browser tools' errors, so the bridge passes it through.

use serde::{Deserialize, Serialize};
use std::fmt;

/// The codes agents may rely on. Never rename one; add new ones instead.
/// Serializes as its wire form (`"emulator_no_active"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    /// The feature is turned off in Settings (F3).
    Disabled,
    /// A tool the platform needs is missing (not macOS for iOS, Xcode,
    /// simctl, Android SDK, adb, the emulator package); says what and how to
    /// fix it (A12).
    SetupMissing,
    /// The worktree has no attached device.
    NoActive,
    /// An explicit `device` is not this worktree's active device.
    NotAttached,
    /// The selector matches nothing, or no device exists.
    DeviceNotFound,
    /// Listed but unavailable (missing runtime, unauthorized adb).
    DeviceUnavailable,
    /// The device did not finish booting in time (retryable).
    BootTimeout,
    /// The helper or stream failed to start or died, the framebuffer is
    /// missing after a reboot, or the scrcpy jar is invalid.
    HelperFailed,
    /// Retry shortly: accessibility warming up, stream not sized yet, still
    /// booting.
    NotReady,
    /// Xcode's Device Hub blocks simulator input (F1).
    InputBlocked,
    /// The user is driving the device (C7); the message says when control
    /// returns.
    UserControl,
    /// A capability or button this platform does not have.
    Unsupported,
    /// A newer attach for the worktree replaced this one.
    AttachSuperseded,
    /// The worktree went away during the attach.
    WorkspaceChanged,
    /// Schema or range errors in a tool's arguments.
    InvalidArgument,
    /// adb, simctl, install, launch or uiautomator failed; carries the last
    /// 4 KiB of stderr.
    CommandFailed,
    /// The tool exceeded its time limit.
    Timeout,
}

impl ErrorCode {
    /// Every code, in the order of the table in task.md.
    pub const ALL: [ErrorCode; 17] = [
        ErrorCode::Disabled,
        ErrorCode::SetupMissing,
        ErrorCode::NoActive,
        ErrorCode::NotAttached,
        ErrorCode::DeviceNotFound,
        ErrorCode::DeviceUnavailable,
        ErrorCode::BootTimeout,
        ErrorCode::HelperFailed,
        ErrorCode::NotReady,
        ErrorCode::InputBlocked,
        ErrorCode::UserControl,
        ErrorCode::Unsupported,
        ErrorCode::AttachSuperseded,
        ErrorCode::WorkspaceChanged,
        ErrorCode::InvalidArgument,
        ErrorCode::CommandFailed,
        ErrorCode::Timeout,
    ];

    /// The wire form, e.g. `emulator_no_active`.
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Disabled => "emulator_disabled",
            ErrorCode::SetupMissing => "emulator_setup_missing",
            ErrorCode::NoActive => "emulator_no_active",
            ErrorCode::NotAttached => "emulator_not_attached",
            ErrorCode::DeviceNotFound => "emulator_device_not_found",
            ErrorCode::DeviceUnavailable => "emulator_device_unavailable",
            ErrorCode::BootTimeout => "emulator_boot_timeout",
            ErrorCode::HelperFailed => "emulator_helper_failed",
            ErrorCode::NotReady => "emulator_not_ready",
            ErrorCode::InputBlocked => "emulator_input_blocked",
            ErrorCode::UserControl => "emulator_user_control",
            ErrorCode::Unsupported => "emulator_unsupported",
            ErrorCode::AttachSuperseded => "emulator_attach_superseded",
            ErrorCode::WorkspaceChanged => "emulator_workspace_changed",
            ErrorCode::InvalidArgument => "emulator_invalid_argument",
            ErrorCode::CommandFailed => "emulator_command_failed",
            ErrorCode::Timeout => "emulator_timeout",
        }
    }

    /// The code for a wire form, `None` for anything else.
    pub fn parse(code: &str) -> Option<ErrorCode> {
        ErrorCode::ALL.into_iter().find(|c| c.as_str() == code)
    }

    /// Whether the same call may succeed if retried a little later.
    pub const fn retryable(self) -> bool {
        matches!(
            self,
            ErrorCode::BootTimeout
                | ErrorCode::NotReady
                | ErrorCode::UserControl
                | ErrorCode::Timeout
        )
    }
}

impl Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ErrorCode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        ErrorCode::parse(&code)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown error code {code:?}")))
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A failure with a stable code and a sentence for the reader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmulatorError {
    pub code: ErrorCode,
    pub message: String,
}

impl EmulatorError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        EmulatorError {
            code,
            message: message.into(),
        }
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        EmulatorError::new(ErrorCode::InvalidArgument, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        EmulatorError::new(ErrorCode::Unsupported, message)
    }

    /// `emulator_disabled` with the sentence F3 fixes.
    pub fn disabled() -> Self {
        EmulatorError::new(
            ErrorCode::Disabled,
            "Mobile emulator is turned off in Settings → Mobile Emulator.",
        )
    }

    /// `emulator_no_active` with the hint to attach first.
    pub fn no_active() -> Self {
        EmulatorError::new(
            ErrorCode::NoActive,
            "This worktree has no attached device; call emulator_attach first.",
        )
    }

    /// `emulator_command_failed` keeping only the last 4 KiB of `stderr`
    /// (cut on a character boundary).
    pub fn command_failed(what: &str, stderr: &str) -> Self {
        const KEEP: usize = 4096;
        let stderr = stderr.trim();
        let tail = if stderr.len() > KEEP {
            let mut start = stderr.len() - KEEP;
            while !stderr.is_char_boundary(start) {
                start += 1;
            }
            &stderr[start..]
        } else {
            stderr
        };
        if tail.is_empty() {
            EmulatorError::new(ErrorCode::CommandFailed, format!("{what} failed."))
        } else {
            EmulatorError::new(ErrorCode::CommandFailed, format!("{what} failed: {tail}"))
        }
    }
}

impl fmt::Display for EmulatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for EmulatorError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_code_colon_sentence() {
        let err = EmulatorError::new(ErrorCode::NoActive, "Call emulator_attach first.");
        assert_eq!(
            err.to_string(),
            "emulator_no_active: Call emulator_attach first."
        );
        assert_eq!(
            EmulatorError::disabled().to_string(),
            "emulator_disabled: Mobile emulator is turned off in Settings → Mobile Emulator."
        );
    }

    #[test]
    fn every_code_round_trips() {
        for code in ErrorCode::ALL {
            assert!(code.as_str().starts_with("emulator_"));
            assert_eq!(ErrorCode::parse(code.as_str()), Some(code));
            let json = serde_json::to_string(&code).unwrap();
            assert_eq!(json, format!("\"{}\"", code.as_str()));
            assert_eq!(serde_json::from_str::<ErrorCode>(&json).unwrap(), code);
        }
        assert_eq!(ErrorCode::parse("emulator_nope"), None);
        let mut names: Vec<_> = ErrorCode::ALL.iter().map(|c| c.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), ErrorCode::ALL.len());
    }

    #[test]
    fn command_failed_keeps_the_stderr_tail() {
        let long = format!("{}ş{}", "a".repeat(5000), "b".repeat(4094));
        let err = EmulatorError::command_failed("adb install", &long);
        assert_eq!(err.code, ErrorCode::CommandFailed);
        let tail = err.message.strip_prefix("adb install failed: ").unwrap();
        assert!(tail.len() <= 4096);
        assert!(tail.ends_with('b'));
        assert_eq!(
            EmulatorError::command_failed("simctl boot", "  ").message,
            "simctl boot failed."
        );
    }
}
