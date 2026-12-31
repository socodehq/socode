//! The app's side of the mobile emulator: the one hub every window shares,
//! the pump that runs the `socode_emulator` tools' jobs against it, and the
//! hub's events reaching the shell (an agent's attach opens the worktree's
//! emulator tab through [`Shell::ensure_emulator_pane`]).
//!
//! Jobs block (a boot, simctl, adb), so each runs on a thread of its own,
//! never on the main thread; the bridge caps how many wait at once.
use super::*;
use gpui::{Global, WindowHandle};
use socode_core::emulator_bridge::{self, Job};
use socode_emulator::contract::EmulatorBackend;
use socode_emulator::hub::{EmulatorHub, HubConfig};
use socode_emulator::hub_api::{EmulatorHubApi, HubEvent};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Set to `1` to run the emulator with fake devices (an iPhone, an iPad and
/// an Android virtual device that draw a test pattern), for working on the
/// tab and the tools without Xcode or the Android SDK; `mix` lists a
/// realistic set of phones, tablets, a USB phone and unavailable devices
/// (for looking at the picker).
const ENV_FAKE: &str = "SOCODE_EMULATOR_FAKE";

/// The app's emulator hub.
pub(crate) struct EmulatorHubHandle(pub(crate) Arc<EmulatorHub>);

impl Global for EmulatorHubHandle {}

/// The backends of this build: the iOS Simulator (P3), physical iPhones and
/// iPads (R4) and Android (P4) on macOS. `SOCODE_EMULATOR_FAKE=1` replaces
/// them with fake devices. The hub routes a device to the backend that owns
/// its id (a physical iPhone's hardware UDID), so the two iOS backends
/// share the platform.
fn backends() -> Vec<Arc<dyn EmulatorBackend>> {
    let mut backends: Vec<Arc<dyn EmulatorBackend>> = Vec::new();
    let fake = std::env::var(ENV_FAKE).unwrap_or_default();
    if fake == "1" || fake == "mix" {
        use socode_emulator::hub_api::fake::FakeBackend;
        let fakes = FAKES.get_or_init(|| {
            let (ios, android) = if fake == "mix" {
                (FakeBackend::ios_mix(), FakeBackend::android_mix())
            } else {
                (FakeBackend::ios(), FakeBackend::android())
            };
            vec![Arc::new(ios.animate(15)), Arc::new(android.animate(15))]
        });
        backends.extend(fakes.iter().map(|f| f.clone() as Arc<dyn EmulatorBackend>));
        return backends;
    }
    #[cfg(target_os = "macos")]
    backends.push(
        IOS.get_or_init(|| Arc::new(socode_emulator::ios::backend::IosBackend::default()))
            .clone(),
    );
    #[cfg(target_os = "macos")]
    backends.push(Arc::new(
        socode_emulator::ios_device::IosDeviceBackend::default(),
    ));
    #[cfg(target_os = "macos")]
    backends.push(android_backend());
    backends
}

/// The fake backends of `SOCODE_EMULATOR_FAKE=1` (iOS, then Android), for
/// the emulator self-test to read what the tab sent.
pub(crate) static FAKES: std::sync::OnceLock<
    Vec<Arc<socode_emulator::hub_api::fake::FakeBackend>>,
> = std::sync::OnceLock::new();

/// The iOS backend (P3), kept for what only it answers (the simulator's
/// own orientation, for the self-test).
#[cfg(target_os = "macos")]
static IOS: std::sync::OnceLock<Arc<socode_emulator::ios::backend::IosBackend>> =
    std::sync::OnceLock::new();

/// The iOS backend, when this build runs it (not with fake devices).
#[cfg(all(target_os = "macos", feature = "selftest"))]
pub(crate) fn ios() -> Option<Arc<socode_emulator::ios::backend::IosBackend>> {
    IOS.get().cloned()
}

/// The Android backend (P4), kept to follow the SDK folder chosen in
/// Settings (A13).
#[cfg(target_os = "macos")]
static ANDROID: std::sync::OnceLock<Arc<socode_emulator::android::AndroidBackend>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
fn android_backend() -> Arc<dyn EmulatorBackend> {
    use socode_emulator::android::{AndroidBackend, AndroidConfig, AndroidEnv};
    ANDROID
        .get_or_init(|| {
            Arc::new(AndroidBackend::new(AndroidConfig {
                env: AndroidEnv::from_process(),
                data_dir: emulator_bridge::data_dir(),
            }))
        })
        .clone()
}

/// A Dock-launched app has no ANDROID_* variables and a bare PATH: the
/// login shell's are read once, off the main thread, and the Android
/// backend follows them (the process's own still win).
fn read_android_login_env(cx: &App) {
    #[cfg(target_os = "macos")]
    cx.background_executor()
        .spawn(async move {
            let Some(android) = ANDROID.get() else {
                return;
            };
            let vars = socode_core::scm::login_shell_vars(&socode_emulator::android::ANDROID_VARS);
            let path = socode_core::scm::terminal_search_path();
            let mut config = android.config();
            for (key, value) in vars {
                config.env.vars.entry(key).or_insert(value);
            }
            if !path.is_empty() {
                config.env.search_path = Some(path);
            }
            android.set_config(config);
        })
        .detach();
    #[cfg(not(target_os = "macos"))]
    let _ = cx;
}

/// The Android backend, when this build runs it (not with fake devices).
#[cfg(target_os = "macos")]
pub(crate) fn android() -> Option<Arc<socode_emulator::android::AndroidBackend>> {
    ANDROID.get().cloned()
}

/// The Android SDK folder chosen in Settings; `None` finds it (A13).
pub(crate) fn set_android_sdk(path: Option<&str>) {
    #[cfg(target_os = "macos")]
    if let Some(android) = ANDROID.get() {
        let wanted = path.map(PathBuf::from);
        let mut config = android.config();
        if config.env.settings_sdk != wanted {
            config.env.settings_sdk = wanted;
            android.set_config(config);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

/// Creates the hub and starts running the tools' jobs and the hub's events.
/// Once, at app start.
pub(crate) fn start(cx: &mut App) {
    let hub = Arc::new(EmulatorHub::new(
        backends(),
        HubConfig {
            data_dir: emulator_bridge::data_dir(),
            control: Some(emulator_bridge::control_factory()),
            ..HubConfig::default()
        },
    ));
    // Agents get the tools only when some platform can run; the Mobile
    // Emulator settings page (P5) also switches this.
    emulator_bridge::set_enabled(!hub.backends().is_empty());
    cx.set_global(EmulatorHubHandle(hub.clone()));

    let sweeping = hub.clone();
    cx.background_executor()
        .spawn(async move {
            let stopped = sweeping.sweep_leftover_helpers();
            if !stopped.is_empty() {
                eprintln!("emulator: stopped leftover simulator helpers {stopped:?}");
            }
        })
        .detach();

    let jobs = emulator_bridge::jobs();
    let pumped: Arc<dyn EmulatorHubApi> = hub.clone();
    cx.background_executor()
        .spawn(async move {
            while let Ok(job) = jobs.recv().await {
                run_job(job, pumped.clone());
            }
        })
        .detach();

    let (send, events) = async_channel::unbounded::<HubEvent>();
    hub.subscribe(Box::new(move |event| {
        // Every failed attach (the tab's or an agent's) reaches gpui.log,
        // with the hub's sentence (an AVD's last output, a missing SDK).
        if let HubEvent::AttachFailed { worktree, error } = event
            && error.code != socode_emulator::ErrorCode::AttachSuperseded
        {
            log::warn!(
                "emulator: attach in {} failed: {}: {}",
                worktree.display(),
                error.code,
                error.message
            );
        }
        let _ = send.try_send(event.clone());
    }))
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| handle_event(&event, cx));
        }
    })
    .detach();

    // A9: the devices the user chose, saved with every window's preferences.
    let (recents, chosen) = async_channel::unbounded();
    hub.on_recents_changed(move |list| {
        let _ = recents.try_send(list.to_vec());
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(list) = chosen.recv().await {
            cx.update(|cx| {
                for handle in shells(cx) {
                    let list = list.clone();
                    let _ =
                        handle.update(cx, |shell, _, cx| shell.remember_emulator_recents(list, cx));
                }
            });
        }
    })
    .detach();

    read_android_login_env(cx);
    start_dev_hook();

    // A14: stop every stream and shut down what SOCode booted, within the
    // hub's 5 s budget.
    let quitting = hub;
    cx.on_app_quit(move |cx| {
        let hub = quitting.clone();
        cx.background_executor().spawn(async move {
            hub.quit();
            // L1: no camera feed outlives the app.
            #[cfg(target_os = "macos")]
            socode_emulator::ios::guest::camera::camera_stop_all();
        })
    })
    .detach();
}

/// The session id of the dev hook's capability: no real session has it.
const DEV_HOOK_SESSION: i64 = i64::MAX - 2;

/// Development hook, not a user feature: with
/// `SOCODE_EMULATOR_AGENT_DEV=<file>` set, the app issues the bridge's
/// environment for a synthetic session whose worktree is
/// `SOCODE_EMULATOR_AGENT_DEV_WORKTREE` (else the app's current folder) and
/// writes it to the file as JSON, so a script can drive `emulator-mcp` as
/// an agent would (with `SOCODE_EMULATOR_FAKE=1` for fake devices).
fn start_dev_hook() {
    let Some(file) = std::env::var_os("SOCODE_EMULATOR_AGENT_DEV").filter(|f| !f.is_empty()) else {
        return;
    };
    let written = (|| -> Result<(), String> {
        let worktree = match std::env::var_os("SOCODE_EMULATOR_AGENT_DEV_WORKTREE") {
            Some(path) if !path.is_empty() => PathBuf::from(path),
            _ => std::env::current_dir().map_err(|e| e.to_string())?,
        };
        let executable = std::env::current_exe().map_err(|e| e.to_string())?;
        let environment = emulator_bridge::environment(DEV_HOOK_SESSION, &worktree, &executable)?;
        let json = serde_json::json!({"bridge_env": environment, "worktree": worktree});
        std::fs::write(&file, json.to_string()).map_err(|e| e.to_string())
    })();
    if let Err(error) = written {
        eprintln!("SOCODE_EMULATOR_AGENT_DEV: {error}");
    }
}

/// Runs one of the bridge's jobs against `hub` on a thread of its own.
pub(crate) fn run_job(job: Job, hub: Arc<dyn EmulatorHubApi>) {
    let spawned = std::thread::Builder::new()
        .name("socode-emulator-job".into())
        .spawn(move || job(&*hub));
    if let Err(error) = spawned {
        // The job, and the reply in it, went with the failed spawn: the
        // bridge answers for it.
        eprintln!("emulator: cannot start a tool call: {error}");
    }
}

/// The emulator tab an event asks for: `(worktree, the agent's chat, show)`.
fn tab_request(event: &HubEvent) -> Option<(PathBuf, Option<i64>, bool)> {
    match event {
        HubEvent::OpenTab {
            worktree,
            session,
            show,
            ..
        } => Some((worktree.clone(), *session, *show)),
        _ => None,
    }
}

/// Every window's shell.
fn shells(cx: &App) -> Vec<WindowHandle<Shell>> {
    (cx.windows().into_iter())
        .filter_map(|window| window.downcast::<Shell>())
        .collect()
}

fn handle_event(event: &HubEvent, cx: &mut App) {
    let Some((worktree, session, show)) = tab_request(event) else {
        return;
    };
    let windows = shells(cx);
    // The window with a session in that worktree, else the active one.
    let owner = windows
        .iter()
        .find(|handle| {
            handle
                .read(cx)
                .is_ok_and(|shell| shell.has_session_in(&worktree))
        })
        .copied()
        .or_else(|| cx.active_window().and_then(|w| w.downcast::<Shell>()))
        .or_else(|| windows.first().copied());
    if let Some(handle) = owner {
        let _ = handle.update(cx, |shell, window, cx| {
            shell.ensure_emulator_pane(&worktree, session, show, window, cx);
        });
    }
}

impl Shell {
    /// Whether a session of this window works in `worktree`.
    fn has_session_in(&self, worktree: &Path) -> bool {
        self.session_summaries
            .values()
            .any(|session| emulator_bridge::worktree_key(Path::new(&session.cwd)) == worktree)
    }

    /// The app's emulator hub, once started.
    pub(crate) fn emulator_hub(cx: &App) -> Option<Arc<EmulatorHub>> {
        cx.try_global::<EmulatorHubHandle>()
            .map(|handle| handle.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use socode_core::browser::{Content, ToolOutput};
    use socode_core::emulator_bridge::{Call, Scope};
    use socode_emulator::hub_api::fake::{FAKE_IPHONE_UDID, FakeBackend};
    use std::time::Duration;

    #[test]
    fn a_submitted_call_is_routed_to_the_hub_and_answered() {
        emulator_bridge::set_enabled(true);
        let dir = tempfile::tempdir().unwrap();
        let worktree = emulator_bridge::worktree_key(dir.path());
        let hub: Arc<dyn EmulatorHubApi> = Arc::new(EmulatorHub::new(
            vec![Arc::new(FakeBackend::ios())],
            HubConfig::default(),
        ));
        let (reply, replies) = std::sync::mpsc::channel::<ToolOutput>();
        let call = Call {
            scope: Scope {
                session: 3,
                worktree: worktree.clone(),
            },
            tool: "emulator_attach".into(),
            arguments: json!({"show": true}),
            reply: Box::new(move |output| {
                let _ = reply.send(output);
            }),
        };
        assert!(emulator_bridge::submit(emulator_bridge::call_job(call)));
        let job = emulator_bridge::jobs().recv_blocking().unwrap();
        let (events, seen) = std::sync::mpsc::channel::<HubEvent>();
        let _subscription = hub.subscribe(Box::new(move |event| {
            let _ = events.send(event.clone());
        }));
        run_job(job, hub.clone());
        let output = replies.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!output.is_error, "{output:?}");
        let Content::Text(text) = &output.content[0] else {
            panic!("{output:?}");
        };
        assert!(text.contains(FAKE_IPHONE_UDID), "{text}");
        assert_eq!(hub.session_for(&worktree).unwrap().name, "iPhone 17 Pro");
        // The agent's attach asks the shell for the worktree's tab, by its chat.
        let asked: Vec<(PathBuf, Option<i64>, bool)> = seen
            .try_iter()
            .filter_map(|event| tab_request(&event))
            .collect();
        assert_eq!(asked, vec![(worktree, Some(3), true)]);
    }

    #[test]
    fn only_open_tab_events_ask_for_a_tab() {
        assert_eq!(tab_request(&HubEvent::DevicesChanged), None);
        assert_eq!(
            tab_request(&HubEvent::OpenTab {
                worktree: PathBuf::from("/w"),
                device: FAKE_IPHONE_UDID.into(),
                session: Some(3),
                show: false,
            }),
            Some((PathBuf::from("/w"), Some(3), false))
        );
    }
}
