//! The platform-neutral hub: sessions per worktree, start leases, cleanup,
//! opening preferences and the census ("Core: devices, sessions,
//! lifecycle" in task.md). [`EmulatorHub`] implements
//! [`EmulatorHubApi`] over any number of [`EmulatorBackend`]s.
//!
//! # State
//!
//! Per device: `Absent → (lease) Booting → Starting → Live{worktrees ≥ 1}`;
//! the last worktree letting go queues a cleanup (stop the stream, shut the
//! device down when SOCode booted it), which runs once no start claim on
//! that device is open. A stream that dies leaves the session
//! `Disconnected` (its frame source says so); a device the census no longer
//! finds running loses its session and worktrees. Per worktree: no device,
//! attaching (a ticket for the user's newest choice, A17), active, or
//! lingering for the tab's 1.5 s close grace (B8).
//!
//! # Threads
//!
//! The state sits behind one mutex that is never held across a backend
//! call. Blocking methods (attach, detach, shutdown, list, prune, quit) run
//! on the caller's thread, which must not be the UI thread. Start claims
//! are counted per device (Orca counts per backend), and a device's cleanup
//! runs on the thread that dropped its last claim or worktree; another
//! claim on that device waits for it. A timer thread runs the close grace
//! and the idle rule unless a test clock is configured, in which case tests
//! call [`EmulatorHub::run_due`]. Events go out on the thread that caused
//! them, after the lock is released.

mod control;
pub mod pause;
pub mod pidfiles;
pub mod prefs;
pub mod screenshot;
#[cfg(test)]
mod tests;

pub use control::{ControlFactory, ControlTracker};
pub use prefs::{OpeningMode, RecentDevice, RecentKind};

use crate::contract::{
    Callbacks, Device, DeviceAction, DeviceId, DeviceKind, EmulatorBackend, FormFactor,
    FrameSource, InputSink, Orientation, Platform, RecordingState, SessionInfo, StopScope,
    StreamKind, Subscription,
};
use crate::error::{EmulatorError, ErrorCode};
use crate::hub_api::{
    AttachOrigin, AttachOutcome, AttachRequest, Attached, DeviceEntry, DeviceList, EmulatorHubApi,
    HubEvent, PlatformSetup, SelectionRequired, SessionState, SessionView, ShutdownMode,
    StopOutcome, StopReason, Target,
};
use prefs::Opening;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Each backend's device list gets this long (A1).
pub const LIST_BUDGET: Duration = Duration::from_secs(15);
/// Each backend's census gets this long; no answer keeps the sessions (A15).
pub const CENSUS_BUDGET: Duration = Duration::from_secs(5);
/// How long a closed tab's device waits for the tab to come back (B8).
pub const TAB_CLOSE_GRACE: Duration = Duration::from_millis(1500);
/// A device only an agent holds, whose tab was never shown, is let go after
/// this long without a tool call.
pub const IDLE_LIMIT: Duration = Duration::from_secs(15 * 60);
/// Quit stops streams and shuts devices down for at most this long (A14).
pub const QUIT_BUDGET: Duration = Duration::from_secs(5);
/// The timer thread looks at least this often.
const TIMER_MAX_WAIT: Duration = Duration::from_secs(60);

/// The time source; tests give their own.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;
/// Whether a worktree folder still exists.
pub type WorktreeCheck = Arc<dyn Fn(&Path) -> bool + Send + Sync>;
type RecentsCallback = dyn Fn(&[RecentDevice]) + Send + Sync;

/// How the app sets the hub up.
#[derive(Clone, Default)]
pub struct HubConfig {
    /// SOCode's data folder: helper pidfiles go to `<data dir>/emulator/`.
    /// `None` keeps no pidfiles.
    pub data_dir: Option<PathBuf>,
    /// Makes the user-control tracker of every device session (C7); the app
    /// passes SOCode's shared `ControlState`. `None` tracks nothing.
    pub control: Option<ControlFactory>,
    /// `None` is the real clock with the hub's timer thread; with a clock
    /// set there is no thread and the caller runs [`EmulatorHub::run_due`].
    pub clock: Option<Clock>,
    /// Whether a worktree still exists (A18); `Path::is_dir` by default.
    pub worktree_exists: Option<WorktreeCheck>,
}

/// The user's settings the hub follows (E1); the app pushes them on change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubSettings {
    /// F3: off answers `emulator_disabled` and stops everything.
    pub enabled: bool,
    pub opening: OpeningMode,
    /// The default device: an id or an AVD name.
    pub default_device: Option<String>,
    /// Newest first (A9).
    pub recent: Vec<RecentDevice>,
}

impl Default for HubSettings {
    fn default() -> Self {
        HubSettings {
            enabled: true,
            opening: OpeningMode::LastUsed,
            default_device: None,
            recent: Vec::new(),
        }
    }
}

struct WorktreeEntry {
    device: DeviceId,
    /// Attached by an agent and its tab not shown since (the idle rule).
    agent_only: bool,
    last_activity: Instant,
}

#[derive(Default)]
struct TabState {
    shown: bool,
    /// The worktree's last emulator tab closed and none came back.
    closed: bool,
    linger_until: Option<Instant>,
}

struct DeviceRecord {
    backend: usize,
    platform: Platform,
    name: String,
    /// From the device list at attach (round 2).
    form_factor: FormFactor,
    /// Simulator, emulator or physical device (round 2: the tab hides input
    /// on a physical iPhone).
    kind: DeviceKind,
    info: SessionInfo,
    frames: Option<FrameSource>,
    orientation: Orientation,
    control: Option<Box<dyn ControlTracker>>,
    /// Changes whenever the session is replaced (census guard).
    generation: u64,
}

impl DeviceRecord {
    fn helper_pid(&self) -> Option<u32> {
        match self.info.stream {
            StreamKind::IosSurface { helper_pid, .. } => Some(helper_pid),
            StreamKind::Scrcpy { .. } | StreamKind::ScreenCapture { .. } => None,
        }
    }
}

#[derive(Clone, Copy)]
struct PendingCleanup {
    backend: usize,
    helper_pid: Option<u32>,
    include_orphaned: bool,
    shutdown: bool,
}

#[derive(Default)]
struct State {
    settings: HubSettings,
    worktrees: HashMap<PathBuf, WorktreeEntry>,
    devices: HashMap<DeviceId, DeviceRecord>,
    /// Open start claims per device (A19).
    claims: HashMap<DeviceId, u32>,
    pending: HashMap<DeviceId, PendingCleanup>,
    /// Devices whose cleanup is running now.
    cleaning: HashSet<DeviceId>,
    /// Devices SOCode booted that have not been shut down since.
    booted: HashSet<DeviceId>,
    /// The newest user attach per worktree (A17).
    tickets: HashMap<PathBuf, u64>,
    next_ticket: u64,
    /// Only the newest explicit user choice is remembered (A9).
    choice_generation: u64,
    /// Attaches in flight per worktree.
    attaching: HashMap<PathBuf, u32>,
    tabs: HashMap<PathBuf, TabState>,
    /// L9: which streams no tab draws.
    streams: pause::StreamWatch,
    generation: u64,
    stopped: bool,
}

/// What a cleanup did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Drained {
    ran: bool,
    shut_down: bool,
}

struct Inner {
    backends: Vec<Arc<dyn EmulatorBackend>>,
    config: HubConfig,
    state: Mutex<State>,
    /// Claims or cleanups changed.
    changed: Condvar,
    /// Wakes the timer thread.
    timer: Condvar,
    events: Callbacks<dyn Fn(&HubEvent) + Send + Sync>,
    recents: Callbacks<RecentsCallback>,
    /// One stream start per device at a time (A25).
    start_locks: Mutex<HashMap<DeviceId, Arc<Mutex<()>>>>,
}

/// The hub. Share it as `Arc<EmulatorHub>` (or `Arc<dyn EmulatorHubApi>`).
pub struct EmulatorHub {
    inner: Arc<Inner>,
}

impl Drop for EmulatorHub {
    fn drop(&mut self) {
        self.inner.lock().stopped = true;
        self.inner.timer.notify_all();
    }
}

/// Keeps a stream live while it exists ([`EmulatorHub::hold_stream`]).
#[must_use = "the stream pauses again when the hold drops"]
pub struct StreamHold {
    inner: Arc<Inner>,
    device: DeviceId,
}

impl Drop for StreamHold {
    fn drop(&mut self) {
        let changes = self.inner.lock().streams.release(&self.device);
        self.inner.apply_pauses(changes);
    }
}

/// What the tools and the tab say when an agent's input meets the user.
fn user_control_error(name: &str, resumes_in: Duration) -> EmulatorError {
    let seconds = resumes_in.as_secs_f64().ceil().max(1.0);
    EmulatorError::new(
        ErrorCode::UserControl,
        format!(
            "The user took control of {name} and is driving it; it comes back to you in {seconds} s if they stop, or sooner if they give it back. Try again then; reading tools work meanwhile."
        ),
    )
}

fn superseded() -> EmulatorError {
    EmulatorError::new(
        ErrorCode::AttachSuperseded,
        "A newer device selection replaced this connection.",
    )
}

fn workspace_changed(worktree: &Path) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::WorkspaceChanged,
        format!(
            "The folder of this emulator ({}) went away while its device was starting.",
            worktree.display()
        ),
    )
}

/// The worktree's folder is gone before the attach starts (a removed
/// worktree): nothing is booted for it.
fn worktree_missing(worktree: &Path) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::WorkspaceChanged,
        format!(
            "The folder of this emulator ({}) no longer exists. Open the emulator from a conversation whose folder exists.",
            worktree.display()
        ),
    )
}

/// A start lease (A19): open claims on a device, released explicitly or
/// when dropped (on an error path), the latter without cleanup.
struct Lease<'a> {
    inner: &'a Inner,
    backend: usize,
    claims: Vec<DeviceId>,
    device: DeviceId,
    done: bool,
}

impl Lease<'_> {
    fn release(mut self, cleanup_if_unused: bool) -> Drained {
        self.finish(cleanup_if_unused)
    }

    fn finish(&mut self, cleanup_if_unused: bool) -> Drained {
        if self.done {
            return Drained::default();
        }
        self.done = true;
        if cleanup_if_unused {
            let mut state = self.inner.lock();
            let shutdown = state.booted.contains(&self.device);
            let record = state.devices.get(&self.device);
            let helper_pid = record.and_then(DeviceRecord::helper_pid);
            let backend = record.map_or(self.backend, |r| r.backend);
            add_pending(
                &mut state,
                &self.device,
                PendingCleanup {
                    backend,
                    helper_pid,
                    include_orphaned: true,
                    shutdown,
                },
            );
        }
        let mut drained = Drained::default();
        for device in std::mem::take(&mut self.claims) {
            if self.inner.unclaim(&device) {
                let d = self.inner.drain(&device);
                drained.ran |= d.ran;
                drained.shut_down |= d.shut_down;
            }
        }
        drained
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.finish(false);
    }
}

/// Queues a cleanup; entries for one device merge by OR.
fn add_pending(state: &mut State, device: &DeviceId, cleanup: PendingCleanup) {
    let merged = match state.pending.get(device) {
        Some(existing) => PendingCleanup {
            backend: cleanup.backend,
            helper_pid: cleanup.helper_pid.or(existing.helper_pid),
            include_orphaned: cleanup.include_orphaned || existing.include_orphaned,
            shutdown: cleanup.shutdown || existing.shutdown,
        },
        None => cleanup,
    };
    state.pending.insert(device.clone(), merged);
}

/// The index of the backend for a device: the first of `platform` that
/// owns it, else the first of `platform` (pure, for tests).
fn backend_index(
    backends: impl Iterator<Item = (Platform, bool)>,
    platform: Platform,
) -> Option<usize> {
    let mut first = None;
    for (index, (p, owns)) in backends.enumerate() {
        if p != platform {
            continue;
        }
        if owns {
            return Some(index);
        }
        first.get_or_insert(index);
    }
    first
}

/// One setup row per platform: iOS has two backends (simulators and
/// physical devices). The platform is set up when one of them is; its
/// problem is the first backend's.
fn merge_setup(rows: Vec<PlatformSetup>) -> Vec<PlatformSetup> {
    let mut merged: Vec<PlatformSetup> = Vec::new();
    for row in rows {
        match merged.iter_mut().find(|m| m.platform == row.platform) {
            None => merged.push(row),
            Some(first) if first.ok => {}
            Some(first) if row.ok => {
                first.ok = true;
                first.problem = None;
                first.list_error = None;
            }
            Some(first) => {
                if first.problem.is_none() {
                    first.problem = row.problem;
                }
                if first.list_error.is_none() {
                    first.list_error = row.list_error;
                }
            }
        }
    }
    merged
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> Instant {
        match &self.config.clock {
            Some(clock) => clock(),
            None => Instant::now(),
        }
    }

    fn emit(&self, events: Vec<HubEvent>) {
        if events.is_empty() {
            return;
        }
        let callbacks = self.events.snapshot();
        for event in &events {
            for callback in &callbacks {
                callback(event);
            }
        }
    }

    /// Tells the backends about L9 pauses (never under the state lock;
    /// `pause_stream` does not block).
    fn apply_pauses(&self, changes: Vec<pause::PauseChange>) {
        for (device, paused) in changes {
            let backend = self.lock().devices.get(&device).map(|r| r.backend);
            if let Some(backend) = backend {
                self.backends[backend].pause_stream(&device, paused);
            }
        }
    }

    fn helpers_dir(&self) -> Option<PathBuf> {
        self.config.data_dir.as_deref().map(pidfiles::helpers_dir)
    }

    fn worktree_exists(&self, worktree: &Path) -> bool {
        match &self.config.worktree_exists {
            Some(exists) => exists(worktree),
            None => worktree.is_dir(),
        }
    }

    /// The backend of `platform` that owns `device` (a physical iPhone's
    /// hardware UDID belongs to the second iOS backend), else the
    /// platform's first.
    fn backend_for(&self, platform: Platform, device: &str) -> Option<usize> {
        backend_index(
            self.backends.iter().map(|b| (b.platform(), b.owns(device))),
            platform,
        )
    }

    fn start_lock(&self, device: &DeviceId) -> Arc<Mutex<()>> {
        self.start_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(device.clone())
            .or_default()
            .clone()
    }

    /// Counts a start claim at once, then waits for the device's running
    /// cleanup (Orca's synchronous claim before its first await).
    fn claim(&self, device: &DeviceId) {
        let mut state = self.lock();
        *state.claims.entry(device.clone()).or_default() += 1;
        while state.cleaning.contains(device) {
            state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Drops one claim; true when none is left.
    fn unclaim(&self, device: &DeviceId) -> bool {
        let mut state = self.lock();
        let left = match state.claims.get_mut(device) {
            Some(count) => {
                *count = count.saturating_sub(1);
                *count
            }
            None => 0,
        };
        if left == 0 {
            state.claims.remove(device);
        }
        self.changed.notify_all();
        left == 0
    }

    /// Runs the device's queued cleanup unless a claim is open or a worktree
    /// uses the device again.
    fn drain(&self, device: &DeviceId) -> Drained {
        let mut state = self.lock();
        while state.cleaning.contains(device) {
            state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        if state.claims.get(device).copied().unwrap_or(0) > 0 {
            return Drained::default();
        }
        let Some(pending) = state.pending.remove(device) else {
            return Drained::default();
        };
        if state
            .worktrees
            .values()
            .any(|entry| &entry.device == device)
        {
            return Drained::default();
        }
        let record = state.devices.remove(device);
        state.cleaning.insert(device.clone());
        drop(state);

        let backend = self.backends[record.as_ref().map_or(pending.backend, |r| r.backend)].clone();
        let helper_pid = record
            .as_ref()
            .and_then(DeviceRecord::helper_pid)
            .or(pending.helper_pid);
        backend.stop_session(
            device,
            StopScope {
                helper_pid,
                include_orphaned: pending.include_orphaned,
            },
        );
        if let Some(dir) = self.helpers_dir() {
            pidfiles::remove(&dir, device.as_str());
        }
        let mut shut_down = false;
        if pending.shutdown {
            match backend.shutdown(device) {
                Ok(()) => shut_down = true,
                Err(error) => eprintln!("emulator: shutting {device} down failed: {error}"),
            }
        }

        let mut state = self.lock();
        state.cleaning.remove(device);
        if shut_down {
            state.booted.remove(device);
        }
        self.changed.notify_all();
        drop(state);
        self.emit(vec![HubEvent::DevicesChanged]);
        Drained {
            ran: true,
            shut_down,
        }
    }

    /// Boots the device if needed and starts (or reuses) its stream, under a
    /// start claim the caller releases (A19, A20, A25).
    fn acquire(
        &self,
        backend: usize,
        device: &DeviceId,
        name: &str,
    ) -> Result<(Lease<'_>, bool), EmulatorError> {
        self.claim(device);
        let mut lease = Lease {
            inner: self,
            backend,
            claims: vec![device.clone()],
            device: device.clone(),
            done: false,
        };
        let backend_ref = self.backends[backend].clone();
        let boot = backend_ref.ensure_booted(device.as_str())?;
        if boot.booted_by_socode {
            self.lock().booted.insert(boot.device.clone());
        }
        if &boot.device != device {
            // An AVD got its serial: claim that too before starting.
            self.claim(&boot.device);
            lease.claims.push(boot.device.clone());
            lease.device = boot.device.clone();
        }
        let device = boot.device;
        let start_lock = self.start_lock(&device);
        let _starting = start_lock.lock().unwrap_or_else(|e| e.into_inner());
        let existing = self.lock().devices.get(&device).map(|r| r.info.clone());
        if let Some(info) = existing {
            if backend_ref.session_alive(&info) {
                return Ok((lease, true));
            }
        }
        let info = match backend_ref.start_session(&device) {
            Ok(info) => info,
            Err(error) => {
                drop(_starting);
                lease.release(true);
                return Err(error);
            }
        };
        let frames = backend_ref.frame_source(&device);
        let helper_pid = match info.stream {
            StreamKind::IosSurface { helper_pid, .. } => Some(helper_pid),
            StreamKind::Scrcpy { .. } | StreamKind::ScreenCapture { .. } => None,
        };
        {
            let mut state = self.lock();
            state.generation += 1;
            let generation = state.generation;
            state.streams.session_started(&device);
            let control = match state.devices.remove(&device) {
                Some(old) => old.control,
                None => self.config.control.as_ref().map(|make| make()),
            };
            state.devices.insert(
                device.clone(),
                DeviceRecord {
                    backend,
                    platform: backend_ref.platform(),
                    name: name.to_string(),
                    form_factor: FormFactor::Unknown,
                    kind: match backend_ref.platform() {
                        Platform::Ios => DeviceKind::Simulator,
                        Platform::Android => DeviceKind::Emulator,
                    },
                    info,
                    frames,
                    orientation: Orientation::Portrait,
                    control,
                    generation,
                },
            );
        }
        if let (Some(dir), Some(pid)) = (self.helpers_dir(), helper_pid) {
            if pid != std::process::id() {
                if let Err(error) =
                    pidfiles::write(&dir, device.as_str(), pid, &prefs::now_rfc3339())
                {
                    eprintln!("emulator: cannot record the helper of {device}: {error}");
                }
            }
        }
        self.emit(vec![HubEvent::DevicesChanged]);
        Ok((lease, false))
    }

    /// Whether the device's session is still streaming (A20).
    fn reusable(&self, device: &DeviceId) -> bool {
        let found = self
            .lock()
            .devices
            .get(device)
            .map(|r| (r.backend, r.info.clone()));
        match found {
            Some((backend, info)) => self.backends[backend].session_alive(&info),
            None => false,
        }
    }

    /// Every backend's devices, listed in parallel under [`LIST_BUDGET`].
    fn list_all(
        &self,
        platform: Option<Platform>,
    ) -> Vec<(usize, Result<Vec<Device>, EmulatorError>)> {
        let deadline = Instant::now() + LIST_BUDGET;
        let receivers: Vec<_> = self
            .backends
            .iter()
            .enumerate()
            .filter(|(_, b)| platform.is_none_or(|p| b.platform() == p))
            .map(|(index, backend)| {
                let backend = backend.clone();
                let (send, receive) = mpsc::sync_channel(1);
                let spawned = std::thread::Builder::new()
                    .name("socode-emulator-list".into())
                    .spawn(move || {
                        let _ = send.send(backend.list_devices());
                    });
                (index, spawned.ok().map(|_| receive))
            })
            .collect();
        receivers
            .into_iter()
            .map(|(index, receive)| {
                let platform = self.backends[index].platform();
                let timeout = || {
                    EmulatorError::new(
                        ErrorCode::Timeout,
                        format!(
                            "Listing {} devices took longer than {} s.",
                            platform.label(),
                            LIST_BUDGET.as_secs()
                        ),
                    )
                };
                let result = match receive {
                    Some(receive) => receive
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap_or_else(|_| Err(timeout())),
                    None => Err(timeout()),
                };
                (index, result)
            })
            .collect()
    }

    fn devices_flat(&self, platform: Option<Platform>) -> Vec<Device> {
        self.list_all(platform)
            .into_iter()
            .filter_map(|(_, result)| result.ok())
            .flatten()
            .collect()
    }

    /// An agent's selector (A22): an id or exact name in the list first,
    /// then each backend's own resolution (UDIDs, substrings, AVD names).
    fn resolve(
        &self,
        selector: &str,
        platform: Option<Platform>,
        devices: &[Device],
    ) -> Result<(DeviceId, usize), EmulatorError> {
        let selector = selector.trim();
        let wanted = |p: Platform| platform.is_none_or(|w| w == p);
        let listed: Vec<&Device> = devices.iter().filter(|d| wanted(d.platform)).collect();
        let index_of = |p: Platform, id: &DeviceId| {
            self.backend_for(p, id.as_str()).ok_or_else(|| {
                EmulatorError::new(
                    ErrorCode::SetupMissing,
                    format!("{} devices are not supported here.", p.label()),
                )
            })
        };
        if let Some(device) = listed.iter().find(|d| d.id.as_str() == selector) {
            return Ok((device.id.clone(), index_of(device.platform, &device.id)?));
        }
        let exact: Vec<&&Device> = listed
            .iter()
            .filter(|d| d.name == selector || prefs::matches_target(d, selector))
            .collect();
        match exact.as_slice() {
            [one] => return Ok((one.id.clone(), index_of(one.platform, &one.id)?)),
            [] => {}
            many => {
                return Err(EmulatorError::new(
                    ErrorCode::DeviceNotFound,
                    format!(
                        "\"{selector}\" names several devices: {}. Pass one of their ids.",
                        many.iter()
                            .map(|d| format!("{} ({})", d.name, d.id))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ))
            }
        }
        let mut found = Vec::new();
        let mut errors = Vec::new();
        for (index, backend) in self.backends.iter().enumerate() {
            if !wanted(backend.platform()) {
                continue;
            }
            match backend.resolve(selector) {
                Ok(id) => found.push((id, index)),
                Err(error) => errors.push(error),
            }
        }
        match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(errors
                .into_iter()
                .find(|e| e.code != ErrorCode::DeviceNotFound || e.message.contains("several"))
                .unwrap_or_else(|| {
                    EmulatorError::new(
                        ErrorCode::DeviceNotFound,
                        format!("No device matches \"{selector}\"; emulator_devices lists them."),
                    )
                })),
            _ => Err(EmulatorError::new(
                ErrorCode::DeviceNotFound,
                format!("\"{selector}\" matches devices on more than one platform; pass platform."),
            )),
        }
    }

    fn view(&self, state: &State, worktree: &Path, now: Instant) -> Option<SessionView> {
        let entry = state.worktrees.get(worktree)?;
        let record = state.devices.get(&entry.device)?;
        let shared_with = state
            .worktrees
            .iter()
            .filter(|(wt, e)| e.device == entry.device && wt.as_path() != worktree)
            .count() as u32;
        let session_state = match &record.frames {
            Some(frames) if frames.is_disconnected() => SessionState::Disconnected,
            Some(frames) if frames.latest().is_none() => SessionState::Starting,
            _ => SessionState::Live,
        };
        Some(SessionView {
            worktree: worktree.to_path_buf(),
            device: entry.device.clone(),
            name: record.name.clone(),
            platform: record.platform,
            state: session_state,
            orientation: record.orientation,
            kind: record.kind,
            screen: record.frames.as_ref().and_then(FrameSource::size),
            booted_by_socode: state.booted.contains(&entry.device),
            shared_with,
            user_control: record.control.as_ref().and_then(|c| c.user_control(now)),
            agent_active: record.control.as_ref().is_some_and(|c| c.agent_active(now)),
            input_blocked: None,
        })
    }

    fn session_changed(&self, worktree: &Path) -> HubEvent {
        let state = self.lock();
        HubEvent::SessionChanged {
            worktree: worktree.to_path_buf(),
            session: self.view(&state, worktree, self.now()),
        }
    }

    /// A16: the worktree moves to `next`; its previous device's stream stops
    /// when nobody else uses it, and a simulator SOCode booted is shut down.
    fn stop_for_switch(&self, worktree: &Path, next: &DeviceId) {
        let mut state = self.lock();
        let Some(entry) = state.worktrees.get(worktree) else {
            return;
        };
        if &entry.device == next {
            return;
        }
        let old = entry.device.clone();
        state.worktrees.remove(worktree);
        if state.worktrees.values().any(|e| e.device == old) {
            return;
        }
        let Some(record) = state.devices.get(&old) else {
            return;
        };
        let cleanup = PendingCleanup {
            backend: record.backend,
            helper_pid: record.helper_pid(),
            include_orphaned: true,
            shutdown: record.platform == Platform::Ios && state.booted.contains(&old),
        };
        add_pending(&mut state, &old, cleanup);
        drop(state);
        self.drain(&old);
    }

    /// Detach (`mode` None), stop with shutdown, or the forced Shut down.
    fn stop_worktree(&self, worktree: &Path, mode: Option<ShutdownMode>) -> StopOutcome {
        let mut state = self.lock();
        let Some(entry) = state.worktrees.get(worktree) else {
            return StopOutcome {
                stopped: false,
                shut_down: false,
                reason: None,
                worktrees: None,
            };
        };
        let device = entry.device.clone();
        let mut released = vec![worktree.to_path_buf()];
        if mode == Some(ShutdownMode::Force) {
            released = state
                .worktrees
                .iter()
                .filter(|(_, e)| e.device == device)
                .map(|(wt, _)| wt.clone())
                .collect();
        }
        for wt in &released {
            state.worktrees.remove(wt);
        }
        let others = state
            .worktrees
            .values()
            .filter(|e| e.device == device)
            .count() as u32;
        let booted_by_socode = state.booted.contains(&device);
        let record = state.devices.get(&device);
        let backend = record.map(|r| r.backend);
        let helper_pid = record.and_then(DeviceRecord::helper_pid);
        let mut outcome = StopOutcome {
            stopped: true,
            shut_down: false,
            reason: None,
            worktrees: None,
        };
        let shutdown = match mode {
            None => booted_by_socode,
            Some(_) => true,
        };
        if others > 0 {
            outcome.reason = Some(StopReason::Shared);
            outcome.worktrees = Some(others);
        } else if let Some(backend) = backend {
            if !shutdown {
                outcome.reason = Some(StopReason::NotBootedBySocode);
            }
            add_pending(
                &mut state,
                &device,
                PendingCleanup {
                    backend,
                    helper_pid,
                    include_orphaned: true,
                    shutdown,
                },
            );
        }
        drop(state);
        let mut events: Vec<HubEvent> = released
            .iter()
            .map(|wt| HubEvent::SessionChanged {
                worktree: wt.clone(),
                session: None,
            })
            .collect();
        if others > 0 {
            // The others' `shared_with` changed.
            let state = self.lock();
            let now = self.now();
            let sharing: Vec<PathBuf> = state
                .worktrees
                .iter()
                .filter(|(_, e)| e.device == device)
                .map(|(wt, _)| wt.clone())
                .collect();
            for wt in sharing {
                events.push(HubEvent::SessionChanged {
                    session: self.view(&state, &wt, now),
                    worktree: wt,
                });
            }
        }
        self.emit(events);
        if others == 0 {
            outcome.shut_down = self.drain(&device).shut_down;
        }
        outcome
    }

    /// Drops sessions of devices that stopped outside SOCode (A15).
    fn prune(&self) {
        let snapshot: Vec<(usize, Vec<(DeviceId, u64)>)> = {
            let state = self.lock();
            let mut by_backend: HashMap<usize, Vec<(DeviceId, u64)>> = HashMap::new();
            for (id, record) in &state.devices {
                by_backend
                    .entry(record.backend)
                    .or_default()
                    .push((id.clone(), record.generation));
            }
            by_backend.into_iter().collect()
        };
        if snapshot.is_empty() {
            return;
        }
        let census: Vec<_> = snapshot
            .into_iter()
            .map(|(index, devices)| {
                let backend = self.backends[index].clone();
                let (send, receive) = mpsc::sync_channel(1);
                let _ = std::thread::Builder::new()
                    .name("socode-emulator-census".into())
                    .spawn(move || {
                        let _ = send.send(backend.running_device_ids());
                    });
                (index, devices, receive)
            })
            .collect();
        let deadline = Instant::now() + CENSUS_BUDGET;
        let mut gone = Vec::new();
        for (index, devices, receive) in census {
            let running = receive
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .ok()
                .flatten();
            let Some(running) = running else {
                // No answer: keep every record.
                continue;
            };
            for (device, generation) in devices {
                if !running.contains(&device) {
                    gone.push((index, device, generation));
                }
            }
        }
        if gone.is_empty() {
            return;
        }
        let mut stopped = Vec::new();
        let mut released = Vec::new();
        {
            let mut state = self.lock();
            for (index, device, generation) in gone {
                let current = state.devices.get(&device).map(|r| r.generation);
                let claimed = state.claims.get(&device).copied().unwrap_or(0) > 0;
                // A record replaced during the census, or a device starting
                // again, is kept.
                if current != Some(generation) || claimed {
                    continue;
                }
                let record = state.devices.remove(&device);
                state.booted.remove(&device);
                let worktrees: Vec<PathBuf> = state
                    .worktrees
                    .iter()
                    .filter(|(_, e)| e.device == device)
                    .map(|(wt, _)| wt.clone())
                    .collect();
                for wt in &worktrees {
                    state.worktrees.remove(wt);
                }
                released.extend(worktrees);
                stopped.push((index, device, record.and_then(|r| r.helper_pid())));
            }
        }
        for (index, device, helper_pid) in &stopped {
            self.backends[*index].stop_session(
                device,
                StopScope {
                    helper_pid: *helper_pid,
                    include_orphaned: true,
                },
            );
            if let Some(dir) = self.helpers_dir() {
                pidfiles::remove(&dir, device.as_str());
            }
        }
        let mut events: Vec<HubEvent> = released
            .into_iter()
            .map(|worktree| HubEvent::SessionChanged {
                worktree,
                session: None,
            })
            .collect();
        if !stopped.is_empty() {
            events.push(HubEvent::DevicesChanged);
        }
        self.emit(events);
    }

    fn quit(&self) {
        let (records, booted, worktrees) = {
            let mut state = self.lock();
            let records: Vec<(DeviceId, DeviceRecord)> = state.devices.drain().collect();
            let booted: HashSet<DeviceId> = state.booted.clone();
            let worktrees: Vec<PathBuf> = state.worktrees.drain().map(|(wt, _)| wt).collect();
            state.pending.clear();
            state.tabs.clear();
            (records, booted, worktrees)
        };
        self.emit(
            worktrees
                .into_iter()
                .map(|worktree| HubEvent::SessionChanged {
                    worktree,
                    session: None,
                })
                .collect(),
        );
        type QuitJob = (Arc<dyn EmulatorBackend>, DeviceId, Option<u32>, bool);
        let mut jobs: Vec<QuitJob> = Vec::new();
        let mut seen = HashSet::new();
        for (device, record) in &records {
            seen.insert(device.clone());
            jobs.push((
                self.backends[record.backend].clone(),
                device.clone(),
                record.helper_pid(),
                booted.contains(device),
            ));
        }
        // Devices SOCode booted and kept running without a session (an
        // Android device left on after a switch).
        for device in booted.iter().filter(|d| !seen.contains(*d)) {
            let platform_backend = self
                .backends
                .iter()
                .find(|b| b.owns(device.as_str()))
                .cloned();
            if let Some(backend) = platform_backend {
                jobs.push((backend, device.clone(), None, true));
            }
        }
        let (send, receive) = mpsc::channel::<(DeviceId, bool)>();
        let count = jobs.len();
        for (backend, device, helper_pid, shutdown) in jobs {
            let send = send.clone();
            let has_session = seen.contains(&device);
            let _ = std::thread::Builder::new()
                .name("socode-emulator-quit".into())
                .spawn(move || {
                    if has_session {
                        backend.stop_session(
                            &device,
                            StopScope {
                                helper_pid,
                                include_orphaned: true,
                            },
                        );
                    }
                    let shut = shutdown && backend.shutdown(&device).is_ok();
                    let _ = send.send((device, shut));
                });
        }
        drop(send);
        let deadline = Instant::now() + QUIT_BUDGET;
        let mut shut_down = Vec::new();
        for _ in 0..count {
            match receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok((device, true)) => shut_down.push(device),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        {
            let mut state = self.lock();
            for device in &shut_down {
                state.booted.remove(device);
            }
        }
        if let Some(dir) = self.helpers_dir() {
            for (device, _) in &records {
                pidfiles::remove(&dir, device.as_str());
            }
        }
        self.emit(vec![HubEvent::DevicesChanged]);
    }

    /// The earliest close grace or idle deadline.
    fn next_due(&self, state: &State) -> Option<Instant> {
        let lingers = state.tabs.values().filter_map(|t| t.linger_until);
        let idles = state
            .worktrees
            .values()
            .filter(|e| e.agent_only)
            .map(|e| e.last_activity + IDLE_LIMIT);
        lingers.chain(idles).min()
    }

    fn run_due(&self) {
        let now = self.now();
        let mut due = Vec::new();
        {
            let mut state = self.lock();
            let attaching: HashSet<PathBuf> = state.attaching.keys().cloned().collect();
            let mut lingered = Vec::new();
            for (worktree, tab) in state.tabs.iter_mut() {
                if tab.linger_until.is_some_and(|until| until <= now) {
                    tab.linger_until = None;
                    // An attach in flight lets go when it finishes (B13).
                    if !attaching.contains(worktree) {
                        lingered.push(worktree.clone());
                    }
                }
            }
            for worktree in lingered {
                if state.worktrees.contains_key(&worktree) {
                    due.push(worktree);
                }
            }
            for (worktree, entry) in &state.worktrees {
                let shown = state.tabs.get(worktree).is_some_and(|t| t.shown);
                if entry.agent_only
                    && !shown
                    && now.saturating_duration_since(entry.last_activity) >= IDLE_LIMIT
                    && !due.contains(worktree)
                {
                    due.push(worktree.clone());
                }
            }
        }
        for worktree in due {
            self.stop_worktree(&worktree, None);
        }
    }
}

impl EmulatorHub {
    /// A hub over `backends` (at most one per platform is used for a
    /// platform's own lookups; all are listed).
    pub fn new(backends: Vec<Arc<dyn EmulatorBackend>>, config: HubConfig) -> Self {
        let real_clock = config.clock.is_none();
        let inner = Arc::new(Inner {
            backends,
            config,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            timer: Condvar::new(),
            events: Callbacks::default(),
            recents: Callbacks::default(),
            start_locks: Mutex::new(HashMap::new()),
        });
        if real_clock {
            let weak = Arc::downgrade(&inner);
            let _ = std::thread::Builder::new()
                .name("socode-emulator-timer".into())
                .spawn(move || loop {
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    inner.run_due();
                    let state = inner.lock();
                    if state.stopped {
                        return;
                    }
                    let wait = inner
                        .next_due(&state)
                        .map(|due| due.saturating_duration_since(Instant::now()))
                        .unwrap_or(TIMER_MAX_WAIT)
                        .clamp(Duration::from_millis(10), TIMER_MAX_WAIT);
                    let _ = inner.timer.wait_timeout(state, wait);
                });
        }
        EmulatorHub { inner }
    }

    /// The backends, in the order given.
    pub fn backends(&self) -> &[Arc<dyn EmulatorBackend>] {
        &self.inner.backends
    }

    /// The settings in force.
    pub fn settings(&self) -> HubSettings {
        self.inner.lock().settings.clone()
    }

    /// Applies the user's settings. Turning the feature off stops every
    /// stream and shuts down the devices SOCode booted, on a thread of its
    /// own (F3).
    pub fn set_settings(&self, settings: HubSettings) {
        let turned_off = {
            let mut state = self.inner.lock();
            let was = state.settings.enabled;
            state.settings = settings;
            was && !state.settings.enabled
        };
        if turned_off {
            let inner = self.inner.clone();
            let _ = std::thread::Builder::new()
                .name("socode-emulator-off".into())
                .spawn(move || inner.quit());
        }
    }

    pub fn enabled(&self) -> bool {
        self.inner.lock().settings.enabled
    }

    /// Calls `callback` with the new list whenever a user's choice changes
    /// the recent devices (A9), so the app can save it.
    pub fn on_recents_changed(
        &self,
        callback: impl Fn(&[RecentDevice]) + Send + Sync + 'static,
    ) -> Subscription {
        self.inner.recents.add(Arc::new(callback))
    }

    /// Blocking. Stops iOS helpers a crashed run of the app left behind
    /// (A8); call once at startup, off the UI thread.
    pub fn sweep_leftover_helpers(&self) -> Vec<u32> {
        match self.inner.helpers_dir() {
            Some(dir) => pidfiles::sweep(&dir, &pidfiles::System),
            None => Vec::new(),
        }
    }

    /// Blocking. Runs the tab close grace and the idle rule that are due.
    /// The timer thread calls it; with a test clock, tests do.
    pub fn run_due(&self) {
        self.inner.run_due();
    }

    /// Worktrees using `device` now.
    pub fn worktrees_of(&self, device: &DeviceId) -> Vec<PathBuf> {
        let state = self.inner.lock();
        let mut list: Vec<PathBuf> = state
            .worktrees
            .iter()
            .filter(|(_, e)| &e.device == device)
            .map(|(wt, _)| wt.clone())
            .collect();
        list.sort();
        list
    }

    /// L9: the tab of `worktree` draws `device` now, or nothing (`None`:
    /// parked, switched away or closed). A device no tab draws pauses its
    /// stream; it resumes as soon as one draws it again.
    pub fn stream_viewed(&self, worktree: &Path, device: Option<&DeviceId>) {
        let changes = self.inner.lock().streams.set_viewer(worktree, device);
        self.inner.apply_pauses(changes);
    }

    /// L9: keeps `device`'s stream live (resumed if paused) until the
    /// guard drops. An agent's screenshot holds it, then waits for a frame
    /// newer than the one it saw (Android skips frames while paused).
    pub fn hold_stream(&self, device: &DeviceId) -> StreamHold {
        let changes = self.inner.lock().streams.hold(device);
        self.inner.apply_pauses(changes);
        StreamHold {
            inner: self.inner.clone(),
            device: device.clone(),
        }
    }

    /// L9: whether `device`'s stream is paused now.
    pub fn stream_paused(&self, device: &DeviceId) -> bool {
        self.inner.lock().streams.is_paused(device)
    }

    /// Phone or tablet of an attached device, as its backend listed it
    /// (`Unknown` when it could not tell or the device is not attached).
    pub fn form_factor(&self, device: &DeviceId) -> FormFactor {
        self.inner
            .lock()
            .devices
            .get(device)
            .map_or(FormFactor::Unknown, |r| r.form_factor)
    }

    /// Whether SOCode booted `device` and has not shut it down.
    pub fn booted_by_socode(&self, device: &DeviceId) -> bool {
        self.inner.lock().booted.contains(device)
    }

    fn attach_inner(
        &self,
        request: &AttachRequest,
        ticket: Option<u64>,
        choice: Option<u64>,
    ) -> Result<AttachOutcome, EmulatorError> {
        let inner = &*self.inner;
        let worktree = request.worktree.as_path();
        let check = || -> Result<(), EmulatorError> {
            let state = inner.lock();
            if !state.settings.enabled {
                return Err(EmulatorError::disabled());
            }
            match ticket {
                Some(ticket) if state.tickets.get(worktree) != Some(&ticket) => Err(superseded()),
                _ => Ok(()),
            }
        };
        // A device started for a folder that is gone would be shut down
        // again right after its boot (A18): refuse before booting anything.
        if !inner.worktree_exists(worktree) {
            return Err(worktree_missing(worktree));
        }
        let current = inner
            .lock()
            .worktrees
            .get(worktree)
            .map(|e| e.device.clone());

        // A reopened tab or a repeated attach keeps the live device (A20),
        // unless the request asks for the other platform.
        if request.device.is_none() {
            if let Some(device) = &current {
                let platform_fits = request.platform.is_none_or(|wanted| {
                    inner
                        .lock()
                        .devices
                        .get(device)
                        .is_none_or(|record| record.platform == wanted)
                });
                if platform_fits && inner.reusable(device) {
                    check()?;
                    return Ok(AttachOutcome::Attached(
                        self.register_reuse(request, device),
                    ));
                }
            }
        }

        let devices = inner.devices_flat(request.platform);
        check()?;
        let settings = inner.lock().settings.clone();
        let mut selected: Option<Device> = None;
        let (target, backend) = match request.origin {
            AttachOrigin::User => {
                let wanted = match &request.device {
                    Some(device) => device.clone(),
                    None => match prefs::resolve_opening(
                        settings.opening,
                        settings.default_device.as_deref(),
                        &settings.recent,
                        &devices,
                        current.as_ref(),
                    ) {
                        Opening::Device(id) => id.0,
                        Opening::Required(reason) => {
                            return Ok(AttachOutcome::SelectionRequired { reason })
                        }
                    },
                };
                let Some(device) = devices.iter().find(|d| prefs::matches_target(d, &wanted))
                else {
                    return Ok(AttachOutcome::SelectionRequired {
                        reason: SelectionRequired::Missing,
                    });
                };
                if !device.is_available() {
                    return Ok(AttachOutcome::SelectionRequired {
                        reason: SelectionRequired::Unavailable,
                    });
                }
                selected = Some(device.clone());
                let backend = inner
                    .backend_for(device.platform, device.id.as_str())
                    .ok_or_else(|| {
                        EmulatorError::new(ErrorCode::SetupMissing, "No backend for this device.")
                    })?;
                (device.id.clone(), backend)
            }
            AttachOrigin::Agent => {
                let (id, backend) = match &request.device {
                    Some(selector) => inner.resolve(selector, request.platform, &devices)?,
                    None => {
                        let configured = (settings.opening == OpeningMode::Specific)
                            .then_some(settings.default_device.as_deref())
                            .flatten();
                        let id = prefs::default_attach_device(
                            &devices,
                            current.as_ref(),
                            configured,
                            request.platform,
                        )?;
                        let platform = devices
                            .iter()
                            .find(|d| d.id == id)
                            .map(|d| d.platform)
                            .ok_or_else(|| {
                                EmulatorError::new(ErrorCode::DeviceNotFound, "Device vanished.")
                            })?;
                        let backend =
                            inner.backend_for(platform, id.as_str()).ok_or_else(|| {
                                EmulatorError::new(
                                    ErrorCode::SetupMissing,
                                    "No backend for this device.",
                                )
                            })?;
                        (id, backend)
                    }
                };
                if let Some(device) = devices.iter().find(|d| d.id == id) {
                    if !device.is_available() {
                        return Err(EmulatorError::new(
                            ErrorCode::DeviceUnavailable,
                            device
                                .unavailable_reason
                                .clone()
                                .unwrap_or_else(|| format!("{} is unavailable.", device.name)),
                        ));
                    }
                    selected = Some(device.clone());
                }
                (id, backend)
            }
        };
        let name = selected
            .as_ref()
            .map_or_else(|| target.0.clone(), |d| d.name.clone());

        if current.as_ref() == Some(&target) && inner.reusable(&target) {
            check()?;
            self.remember(choice, selected.as_ref());
            return Ok(AttachOutcome::Attached(
                self.register_reuse(request, &target),
            ));
        }
        inner.stop_for_switch(worktree, &target);
        check()?;

        let (lease, reused) = inner.acquire(backend, &target, &name)?;
        if let Err(error) = check() {
            lease.release(true);
            return Err(error);
        }
        if !inner.worktree_exists(worktree) {
            lease.release(true);
            return Err(workspace_changed(worktree));
        }
        let device = lease.device.clone();
        let now = inner.now();
        {
            let mut state = inner.lock();
            let shown = state.tabs.get(worktree).is_some_and(|t| t.shown);
            state.worktrees.insert(
                worktree.to_path_buf(),
                WorktreeEntry {
                    device: device.clone(),
                    agent_only: request.origin == AttachOrigin::Agent && !shown,
                    last_activity: now,
                },
            );
            if let Some(record) = state.devices.get_mut(&device) {
                if !name.is_empty() {
                    record.name = name.clone();
                }
                if let Some(selected) = &selected {
                    record.form_factor = selected.form_factor;
                    record.kind = selected.kind;
                }
            }
        }
        lease.release(false);
        check()?;
        self.remember(choice, selected.as_ref());
        let booted_by_socode = inner.lock().booted.contains(&device);
        let platform = inner.backends[backend].platform();
        let mut events = vec![inner.session_changed(worktree), HubEvent::DevicesChanged];
        if request.origin == AttachOrigin::Agent {
            events.push(HubEvent::OpenTab {
                worktree: worktree.to_path_buf(),
                device: device.clone(),
                session: request.session,
                show: request.show,
            });
        }
        inner.emit(events);
        Ok(AttachOutcome::Attached(Attached {
            device,
            name,
            platform,
            booted_by_socode,
            reused,
        }))
    }

    /// The worktree keeps its live device.
    fn register_reuse(&self, request: &AttachRequest, device: &DeviceId) -> Attached {
        let inner = &*self.inner;
        let now = inner.now();
        let (name, platform, booted_by_socode) = {
            let mut state = inner.lock();
            if let Some(entry) = state.worktrees.get_mut(&request.worktree) {
                entry.last_activity = now;
            }
            let booted = state.booted.contains(device);
            let record = state.devices.get(device);
            (
                record.map_or_else(|| device.0.clone(), |r| r.name.clone()),
                record.map_or(Platform::Ios, |r| r.platform),
                booted,
            )
        };
        let mut events = vec![inner.session_changed(&request.worktree)];
        if request.origin == AttachOrigin::Agent {
            events.push(HubEvent::OpenTab {
                worktree: request.worktree.clone(),
                device: device.clone(),
                session: request.session,
                show: request.show,
            });
        }
        inner.emit(events);
        Attached {
            device: device.clone(),
            name,
            platform,
            booted_by_socode,
            reused: true,
        }
    }

    /// Saves an explicit user choice when it is still the newest (A9).
    fn remember(&self, choice: Option<u64>, device: Option<&Device>) {
        let (Some(choice), Some(device)) = (choice, device) else {
            return;
        };
        let list = {
            let mut state = self.inner.lock();
            if state.choice_generation != choice {
                return;
            }
            let list = prefs::remember(device, &state.settings.recent, &prefs::now_rfc3339());
            if list == state.settings.recent {
                return;
            }
            state.settings.recent = list.clone();
            list
        };
        for callback in self.inner.recents.snapshot() {
            callback(&list);
        }
    }
}

impl EmulatorHubApi for EmulatorHub {
    fn list_devices(
        &self,
        worktree: &Path,
        platform: Option<Platform>,
    ) -> Result<DeviceList, EmulatorError> {
        if !self.enabled() {
            return Err(EmulatorError::disabled());
        }
        let inner = &*self.inner;
        inner.prune();
        // A platform whose setup is missing says what is missing; asked
        // before taking the lock, which is never held across a backend call.
        let listed: Vec<_> = inner
            .list_all(platform)
            .into_iter()
            .map(|(index, result)| {
                let problem = match &result {
                    Err(error) if error.code == ErrorCode::SetupMissing => {
                        inner.backends[index].availability().problem
                    }
                    _ => None,
                };
                (index, result, problem)
            })
            .collect();
        let state = inner.lock();
        let here = state.worktrees.get(worktree).map(|e| e.device.clone());
        let mut devices = Vec::new();
        let mut setup = Vec::new();
        for (index, result, problem) in listed {
            let backend = &inner.backends[index];
            let platform = backend.platform();
            match result {
                Ok(list) => {
                    setup.push(PlatformSetup {
                        platform,
                        ok: true,
                        problem: None,
                        list_error: None,
                    });
                    for device in list {
                        let attached_here = here.as_ref() == Some(&device.id);
                        let attached_elsewhere = state
                            .worktrees
                            .iter()
                            .filter(|(wt, e)| e.device == device.id && wt.as_path() != worktree)
                            .count() as u32;
                        devices.push(DeviceEntry {
                            device,
                            attached_here,
                            attached_elsewhere,
                        });
                    }
                }
                Err(error) if error.code == ErrorCode::SetupMissing => {
                    setup.push(PlatformSetup {
                        platform,
                        ok: false,
                        problem,
                        list_error: Some(error),
                    });
                }
                Err(error) => setup.push(PlatformSetup {
                    platform,
                    ok: false,
                    problem: None,
                    list_error: Some(error),
                }),
            }
        }
        Ok(DeviceList {
            devices,
            setup: merge_setup(setup),
        })
    }

    fn attach(&self, request: AttachRequest) -> Result<AttachOutcome, EmulatorError> {
        let inner = &*self.inner;
        let worktree = request.worktree.clone();
        let (ticket, choice) = {
            let mut state = inner.lock();
            if !state.settings.enabled {
                return Err(EmulatorError::disabled());
            }
            let ticket = (request.origin == AttachOrigin::User).then(|| {
                state.next_ticket += 1;
                let ticket = state.next_ticket;
                state.tickets.insert(worktree.clone(), ticket);
                ticket
            });
            let choice =
                (request.origin == AttachOrigin::User && request.device.is_some()).then(|| {
                    state.choice_generation += 1;
                    state.choice_generation
                });
            *state.attaching.entry(worktree.clone()).or_default() += 1;
            let tab = state.tabs.entry(worktree.clone()).or_default();
            tab.closed = false;
            tab.linger_until = None;
            (ticket, choice)
        };
        inner.emit(vec![HubEvent::AttachStarted {
            worktree: worktree.clone(),
            device: request.device.as_deref().map(DeviceId::new),
        }]);
        let result = self.attach_inner(&request, ticket, choice);
        let closed_meanwhile = {
            let mut state = inner.lock();
            if let Some(count) = state.attaching.get_mut(&worktree) {
                *count -= 1;
                if *count == 0 {
                    state.attaching.remove(&worktree);
                }
            }
            if let Some(ticket) = ticket {
                if state.tickets.get(&worktree) == Some(&ticket) {
                    state.tickets.remove(&worktree);
                }
            }
            // The tab closed while the attach ran and its grace is over.
            state
                .tabs
                .get(&worktree)
                .is_some_and(|t| t.closed && t.linger_until.is_none())
                && !state.attaching.contains_key(&worktree)
        };
        match &result {
            Err(error) => inner.emit(vec![HubEvent::AttachFailed {
                worktree: worktree.clone(),
                error: error.clone(),
            }]),
            Ok(AttachOutcome::Attached(_)) if closed_meanwhile => {
                // B13: the pane is gone; let the device go at once.
                inner.stop_worktree(&worktree, None);
            }
            Ok(_) => {}
        }
        result
    }

    fn detach(&self, worktree: &Path) -> Result<StopOutcome, EmulatorError> {
        Ok(self.inner.stop_worktree(worktree, None))
    }

    fn shutdown(&self, worktree: &Path, mode: ShutdownMode) -> Result<StopOutcome, EmulatorError> {
        Ok(self.inner.stop_worktree(worktree, Some(mode)))
    }

    fn session_for(&self, worktree: &Path) -> Option<SessionView> {
        let state = self.inner.lock();
        self.inner.view(&state, worktree, self.inner.now())
    }

    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        self.inner
            .lock()
            .devices
            .get(device)
            .and_then(|r| r.frames.clone())
    }

    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        let backend = self.inner.lock().devices.get(device).map(|r| r.backend)?;
        self.inner.backends[backend].input_sink(device)
    }

    fn input_blocked(&self, device: &DeviceId) -> Option<String> {
        let backend = self.inner.lock().devices.get(device).map(|r| r.backend)?;
        self.inner.backends[backend].input_blocked(device)
    }

    fn keep_stream_live(&self, device: &DeviceId) -> Option<Box<dyn Send>> {
        Some(Box::new(self.hold_stream(device)))
    }

    fn is_stream_paused(&self, device: &DeviceId) -> bool {
        self.stream_paused(device)
    }

    fn recording(&self, device: &DeviceId) -> Option<RecordingState> {
        let backend = self.inner.lock().devices.get(device).map(|r| r.backend)?;
        self.inner.backends[backend].recording(device)
    }

    fn screen_note(&self, device: &DeviceId) -> Option<String> {
        let backend = self.inner.lock().devices.get(device).map(|r| r.backend)?;
        self.inner.backends[backend].screen_note(device)
    }

    fn device_action(
        &self,
        device: &DeviceId,
        action: &DeviceAction,
    ) -> Result<serde_json::Value, EmulatorError> {
        if !self.enabled() {
            return Err(EmulatorError::disabled());
        }
        let backend = self
            .inner
            .lock()
            .devices
            .get(device)
            .map(|r| r.backend)
            .ok_or_else(EmulatorError::no_active)?;
        self.inner.backends[backend].action(device, action)
    }

    fn subscribe(&self, callback: Box<dyn Fn(&HubEvent) + Send + Sync>) -> Subscription {
        self.inner.events.add(Arc::from(callback))
    }

    fn target(
        &self,
        worktree: &Path,
        device: Option<&str>,
        input: bool,
    ) -> Result<Target, EmulatorError> {
        let inner = &*self.inner;
        if !self.enabled() {
            return Err(EmulatorError::disabled());
        }
        let now = inner.now();
        let mut state = inner.lock();
        let active = state
            .worktrees
            .get(worktree)
            .map(|e| e.device.clone())
            .ok_or_else(EmulatorError::no_active)?;
        let record = state
            .devices
            .get_mut(&active)
            .ok_or_else(EmulatorError::no_active)?;
        if let Some(wanted) = device.map(str::trim) {
            if wanted != active.as_str() && wanted != record.name {
                return Err(EmulatorError::new(
                    ErrorCode::NotAttached,
                    format!(
                        "\"{wanted}\" is not this worktree's device; its active device is {} ({active}). Call emulator_attach to switch.",
                        record.name
                    ),
                ));
            }
        }
        let mut control_changed = false;
        if input {
            if let Some(control) = record.control.as_mut() {
                if let Some(left) = control.user_control(now) {
                    return Err(user_control_error(&record.name, left));
                }
                control_changed = !control.agent_active(now);
                control.agent_used(now);
            }
        }
        let target = Target {
            device: active.clone(),
            platform: record.platform,
            backend: inner.backends[record.backend].clone(),
            frames: record.frames.clone(),
        };
        if let Some(entry) = state.worktrees.get_mut(worktree) {
            entry.last_activity = now;
        }
        drop(state);
        if control_changed {
            inner.emit(vec![HubEvent::ControlChanged { device: active }]);
        }
        Ok(target)
    }

    fn user_input(&self, device: &DeviceId) {
        let inner = &*self.inner;
        let now = inner.now();
        let changed = {
            let mut state = inner.lock();
            let Some(control) = state
                .devices
                .get_mut(device)
                .and_then(|r| r.control.as_mut())
            else {
                return;
            };
            let before = control.user_control(now).is_some();
            control.user_input(now);
            before != control.user_control(now).is_some()
        };
        if changed {
            inner.emit(vec![HubEvent::ControlChanged {
                device: device.clone(),
            }]);
        }
    }

    fn give_back_control(&self, device: &DeviceId) {
        let inner = &*self.inner;
        let now = inner.now();
        let changed = {
            let mut state = inner.lock();
            let Some(control) = state
                .devices
                .get_mut(device)
                .and_then(|r| r.control.as_mut())
            else {
                return;
            };
            let before = control.user_control(now).is_some();
            control.give_back();
            before
        };
        if changed {
            inner.emit(vec![HubEvent::ControlChanged {
                device: device.clone(),
            }]);
        }
    }

    fn tab_shown(&self, worktree: &Path) {
        let inner = &self.inner;
        {
            let mut state = inner.lock();
            let tab = state.tabs.entry(worktree.to_path_buf()).or_default();
            tab.shown = true;
            tab.closed = false;
            tab.linger_until = None;
            if let Some(entry) = state.worktrees.get_mut(worktree) {
                entry.agent_only = false;
            }
        }
        // A shown tab turns "Disconnected" without polling (A15).
        if inner.config.clock.is_none() {
            let inner = inner.clone();
            let _ = std::thread::Builder::new()
                .name("socode-emulator-prune".into())
                .spawn(move || inner.prune());
        }
    }

    fn tab_closed(&self, worktree: &Path) {
        let inner = &*self.inner;
        let now = inner.now();
        {
            let mut state = inner.lock();
            let tab = state.tabs.entry(worktree.to_path_buf()).or_default();
            tab.shown = false;
            tab.closed = true;
            tab.linger_until = Some(now + TAB_CLOSE_GRACE);
        }
        inner.timer.notify_all();
    }

    fn quit(&self) {
        self.inner.quit();
    }

    fn prune(&self) {
        self.inner.prune();
    }

    fn note_orientation(&self, device: &DeviceId, orientation: Orientation) {
        let inner = &*self.inner;
        let worktrees = {
            let mut state = inner.lock();
            let Some(record) = state.devices.get_mut(device) else {
                return;
            };
            record.orientation = orientation;
            state
                .worktrees
                .iter()
                .filter(|(_, e)| &e.device == device)
                .map(|(wt, _)| wt.clone())
                .collect::<Vec<_>>()
        };
        let events = worktrees
            .iter()
            .map(|wt| inner.session_changed(wt))
            .collect();
        inner.emit(events);
    }
}
