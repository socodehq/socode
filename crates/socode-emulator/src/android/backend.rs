//! [`AndroidBackend`]: the [`EmulatorBackend`] for Android emulators and
//! devices.
//!
//! Device ids are adb serials, or `avd:<name>` for an AVD that is not
//! running. Concurrent boots of one AVD and concurrent stream starts for one
//! serial share one attempt (A3, A25). All input goes over the scrcpy control
//! socket; a tool on a device without a stream starts one (H5).

use super::adb::{self, Adb, AdbDevice, AdbState};
use super::apps;
use super::avd::{self, LaunchedEmulator};
use super::command::{self, quote, tail_chars};
use super::displays::{self, AndroidDisplay};
use super::form_factor;
use super::input::{AndroidInputSink, Input, GESTURE_DURATION_MS};
use super::logcat;
use super::scrcpy::control;
use super::scrcpy::server::{self, AudioSource, StreamOptions};
use super::scrcpy::session::{AudioStatus, ScrcpySession, StartOptions};
use super::sdk::{self, AndroidEnv, SdkTools};
use super::uiautomator;
use crate::audio::JitterStats;
use crate::contract::{
    Availability, AxNode, BootOutcome, Button, Capabilities, Device, DeviceAction, DeviceId,
    DeviceKind, DeviceState, EmulatorBackend, FrameSource, Image, InputSink, LogEntry, LogQuery,
    Orientation, PermissionOp, Platform, SessionInfo, SetupProblem, SetupProblemKind, StopScope,
    StreamKind, TouchPoint,
};
use crate::error::{EmulatorError, ErrorCode};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// `emulator_exec` output cap (D14).
pub const EXEC_OUTPUT_CAP: usize = 64 << 10;
/// `adb install` limit (the tool's own limit is 180 s).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(170);
/// `emu kill`: poll every 500 ms for 15 s (A6).
const SHUTDOWN_POLL: Duration = Duration::from_millis(500);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);
/// F9: one restart of a failed stream start after this pause.
const RESTART_PAUSE: Duration = Duration::from_secs(1);

/// What the backend needs from the app.
#[derive(Clone, Debug, Default)]
pub struct AndroidConfig {
    pub env: AndroidEnv,
    /// The app's data folder: the jar cache (`scrcpy/`) and launch records
    /// (`emulator/android/`). A temporary folder when `None`.
    pub data_dir: Option<PathBuf>,
}

/// One result shared by every caller waiting on the same work.
struct Shared<T> {
    result: Mutex<Option<Result<T, EmulatorError>>>,
    done: Condvar,
}

impl<T: Clone> Shared<T> {
    fn new() -> Arc<Self> {
        Arc::new(Shared {
            result: Mutex::new(None),
            done: Condvar::new(),
        })
    }

    fn finish(&self, result: Result<T, EmulatorError>) {
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        self.done.notify_all();
    }

    fn wait(&self) -> Result<T, EmulatorError> {
        let mut result = self.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(result) = result.as_ref() {
                return result.clone();
            }
            result = self.done.wait(result).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Runs `work` once per key at a time; concurrent callers with the same key
/// wait for its result.
fn once<T: Clone>(
    map: &Mutex<HashMap<String, Arc<Shared<T>>>>,
    key: &str,
    work: impl FnOnce() -> Result<T, EmulatorError>,
) -> Result<T, EmulatorError> {
    let (slot, owner) = {
        let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(key) {
            Some(slot) => (slot.clone(), false),
            None => {
                let slot = Shared::new();
                map.insert(key.to_string(), slot.clone());
                (slot, true)
            }
        }
    };
    if !owner {
        return slot.wait();
    }
    let result = work();
    slot.finish(result.clone());
    map.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    result
}

/// What the user chose for a device's stream; kept until the session stops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StreamPrefs {
    options: StreamOptions,
    audio_muted: bool,
}

/// A device's audio, for the tab and the tools (L7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidAudio {
    /// The stream asks the server for audio.
    pub enabled: bool,
    pub muted: bool,
    pub source: AudioSource,
    /// `Off` when no stream is running.
    pub status: AudioStatus,
    /// Why the Mac's output did not start while audio arrives.
    pub output_error: Option<String>,
    /// Counters of the running player.
    pub stats: Option<JitterStats>,
}

/// Android 11: the first level scrcpy captures audio on.
pub const AUDIO_MIN_API: u32 = 30;
/// `list_displays` pushes the jar and starts a JVM.
const LIST_DISPLAYS_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct Stream {
    session: Arc<ScrcpySession>,
    sink: Arc<AndroidInputSink>,
}

#[derive(Clone, Debug, Default)]
struct DeviceFacts {
    transport_id: Option<String>,
    avd: Option<String>,
    props: BTreeMap<String, String>,
}

pub struct AndroidBackend {
    config: RwLock<AndroidConfig>,
    boots: Mutex<HashMap<String, Arc<Shared<String>>>>,
    starts: Mutex<HashMap<String, Arc<Shared<SessionInfo>>>>,
    streams: Mutex<HashMap<String, Stream>>,
    /// Audio and display choices per serial (L7).
    prefs: Mutex<HashMap<String, StreamPrefs>>,
    /// Emulators SOCode launched, by serial once booted.
    launched: Mutex<HashMap<String, (String, LaunchedEmulator)>>,
    /// AVD names being booted (listed as Booting).
    booting: Mutex<Vec<String>>,
    facts: Mutex<HashMap<String, DeviceFacts>>,
    /// The last listing, for `owns`.
    known: Mutex<Vec<Device>>,
    /// L2: screen recordings, by device id.
    recordings: crate::recording::Recordings,
    /// L9: serials whose stream no tab draws.
    paused: Mutex<std::collections::HashSet<String>>,
}

impl Default for AndroidBackend {
    fn default() -> Self {
        AndroidBackend::new(AndroidConfig::default())
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn setup_missing(message: impl Into<String>) -> EmulatorError {
    EmulatorError::new(ErrorCode::SetupMissing, message)
}

fn not_found(selector: &str) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::DeviceNotFound,
        format!("No Android device or AVD matches {selector:?}; emulator_devices lists them."),
    )
}

impl AndroidBackend {
    pub fn new(config: AndroidConfig) -> Self {
        AndroidBackend {
            config: RwLock::new(config),
            boots: Mutex::new(HashMap::new()),
            starts: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
            prefs: Mutex::new(HashMap::new()),
            launched: Mutex::new(HashMap::new()),
            booting: Mutex::new(Vec::new()),
            facts: Mutex::new(HashMap::new()),
            known: Mutex::new(Vec::new()),
            recordings: crate::recording::Recordings::default(),
            paused: Mutex::default(),
        }
    }

    /// Changes the SDK path or environment (Settings, login shell).
    pub fn set_config(&self, config: AndroidConfig) {
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = config;
    }

    pub fn config(&self) -> AndroidConfig {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Rediscovered on every call (A13).
    pub fn tools(&self) -> SdkTools {
        sdk::discover(&self.config().env)
    }

    pub fn adb(&self) -> Result<Adb, EmulatorError> {
        self.tools().adb.map(Adb::new).ok_or_else(|| {
            setup_missing(
                "adb was not found: install Android Studio (or the Android SDK Platform-Tools), or set the SDK folder in Settings → Mobile Emulator.",
            )
        })
    }

    fn data_dir(&self) -> PathBuf {
        self.config()
            .data_dir
            .unwrap_or_else(|| std::env::temp_dir().join("socode-emulator"))
    }

    fn jar_cache(&self) -> PathBuf {
        self.data_dir().join("scrcpy")
    }

    fn avd_names(&self) -> Vec<String> {
        match self.tools().emulator {
            Some(emulator) => avd::list_avds(&emulator).unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// Facts about a connected device, cached per serial and transport.
    fn facts(&self, adb: &Adb, device: &AdbDevice) -> DeviceFacts {
        let transport = device.props.get("transport_id").cloned();
        if let Some(facts) = self
            .facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&device.serial)
        {
            if facts.transport_id == transport && !facts.props.is_empty() {
                return facts.clone();
            }
        }
        let mut facts = DeviceFacts {
            transport_id: transport,
            ..DeviceFacts::default()
        };
        if device.is_emulator() {
            facts.avd = adb.avd_name(&device.serial);
        }
        if device.state == AdbState::Device {
            facts.props = adb.getprop(&device.serial).unwrap_or_default();
        }
        if !facts.props.is_empty() {
            self.facts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device.serial.clone(), facts.clone());
        }
        facts
    }

    fn device_row(&self, adb: &Adb, device: &AdbDevice) -> (Device, Option<String>) {
        let facts = self.facts(adb, device);
        let model = facts
            .props
            .get("ro.product.model")
            .cloned()
            .or_else(|| device.model().map(|m| m.replace('_', " ")));
        let name = facts
            .avd
            .clone()
            .or(model)
            .unwrap_or_else(|| device.serial.clone());
        let row = Device {
            platform: Platform::Android,
            id: DeviceId::new(&device.serial),
            name,
            kind: if device.is_emulator() {
                DeviceKind::Emulator
            } else {
                DeviceKind::Physical
            },
            state: device.state.device_state(),
            unavailable_reason: device.state.unavailable_reason(),
            os_version: facts.props.get("ro.build.version.release").cloned(),
            api_level: facts
                .props
                .get("ro.build.version.sdk")
                .and_then(|v| v.trim().parse().ok()),
            runtime_id: None,
            last_used_at: None,
            form_factor: form_factor::of_device(
                (!facts.props.is_empty()).then(|| {
                    facts
                        .props
                        .get("ro.build.characteristics")
                        .map(String::as_str)
                        .unwrap_or("")
                }),
                facts
                    .avd
                    .as_deref()
                    .zip(self.config().env.avd_home())
                    .map(|(name, home)| avd::read_avd(&home, name))
                    .as_ref(),
            ),
        };
        (row, facts.avd)
    }

    fn list(&self) -> Result<Vec<Device>, EmulatorError> {
        let adb = self.adb()?;
        let connected = adb.devices()?;
        let mut rows = Vec::new();
        let mut running_avds = Vec::new();
        for device in &connected {
            let (row, avd) = self.device_row(&adb, device);
            if let Some(avd) = avd {
                running_avds.push(avd);
            }
            rows.push(row);
        }
        let booting = self
            .booting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let avd_home = self.config().env.avd_home();
        for name in self.avd_names() {
            if running_avds.contains(&name) {
                continue;
            }
            let info = avd_home
                .as_deref()
                .map(|home| avd::read_avd(home, &name))
                .unwrap_or_default();
            rows.push(Device {
                platform: Platform::Android,
                id: DeviceId::avd(&name),
                name: info.display_name.clone().unwrap_or_else(|| name.clone()),
                kind: DeviceKind::Avd,
                state: if booting.contains(&name) {
                    DeviceState::Booting
                } else {
                    DeviceState::Shutdown
                },
                unavailable_reason: None,
                os_version: None,
                api_level: info.api_level,
                runtime_id: None,
                last_used_at: None,
                form_factor: form_factor::of_avd(&info),
            });
        }
        *self.known.lock().unwrap_or_else(|e| e.into_inner()) = rows.clone();
        Ok(rows)
    }

    /// The running emulator of an AVD, from a listing.
    fn serial_of_avd(&self, adb: &Adb, connected: &[AdbDevice], name: &str) -> Option<String> {
        connected
            .iter()
            .filter(|d| d.is_emulator())
            .find(|d| self.facts(adb, d).avd.as_deref() == Some(name))
            .map(|d| d.serial.clone())
    }

    /// A serial to act on: `avd:<name>` maps to its running emulator.
    fn serial_for(&self, device: &DeviceId) -> Result<String, EmulatorError> {
        match device.avd_name() {
            None => Ok(device.0.clone()),
            Some(name) => {
                let adb = self.adb()?;
                let connected = adb.devices()?;
                self.serial_of_avd(&adb, &connected, name).ok_or_else(|| {
                    EmulatorError::new(
                        ErrorCode::NotReady,
                        format!("The AVD {name} is not running; emulator_attach boots it."),
                    )
                })
            }
        }
    }

    fn boot_avd(&self, name: &str) -> Result<BootOutcome, EmulatorError> {
        if !avd::valid_avd_name(name) {
            return Err(EmulatorError::invalid_argument(format!(
                "{name:?} is not an AVD name."
            )));
        }
        let launched_new = std::sync::atomic::AtomicBool::new(false);
        let serial = once(&self.boots, name, || {
            let adb = self.adb()?;
            let connected = adb.devices()?;
            if self.serial_of_avd(&adb, &connected, name).is_some() {
                // Running (or starting) already: wait for it, it is not ours.
                return avd::wait_for_boot(&adb, name, None, avd::BOOT_TIMEOUT);
            }
            let emulator = self.tools().emulator.ok_or_else(|| {
                setup_missing(
                    "AVDs unavailable: install Android Emulator in Android Studio's SDK Manager.",
                )
            })?;
            if !self.avd_names().iter().any(|n| n == name) {
                return Err(not_found(name));
            }
            self.booting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(name.to_string());
            let result = (|| {
                let launched = avd::launch(&emulator, name)?;
                let data_dir = self.data_dir();
                avd::write_record(
                    &data_dir,
                    &avd::LaunchRecord {
                        pid: launched.pid,
                        avd: name.to_string(),
                        app_pid: std::process::id(),
                        started_at: now_epoch_secs(),
                    },
                );
                match avd::wait_for_boot(&adb, name, Some(&launched), avd::BOOT_TIMEOUT) {
                    Ok(serial) => {
                        // A31: a fresh boot shows the keyguard once.
                        let _ = adb.shell(&serial, "wm dismiss-keyguard", Duration::from_secs(10));
                        self.launched
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(serial.clone(), (name.to_string(), launched));
                        launched_new.store(true, std::sync::atomic::Ordering::Release);
                        Ok(serial)
                    }
                    Err(err) => {
                        // Headless and unseen: do not leave it behind.
                        if launched.exit_status().is_none() {
                            terminate(launched.pid);
                        }
                        avd::remove_record(&data_dir, name);
                        Err(err)
                    }
                }
            })();
            self.booting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|n| n != name);
            result
        })?;
        let booted_by_socode = launched_new.load(std::sync::atomic::Ordering::Acquire)
            || self
                .launched
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&serial);
        Ok(BootOutcome {
            device: DeviceId::new(serial),
            booted_by_socode,
        })
    }

    /// The live stream of a device, starting one when there is none (H5).
    fn stream(&self, device: &DeviceId) -> Result<Stream, EmulatorError> {
        let serial = self.serial_for(device)?;
        if let Some(stream) = self.live_stream(&serial) {
            return Ok(stream);
        }
        self.start_session(&DeviceId::new(&serial))?;
        self.live_stream(&serial).ok_or_else(|| {
            EmulatorError::new(ErrorCode::HelperFailed, "The Android stream ended at once.")
        })
    }

    fn live_stream(&self, serial: &str) -> Option<Stream> {
        let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        match streams.get(serial) {
            Some(stream) if !stream.session.is_closed() => Some(stream.clone()),
            Some(_) => {
                streams.remove(serial);
                None
            }
            None => None,
        }
    }

    /// The live session of a device, if any (no start).
    pub fn session(&self, device: &DeviceId) -> Option<Arc<ScrcpySession>> {
        let serial = self.serial_for(device).ok()?;
        self.live_stream(&serial).map(|s| s.session)
    }

    fn input<T>(
        &self,
        device: &DeviceId,
        work: impl FnOnce(&Input) -> Result<T, EmulatorError>,
    ) -> Result<T, EmulatorError> {
        let stream = self.stream(device)?;
        work(&Input {
            session: &stream.session,
        })
    }

    fn shell(
        &self,
        device: &DeviceId,
        line: &str,
        timeout: Duration,
    ) -> Result<command::Output, EmulatorError> {
        let serial = self.serial_for(device)?;
        self.adb()?.shell(&serial, line, timeout)
    }

    // -- Android extras beyond the shared contract ------------------------

    /// A tap held for `hold` (D24, long press).
    pub fn tap_hold(
        &self,
        device: &DeviceId,
        x: f64,
        y: f64,
        hold: Duration,
    ) -> Result<(), EmulatorError> {
        check_unit(x, y)?;
        self.input(device, |input| input.tap(x, y, hold))
    }

    /// A gesture over `duration_ms` (D4's optional duration).
    pub fn gesture_timed(
        &self,
        device: &DeviceId,
        points: &[TouchPoint],
        duration_ms: u64,
    ) -> Result<(), EmulatorError> {
        for p in points {
            check_unit(p.x, p.y)?;
        }
        self.input(device, |input| input.gesture(points, duration_ms))
    }

    /// C3: a wheel scroll at a point. `delta_x`/`delta_y` are the host's pixel
    /// deltas with the content-motion sign (GPUI's `ScrollWheelEvent`:
    /// positive `y` moves content down, showing what is above), 20 px per
    /// notch.
    pub fn scroll(
        &self,
        device: &DeviceId,
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    ) -> Result<(), EmulatorError> {
        check_unit(x, y)?;
        let (notches_x, notches_y) = scroll_notches(delta_x, delta_y);
        self.input(device, |input| input.scroll(x, y, notches_x, notches_y))
    }

    /// Types text and answers the method that ran (D5's answer).
    pub fn type_text_method(
        &self,
        device: &DeviceId,
        text: &str,
    ) -> Result<&'static str, EmulatorError> {
        self.input(device, |input| input.type_text(text))
    }

    /// D25: notification shade, quick settings, collapse.
    pub fn panel(&self, device: &DeviceId, panel: Panel) -> Result<(), EmulatorError> {
        let message = match panel {
            Panel::Notifications => control::expand_notification_panel(),
            Panel::QuickSettings => control::expand_settings_panel(),
            Panel::Collapse => control::collapse_panels(),
        };
        self.input(device, |input| input.session.send(&message))
    }

    /// C14: asks for the device clipboard (copy key 1 / cut 2 first); the
    /// text arrives through `ScrcpySession::on_device_clipboard`.
    pub fn request_clipboard(
        &self,
        device: &DeviceId,
        key: control::CopyKey,
    ) -> Result<(), EmulatorError> {
        self.input(device, |input| {
            input.session.send(&control::get_clipboard(key))
        })
    }

    /// D26: force-stop an app.
    pub fn force_stop(&self, device: &DeviceId, package: &str) -> Result<(), EmulatorError> {
        check_package(package)?;
        let out = self.shell(
            device,
            &format!("am force-stop {}", quote(package)),
            command::DEFAULT_TIMEOUT,
        )?;
        apps::pm_result(&out, "am force-stop")
    }

    /// D26: clear an app's data.
    pub fn clear_data(&self, device: &DeviceId, package: &str) -> Result<(), EmulatorError> {
        check_package(package)?;
        let out = self.shell(
            device,
            &format!("pm clear {}", quote(package)),
            command::DEFAULT_TIMEOUT,
        )?;
        if out.success() && out.stdout_text().contains("Success") {
            Ok(())
        } else {
            Err(out.failure("pm clear"))
        }
    }

    /// D26: uninstall an app.
    pub fn uninstall(&self, device: &DeviceId, package: &str) -> Result<(), EmulatorError> {
        check_package(package)?;
        let serial = self.serial_for(device)?;
        let out = self
            .adb()?
            .on(&serial, &["uninstall", package], command::DEFAULT_TIMEOUT)?;
        if out.success() && out.stdout_text().contains("Success") {
            Ok(())
        } else {
            Err(out.failure("adb uninstall"))
        }
    }

    /// D26: third-party packages.
    pub fn list_packages(&self, device: &DeviceId) -> Result<Vec<String>, EmulatorError> {
        let out = self.shell(device, "pm list packages -3", command::DEFAULT_TIMEOUT)?;
        if !out.success() {
            return Err(out.failure("pm list packages"));
        }
        let mut packages: Vec<String> = out
            .stdout_text()
            .lines()
            .filter_map(|line| line.trim().strip_prefix("package:"))
            .map(str::to_string)
            .collect();
        packages.sort();
        Ok(packages)
    }

    /// The current rotation (`settings get system user_rotation`).
    pub fn user_rotation(&self, device: &DeviceId) -> Result<u32, EmulatorError> {
        let out = self.shell(
            device,
            "settings get system user_rotation",
            Duration::from_secs(10),
        )?;
        out.stdout_text()
            .trim()
            .parse()
            .map_err(|_| out.failure("settings get system user_rotation"))
    }

    /// AX nodes with the tree's count, truncation and screen size.
    pub fn accessibility_tree(
        &self,
        device: &DeviceId,
        max_nodes: usize,
    ) -> Result<uiautomator::AxTree, EmulatorError> {
        let serial = self.serial_for(device)?;
        let adb = self.adb()?;
        let natural = adb.wm_size(&serial)?;
        let token = format!("{:08x}", super::scrcpy::server::new_scid());
        let out = adb.shell(
            &serial,
            &uiautomator::dump_command(&token),
            Duration::from_secs(30),
        )?;
        uiautomator::parse_dump(&out.stdout_text(), natural, max_nodes)
    }

    /// Emulators a crashed earlier run launched (A8), to offer stopping.
    fn prefs_of(&self, serial: &str) -> StreamPrefs {
        self.prefs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(serial)
            .copied()
            .unwrap_or_default()
    }

    /// Starts a scrcpy session with the device's current choices, retrying
    /// once (F9). `replacing` hands it the running stream's frame source and
    /// keeps it on standby until it takes over.
    fn start_stream(
        &self,
        serial: &str,
        replacing: Option<&ScrcpySession>,
    ) -> Result<Arc<ScrcpySession>, EmulatorError> {
        let adb = self.adb()?;
        let cache = self.jar_cache();
        let prefs = self.prefs_of(serial);
        let start = StartOptions {
            stream: prefs.options,
            frames: replacing.map(|old| old.frames()),
            standby: replacing.is_some(),
            audio_muted: prefs.audio_muted,
        };
        match ScrcpySession::start_with(&adb, serial, &cache, start.clone()) {
            Ok(session) => Ok(session),
            Err(first) if first.code == ErrorCode::HelperFailed => {
                super::probe(|| {
                    format!("{serial}: stream start failed, retrying: {}", first.message)
                });
                // F9: the adb server may have restarted; one more try.
                std::thread::sleep(RESTART_PAUSE);
                ScrcpySession::start_with(&adb, serial, &cache, start).map_err(|_| first)
            }
            Err(err) => Err(err),
        }
    }

    /// Changes a device's stream choices. A running stream whose options
    /// differ is replaced by a new scrcpy session that publishes into the
    /// same frame source, with the same input sink, so the tab notices only
    /// a short pause; until then the old stream keeps showing. Without a
    /// running stream the choice applies to the next one.
    fn change_stream(
        &self,
        device: &DeviceId,
        change: impl Fn(&mut StreamPrefs),
    ) -> Result<(), EmulatorError> {
        let serial = self.serial_for(device)?;
        let before = {
            let mut prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
            let entry = prefs.entry(serial.clone()).or_default();
            let before = *entry;
            change(entry);
            before
        };
        loop {
            let Some(stream) = self.live_stream(&serial) else {
                return Ok(());
            };
            let wanted = self.prefs_of(&serial);
            stream.session.set_audio_muted(wanted.audio_muted);
            if stream.session.options == wanted.options {
                return Ok(());
            }
            let result = once(&self.starts, &serial, || {
                let Some(old) = self.live_stream(&serial) else {
                    return Err(EmulatorError::new(
                        ErrorCode::NotReady,
                        "The Android stream ended while it was being changed.",
                    ));
                };
                let booted_by_socode = self
                    .launched
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains_key(&serial);
                if old.session.options == self.prefs_of(&serial).options {
                    return Ok(session_info(&old.session, booted_by_socode));
                }
                let session = self.start_stream(&serial, Some(&old.session))?;
                let info = session_info(&session, booted_by_socode);
                // Listed before the old one closes, so the device never
                // looks stream-less; the old one stops publishing before the
                // new one starts.
                self.streams
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(
                        serial.clone(),
                        Stream {
                            session: session.clone(),
                            sink: old.sink.clone(),
                        },
                    );
                old.sink.retarget(&session);
                old.session.retire();
                session.go_live();
                if self.is_paused(&serial) {
                    session.set_paused(true);
                }
                Ok(info)
            });
            match result {
                // Also after joining another caller's start: look again.
                Ok(_) => continue,
                Err(err) => {
                    // The running stream stays; so do its choices.
                    let mut prefs = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(stream) = self.live_stream(&serial) {
                        let entry = prefs.entry(serial.clone()).or_default();
                        entry.options = stream.session.options;
                    } else {
                        prefs.insert(serial.clone(), before);
                    }
                    return Err(err);
                }
            }
        }
    }

    /// Device audio on the Mac (L7), off by default. Turning it on or off
    /// restarts the device's running stream (the tab keeps its frames and
    /// input); with no stream running it applies to the next one. Needs
    /// Android 11 (API 30); an `Auto` source becomes `playback` on Android 13
    /// and newer, else `output`.
    pub fn set_audio(&self, device: &DeviceId, enabled: bool) -> Result<(), EmulatorError> {
        let mut api = None;
        if enabled {
            let serial = self.serial_for(device)?;
            api = self
                .adb()?
                .getprop_one(&serial, "ro.build.version.sdk")
                .and_then(|v| v.trim().parse::<u32>().ok());
            if let Some(api) = api.filter(|api| *api < AUDIO_MIN_API) {
                return Err(EmulatorError::unsupported(format!(
                    "Device audio needs Android 11 (API {AUDIO_MIN_API}) or newer; this device runs API {api}."
                )));
            }
        }
        self.change_stream(device, |prefs| {
            prefs.options.audio = enabled;
            if enabled {
                prefs.options.audio_source = prefs.options.audio_source.resolve(api);
            }
        })
    }

    /// Where the device audio is captured; restarts a running stream with
    /// audio on.
    pub fn set_audio_source(
        &self,
        device: &DeviceId,
        source: AudioSource,
    ) -> Result<(), EmulatorError> {
        self.change_stream(device, |prefs| prefs.options.audio_source = source)
    }

    /// Mutes the Mac's playback without restarting anything.
    pub fn set_audio_muted(&self, device: &DeviceId, muted: bool) -> Result<(), EmulatorError> {
        self.change_stream(device, |prefs| prefs.audio_muted = muted)
    }

    /// The device's audio choices and what the running stream reports.
    pub fn audio(&self, device: &DeviceId) -> Result<AndroidAudio, EmulatorError> {
        let serial = self.serial_for(device)?;
        let prefs = self.prefs_of(&serial);
        let session = self.live_stream(&serial).map(|stream| stream.session);
        let player = session.as_ref().and_then(|s| s.audio_player());
        Ok(AndroidAudio {
            enabled: prefs.options.audio,
            muted: prefs.audio_muted,
            source: prefs.options.audio_source,
            status: session
                .as_ref()
                .map(|s| s.audio_status())
                .unwrap_or(AudioStatus::Off),
            output_error: player
                .as_ref()
                .and_then(|p| p.output_error().map(str::to_string)),
            stats: player.as_ref().map(|p| p.stats()),
        })
    }

    /// The device's displays (scrcpy's `list_displays`), main display first,
    /// without the virtual displays scrcpy itself mirrors through.
    pub fn displays(&self, device: &DeviceId) -> Result<Vec<AndroidDisplay>, EmulatorError> {
        let serial = self.serial_for(device)?;
        let adb = self.adb()?;
        let jar = server::ensure_cached(&self.jar_cache())?;
        let scid = server::new_scid();
        let device_jar = server::device_jar_path(scid);
        let push = adb.on(
            &serial,
            &["push", &jar.to_string_lossy(), &device_jar],
            Duration::from_secs(60),
        )?;
        if !push.success() {
            return Err(push.failure("adb push scrcpy-server"));
        }
        let out = adb.shell(
            &serial,
            &server::list_displays_command(scid),
            LIST_DISPLAYS_TIMEOUT,
        );
        // The server removes its jar when it exits; make sure.
        let _ = adb.shell(
            &serial,
            &format!("rm -f {device_jar}"),
            Duration::from_secs(10),
        );
        let out = out?;
        let text = out.stdout_text();
        let mut list = displays::parse_display_list(&text);
        if list.is_empty() {
            return Err(out.failure("scrcpy-server list_displays"));
        }
        // A running stream's own mirror display is not one to pick.
        list.retain(|d| !d.is_scrcpy_mirror());
        list.sort_by_key(|d| d.id);
        Ok(list)
    }

    /// The display the device's stream shows (0 = main).
    pub fn display_id(&self, device: &DeviceId) -> Result<u32, EmulatorError> {
        Ok(self.prefs_of(&self.serial_for(device)?).options.display_id)
    }

    /// Shows another display, and sends input to it; restarts a running
    /// stream. The display must be one [`displays`](Self::displays) lists.
    pub fn set_display(&self, device: &DeviceId, display_id: u32) -> Result<(), EmulatorError> {
        if display_id != 0 && !self.displays(device)?.iter().any(|d| d.id == display_id) {
            return Err(EmulatorError::invalid_argument(format!(
                "The device has no display {display_id}; emulator displays lists them."
            )));
        }
        self.change_stream(device, |prefs| prefs.options.display_id = display_id)
    }

    pub fn orphaned_launches(&self) -> Vec<avd::LaunchRecord> {
        avd::orphaned_records(&self.data_dir())
    }

    fn is_paused(&self, serial: &str) -> bool {
        self.paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(serial)
    }

    /// L7 for the tools and the tab: applies what `change` gives (audio on
    /// or off, mute, source) and answers the audio state as JSON.
    pub fn change_audio(
        &self,
        device: &DeviceId,
        change: &crate::contract::AudioChange,
    ) -> Result<serde_json::Value, EmulatorError> {
        if let Some(source) = &change.source {
            self.set_audio_source(device, parse_audio_source(source)?)?;
        }
        if let Some(enabled) = change.enabled {
            self.set_audio(device, enabled)?;
        }
        if let Some(muted) = change.muted {
            self.set_audio_muted(device, muted)?;
        }
        Ok(audio_json(&self.audio(device)?))
    }

    /// L2: starts recording the screen into `path` in 3-minute segments.
    fn start_recording(
        &self,
        device: &DeviceId,
        path: &Path,
    ) -> Result<crate::contract::RecordingState, EmulatorError> {
        use crate::recording::{AdbSegments, SegmentedRecording};
        let serial = self.serial_for(device)?;
        let adb = self.adb()?.path().to_path_buf();
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let token = format!(
            "{:x}{:x}{}",
            std::process::id(),
            now_epoch_secs(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        self.recordings.start(device.as_str(), path, |path| {
            let runner = Arc::new(AdbSegments { adb, serial });
            Ok(Box::new(SegmentedRecording::start(runner, &token, path)?)
                as Box<dyn crate::recording::ActiveRecording>)
        })
    }
}

/// An audio source by its name in the tools: `auto`, `output`, `playback`.
pub fn parse_audio_source(name: &str) -> Result<AudioSource, EmulatorError> {
    match name.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(AudioSource::Auto),
        "output" => Ok(AudioSource::Output),
        "playback" => Ok(AudioSource::Playback),
        other => Err(EmulatorError::invalid_argument(format!(
            "Unknown audio source {other:?}; use auto, output or playback."
        ))),
    }
}

fn audio_source_name(source: AudioSource) -> &'static str {
    match source {
        AudioSource::Auto => "auto",
        AudioSource::Output => "output",
        AudioSource::Playback => "playback",
    }
}

/// The audio state the tools answer: `{enabled, muted, source, status,
/// reason?, output_error?}`; `status` is `off`, `starting`, `playing` or
/// `unavailable` (with `reason`).
pub fn audio_json(audio: &AndroidAudio) -> serde_json::Value {
    let (status, reason) = match &audio.status {
        AudioStatus::Off => ("off", None),
        AudioStatus::Starting => ("starting", None),
        AudioStatus::Playing => ("playing", None),
        AudioStatus::Unavailable(why) => ("unavailable", Some(why.clone())),
    };
    let mut value = serde_json::json!({
        "enabled": audio.enabled,
        "muted": audio.muted,
        "source": audio_source_name(audio.source),
        "status": status,
    });
    if let Some(reason) = reason {
        value["reason"] = reason.into();
    }
    if let Some(error) = &audio.output_error {
        value["output_error"] = error.clone().into();
    }
    value
}

/// The displays the tools answer: `{displays: [{id, width?, height?, dpi?,
/// kind?, name?}], display_id}`.
pub fn displays_json(displays: &[AndroidDisplay], current: u32) -> serde_json::Value {
    let list: Vec<serde_json::Value> = displays
        .iter()
        .map(|d| {
            let mut row = serde_json::json!({"id": d.id});
            if let Some((width, height)) = d.size {
                row["width"] = width.into();
                row["height"] = height.into();
            }
            if let Some(dpi) = d.dpi {
                row["dpi"] = dpi.into();
            }
            if let Some(kind) = &d.kind {
                row["kind"] = kind.clone().into();
            }
            if let Some(name) = &d.name {
                row["name"] = name.clone().into();
            }
            row
        })
        .collect();
    serde_json::json!({"displays": list, "display_id": current})
}

/// D25's panels (the contract's [`PanelAction`]).
pub use crate::contract::PanelAction as Panel;

fn session_info(session: &ScrcpySession, booted_by_socode: bool) -> SessionInfo {
    SessionInfo {
        device: DeviceId::new(&session.serial),
        platform: Platform::Android,
        stream: StreamKind::Scrcpy {
            local_port: session.local_port,
            socket_name: session.socket_name.clone(),
        },
        booted_by_socode,
    }
}

/// Host pixel deltas (content-motion sign) to Android scroll notches.
/// Android's `AXIS_VSCROLL` is positive when scrolling up, which moves the
/// content down: the same sign as the host's delta.
pub fn scroll_notches(delta_x: f64, delta_y: f64) -> (f64, f64) {
    (
        delta_x / super::input::SCROLL_PIXELS_PER_NOTCH,
        delta_y / super::input::SCROLL_PIXELS_PER_NOTCH,
    )
}

fn check_unit(x: f64, y: f64) -> Result<(), EmulatorError> {
    let ok = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
    if ok(x) && ok(y) {
        Ok(())
    } else {
        Err(EmulatorError::invalid_argument(format!(
            "Coordinates must be between 0 and 1, not ({x}, {y})."
        )))
    }
}

fn check_package(package: &str) -> Result<(), EmulatorError> {
    if apps::valid_package(package) {
        Ok(())
    } else {
        Err(EmulatorError::invalid_argument(format!(
            "{package:?} is not an Android package name."
        )))
    }
}

fn terminate(pid: u32) {
    #[cfg(unix)]
    // SAFETY: a pid SOCode started; SIGTERM asks it to quit.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// `settings put system user_rotation` values (D7).
pub fn user_rotation_value(orientation: Orientation) -> u32 {
    match orientation {
        Orientation::Portrait => 0,
        Orientation::LandscapeLeft => 1,
        Orientation::PortraitUpsideDown => 2,
        Orientation::LandscapeRight => 3,
    }
}

impl EmulatorBackend for AndroidBackend {
    fn platform(&self) -> Platform {
        Platform::Android
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::ALL
    }

    fn supported_on_host(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn availability(&self) -> Availability {
        let tools = self.tools();
        let sdk_path = tools.root.clone();
        let Some(adb_path) = tools.adb.clone() else {
            let (kind, message) = if tools.root.is_none() {
                (
                    SetupProblemKind::AndroidSdk,
                    "No Android SDK found: install Android Studio, or set the SDK folder in Settings → Mobile Emulator.",
                )
            } else {
                (
                    SetupProblemKind::Adb,
                    "The Android SDK has no platform-tools/adb: install Android SDK Platform-Tools in Android Studio's SDK Manager.",
                )
            };
            return Availability {
                available: false,
                problem: Some(SetupProblem::new(kind, message)),
                sdk_path,
                devices: Vec::new(),
            };
        };
        if let Err(err) = super::scrcpy::server::verify_embedded() {
            return Availability {
                available: false,
                problem: Some(SetupProblem::new(SetupProblemKind::AndroidSdk, err.message)),
                sdk_path,
                devices: Vec::new(),
            };
        }
        let devices = match self.list() {
            Ok(devices) => devices,
            Err(err) => {
                return Availability {
                    available: false,
                    problem: Some(SetupProblem::new(
                        SetupProblemKind::Adb,
                        format!("{} does not answer: {}", adb_path.display(), err.message),
                    )),
                    sdk_path,
                    devices: Vec::new(),
                }
            }
        };
        let problem = if tools.emulator.is_none() {
            Some(SetupProblem::new(
                SetupProblemKind::EmulatorPackage,
                "AVDs unavailable: install Android Emulator in Android Studio's SDK Manager.",
            ))
        } else if devices.is_empty() {
            Some(SetupProblem::new(
                SetupProblemKind::NoDevices,
                "No AVDs and no connected devices: create a virtual device in Android Studio's Device Manager, or connect a phone with USB debugging on.",
            ))
        } else {
            None
        };
        Availability {
            available: true,
            problem,
            sdk_path,
            devices,
        }
    }

    fn list_devices(&self) -> Result<Vec<Device>, EmulatorError> {
        self.list()
    }

    fn running_device_ids(&self) -> Option<Vec<DeviceId>> {
        let adb = self.adb().ok()?;
        let devices = adb.devices().ok()?;
        Some(
            devices
                .into_iter()
                .map(|d| DeviceId::new(d.serial))
                .collect(),
        )
    }

    fn owns(&self, selector: &str) -> bool {
        let selector = selector.trim();
        if selector.starts_with(DeviceId::AVD_PREFIX) {
            return true;
        }
        if let Some(port) = selector.strip_prefix("emulator-") {
            if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
                return true;
            }
        }
        if let Some((host, port)) = selector.rsplit_once(':') {
            if !host.is_empty() && host.contains('.') && port.parse::<u16>().is_ok() {
                return true;
            }
        }
        self.known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|d| d.id.0 == selector || d.name == selector || d.id.avd_name() == Some(selector))
    }

    fn resolve(&self, selector: &str) -> Result<DeviceId, EmulatorError> {
        let selector = selector.trim();
        if selector.is_empty() {
            return Err(EmulatorError::invalid_argument("An empty device selector."));
        }
        let adb = self.adb()?;
        let connected = adb.devices()?;
        if let Some(name) = selector.strip_prefix(DeviceId::AVD_PREFIX) {
            if let Some(serial) = self.serial_of_avd(&adb, &connected, name) {
                return Ok(DeviceId::new(serial));
            }
            if self.avd_names().iter().any(|n| n == name) {
                return Ok(DeviceId::avd(name));
            }
            return Err(not_found(selector));
        }
        if connected.iter().any(|d| d.serial == selector) {
            return Ok(DeviceId::new(selector));
        }
        // A29: an AVD name maps to its running emulator, else to the AVD.
        if let Some(serial) = self.serial_of_avd(&adb, &connected, selector) {
            return Ok(DeviceId::new(serial));
        }
        let devices = self.list()?;
        if let Some(device) = devices.iter().find(|d| d.id.avd_name() == Some(selector)) {
            return Ok(device.id.clone());
        }
        // Exact name before substring (A22).
        let exact: Vec<&Device> = devices.iter().filter(|d| d.name == selector).collect();
        if exact.len() == 1 {
            return Ok(exact[0].id.clone());
        }
        let lower = selector.to_lowercase();
        let partial: Vec<&Device> = devices
            .iter()
            .filter(|d| d.name.to_lowercase().contains(&lower))
            .collect();
        match partial.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Err(not_found(selector)),
            many => Err(EmulatorError::new(
                ErrorCode::DeviceNotFound,
                format!(
                    "{selector:?} matches several devices: {}. Pass one of their ids.",
                    many.iter()
                        .map(|d| format!("{} ({})", d.name, d.id))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )),
        }
    }

    fn ensure_booted(&self, selector: &str) -> Result<BootOutcome, EmulatorError> {
        let id = self.resolve(selector)?;
        if let Some(name) = id.avd_name() {
            return self.boot_avd(name);
        }
        let adb = self.adb()?;
        let serial = id.0.clone();
        let deadline = Instant::now() + avd::BOOT_TIMEOUT;
        loop {
            let devices = adb.devices()?;
            let Some(device) = devices.iter().find(|d| d.serial == serial) else {
                return Err(EmulatorError::new(
                    ErrorCode::DeviceNotFound,
                    format!("{serial} is no longer connected."),
                ));
            };
            match &device.state {
                AdbState::Device => {
                    if !device.is_emulator()
                        || adb.getprop_one(&serial, "sys.boot_completed").as_deref() == Some("1")
                    {
                        let booted_by_socode = self
                            .launched
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains_key(&serial);
                        return Ok(BootOutcome {
                            device: id,
                            booted_by_socode,
                        });
                    }
                }
                AdbState::Offline | AdbState::Connecting => {}
                other => return Err(adb::not_ready(&serial, other)),
            }
            if Instant::now() >= deadline {
                return Err(EmulatorError::new(
                    ErrorCode::BootTimeout,
                    format!("{serial} did not finish booting in time; retry emulator_attach."),
                ));
            }
            std::thread::sleep(avd::BOOT_POLL);
        }
    }

    fn start_session(&self, device: &DeviceId) -> Result<SessionInfo, EmulatorError> {
        let serial = self.serial_for(device)?;
        let booted_by_socode = self
            .launched
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&serial);
        let info = |session: &ScrcpySession| session_info(session, booted_by_socode);
        if let Some(stream) = self.live_stream(&serial) {
            return Ok(info(&stream.session));
        }
        once(&self.starts, &serial, || {
            if let Some(stream) = self.live_stream(&serial) {
                return Ok(info(&stream.session));
            }
            let session = self.start_stream(&serial, None)?;
            let sink = AndroidInputSink::new(&session);
            let result = info(&session);
            self.streams
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(serial.clone(), Stream { session, sink });
            Ok(result)
        })
    }

    fn session_alive(&self, info: &SessionInfo) -> bool {
        self.live_stream(&info.device.0).is_some()
    }

    fn stop_session(&self, device: &DeviceId, _scope: StopScope) {
        // L2: the file is finished and pulled while the device still runs.
        self.recordings.stop_quietly(device.as_str());
        let Ok(serial) = self.serial_for(device) else {
            return;
        };
        self.paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&serial);
        let stream = self
            .streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&serial);
        self.prefs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&serial);
        if let Some(stream) = stream {
            stream.session.close();
        }
    }

    fn shutdown(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        let serial = match self.serial_for(device) {
            Ok(serial) => serial,
            // An AVD that is not running is already shut down.
            Err(err) if err.code == ErrorCode::NotReady => return Ok(()),
            Err(err) => return Err(err),
        };
        if !serial.starts_with("emulator-") {
            return Err(EmulatorError::unsupported(
                "Physical Android devices are not shut down from SOCode.",
            ));
        }
        self.stop_session(device, StopScope::default());
        let adb = self.adb()?;
        let _ = adb.on(&serial, &["emu", "kill"], Duration::from_secs(10));
        let launched = self
            .launched
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&serial);
        self.facts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&serial);
        // The emulator saves its Quick Boot snapshot before it exits, which
        // takes 10-20 s; an emulator SOCode launched is gone when its
        // process ends.
        // The launcher may hand off to its qemu child and exit at once, so a
        // finished launcher alone does not mean the emulator is gone.
        let gone = |adb: &Adb| {
            let unlisted = adb
                .devices()
                .is_ok_and(|devices| !devices.iter().any(|d| d.serial == serial));
            unlisted
                && launched
                    .as_ref()
                    .is_none_or(|(_, process)| process.exit_status().is_some())
        };
        let wait = |limit: Duration| {
            let deadline = Instant::now() + limit;
            loop {
                if gone(&adb) {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(SHUTDOWN_POLL);
            }
        };
        let mut done = wait(SHUTDOWN_TIMEOUT);
        if let Some((name, process)) = &launched {
            if !done && process.exit_status().is_none() {
                // A6: still there and ours: SIGTERM, which also exits cleanly.
                terminate(process.pid);
                done = wait(SHUTDOWN_TIMEOUT);
            }
            avd::remove_record(&self.data_dir(), name);
        }
        if done {
            Ok(())
        } else {
            Err(EmulatorError::new(
                ErrorCode::Timeout,
                format!("{serial} did not shut down in time."),
            ))
        }
    }

    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        self.session(device).map(|session| session.frames())
    }

    /// L9: while no tab draws the device, its video packets are dropped
    /// before decoding; a resume asks the server for a key frame
    /// (`RESET_VIDEO`), so a picture comes at once. Never blocks: the
    /// control message goes out on a thread of its own.
    fn pause_stream(&self, device: &DeviceId, paused: bool) {
        // An `avd:` id would need adb to find its serial; the hub always
        // passes the running serial.
        let serial = device.as_str().to_string();
        {
            let mut set = self.paused.lock().unwrap_or_else(|e| e.into_inner());
            let changed = if paused {
                set.insert(serial.clone())
            } else {
                set.remove(&serial)
            };
            if !changed {
                return;
            }
        }
        let Some(stream) = self.live_stream(&serial) else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("socode-scrcpy-pause".into())
            .spawn(move || stream.session.set_paused(paused));
    }

    fn recording(&self, device: &DeviceId) -> Option<crate::contract::RecordingState> {
        self.recordings.state(device.as_str())
    }

    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        let serial = self.serial_for(device).ok()?;
        self.live_stream(&serial)
            .map(|stream| stream.sink as Arc<dyn InputSink>)
    }

    fn input_blocked(&self, device: &DeviceId) -> Option<String> {
        // F8: the server keeps dropping touches sized for another video.
        let session = self.session(device)?;
        session.touches_ignored().then(|| {
            "The device keeps ignoring touches made for another screen size; detach and attach again."
                .to_string()
        })
    }

    fn tap(&self, device: &DeviceId, x: f64, y: f64) -> Result<(), EmulatorError> {
        self.tap_hold(device, x, y, Duration::ZERO)
    }

    fn gesture(&self, device: &DeviceId, points: &[TouchPoint]) -> Result<(), EmulatorError> {
        self.gesture_timed(device, points, GESTURE_DURATION_MS)
    }

    fn type_text(&self, device: &DeviceId, text: &str) -> Result<(), EmulatorError> {
        self.type_text_method(device, text).map(|_| ())
    }

    fn button(&self, device: &DeviceId, button: Button) -> Result<(), EmulatorError> {
        if !self.supports_button(button) {
            return Err(EmulatorError::unsupported(format!(
                "Android has no {} button.",
                button.as_str()
            )));
        }
        self.input(device, |input| input.button(button))
    }

    fn supports_button(&self, button: Button) -> bool {
        super::input::button_keycode(button).is_some()
    }

    fn rotate(&self, device: &DeviceId, orientation: Orientation) -> Result<(), EmulatorError> {
        let value = user_rotation_value(orientation);
        let line = format!(
            "settings put system accelerometer_rotation 0 && settings put system user_rotation {value}"
        );
        let out = self.shell(device, &line, Duration::from_secs(10))?;
        if !out.success() {
            return Err(out.failure("settings put system user_rotation"));
        }
        let now = self.user_rotation(device)?;
        if now != value {
            return Err(EmulatorError::new(
                ErrorCode::CommandFailed,
                format!("The device kept rotation {now} instead of {value}."),
            ));
        }
        Ok(())
    }

    fn screenshot(&self, device: &DeviceId) -> Result<Image, EmulatorError> {
        let serial = self.serial_for(device)?;
        let out = self.adb()?.on(
            &serial,
            &["exec-out", "screencap", "-p"],
            Duration::from_secs(30),
        )?;
        let (width, height) = apps::png_size(&out.stdout)
            .filter(|_| out.success())
            .ok_or_else(|| out.failure("adb exec-out screencap"))?;
        Ok(Image {
            mime: "image/png",
            bytes: out.stdout,
            width,
            height,
        })
    }

    fn accessibility(
        &self,
        device: &DeviceId,
        max_nodes: usize,
    ) -> Result<Vec<AxNode>, EmulatorError> {
        self.accessibility_tree(device, max_nodes)
            .map(|tree| tree.nodes)
    }

    fn install(
        &self,
        device: &DeviceId,
        path: &Path,
        reinstall: bool,
    ) -> Result<(), EmulatorError> {
        apps::check_apk(path)?;
        let serial = self.serial_for(device)?;
        let path = path.to_string_lossy();
        let mut args = vec!["install"];
        if reinstall {
            args.push("-r");
        }
        args.extend(["-t", &path]);
        let out = self.adb()?.on(&serial, &args, INSTALL_TIMEOUT)?;
        apps::install_result(&out)
    }

    fn launch(
        &self,
        device: &DeviceId,
        app: &str,
        activity: Option<&str>,
        args: &[String],
    ) -> Result<(), EmulatorError> {
        check_package(app)?;
        let extra = command::shell_line(args);
        let start = |component: &str| -> Result<(), EmulatorError> {
            let line = format!("am start -W -n {} {extra}", quote(component));
            let out = self.shell(device, line.trim_end(), command::DEFAULT_TIMEOUT)?;
            apps::am_start_result(&out, "am start")
        };
        if let Some(activity) = activity.filter(|a| !a.trim().is_empty()) {
            return start(&apps::component(app, activity.trim()));
        }
        let resolve = self.shell(
            device,
            &format!(
                "cmd package resolve-activity --brief -c android.intent.category.LAUNCHER {}",
                quote(app)
            ),
            Duration::from_secs(15),
        )?;
        if let Some(component) = apps::resolved_activity(&resolve.stdout_text()) {
            return start(&component);
        }
        let out = self.shell(
            device,
            &format!(
                "monkey -p {} -c android.intent.category.LAUNCHER 1",
                quote(app)
            ),
            command::DEFAULT_TIMEOUT,
        )?;
        if !out.success()
            || out.text().contains("monkey aborted")
            || out.text().contains("No activities found")
        {
            return Err(out.failure(&format!("Launching {app}")));
        }
        Ok(())
    }

    fn open_url(&self, device: &DeviceId, url: &str) -> Result<(), EmulatorError> {
        if url.trim().is_empty() || !url.contains(':') {
            return Err(EmulatorError::invalid_argument(format!(
                "{url:?} is not a URL with a scheme."
            )));
        }
        let line = format!(
            "am start -W -a android.intent.action.VIEW -d {}",
            quote(url)
        );
        let out = self.shell(device, &line, command::DEFAULT_TIMEOUT)?;
        apps::am_start_result(&out, "am start (open URL)")
    }

    fn permission(
        &self,
        device: &DeviceId,
        op: PermissionOp,
        app: Option<&str>,
        permission: Option<&str>,
    ) -> Result<(), EmulatorError> {
        let app = app.filter(|a| !a.is_empty()).ok_or_else(|| {
            EmulatorError::invalid_argument(
                "Android permissions need app (a package name); a reset across every app is not supported.",
            )
        })?;
        check_package(app)?;
        match (op, permission.filter(|p| !p.is_empty())) {
            (PermissionOp::Grant | PermissionOp::Revoke, None) => {
                Err(EmulatorError::invalid_argument(
                    "grant and revoke need permission, e.g. android.permission.CAMERA.",
                ))
            }
            (PermissionOp::Grant, Some(perm)) | (PermissionOp::Revoke, Some(perm)) => {
                let line = apps::permission_line(op == PermissionOp::Grant, app, perm);
                let out = self.shell(device, &line, command::DEFAULT_TIMEOUT)?;
                apps::pm_result(&out, &line)
            }
            (PermissionOp::Reset, Some(perm)) => {
                let line = apps::permission_line(false, app, perm);
                let out = self.shell(device, &line, command::DEFAULT_TIMEOUT)?;
                apps::pm_result(&out, &line)
            }
            (PermissionOp::Reset, None) => {
                let out = self.shell(
                    device,
                    &format!("dumpsys package {}", quote(app)),
                    command::DEFAULT_TIMEOUT,
                )?;
                if !out.success() {
                    return Err(out.failure("dumpsys package"));
                }
                for perm in apps::granted_runtime_permissions(&out.stdout_text()) {
                    let line = apps::permission_line(false, app, &perm);
                    let out = self.shell(device, &line, command::DEFAULT_TIMEOUT)?;
                    // System-fixed permissions cannot change; skip them.
                    if out.status == Some(255) {
                        continue;
                    }
                    apps::pm_result(&out, &line)?;
                }
                Ok(())
            }
        }
    }

    fn logs(&self, device: &DeviceId, query: &LogQuery) -> Result<Vec<LogEntry>, EmulatorError> {
        let serial = self.serial_for(device)?;
        let adb = self.adb()?;
        let pid = match query.app.as_deref().filter(|a| !a.is_empty()) {
            None => None,
            Some(app) => {
                check_package(app)?;
                let out = adb.shell(
                    &serial,
                    &format!("pidof -s {}", quote(app)),
                    Duration::from_secs(10),
                )?;
                let pid = out
                    .stdout_text()
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .ok_or_else(|| {
                        EmulatorError::new(
                            ErrorCode::NotReady,
                            format!("{app} is not running; launch it first, or leave out app."),
                        )
                    })?;
                Some(pid)
            }
        };
        let since = query.since.and_then(|since| {
            SystemTime::now()
                .checked_sub(since)?
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis())
        });
        let lines = query.lines.clamp(1, logcat::MAX_LINES) as usize;
        let mut args = vec!["-s".to_string(), serial.clone()];
        args.extend(logcat::args(query, pid, since));
        let out = adb.run(&args, command::DEFAULT_TIMEOUT)?;
        if !out.success() {
            return Err(out.failure("adb logcat"));
        }
        let mut entries = logcat::parse(&out.stdout_text());
        if entries.len() > lines {
            entries.drain(..entries.len() - lines);
        }
        Ok(entries)
    }

    fn exec(&self, device: &DeviceId, command_line: &str) -> Result<String, EmulatorError> {
        if command_line.trim().is_empty() {
            return Err(EmulatorError::invalid_argument("An empty command."));
        }
        let out = self.shell(device, command_line, command::DEFAULT_TIMEOUT)?;
        let mut text = out.text();
        let mut truncated = out.truncated;
        if text.len() > EXEC_OUTPUT_CAP {
            text = tail_chars(&text, EXEC_OUTPUT_CAP).to_string();
            truncated = true;
        }
        if truncated {
            text = format!(
                "[output truncated to the last {} KiB]\n{text}",
                EXEC_OUTPUT_CAP >> 10
            );
        }
        match out.status {
            Some(0) => {}
            Some(code) => text.push_str(&format!("\n[exit status {code}]")),
            None => text.push_str("\n[ended by a signal]"),
        }
        Ok(text)
    }

    fn action(
        &self,
        device: &DeviceId,
        action: &DeviceAction,
    ) -> Result<serde_json::Value, EmulatorError> {
        use serde_json::json;
        let done = || Ok(json!({"ok": true}));
        match action {
            DeviceAction::FrontmostApp => {
                let out = self.shell(
                    device,
                    "dumpsys activity activities | grep -E 'ResumedActivity'",
                    Duration::from_secs(10),
                )?;
                let app = apps::resumed_package(&out.stdout_text());
                let pid = match &app {
                    Some(app) => self
                        .shell(
                            device,
                            &format!("pidof {}", quote(app)),
                            Duration::from_secs(10),
                        )
                        .ok()
                        .and_then(|out| apps::first_pid(&out.stdout_text())),
                    None => None,
                };
                Ok(json!({"app": app, "pid": pid}))
            }
            DeviceAction::ListApps => {
                let apps: Vec<serde_json::Value> = self
                    .list_packages(device)?
                    .into_iter()
                    .map(|app| json!({"app": app}))
                    .collect();
                Ok(json!({"apps": apps}))
            }
            DeviceAction::Terminate { app } => self.force_stop(device, app).and_then(|_| done()),
            DeviceAction::ClearData { app } => self.clear_data(device, app).and_then(|_| done()),
            DeviceAction::Uninstall { app } => self.uninstall(device, app).and_then(|_| done()),
            DeviceAction::Panel(panel) => self.panel(device, *panel).and_then(|_| done()),
            DeviceAction::StartRecording { path } => {
                let state = self.start_recording(device, path)?;
                Ok(serde_json::to_value(state).unwrap_or_default())
            }
            DeviceAction::StopRecording => {
                let done = self.recordings.stop(device.as_str())?;
                Ok(serde_json::to_value(done).unwrap_or_default())
            }
            DeviceAction::LogStream { pid } => {
                let serial = self.serial_for(device)?;
                let adb = self.adb()?;
                let mut argv = vec![adb.path().to_string_lossy().into_owned()];
                argv.extend(crate::recording::android_log_stream_args(&serial, *pid));
                Ok(json!({"argv": argv, "title": format!("logcat {serial}")}))
            }
            DeviceAction::Audio(change) => self.change_audio(device, change),
            DeviceAction::Displays => {
                let displays = self.displays(device)?;
                Ok(displays_json(&displays, self.display_id(device)?))
            }
            DeviceAction::SetDisplay(id) => {
                self.set_display(device, *id)?;
                done()
            }
            DeviceAction::Push { .. }
            | DeviceAction::MemoryWarning
            | DeviceAction::SoftwareKeyboard
            | DeviceAction::RepairInput
            | DeviceAction::AccessibilitySettings { .. }
            | DeviceAction::Camera(_)
            | DeviceAction::Pose { .. }
            | DeviceAction::DeviceInfo => Err(action.unsupported(Platform::Android)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_shares_one_result_between_callers() {
        let map: Arc<Mutex<HashMap<String, Arc<Shared<u32>>>>> = Arc::default();
        let runs = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let map = map.clone();
                let runs = runs.clone();
                std::thread::spawn(move || {
                    once(&map, "Pixel_9", || {
                        runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(100));
                        Ok(7)
                    })
                })
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap().unwrap(), 7);
        }
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Once finished, the next call runs again.
        assert_eq!(once(&map, "Pixel_9", || Ok(8)).unwrap(), 8);
        let err = once::<u32>(&map, "x", || Err(EmulatorError::invalid_argument("no")));
        assert_eq!(err.unwrap_err().code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn rotation_values_and_scroll_notches() {
        assert_eq!(user_rotation_value(Orientation::Portrait), 0);
        assert_eq!(user_rotation_value(Orientation::LandscapeLeft), 1);
        assert_eq!(user_rotation_value(Orientation::PortraitUpsideDown), 2);
        assert_eq!(user_rotation_value(Orientation::LandscapeRight), 3);
        assert_eq!(scroll_notches(0.0, 40.0), (0.0, 2.0));
        assert_eq!(scroll_notches(-10.0, -60.0), (-0.5, -3.0));
        assert!(check_unit(0.0, 1.0).is_ok());
        assert!(check_unit(1.01, 0.5).is_err());
        assert!(check_unit(f64::NAN, 0.5).is_err());
    }

    #[test]
    fn audio_and_display_answers() {
        assert_eq!(
            parse_audio_source(" Playback ").unwrap(),
            AudioSource::Playback
        );
        assert_eq!(
            parse_audio_source("mic").unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let audio = AndroidAudio {
            enabled: true,
            muted: false,
            source: AudioSource::Output,
            status: AudioStatus::Unavailable("Android 10".into()),
            output_error: None,
            stats: None,
        };
        assert_eq!(
            audio_json(&audio),
            serde_json::json!({"enabled": true, "muted": false, "source": "output",
                "status": "unavailable", "reason": "Android 10"})
        );
        let displays = [
            AndroidDisplay {
                id: 0,
                size: Some((1080, 2400)),
                dpi: None,
                kind: Some("internal".into()),
                name: None,
            },
            AndroidDisplay {
                id: 2,
                size: None,
                dpi: Some(142),
                kind: None,
                name: Some("Overlay #1".into()),
            },
        ];
        assert_eq!(
            displays_json(&displays, 2),
            serde_json::json!({"displays": [
                {"id": 0, "width": 1080, "height": 2400, "kind": "internal"},
                {"id": 2, "dpi": 142, "name": "Overlay #1"}
            ], "display_id": 2})
        );
    }

    #[test]
    fn selectors_android_owns() {
        let backend = AndroidBackend::new(AndroidConfig {
            env: AndroidEnv {
                home: Some(PathBuf::from("/nonexistent")),
                ..AndroidEnv::default()
            },
            data_dir: None,
        });
        assert!(backend.owns("avd:Pixel_9"));
        assert!(backend.owns("emulator-5554"));
        assert!(backend.owns("192.168.1.20:5555"));
        assert!(!backend.owns("emulator-"));
        assert!(!backend.owns("iPhone 17"));
        assert!(!backend.owns("0A1B2C3D-0000-1111-2222-333344445555"));
        assert_eq!(backend.adb().unwrap_err().code, ErrorCode::SetupMissing);
        let availability = backend.availability();
        assert!(!availability.available);
        assert_eq!(
            availability.problem.unwrap().kind,
            SetupProblemKind::AndroidSdk
        );
    }
}
