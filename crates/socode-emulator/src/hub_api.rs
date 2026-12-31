//! The hub's public API: what the emulator tab (P5) and the agent job runner
//! (P2's `shell/emulator_agent.rs`) call. P2's `hub::EmulatorHub` implements
//! [`EmulatorHubApi`]; until then the tab can build against the fake backend
//! in [`fake`] (feature `fake`).
//!
//! Threading: methods marked "blocking" call backends (simctl, adb, the
//! helper) and must run on a background executor; the others only read the
//! hub's state and are cheap on the main thread. Only the hub cleans up:
//! tabs, tools and quit send intents (detach, shutdown, tab closed, quit) and
//! never call a backend's lifecycle methods themselves.
//!
//! Worktree keys are absolute, canonicalized paths: the session's
//! `worktree_cwd`, else its `cwd` (task.md, D1-D15).

use crate::contract::{
    Device, DeviceAction, DeviceId, DeviceKind, EmulatorBackend, FrameSource, InputSink,
    Orientation, Platform, RecordingState, SetupProblem, Subscription,
};
use crate::error::EmulatorError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// Who asked for an attach; decides the opening preference (A10) against the
/// default device order (A11) and whether the choice is remembered (A9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachOrigin {
    /// The tab's Connect button or device picker.
    User,
    /// An agent's `emulator_attach`.
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachRequest {
    pub worktree: PathBuf,
    /// A selector: id, UDID, serial, exact name, name substring or AVD name.
    pub device: Option<String>,
    /// Filters every rule of the default order (A11).
    pub platform: Option<Platform>,
    pub origin: AttachOrigin,
    /// Agents: the chat whose agent asks, which gets the emulator tab.
    pub session: Option<i64>,
    /// Agents: bring the emulator tab forward instead of opening it in the
    /// background (A23).
    pub show: bool,
}

/// Why the tab must ask the user to pick a device (A10, A24). Never returned
/// to agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionRequired {
    /// Nothing remembered and no default device.
    FirstUse,
    /// The opening mode is "ask every time".
    Ask,
    /// The remembered or configured device no longer exists.
    Missing,
    /// It exists but is unavailable.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    pub device: DeviceId,
    pub name: String,
    pub platform: Platform,
    pub booted_by_socode: bool,
    /// An existing live stream was reused (A20).
    pub reused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AttachOutcome {
    Attached(Attached),
    SelectionRequired { reason: SelectionRequired },
}

/// One row of the device list, from the asking worktree's point of view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEntry {
    pub device: Device,
    /// It is the asking worktree's active device.
    pub attached_here: bool,
    /// How many other worktrees have it as their active device.
    pub attached_elsewhere: u32,
}

/// One platform's setup state (A12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformSetup {
    pub platform: Platform,
    pub ok: bool,
    pub problem: Option<SetupProblem>,
    /// The backend's list failed or timed out (15 s budget); its devices are
    /// missing from the list.
    pub list_error: Option<EmulatorError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceList {
    pub devices: Vec<DeviceEntry>,
    pub setup: Vec<PlatformSetup>,
}

/// A session's stream state as the tab and `emulator_status` show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// Booting or starting the stream.
    Starting,
    Live,
    /// The helper or stream died, or the device stopped outside SOCode.
    Disconnected,
}

/// A worktree's session, as the tab and `emulator_status` see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub worktree: PathBuf,
    pub device: DeviceId,
    pub name: String,
    pub platform: Platform,
    pub state: SessionState,
    pub orientation: Orientation,
    /// Simulator, emulator or physical device (added in round 2).
    pub kind: DeviceKind,
    /// The live frame's size in pixels, once known.
    pub screen: Option<(u32, u32)>,
    pub booted_by_socode: bool,
    /// Other worktrees with the same active device.
    pub shared_with: u32,
    /// The user holds control (C7): agent input resumes after this.
    pub user_control: Option<Duration>,
    /// An agent drove the device recently (its badge and label show).
    pub agent_active: bool,
    /// F1: why input cannot reach the device now.
    pub input_blocked: Option<String>,
}

/// What `detach` and `shutdown` did (A5, A6; `emulator_stop`'s answer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopOutcome {
    /// The worktree no longer has the device.
    pub stopped: bool,
    pub shut_down: bool,
    pub reason: Option<StopReason>,
    /// Worktrees still using the device when `reason` is `Shared`.
    pub worktrees: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Another worktree still uses the device.
    Shared,
    /// The user booted it; SOCode leaves it running.
    NotBootedBySocode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShutdownMode {
    /// `emulator_stop {shutdown: true}`: power off only when no other
    /// worktree uses the device; otherwise detach and report `Shared`.
    IfUnused,
    /// The toolbar's Shut down button: stop, shut down, clear every worktree.
    Force,
}

/// What an agent tool runs against, after routing (D1-D15).
#[derive(Clone)]
pub struct Target {
    pub device: DeviceId,
    pub platform: Platform,
    pub backend: Arc<dyn EmulatorBackend>,
    /// The live frames, for `emulator_screenshot` (D9).
    pub frames: Option<FrameSource>,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("device", &self.device)
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

/// Changes the tab and the shell follow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HubEvent {
    /// The device list may have changed (boot, shutdown, new device).
    DevicesChanged,
    /// A worktree's session changed; `None` means it has none now.
    SessionChanged {
        worktree: PathBuf,
        session: Option<SessionView>,
    },
    /// An attach for the worktree started (the tab shows "Connecting").
    AttachStarted {
        worktree: PathBuf,
        device: Option<DeviceId>,
    },
    /// An attach failed; the tab shows the error.
    AttachFailed {
        worktree: PathBuf,
        error: EmulatorError,
    },
    /// An agent attached: open the worktree's emulator tab, in the background
    /// unless `show` (A23).
    OpenTab {
        worktree: PathBuf,
        device: DeviceId,
        /// The chat whose agent attached.
        session: Option<i64>,
        show: bool,
    },
    /// Who drives the device changed (C7).
    ControlChanged { device: DeviceId },
}

/// The hub as its callers see it. Implemented by P2's `hub::EmulatorHub`;
/// shared as `Arc<dyn EmulatorHubApi>`.
pub trait EmulatorHubApi: Send + Sync {
    /// Blocking. Every backend's devices, listed in parallel with a 15 s
    /// budget each; prunes sessions of devices stopped outside SOCode first
    /// (A15).
    fn list_devices(
        &self,
        worktree: &Path,
        platform: Option<Platform>,
    ) -> Result<DeviceList, EmulatorError>;

    /// Blocking (up to 240 s). Boots if needed, starts the stream, makes the
    /// device the worktree's active one (A3, A14, A16-A25).
    fn attach(&self, request: AttachRequest) -> Result<AttachOutcome, EmulatorError>;

    /// Blocking. The worktree lets go of its device; the stream stops when
    /// no worktree remains, and a device SOCode booted is shut down then.
    fn detach(&self, worktree: &Path) -> Result<StopOutcome, EmulatorError>;

    /// Blocking. Shut the worktree's device down (see [`ShutdownMode`]).
    fn shutdown(&self, worktree: &Path, mode: ShutdownMode) -> Result<StopOutcome, EmulatorError>;

    /// The worktree's session, if any.
    fn session_for(&self, worktree: &Path) -> Option<SessionView>;

    /// A started session's live frames.
    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource>;

    /// A started session's input channel for the tab.
    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>>;

    /// Calls `callback` (on any thread) for every [`HubEvent`] until the
    /// subscription is dropped.
    fn subscribe(&self, callback: Box<dyn Fn(&HubEvent) + Send + Sync>) -> Subscription;

    /// Routes an agent tool call: the worktree's active device, which an
    /// explicit `device` must equal (`emulator_not_attached`). With `input`
    /// set it also fails `emulator_user_control` while the user holds
    /// control, and marks the agent active (C7). Counts as tool activity for
    /// the idle rule.
    fn target(
        &self,
        worktree: &Path,
        device: Option<&str>,
        input: bool,
    ) -> Result<Target, EmulatorError>;

    /// The user clicked, dragged, scrolled or typed on the device's screen
    /// (C7): while an agent is active, the user takes control.
    fn user_input(&self, device: &DeviceId);

    /// The tab's "Give back control" button.
    fn give_back_control(&self, device: &DeviceId);

    /// The worktree's emulator tab is shown (prunes, cancels a close grace).
    fn tab_shown(&self, worktree: &Path);

    /// The worktree's last emulator tab closed: detach after the 1.5 s grace
    /// unless a tab reopens (B8).
    fn tab_closed(&self, worktree: &Path);

    /// Blocking, at most 5 s. Stop every stream and helper and shut down the
    /// devices SOCode booted (A14); also used when the feature is turned off.
    fn quit(&self);

    /// Blocking (5 s census budget). Drops the sessions of devices that
    /// stopped outside SOCode (A15); `emulator_status` runs it first. Added
    /// by P2.
    fn prune(&self) {}

    /// The device was rotated (by `emulator_rotate` or the tab's Rotate
    /// button) after the backend's `rotate` succeeded; sessions report the
    /// new orientation. Added by P2.
    fn note_orientation(&self, device: &DeviceId, orientation: Orientation) {
        let _ = (device, orientation);
    }

    /// Blocking (a few seconds at most; the iOS answer is cached 5 s). F1,
    /// C10: why input cannot reach a started session's device now (Xcode's
    /// Device Hub), for the tab's notice. Added by P6.
    fn input_blocked(&self, device: &DeviceId) -> Option<String> {
        let _ = device;
        None
    }

    /// L9 (round 2): keeps `device`'s stream live (resumed if paused) until
    /// the answer drops; `emulator_screenshot` holds it while it reads.
    fn keep_stream_live(&self, device: &DeviceId) -> Option<Box<dyn Send>> {
        let _ = device;
        None
    }

    /// L9 (round 2): whether `device`'s stream is paused now (no tab draws
    /// it).
    fn is_stream_paused(&self, device: &DeviceId) -> bool {
        let _ = device;
        false
    }

    /// L2: the device's recording in progress (cheap; added in round 2).
    fn recording(&self, device: &DeviceId) -> Option<RecordingState> {
        let _ = device;
        None
    }

    /// Why the device's session shows no screen (a physical iPhone without
    /// a cable), shown in place of it (cheap; added in round 2).
    fn screen_note(&self, device: &DeviceId) -> Option<String> {
        let _ = device;
        None
    }

    /// Blocking. A platform action on a started session's device, for the
    /// tab (its Repair input, D20). Added by P6.
    fn device_action(
        &self,
        device: &DeviceId,
        action: &DeviceAction,
    ) -> Result<serde_json::Value, EmulatorError> {
        let _ = device;
        Err(EmulatorError::unsupported(format!(
            "{} is not supported here.",
            action.name()
        )))
    }
}
