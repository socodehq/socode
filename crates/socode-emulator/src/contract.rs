//! The backend contract every platform implements, and the frame and input
//! channels the emulator tab uses ("Backend contract" in task.md).
//!
//! Backends are blocking and `Send + Sync`; the hub calls them on background
//! threads and holds all per-worktree state. Frozen by P0: change it only
//! additively, with a note in task.md's Progress log.

use crate::error::{EmulatorError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Devices

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub const ALL: [Platform; 2] = [Platform::Ios, Platform::Android];

    pub const fn as_str(self) -> &'static str {
        match self {
            Platform::Ios => "ios",
            Platform::Android => "android",
        }
    }

    /// What people read: "iOS", "Android".
    pub const fn label(self) -> &'static str {
        match self {
            Platform::Ios => "iOS",
            Platform::Android => "Android",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Opaque: simulator UDID, adb serial, or "avd:<name>" for an AVD that is not running.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

impl DeviceId {
    pub const AVD_PREFIX: &'static str = "avd:";

    pub fn new(id: impl Into<String>) -> Self {
        DeviceId(id.into())
    }

    /// The id of an AVD that is not running.
    pub fn avd(name: &str) -> Self {
        DeviceId(format!("{}{name}", Self::AVD_PREFIX))
    }

    /// The AVD name when this names an AVD that is not running.
    pub fn avd_name(&self) -> Option<&str> {
        self.0.strip_prefix(Self::AVD_PREFIX)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for DeviceId {
    fn from(value: &str) -> Self {
        DeviceId(value.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    /// An iOS Simulator.
    Simulator,
    /// An Android Virtual Device that is not running.
    Avd,
    /// A running Android emulator.
    Emulator,
    /// A phone or tablet over USB or Wi-Fi (Android only for now).
    Physical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    Shutdown,
    /// Booting, shutting down, or an adb device that is `offline`.
    Booting,
    Booted,
    /// Will not work until the user fixes something; see `unavailable_reason`.
    Unavailable,
}

/// Phone or tablet, from the device type (round 2, R1/R2): iOS from the
/// device type's `productFamily`, Android from `ro.build.characteristics`
/// or the AVD's config. `Unknown` makes the UI fall back to name rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFactor {
    Phone,
    Tablet,
    #[default]
    Unknown,
}

impl FormFactor {
    pub const fn as_str(self) -> &'static str {
        match self {
            FormFactor::Phone => "phone",
            FormFactor::Tablet => "tablet",
            FormFactor::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub platform: Platform,
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub state: DeviceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    /// "iOS 26.0"; Android `ro.build.version.release`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    /// Android only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_level: Option<u32>,
    /// iOS runtime key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_id: Option<String>,
    /// RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<String>,
    /// Phone or tablet (added in round 2; `unknown` when the backend could
    /// not tell).
    #[serde(default)]
    pub form_factor: FormFactor,
}

impl Device {
    pub fn is_booted(&self) -> bool {
        self.state == DeviceState::Booted
    }

    pub fn is_available(&self) -> bool {
        self.state != DeviceState::Unavailable
    }
}

/// What a backend can do; a missing capability answers `emulator_unsupported`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub install: bool,
    pub launch: bool,
    pub permissions: bool,
    pub accessibility: bool,
    pub logs: bool,
    pub open_url: bool,
    pub rotate: bool,
    pub screenshot_fallback: bool,
}

impl Capabilities {
    pub const ALL: Capabilities = Capabilities {
        install: true,
        launch: true,
        permissions: true,
        accessibility: true,
        logs: true,
        open_url: true,
        rotate: true,
        screenshot_fallback: true,
    };
}

/// What is missing on this Mac for a platform (A12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupProblemKind {
    /// iOS needs macOS.
    NotMacos,
    /// No full Xcode (or only the Command Line Tools).
    Xcode,
    /// `xcrun simctl` cannot be found or run.
    Simctl,
    /// No iOS Simulator runtime is installed.
    IosRuntime,
    /// This Xcode changed private simulator APIs SOCode needs (F6).
    PrivateApis,
    /// No Android SDK folder found.
    AndroidSdk,
    /// The SDK has no `platform-tools/adb`.
    Adb,
    /// The SDK has no `emulator` package.
    EmulatorPackage,
    /// No devices exist (no simulators, no AVDs and nothing connected).
    NoDevices,
}

/// One setup problem with the sentence the user reads (what and how to fix).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupProblem {
    pub kind: SetupProblemKind,
    pub message: String,
    /// Names of what is missing, e.g. private API names for `PrivateApis`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl SetupProblem {
    pub fn new(kind: SetupProblemKind, message: impl Into<String>) -> Self {
        SetupProblem {
            kind,
            message: message.into(),
            missing: Vec::new(),
        }
    }

    /// The error a tool answers while this problem stands.
    pub fn to_error(&self) -> EmulatorError {
        EmulatorError::new(ErrorCode::SetupMissing, self.message.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Availability {
    pub available: bool,
    pub problem: Option<SetupProblem>,
    pub sdk_path: Option<PathBuf>,
    pub devices: Vec<Device>,
}

// ---------------------------------------------------------------------------
// Sessions

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamKind {
    /// Decision 5: the helper sends the framebuffer IOSurface over Mach.
    IosSurface { helper_pid: u32, service: String },
    /// Decision 6: scrcpy-server's H.264 stream through an adb forward.
    Scrcpy {
        local_port: u16,
        socket_name: String,
    },
    /// L4 (added in round 2): a physical iPhone's screen through an
    /// AVFoundation screen capture device over USB, in SOCode's process.
    ScreenCapture { udid: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub device: DeviceId,
    pub platform: Platform,
    pub stream: StreamKind,
    /// The device was shut down before SOCode booted it (or SOCode launched
    /// the AVD); only such devices are shut down when nobody uses them.
    pub booted_by_socode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootOutcome {
    /// The running device's id (an AVD's serial once it runs).
    pub device: DeviceId,
    pub booted_by_socode: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopScope {
    pub helper_pid: Option<u32>,
    /// Also stop helpers left over from a crash (A8).
    pub include_orphaned: bool,
}

// ---------------------------------------------------------------------------
// Input

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Begin,
    Move,
    End,
}

/// A touch at normalized coordinates (0..1 from the top-left of the screen
/// as shown, after rotation).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TouchPoint {
    pub phase: Phase,
    pub x: f64,
    pub y: f64,
    /// iOS only: 0 none, 1 left, 2 top, 3 bottom (home indicator), 4 right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<u8>,
}

impl TouchPoint {
    pub const EDGE_NONE: u8 = 0;
    pub const EDGE_LEFT: u8 = 1;
    pub const EDGE_TOP: u8 = 2;
    pub const EDGE_BOTTOM: u8 = 3;
    pub const EDGE_RIGHT: u8 = 4;

    pub fn new(phase: Phase, x: f64, y: f64) -> Self {
        TouchPoint {
            phase,
            x,
            y,
            edge: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Portrait,
    PortraitUpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl Orientation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Orientation::Portrait => "portrait",
            Orientation::PortraitUpsideDown => "portrait_upside_down",
            Orientation::LandscapeLeft => "landscape_left",
            Orientation::LandscapeRight => "landscape_right",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Home,
    Back,
    Recents,
    Power,
    Lock,
    SideButton,
    Siri,
    VolumeUp,
    VolumeDown,
    SwipeHome,
    Enter,
    Tab,
    Backspace,
    ForwardDelete,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    LineHome,
    LineEnd,
}

impl Button {
    pub const ALL: [Button; 22] = [
        Button::Home,
        Button::Back,
        Button::Recents,
        Button::Power,
        Button::Lock,
        Button::SideButton,
        Button::Siri,
        Button::VolumeUp,
        Button::VolumeDown,
        Button::SwipeHome,
        Button::Enter,
        Button::Tab,
        Button::Backspace,
        Button::ForwardDelete,
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
        Button::PageUp,
        Button::PageDown,
        Button::LineHome,
        Button::LineEnd,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Button::Home => "home",
            Button::Back => "back",
            Button::Recents => "recents",
            Button::Power => "power",
            Button::Lock => "lock",
            Button::SideButton => "side_button",
            Button::Siri => "siri",
            Button::VolumeUp => "volume_up",
            Button::VolumeDown => "volume_down",
            Button::SwipeHome => "swipe_home",
            Button::Enter => "enter",
            Button::Tab => "tab",
            Button::Backspace => "backspace",
            Button::ForwardDelete => "forward_delete",
            Button::Up => "up",
            Button::Down => "down",
            Button::Left => "left",
            Button::Right => "right",
            Button::PageUp => "page_up",
            Button::PageDown => "page_down",
            Button::LineHome => "line_home",
            Button::LineEnd => "line_end",
        }
    }

    /// A button by its name or one of the aliases agents use (D6, D18):
    /// `app_switcher`, `app_switch`, `overview`, `recent` for recents;
    /// `dpad_up` and friends for the arrows; `move_home` and `move_end` for
    /// the line keys; `volup`, `voldown`; `delete` for forward delete.
    /// Case and `-` versus `_` do not matter.
    pub fn parse(name: &str) -> Option<Button> {
        let name = name.trim().to_ascii_lowercase().replace('-', "_");
        if let Some(button) = Button::ALL.into_iter().find(|b| b.as_str() == name) {
            return Some(button);
        }
        Some(match name.as_str() {
            "app_switcher" | "app_switch" | "overview" | "recent" => Button::Recents,
            "side" => Button::SideButton,
            "volup" => Button::VolumeUp,
            "voldown" => Button::VolumeDown,
            "return" => Button::Enter,
            "delete" | "forward_del" => Button::ForwardDelete,
            "dpad_up" => Button::Up,
            "dpad_down" => Button::Down,
            "dpad_left" => Button::Left,
            "dpad_right" => Button::Right,
            "move_home" => Button::LineHome,
            "move_end" => Button::LineEnd,
            "pageup" => Button::PageUp,
            "pagedown" => Button::PageDown,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOp {
    Grant,
    Revoke,
    Reset,
}

// ---------------------------------------------------------------------------
// Reading the device

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogQuery {
    pub lines: u32,
    pub app: Option<String>,
    /// V, D, I, W or E.
    pub min_level: Option<char>,
    /// iOS: how far back `log show` looks.
    pub since: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub message: String,
}

fn is_true(value: &bool) -> bool {
    *value
}

fn default_true() -> bool {
    true
}

/// One accessibility element; frames are normalized like touches (D8).
/// Empty `label` and `value`, and `enabled` when true, are left out of JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxNode {
    pub role: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clickable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<bool>,
    pub frame: NormFrame,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<AxNode>,
    /// Children were cut by the node budget.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NormFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// An encoded image (PNG or JPEG).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Image {
    pub mime: &'static str,
    #[serde(skip)]
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

// ---------------------------------------------------------------------------
// Platform actions (added by P6)

/// A platform call beyond the shared ones (D20-D23, D25, D26), reached
/// through `emulator_app`, `emulator_button` and `emulator_repair_input`.
/// A backend answers `emulator_unsupported` for actions its platform lacks.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceAction {
    /// D22: the app in front, `{app, pid}`.
    FrontmostApp,
    /// D26: the apps the user installed, `{apps: [{app, name?, version?}]}`.
    ListApps,
    /// Stop a running app (Android `am force-stop`, iOS `simctl terminate`).
    Terminate { app: String },
    /// D26 (Android): clear an app's data.
    ClearData { app: String },
    /// D26: remove an app.
    Uninstall { app: String },
    /// D23 (iOS): deliver a push payload (a JSON object with `aps`).
    Push {
        app: String,
        payload: serde_json::Value,
    },
    /// D21 (iOS): Debug > Simulate Memory Warning.
    MemoryWarning,
    /// C11, D21 (iOS): show or hide the software keyboard.
    SoftwareKeyboard,
    /// D25 (Android): the notification shade, quick settings, collapse.
    Panel(PanelAction),
    /// D20 (iOS): clear Device Hub's hold on input and restart the
    /// simulator's backboardd (closes running apps). Callers confirm first.
    RepairInput,
    /// L2 (added in round 2): record the screen into `path`, an `.mp4`
    /// inside the project. Android writes 3-minute segments beside it
    /// (`<stem>-2.mp4`, ...). Answers [`RecordingState`] as JSON.
    StartRecording { path: PathBuf },
    /// L2: stop and finalize the device's recording: `{paths, duration_s}`.
    StopRecording,
    /// L3: the command line of a continuous log stream, `{argv, title}`;
    /// `pid` keeps one process's lines.
    LogStream { pid: Option<u32> },
    /// L7 (Android): change what is given and answer the audio state.
    Audio(AudioChange),
    /// L7 (Android): the displays and the one shown, `{displays,
    /// display_id}`.
    Displays,
    /// L7 (Android): show and drive another display.
    SetDisplay(u32),
    /// L6 (iOS): the simulator's accessibility settings, after setting
    /// `change` (key, value) when given.
    AccessibilitySettings { change: Option<(String, String)> },
    /// L1 (iOS): camera fixture injection.
    Camera(CameraAction),
    /// L5 (iOS, iPhone Duo): the hinge, set to a named pose or an angle
    /// when given; `{poses, hinge_degrees}`.
    Pose {
        name: Option<String>,
        hinge_degrees: Option<f64>,
    },
    /// L4 (physical iPhone): what devicectl says about it.
    DeviceInfo,
}

/// L7: an audio change; `None` keeps the current choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    /// `auto`, `output` or `playback`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl AudioChange {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none() && self.muted.is_none() && self.source.is_none()
    }
}

/// L1: what an injected simulator camera shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "path", rename_all = "snake_case")]
pub enum CameraFeed {
    /// A still image (PNG, JPEG, HEIC).
    Image(PathBuf),
    /// A movie, looped.
    Video(PathBuf),
    /// Colour bars with a moving block and the frame number.
    TestPattern,
}

/// L1's operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraAction {
    /// The running injection, `{camera: null}` when none.
    Status,
    /// Relaunch `app` with the injector, showing `feed`.
    Inject { app: String, feed: CameraFeed },
    /// Swap what the running injection shows, without a relaunch.
    SetFeed(CameraFeed),
    /// End the injection; `relaunch` starts the app again without it.
    Stop { relaunch: bool },
}

/// L2: a recording in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingState {
    /// The first file; Android adds `<stem>-2.mp4` and on every 3 minutes.
    pub path: PathBuf,
    /// Since the recording started.
    #[serde(with = "duration_secs")]
    pub elapsed: Duration,
    /// Files written or being written so far (Android segments).
    pub segments: u32,
}

/// A [`Duration`] as whole seconds in JSON.
mod duration_secs {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(value: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(value.as_secs())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_secs)
    }
}

impl DeviceAction {
    /// The action's name in errors.
    pub fn name(&self) -> &'static str {
        match self {
            DeviceAction::FrontmostApp => "frontmost",
            DeviceAction::ListApps => "list",
            DeviceAction::Terminate { .. } => "terminate",
            DeviceAction::ClearData { .. } => "clear_data",
            DeviceAction::Uninstall { .. } => "uninstall",
            DeviceAction::Push { .. } => "push",
            DeviceAction::MemoryWarning => "memory_warning",
            DeviceAction::SoftwareKeyboard => "software_keyboard",
            DeviceAction::Panel(PanelAction::Notifications) => "notifications",
            DeviceAction::Panel(PanelAction::QuickSettings) => "quick_settings",
            DeviceAction::Panel(PanelAction::Collapse) => "collapse_panels",
            DeviceAction::RepairInput => "repair_input",
            DeviceAction::StartRecording { .. } => "start_recording",
            DeviceAction::StopRecording => "stop_recording",
            DeviceAction::LogStream { .. } => "log_stream",
            DeviceAction::Audio(_) => "audio",
            DeviceAction::Displays => "displays",
            DeviceAction::SetDisplay(_) => "set_display",
            DeviceAction::AccessibilitySettings { .. } => "accessibility_settings",
            DeviceAction::Camera(_) => "camera",
            DeviceAction::Pose { .. } => "pose",
            DeviceAction::DeviceInfo => "device_info",
        }
    }

    /// The `emulator_unsupported` answer for a platform without it.
    pub fn unsupported(&self, platform: Platform) -> EmulatorError {
        EmulatorError::unsupported(format!(
            "{} is not supported on {}.",
            self.name(),
            platform.label()
        ))
    }
}

/// D25's panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelAction {
    Notifications,
    QuickSettings,
    Collapse,
}

// ---------------------------------------------------------------------------
// The backend

pub trait EmulatorBackend: Send + Sync {
    fn platform(&self) -> Platform;
    fn capabilities(&self) -> Capabilities;
    fn supported_on_host(&self) -> bool;
    fn availability(&self) -> Availability;
    fn list_devices(&self) -> Result<Vec<Device>, EmulatorError>;
    /// Running now (booting included); None when the host could not answer.
    fn running_device_ids(&self) -> Option<Vec<DeviceId>>;
    fn owns(&self, selector: &str) -> bool;
    /// UDID / serial / exact name (before substring) / name of a running AVD.
    fn resolve(&self, selector: &str) -> Result<DeviceId, EmulatorError>;

    /// Boot if needed; concurrent calls for one device share one boot.
    fn ensure_booted(&self, selector: &str) -> Result<BootOutcome, EmulatorError>;
    fn start_session(&self, device: &DeviceId) -> Result<SessionInfo, EmulatorError>;
    fn session_alive(&self, info: &SessionInfo) -> bool;
    /// Best effort.
    fn stop_session(&self, device: &DeviceId, scope: StopScope);
    fn shutdown(&self, device: &DeviceId) -> Result<(), EmulatorError>;

    /// The live frames of a started session (added by P0 beside the T1
    /// contract: the tab and `emulator_screenshot` read them).
    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        let _ = device;
        None
    }
    /// The tab's in-process input channel of a started session (added by P0).
    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        let _ = device;
        None
    }

    /// L9 (added in round 2): no tab draws the device's frames (`true`) or
    /// one does again (`false`). Must not block: the hub calls it from the
    /// UI thread. While paused the frame source may stop ticking, but a
    /// resume must bring a fresh frame at once; the hub resumes around an
    /// agent's screenshot ([`crate::hub::EmulatorHub::hold_stream`]). The
    /// default does nothing.
    fn pause_stream(&self, device: &DeviceId, paused: bool) {
        let _ = (device, paused);
    }

    /// L2 (added in round 2): the device's recording in progress, if any.
    /// Cheap (no device call): the tab asks every second.
    fn recording(&self, device: &DeviceId) -> Option<RecordingState> {
        let _ = device;
        None
    }

    /// Why a started session shows no screen, in place of it (a physical
    /// iPhone on the network; added in round 2). Cheap.
    fn screen_note(&self, device: &DeviceId) -> Option<String> {
        let _ = device;
        None
    }

    /// F1: why input cannot reach the device now (Xcode's Device Hub), if so.
    fn input_blocked(&self, device: &DeviceId) -> Option<String>;
    fn tap(&self, device: &DeviceId, x: f64, y: f64) -> Result<(), EmulatorError>;
    fn gesture(&self, device: &DeviceId, points: &[TouchPoint]) -> Result<(), EmulatorError>;
    fn type_text(&self, device: &DeviceId, text: &str) -> Result<(), EmulatorError>;
    fn button(&self, device: &DeviceId, button: Button) -> Result<(), EmulatorError>;
    fn supports_button(&self, button: Button) -> bool;
    fn rotate(&self, device: &DeviceId, orientation: Orientation) -> Result<(), EmulatorError>;

    /// Only when no live frame exists (simctl io screenshot / adb exec-out screencap -p).
    fn screenshot(&self, device: &DeviceId) -> Result<Image, EmulatorError>;
    fn accessibility(
        &self,
        device: &DeviceId,
        max_nodes: usize,
    ) -> Result<Vec<AxNode>, EmulatorError>;
    fn install(&self, device: &DeviceId, path: &Path, reinstall: bool)
        -> Result<(), EmulatorError>;
    fn launch(
        &self,
        device: &DeviceId,
        app: &str,
        activity: Option<&str>,
        args: &[String],
    ) -> Result<(), EmulatorError>;
    fn open_url(&self, device: &DeviceId, url: &str) -> Result<(), EmulatorError>;
    fn permission(
        &self,
        device: &DeviceId,
        op: PermissionOp,
        app: Option<&str>,
        permission: Option<&str>,
    ) -> Result<(), EmulatorError>;
    fn logs(&self, device: &DeviceId, query: &LogQuery) -> Result<Vec<LogEntry>, EmulatorError>;
    fn exec(&self, device: &DeviceId, command: &str) -> Result<String, EmulatorError>;

    /// A platform action beyond the shared calls, answered as JSON (added by
    /// P6). The default supports none.
    fn action(
        &self,
        device: &DeviceId,
        action: &DeviceAction,
    ) -> Result<serde_json::Value, EmulatorError> {
        let _ = device;
        Err(action.unsupported(self.platform()))
    }
}

// ---------------------------------------------------------------------------
// Subscriptions

/// Keeps a callback registered; dropping it unregisters the callback.
#[must_use = "dropping a Subscription unregisters its callback"]
pub struct Subscription {
    cancel: Option<Box<dyn FnOnce() + Send>>,
}

impl Subscription {
    pub fn new(cancel: impl FnOnce() + Send + 'static) -> Self {
        Subscription {
            cancel: Some(Box::new(cancel)),
        }
    }

    /// Keeps the callback registered for the lifetime of its source.
    pub fn detach(mut self) {
        self.cancel = None;
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription").finish_non_exhaustive()
    }
}

/// A list of callbacks keyed by id, shared by the frame source and the hub.
pub struct Callbacks<T: ?Sized> {
    inner: Arc<Mutex<CallbackList<T>>>,
}

struct CallbackList<T: ?Sized> {
    next: u64,
    entries: Vec<(u64, Arc<T>)>,
}

impl<T: ?Sized> Default for Callbacks<T> {
    fn default() -> Self {
        Callbacks {
            inner: Arc::new(Mutex::new(CallbackList {
                next: 0,
                entries: Vec::new(),
            })),
        }
    }
}

impl<T: ?Sized> Clone for Callbacks<T> {
    fn clone(&self) -> Self {
        Callbacks {
            inner: self.inner.clone(),
        }
    }
}

impl<T: ?Sized + Send + Sync + 'static> Callbacks<T> {
    pub fn add(&self, callback: Arc<T>) -> Subscription {
        let id = {
            let mut list = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let id = list.next;
            list.next += 1;
            list.entries.push((id, callback));
            id
        };
        let weak: Weak<Mutex<CallbackList<T>>> = Arc::downgrade(&self.inner);
        Subscription::new(move || {
            if let Some(inner) = weak.upgrade() {
                let mut list = inner.lock().unwrap_or_else(|e| e.into_inner());
                list.entries.retain(|(entry, _)| *entry != id);
            }
        })
    }

    /// The callbacks registered now; call them outside any lock.
    pub fn snapshot(&self) -> Vec<Arc<T>> {
        let list = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        list.entries.iter().map(|(_, cb)| cb.clone()).collect()
    }

    pub fn len(&self) -> usize {
        let list = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        list.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------
// Frames

/// A retained `CVPixelBuffer` that may cross threads. CoreVideo's reference
/// counting is thread-safe and the pixels are only read under
/// `CVPixelBufferLockBaseAddress`, which is what makes `Send + Sync` sound.
#[cfg(target_os = "macos")]
#[derive(Clone)]
pub struct PixelBuffer(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>);

#[cfg(target_os = "macos")]
// SAFETY: see the type's documentation.
unsafe impl Send for PixelBuffer {}
#[cfg(target_os = "macos")]
// SAFETY: see the type's documentation.
unsafe impl Sync for PixelBuffer {}

#[cfg(target_os = "macos")]
impl PixelBuffer {
    pub fn new(buffer: objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>) -> Self {
        PixelBuffer(buffer)
    }

    /// A new reference for GPUI's `surface()`.
    pub fn retained(&self) -> objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer> {
        self.0.clone()
    }

    pub fn as_cv(&self) -> &objc2_core_video::CVPixelBuffer {
        &self.0
    }

    pub fn width(&self) -> u32 {
        objc2_core_video::CVPixelBufferGetWidth(&self.0) as u32
    }

    pub fn height(&self) -> u32 {
        objc2_core_video::CVPixelBufferGetHeight(&self.0) as u32
    }

    /// The FourCC, e.g. `'BGRA'` (0x42475241) or `'420f'` (0x34323066).
    pub fn pixel_format(&self) -> u32 {
        objc2_core_video::CVPixelBufferGetPixelFormatType(&self.0)
    }

    /// Whether two handles name the same buffer.
    pub fn same_buffer(&self, other: &PixelBuffer) -> bool {
        std::ptr::eq::<objc2_core_video::CVPixelBuffer>(&*self.0, &*other.0)
    }
}

/// Frames exist only on macOS; elsewhere this type has no values.
#[cfg(not(target_os = "macos"))]
#[derive(Clone)]
pub struct PixelBuffer {
    never: std::convert::Infallible,
}

#[cfg(not(target_os = "macos"))]
impl PixelBuffer {
    pub fn width(&self) -> u32 {
        match self.never {}
    }
    pub fn height(&self) -> u32 {
        match self.never {}
    }
    pub fn pixel_format(&self) -> u32 {
        match self.never {}
    }
    pub fn same_buffer(&self, _other: &PixelBuffer) -> bool {
        match self.never {}
    }
}

impl fmt::Debug for PixelBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let format = self.pixel_format().to_be_bytes();
        f.debug_struct("PixelBuffer")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("format", &String::from_utf8_lossy(&format))
            .finish()
    }
}

/// `'BGRA'`: the iOS simulator framebuffer.
pub const PIXEL_FORMAT_BGRA: u32 = 0x4247_5241;
/// `'420f'`: NV12 full range, what GPUI's surface path draws.
pub const PIXEL_FORMAT_NV12_FULL: u32 = 0x3432_3066;
/// `'420v'`: NV12 video range, VideoToolbox's usual output.
pub const PIXEL_FORMAT_NV12_VIDEO: u32 = 0x3432_3076;

/// The newest frame of a session.
#[derive(Clone, Debug)]
pub struct Frame {
    pub buffer: PixelBuffer,
    /// Grows with every new frame, including in-place rewrites.
    pub generation: u64,
    /// Grows only when the buffer itself is replaced (first frame, rotation,
    /// resize, new surface). A view keeps its `CVPixelBuffer` until this
    /// changes and only repaints for a new `generation`.
    pub buffer_generation: u64,
}

struct FrameSlot {
    buffer: Option<PixelBuffer>,
    buffer_generation: u64,
    disconnected: bool,
}

struct FrameShared {
    slot: Mutex<FrameSlot>,
    generation: AtomicU64,
    changed: Condvar,
    wakers: Callbacks<dyn Fn() + Send + Sync>,
}

/// How the UI gets a session's latest frame (B1) without polling.
///
/// The backend's producer (the Mach receive thread on iOS, the decoder
/// callback on Android) calls [`publish`](Self::publish) for a new buffer or
/// [`bump`](Self::bump) when the current buffer was rewritten in place. The
/// view registers a waker with [`on_change`](Self::on_change); wakers run on
/// the producer's thread, so they must only post work, never draw. A bounded
/// channel of one coalesces them:
///
/// ```ignore
/// let (tx, rx) = async_channel::bounded::<()>(1);
/// let _sub = source.on_change(move || { let _ = tx.try_send(()); });
/// // on the UI side: while rx.recv().await.is_ok() { cx.notify() }
/// ```
///
/// Background readers (screenshots) may block with
/// [`wait_newer`](Self::wait_newer) instead. Cloning shares the source.
#[derive(Clone)]
pub struct FrameSource {
    shared: Arc<FrameShared>,
}

impl Default for FrameSource {
    fn default() -> Self {
        FrameSource::new()
    }
}

impl fmt::Debug for FrameSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameSource")
            .field("generation", &self.generation())
            .field("disconnected", &self.is_disconnected())
            .finish_non_exhaustive()
    }
}

impl FrameSource {
    pub fn new() -> Self {
        FrameSource {
            shared: Arc::new(FrameShared {
                slot: Mutex::new(FrameSlot {
                    buffer: None,
                    buffer_generation: 0,
                    disconnected: false,
                }),
                generation: AtomicU64::new(0),
                changed: Condvar::new(),
                wakers: Callbacks::default(),
            }),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, FrameSlot> {
        self.shared.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Producer: a new buffer replaces the current one. Clears
    /// "disconnected".
    pub fn publish(&self, buffer: PixelBuffer) {
        {
            let mut slot = self.slot();
            slot.buffer = Some(buffer);
            slot.buffer_generation += 1;
            slot.disconnected = false;
            self.shared.generation.fetch_add(1, Ordering::AcqRel);
        }
        self.notify();
    }

    /// Producer: the current buffer was rewritten in place (iOS surfaces).
    pub fn bump(&self) {
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        self.notify();
    }

    /// Producer: the stream died (or came back). The last frame stays, so
    /// the tab can show it under a "Disconnected" mark.
    pub fn set_disconnected(&self, disconnected: bool) {
        {
            let mut slot = self.slot();
            if slot.disconnected == disconnected {
                return;
            }
            slot.disconnected = disconnected;
            self.shared.generation.fetch_add(1, Ordering::AcqRel);
        }
        self.notify();
    }

    fn notify(&self) {
        self.shared.changed.notify_all();
        for waker in self.shared.wakers.snapshot() {
            waker();
        }
    }

    /// The newest frame, `None` before the first one.
    pub fn latest(&self) -> Option<Frame> {
        let slot = self.slot();
        slot.buffer.clone().map(|buffer| Frame {
            buffer,
            generation: self.shared.generation.load(Ordering::Acquire),
            buffer_generation: slot.buffer_generation,
        })
    }

    /// Grows with every change; cheap enough to read on every paint.
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::Acquire)
    }

    pub fn is_disconnected(&self) -> bool {
        self.slot().disconnected
    }

    /// The current buffer's size in pixels.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.slot()
            .buffer
            .as_ref()
            .map(|buffer| (buffer.width(), buffer.height()))
    }

    /// Calls `waker` on the producer's thread after every change until the
    /// subscription is dropped.
    pub fn on_change(&self, waker: impl Fn() + Send + Sync + 'static) -> Subscription {
        self.shared.wakers.add(Arc::new(waker))
    }

    /// Blocks until the generation exceeds `generation` or `timeout` passes;
    /// answers the generation seen last.
    pub fn wait_newer(&self, generation: u64, timeout: Duration) -> u64 {
        let deadline = Instant::now() + timeout;
        let mut slot = self.slot();
        loop {
            let now = self.generation();
            if now > generation {
                return now;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return now;
            }
            slot = self
                .shared
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

// ---------------------------------------------------------------------------
// The tab's input channel

/// One key transition on the USB HID keyboard page (0x07): a-z are 4-29,
/// Enter 40, Shift 225 (the US table in task.md, C4). Modifiers are their
/// own frames (usages 0xE0-0xE7) around the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyFrame {
    pub usage: u16,
    pub down: bool,
}

impl KeyFrame {
    pub const LEFT_SHIFT: u16 = 225;

    pub fn down(usage: u16) -> Self {
        KeyFrame { usage, down: true }
    }

    pub fn up(usage: u16) -> Self {
        KeyFrame { usage, down: false }
    }
}

/// What the emulator tab sends to the device as the user works the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputEvent {
    /// One live touch phase per finger (one finger, or two for a pinch, C8),
    /// all with the same phase. Coordinates as in [`TouchPoint`].
    Touch { fingers: Vec<TouchPoint> },
    /// A HID keyboard frame (iOS; Android maps the named keys to keycodes).
    Key { frame: KeyFrame },
    /// Text typed as text (Android inject-text). iOS answers
    /// `emulator_unsupported`; the tab sends key frames there.
    Text { text: String },
    /// Text pasted through the device clipboard (Android `SET_CLIPBOARD`
    /// with paste). iOS answers `emulator_unsupported`.
    Paste { text: String },
    /// A hardware or editing button, pressed and released.
    Button { button: Button },
    /// Release every pressed key and touch (C9: disconnect, blur, unmount).
    ReleaseAll,
}

/// The tab's in-process input channel to one device session (C1-C6).
///
/// `send` must not block the UI thread: implementations queue the event to
/// the device's serial input worker, which keeps the 4 ms key spacing and
/// never interleaves sequences. It fails only when the event cannot be
/// queued (session gone, unsupported event); delivery errors are logged by
/// the worker. User-control bookkeeping (C7) is the hub's, not the sink's.
pub trait InputSink: Send + Sync {
    fn send(&self, event: InputEvent) -> Result<(), EmulatorError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_ids_and_avds() {
        let id = DeviceId::avd("Pixel_9_API_36");
        assert_eq!(id.as_str(), "avd:Pixel_9_API_36");
        assert_eq!(id.avd_name(), Some("Pixel_9_API_36"));
        assert_eq!(DeviceId::from("emulator-5554").avd_name(), None);
        assert_eq!(
            serde_json::to_string(&id).unwrap(),
            "\"avd:Pixel_9_API_36\""
        );
    }

    #[test]
    fn button_names_and_aliases() {
        for button in Button::ALL {
            assert_eq!(Button::parse(button.as_str()), Some(button));
            let json = serde_json::to_string(&button).unwrap();
            assert_eq!(json, format!("\"{}\"", button.as_str()));
        }
        assert_eq!(Button::parse("app_switcher"), Some(Button::Recents));
        assert_eq!(Button::parse("DPAD-UP"), Some(Button::Up));
        assert_eq!(Button::parse("volup"), Some(Button::VolumeUp));
        assert_eq!(Button::parse("move_end"), Some(Button::LineEnd));
        assert_eq!(Button::parse("crown"), None);
    }

    #[test]
    fn ax_node_leaves_out_defaults() {
        let node = AxNode {
            role: "Button".into(),
            label: "General".into(),
            value: String::new(),
            id: None,
            enabled: true,
            clickable: None,
            focused: None,
            frame: NormFrame {
                x: 0.1,
                y: 0.2,
                width: 0.8,
                height: 0.05,
            },
            children: Vec::new(),
            truncated: false,
        };
        let json = serde_json::to_value(&node).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "role": "Button",
                "label": "General",
                "frame": {"x": 0.1, "y": 0.2, "width": 0.8, "height": 0.05}
            })
        );
        let back: AxNode = serde_json::from_value(json).unwrap();
        assert_eq!(back, node);
    }

    #[test]
    fn stream_kind_is_tagged() {
        let kind = StreamKind::Scrcpy {
            local_port: 27183,
            socket_name: "scrcpy_0001".into(),
        };
        let json = serde_json::to_value(&kind).unwrap();
        assert_eq!(json["kind"], "scrcpy");
        assert_eq!(serde_json::from_value::<StreamKind>(json).unwrap(), kind);
    }

    #[test]
    fn subscriptions_unregister_on_drop() {
        let source = FrameSource::new();
        let hits = Arc::new(AtomicU64::new(0));
        let counter = hits.clone();
        let sub = source.on_change(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        source.bump();
        source.set_disconnected(true);
        source.set_disconnected(true);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(source.generation(), 2);
        drop(sub);
        source.bump();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(source.wait_newer(0, Duration::ZERO), 3);
        assert!(source.latest().is_none());
    }

    #[test]
    fn wait_newer_wakes_on_bump() {
        let source = FrameSource::new();
        let producer = source.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            producer.bump();
        });
        assert_eq!(source.wait_newer(0, Duration::from_secs(5)), 1);
        thread.join().unwrap();
    }
}
