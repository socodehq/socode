//! [`IosBackend`]: the [`EmulatorBackend`] for iOS Simulators (P3).
//!
//! Devices come from `xcrun simctl`; a session is one `socode-sim-helper`
//! per device (decision 5) whose framebuffer reaches the app over Mach and
//! whose commands (input, accessibility, Device Hub flag) go over its
//! stdin. Device ids are UDIDs.
//!
//! Lifecycle rules (task.md, "A7, A8, A15 for iOS", "Helper IPC"):
//! - Concurrent boots of one simulator share one boot (A3).
//! - A start whose helper is not ready is tried twice (A21); a start that
//!   finds no framebuffer shuts the simulator down, boots it and starts
//!   once more, then asks the user to erase it (A7). Other start failures
//!   never recycle the simulator.
//! - A helper that dies during a session is restarted once into the same
//!   frame source (F5); after that, tools answer `emulator_helper_failed`
//!   with the helper's last stderr lines.
//! - The helper itself exits when the app or the simulator goes away (A8,
//!   A15); `stop_session` with `include_orphaned` also stops helpers of this
//!   simulator whose app died (parent pid 1), checked with `proc_pidpath`.

use super::client::{find_helper, HelperProcess};
use super::helper_ipc::{Command, Event};
use super::simctl::{self, SimList, Simctl};
use super::{logs, simctl::DEVICE_HUB_KEY};
use crate::ax::{self, RawAxNode, Rect};
use crate::command::{self as runner, tail_chars};
use crate::contract::{
    Availability, AxNode, BootOutcome, Button, Capabilities, Device, DeviceAction, DeviceId,
    DeviceState, EmulatorBackend, FrameSource, Image, InputEvent, InputSink, KeyFrame, LogEntry,
    LogQuery, Orientation, PermissionOp, Platform, SessionInfo, SetupProblem, SetupProblemKind,
    StopScope, StreamKind, Subscription, TouchPoint,
};
use crate::error::{EmulatorError, ErrorCode};
use crate::keyboard;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// iOS boot: poll every 700 ms until Booted, at most 22 s (Orca's values).
const BOOT_POLL: Duration = Duration::from_millis(700);
const BOOT_WAIT: Duration = Duration::from_secs(22);
/// Waiting for "Shutting Down" to finish before a boot.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);
const INPUT_TIMEOUT: Duration = Duration::from_secs(10);
const AX_TIMEOUT: Duration = Duration::from_secs(25);
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// The Device Hub answer is reused this long (F1).
const DEVICE_HUB_CACHE: Duration = Duration::from_secs(5);
/// Agent text longer than this goes through the pasteboard: typing it key
/// by key would outlast the tool's 30 s.
pub const MAX_TYPED_CHARS: usize = 400;

/// F1's sentence, when SOCode cannot type through Device Hub.
pub const DEVICE_HUB_MESSAGE: &str = "Xcode's Device Hub has taken over input for this simulator, so taps and typing won't reach it. Quit Device Hub, then attach the simulator again, or repair input (closes the simulator's running apps). To type through Device Hub meanwhile, allow SOCode in System Settings > Privacy & Security > Accessibility.";
/// F1's sentence when typing goes through Device Hub (the Accessibility
/// permission is granted).
pub const DEVICE_HUB_TYPING_MESSAGE: &str = "Xcode's Device Hub has taken over input for this simulator: typing reaches it through Device Hub while Device Hub shows this simulator, but taps and gestures don't. Quit Device Hub, then attach the simulator again, or repair input (closes the simulator's running apps).";

/// Whether keys can go through Device Hub while it holds the input (F1):
/// the route is on and SOCode has the Accessibility permission, which the
/// helper it spawns shares (open question 10).
pub fn device_hub_typing() -> bool {
    !super::device_hub_keyboard::disabled_by(
        std::env::var(super::device_hub_keyboard::ENV_DISABLE)
            .ok()
            .as_deref(),
    ) && super::device_hub_keyboard::post_event_access()
}
/// D20's confirmation.
pub const REPAIR_CONFIRMATION: &str =
    "This restarts the simulator's home screen and closes running apps.";

/// A7's sentence after a second start without a framebuffer.
pub fn erase_message(udid: &str) -> String {
    format!(
        "Simulator {udid} keeps booting without a working display, even after a reboot. Erase it with `xcrun simctl erase {udid}` or recreate it in Xcode > Window > Devices and Simulators."
    )
}

/// What the backend needs from the app.
#[derive(Clone, Debug, Default)]
pub struct IosConfig {
    /// `socode-sim-helper`; found with [`find_helper`] when `None`.
    pub helper: Option<PathBuf>,
    pub simctl: Simctl,
}

/// One result shared by every caller waiting on the same work.
struct Once<T> {
    result: Mutex<Option<Result<T, EmulatorError>>>,
    done: Condvar,
}

fn once<T: Clone>(
    map: &Mutex<HashMap<String, Arc<Once<T>>>>,
    key: &str,
    work: impl FnOnce() -> Result<T, EmulatorError>,
) -> Result<T, EmulatorError> {
    let (slot, owner) = {
        let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(key) {
            Some(slot) => (slot.clone(), false),
            None => {
                let slot = Arc::new(Once {
                    result: Mutex::new(None),
                    done: Condvar::new(),
                });
                map.insert(key.to_string(), slot.clone());
                (slot, true)
            }
        }
    };
    if owner {
        let result = work();
        *slot.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(result.clone());
        slot.done.notify_all();
        map.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
        return result;
    }
    let mut result = slot.result.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(result) = result.as_ref() {
            return result.clone();
        }
        result = slot.done.wait(result).unwrap_or_else(|e| e.into_inner());
    }
}

// ---------------------------------------------------------------------------
// Sessions

/// One simulator's helper, restarted at most once (F5).
struct IosSession {
    udid: String,
    helper_path: PathBuf,
    frames: FrameSource,
    helper: Mutex<Arc<HelperProcess>>,
    restarts: AtomicU32,
    /// The helper said `device_gone` (A15).
    gone: Arc<AtomicBool>,
    /// `stop_session` ended this session: its helper is never restarted
    /// (input still queued by a tab that switched away is dropped).
    stopped: AtomicBool,
    /// L9: frame ticks are held back while no tab draws the device.
    paused: AtomicBool,
    /// What the helper was last told about `paused`; sends are serialized.
    paused_sent: Mutex<bool>,
    /// UIInterfaceOrientation from the helper's `config` events.
    orientation: Arc<AtomicU32>,
    events: Mutex<Option<Subscription>>,
    input: mpsc::Sender<InputEvent>,
}

impl IosSession {
    fn watch(&self, helper: &HelperProcess) {
        let gone = self.gone.clone();
        let orientation = self.orientation.clone();
        let frames = self.frames.clone();
        let subscription = helper.on_event(move |event| match event {
            Event::DeviceGone { .. } => {
                gone.store(true, Ordering::Release);
                frames.set_disconnected(true);
            }
            Event::Config { orientation: o, .. } => orientation.store(*o, Ordering::Release),
            Event::CaptureError { code, message } => {
                eprintln!("emulator: simulator capture error {code}: {message}");
            }
        });
        *self.events.lock().unwrap_or_else(|e| e.into_inner()) = Some(subscription);
    }

    fn current(&self) -> Arc<HelperProcess> {
        self.helper
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn alive(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && !self.gone.load(Ordering::Acquire)
            && (!self.current().has_exited() || self.restarts.load(Ordering::Acquire) == 0)
    }

    /// The live helper, restarting a dead one once (F5).
    fn helper(&self) -> Result<Arc<HelperProcess>, EmulatorError> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(session_ended());
        }
        if self.gone.load(Ordering::Acquire) {
            return Err(EmulatorError::new(
                ErrorCode::HelperFailed,
                format!("Simulator {} shut down; attach it again.", self.udid),
            ));
        }
        let mut current = self.helper.lock().unwrap_or_else(|e| e.into_inner());
        if !current.has_exited() {
            return Ok(current.clone());
        }
        let tail = current.stderr_tail();
        if self.restarts.fetch_add(1, Ordering::AcqRel) > 0 {
            return Err(helper_died(&tail));
        }
        eprintln!(
            "emulator: the simulator helper of {} stopped; restarting it once",
            self.udid
        );
        let restarted =
            start_helper(&self.helper_path, &self.udid, self.frames.clone()).map_err(|e| {
                EmulatorError::new(
                    ErrorCode::HelperFailed,
                    format!("{} (restart after: {})", e.message, tail_text(&tail)),
                )
            })?;
        let restarted = Arc::new(restarted);
        self.watch(&restarted);
        self.apply_pause(&restarted);
        *current = restarted.clone();
        Ok(restarted)
    }

    /// Tells a (new) helper whether frame ticks are paused (L9).
    fn apply_pause(&self, helper: &HelperProcess) {
        let mut sent = self.paused_sent.lock().unwrap_or_else(|e| e.into_inner());
        let paused = self.paused.load(Ordering::Acquire);
        if paused {
            let _ = helper.request(Command::PauseFrames { paused }, INPUT_TIMEOUT);
        }
        *sent = paused;
    }

    /// Brings the helper to the newest wanted pause state; callers race,
    /// the lock makes the last one win.
    fn sync_pause(&self) {
        let mut sent = self.paused_sent.lock().unwrap_or_else(|e| e.into_inner());
        let paused = self.paused.load(Ordering::Acquire);
        if *sent == paused || self.stopped.load(Ordering::Acquire) {
            return;
        }
        let helper = self.current();
        if helper.has_exited() {
            return;
        }
        match helper.request(Command::PauseFrames { paused }, INPUT_TIMEOUT) {
            Ok(_) => *sent = paused,
            Err(error) => eprintln!("emulator: pausing the simulator frames failed: {error}"),
        }
    }

    /// A command, retried once on a restarted helper when the helper died
    /// under it.
    fn request(&self, command: Command, timeout: Duration) -> Result<Value, EmulatorError> {
        let helper = self.helper()?;
        match helper.request(command.clone(), timeout) {
            Err(error) if error.code == ErrorCode::HelperFailed && helper.has_exited() => {
                self.helper()?.request(command, timeout)
            }
            other => other,
        }
    }
}

fn session_ended() -> EmulatorError {
    EmulatorError::new(ErrorCode::NotReady, "The simulator session has ended.")
}

fn tail_text(lines: &[String]) -> String {
    let tail = lines[lines.len().saturating_sub(5)..].join("\n");
    if tail.is_empty() {
        "no output".into()
    } else {
        tail
    }
}

fn helper_died(tail: &[String]) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::HelperFailed,
        format!(
            "The simulator helper stopped again after a restart:\n{}",
            tail_text(tail)
        ),
    )
}

/// Whether a start failed because the simulator has no framebuffer (A7).
fn is_framebuffer_missing(error: &EmulatorError) -> bool {
    error
        .message
        .starts_with(super::helper_ipc::codes::FRAMEBUFFER_MISSING)
}

/// Spawns a helper, says hello and starts capture; a helper that dies
/// before it is ready is tried once more (A21).
fn start_helper(
    path: &Path,
    udid: &str,
    frames: FrameSource,
) -> Result<HelperProcess, EmulatorError> {
    let mut last = None;
    for attempt in 0..2 {
        let helper = HelperProcess::spawn_with_frames(path, udid, frames.clone())?;
        let started = helper
            .request(Command::Hello, HELLO_TIMEOUT)
            .and_then(|_| helper.request(Command::StartCapture, CAPTURE_TIMEOUT));
        match started {
            Ok(_) => return Ok(helper),
            Err(error) => {
                let died = helper.has_exited() || error.code == ErrorCode::Timeout;
                let tail = helper.stderr_tail();
                helper.kill();
                let error = if tail.is_empty() || is_framebuffer_missing(&error) {
                    error
                } else {
                    EmulatorError::new(
                        error.code,
                        format!("{}\n{}", error.message, tail_text(&tail)),
                    )
                };
                if !died || attempt == 1 {
                    return Err(error);
                }
                last = Some(error);
            }
        }
    }
    Err(last.unwrap_or_else(|| {
        EmulatorError::new(
            ErrorCode::HelperFailed,
            "The simulator helper did not start.",
        )
    }))
}

// ---------------------------------------------------------------------------
// Input from the tab

struct IosInputSink {
    input: mpsc::Sender<InputEvent>,
}

impl InputSink for IosInputSink {
    fn send(&self, event: InputEvent) -> Result<(), EmulatorError> {
        if let InputEvent::Text { text } = &event {
            keyboard::text_frames(text).map_err(|c| {
                EmulatorError::unsupported(format!(
                    "Typing {c} is not supported on the iOS Simulator's US keyboard."
                ))
            })?;
        }
        if let InputEvent::Touch { fingers } = &event {
            if fingers.is_empty() || fingers.len() > 2 {
                return Err(EmulatorError::invalid_argument(
                    "A touch has one or two fingers.",
                ));
            }
        }
        self.input.send(event).map_err(|_| session_ended())
    }
}

fn helper_phase(phase: crate::contract::Phase) -> super::helper_ipc::TouchPhase {
    phase.into()
}

/// The session's serial input worker: events in order, keys at least 4 ms
/// apart, sequences never interleaved (task.md, "HID threading"). It holds
/// the session weakly and drops what arrives after `stop_session`: a tab
/// that switched to another device still sends a last `ReleaseAll`, which
/// must not restart the old simulator's helper.
fn input_worker(session: Weak<IosSession>, simctl: Simctl, events: mpsc::Receiver<InputEvent>) {
    let spacing = Duration::from_millis(keyboard::FRAME_INTERVAL_MS);
    let mut last_key = Instant::now() - spacing;
    for event in events {
        let Some(session) = session.upgrade() else {
            continue;
        };
        if session.stopped.load(Ordering::Acquire) {
            continue;
        }
        let result = match event {
            InputEvent::Touch { fingers } => match fingers.as_slice() {
                [one] => session.request(
                    Command::Touch {
                        phase: helper_phase(one.phase),
                        x: one.x,
                        y: one.y,
                        edge: one.edge,
                    },
                    INPUT_TIMEOUT,
                ),
                [a, b] => session.request(
                    Command::MultiTouch {
                        phase: helper_phase(a.phase),
                        x1: a.x,
                        y1: a.y,
                        x2: b.x,
                        y2: b.y,
                    },
                    INPUT_TIMEOUT,
                ),
                _ => Ok(Value::Null),
            },
            InputEvent::Key { frame } => {
                let wait = spacing.saturating_sub(last_key.elapsed());
                std::thread::sleep(wait);
                last_key = Instant::now();
                session.request(
                    Command::Keys {
                        frames: vec![frame],
                        interval_ms: keyboard::FRAME_INTERVAL_MS,
                    },
                    INPUT_TIMEOUT,
                )
            }
            InputEvent::Text { text } => match keyboard::text_frames(&text) {
                Ok(frames) => send_keys(&session, frames),
                Err(c) => Err(EmulatorError::unsupported(c.to_string())),
            },
            InputEvent::Paste { text } => paste(&session, &simctl, &text),
            InputEvent::Button { button } => press_button(&session, button),
            InputEvent::ReleaseAll => session.request(Command::CancelInput, INPUT_TIMEOUT),
        };
        if let Err(error) = result {
            eprintln!("emulator: simulator input failed: {error}");
        }
    }
}

fn send_keys(session: &IosSession, frames: Vec<KeyFrame>) -> Result<Value, EmulatorError> {
    let mut last = Value::Null;
    for chunk in frames.chunks(keyboard::FRAMES_PER_CHUNK) {
        let timeout =
            INPUT_TIMEOUT + Duration::from_millis(keyboard::FRAME_INTERVAL_MS * chunk.len() as u64);
        last = session.request(
            Command::Keys {
                frames: chunk.to_vec(),
                interval_ms: keyboard::FRAME_INTERVAL_MS,
            },
            timeout,
        )?;
        std::thread::sleep(Duration::from_millis(keyboard::FRAME_INTERVAL_MS));
    }
    Ok(last)
}

/// Text through the simulator's pasteboard and a Cmd-V chord (open
/// question 9): any Unicode, at once.
fn paste(session: &IosSession, simctl: &Simctl, text: &str) -> Result<Value, EmulatorError> {
    if text.len() > keyboard::MAX_TEXT_BYTES {
        return Err(EmulatorError::invalid_argument(
            "Paste is too large for emulator keyboard input.",
        ));
    }
    pbcopy(simctl, &session.udid, text)?;
    send_keys(
        session,
        keyboard::chord_frames(&[keyboard::LEFT_GUI], keyboard::KEY_V),
    )
}

/// `xcrun simctl pbcopy <udid>` with `text` on stdin.
fn pbcopy(simctl: &Simctl, udid: &str, text: &str) -> Result<(), EmulatorError> {
    let mut child = std::process::Command::new(&simctl.xcrun)
        .args(["simctl", "pbcopy", udid])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| EmulatorError::new(ErrorCode::CommandFailed, format!("simctl pbcopy: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let deadline = Instant::now() + simctl::SHORT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut err = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut pipe, &mut err);
                }
                return Err(EmulatorError::new(
                    ErrorCode::CommandFailed,
                    format!(
                        "simctl pbcopy failed ({status}): {}",
                        tail_chars(err.trim(), 4096)
                    ),
                ));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(EmulatorError::new(
                    ErrorCode::Timeout,
                    "simctl pbcopy did not finish.",
                ));
            }
        }
    }
}

/// The helper's name for a hardware button, or the key it is.
enum ButtonRoute {
    Helper(&'static str),
    Key(u16),
}

fn button_route(button: Button) -> Option<ButtonRoute> {
    Some(match button {
        Button::Home => ButtonRoute::Helper("home"),
        Button::SwipeHome => ButtonRoute::Helper("swipe_home"),
        Button::Recents => ButtonRoute::Helper("app_switcher"),
        Button::Lock => ButtonRoute::Helper("lock"),
        Button::SideButton => ButtonRoute::Helper("side_button"),
        Button::Siri => ButtonRoute::Helper("siri"),
        Button::Power => ButtonRoute::Helper("power"),
        Button::VolumeUp => ButtonRoute::Helper("volume_up"),
        Button::VolumeDown => ButtonRoute::Helper("volume_down"),
        Button::Back => return None,
        other => ButtonRoute::Key(keyboard::button_usage(other)?),
    })
}

fn press_button(session: &IosSession, button: Button) -> Result<Value, EmulatorError> {
    match button_route(button) {
        Some(ButtonRoute::Helper(name)) => {
            session.request(Command::Button { name: name.into() }, INPUT_TIMEOUT)
        }
        Some(ButtonRoute::Key(usage)) => send_keys(session, keyboard::press_frames(usage, false)),
        None => Err(EmulatorError::unsupported(format!(
            "iOS has no {} button.",
            button.as_str()
        ))),
    }
}

// ---------------------------------------------------------------------------
// The backend

/// What `socode-sim-helper probe` printed.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub xcode_version: Option<String>,
    pub xcode_build: Option<String>,
    #[serde(default)]
    pub developer_dir: Option<String>,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub unavailable_features: HashMap<String, Vec<String>>,
}

/// D22: the frontmost app.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct FrontmostApp {
    pub bundle_id: Option<String>,
    pub pid: Option<i32>,
}

pub struct IosBackend {
    config: IosConfig,
    boots: Mutex<HashMap<String, Arc<Once<BootOutcome>>>>,
    starts: Mutex<HashMap<String, Arc<Once<SessionInfo>>>>,
    sessions: Mutex<HashMap<String, Arc<IosSession>>>,
    probe: OnceLock<Result<Probe, String>>,
    device_hub: Mutex<HashMap<String, (Instant, bool)>>,
    /// L2: screen recordings, by UDID.
    recordings: crate::recording::Recordings,
}

impl Default for IosBackend {
    fn default() -> Self {
        IosBackend::new(IosConfig::default())
    }
}

fn not_found(device: &DeviceId) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::DeviceNotFound,
        format!("No iOS simulator has the UDID {device}."),
    )
}

fn check_point(x: f64, y: f64) -> Result<(), EmulatorError> {
    if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
        Ok(())
    } else {
        Err(EmulatorError::invalid_argument(format!(
            "({x}, {y}) is outside the screen; coordinates are 0..1."
        )))
    }
}

/// A PNG's size from its IHDR chunk.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

/// A temporary path for simctl to write into (`simctl io … screenshot -`
/// writes a file named `-` on Xcode 27.2, not stdout).
fn temp_path(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!(
        "socode-sim-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

impl IosBackend {
    pub fn new(config: IosConfig) -> Self {
        IosBackend {
            config,
            boots: Mutex::default(),
            starts: Mutex::default(),
            sessions: Mutex::default(),
            probe: OnceLock::new(),
            device_hub: Mutex::default(),
            recordings: crate::recording::Recordings::default(),
        }
    }

    fn simctl(&self) -> &Simctl {
        &self.config.simctl
    }

    fn helper_path(&self) -> Option<PathBuf> {
        self.config.helper.clone().or_else(find_helper)
    }

    fn session(&self, device: &DeviceId) -> Option<Arc<IosSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device.as_str())
            .cloned()
    }

    fn live_session(&self, device: &DeviceId) -> Result<Arc<IosSession>, EmulatorError> {
        self.session(device).ok_or_else(|| {
            EmulatorError::new(
                ErrorCode::NotReady,
                format!("Simulator {device} has no running session; attach it first."),
            )
        })
    }

    /// `socode-sim-helper probe`, once per app run (A12 step 3).
    pub fn probe(&self) -> Result<Probe, String> {
        self.probe
            .get_or_init(|| {
                let helper = self.helper_path().ok_or_else(|| {
                    "SOCode's simulator helper (socode-sim-helper) is missing from this build."
                        .to_string()
                })?;
                let output = runner::run(&helper, &["probe"], PROBE_TIMEOUT, 1 << 20)
                    .map_err(|e| e.message)?;
                serde_json::from_slice::<Probe>(&output.stdout).map_err(|e| {
                    format!(
                        "socode-sim-helper probe printed something unreadable ({e}): {}",
                        tail_chars(output.text().trim(), 400)
                    )
                })
            })
            .clone()
    }

    fn list(&self) -> Result<SimList, EmulatorError> {
        self.simctl().list()
    }

    fn entry_state(&self, udid: &str) -> Result<(String, Device), EmulatorError> {
        let list = self.simctl().list_devices(simctl::LIST_TIMEOUT)?;
        let (_, entry) = list
            .entry(udid)
            .ok_or_else(|| not_found(&DeviceId::new(udid)))?;
        let state = entry.state.clone();
        let device = list
            .ios_devices()
            .into_iter()
            .find(|d| d.id.as_str().eq_ignore_ascii_case(udid))
            .ok_or_else(|| not_found(&DeviceId::new(udid)))?;
        Ok((state, device))
    }

    fn wait_for_state(
        &self,
        udid: &str,
        wanted: &str,
        limit: Duration,
    ) -> Result<bool, EmulatorError> {
        let deadline = Instant::now() + limit;
        loop {
            let (state, _) = self.entry_state(udid)?;
            if state == wanted {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(BOOT_POLL);
        }
    }

    /// `simctl boot`, then Booted within 22 s, then `bootstatus` (without
    /// `-b`, which can hang) so SpringBoard is up before the first tap.
    fn boot(&self, udid: &str) -> Result<(), EmulatorError> {
        let output = self.simctl().run(&["boot", udid], simctl::BOOT_TIMEOUT)?;
        if !output.success() && !simctl::already_booted(&output.text()) {
            return Err(output.failure("simctl boot"));
        }
        if !self.wait_for_state(udid, "Booted", BOOT_WAIT)? {
            return Err(EmulatorError::new(
                ErrorCode::BootTimeout,
                format!("Simulator {udid} did not finish booting within 22 s; try again."),
            ));
        }
        // Open question 13: returns once the data migration is done (36 s
        // on a first boot, about a second later); a failure is ignored when
        // the list says Booted.
        let _ = self
            .simctl()
            .run(&["bootstatus", udid], simctl::BOOTSTATUS_TIMEOUT);
        Ok(())
    }

    fn shutdown_device(&self, udid: &str) -> Result<(), EmulatorError> {
        let output = self
            .simctl()
            .run(&["shutdown", udid], simctl::SHUTDOWN_TIMEOUT)?;
        if output.success() || simctl::already_shut_down(&output.text()) {
            Ok(())
        } else {
            Err(output.failure("simctl shutdown"))
        }
    }

    fn new_session(&self, udid: &str) -> Result<Arc<IosSession>, EmulatorError> {
        let helper_path = self.helper_path().ok_or_else(|| {
            EmulatorError::new(
                ErrorCode::SetupMissing,
                "SOCode's simulator helper (socode-sim-helper) is missing from this build; reinstall SOCode.",
            )
        })?;
        let frames = FrameSource::new();
        let helper = match start_helper(&helper_path, udid, frames.clone()) {
            Ok(helper) => helper,
            Err(error) if is_framebuffer_missing(&error) => {
                // A7: one shutdown, boot and start per attach.
                eprintln!("emulator: simulator {udid} has no framebuffer; rebooting it once");
                self.shutdown_device(udid)?;
                self.boot(udid)?;
                match start_helper(&helper_path, udid, frames.clone()) {
                    Ok(helper) => helper,
                    Err(error) if is_framebuffer_missing(&error) => {
                        return Err(EmulatorError::new(
                            ErrorCode::HelperFailed,
                            erase_message(udid),
                        ))
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        let (tx, rx) = mpsc::channel();
        let session = Arc::new(IosSession {
            udid: udid.to_string(),
            helper_path,
            frames,
            helper: Mutex::new(Arc::new(helper)),
            restarts: AtomicU32::new(0),
            gone: Arc::default(),
            stopped: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            paused_sent: Mutex::new(false),
            orientation: Arc::default(),
            events: Mutex::new(None),
            input: tx,
        });
        session.watch(&session.current());
        let worker = Arc::downgrade(&session);
        let simctl = self.simctl().clone();
        std::thread::Builder::new()
            .name("socode-sim-input".into())
            .spawn(move || input_worker(worker, simctl, rx))
            .map_err(|e| EmulatorError::new(ErrorCode::HelperFailed, e.to_string()))?;
        Ok(session)
    }

    /// F1: whether Device Hub holds the simulator's input, read in the
    /// helper (`darwinNotificationGetState`, open question 11) or with
    /// `notifyutil` when there is no session; unknown counts as clear.
    pub fn device_hub_active(&self, device: &DeviceId) -> bool {
        self.device_hub_state(device, true)
    }

    /// [`Self::device_hub_active`], asking the helper only when `helper`:
    /// the tab's periodic check uses `notifyutil` instead, so it never
    /// queues on the helper's command channel between a touch's begin and
    /// end (which turned taps into long presses).
    fn device_hub_state(&self, device: &DeviceId, helper: bool) -> bool {
        let key = device.as_str().to_string();
        if let Some((at, active)) = self
            .device_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            if at.elapsed() < DEVICE_HUB_CACHE {
                return *active;
            }
        }
        let from_helper = self.session(device).filter(|_| helper).and_then(|s| {
            s.request(Command::DeviceHubState, Duration::from_secs(2))
                .ok()
                .and_then(|v| v.get("active").and_then(Value::as_bool))
        });
        let active = from_helper.unwrap_or_else(|| {
            self.simctl()
                .run(
                    &["spawn", device.as_str(), "notifyutil", "-g", DEVICE_HUB_KEY],
                    simctl::DEVICE_HUB_TIMEOUT,
                )
                .map(|o| simctl::device_hub_active(&o))
                .unwrap_or(false)
        });
        self.device_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (Instant::now(), active));
        active
    }

    fn check_input(&self, device: &DeviceId) -> Result<Arc<IosSession>, EmulatorError> {
        if self.device_hub_active(device) {
            let reason = if device_hub_typing() {
                DEVICE_HUB_TYPING_MESSAGE
            } else {
                DEVICE_HUB_MESSAGE
            };
            return Err(EmulatorError::new(ErrorCode::InputBlocked, reason));
        }
        self.live_session(device)
    }

    /// [`Self::check_input`] for typing, which Device Hub's keyboard route
    /// still delivers when SOCode may post events.
    fn check_typing(&self, device: &DeviceId) -> Result<Arc<IosSession>, EmulatorError> {
        if device_hub_typing() {
            return self.live_session(device);
        }
        self.check_input(device)
    }

    /// D20: clears Device Hub's input flag, restarts the simulator's
    /// backboardd (and CoreSimulatorBridge, for accessibility) and the
    /// helper. Closes running apps, so it runs only when
    /// `confirmed` (the caller showed [`REPAIR_CONFIRMATION`]). Never quits
    /// Device Hub: that shuts its simulators down.
    pub fn repair_input(&self, device: &DeviceId, confirmed: bool) -> Result<(), EmulatorError> {
        if !confirmed {
            return Err(EmulatorError::invalid_argument(format!(
                "Repairing input needs confirmation: {REPAIR_CONFIRMATION}"
            )));
        }
        let udid = device.as_str();
        let cleared = self
            .session(device)
            .map(|s| {
                s.request(Command::SetDeviceHubState { active: false }, INPUT_TIMEOUT)
                    .is_ok()
            })
            .unwrap_or(false);
        if !cleared {
            self.simctl().check(
                "notifyutil -s",
                &["spawn", udid, "notifyutil", "-s", DEVICE_HUB_KEY, "0"],
                simctl::SHORT_TIMEOUT,
            )?;
        }
        self.simctl().check(
            "launchctl kickstart backboardd",
            &[
                "spawn",
                udid,
                "launchctl",
                "kickstart",
                "-k",
                "system/com.apple.backboardd",
            ],
            simctl::SHORT_TIMEOUT,
        )?;
        // CoreSimulatorBridge caches backboardd's accessibility server port:
        // without its restart the AX tree stays empty after the repair
        // ("AX Lookup problem - errorCode:1102 Unknown service name").
        if let Err(error) = self.simctl().check(
            "launchctl kickstart CoreSimulator.bridge",
            &[
                "spawn",
                udid,
                "launchctl",
                "kickstart",
                "-k",
                "system/com.apple.CoreSimulator.bridge",
            ],
            simctl::SHORT_TIMEOUT,
        ) {
            eprintln!("emulator: restarting the simulator bridge after a repair failed: {error}");
        }
        self.device_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(udid);
        if let Some(session) = self.session(device) {
            let fresh = start_helper(&session.helper_path, udid, session.frames.clone())?;
            let fresh = Arc::new(fresh);
            session.watch(&fresh);
            session.apply_pause(&fresh);
            let old = std::mem::replace(
                &mut *session.helper.lock().unwrap_or_else(|e| e.into_inner()),
                fresh,
            );
            old.retire();
            std::thread::spawn(move || old.shutdown());
        }
        Ok(())
    }

    /// Sets Device Hub's input flag in the guest (in the helper, through
    /// `darwinNotificationSetState`) and forgets the cached answer. Tests and
    /// the self-test simulate a takeover with it (round 2: never by
    /// launching or quitting Device Hub); nothing else calls it.
    pub fn set_device_hub_flag(
        &self,
        device: &DeviceId,
        active: bool,
    ) -> Result<(), EmulatorError> {
        self.live_session(device)?
            .request(Command::SetDeviceHubState { active }, INPUT_TIMEOUT)?;
        self.device_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device.as_str());
        Ok(())
    }

    /// D21: Debug > Simulate Memory Warning.
    pub fn memory_warning(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        self.live_session(device)?
            .request(Command::MemoryWarning, INPUT_TIMEOUT)
            .map(|_| ())
    }

    /// C11: shows or hides the software keyboard.
    pub fn toggle_software_keyboard(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        self.check_input(device)?
            .request(Command::ToggleSoftwareKeyboard, INPUT_TIMEOUT)
            .map(|_| ())
    }

    /// D22: the frontmost app's bundle id and pid.
    pub fn frontmost_app(&self, device: &DeviceId) -> Result<FrontmostApp, EmulatorError> {
        let value = self
            .live_session(device)?
            .request(Command::AxFrontmost, AX_TIMEOUT)?;
        serde_json::from_value(value)
            .map_err(|e| EmulatorError::new(ErrorCode::HelperFailed, e.to_string()))
    }

    /// D23: delivers a push notification payload (JSON with an `aps` key) to
    /// an app (`simctl push`).
    pub fn push_notification(
        &self,
        device: &DeviceId,
        bundle_id: &str,
        payload: &Value,
    ) -> Result<(), EmulatorError> {
        if payload.get("aps").is_none() {
            return Err(EmulatorError::invalid_argument(
                "A push payload is a JSON object with an \"aps\" key.",
            ));
        }
        let path = temp_path("push.json");
        std::fs::write(&path, payload.to_string())
            .map_err(|e| EmulatorError::new(ErrorCode::CommandFailed, e.to_string()))?;
        let result = self.simctl().check(
            "simctl push",
            &["push", device.as_str(), bundle_id, &path.to_string_lossy()],
            simctl::SHORT_TIMEOUT,
        );
        let _ = std::fs::remove_file(&path);
        result.map(|_| ())
    }

    /// Text through the pasteboard and Cmd-V (open question 9).
    pub fn paste_text(&self, device: &DeviceId, text: &str) -> Result<(), EmulatorError> {
        let session = self.check_typing(device)?;
        paste(&session, self.simctl(), text).map(|_| ())
    }

    /// A8 fallback: helpers of `udid` whose app died (reparented to
    /// launchd), checked to be our binary with `proc_pidpath`.
    fn stop_orphans(&self, udid: &str) {
        let Ok(output) = runner::run(
            Path::new("/bin/ps"),
            &["-axo", "pid=,ppid=,command="],
            Duration::from_secs(5),
            4 << 20,
        ) else {
            return;
        };
        for pid in orphan_helpers(&output.stdout_text(), udid) {
            if executable_name(pid).as_deref() == Some(super::client::HELPER_NAME) {
                // SAFETY: a SIGTERM to a pid checked to be our helper.
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            }
        }
    }
}

/// Pids in `ps -axo pid=,ppid=,command=` output that are orphaned
/// `socode-sim-helper serve` processes for `udid`.
pub fn orphan_helpers(ps: &str, udid: &str) -> Vec<u32> {
    ps.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid: u32 = parts.next()?.parse().ok()?;
            let ppid: u32 = parts.next()?.parse().ok()?;
            let command: Vec<&str> = parts.collect();
            let ours = command
                .first()
                .is_some_and(|c| c.ends_with(super::client::HELPER_NAME))
                && command.get(1) == Some(&"serve")
                && command
                    .windows(2)
                    .any(|w| w[0] == "--udid" && w[1].eq_ignore_ascii_case(udid));
            (ours && ppid == 1).then_some(pid)
        })
        .collect()
}

pub use crate::command::executable_name;

#[derive(Deserialize)]
struct AxWalk {
    screen: Option<Rect>,
    #[serde(default)]
    nodes: Vec<RawAxNode>,
}

impl EmulatorBackend for IosBackend {
    fn platform(&self) -> Platform {
        Platform::Ios
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::ALL
    }

    fn supported_on_host(&self) -> bool {
        true
    }

    fn availability(&self) -> Availability {
        let unavailable = |problem: SetupProblem, devices: Vec<Device>| Availability {
            available: false,
            problem: Some(problem),
            sdk_path: None,
            devices,
        };
        // 1. Xcode and simctl.
        let found = runner::run(
            &self.simctl().xcrun,
            &["--find", "simctl"],
            Duration::from_secs(5),
            1 << 16,
        );
        match found {
            Ok(output) if output.success() => {}
            _ => {
                return unavailable(
                    SetupProblem::new(SetupProblemKind::Xcode, simctl::SIMCTL_MISSING),
                    Vec::new(),
                )
            }
        }
        // 2. Runtimes and devices.
        let list = match self.list() {
            Ok(list) => list,
            Err(error) => {
                return unavailable(
                    SetupProblem::new(SetupProblemKind::Simctl, error.message),
                    Vec::new(),
                )
            }
        };
        let devices = list.ios_devices();
        if list.available_ios_runtimes().next().is_none() {
            return unavailable(
                SetupProblem::new(
                    SetupProblemKind::IosRuntime,
                    "Install an iOS Simulator runtime in Xcode Settings > Components.",
                ),
                devices,
            );
        }
        if devices.is_empty() {
            return unavailable(
                SetupProblem::new(
                    SetupProblemKind::NoDevices,
                    "No iOS simulators found. Add one in Xcode Settings > Platforms.",
                ),
                devices,
            );
        }
        // 3. The helper's private APIs (F6).
        let sdk_path = match self.probe() {
            Ok(probe) if probe.missing.is_empty() => probe.developer_dir.map(PathBuf::from),
            Ok(probe) => {
                let mut problem = SetupProblem::new(
                    SetupProblemKind::PrivateApis,
                    format!(
                        "This Xcode version ({}, {}) changed private simulator APIs SOCode needs: {}.",
                        probe.xcode_version.as_deref().unwrap_or("unknown"),
                        probe.xcode_build.as_deref().unwrap_or("unknown build"),
                        probe.missing.join(", ")
                    ),
                );
                problem.missing = probe.missing;
                return unavailable(problem, devices);
            }
            Err(message) => {
                return unavailable(
                    SetupProblem::new(SetupProblemKind::PrivateApis, message),
                    devices,
                )
            }
        };
        Availability {
            available: true,
            problem: None,
            sdk_path,
            devices,
        }
    }

    fn list_devices(&self) -> Result<Vec<Device>, EmulatorError> {
        Ok(self.list()?.ios_devices())
    }

    fn running_device_ids(&self) -> Option<Vec<DeviceId>> {
        let list = self.simctl().list_devices(simctl::CENSUS_TIMEOUT).ok()?;
        Some(
            list.ios_devices()
                .into_iter()
                .filter(|d| matches!(d.state, DeviceState::Booted | DeviceState::Booting))
                .map(|d| d.id)
                .collect(),
        )
    }

    fn owns(&self, selector: &str) -> bool {
        simctl::is_udid(selector.trim())
    }

    fn resolve(&self, selector: &str) -> Result<DeviceId, EmulatorError> {
        simctl::resolve(selector, &self.list_devices()?)
    }

    fn ensure_booted(&self, selector: &str) -> Result<BootOutcome, EmulatorError> {
        let device = self.resolve(selector)?;
        let udid = device.as_str().to_string();
        once(&self.boots, &udid, || {
            let (state, info) = self.entry_state(&udid)?;
            if info.state == DeviceState::Unavailable {
                return Err(EmulatorError::new(
                    ErrorCode::DeviceUnavailable,
                    format!(
                        "{} is unavailable: {}",
                        info.name,
                        info.unavailable_reason.unwrap_or_default()
                    ),
                ));
            }
            let booted_by_socode = match state.as_str() {
                "Booted" => false,
                "Booting" => {
                    if !self.wait_for_state(&udid, "Booted", BOOT_WAIT)? {
                        return Err(EmulatorError::new(
                            ErrorCode::BootTimeout,
                            format!("{} is still booting; try again.", info.name),
                        ));
                    }
                    false
                }
                _ => {
                    if state == "Shutting Down" {
                        self.wait_for_state(&udid, "Shutdown", SHUTDOWN_WAIT)?;
                    }
                    self.boot(&udid)?;
                    true
                }
            };
            Ok(BootOutcome {
                device: DeviceId::new(udid.clone()),
                booted_by_socode,
            })
        })
    }

    fn start_session(&self, device: &DeviceId) -> Result<SessionInfo, EmulatorError> {
        let udid = device.as_str().to_string();
        once(&self.starts, &udid, || {
            if let Some(session) = self.session(device) {
                if session.alive() {
                    return Ok(session_info(&session));
                }
            }
            if let Some(old) = self
                .sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&udid)
            {
                old.stopped.store(true, Ordering::Release);
                old.current().shutdown();
            }
            let session = self.new_session(&udid)?;
            let info = session_info(&session);
            self.sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(udid.clone(), session);
            Ok(info)
        })
    }

    fn session_alive(&self, info: &SessionInfo) -> bool {
        self.session(&info.device).is_some_and(|s| s.alive())
    }

    fn stop_session(&self, device: &DeviceId, scope: StopScope) {
        // L2, L1, L5: what runs for the device ends with its session (the
        // recording is finished first, while the simulator still runs).
        self.recordings.stop_quietly(device.as_str());
        #[cfg(target_os = "macos")]
        let _ = super::guest::camera::camera_stop(self.simctl(), device.as_str(), false);
        #[cfg(unix)]
        super::guest::duo::stop(device.as_str());
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device.as_str());
        if let Some(session) = session {
            session.stopped.store(true, Ordering::Release);
            let _ = session
                .current()
                .request(Command::CancelInput, Duration::from_secs(1));
            session.current().shutdown();
            *session.events.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        if scope.include_orphaned {
            self.stop_orphans(device.as_str());
        }
    }

    fn shutdown(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        self.stop_session(device, StopScope::default());
        self.shutdown_device(device.as_str())
    }

    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        self.session(device).map(|s| s.frames.clone())
    }

    /// L9: the helper stops sending frame ticks but keeps the surface, which
    /// the simulator draws in place, so screenshots stay current.
    fn pause_stream(&self, device: &DeviceId, paused: bool) {
        let Some(session) = self.session(device) else {
            return;
        };
        if session.paused.swap(paused, Ordering::AcqRel) == paused {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("socode-sim-pause".into())
            .spawn(move || session.sync_pause());
    }

    fn recording(&self, device: &DeviceId) -> Option<crate::contract::RecordingState> {
        self.recordings.state(device.as_str())
    }

    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        self.session(device).map(|s| {
            Arc::new(IosInputSink {
                input: s.input.clone(),
            }) as Arc<dyn InputSink>
        })
    }

    fn input_blocked(&self, device: &DeviceId) -> Option<String> {
        self.device_hub_state(device, false).then(|| {
            if device_hub_typing() {
                DEVICE_HUB_TYPING_MESSAGE.to_string()
            } else {
                DEVICE_HUB_MESSAGE.to_string()
            }
        })
    }

    fn tap(&self, device: &DeviceId, x: f64, y: f64) -> Result<(), EmulatorError> {
        check_point(x, y)?;
        self.check_input(device)?
            .request(Command::Tap { x, y, hold_ms: 40 }, INPUT_TIMEOUT)
            .map(|_| ())
    }

    fn gesture(&self, device: &DeviceId, points: &[TouchPoint]) -> Result<(), EmulatorError> {
        if points.len() < 2 {
            return Err(EmulatorError::invalid_argument(
                "A gesture needs at least two points.",
            ));
        }
        for point in points {
            check_point(point.x, point.y)?;
        }
        let timeout = INPUT_TIMEOUT + Duration::from_millis(16 * points.len() as u64 + 100);
        self.check_input(device)?
            .request(
                Command::Gesture {
                    points: points.to_vec(),
                    interval_ms: 16,
                },
                timeout,
            )
            .map(|_| ())
    }

    fn type_text(&self, device: &DeviceId, text: &str) -> Result<(), EmulatorError> {
        if text.len() > keyboard::MAX_TEXT_BYTES {
            return Err(EmulatorError::invalid_argument(format!(
                "text is longer than {} bytes.",
                keyboard::MAX_TEXT_BYTES
            )));
        }
        let session = self.check_typing(device)?;
        match keyboard::text_frames(text) {
            Ok(frames) if text.chars().count() <= MAX_TYPED_CHARS => {
                send_keys(&session, frames).map(|_| ())
            }
            // Long or non-US text: the pasteboard (open question 9).
            _ => paste(&session, self.simctl(), text).map(|_| ()),
        }
    }

    fn button(&self, device: &DeviceId, button: Button) -> Result<(), EmulatorError> {
        let session = self.check_input(device)?;
        press_button(&session, button).map(|_| ())
    }

    fn supports_button(&self, button: Button) -> bool {
        button_route(button).is_some()
    }

    fn rotate(&self, device: &DeviceId, orientation: Orientation) -> Result<(), EmulatorError> {
        self.live_session(device)?
            .request(
                Command::Rotate {
                    orientation: orientation.as_str().into(),
                },
                INPUT_TIMEOUT,
            )
            .map(|_| ())
    }

    fn screenshot(&self, device: &DeviceId) -> Result<Image, EmulatorError> {
        let path = temp_path("screenshot.png");
        let result = self.simctl().check(
            "simctl io screenshot",
            &[
                "io",
                device.as_str(),
                "screenshot",
                "--type=png",
                &path.to_string_lossy(),
            ],
            simctl::SHORT_TIMEOUT,
        );
        let bytes = result.and_then(|_| {
            std::fs::read(&path)
                .map_err(|e| EmulatorError::new(ErrorCode::CommandFailed, e.to_string()))
        });
        let _ = std::fs::remove_file(&path);
        let bytes = bytes?;
        let (width, height) = png_size(&bytes).ok_or_else(|| {
            EmulatorError::new(ErrorCode::CommandFailed, "simctl wrote no PNG screenshot.")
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
        device: &DeviceId,
        max_nodes: usize,
    ) -> Result<Vec<AxNode>, EmulatorError> {
        let session = self.live_session(device)?;
        let max_nodes = max_nodes.clamp(1, ax::MAX_NODES);
        let walk =
            |session: &IosSession| session.request(Command::AxTree { max_nodes }, AX_TIMEOUT);
        let value = match walk(&session) {
            Err(error) if error.code == ErrorCode::NotReady => {
                std::thread::sleep(Duration::from_secs(1));
                walk(&session).map_err(|e| {
                    EmulatorError::new(
                        ErrorCode::NotReady,
                        format!("The simulator's accessibility tree is not ready yet; try again shortly. ({})", e.message),
                    )
                })?
            }
            other => other?,
        };
        let walk: AxWalk = serde_json::from_value(value)
            .map_err(|e| EmulatorError::new(ErrorCode::HelperFailed, e.to_string()))?;
        Ok(ax::normalize(&walk.nodes, walk.screen, max_nodes).nodes)
    }

    fn install(
        &self,
        device: &DeviceId,
        path: &Path,
        reinstall: bool,
    ) -> Result<(), EmulatorError> {
        let _ = reinstall; // simctl install always replaces the app.
        simctl::check_app_bundle(path)?;
        self.simctl()
            .check(
                "simctl install",
                &["install", device.as_str(), &path.to_string_lossy()],
                simctl::INSTALL_TIMEOUT,
            )
            .map(|_| ())
    }

    fn launch(
        &self,
        device: &DeviceId,
        app: &str,
        activity: Option<&str>,
        args: &[String],
    ) -> Result<(), EmulatorError> {
        if activity.is_some() {
            return Err(EmulatorError::invalid_argument(
                "activity is Android only; on iOS give the bundle id as app.",
            ));
        }
        let mut argv = vec![
            "launch".to_string(),
            "--terminate-running-process".to_string(),
            device.as_str().to_string(),
            app.trim().to_string(),
        ];
        argv.extend(args.iter().cloned());
        self.simctl()
            .check("simctl launch", &argv, simctl::LAUNCH_TIMEOUT)
            .map(|_| ())
    }

    fn open_url(&self, device: &DeviceId, url: &str) -> Result<(), EmulatorError> {
        self.simctl()
            .check(
                "simctl openurl",
                &["openurl", device.as_str(), url.trim()],
                simctl::SHORT_TIMEOUT,
            )
            .map(|_| ())
    }

    fn permission(
        &self,
        device: &DeviceId,
        op: PermissionOp,
        app: Option<&str>,
        permission: Option<&str>,
    ) -> Result<(), EmulatorError> {
        let mut argv = vec!["privacy".to_string(), device.as_str().to_string()];
        argv.extend(simctl::privacy_args(op, permission, app)?);
        self.simctl()
            .check("simctl privacy", &argv, simctl::SHORT_TIMEOUT)
            .map(|_| ())
    }

    fn logs(&self, device: &DeviceId, query: &LogQuery) -> Result<Vec<LogEntry>, EmulatorError> {
        let process = query
            .app
            .as_deref()
            .map(str::trim)
            .filter(|a| a.contains('.'))
            .and_then(|bundle| {
                self.simctl()
                    .run(&["appinfo", device.as_str(), bundle], simctl::SHORT_TIMEOUT)
                    .ok()
                    .filter(|o| o.success())
                    .and_then(|o| simctl::appinfo_value(&o.stdout_text(), "CFBundleExecutable"))
            });
        let mut argv = vec!["spawn".to_string(), device.as_str().to_string()];
        argv.extend(logs::show_args(query, process.as_deref()));
        let output = self
            .simctl()
            .run_capped(&argv, simctl::LOG_TIMEOUT, 64 << 20)?;
        if !output.success() && output.stdout.is_empty() {
            return Err(output.failure("log show"));
        }
        Ok(logs::parse_output(&output.stdout_text(), query))
    }

    fn exec(&self, device: &DeviceId, command: &str) -> Result<String, EmulatorError> {
        let argv = simctl::exec_args(command, device.as_str())?;
        let output =
            self.simctl()
                .run_capped(&argv, simctl::EXEC_TIMEOUT, simctl::EXEC_OUTPUT_CAP)?;
        if !output.success() {
            return Err(output.failure(&format!("simctl {}", argv[0])));
        }
        let mut text = output.text();
        if output.truncated {
            text.push_str("\n[output cut at 64 KiB]");
        }
        Ok(text)
    }

    fn action(&self, device: &DeviceId, action: &DeviceAction) -> Result<Value, EmulatorError> {
        let done = || Ok(json!({"ok": true}));
        let udid = device.as_str();
        match action {
            DeviceAction::FrontmostApp => {
                let front = self.frontmost_app(device)?;
                Ok(json!({"app": front.bundle_id, "pid": front.pid}))
            }
            DeviceAction::ListApps => {
                let output = self.simctl().check(
                    "simctl listapps",
                    &["listapps", udid],
                    simctl::SHORT_TIMEOUT,
                )?;
                let list = super::plist::parse(&output.stdout).ok_or_else(|| {
                    EmulatorError::new(
                        ErrorCode::CommandFailed,
                        "simctl listapps printed no property list.",
                    )
                })?;
                Ok(json!({"apps": simctl::user_apps(&list)}))
            }
            DeviceAction::Terminate { app } => {
                let output = self
                    .simctl()
                    .run(&["terminate", udid, app.as_str()], simctl::SHORT_TIMEOUT)?;
                // An app that is not running is already where the caller
                // wants it.
                if output.success() || output.text().contains("found nothing to terminate") {
                    done()
                } else {
                    Err(output.failure("simctl terminate"))
                }
            }
            DeviceAction::Uninstall { app } => {
                self.simctl().check(
                    "simctl uninstall",
                    &["uninstall", udid, app.as_str()],
                    simctl::SHORT_TIMEOUT,
                )?;
                done()
            }
            DeviceAction::Push { app, payload } => {
                self.push_notification(device, app, payload)?;
                done()
            }
            DeviceAction::MemoryWarning => {
                self.memory_warning(device)?;
                done()
            }
            DeviceAction::SoftwareKeyboard => {
                self.toggle_software_keyboard(device)?;
                done()
            }
            DeviceAction::RepairInput => {
                self.repair_input(device, true)?;
                done()
            }
            DeviceAction::StartRecording { path } => {
                let xcrun = self.simctl().xcrun.clone();
                let state = self.recordings.start(udid, path, |path| {
                    Ok(Box::new(crate::recording::SimctlRecording::start(
                        &xcrun, udid, path,
                    )?)
                        as Box<dyn crate::recording::ActiveRecording>)
                })?;
                Ok(serde_json::to_value(state).unwrap_or_default())
            }
            DeviceAction::StopRecording => {
                let done = self.recordings.stop(udid)?;
                Ok(serde_json::to_value(done).unwrap_or_default())
            }
            DeviceAction::LogStream { pid } => {
                let mut argv = vec![self.simctl().xcrun.to_string_lossy().into_owned()];
                argv.extend(crate::recording::ios_log_stream_args(udid, *pid));
                Ok(json!({"argv": argv, "title": "log stream"}))
            }
            DeviceAction::AccessibilitySettings { change } => {
                use super::guest::ax;
                let settings = match change {
                    Some((key, value)) => ax::set_ax_setting(self.simctl(), udid, key, value)?,
                    None => ax::ax_settings(self.simctl(), udid)?,
                };
                Ok(json!({"settings": settings}))
            }
            DeviceAction::Camera(camera) => self.camera(udid, camera),
            DeviceAction::Pose {
                name,
                hinge_degrees,
            } => self.pose(udid, name.as_deref(), *hinge_degrees),
            DeviceAction::ClearData { .. }
            | DeviceAction::Panel(_)
            | DeviceAction::Audio(_)
            | DeviceAction::Displays
            | DeviceAction::SetDisplay(_)
            | DeviceAction::DeviceInfo => Err(action.unsupported(Platform::Ios)),
        }
    }
}

/// L1 and L5 for the tools and the tab.
impl IosBackend {
    #[cfg(target_os = "macos")]
    fn camera(
        &self,
        udid: &str,
        action: &crate::contract::CameraAction,
    ) -> Result<Value, EmulatorError> {
        use super::guest::camera::{self, CameraSource};
        use crate::contract::{CameraAction, CameraFeed};
        let source = |feed: &CameraFeed| match feed {
            CameraFeed::Image(path) => CameraSource::Image(path.clone()),
            CameraFeed::Video(path) => CameraSource::Video(path.clone()),
            CameraFeed::TestPattern => CameraSource::TestPattern,
        };
        match action {
            CameraAction::Status => {}
            CameraAction::Inject { app, feed } => {
                camera::camera_inject(self.simctl(), udid, app, source(feed))?;
            }
            CameraAction::SetFeed(feed) => camera::camera_set_source(udid, source(feed))?,
            CameraAction::Stop { relaunch } => {
                camera::camera_stop(self.simctl(), udid, *relaunch)?;
            }
        }
        Ok(json!({
            "camera": camera::camera_status(udid),
            "error": camera::camera_error(udid),
        }))
    }

    #[cfg(not(target_os = "macos"))]
    fn camera(
        &self,
        _udid: &str,
        _action: &crate::contract::CameraAction,
    ) -> Result<Value, EmulatorError> {
        Err(EmulatorError::unsupported(
            "The simulated camera needs macOS.",
        ))
    }

    /// The simulator's device type identifier.
    fn device_type(&self, udid: &str) -> Result<Option<String>, EmulatorError> {
        let list = self.simctl().list_devices(simctl::LIST_TIMEOUT)?;
        let (_, entry) = list
            .entry(udid)
            .ok_or_else(|| not_found(&DeviceId::new(udid)))?;
        Ok(entry.device_type_identifier.clone())
    }

    #[cfg(unix)]
    fn pose(
        &self,
        udid: &str,
        name: Option<&str>,
        hinge_degrees: Option<f64>,
    ) -> Result<Value, EmulatorError> {
        use super::guest::duo;
        let device_type = self.device_type(udid)?;
        if !device_type.as_deref().is_some_and(duo::is_duo) {
            return Err(EmulatorError::unsupported(format!(
                "Poses need an iPhone Duo simulator (it needs an iOS {} runtime or newer).",
                duo::MIN_RUNTIME
            )));
        }
        match (name, hinge_degrees) {
            (Some(_), Some(_)) => {
                return Err(EmulatorError::invalid_argument(
                    "Give a pose or hinge_degrees, not both.",
                ))
            }
            (Some(name), None) => {
                let pose = duo::pose(name).ok_or_else(|| {
                    EmulatorError::invalid_argument(format!(
                        "Unknown pose {name:?}; use one of {}.",
                        duo::poses()
                            .iter()
                            .map(|p| p.name)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
                duo::set_pose(self.simctl(), udid, &pose)?;
            }
            (None, Some(degrees)) => duo::set_hinge_angle(self.simctl(), udid, degrees)?,
            (None, None) => {}
        }
        Ok(json!({"poses": duo::poses(), "hinge_degrees": duo::hinge_angle(udid)}))
    }

    #[cfg(not(unix))]
    fn pose(
        &self,
        _udid: &str,
        _name: Option<&str>,
        _hinge_degrees: Option<f64>,
    ) -> Result<Value, EmulatorError> {
        Err(EmulatorError::unsupported("Poses need macOS."))
    }
}

fn session_info(session: &IosSession) -> SessionInfo {
    let helper = session.current();
    SessionInfo {
        device: DeviceId::new(session.udid.clone()),
        platform: Platform::Ios,
        stream: StreamKind::IosSurface {
            helper_pid: helper.pid(),
            service: String::new(),
        },
        booted_by_socode: false,
    }
}

/// For the tab and P6: what the helper's last `config` said.
impl IosBackend {
    /// UIInterfaceOrientation (1 portrait, 2 upside down, 3 landscape
    /// left, 4 landscape right) of a live session, if known.
    pub fn ui_orientation(&self, device: &DeviceId) -> Option<u32> {
        self.session(device)
            .map(|s| s.orientation.load(Ordering::Acquire))
            .filter(|o| *o != 0)
    }

    /// `{udid, restarts, helper_pid}` for logs.
    pub fn session_debug(&self, device: &DeviceId) -> Option<Value> {
        self.session(device).map(|s| {
            json!({
                "udid": s.udid,
                "restarts": s.restarts.load(Ordering::Acquire),
                "helper_pid": s.current().pid(),
                "stderr": s.current().stderr_tail(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_route_to_the_helper_or_keys() {
        let backend = IosBackend::default();
        for button in Button::ALL {
            assert_eq!(
                backend.supports_button(button),
                button != Button::Back,
                "{button:?}"
            );
        }
        assert!(matches!(
            button_route(Button::Recents),
            Some(ButtonRoute::Helper("app_switcher"))
        ));
        assert!(matches!(
            button_route(Button::Enter),
            Some(ButtonRoute::Key(40))
        ));
        assert!(matches!(
            button_route(Button::VolumeDown),
            Some(ButtonRoute::Helper("volume_down"))
        ));
    }

    #[test]
    fn orphaned_helpers_of_one_simulator() {
        let udid = "4DDA5F76-1787-491B-BDB3-6A649B49B503";
        let ps = format!(
            "  101     1 /Applications/SOCode.app/Contents/MacOS/socode-sim-helper serve --udid {udid} --rendezvous n --protocol 1\n\
               102   500 /Applications/SOCode.app/Contents/MacOS/socode-sim-helper serve --udid {udid} --rendezvous m --protocol 1\n\
               103     1 /x/socode-sim-helper serve --udid 44EE75D9-A638-4341-A9CB-32D2426B3F31 --rendezvous o\n\
               104     1 /usr/bin/vim socode-sim-helper serve --udid {udid}\n\
               105     1 /x/socode-sim-helper probe\n\
             garbage\n"
        );
        assert_eq!(orphan_helpers(&ps, udid), vec![101]);
        assert!(executable_name(std::process::id()).is_some());
    }

    #[test]
    fn png_sizes_and_messages() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&1206u32.to_be_bytes());
        png.extend_from_slice(&2622u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1206, 2622)));
        assert_eq!(png_size(b"GIF89a"), None);
        assert!(erase_message("U").contains("xcrun simctl erase U"));
        assert!(check_point(1.0, 0.0).is_ok());
        assert_eq!(
            check_point(1.1, 0.0).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert!(is_framebuffer_missing(&EmulatorError::new(
            ErrorCode::HelperFailed,
            "framebuffer_missing: No framebuffer arrived within 5 s."
        )));
    }

    #[test]
    fn text_input_is_checked_before_it_is_queued() {
        let (tx, rx) = mpsc::channel();
        let sink = IosInputSink { input: tx };
        assert_eq!(
            sink.send(InputEvent::Text { text: "ş".into() })
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            sink.send(InputEvent::Touch { fingers: vec![] })
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        sink.send(InputEvent::Text { text: "ok".into() }).unwrap();
        assert!(matches!(rx.try_recv(), Ok(InputEvent::Text { .. })));
        drop(rx);
        assert_eq!(
            sink.send(InputEvent::ReleaseAll).unwrap_err().code,
            ErrorCode::NotReady
        );
    }

    #[test]
    fn concurrent_boots_share_one_attempt() {
        let map: Mutex<HashMap<String, Arc<Once<u32>>>> = Mutex::default();
        let runs = AtomicU32::new(0);
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        once(&map, "U", || {
                            runs.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(100));
                            Ok(7)
                        })
                    })
                })
                .collect();
            for handle in handles {
                assert_eq!(handle.join().unwrap().unwrap(), 7);
            }
        });
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }
}
