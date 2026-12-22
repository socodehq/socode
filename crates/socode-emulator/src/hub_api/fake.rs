//! A fake backend and a generated frame source, for the hub's tests (P2) and
//! for building the tab before real devices work (P5). Compiled for tests
//! and with the `fake` feature.
//!
//! [`FakeBackend`] keeps devices in memory, records every call, and can be
//! told to fail an operation once, to answer an unknown census, or to lose a
//! device "outside SOCode". Its sessions draw an NV12 test pattern
//! (IOSurface-backed, full range '420f', the format GPUI's `surface()` draws
//! today) into a [`FrameSource`].

use crate::contract::{
    Availability, AxNode, BootOutcome, Button, Capabilities, Device, DeviceAction, DeviceId,
    DeviceKind, DeviceState, EmulatorBackend, FormFactor, FrameSource, Image, InputEvent,
    InputSink, LogEntry, LogQuery, NormFrame, Orientation, PermissionOp, Platform, SessionInfo,
    StopScope, StreamKind, TouchPoint,
};
use crate::error::{EmulatorError, ErrorCode};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The fake simulators' UDIDs (they match the UDID pattern of A22).
pub const FAKE_IPHONE_UDID: &str = "FA4E0000-0000-4000-8000-000000000001";
pub const FAKE_IPAD_UDID: &str = "FA4E0000-0000-4000-8000-000000000002";
/// The fake AVD's name and the serial it gets once booted.
pub const FAKE_AVD_NAME: &str = "Fake_Pixel_API_36";
pub const FAKE_EMULATOR_SERIAL: &str = "emulator-5554";

/// Frame sizes of the fake sessions (even, small enough to allocate fast).
pub const FAKE_IOS_SIZE: (u32, u32) = (390, 844);
pub const FAKE_ANDROID_SIZE: (u32, u32) = (360, 800);

/// Collects what the tab sends.
#[derive(Default)]
pub struct RecordingInputSink {
    events: Mutex<Vec<InputEvent>>,
}

impl RecordingInputSink {
    pub fn events(&self) -> Vec<InputEvent> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl InputSink for RecordingInputSink {
    fn send(&self, event: InputEvent) -> Result<(), EmulatorError> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event);
        Ok(())
    }
}

struct FakeSession {
    info: SessionInfo,
    frames: FrameSource,
    sink: Arc<RecordingInputSink>,
    _animation: Option<FakeFrames>,
}

struct FakeState {
    devices: Vec<Device>,
    sessions: HashMap<DeviceId, FakeSession>,
    calls: Vec<String>,
    failures: HashMap<String, EmulatorError>,
    census_unknown: bool,
    boot_delay: Duration,
    animate_fps: Option<u32>,
    orientation: HashMap<DeviceId, Orientation>,
    /// F1: why input is blocked (a fake Device Hub), until `repair_input`.
    blocked: Option<String>,
    /// L7 (Android): audio on, muted, source.
    audio: (bool, bool, String),
    /// L7 (Android): the displays and the one shown.
    displays: Vec<u32>,
    display: u32,
    /// L6 (iOS): accessibility settings, key to value.
    ax: Vec<(String, String)>,
    /// L1 (iOS): the injected app and its feed.
    camera: Option<(String, crate::contract::CameraFeed)>,
    /// L9: whether the stream is paused, per device.
    paused: HashMap<DeviceId, bool>,
}

/// An in-memory backend for one platform.
pub struct FakeBackend {
    platform: Platform,
    state: Mutex<FakeState>,
    /// L2: stopping a fake recording writes a small file.
    recordings: crate::recording::Recordings,
}

/// A recording that writes `fake mp4` into its file when it stops.
struct FakeRecording(std::path::PathBuf);

impl crate::recording::ActiveRecording for FakeRecording {
    fn stop(self: Box<Self>) -> Result<Vec<std::path::PathBuf>, EmulatorError> {
        std::fs::write(&self.0, b"fake mp4").map_err(|e| {
            EmulatorError::new(ErrorCode::CommandFailed, format!("fake recording: {e}"))
        })?;
        Ok(vec![self.0.clone()])
    }
}

fn device(
    platform: Platform,
    id: &str,
    name: &str,
    kind: DeviceKind,
    state: DeviceState,
) -> Device {
    Device {
        platform,
        id: DeviceId::new(id),
        name: name.to_string(),
        kind,
        state,
        unavailable_reason: None,
        os_version: Some(match platform {
            Platform::Ios => "iOS 26.0".to_string(),
            Platform::Android => "16".to_string(),
        }),
        api_level: (platform == Platform::Android).then_some(36),
        runtime_id: (platform == Platform::Ios)
            .then(|| "com.apple.CoreSimulator.SimRuntime.iOS-26-0".to_string()),
        last_used_at: None,
        // As the iOS backend reads it from the device type; Android stays
        // unknown, so the UI's name rules decide.
        form_factor: match platform {
            Platform::Ios if name.starts_with("iPad") => FormFactor::Tablet,
            Platform::Ios => FormFactor::Phone,
            Platform::Android => FormFactor::Unknown,
        },
    }
}

impl FakeBackend {
    /// Two simulators, both shut down: "iPhone 17 Pro" and "iPad Air".
    pub fn ios() -> Self {
        FakeBackend::with_devices(
            Platform::Ios,
            vec![
                device(
                    Platform::Ios,
                    FAKE_IPHONE_UDID,
                    "iPhone 17 Pro",
                    DeviceKind::Simulator,
                    DeviceState::Shutdown,
                ),
                device(
                    Platform::Ios,
                    FAKE_IPAD_UDID,
                    "iPad Air",
                    DeviceKind::Simulator,
                    DeviceState::Shutdown,
                ),
            ],
        )
    }

    /// One AVD that is not running.
    pub fn android() -> Self {
        FakeBackend::with_devices(
            Platform::Android,
            vec![device(
                Platform::Android,
                &DeviceId::avd(FAKE_AVD_NAME).0,
                FAKE_AVD_NAME,
                DeviceKind::Avd,
                DeviceState::Shutdown,
            )],
        )
    }

    /// A realistic iOS list for looking at the picker: iPhones (one used
    /// lately), two iPads and an iPhone whose runtime is gone. The fake
    /// iPhone and iPad keep their UDIDs.
    pub fn ios_mix() -> Self {
        let sim = |id: &str, name: &str| {
            let mut d = device(
                Platform::Ios,
                id,
                name,
                DeviceKind::Simulator,
                DeviceState::Shutdown,
            );
            d.os_version = Some("iOS 26.0 (23A343)".to_string());
            d
        };
        let mut used = sim("FA4E0000-0000-4000-8000-000000000003", "iPhone 16e");
        used.last_used_at = Some("2026-12-18T09:30:00Z".to_string());
        let mut gone = sim("FA4E0000-0000-4000-8000-000000000007", "iPhone 15");
        gone.state = DeviceState::Unavailable;
        gone.os_version = Some("iOS 18.0 (22A3354)".to_string());
        gone.unavailable_reason = Some(
            "iOS 18.0 is not available; reinstall it in Xcode Settings > Components.".to_string(),
        );
        FakeBackend::with_devices(
            Platform::Ios,
            vec![
                sim(FAKE_IPHONE_UDID, "iPhone 17 Pro"),
                sim("FA4E0000-0000-4000-8000-000000000004", "iPhone 17 Pro Max"),
                used,
                sim("FA4E0000-0000-4000-8000-000000000005", "iPhone Air"),
                sim(FAKE_IPAD_UDID, "iPad Air 13-inch (M3)"),
                sim(
                    "FA4E0000-0000-4000-8000-000000000006",
                    "iPad Pro 11-inch (M5)",
                ),
                gone,
            ],
        )
    }

    /// A realistic Android list for looking at the picker: phone and tablet
    /// AVDs, a running emulator, a phone over USB and one that has not
    /// allowed USB debugging. The fake AVD keeps its id.
    pub fn android_mix() -> Self {
        let android = |id: &str, name: &str, kind, state, os: Option<&str>, api| {
            let mut d = device(Platform::Android, id, name, kind, state);
            d.os_version = os.map(str::to_string);
            d.api_level = api;
            d
        };
        let mut unauthorized = android(
            "9A281FFAZ004NK",
            "9A281FFAZ004NK",
            DeviceKind::Physical,
            DeviceState::Unavailable,
            None,
            None,
        );
        unauthorized.unavailable_reason =
            Some("Unauthorized: allow USB debugging on the device, then try again.".to_string());
        FakeBackend::with_devices(
            Platform::Android,
            vec![
                android(
                    &DeviceId::avd(FAKE_AVD_NAME).0,
                    "Pixel 9 Pro",
                    DeviceKind::Avd,
                    DeviceState::Shutdown,
                    None,
                    Some(36),
                ),
                android(
                    "avd:Medium_Phone_API_35",
                    "Medium Phone API 35",
                    DeviceKind::Avd,
                    DeviceState::Shutdown,
                    None,
                    Some(35),
                ),
                android(
                    "avd:Pixel_Tablet_API_36",
                    "Pixel Tablet",
                    DeviceKind::Avd,
                    DeviceState::Shutdown,
                    None,
                    Some(36),
                ),
                android(
                    "emulator-5556",
                    "Pixel_8_API_34",
                    DeviceKind::Emulator,
                    DeviceState::Booted,
                    Some("14"),
                    Some(34),
                ),
                android(
                    "R5CX21ABCDE",
                    "Galaxy S24",
                    DeviceKind::Physical,
                    DeviceState::Booted,
                    Some("15"),
                    Some(35),
                ),
                unauthorized,
            ],
        )
    }

    pub fn with_devices(platform: Platform, devices: Vec<Device>) -> Self {
        FakeBackend {
            platform,
            state: Mutex::new(FakeState {
                devices,
                sessions: HashMap::new(),
                calls: Vec::new(),
                failures: HashMap::new(),
                census_unknown: false,
                boot_delay: Duration::ZERO,
                animate_fps: None,
                orientation: HashMap::new(),
                blocked: None,
                audio: (false, false, "auto".to_string()),
                displays: vec![0, 2],
                display: 0,
                ax: crate::ios::guest::ax::SETTINGS
                    .iter()
                    .map(|(key, values)| (key.to_string(), values[values.len() - 1].to_string()))
                    .collect(),
                camera: None,
                paused: HashMap::new(),
            }),
            recordings: crate::recording::Recordings::default(),
        }
    }

    /// L9: whether the hub paused `device`'s stream.
    pub fn is_paused(&self, device: &DeviceId) -> bool {
        self.state().paused.get(device).copied().unwrap_or(false)
    }

    /// Answers the fake platform extras (round 2).
    fn extra(&self, device: &DeviceId, action: &DeviceAction) -> serde_json::Value {
        use crate::contract::CameraAction;
        use serde_json::json;
        let mut state = self.state();
        match action {
            DeviceAction::LogStream { pid } => {
                let mut argv = vec!["/usr/bin/tail".to_string(), "-f".to_string()];
                argv.push("/dev/null".to_string());
                json!({"argv": argv, "title": format!("fake log {}", pid.unwrap_or(0))})
            }
            DeviceAction::Audio(change) => {
                if let Some(enabled) = change.enabled {
                    state.audio.0 = enabled;
                }
                if let Some(muted) = change.muted {
                    state.audio.1 = muted;
                }
                if let Some(source) = &change.source {
                    state.audio.2 = source.clone();
                }
                let (enabled, muted, source) = state.audio.clone();
                json!({"enabled": enabled, "muted": muted, "source": source,
                    "status": if enabled { "playing" } else { "off" }})
            }
            DeviceAction::Displays => json!({
                "displays": state.displays.iter().map(|id| json!({"id": id,
                    "name": if *id == 0 { "Built-in".to_string() } else { format!("Overlay #{id}") }}))
                    .collect::<Vec<_>>(),
                "display_id": state.display,
            }),
            DeviceAction::SetDisplay(id) => {
                state.display = *id;
                json!({"ok": true})
            }
            DeviceAction::AccessibilitySettings { change } => {
                if let Some((key, value)) = change {
                    if let Some(entry) = state.ax.iter_mut().find(|(k, _)| k == key) {
                        entry.1 = value.clone();
                    }
                }
                let settings: serde_json::Map<String, serde_json::Value> = state
                    .ax
                    .iter()
                    .map(|(k, v)| (k.clone(), json!(v)))
                    .collect();
                json!({"settings": settings})
            }
            DeviceAction::Camera(camera) => {
                match camera {
                    CameraAction::Status => {}
                    CameraAction::Inject { app, feed } => {
                        state.camera = Some((app.clone(), feed.clone()))
                    }
                    CameraAction::SetFeed(feed) => {
                        if let Some(camera) = &mut state.camera {
                            camera.1 = feed.clone();
                        }
                    }
                    CameraAction::Stop { .. } => state.camera = None,
                }
                json!({"camera": state.camera.as_ref().map(|(app, feed)|
                    json!({"bundle_id": app, "source": feed}))})
            }
            _ => {
                let _ = device;
                json!({"ok": true})
            }
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sessions started from now on animate their pattern at `fps`.
    pub fn animate(self, fps: u32) -> Self {
        self.state().animate_fps = Some(fps.max(1));
        self
    }

    /// Every boot sleeps this long (to test concurrent attaches).
    pub fn set_boot_delay(&self, delay: Duration) {
        self.state().boot_delay = delay;
    }

    /// The next call of `op` (a method name such as `"start_session"`)
    /// fails with `error`, once.
    pub fn fail_next(&self, op: &str, error: EmulatorError) {
        self.state().failures.insert(op.to_string(), error);
    }

    /// `running_device_ids` answers `None` (the host could not tell).
    pub fn set_census_unknown(&self, unknown: bool) {
        self.state().census_unknown = unknown;
    }

    /// The device stops outside SOCode (A15): shut down, stream gone.
    pub fn stop_outside(&self, device: &DeviceId) {
        let mut state = self.state();
        if let Some(session) = state.sessions.remove(device) {
            session.frames.set_disconnected(true);
        }
        if let Some(d) = state.devices.iter_mut().find(|d| &d.id == device) {
            d.state = DeviceState::Shutdown;
        }
    }

    /// Makes input look blocked (Device Hub, F1) until a `repair_input`.
    pub fn set_input_blocked(&self, reason: Option<&str>) {
        self.state().blocked = reason.map(str::to_string);
    }

    /// Every call so far, as `"method device"` lines.
    pub fn calls(&self) -> Vec<String> {
        self.state().calls.clone()
    }

    /// What the tab sent to a started session.
    pub fn input_events(&self, device: &DeviceId) -> Vec<InputEvent> {
        self.state()
            .sessions
            .get(device)
            .map(|s| s.sink.events())
            .unwrap_or_default()
    }

    fn enter(&self, op: &str, device: &str) -> Result<(), EmulatorError> {
        let mut state = self.state();
        state
            .calls
            .push(format!("{op} {device}").trim_end().to_string());
        match state.failures.remove(op) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn require_session(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        if self.state().sessions.contains_key(device) {
            Ok(())
        } else {
            Err(EmulatorError::new(
                ErrorCode::NotReady,
                format!("{device} has no running session."),
            ))
        }
    }

    fn input(&self, op: &str, device: &DeviceId) -> Result<(), EmulatorError> {
        self.enter(op, device.as_str())?;
        self.require_session(device)
    }
}

impl EmulatorBackend for FakeBackend {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            screenshot_fallback: false,
            ..Capabilities::ALL
        }
    }

    fn supported_on_host(&self) -> bool {
        true
    }

    fn availability(&self) -> Availability {
        Availability {
            available: true,
            problem: None,
            sdk_path: None,
            devices: self.state().devices.clone(),
        }
    }

    fn list_devices(&self) -> Result<Vec<Device>, EmulatorError> {
        self.enter("list_devices", "")?;
        Ok(self.state().devices.clone())
    }

    fn running_device_ids(&self) -> Option<Vec<DeviceId>> {
        let state = self.state();
        if state.census_unknown {
            return None;
        }
        Some(
            state
                .devices
                .iter()
                .filter(|d| matches!(d.state, DeviceState::Booted | DeviceState::Booting))
                .map(|d| d.id.clone())
                .collect(),
        )
    }

    fn owns(&self, selector: &str) -> bool {
        self.resolve(selector).is_ok()
    }

    fn resolve(&self, selector: &str) -> Result<DeviceId, EmulatorError> {
        let state = self.state();
        let selector = selector.trim();
        if let Some(d) = state.devices.iter().find(|d| d.id.as_str() == selector) {
            return Ok(d.id.clone());
        }
        if let Some(d) = state
            .devices
            .iter()
            .find(|d| d.name == selector || DeviceId::avd(selector) == d.id)
        {
            return Ok(d.id.clone());
        }
        let needle = selector.to_lowercase();
        let matches: Vec<&Device> = state
            .devices
            .iter()
            .filter(|d| d.name.to_lowercase().contains(&needle))
            .collect();
        match matches.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Err(EmulatorError::new(
                ErrorCode::DeviceNotFound,
                format!("No device matches \"{selector}\"."),
            )),
            many => Err(EmulatorError::new(
                ErrorCode::DeviceNotFound,
                format!(
                    "\"{selector}\" matches several devices: {}.",
                    many.iter()
                        .map(|d| d.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )),
        }
    }

    fn ensure_booted(&self, selector: &str) -> Result<BootOutcome, EmulatorError> {
        self.enter("ensure_booted", selector)?;
        let id = self.resolve(selector)?;
        let delay = self.state().boot_delay;
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let mut state = self.state();
        let device = state
            .devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| EmulatorError::new(ErrorCode::DeviceNotFound, "Device vanished."))?;
        match device.state {
            DeviceState::Unavailable => Err(EmulatorError::new(
                ErrorCode::DeviceUnavailable,
                device
                    .unavailable_reason
                    .clone()
                    .unwrap_or_else(|| format!("{} is unavailable.", device.name)),
            )),
            DeviceState::Booted => Ok(BootOutcome {
                device: id,
                booted_by_socode: false,
            }),
            DeviceState::Shutdown | DeviceState::Booting => {
                device.state = DeviceState::Booted;
                if device.kind == DeviceKind::Avd {
                    device.id = DeviceId::new(FAKE_EMULATOR_SERIAL);
                    device.kind = DeviceKind::Emulator;
                }
                Ok(BootOutcome {
                    device: device.id.clone(),
                    booted_by_socode: true,
                })
            }
        }
    }

    fn start_session(&self, device: &DeviceId) -> Result<SessionInfo, EmulatorError> {
        self.enter("start_session", device.as_str())?;
        let mut state = self.state();
        let booted = state
            .devices
            .iter()
            .any(|d| &d.id == device && d.state == DeviceState::Booted);
        if !booted {
            return Err(EmulatorError::new(
                ErrorCode::NotReady,
                format!("{device} is not booted."),
            ));
        }
        if let Some(session) = state.sessions.get(device) {
            return Ok(session.info.clone());
        }
        let stream = match self.platform {
            Platform::Ios => StreamKind::IosSurface {
                helper_pid: std::process::id(),
                service: format!("fake.{device}"),
            },
            Platform::Android => StreamKind::Scrcpy {
                local_port: 27183,
                socket_name: "scrcpy_fake".to_string(),
            },
        };
        let info = SessionInfo {
            device: device.clone(),
            platform: self.platform,
            stream,
            booted_by_socode: false,
        };
        let (width, height) = match self.platform {
            Platform::Ios => FAKE_IOS_SIZE,
            Platform::Android => FAKE_ANDROID_SIZE,
        };
        let frames = FrameSource::new();
        let animation = match state.animate_fps {
            Some(fps) => Some(FakeFrames::start(frames.clone(), width, height, fps)?),
            None => {
                publish_pattern(&frames, width, height)?;
                None
            }
        };
        state.sessions.insert(
            device.clone(),
            FakeSession {
                info: info.clone(),
                frames,
                sink: Arc::new(RecordingInputSink::default()),
                _animation: animation,
            },
        );
        Ok(info)
    }

    fn session_alive(&self, info: &SessionInfo) -> bool {
        self.state().sessions.contains_key(&info.device)
    }

    fn stop_session(&self, device: &DeviceId, _scope: StopScope) {
        self.recordings.stop_quietly(device.as_str());
        let _ = self.enter("stop_session", device.as_str());
        if let Some(session) = self.state().sessions.remove(device) {
            session.frames.set_disconnected(true);
        }
    }

    fn shutdown(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        self.enter("shutdown", device.as_str())?;
        let mut state = self.state();
        state.sessions.remove(device);
        if let Some(d) = state.devices.iter_mut().find(|d| &d.id == device) {
            d.state = DeviceState::Shutdown;
            if d.kind == DeviceKind::Emulator && self.platform == Platform::Android {
                d.kind = DeviceKind::Avd;
                d.id = DeviceId::avd(&d.name);
            }
        }
        Ok(())
    }

    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        self.state().sessions.get(device).map(|s| s.frames.clone())
    }

    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        self.state()
            .sessions
            .get(device)
            .map(|s| s.sink.clone() as Arc<dyn InputSink>)
    }

    fn input_blocked(&self, _device: &DeviceId) -> Option<String> {
        self.state().blocked.clone()
    }

    fn pause_stream(&self, device: &DeviceId, paused: bool) {
        self.state().paused.insert(device.clone(), paused);
    }

    fn recording(&self, device: &DeviceId) -> Option<crate::contract::RecordingState> {
        self.recordings.state(device.as_str())
    }

    fn tap(&self, device: &DeviceId, _x: f64, _y: f64) -> Result<(), EmulatorError> {
        self.input("tap", device)
    }

    fn gesture(&self, device: &DeviceId, _points: &[TouchPoint]) -> Result<(), EmulatorError> {
        self.input("gesture", device)
    }

    fn type_text(&self, device: &DeviceId, _text: &str) -> Result<(), EmulatorError> {
        self.input("type_text", device)
    }

    fn button(&self, device: &DeviceId, button: Button) -> Result<(), EmulatorError> {
        if !self.supports_button(button) {
            return Err(EmulatorError::unsupported(format!(
                "The {} button does not exist on {}.",
                button.as_str(),
                self.platform.label()
            )));
        }
        self.input("button", device)
    }

    fn supports_button(&self, button: Button) -> bool {
        match self.platform {
            Platform::Ios => !matches!(button, Button::Back),
            Platform::Android => !matches!(
                button,
                Button::SideButton | Button::Siri | Button::SwipeHome
            ),
        }
    }

    fn rotate(&self, device: &DeviceId, orientation: Orientation) -> Result<(), EmulatorError> {
        self.input("rotate", device)?;
        self.state().orientation.insert(device.clone(), orientation);
        Ok(())
    }

    fn screenshot(&self, _device: &DeviceId) -> Result<Image, EmulatorError> {
        Err(EmulatorError::unsupported(
            "The fake backend has no screenshot fallback; read the live frame.",
        ))
    }

    fn accessibility(
        &self,
        device: &DeviceId,
        max_nodes: usize,
    ) -> Result<Vec<AxNode>, EmulatorError> {
        self.input("accessibility", device)?;
        let button = AxNode {
            role: "Button".into(),
            label: "Settings".into(),
            value: String::new(),
            id: Some("settings".into()),
            enabled: true,
            clickable: Some(true),
            focused: None,
            frame: NormFrame {
                x: 0.1,
                y: 0.1,
                width: 0.2,
                height: 0.1,
            },
            children: Vec::new(),
            truncated: false,
        };
        let mut root = AxNode {
            role: "Application".into(),
            label: "Fake".into(),
            value: String::new(),
            id: None,
            enabled: true,
            clickable: None,
            focused: None,
            frame: NormFrame {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            children: vec![button],
            truncated: false,
        };
        if max_nodes < 2 {
            root.children.clear();
            root.truncated = true;
        }
        Ok(vec![root])
    }

    fn install(
        &self,
        device: &DeviceId,
        _path: &Path,
        _reinstall: bool,
    ) -> Result<(), EmulatorError> {
        self.input("install", device)
    }

    fn launch(
        &self,
        device: &DeviceId,
        _app: &str,
        _activity: Option<&str>,
        _args: &[String],
    ) -> Result<(), EmulatorError> {
        self.input("launch", device)
    }

    fn open_url(&self, device: &DeviceId, _url: &str) -> Result<(), EmulatorError> {
        self.input("open_url", device)
    }

    fn permission(
        &self,
        device: &DeviceId,
        _op: PermissionOp,
        _app: Option<&str>,
        _permission: Option<&str>,
    ) -> Result<(), EmulatorError> {
        self.input("permission", device)
    }

    fn logs(&self, device: &DeviceId, query: &LogQuery) -> Result<Vec<LogEntry>, EmulatorError> {
        self.input("logs", device)?;
        Ok((0..query.lines.min(3))
            .map(|n| LogEntry {
                timestamp: None,
                level: Some("I".into()),
                tag: Some("Fake".into()),
                pid: Some(1),
                message: format!("line {n}"),
            })
            .collect())
    }

    fn exec(&self, device: &DeviceId, command: &str) -> Result<String, EmulatorError> {
        self.input("exec", device)?;
        Ok(format!("fake: {command}"))
    }

    /// Supports what the real backend of its platform supports, and records
    /// `"action:<name> <device>"`.
    fn action(
        &self,
        device: &DeviceId,
        action: &DeviceAction,
    ) -> Result<serde_json::Value, EmulatorError> {
        let platform = self.platform();
        let supported = match action {
            DeviceAction::FrontmostApp
            | DeviceAction::ListApps
            | DeviceAction::Terminate { .. }
            | DeviceAction::Uninstall { .. } => true,
            DeviceAction::ClearData { .. } | DeviceAction::Panel(_) => {
                platform == Platform::Android
            }
            DeviceAction::Push { .. }
            | DeviceAction::MemoryWarning
            | DeviceAction::SoftwareKeyboard
            | DeviceAction::RepairInput
            | DeviceAction::AccessibilitySettings { .. }
            | DeviceAction::Camera(_) => platform == Platform::Ios,
            DeviceAction::Audio(_) | DeviceAction::Displays | DeviceAction::SetDisplay(_) => {
                platform == Platform::Android
            }
            DeviceAction::StartRecording { .. }
            | DeviceAction::StopRecording
            | DeviceAction::LogStream { .. } => true,
            DeviceAction::Pose { .. } | DeviceAction::DeviceInfo => false,
        };
        if !supported {
            return Err(action.unsupported(platform));
        }
        self.input(&format!("action:{}", action.name()), device)?;
        match action {
            DeviceAction::StartRecording { path } => {
                let file = path.clone();
                let state = self.recordings.start(device.as_str(), path, move |_| {
                    Ok(Box::new(FakeRecording(file)) as Box<dyn crate::recording::ActiveRecording>)
                })?;
                return Ok(serde_json::to_value(state).unwrap_or_default());
            }
            DeviceAction::StopRecording => {
                let done = self.recordings.stop(device.as_str())?;
                return Ok(serde_json::to_value(done).unwrap_or_default());
            }
            DeviceAction::LogStream { .. }
            | DeviceAction::Audio(_)
            | DeviceAction::Displays
            | DeviceAction::SetDisplay(_)
            | DeviceAction::AccessibilitySettings { .. }
            | DeviceAction::Camera(_) => return Ok(self.extra(device, action)),
            _ => {}
        }
        if *action == DeviceAction::RepairInput {
            self.state().blocked = None;
        }
        Ok(match action {
            DeviceAction::FrontmostApp => serde_json::json!({"app": "dev.socode.fake", "pid": 1}),
            DeviceAction::ListApps => serde_json::json!({"apps": [{"app": "dev.socode.fake"}]}),
            _ => serde_json::json!({"ok": true}),
        })
    }
}

// ---------------------------------------------------------------------------
// The NV12 test pattern

/// Eight colour bars (white, yellow, cyan, green, magenta, red, blue, black)
/// with a white band at `phase` rows from the top, as full-range BT.601 YUV.
const BARS: [[u8; 3]; 8] = [
    [255, 255, 255],
    [255, 255, 0],
    [0, 255, 255],
    [0, 255, 0],
    [255, 0, 255],
    [255, 0, 0],
    [0, 0, 255],
    [0, 0, 0],
];

/// Full-range BT.601 YCbCr for an RGB colour.
pub fn rgb_to_ycbcr(rgb: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = rgb.map(f64::from);
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let cb = 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    [y, cb, cr].map(|v| v.round().clamp(0.0, 255.0) as u8)
}

/// The colour of pixel (x, y) of the pattern.
pub fn pattern_rgb(x: u32, y: u32, width: u32, height: u32, phase: u32) -> [u8; 3] {
    let band = (height / 16).max(2);
    let band_top = phase % height.max(1);
    if y >= band_top && y < band_top + band {
        return [255, 255, 255];
    }
    let bar = (x as u64 * 8 / width.max(1) as u64).min(7) as usize;
    BARS[bar]
}

/// Writes the pattern into the two NV12 planes. `y_plane` has `y_stride`
/// bytes per row and `height` rows; `uv_plane` has `uv_stride` bytes per row
/// and `height / 2` rows of interleaved Cb, Cr.
pub fn fill_nv12(
    y_plane: &mut [u8],
    y_stride: usize,
    uv_plane: &mut [u8],
    uv_stride: usize,
    width: u32,
    height: u32,
    phase: u32,
) {
    for y in 0..height {
        let row = &mut y_plane[y as usize * y_stride..][..width as usize];
        for x in 0..width {
            row[x as usize] = rgb_to_ycbcr(pattern_rgb(x, y, width, height, phase))[0];
        }
    }
    for cy in 0..height / 2 {
        let row = &mut uv_plane[cy as usize * uv_stride..][..width as usize];
        for cx in 0..width / 2 {
            let [_, cb, cr] = rgb_to_ycbcr(pattern_rgb(cx * 2, cy * 2, width, height, phase));
            row[cx as usize * 2] = cb;
            row[cx as usize * 2 + 1] = cr;
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::fill_nv12;
    use crate::contract::{PixelBuffer, PIXEL_FORMAT_NV12_FULL};
    use crate::error::{EmulatorError, ErrorCode};
    use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};
    use objc2_core_video::{
        kCVPixelBufferIOSurfacePropertiesKey, kCVReturnSuccess, CVPixelBuffer, CVPixelBufferCreate,
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    use std::ptr::NonNull;

    fn failed(what: &str, status: i32) -> EmulatorError {
        EmulatorError::new(
            ErrorCode::HelperFailed,
            format!("{what} failed with CoreVideo status {status}."),
        )
    }

    /// An IOSurface-backed NV12 full-range buffer, not yet filled.
    pub fn create_nv12(width: u32, height: u32) -> Result<PixelBuffer, EmulatorError> {
        let surface_props = CFDictionary::<CFString, CFType>::empty();
        // SAFETY: the key is a CoreVideo constant string.
        let key: &CFString = unsafe { kCVPixelBufferIOSurfacePropertiesKey };
        let value: &CFType = &surface_props;
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&[key], &[value]);
        let mut out: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: valid attributes and an out pointer to a local.
        let status = unsafe {
            CVPixelBufferCreate(
                None,
                width as usize,
                height as usize,
                PIXEL_FORMAT_NV12_FULL,
                Some(attributes.as_opaque()),
                NonNull::from(&mut out),
            )
        };
        if status != kCVReturnSuccess {
            return Err(failed("CVPixelBufferCreate", status));
        }
        let out = NonNull::new(out).ok_or_else(|| failed("CVPixelBufferCreate", status))?;
        // SAFETY: Create returns a +1 reference.
        Ok(PixelBuffer::new(unsafe { CFRetained::from_raw(out) }))
    }

    /// Redraws the pattern into `buffer` (NV12, as made by `create_nv12`).
    pub fn draw(buffer: &PixelBuffer, phase: u32) -> Result<(), EmulatorError> {
        let cv = buffer.as_cv();
        let (width, height) = (buffer.width(), buffer.height());
        // SAFETY: the buffer is valid; locked for writing, unlocked below.
        let status = unsafe { CVPixelBufferLockBaseAddress(cv, CVPixelBufferLockFlags(0)) };
        if status != kCVReturnSuccess {
            return Err(failed("CVPixelBufferLockBaseAddress", status));
        }
        let y_base = CVPixelBufferGetBaseAddressOfPlane(cv, 0) as *mut u8;
        let uv_base = CVPixelBufferGetBaseAddressOfPlane(cv, 1) as *mut u8;
        let y_stride = CVPixelBufferGetBytesPerRowOfPlane(cv, 0);
        let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(cv, 1);
        if !y_base.is_null() && !uv_base.is_null() {
            // SAFETY: while locked, each plane spans stride x rows bytes.
            let (y_plane, uv_plane) = unsafe {
                (
                    std::slice::from_raw_parts_mut(y_base, y_stride * height as usize),
                    std::slice::from_raw_parts_mut(uv_base, uv_stride * (height as usize / 2)),
                )
            };
            fill_nv12(y_plane, y_stride, uv_plane, uv_stride, width, height, phase);
        }
        // SAFETY: matches the lock above.
        unsafe { CVPixelBufferUnlockBaseAddress(cv, CVPixelBufferLockFlags(0)) };
        if y_base.is_null() || uv_base.is_null() {
            return Err(failed("CVPixelBufferGetBaseAddressOfPlane", -1));
        }
        Ok(())
    }
}

fn check_size(width: u32, height: u32) -> Result<(), EmulatorError> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(EmulatorError::invalid_argument(format!(
            "An NV12 frame needs an even, non-zero size, not {width}x{height}."
        )));
    }
    Ok(())
}

/// A new IOSurface-backed NV12 full-range ('420f') buffer holding the test
/// pattern with its band at `phase`.
#[cfg(target_os = "macos")]
pub fn nv12_test_pattern(
    width: u32,
    height: u32,
    phase: u32,
) -> Result<crate::contract::PixelBuffer, EmulatorError> {
    check_size(width, height)?;
    let buffer = mac::create_nv12(width, height)?;
    mac::draw(&buffer, phase)?;
    Ok(buffer)
}

#[cfg(target_os = "macos")]
fn publish_pattern(frames: &FrameSource, width: u32, height: u32) -> Result<(), EmulatorError> {
    frames.publish(nv12_test_pattern(width, height, 0)?);
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn publish_pattern(_frames: &FrameSource, width: u32, height: u32) -> Result<(), EmulatorError> {
    check_size(width, height)
}

/// A thread that redraws the pattern in place `fps` times a second and
/// bumps the source, like the iOS helper's in-place surface. Stops when
/// dropped.
pub struct FakeFrames {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeFrames {
    pub fn start(
        frames: FrameSource,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self, EmulatorError> {
        check_size(width, height)?;
        #[cfg(target_os = "macos")]
        let buffer = {
            let buffer = nv12_test_pattern(width, height, 0)?;
            frames.publish(buffer.clone());
            buffer
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let period = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
        let thread = std::thread::Builder::new()
            .name("socode-emulator-fake-frames".into())
            .spawn(move || {
                let mut phase = 0u32;
                while !stop_flag.load(Ordering::Acquire) {
                    std::thread::sleep(period);
                    phase = phase.wrapping_add(4) % height;
                    #[cfg(target_os = "macos")]
                    if mac::draw(&buffer, phase).is_err() {
                        frames.set_disconnected(true);
                        return;
                    }
                    frames.bump();
                }
            })
            .map_err(|e| {
                EmulatorError::new(
                    ErrorCode::HelperFailed,
                    format!("Could not start the fake frame thread: {e}"),
                )
            })?;
        Ok(FakeFrames {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for FakeFrames {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_a_device_and_attaches() {
        let backend = FakeBackend::ios();
        let devices = backend.list_devices().unwrap();
        assert_eq!(devices.len(), 2);
        assert!(devices.iter().all(|d| d.state == DeviceState::Shutdown));

        assert_eq!(
            backend.resolve("iPhone 17 Pro").unwrap().as_str(),
            FAKE_IPHONE_UDID
        );
        assert_eq!(backend.resolve("ipad").unwrap().as_str(), FAKE_IPAD_UDID);
        assert_eq!(
            backend.resolve("nothing").unwrap_err().code,
            ErrorCode::DeviceNotFound
        );

        let boot = backend.ensure_booted("iPhone 17 Pro").unwrap();
        assert!(boot.booted_by_socode);
        assert!(
            !backend
                .ensure_booted(FAKE_IPHONE_UDID)
                .unwrap()
                .booted_by_socode
        );

        let info = backend.start_session(&boot.device).unwrap();
        assert!(matches!(info.stream, StreamKind::IosSurface { .. }));
        assert!(backend.session_alive(&info));
        assert_eq!(
            backend.running_device_ids().unwrap(),
            vec![boot.device.clone()]
        );
        backend.tap(&boot.device, 0.5, 0.5).unwrap();

        let sink = backend.input_sink(&boot.device).unwrap();
        sink.send(InputEvent::ReleaseAll).unwrap();
        assert_eq!(
            backend.input_events(&boot.device),
            vec![InputEvent::ReleaseAll]
        );

        let frames = backend.frame_source(&boot.device).unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(frames.size(), Some(FAKE_IOS_SIZE));

        backend.shutdown(&boot.device).unwrap();
        assert!(!backend.session_alive(&info));
        assert!(frames.generation() >= 1 || cfg!(not(target_os = "macos")));
        assert!(backend.calls().contains(&format!("tap {FAKE_IPHONE_UDID}")));
    }

    #[test]
    fn an_avd_gets_a_serial_when_booted() {
        let backend = FakeBackend::android();
        let boot = backend.ensure_booted(FAKE_AVD_NAME).unwrap();
        assert_eq!(boot.device.as_str(), FAKE_EMULATOR_SERIAL);
        backend.start_session(&boot.device).unwrap();
        assert!(!backend.supports_button(Button::Siri));
        assert_eq!(
            backend.button(&boot.device, Button::Siri).unwrap_err().code,
            ErrorCode::Unsupported
        );
        backend.shutdown(&boot.device).unwrap();
        assert_eq!(
            backend.list_devices().unwrap()[0].id,
            DeviceId::avd(FAKE_AVD_NAME)
        );
    }

    #[test]
    fn failures_census_and_outside_stops() {
        let backend = FakeBackend::ios();
        backend.fail_next(
            "start_session",
            EmulatorError::new(ErrorCode::HelperFailed, "no helper"),
        );
        let boot = backend.ensure_booted(FAKE_IPHONE_UDID).unwrap();
        assert_eq!(
            backend.start_session(&boot.device).unwrap_err().code,
            ErrorCode::HelperFailed
        );
        backend.start_session(&boot.device).unwrap();
        backend.set_census_unknown(true);
        assert_eq!(backend.running_device_ids(), None);
        backend.set_census_unknown(false);
        backend.stop_outside(&boot.device);
        assert_eq!(backend.running_device_ids(), Some(Vec::new()));
        assert_eq!(
            backend.tap(&boot.device, 0.1, 0.1).unwrap_err().code,
            ErrorCode::NotReady
        );
    }

    #[test]
    fn pattern_planes_hold_the_bars() {
        let (w, h) = (16u32, 32u32);
        let mut y_plane = vec![0u8; 16 * 32];
        let mut uv_plane = vec![0u8; 16 * 16];
        // Band rows 20..22 (height / 16 = 2).
        fill_nv12(&mut y_plane, 16, &mut uv_plane, 16, w, h, 20);
        // Column 0 is white, the last bar black.
        assert_eq!(y_plane[0], 255);
        assert_eq!(y_plane[15], 0);
        // Blue bar (x 12..14): Cb high.
        assert_eq!(uv_plane[12], rgb_to_ycbcr([0, 0, 255])[1]);
        assert!(uv_plane[12] > 200);
        // The band is white across the row.
        assert!(y_plane[20 * 16..21 * 16].iter().all(|&v| v == 255));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn fake_frames_are_iosurface_nv12() {
        use crate::contract::PIXEL_FORMAT_NV12_FULL;
        use objc2_core_video::{
            CVPixelBufferGetHeightOfPlane, CVPixelBufferGetIOSurface, CVPixelBufferGetPlaneCount,
            CVPixelBufferGetWidthOfPlane,
        };

        let buffer = nv12_test_pattern(390, 844, 0).unwrap();
        assert_eq!((buffer.width(), buffer.height()), (390, 844));
        assert_eq!(buffer.pixel_format(), PIXEL_FORMAT_NV12_FULL);
        let cv = buffer.as_cv();
        assert_eq!(CVPixelBufferGetPlaneCount(cv), 2);
        assert_eq!(CVPixelBufferGetWidthOfPlane(cv, 1), 195);
        assert_eq!(CVPixelBufferGetHeightOfPlane(cv, 1), 422);
        assert!(CVPixelBufferGetIOSurface(Some(cv)).is_some());
        assert!(nv12_test_pattern(391, 844, 0).is_err());

        let source = FrameSource::new();
        let animation = FakeFrames::start(source.clone(), 64, 64, 120).unwrap();
        let first = source.latest().unwrap();
        assert_eq!(first.buffer_generation, 1);
        let later = source.wait_newer(first.generation, Duration::from_secs(5));
        assert!(later > first.generation);
        let again = source.latest().unwrap();
        assert!(again.buffer.same_buffer(&first.buffer));
        assert_eq!(again.buffer_generation, 1);
        drop(animation);
    }
}
