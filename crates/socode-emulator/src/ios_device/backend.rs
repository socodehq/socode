//! [`IosDeviceBackend`]: paired iPhones and iPads behind the backend
//! contract.

use super::devicectl::{
    self, AppInfo, DevicectlRunner, PhysicalDevice, Transport, XcrunDevicectl, INSTALL_TIMEOUT,
    QUERY_TIMEOUT,
};
use super::{SCREEN_NEEDS_CABLE, TOUCH_UNSUPPORTED};
use crate::contract::{
    Availability, AxNode, BootOutcome, Button, Capabilities, Device, DeviceAction, DeviceId,
    EmulatorBackend, FrameSource, Image, InputEvent, InputSink, LogEntry, LogQuery, Orientation,
    PermissionOp, Platform, SessionInfo, SetupProblem, SetupProblemKind, StopScope, StreamKind,
    TouchPoint,
};
use crate::error::{EmulatorError, ErrorCode};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Opens a device's screen into a frame source (AVFoundation in the app, a
/// fake in tests).
pub trait ScreenOpener: Send + Sync {
    fn open(&self, udid: &str, frames: FrameSource)
        -> Result<Box<dyn ScreenStream>, EmulatorError>;
}

/// A running screen mirror; dropping it stops the mirror.
pub trait ScreenStream: Send + Sync {
    fn is_alive(&self) -> bool;
}

/// The real screen: AVFoundation's screen capture device (macOS only).
#[derive(Clone, Copy, Debug, Default)]
pub struct AvCaptureScreens;

#[cfg(target_os = "macos")]
impl ScreenStream for super::capture::ScreenCapture {
    fn is_alive(&self) -> bool {
        super::capture::ScreenCapture::is_alive(self)
    }
}

impl ScreenOpener for AvCaptureScreens {
    #[cfg(target_os = "macos")]
    fn open(
        &self,
        udid: &str,
        frames: FrameSource,
    ) -> Result<Box<dyn ScreenStream>, EmulatorError> {
        let capture =
            super::capture::ScreenCapture::start(udid, frames, super::capture::APPEAR_TIMEOUT)?;
        Ok(Box::new(capture))
    }

    #[cfg(not(target_os = "macos"))]
    fn open(
        &self,
        _udid: &str,
        _frames: FrameSource,
    ) -> Result<Box<dyn ScreenStream>, EmulatorError> {
        Err(EmulatorError::unsupported(
            "Mirroring a device's screen needs macOS.",
        ))
    }
}

struct Session {
    frames: FrameSource,
    stream: Option<Box<dyn ScreenStream>>,
    /// Why there is no screen (no cable, capture failed).
    screen_note: Option<String>,
}

impl Session {
    fn alive(&self) -> bool {
        self.stream.as_ref().is_none_or(|s| s.is_alive())
    }
}

/// Paired physical iPhones and iPads through `xcrun devicectl`, with the
/// screen mirrored over USB.
///
/// Devices are `Platform::Ios` with `DeviceKind::Physical`; their id is
/// the hardware UDID. SOCode never boots or shuts them down. Apps are
/// listed, installed, launched and stopped with devicectl; touch, typing,
/// hardware buttons, the accessibility tree, permissions and logs answer
/// `emulator_unsupported` (an on-device test runner signed with the user's
/// team would be needed).
pub struct IosDeviceBackend {
    runner: Arc<dyn DevicectlRunner>,
    screens: Arc<dyn ScreenOpener>,
    known: Mutex<Vec<PhysicalDevice>>,
    sessions: Mutex<HashMap<String, Session>>,
}

impl Default for IosDeviceBackend {
    fn default() -> Self {
        IosDeviceBackend::new(
            Arc::new(XcrunDevicectl::default()),
            Arc::new(AvCaptureScreens),
        )
    }
}

fn not_found(selector: &str) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::DeviceNotFound,
        format!("No paired iPhone or iPad matches \"{selector}\"."),
    )
}

/// The unsupported answer of every input call.
pub fn touch_unsupported() -> EmulatorError {
    EmulatorError::unsupported(TOUCH_UNSUPPORTED)
}

/// A temporary file path for one screenshot.
fn screenshot_path() -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "socode-ios-device-{}-{}.png",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

impl IosDeviceBackend {
    pub fn new(runner: Arc<dyn DevicectlRunner>, screens: Arc<dyn ScreenOpener>) -> Self {
        IosDeviceBackend {
            runner,
            screens,
            known: Mutex::new(Vec::new()),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self, args: Vec<String>) -> Result<Value, EmulatorError> {
        self.runner.run(&args, QUERY_TIMEOUT)
    }

    /// The paired iPhones and iPads devicectl lists now (also cached for
    /// `owns`).
    pub fn physical_devices(&self) -> Result<Vec<PhysicalDevice>, EmulatorError> {
        let result = self.run(devicectl::list_devices_args())?;
        let devices = devicectl::parse_devices(&result);
        *self.known.lock().unwrap_or_else(|e| e.into_inner()) = devices.clone();
        Ok(devices)
    }

    /// One device by id, listing again when the cache does not know it.
    fn device(&self, id: &DeviceId) -> Result<PhysicalDevice, EmulatorError> {
        let cached = self
            .known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|d| d.udid.eq_ignore_ascii_case(id.as_str()))
            .cloned();
        if let Some(device) = cached {
            return Ok(device);
        }
        self.physical_devices()?
            .into_iter()
            .find(|d| d.udid.eq_ignore_ascii_case(id.as_str()))
            .ok_or_else(|| not_found(id.as_str()))
    }

    /// A device that can be used now (paired, reachable, on).
    fn usable(&self, id: &DeviceId) -> Result<PhysicalDevice, EmulatorError> {
        let device = self.device(id)?;
        match device.unavailable_reason() {
            Some(reason) => Err(EmulatorError::new(
                ErrorCode::DeviceUnavailable,
                format!("{}: {reason}", device.name),
            )),
            None => Ok(device),
        }
    }

    /// Why the session of `device` shows no screen (no cable, or the
    /// capture failed), for the tab to show in place of the screen.
    pub fn screen_note(&self, device: &DeviceId) -> Option<String> {
        self.sessions()
            .get(device.as_str())
            .and_then(|s| s.screen_note.clone())
    }

    /// What `devicectl device info details` and `lockState` say, as JSON:
    /// `{name, model, product_type, os_version, connection, developer_mode,
    /// locked}`. Read-only.
    pub fn info(&self, device: &DeviceId) -> Result<Value, EmulatorError> {
        let known = self.usable(device)?;
        let details = self.run(devicectl::details_args(&known.udid))?;
        let fresh = PhysicalDevice::parse(&details).unwrap_or(known);
        let locked = self
            .run(devicectl::lock_state_args(&fresh.udid))
            .ok()
            .and_then(|r| devicectl::parse_locked(&r));
        Ok(json!({
            "name": fresh.name,
            "model": fresh.model,
            "product_type": fresh.product_type,
            "os_version": fresh.os_version,
            "connection": fresh.transport.as_str(),
            "developer_mode": fresh.developer_mode,
            "locked": locked,
            "screen": if fresh.transport == Transport::Usb { Value::Null } else { json!(SCREEN_NEEDS_CABLE) },
        }))
    }

    /// The apps the user installed (developer and removable apps).
    pub fn apps(&self, device: &DeviceId) -> Result<Vec<AppInfo>, EmulatorError> {
        let known = self.usable(device)?;
        Ok(devicectl::parse_apps(
            &self.run(devicectl::apps_args(&known.udid))?,
        ))
    }

    /// Stops a running app: finds its process among the running ones and
    /// terminates it. Answers whether it was running.
    fn terminate(&self, device: &DeviceId, bundle_id: &str) -> Result<bool, EmulatorError> {
        let known = self.usable(device)?;
        let apps = self.apps(device)?;
        let app = apps
            .iter()
            .find(|a| a.bundle_id == bundle_id)
            .ok_or_else(|| {
                EmulatorError::new(
                    ErrorCode::InvalidArgument,
                    format!("{bundle_id} is not installed on {}.", known.name),
                )
            })?;
        let processes =
            devicectl::parse_processes(&self.run(devicectl::processes_args(&known.udid))?);
        let Some(pid) = devicectl::pid_of_app(app, &processes) else {
            return Ok(false);
        };
        self.run(devicectl::terminate_args(&known.udid, pid))?;
        Ok(true)
    }
}

/// The tab's input channel of a physical device: everything but "release
/// all" is unsupported.
struct NoInput;

impl InputSink for NoInput {
    fn send(&self, event: InputEvent) -> Result<(), EmulatorError> {
        match event {
            InputEvent::ReleaseAll => Ok(()),
            _ => Err(touch_unsupported()),
        }
    }
}

/// The session's stream kind: the screen capture device in SOCode's own
/// process (no helper).
pub fn stream_kind(udid: &str) -> StreamKind {
    StreamKind::ScreenCapture {
        udid: udid.to_string(),
    }
}

impl EmulatorBackend for IosDeviceBackend {
    fn platform(&self) -> Platform {
        Platform::Ios
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            install: true,
            launch: true,
            permissions: false,
            accessibility: false,
            logs: false,
            open_url: true,
            rotate: false,
            screenshot_fallback: true,
        }
    }

    fn supported_on_host(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn availability(&self) -> Availability {
        if !self.supported_on_host() {
            return Availability {
                available: false,
                problem: Some(SetupProblem::new(
                    SetupProblemKind::NotMacos,
                    "Physical iPhones and iPads need macOS.",
                )),
                sdk_path: None,
                devices: Vec::new(),
            };
        }
        match self.list_devices() {
            Ok(devices) => Availability {
                available: true,
                problem: None,
                sdk_path: None,
                devices,
            },
            Err(error) => Availability {
                available: false,
                problem: Some(SetupProblem::new(
                    SetupProblemKind::Xcode,
                    format!(
                        "Physical iPhones and iPads need Xcode's devicectl: {}",
                        error.message
                    ),
                )),
                sdk_path: None,
                devices: Vec::new(),
            },
        }
    }

    fn list_devices(&self) -> Result<Vec<Device>, EmulatorError> {
        Ok(self
            .physical_devices()?
            .iter()
            .map(PhysicalDevice::to_device)
            .collect())
    }

    fn running_device_ids(&self) -> Option<Vec<DeviceId>> {
        let devices = self.physical_devices().ok()?;
        Some(
            devices
                .iter()
                .filter(|d| d.unavailable_reason().is_none())
                .map(|d| DeviceId::new(&d.udid))
                .collect(),
        )
    }

    fn owns(&self, selector: &str) -> bool {
        let selector = selector.trim();
        devicectl::is_hardware_udid(selector)
            || self
                .known
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|d| d.udid.eq_ignore_ascii_case(selector))
    }

    fn resolve(&self, selector: &str) -> Result<DeviceId, EmulatorError> {
        let wanted = selector.trim();
        if wanted.is_empty() {
            return Err(EmulatorError::invalid_argument(
                "The device selector is empty.",
            ));
        }
        let devices = self.physical_devices()?;
        let id = |d: &PhysicalDevice| DeviceId::new(&d.udid);
        if let Some(device) = devices.iter().find(|d| {
            d.udid.eq_ignore_ascii_case(wanted) || d.identifier.eq_ignore_ascii_case(wanted)
        }) {
            return Ok(id(device));
        }
        let lower = wanted.to_lowercase();
        let several = |matches: &[&PhysicalDevice]| {
            EmulatorError::new(
                ErrorCode::DeviceNotFound,
                format!(
                    "\"{wanted}\" matches several devices: {}. Use a UDID.",
                    matches
                        .iter()
                        .map(|d| format!("{} ({})", d.name, d.udid))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        };
        let exact: Vec<&PhysicalDevice> = devices
            .iter()
            .filter(|d| d.name.to_lowercase() == lower)
            .collect();
        match exact.as_slice() {
            [one] => return Ok(id(one)),
            [] => {}
            many => return Err(several(many)),
        }
        let partial: Vec<&PhysicalDevice> = devices
            .iter()
            .filter(|d| d.name.to_lowercase().contains(&lower))
            .collect();
        match partial.as_slice() {
            [one] => Ok(id(one)),
            [] => Err(not_found(wanted)),
            many => Err(several(many)),
        }
    }

    fn ensure_booted(&self, selector: &str) -> Result<BootOutcome, EmulatorError> {
        let device = self.resolve(selector)?;
        self.usable(&device)?;
        Ok(BootOutcome {
            device,
            booted_by_socode: false,
        })
    }

    fn start_session(&self, device: &DeviceId) -> Result<SessionInfo, EmulatorError> {
        let known = self.usable(device)?;
        let info = SessionInfo {
            device: DeviceId::new(&known.udid),
            platform: Platform::Ios,
            stream: stream_kind(&known.udid),
            booted_by_socode: false,
        };
        if self.sessions().get(&known.udid).is_some_and(Session::alive) {
            return Ok(info);
        }
        // Stop a dead mirror before opening a new one.
        self.sessions().remove(&known.udid);
        let frames = FrameSource::new();
        let (stream, screen_note) = match known.transport {
            Transport::Usb => match self.screens.open(&known.udid, frames.clone()) {
                Ok(stream) => (Some(stream), None),
                Err(error) => (None, Some(error.message)),
            },
            _ => (None, Some(SCREEN_NEEDS_CABLE.to_string())),
        };
        if stream.is_none() {
            frames.set_disconnected(true);
        }
        self.sessions().insert(
            known.udid.clone(),
            Session {
                frames,
                stream,
                screen_note,
            },
        );
        Ok(info)
    }

    fn session_alive(&self, info: &SessionInfo) -> bool {
        self.sessions()
            .get(info.device.as_str())
            .is_some_and(Session::alive)
    }

    fn stop_session(&self, device: &DeviceId, _scope: StopScope) {
        let session = self.sessions().remove(device.as_str());
        // Dropped outside the lock: stopping AVFoundation can take a moment.
        drop(session);
    }

    /// SOCode never turns a physical device off.
    fn shutdown(&self, _device: &DeviceId) -> Result<(), EmulatorError> {
        Ok(())
    }

    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        self.sessions()
            .get(device.as_str())
            .map(|s| s.frames.clone())
    }

    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        self.sessions()
            .contains_key(device.as_str())
            .then(|| Arc::new(NoInput) as Arc<dyn InputSink>)
    }

    fn screen_note(&self, device: &DeviceId) -> Option<String> {
        IosDeviceBackend::screen_note(self, device)
    }

    fn input_blocked(&self, _device: &DeviceId) -> Option<String> {
        None
    }

    fn tap(&self, _device: &DeviceId, _x: f64, _y: f64) -> Result<(), EmulatorError> {
        Err(touch_unsupported())
    }

    fn gesture(&self, _device: &DeviceId, _points: &[TouchPoint]) -> Result<(), EmulatorError> {
        Err(touch_unsupported())
    }

    fn type_text(&self, _device: &DeviceId, _text: &str) -> Result<(), EmulatorError> {
        Err(touch_unsupported())
    }

    fn button(&self, _device: &DeviceId, button: Button) -> Result<(), EmulatorError> {
        Err(EmulatorError::unsupported(format!(
            "The {} button cannot be pressed on a physical iPhone; use a simulator.",
            button.as_str()
        )))
    }

    fn supports_button(&self, _button: Button) -> bool {
        false
    }

    /// devicectl's `orientation set` only works where the device allows it
    /// (not on iPhones in general); a refusal answers `emulator_unsupported`.
    fn rotate(&self, device: &DeviceId, orientation: Orientation) -> Result<(), EmulatorError> {
        let known = self.usable(device)?;
        let name = match orientation {
            Orientation::Portrait => "portrait",
            Orientation::PortraitUpsideDown => "portraitUpsideDown",
            Orientation::LandscapeLeft => "landscapeLeft",
            Orientation::LandscapeRight => "landscapeRight",
        };
        self.run(devicectl::orientation_args(&known.udid, name))
            .map(|_| ())
            .map_err(|error| match error.code {
                ErrorCode::CommandFailed => EmulatorError::unsupported(format!(
                    "{} cannot be rotated from the Mac: {}",
                    known.name, error.message
                )),
                _ => error,
            })
    }

    /// `devicectl device capture screenshot`, used when no mirrored frame
    /// exists (a device on the network).
    fn screenshot(&self, device: &DeviceId) -> Result<Image, EmulatorError> {
        let known = self.usable(device)?;
        let path = screenshot_path();
        let result = self.run(devicectl::screenshot_args(&known.udid, &path));
        let bytes = std::fs::read(&path);
        let _ = std::fs::remove_file(&path);
        result?;
        let bytes = bytes.map_err(|e| {
            EmulatorError::new(
                ErrorCode::CommandFailed,
                format!("devicectl saved no screenshot: {e}."),
            )
        })?;
        let (width, height) = devicectl::png_size(&bytes).ok_or_else(|| {
            EmulatorError::new(
                ErrorCode::CommandFailed,
                "devicectl's screenshot is not a PNG.",
            )
        })?;
        Ok(Image {
            mime: "image/png",
            bytes,
            width,
            height,
        })
    }

    fn accessibility(
        &self,
        _device: &DeviceId,
        _max_nodes: usize,
    ) -> Result<Vec<AxNode>, EmulatorError> {
        Err(EmulatorError::unsupported(
            "The accessibility tree of a physical iPhone is not available; use a simulator.",
        ))
    }

    /// Installs an `.app` bundle built for devices (or an `.ipa`), signed
    /// for this device. Installing again replaces the app, so `reinstall`
    /// changes nothing.
    fn install(
        &self,
        device: &DeviceId,
        path: &Path,
        _reinstall: bool,
    ) -> Result<(), EmulatorError> {
        let known = self.usable(device)?;
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if !matches!(extension.as_deref(), Some("app" | "ipa")) {
            return Err(EmulatorError::invalid_argument(format!(
                "{} is not an .app bundle or an .ipa.",
                path.display()
            )));
        }
        if !path.exists() {
            return Err(EmulatorError::invalid_argument(format!(
                "{} does not exist.",
                path.display()
            )));
        }
        self.runner
            .run(&devicectl::install_args(&known.udid, path), INSTALL_TIMEOUT)
            .map(|_| ())
    }

    fn launch(
        &self,
        device: &DeviceId,
        app: &str,
        _activity: Option<&str>,
        args: &[String],
    ) -> Result<(), EmulatorError> {
        let known = self.usable(device)?;
        if app.trim().is_empty() {
            return Err(EmulatorError::invalid_argument(
                "The app's bundle id is empty.",
            ));
        }
        self.run(devicectl::launch_args(&known.udid, app.trim(), args))
            .map(|_| ())
    }

    fn open_url(&self, device: &DeviceId, url: &str) -> Result<(), EmulatorError> {
        let known = self.usable(device)?;
        if url.trim().is_empty() {
            return Err(EmulatorError::invalid_argument("The URL is empty."));
        }
        self.run(devicectl::open_url_args(&known.udid, url.trim()))
            .map(|_| ())
    }

    fn permission(
        &self,
        _device: &DeviceId,
        _op: PermissionOp,
        _app: Option<&str>,
        _permission: Option<&str>,
    ) -> Result<(), EmulatorError> {
        Err(EmulatorError::unsupported(
            "Privacy permissions of a physical iPhone can only be changed on the device.",
        ))
    }

    fn logs(&self, _device: &DeviceId, _query: &LogQuery) -> Result<Vec<LogEntry>, EmulatorError> {
        Err(EmulatorError::unsupported(
            "Logs of a physical iPhone are not available here yet; Console.app shows them.",
        ))
    }

    fn exec(&self, _device: &DeviceId, _command: &str) -> Result<String, EmulatorError> {
        Err(EmulatorError::unsupported(
            "Commands cannot run on a physical iPhone.",
        ))
    }

    fn action(&self, device: &DeviceId, action: &DeviceAction) -> Result<Value, EmulatorError> {
        match action {
            DeviceAction::ListApps => {
                let apps: Vec<Value> = self
                    .apps(device)?
                    .into_iter()
                    .map(|a| {
                        let mut app = json!({ "app": a.bundle_id });
                        if let Some(name) = a.name {
                            app["name"] = json!(name);
                        }
                        if let Some(version) = a.version {
                            app["version"] = json!(version);
                        }
                        app
                    })
                    .collect();
                Ok(json!({ "apps": apps }))
            }
            DeviceAction::Terminate { app } => {
                let was_running = self.terminate(device, app)?;
                Ok(json!({ "app": app, "was_running": was_running }))
            }
            DeviceAction::Uninstall { app } => {
                let known = self.usable(device)?;
                self.run(devicectl::uninstall_args(&known.udid, app))?;
                Ok(json!({ "app": app }))
            }
            DeviceAction::DeviceInfo => self.info(device),
            DeviceAction::FrontmostApp
            | DeviceAction::StartRecording { .. }
            | DeviceAction::StopRecording
            | DeviceAction::LogStream { .. }
            | DeviceAction::Audio(_)
            | DeviceAction::Displays
            | DeviceAction::SetDisplay(_)
            | DeviceAction::AccessibilitySettings { .. }
            | DeviceAction::Camera(_)
            | DeviceAction::Pose { .. }
            | DeviceAction::SoftwareKeyboard
            | DeviceAction::RepairInput
            | DeviceAction::MemoryWarning
            | DeviceAction::Push { .. }
            | DeviceAction::ClearData { .. }
            | DeviceAction::Panel(_) => Err(EmulatorError::unsupported(format!(
                "{} is not supported on a physical iPhone.",
                action.name()
            ))),
        }
    }
}
