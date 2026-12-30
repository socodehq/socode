//! The hub's lifecycle against the fake backend, with Orca's bridge and
//! lease tests ported (`emulator-bridge.test.ts`,
//! `emulator-start-lease-registry.test.ts`) and SOCode's own rules (A9-A25,
//! B8, B13, F3). Calls that must interleave go through [`Gated`], which
//! holds one backend call until the test lets it go.

use super::*;
use crate::contract::{
    Availability, AxNode, BootOutcome, Button, Capabilities, DeviceKind, DeviceState, Image,
    LogEntry, LogQuery, PermissionOp, TouchPoint,
};
use crate::hub_api::fake::{
    FakeBackend, FAKE_AVD_NAME, FAKE_EMULATOR_SERIAL, FAKE_IPAD_UDID, FAKE_IPHONE_UDID,
};
use std::sync::mpsc::{Receiver, Sender};

// ---------------------------------------------------------------------------
// Harness

/// A backend that delegates to a [`FakeBackend`] and can hold the next call
/// of an operation until the test releases it.
struct Gated {
    fake: Arc<FakeBackend>,
    gates: Mutex<HashMap<&'static str, GateEnds>>,
}

/// The backend's ends of a [`Gate`]: it reports entering, then waits.
type GateEnds = (Sender<()>, Receiver<()>);

/// One held call: `entered` fires when it starts, `go` lets it finish.
struct Gate {
    entered: Receiver<()>,
    go: Sender<()>,
}

impl Gate {
    fn wait_entered(&self) {
        self.entered
            .recv_timeout(Duration::from_secs(10))
            .expect("the gated call never started");
    }

    fn open(self) {
        let _ = self.go.send(());
    }
}

impl Gated {
    fn new(fake: FakeBackend) -> Arc<Gated> {
        Arc::new(Gated {
            fake: Arc::new(fake),
            gates: Mutex::new(HashMap::new()),
        })
    }

    fn hold(&self, op: &'static str) -> Gate {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        self.gates.lock().unwrap().insert(op, (entered_tx, go_rx));
        Gate {
            entered: entered_rx,
            go: go_tx,
        }
    }

    fn pass(&self, op: &'static str) {
        let gate = self.gates.lock().unwrap().remove(op);
        if let Some((entered, go)) = gate {
            let _ = entered.send(());
            let _ = go.recv_timeout(Duration::from_secs(10));
        }
    }

    fn calls(&self) -> Vec<String> {
        self.fake.calls()
    }

    fn count(&self, op: &str) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.split(' ').next() == Some(op))
            .count()
    }
}

impl EmulatorBackend for Gated {
    fn platform(&self) -> Platform {
        self.fake.platform()
    }
    fn capabilities(&self) -> Capabilities {
        self.fake.capabilities()
    }
    fn supported_on_host(&self) -> bool {
        true
    }
    fn availability(&self) -> Availability {
        self.fake.availability()
    }
    fn list_devices(&self) -> Result<Vec<Device>, EmulatorError> {
        self.pass("list_devices");
        self.fake.list_devices()
    }
    fn running_device_ids(&self) -> Option<Vec<DeviceId>> {
        self.pass("running_device_ids");
        self.fake.running_device_ids()
    }
    fn owns(&self, selector: &str) -> bool {
        self.fake.owns(selector)
    }
    fn resolve(&self, selector: &str) -> Result<DeviceId, EmulatorError> {
        self.fake.resolve(selector)
    }
    fn ensure_booted(&self, selector: &str) -> Result<BootOutcome, EmulatorError> {
        self.pass("ensure_booted");
        self.fake.ensure_booted(selector)
    }
    fn start_session(&self, device: &DeviceId) -> Result<SessionInfo, EmulatorError> {
        self.pass("start_session");
        self.fake.start_session(device)
    }
    fn session_alive(&self, info: &SessionInfo) -> bool {
        self.fake.session_alive(info)
    }
    fn stop_session(&self, device: &DeviceId, scope: StopScope) {
        self.pass("stop_session");
        self.fake.stop_session(device, scope)
    }
    fn shutdown(&self, device: &DeviceId) -> Result<(), EmulatorError> {
        self.pass("shutdown");
        self.fake.shutdown(device)
    }
    fn frame_source(&self, device: &DeviceId) -> Option<FrameSource> {
        self.fake.frame_source(device)
    }
    fn input_sink(&self, device: &DeviceId) -> Option<Arc<dyn InputSink>> {
        self.fake.input_sink(device)
    }
    fn input_blocked(&self, device: &DeviceId) -> Option<String> {
        self.fake.input_blocked(device)
    }
    fn tap(&self, device: &DeviceId, x: f64, y: f64) -> Result<(), EmulatorError> {
        self.fake.tap(device, x, y)
    }
    fn gesture(&self, device: &DeviceId, points: &[TouchPoint]) -> Result<(), EmulatorError> {
        self.fake.gesture(device, points)
    }
    fn type_text(&self, device: &DeviceId, text: &str) -> Result<(), EmulatorError> {
        self.fake.type_text(device, text)
    }
    fn button(&self, device: &DeviceId, button: Button) -> Result<(), EmulatorError> {
        self.fake.button(device, button)
    }
    fn supports_button(&self, button: Button) -> bool {
        self.fake.supports_button(button)
    }
    fn rotate(&self, device: &DeviceId, orientation: Orientation) -> Result<(), EmulatorError> {
        self.fake.rotate(device, orientation)
    }
    fn screenshot(&self, device: &DeviceId) -> Result<Image, EmulatorError> {
        self.fake.screenshot(device)
    }
    fn accessibility(&self, device: &DeviceId, max: usize) -> Result<Vec<AxNode>, EmulatorError> {
        self.fake.accessibility(device, max)
    }
    fn install(
        &self,
        device: &DeviceId,
        path: &Path,
        reinstall: bool,
    ) -> Result<(), EmulatorError> {
        self.fake.install(device, path, reinstall)
    }
    fn launch(
        &self,
        device: &DeviceId,
        app: &str,
        activity: Option<&str>,
        args: &[String],
    ) -> Result<(), EmulatorError> {
        self.fake.launch(device, app, activity, args)
    }
    fn open_url(&self, device: &DeviceId, url: &str) -> Result<(), EmulatorError> {
        self.fake.open_url(device, url)
    }
    fn permission(
        &self,
        device: &DeviceId,
        op: PermissionOp,
        app: Option<&str>,
        permission: Option<&str>,
    ) -> Result<(), EmulatorError> {
        self.fake.permission(device, op, app, permission)
    }
    fn logs(&self, device: &DeviceId, query: &LogQuery) -> Result<Vec<LogEntry>, EmulatorError> {
        self.fake.logs(device, query)
    }
    fn exec(&self, device: &DeviceId, command: &str) -> Result<String, EmulatorError> {
        self.fake.exec(device, command)
    }
}

struct World {
    hub: Arc<EmulatorHub>,
    ios: Arc<Gated>,
    android: Arc<Gated>,
    now: Arc<Mutex<Instant>>,
    gone: Arc<Mutex<HashSet<PathBuf>>>,
    events: Arc<Mutex<Vec<HubEvent>>>,
    _events: Subscription,
}

impl World {
    fn new() -> World {
        World::with(FakeBackend::ios(), FakeBackend::android())
    }

    fn with(ios: FakeBackend, android: FakeBackend) -> World {
        let ios = Gated::new(ios);
        let android = Gated::new(android);
        let now = Arc::new(Mutex::new(Instant::now()));
        let gone: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let clock_now = now.clone();
        let gone_paths = gone.clone();
        let hub = Arc::new(EmulatorHub::new(
            vec![ios.clone(), android.clone()],
            HubConfig {
                data_dir: None,
                control: None,
                clock: Some(Arc::new(move || *clock_now.lock().unwrap())),
                worktree_exists: Some(Arc::new(move |p: &Path| {
                    !gone_paths.lock().unwrap().contains(p)
                })),
            },
        ));
        let events: Arc<Mutex<Vec<HubEvent>>> = Arc::default();
        let sink = events.clone();
        let subscription = hub.subscribe(Box::new(move |event| {
            sink.lock().unwrap().push(event.clone());
        }));
        World {
            hub,
            ios,
            android,
            now,
            gone,
            events,
            _events: subscription,
        }
    }

    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }

    fn attach(
        &self,
        worktree: &str,
        device: Option<&str>,
        origin: AttachOrigin,
    ) -> Result<AttachOutcome, EmulatorError> {
        self.hub.attach(AttachRequest {
            worktree: wt(worktree),
            device: device.map(str::to_string),
            platform: None,
            origin,
            session: None,
            show: false,
        })
    }

    fn agent(&self, worktree: &str, device: &str) -> Attached {
        match self
            .attach(worktree, Some(device), AttachOrigin::Agent)
            .unwrap()
        {
            AttachOutcome::Attached(attached) => attached,
            other => panic!("not attached: {other:?}"),
        }
    }

    fn active(&self, worktree: &str) -> Option<DeviceId> {
        self.hub.session_for(&wt(worktree)).map(|s| s.device)
    }

    fn events(&self) -> Vec<HubEvent> {
        self.events.lock().unwrap().clone()
    }

    /// Runs `work` on another thread.
    fn spawn<T: Send + 'static>(
        &self,
        work: impl FnOnce(Arc<EmulatorHub>) -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        let hub = self.hub.clone();
        std::thread::spawn(move || work(hub))
    }
}

fn wt(name: &str) -> PathBuf {
    PathBuf::from(format!("/work/{name}"))
}

fn iphone() -> DeviceId {
    DeviceId::new(FAKE_IPHONE_UDID)
}

/// A fake iOS backend whose iPhone the user booted before SOCode.
fn user_booted_iphone() -> FakeBackend {
    let fake = FakeBackend::ios();
    fake.ensure_booted(FAKE_IPHONE_UDID).unwrap();
    // A fresh backend with the device already running and no calls.
    let devices = fake.list_devices().unwrap();
    FakeBackend::with_devices(Platform::Ios, devices)
}

fn user_attach(hub: &EmulatorHub, worktree: &str, device: Option<&str>) -> AttachOutcome {
    hub.attach(AttachRequest {
        worktree: wt(worktree),
        device: device.map(str::to_string),
        platform: None,
        origin: AttachOrigin::User,
        session: None,
        show: false,
    })
    .unwrap()
}

// ---------------------------------------------------------------------------
// Orca's bridge tests

/// `emulator-bridge.test.ts:100-111`: a detach leaves a device the user
/// booted running (only the stream stops).
#[test]
fn a_detach_leaves_a_device_the_user_booted_running() {
    let w = World::with(user_booted_iphone(), FakeBackend::android());
    let attached = w.agent("a", FAKE_IPHONE_UDID);
    assert!(!attached.booted_by_socode);
    let outcome = w.hub.detach(&wt("a")).unwrap();
    assert_eq!(
        outcome,
        StopOutcome {
            stopped: true,
            shut_down: false,
            reason: Some(StopReason::NotBootedBySocode),
            worktrees: None
        }
    );
    assert_eq!(w.ios.count("stop_session"), 1);
    assert_eq!(w.ios.count("shutdown"), 0);
    assert_eq!(w.active("a"), None);
}

/// `:113-133`: quit stops every stream, shuts down only what SOCode booted
/// and clears all worktrees.
#[test]
fn quit_shuts_down_only_devices_socode_booted() {
    let ios = user_booted_iphone();
    let w = World::with(ios, FakeBackend::android());
    w.agent("user-booted", FAKE_IPHONE_UDID);
    w.agent("ours", FAKE_IPAD_UDID);
    w.agent("android", FAKE_AVD_NAME);
    w.hub.quit();
    assert_eq!(w.ios.count("stop_session"), 2);
    let shutdowns: Vec<String> = w
        .ios
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("shutdown"))
        .collect();
    assert_eq!(shutdowns, vec![format!("shutdown {FAKE_IPAD_UDID}")]);
    assert_eq!(w.android.count("shutdown"), 1);
    for name in ["user-booted", "ours", "android"] {
        assert_eq!(w.active(name), None, "{name}");
    }
}

/// `:135-156`: a failed attach is not cleaned up while another start claim
/// may still register the same device.
#[test]
fn a_failed_attach_is_not_cleaned_up_while_another_claim_is_open() {
    let w = World::new();
    w.gone.lock().unwrap().insert(wt("gone"));
    // The surviving attach holds its claim in ensure_booted.
    let gate = w.ios.hold("ensure_booted");
    let survivor = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("surviving"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    // The other attach fails after its lease: its worktree went away.
    let failed = w.attach("gone", Some(FAKE_IPHONE_UDID), AttachOrigin::Agent);
    assert_eq!(failed.unwrap_err().code, ErrorCode::WorkspaceChanged);
    assert_eq!(w.ios.count("stop_session"), 0);
    gate.open();
    survivor.join().unwrap().unwrap();
    assert_eq!(w.ios.count("stop_session"), 0);
    assert_eq!(w.ios.count("shutdown"), 0);
    assert_eq!(w.active("surviving"), Some(iphone()));
}

/// `:158-169`: a device shared by two worktrees survives when one detaches
/// with shutdown.
#[test]
fn a_shared_device_survives_one_worktree_stopping_with_shutdown() {
    let w = World::new();
    w.agent("one", FAKE_IPHONE_UDID);
    let second = w.agent("two", FAKE_IPHONE_UDID);
    assert!(second.reused);
    let outcome = w.hub.shutdown(&wt("one"), ShutdownMode::IfUnused).unwrap();
    assert_eq!(
        outcome,
        StopOutcome {
            stopped: true,
            shut_down: false,
            reason: Some(StopReason::Shared),
            worktrees: Some(1)
        }
    );
    assert_eq!(w.ios.count("stop_session"), 0);
    assert_eq!(w.ios.count("shutdown"), 0);
    assert_eq!(w.active("one"), None);
    assert_eq!(w.active("two"), Some(iphone()));
    assert_eq!(w.hub.session_for(&wt("two")).unwrap().shared_with, 0);
}

/// `:171-203`: the last worktree closing during another attach does not
/// kill the device that attach registers.
#[test]
fn the_last_worktree_closing_during_another_attach_keeps_the_device() {
    let w = World::new();
    w.agent("closing", FAKE_IPHONE_UDID);
    let gate = w.ios.hold("ensure_booted");
    let attaching = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("attaching"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    let outcome = w.hub.detach(&wt("closing")).unwrap();
    // Deferred: a claim is open.
    assert!(outcome.stopped && !outcome.shut_down);
    assert_eq!(w.ios.count("stop_session"), 0);
    gate.open();
    let attached = attaching.join().unwrap().unwrap();
    assert!(matches!(
        attached,
        AttachOutcome::Attached(Attached { reused: true, .. })
    ));
    assert_eq!(w.ios.count("stop_session"), 0);
    assert_eq!(w.ios.count("shutdown"), 0);
    assert_eq!(w.active("attaching"), Some(iphone()));
}

/// `:297-326`: reopening without a device keeps the worktree's live device
/// even when another default is configured.
#[test]
fn reopening_without_a_device_keeps_the_live_one() {
    let w = World::new();
    w.hub.set_settings(HubSettings {
        opening: OpeningMode::Specific,
        default_device: Some(FAKE_IPAD_UDID.into()),
        ..HubSettings::default()
    });
    w.agent("a", FAKE_IPHONE_UDID);
    let starts = w.ios.count("start_session");
    for origin in [AttachOrigin::User, AttachOrigin::Agent] {
        match w.attach("a", None, origin).unwrap() {
            AttachOutcome::Attached(attached) => {
                assert_eq!(attached.device, iphone());
                assert!(attached.reused);
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(w.ios.count("start_session"), starts);
    assert_eq!(w.ios.count("ensure_booted"), 1);
}

/// `runtime-emulator-commands` test: a tool naming another device than the
/// active one fails without reaching the device (D1-D15 routing).
#[test]
fn tools_target_only_the_worktrees_device() {
    let w = World::new();
    assert_eq!(
        w.hub.target(&wt("a"), None, false).unwrap_err().code,
        ErrorCode::NoActive
    );
    w.agent("a", FAKE_IPHONE_UDID);
    let target = w.hub.target(&wt("a"), None, true).unwrap();
    assert_eq!(target.device, iphone());
    assert!(target.frames.is_some());
    // By id or by name.
    w.hub
        .target(&wt("a"), Some(FAKE_IPHONE_UDID), false)
        .unwrap();
    w.hub
        .target(&wt("a"), Some("iPhone 17 Pro"), false)
        .unwrap();
    let err = w
        .hub
        .target(&wt("a"), Some(FAKE_IPAD_UDID), false)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotAttached);
    assert!(err.message.contains(FAKE_IPHONE_UDID), "{err}");
    // Another worktree has nothing.
    assert_eq!(
        w.hub.target(&wt("b"), None, false).unwrap_err().code,
        ErrorCode::NoActive
    );
}

// ---------------------------------------------------------------------------
// Orca's lease tests

/// `emulator-start-lease-registry.test.ts:55-96`: a new lease waits for the
/// device's running cleanup before it boots or starts anything.
#[test]
fn a_new_lease_waits_for_the_running_cleanup() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    let gate = w.ios.hold("shutdown");
    let detach = w.spawn(|hub| hub.detach(&wt("a")).unwrap());
    gate.wait_entered();
    let attach = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("b"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(w.ios.count("ensure_booted"), 1, "the second boot waited");
    gate.open();
    let stopped = detach.join().unwrap();
    assert!(stopped.shut_down);
    let attached = attach.join().unwrap().unwrap();
    assert!(matches!(
        attached,
        AttachOutcome::Attached(Attached {
            booted_by_socode: true,
            reused: false,
            ..
        })
    ));
    let calls = w.ios.calls();
    let shutdown = calls
        .iter()
        .position(|c| c.starts_with("shutdown"))
        .unwrap();
    let second_boot = calls
        .iter()
        .rposition(|c| c.starts_with("ensure_booted"))
        .unwrap();
    assert!(shutdown < second_boot, "{calls:?}");
}

/// `:55-96`, second case: a claim counts at once, so an earlier lease's
/// cleanup waits for it, then runs when the last claim lets go.
#[test]
fn a_claim_counts_before_an_earlier_lease_cleans_up() {
    let w = World::new();
    w.gone.lock().unwrap().insert(wt("first"));
    let gate = w.ios.hold("ensure_booted");
    let second = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("second"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    // The second worktree goes away while its device starts.
    w.gone.lock().unwrap().insert(wt("second"));
    let first = w.attach("first", Some(FAKE_IPHONE_UDID), AttachOrigin::Agent);
    assert_eq!(first.unwrap_err().code, ErrorCode::WorkspaceChanged);
    assert_eq!(w.ios.count("stop_session"), 0);
    gate.open();
    assert_eq!(
        second.join().unwrap().unwrap_err().code,
        ErrorCode::WorkspaceChanged
    );
    assert_eq!(w.ios.count("stop_session"), 1);
    assert_eq!(w.ios.count("shutdown"), 1);
}

// ---------------------------------------------------------------------------
// SOCode's rules

/// A25: concurrent attaches of one device share one stream start.
#[test]
fn concurrent_attaches_of_one_device_start_one_stream() {
    let w = World::new();
    let gate = w.ios.hold("start_session");
    let first = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("one"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    let second = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("two"),
            device: Some("iPhone 17 Pro".into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    std::thread::sleep(Duration::from_millis(100));
    gate.open();
    first.join().unwrap().unwrap();
    second.join().unwrap().unwrap();
    assert_eq!(w.ios.count("start_session"), 1);
    assert_eq!(w.hub.worktrees_of(&iphone()), vec![wt("one"), wt("two")]);
}

/// A17: a newer user choice supersedes an attach in flight; the older
/// one's device is let go.
#[test]
fn a_newer_user_choice_supersedes_an_attach_in_flight() {
    let w = World::new();
    let gate = w.ios.hold("ensure_booted");
    let older = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("a"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::User,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    let newer = user_attach(&w.hub, "a", Some(FAKE_IPAD_UDID));
    assert!(matches!(newer, AttachOutcome::Attached(_)));
    gate.open();
    assert_eq!(
        older.join().unwrap().unwrap_err().code,
        ErrorCode::AttachSuperseded
    );
    assert_eq!(w.active("a"), Some(DeviceId::new(FAKE_IPAD_UDID)));
    // The superseded iPhone, booted by SOCode and used by nobody, is off.
    assert!(w
        .ios
        .calls()
        .contains(&format!("shutdown {FAKE_IPHONE_UDID}")));
    // Only the newest choice is remembered.
    let recent = w.hub.settings().recent;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].id, FAKE_IPAD_UDID);
}

/// A18: the worktree went away during the attach.
#[test]
fn an_attach_whose_worktree_went_away_lets_the_device_go() {
    let w = World::new();
    let gate = w.ios.hold("ensure_booted");
    let attach = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("a"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    w.gone.lock().unwrap().insert(wt("a"));
    gate.open();
    let err = attach.join().unwrap().unwrap_err();
    assert_eq!(err.code, ErrorCode::WorkspaceChanged);
    assert!(err.message.contains("went away"), "{}", err.message);
    assert_eq!(w.active("a"), None);
    assert_eq!(w.ios.count("shutdown"), 1);
    assert!(w.events().iter().any(|e| matches!(
        e,
        HubEvent::AttachFailed { error, .. } if error.code == ErrorCode::WorkspaceChanged
    )));
}

/// A tab whose folder is already gone (a removed worktree) boots nothing:
/// before, the device booted, streamed and was shut down again, and the tab
/// only said "Could not start the emulator".
#[test]
fn an_attach_for_a_missing_folder_boots_nothing() {
    let w = World::new();
    w.gone.lock().unwrap().insert(wt("removed"));
    let avd = DeviceId::avd(FAKE_AVD_NAME);
    for origin in [AttachOrigin::User, AttachOrigin::Agent] {
        let err = w.attach("removed", Some(avd.as_str()), origin).unwrap_err();
        assert_eq!(err.code, ErrorCode::WorkspaceChanged);
        assert!(err.message.contains("no longer exists"), "{}", err.message);
        assert!(err.message.contains("removed"), "{}", err.message);
    }
    assert_eq!(w.android.count("ensure_booted"), 0);
    assert_eq!(w.android.count("start_session"), 0);
    assert_eq!(w.active("removed"), None);
}

/// A16: switching a worktree's device shuts down a simulator SOCode booted
/// and leaves an Android device running.
#[test]
fn switching_devices() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.agent("a", FAKE_IPAD_UDID);
    assert!(w
        .ios
        .calls()
        .contains(&format!("shutdown {FAKE_IPHONE_UDID}")));
    let android = w.agent("b", FAKE_AVD_NAME);
    assert_eq!(android.device.as_str(), FAKE_EMULATOR_SERIAL);
    assert!(android.booted_by_socode);
    w.agent("b", FAKE_IPHONE_UDID);
    assert_eq!(w.android.count("stop_session"), 1);
    assert_eq!(w.android.count("shutdown"), 0);
    // The Android device SOCode booted is still shut down on quit.
    w.hub.quit();
    assert_eq!(w.android.count("shutdown"), 1);
}

/// A switch of a shared device's worktree leaves it running for the other.
#[test]
fn switching_away_from_a_shared_device_keeps_it() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.agent("b", FAKE_IPHONE_UDID);
    w.agent("a", FAKE_IPAD_UDID);
    assert_eq!(w.ios.count("stop_session"), 0);
    assert_eq!(w.active("b"), Some(iphone()));
}

/// The toolbar's Shut down: forced, every worktree cleared.
#[test]
fn a_forced_shutdown_clears_every_worktree() {
    let w = World::with(user_booted_iphone(), FakeBackend::android());
    w.agent("a", FAKE_IPHONE_UDID);
    w.agent("b", FAKE_IPHONE_UDID);
    let outcome = w.hub.shutdown(&wt("a"), ShutdownMode::Force).unwrap();
    assert!(outcome.stopped && outcome.shut_down);
    assert_eq!(w.active("a"), None);
    assert_eq!(w.active("b"), None);
    assert_eq!(w.ios.count("shutdown"), 1);
}

/// emulator_stop {shutdown: true} powers off even a device the user booted
/// once nobody else uses it; a plain detach shuts down only ours.
#[test]
fn stop_with_shutdown_and_plain_detach() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    let outcome = w.hub.detach(&wt("a")).unwrap();
    assert!(outcome.shut_down && outcome.reason.is_none());
    let none = w.hub.detach(&wt("a")).unwrap();
    assert!(!none.stopped);

    let w = World::with(user_booted_iphone(), FakeBackend::android());
    w.agent("a", FAKE_IPHONE_UDID);
    let outcome = w.hub.shutdown(&wt("a"), ShutdownMode::IfUnused).unwrap();
    assert!(outcome.shut_down);
}

/// A15: the census drops a device stopped outside SOCode, and keeps
/// sessions when the host cannot tell.
#[test]
fn the_census_prunes_gone_devices_and_keeps_on_unknown() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.ios.fake.set_census_unknown(true);
    w.ios.fake.stop_outside(&iphone());
    w.hub.prune();
    assert_eq!(w.active("a"), Some(iphone()));
    // The stream died: the session shows it.
    assert_eq!(
        w.hub.session_for(&wt("a")).unwrap().state,
        SessionState::Disconnected
    );
    w.ios.fake.set_census_unknown(false);
    w.hub.prune();
    assert_eq!(w.active("a"), None);
    assert!(!w.hub.booted_by_socode(&iphone()));
    assert!(w.events().iter().any(|e| matches!(
        e,
        HubEvent::SessionChanged { worktree, session: None } if worktree == &wt("a")
    )));
    // A census that never answers keeps everything.
    w.agent("b", FAKE_IPAD_UDID);
    let gate = w.ios.hold("running_device_ids");
    let started = Instant::now();
    let census = w.spawn(|hub| hub.prune());
    gate.wait_entered();
    census.join().unwrap();
    assert!(started.elapsed() >= CENSUS_BUDGET - Duration::from_millis(100));
    gate.open();
    assert_eq!(w.active("b"), Some(DeviceId::new(FAKE_IPAD_UDID)));
}

/// B8: a closed tab's device waits 1.5 s; a tab shown again keeps it.
#[test]
fn the_tab_close_grace() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.hub.tab_shown(&wt("a"));
    w.hub.tab_closed(&wt("a"));
    w.advance(Duration::from_millis(1000));
    w.hub.run_due();
    assert_eq!(w.active("a"), Some(iphone()));
    w.hub.tab_shown(&wt("a"));
    w.advance(Duration::from_secs(5));
    w.hub.run_due();
    assert_eq!(w.active("a"), Some(iphone()));
    w.hub.tab_closed(&wt("a"));
    w.advance(TAB_CLOSE_GRACE);
    w.hub.run_due();
    assert_eq!(w.active("a"), None);
    assert_eq!(w.ios.count("shutdown"), 1);
}

/// B13: a tab closed while its attach runs lets the device go once the
/// attach finishes.
#[test]
fn a_tab_closed_during_its_attach_lets_the_device_go() {
    let w = World::new();
    let gate = w.ios.hold("start_session");
    let attach = w.spawn(|hub| {
        hub.attach(AttachRequest {
            worktree: wt("a"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::User,
            session: None,
            show: false,
        })
    });
    gate.wait_entered();
    w.hub.tab_closed(&wt("a"));
    w.advance(TAB_CLOSE_GRACE);
    w.hub.run_due();
    gate.open();
    assert!(matches!(
        attach.join().unwrap().unwrap(),
        AttachOutcome::Attached(_)
    ));
    assert_eq!(w.active("a"), None);
    assert_eq!(w.ios.count("shutdown"), 1);
}

/// The idle rule: a device only an agent holds, tab never shown, no tool
/// call for 15 minutes, is let go.
#[test]
fn the_idle_rule() {
    let w = World::new();
    w.agent("idle", FAKE_IPHONE_UDID);
    w.agent("busy", FAKE_IPAD_UDID);
    w.agent("seen", FAKE_AVD_NAME);
    w.hub.tab_shown(&wt("seen"));
    w.advance(Duration::from_secs(10 * 60));
    w.hub.target(&wt("busy"), None, false).unwrap();
    w.advance(Duration::from_secs(5 * 60));
    w.hub.run_due();
    assert_eq!(w.active("idle"), None);
    assert!(w.active("busy").is_some());
    assert!(w.active("seen").is_some());
    w.advance(IDLE_LIMIT);
    w.hub.run_due();
    assert_eq!(w.active("busy"), None);
    assert!(w.active("seen").is_some());
}

/// A23: an agent attach asks for a background tab; `show` brings it
/// forward. A user attach opens none (the tab asked).
#[test]
fn agent_attaches_open_a_tab() {
    let w = World::new();
    w.hub
        .attach(AttachRequest {
            worktree: wt("a"),
            device: Some(FAKE_IPHONE_UDID.into()),
            platform: None,
            origin: AttachOrigin::Agent,
            session: None,
            show: true,
        })
        .unwrap();
    user_attach(&w.hub, "b", Some(FAKE_IPAD_UDID));
    let tabs: Vec<(PathBuf, bool)> = w
        .events()
        .into_iter()
        .filter_map(|e| match e {
            HubEvent::OpenTab { worktree, show, .. } => Some((worktree, show)),
            _ => None,
        })
        .collect();
    assert_eq!(tabs, vec![(wt("a"), true)]);
    assert!(w.events().iter().any(|e| matches!(
        e,
        HubEvent::AttachStarted { worktree, .. } if worktree == &wt("b")
    )));
}

/// A10, A24: the opening preference drives the tab's picker; A9: only the
/// user's explicit choices are remembered.
#[test]
fn opening_preferences_and_recents() {
    let w = World::new();
    let saved: Arc<Mutex<Vec<RecentDevice>>> = Arc::default();
    let sink = saved.clone();
    let _sub = w.hub.on_recents_changed(move |list| {
        *sink.lock().unwrap() = list.to_vec();
    });
    assert_eq!(
        user_attach(&w.hub, "a", None),
        AttachOutcome::SelectionRequired {
            reason: SelectionRequired::FirstUse
        }
    );
    w.agent("x", FAKE_IPAD_UDID);
    assert!(
        saved.lock().unwrap().is_empty(),
        "agents are not remembered"
    );
    user_attach(&w.hub, "a", Some(FAKE_IPHONE_UDID));
    assert_eq!(saved.lock().unwrap()[0].id, FAKE_IPHONE_UDID);
    w.hub.detach(&wt("a")).unwrap();
    // Last used opens the iPhone again.
    match user_attach(&w.hub, "a", None) {
        AttachOutcome::Attached(attached) => assert_eq!(attached.device, iphone()),
        other => panic!("{other:?}"),
    }
    w.hub.detach(&wt("a")).unwrap();
    let mut settings = w.hub.settings();
    settings.opening = OpeningMode::Ask;
    w.hub.set_settings(settings.clone());
    assert_eq!(
        user_attach(&w.hub, "a", None),
        AttachOutcome::SelectionRequired {
            reason: SelectionRequired::Ask
        }
    );
    settings.opening = OpeningMode::Specific;
    settings.default_device = Some("gone".into());
    w.hub.set_settings(settings);
    assert_eq!(
        user_attach(&w.hub, "a", None),
        AttachOutcome::SelectionRequired {
            reason: SelectionRequired::Missing
        }
    );
    assert_eq!(
        user_attach(&w.hub, "a", Some("nothing")),
        AttachOutcome::SelectionRequired {
            reason: SelectionRequired::Missing
        }
    );
}

/// A11 for agents: no device given takes the default order, filtered by
/// platform; a configured device that is gone falls through.
#[test]
fn agents_get_the_default_order() {
    let w = World::new();
    w.hub.set_settings(HubSettings {
        opening: OpeningMode::Specific,
        default_device: Some("gone".into()),
        ..HubSettings::default()
    });
    let any = w.hub.attach(AttachRequest {
        worktree: wt("a"),
        device: None,
        platform: None,
        origin: AttachOrigin::Agent,
        session: None,
        show: false,
    });
    match any.unwrap() {
        AttachOutcome::Attached(attached) => assert_eq!(attached.device, iphone()),
        other => panic!("{other:?}"),
    }
    let android = w.hub.attach(AttachRequest {
        worktree: wt("b"),
        device: None,
        platform: Some(Platform::Android),
        origin: AttachOrigin::Agent,
        session: None,
        show: false,
    });
    match android.unwrap() {
        AttachOutcome::Attached(attached) => {
            assert_eq!(attached.platform, Platform::Android);
            assert_eq!(attached.name, FAKE_AVD_NAME);
        }
        other => panic!("{other:?}"),
    }
    // A selector that matches nothing, on the asked platform.
    let err = w
        .hub
        .attach(AttachRequest {
            worktree: wt("c"),
            device: Some("iPhone".into()),
            platform: Some(Platform::Android),
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::DeviceNotFound);
}

/// An unavailable device fails with its reason.
#[test]
fn an_unavailable_device_fails_with_its_reason() {
    let mut devices = FakeBackend::ios().list_devices().unwrap();
    devices[0].state = DeviceState::Unavailable;
    devices[0].unavailable_reason = Some("The iOS 26 runtime is missing.".into());
    let w = World::with(
        FakeBackend::with_devices(Platform::Ios, devices),
        FakeBackend::android(),
    );
    let err = w
        .attach("a", Some(FAKE_IPHONE_UDID), AttachOrigin::Agent)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::DeviceUnavailable);
    assert!(err.message.contains("runtime"));
    assert_eq!(
        user_attach(&w.hub, "a", Some(FAKE_IPHONE_UDID)),
        AttachOutcome::SelectionRequired {
            reason: SelectionRequired::Unavailable
        }
    );
}

/// A failing stream start shuts a device SOCode just booted back down.
#[test]
fn a_failed_start_lets_the_booted_device_go() {
    let w = World::new();
    w.ios.fake.fail_next(
        "start_session",
        EmulatorError::new(ErrorCode::HelperFailed, "no framebuffer"),
    );
    let err = w
        .attach("a", Some(FAKE_IPHONE_UDID), AttachOrigin::Agent)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::HelperFailed);
    assert_eq!(w.ios.count("shutdown"), 1);
    assert_eq!(w.active("a"), None);
}

/// F3: off answers emulator_disabled and stops everything.
#[test]
fn turning_the_feature_off() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.hub.set_settings(HubSettings {
        enabled: false,
        ..HubSettings::default()
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while w.active("a").is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(w.active("a"), None);
    for _ in 0..200 {
        if w.ios.count("shutdown") == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(w.ios.count("shutdown"), 1);
    let err = w
        .attach("a", Some(FAKE_IPHONE_UDID), AttachOrigin::Agent)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Disabled);
    assert_eq!(
        w.hub.list_devices(&wt("a"), None).unwrap_err().code,
        ErrorCode::Disabled
    );
    assert_eq!(
        w.hub.target(&wt("a"), None, false).unwrap_err().code,
        ErrorCode::Disabled
    );
}

/// D1: the list says which devices this worktree and others use, and a
/// failing platform reports its error instead of hiding devices silently.
#[test]
fn the_device_list() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.agent("b", FAKE_IPHONE_UDID);
    w.agent("c", FAKE_IPHONE_UDID);
    w.android.fake.fail_next(
        "list_devices",
        EmulatorError::new(ErrorCode::CommandFailed, "adb devices failed: boom"),
    );
    let list = w.hub.list_devices(&wt("a"), None).unwrap();
    let phone = list
        .devices
        .iter()
        .find(|e| e.device.id == iphone())
        .unwrap();
    assert!(phone.attached_here);
    assert_eq!(phone.attached_elsewhere, 2);
    let pad = list
        .devices
        .iter()
        .find(|e| e.device.id.as_str() == FAKE_IPAD_UDID)
        .unwrap();
    assert!(!pad.attached_here && pad.attached_elsewhere == 0);
    assert!(list
        .devices
        .iter()
        .all(|e| e.device.platform == Platform::Ios));
    let android = list
        .setup
        .iter()
        .find(|s| s.platform == Platform::Android)
        .unwrap();
    assert!(!android.ok);
    assert_eq!(
        android.list_error.as_ref().unwrap().code,
        ErrorCode::CommandFailed
    );
    let only_android = w
        .hub
        .list_devices(&wt("a"), Some(Platform::Android))
        .unwrap();
    assert_eq!(only_android.setup.len(), 1);
    assert_eq!(only_android.devices[0].device.kind, DeviceKind::Avd);
}

/// Session views follow orientation and sharing; frames reach the tab.
#[test]
fn session_views() {
    let w = World::new();
    w.agent("a", FAKE_IPHONE_UDID);
    w.agent("b", FAKE_IPHONE_UDID);
    w.hub
        .note_orientation(&iphone(), Orientation::LandscapeLeft);
    let view = w.hub.session_for(&wt("a")).unwrap();
    assert_eq!(view.orientation, Orientation::LandscapeLeft);
    assert_eq!(view.shared_with, 1);
    assert!(view.booted_by_socode);
    assert_eq!(view.name, "iPhone 17 Pro");
    #[cfg(target_os = "macos")]
    {
        assert_eq!(view.state, SessionState::Live);
        assert_eq!(view.screen, Some(crate::hub_api::fake::FAKE_IOS_SIZE));
    }
    assert!(w.hub.frame_source(&iphone()).is_some());
    let sink = w.hub.input_sink(&iphone()).unwrap();
    sink.send(crate::contract::InputEvent::ReleaseAll).unwrap();
    assert_eq!(w.ios.fake.input_events(&iphone()).len(), 1);
    assert!(w.hub.input_sink(&DeviceId::new("nothing")).is_none());
}

/// C7 bookkeeping goes through the tracker the app gives.
#[test]
fn user_control_through_the_tracker() {
    struct Simple {
        agent: Option<Instant>,
        user: Option<Instant>,
    }
    impl ControlTracker for Simple {
        fn agent_used(&mut self, now: Instant) {
            self.agent = Some(now);
        }
        fn agent_active(&self, now: Instant) -> bool {
            self.agent
                .is_some_and(|at| now - at < Duration::from_secs(20))
        }
        fn user_input(&mut self, now: Instant) {
            if self.agent_active(now) {
                self.user = Some(now);
            }
        }
        fn give_back(&mut self) {
            self.user = None;
        }
        fn user_control(&self, now: Instant) -> Option<Duration> {
            let held = now - self.user?;
            (held < Duration::from_secs(16)).then(|| Duration::from_secs(16) - held)
        }
    }
    let ios = Gated::new(FakeBackend::ios());
    let now = Arc::new(Mutex::new(Instant::now()));
    let clock = now.clone();
    let hub = EmulatorHub::new(
        vec![ios],
        HubConfig {
            control: Some(Arc::new(|| {
                Box::new(Simple {
                    agent: None,
                    user: None,
                }) as Box<dyn ControlTracker>
            })),
            clock: Some(Arc::new(move || *clock.lock().unwrap())),
            worktree_exists: Some(Arc::new(|_: &Path| true)),
            ..HubConfig::default()
        },
    );
    hub.attach(AttachRequest {
        worktree: wt("a"),
        device: Some(FAKE_IPHONE_UDID.into()),
        platform: None,
        origin: AttachOrigin::Agent,
        session: None,
        show: false,
    })
    .unwrap();
    hub.target(&wt("a"), None, true).unwrap();
    assert!(hub.session_for(&wt("a")).unwrap().agent_active);
    hub.user_input(&iphone());
    let err = hub.target(&wt("a"), None, true).unwrap_err();
    assert_eq!(err.code, ErrorCode::UserControl);
    assert!(err.message.contains("16 s"), "{err}");
    // Reading keeps working.
    hub.target(&wt("a"), None, false).unwrap();
    assert!(hub.session_for(&wt("a")).unwrap().user_control.is_some());
    hub.give_back_control(&iphone());
    hub.target(&wt("a"), None, true).unwrap();
    hub.user_input(&iphone());
    *now.lock().unwrap() += Duration::from_secs(16);
    hub.target(&wt("a"), None, true).unwrap();
}

/// An attach without a device keeps the worktree's live device only when it
/// is of the platform asked for (found by P6: `platform: android` used to
/// answer the live iPhone).
#[test]
fn an_attach_for_the_other_platform_does_not_keep_the_live_device() {
    let w = World::new();
    w.agent("one", FAKE_IPHONE_UDID);
    let same = w
        .hub
        .attach(AttachRequest {
            worktree: wt("one"),
            device: None,
            platform: Some(Platform::Ios),
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
        .unwrap();
    assert!(matches!(
        same,
        AttachOutcome::Attached(Attached { reused: true, .. })
    ));
    let other = w
        .hub
        .attach(AttachRequest {
            worktree: wt("one"),
            device: None,
            platform: Some(Platform::Android),
            origin: AttachOrigin::Agent,
            session: None,
            show: false,
        })
        .unwrap();
    let AttachOutcome::Attached(attached) = other else {
        panic!("{other:?}");
    };
    assert_eq!(attached.platform, Platform::Android);
    assert_eq!(
        w.hub.session_for(&wt("one")).unwrap().platform,
        Platform::Android
    );
}

#[test]
fn the_backend_that_owns_a_device_is_picked() {
    // Two iOS backends (simulators, physical iPhones) and Android.
    let backends = [
        (Platform::Ios, false),
        (Platform::Ios, true),
        (Platform::Android, false),
    ];
    assert_eq!(backend_index(backends.into_iter(), Platform::Ios), Some(1));
    let nobody = [(Platform::Ios, false), (Platform::Ios, false)];
    assert_eq!(backend_index(nobody.into_iter(), Platform::Ios), Some(0));
    assert_eq!(
        backend_index([(Platform::Ios, true)].into_iter(), Platform::Android),
        None
    );
}

#[test]
fn two_ios_backends_give_one_setup_row() {
    let row = |platform, ok, problem: Option<&str>| PlatformSetup {
        platform,
        ok,
        problem: problem.map(|p| {
            crate::contract::SetupProblem::new(crate::contract::SetupProblemKind::Xcode, p)
        }),
        list_error: None,
    };
    let merged = merge_setup(vec![
        row(Platform::Ios, false, Some("no simulators")),
        row(Platform::Ios, true, None),
        row(Platform::Android, true, None),
    ]);
    assert_eq!(merged.len(), 2);
    assert!(merged[0].ok && merged[0].problem.is_none());
    let merged = merge_setup(vec![
        row(Platform::Ios, false, Some("Xcode is missing")),
        row(Platform::Ios, false, Some("devicectl is missing")),
    ]);
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].problem.as_ref().map(|p| p.message.as_str()),
        Some("Xcode is missing")
    );
    let merged = merge_setup(vec![
        row(Platform::Ios, true, None),
        row(Platform::Ios, false, Some("devicectl is missing")),
    ]);
    assert!(merged[0].ok && merged[0].problem.is_none());
}
