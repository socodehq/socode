//! What the emulator tab says (task.md, "UI copy"): Orca's sentences with
//! SOCode's names, kept in one place so the view and its tests agree.

use socode_emulator::contract::{Device, DeviceState, Platform};
use socode_emulator::hub_api::{PlatformSetup, SelectionRequired, SessionState, SessionView};
use socode_emulator::{EmulatorError, ErrorCode};

pub(crate) const TITLE: &str = "Mobile Emulator";
pub(crate) const STARTING: &str = "Starting\u{2026}";
pub(crate) const SHUTTING_DOWN: &str = "Shutting down\u{2026}";

pub(crate) const CONNECTED: &str = "Connected";
pub(crate) const WORKING: &str = "Working\u{2026}";
pub(crate) const NOT_CONNECTED: &str = "Not connected";

pub(crate) const NO_EMULATOR: &str = "No emulator connected";
pub(crate) const CONNECTING: &str = "Connecting emulator\u{2026}";
pub(crate) const DISCONNECTED: &str = "Stream disconnected";
pub(crate) const PREVIEW: &str = "Emulator preview";

pub(crate) const SCREEN: &str = "Emulator screen";
pub(crate) const SCREEN_CAPTURED: &str =
    "Emulator screen, keyboard captured. Press Escape to release.";
pub(crate) const CAPTURE_HINT: &str = "Typing goes to the device. Press Escape to release.";
pub(crate) const CAPTURE_HINT_SETTINGS: &str = "In the emulator tab, click the screen or press Enter to type into the device; Escape gives the keyboard back, and \u{2318}V pastes.";

pub(crate) const CHOOSE: &str = "Choose emulator";
pub(crate) const SEARCH: &str = "Search devices\u{2026}";
pub(crate) const NO_MATCH: &str = "No matching devices";
pub(crate) const RUNTIME_UNAVAILABLE: &str = "Runtime unavailable";
pub(crate) const RECENT: &str = "Recent";
pub(crate) const UNAVAILABLE: &str = "Unavailable";
pub(crate) const LOOKING: &str = "Looking for devices\u{2026}";
pub(crate) const CURRENT_DEVICE: &str = "Current device";

pub(crate) const LIST_FAILED: &str = "Could not list emulator devices.";
pub(crate) const START_FAILED: &str = "Could not start the emulator. Make sure Xcode (iOS) or Android Studio (Android) is set up, then try another device.";
pub(crate) const SHUTDOWN_FAILED: &str =
    "Could not shut down the emulator. Try again, or stop it from your emulator manager.";
pub(crate) const NO_DEVICES: &str = "No emulator devices found. Add an iOS Simulator in Xcode, or an Android Virtual Device in Android Studio.";
pub(crate) const DISABLED: &str =
    "The mobile emulator is turned off. Turn it on in Settings \u{2192} Mobile Emulator.";
pub(crate) const NO_FRAMES: &str = "The emulator stream sent no frames.";

/// D20's confirmation in the Device Hub notice (the backend's sentence).
pub(crate) const REPAIR_CONFIRMATION: &str =
    "Repair input? This restarts the simulator's home screen and closes running apps.";
pub(crate) const REPAIRING: &str = "Repairing input\u{2026}";
/// System Settings > Privacy & Security > Accessibility.
pub(crate) const ACCESSIBILITY_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

/// The line above the screen when the tab must ask for a device (A24).
pub(crate) fn selection_message(reason: SelectionRequired) -> &'static str {
    match reason {
        SelectionRequired::Missing => {
            "The saved device is no longer on this computer. Choose another device."
        }
        SelectionRequired::Unavailable => {
            "The saved device runtime is unavailable. Choose another device or install its runtime."
        }
        SelectionRequired::Ask => "Choose a device to open.",
        SelectionRequired::FirstUse => {
            "Choose your first device. SOCode will remember successful selections on this computer."
        }
    }
}

/// An attach failure as the tab shows it: the hub's own sentence, which says
/// what failed (an AVD's last output, a missing SDK, a folder that is gone),
/// and Orca's general one only when the hub gave none.
pub(crate) fn attach_error(error: &EmulatorError) -> String {
    match error.code {
        ErrorCode::Disabled => DISABLED.into(),
        _ if !error.message.trim().is_empty() => error.message.trim().to_string(),
        _ => START_FAILED.into(),
    }
}

/// "Running", "Starting" or "Stopped" for the picker's second line.
pub(crate) fn state_word(state: DeviceState) -> &'static str {
    match state {
        DeviceState::Booted => "Running",
        DeviceState::Booting => "Starting",
        DeviceState::Shutdown => "Stopped",
        DeviceState::Unavailable => RUNTIME_UNAVAILABLE,
    }
}

/// "iOS 27.2", "Android 16 · API 36", or the platform alone.
pub(crate) fn description(device: &Device) -> String {
    let os = device.os_version.as_deref().map(str::trim).unwrap_or("");
    let base = match device.platform {
        // Simulators report "iOS 27.2" already; keep a bare number readable.
        Platform::Ios if os.is_empty() => "iOS".to_string(),
        Platform::Ios if os.starts_with("iOS") || os.starts_with("iPadOS") => os.to_string(),
        Platform::Ios => format!("iOS {os}"),
        Platform::Android if os.is_empty() => "Android".to_string(),
        Platform::Android => format!("Android {os}"),
    };
    match device.api_level {
        Some(api) if device.platform == Platform::Android => format!("{base} \u{b7} API {api}"),
        _ => base,
    }
}

/// The picker's second line and the build for its tooltip: "iOS 27.0" and
/// "24A434" from simctl's "iOS 27.0 (24A434)".
pub(crate) fn os_and_build(device: &Device) -> (String, Option<String>) {
    let full = description(device);
    if device.platform == Platform::Ios
        && let Some(open) = full.rfind(" (")
        && full.ends_with(')')
    {
        let build = full[open + 2..full.len() - 1].trim();
        if !build.is_empty() && !build.contains(' ') {
            return (full[..open].to_string(), Some(build.to_string()));
        }
    }
    (full, None)
}

/// The muted line under a platform's header when it lists no device: what
/// is missing, pointing to the settings page (A12), or where devices come
/// from.
pub(crate) fn platform_note(platform: Platform, setup: Option<&PlatformSetup>) -> String {
    use socode_emulator::contract::SetupProblemKind as Kind;
    const SETTINGS: &str = "See Settings \u{2192} Mobile Emulator.";
    if let Some(problem) = setup.and_then(|s| s.problem.as_ref()) {
        let what = match problem.kind {
            Kind::IosRuntime => "No iOS runtime installed.",
            Kind::Xcode => "Xcode is not installed.",
            Kind::AndroidSdk => "No Android SDK found.",
            Kind::Adb => "The Android SDK has no adb.",
            _ => match platform {
                Platform::Ios => "The iOS Simulator is not set up.",
                Platform::Android => "Android is not set up.",
            },
        };
        return format!("{what} {SETTINGS}");
    }
    if setup.is_some_and(|s| s.list_error.is_some()) {
        return format!("Could not list {} devices.", platform.label());
    }
    match platform {
        Platform::Ios => "No iOS simulators. Add one in Xcode.".into(),
        Platform::Android => "No Android devices. Add a virtual device in Android Studio.".into(),
    }
}

/// The toolbar's state next to the device name.
pub(crate) fn status(session: Option<&SessionView>, busy: bool) -> &'static str {
    if busy {
        return WORKING;
    }
    match session.map(|s| s.state) {
        Some(SessionState::Live) => CONNECTED,
        Some(SessionState::Starting) => WORKING,
        _ => NOT_CONNECTED,
    }
}

/// "You have control · gives back in 12s" or "Agent is driving".
pub(crate) fn control_line(session: &SessionView) -> Option<String> {
    if let Some(left) = session.user_control {
        let secs = left.as_secs_f32().ceil().max(1.) as u64;
        return Some(format!("You have control \u{b7} gives back in {secs}s"));
    }
    session
        .agent_active
        .then(|| "Agent \u{b7} driving this device".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_emulator::contract::{DeviceId, DeviceKind, Orientation};
    use std::path::PathBuf;
    use std::time::Duration;

    fn device(platform: Platform, os: Option<&str>, api: Option<u32>) -> Device {
        Device {
            platform,
            id: DeviceId::new("id"),
            name: "Phone".into(),
            kind: DeviceKind::Simulator,
            state: DeviceState::Booted,
            unavailable_reason: None,
            os_version: os.map(Into::into),
            api_level: api,
            runtime_id: None,
            last_used_at: None,
            form_factor: Default::default(),
        }
    }

    #[test]
    fn descriptions_name_the_os_and_api_level() {
        assert_eq!(
            description(&device(Platform::Ios, Some("iOS 27.2"), None)),
            "iOS 27.2"
        );
        assert_eq!(
            description(&device(Platform::Ios, Some("27.2"), None)),
            "iOS 27.2"
        );
        assert_eq!(
            description(&device(Platform::Android, Some("16"), Some(36))),
            "Android 16 \u{b7} API 36"
        );
        assert_eq!(
            description(&device(Platform::Android, None, None)),
            "Android"
        );
    }

    #[test]
    fn the_build_leaves_the_line_for_the_tooltip() {
        assert_eq!(
            os_and_build(&device(Platform::Ios, Some("iOS 27.0 (24A434)"), None)),
            ("iOS 27.0".to_string(), Some("24A434".to_string()))
        );
        assert_eq!(
            os_and_build(&device(Platform::Ios, Some("iOS 27.0"), None)),
            ("iOS 27.0".to_string(), None)
        );
        assert_eq!(
            os_and_build(&device(Platform::Android, Some("16"), Some(36))),
            ("Android 16 \u{b7} API 36".to_string(), None)
        );
    }

    #[test]
    fn platform_notes_point_to_the_settings() {
        use socode_emulator::contract::{SetupProblem, SetupProblemKind};
        let setup = PlatformSetup {
            platform: Platform::Android,
            ok: false,
            problem: Some(SetupProblem::new(SetupProblemKind::AndroidSdk, "x")),
            list_error: None,
        };
        assert_eq!(
            platform_note(Platform::Android, Some(&setup)),
            "No Android SDK found. See Settings \u{2192} Mobile Emulator."
        );
        assert!(platform_note(Platform::Ios, None).contains("Xcode"));
    }

    #[test]
    fn status_follows_the_session() {
        let mut session = SessionView {
            worktree: PathBuf::from("/w"),
            device: DeviceId::new("d"),
            name: "iPhone".into(),
            platform: Platform::Ios,
            state: SessionState::Live,
            orientation: Orientation::Portrait,
            kind: DeviceKind::Simulator,
            screen: None,
            booted_by_socode: false,
            shared_with: 0,
            user_control: None,
            agent_active: false,
            input_blocked: None,
        };
        assert_eq!(status(Some(&session), false), CONNECTED);
        assert_eq!(status(Some(&session), true), WORKING);
        assert_eq!(status(None, false), NOT_CONNECTED);
        assert_eq!(control_line(&session), None);
        session.agent_active = true;
        assert!(control_line(&session).unwrap().starts_with("Agent"));
        session.user_control = Some(Duration::from_millis(11_200));
        assert_eq!(
            control_line(&session).unwrap(),
            "You have control \u{b7} gives back in 12s"
        );
        session.state = SessionState::Disconnected;
        assert_eq!(status(Some(&session), false), NOT_CONNECTED);
    }

    #[test]
    fn errors_keep_the_hubs_sentence_and_fall_back_to_orcas() {
        let setup = EmulatorError::new(ErrorCode::SetupMissing, "Install Xcode.");
        assert_eq!(attach_error(&setup), "Install Xcode.");
        // Every code keeps its sentence: a removed worktree used to read
        // only as "Could not start the emulator".
        let gone = EmulatorError::new(
            ErrorCode::WorkspaceChanged,
            "The folder of this emulator (/x) no longer exists.",
        );
        assert_eq!(attach_error(&gone), gone.message);
        let other = EmulatorError::new(ErrorCode::InvalidArgument, "bad selector");
        assert_eq!(attach_error(&other), "bad selector");
        let silent = EmulatorError::new(ErrorCode::HelperFailed, " ");
        assert_eq!(attach_error(&silent), START_FAILED);
        assert_eq!(attach_error(&EmulatorError::disabled()), DISABLED);
    }
}
