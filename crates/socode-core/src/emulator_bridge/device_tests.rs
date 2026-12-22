//! The `socode_emulator` tools end to end on real devices, as an agent calls
//! them (task.md P6): the bridge's dispatch over the real hub with the real
//! iOS and Android backends. Ignored; run by hand, one at a time:
//!
//! ```text
//! cargo build --manifest-path crates/socode-gpui/Cargo.toml -p socode-emulator --bin socode-sim-helper
//! cargo nextest run --manifest-path crates/socode-gpui/Cargo.toml -p socode-core \
//!     --run-ignored only --test-threads 1 emulator_bridge::device_tests
//! ```
//!
//! They boot what they use and shut it down again; a device the tester
//! booted is left alone, except `quit_leaves_a_user_booted_simulator_running`,
//! which boots its own "user" simulator with `simctl` first. Devices: the
//! iOS Simulators "iPhone 17e" and "iPhone Air" (`SOCODE_TEST_SIM_A`,
//! `SOCODE_TEST_SIM_B` override them) and the AVDs `Pixel_4_XL_API_33` and
//! `diavo_api36` (`SOCODE_TEST_AVD`, `SOCODE_TEST_AVD_B`). An APK for the
//! install test comes from `SOCODE_TEST_APK` with its package in
//! `SOCODE_TEST_APK_PACKAGE`; without them that step is skipped.
#![cfg(target_os = "macos")]

use super::*;
use socode_emulator::contract::{DeviceId, EmulatorBackend, InputEvent, Phase, TouchPoint};
use socode_emulator::hub::{EmulatorHub, HubConfig};
use socode_emulator::tools::*;
use std::time::Instant;

fn sim_a() -> String {
    std::env::var("SOCODE_TEST_SIM_A").unwrap_or_else(|_| "iPhone 17e".into())
}

fn sim_b() -> String {
    std::env::var("SOCODE_TEST_SIM_B").unwrap_or_else(|_| "iPhone Air".into())
}

fn avd() -> String {
    std::env::var("SOCODE_TEST_AVD").unwrap_or_else(|_| "Pixel_4_XL_API_33".into())
}

fn avd_b() -> String {
    std::env::var("SOCODE_TEST_AVD_B").unwrap_or_else(|_| "diavo_api36".into())
}

fn data_dir() -> PathBuf {
    std::env::temp_dir().join(format!("socode-bridge-it-{}", std::process::id()))
}

fn ios_backend() -> Arc<dyn EmulatorBackend> {
    Arc::new(socode_emulator::ios::backend::IosBackend::default())
}

fn android_backend() -> Arc<dyn EmulatorBackend> {
    use socode_emulator::android::{AndroidBackend, AndroidConfig, AndroidEnv};
    Arc::new(AndroidBackend::new(AndroidConfig {
        env: AndroidEnv::from_process(),
        data_dir: Some(data_dir()),
    }))
}

fn hub(backends: Vec<Arc<dyn EmulatorBackend>>) -> Arc<EmulatorHub> {
    Arc::new(EmulatorHub::new(
        backends,
        HubConfig {
            data_dir: Some(data_dir()),
            control: Some(control_factory()),
            ..HubConfig::default()
        },
    ))
}

/// An agent in one worktree.
struct Agent {
    hub: Arc<EmulatorHub>,
    scope: Scope,
    _dir: tempfile::TempDir,
}

impl Agent {
    fn new(hub: &Arc<EmulatorHub>, session: i64) -> Agent {
        let dir = tempfile::tempdir().unwrap();
        Agent {
            hub: hub.clone(),
            scope: Scope {
                session,
                worktree: worktree_key(dir.path()),
            },
            _dir: dir,
        }
    }

    fn call(&self, tool: &str, arguments: Value) -> ToolOutput {
        let started = Instant::now();
        let output = tools::run_with(&*self.hub, &self.scope, tool, &arguments, true);
        eprintln!(
            "{tool} {arguments} -> {} in {:.1}s",
            text(&output).chars().take(160).collect::<String>(),
            started.elapsed().as_secs_f32()
        );
        output
    }

    fn ok(&self, tool: &str, arguments: Value) -> Value {
        let output = self.call(tool, arguments);
        assert!(!output.is_error, "{tool}: {}", text(&output));
        let text = text(&output);
        let json = text
            .strip_prefix(tools::UNTRUSTED)
            .map(str::trim_start)
            .unwrap_or(&text);
        serde_json::from_str(json).unwrap_or(Value::Null)
    }

    fn device(&self) -> DeviceId {
        self.hub.session_for(&self.scope.worktree).unwrap().device
    }

    /// The centre of the node labelled `want`, polled until it shows up
    /// and stays put for two reads (apps lay out again after a launch: on
    /// iOS 27 a Settings row appears above General a moment later), at
    /// most `limit`.
    fn wait_label(&self, want: &str, limit: Duration) -> Option<(f64, f64)> {
        let deadline = Instant::now() + limit;
        let mut last: Option<(f64, f64)> = None;
        loop {
            let now = self.find_label(want);
            if let (Some(a), Some(b)) = (now, last) {
                if (a.0 - b.0).abs() < 0.005 && (a.1 - b.1).abs() < 0.005 {
                    return now;
                }
            }
            if Instant::now() >= deadline {
                return now;
            }
            last = now;
            std::thread::sleep(Duration::from_millis(700));
        }
    }

    fn find_label(&self, want: &str) -> Option<(f64, f64)> {
        let output = self.call(EMULATOR_AX, json!({}));
        if output.is_error {
            return None;
        }
        let text = text(&output);
        let json = text.strip_prefix(tools::UNTRUSTED).unwrap_or(&text).trim();
        let tree = serde_json::from_str::<Value>(json).ok()?;
        find(&tree["nodes"], want)
    }
}

fn text(output: &ToolOutput) -> String {
    match output.content.first() {
        Some(Content::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

fn find(nodes: &Value, want: &str) -> Option<(f64, f64)> {
    for node in nodes.as_array()? {
        let label = node["label"].as_str().unwrap_or("");
        if label == want {
            let f = &node["frame"];
            let at = |k: &str| f[k].as_f64().unwrap_or(0.);
            return Some((at("x") + at("width") / 2., at("y") + at("height") / 2.));
        }
        if let Some(found) = find(&node["children"], want) {
            return Some(found);
        }
    }
    None
}

fn is_booted_in_simctl(name: &str) -> bool {
    let out = std::process::Command::new("xcrun")
        .args(["simctl", "list", "devices", "booted"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!("{name} ("))
}

fn adb_serials() -> String {
    let sdk = std::env::var("ANDROID_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs_home().join("Library/Android/sdk"));
    let out = std::process::Command::new(sdk.join("platform-tools/adb"))
        .args(["devices"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn dirs_home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap())
}

/// P3's agent run, kept: boot the iPhone, open Settings, read the tree, tap
/// General (as a tool tap and as the tab's touch), screenshot, the new
/// platform actions, logs, stop with shutdown.
#[test]
#[ignore = "needs the iOS Simulator named by SOCODE_TEST_SIM_A (iPhone 17e)"]
fn ios_agent_end_to_end() {
    let hub = hub(vec![ios_backend()]);
    let agent = Agent::new(&hub, 1);
    let attached = agent.ok(EMULATOR_ATTACH, json!({"device": sim_a()}));
    assert_eq!(attached["platform"], "ios");
    agent.ok(EMULATOR_LAUNCH, json!({"app": "com.apple.Preferences"}));
    let general = agent
        .wait_label("General", Duration::from_secs(20))
        .expect("Settings shows General");
    agent.ok(EMULATOR_TAP, json!({"x": general.0, "y": general.1}));
    assert!(agent.wait_label("About", Duration::from_secs(10)).is_some());

    // The tab's path: a touch begin and end through the input sink.
    agent.ok(EMULATOR_LAUNCH, json!({"app": "com.apple.Preferences"}));
    let general = agent
        .wait_label("General", Duration::from_secs(20))
        .unwrap();
    let sink = hub.input_sink(&agent.device()).unwrap();
    let touch = |phase| InputEvent::Touch {
        fingers: vec![TouchPoint::new(phase, general.0, general.1)],
    };
    sink.send(touch(Phase::Begin)).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    sink.send(touch(Phase::End)).unwrap();
    assert!(
        agent.wait_label("About", Duration::from_secs(10)).is_some(),
        "a touch through the tab's input sink opens General"
    );

    let shot = agent.call(EMULATOR_SCREENSHOT, json!({"max_size": 640}));
    assert!(!shot.is_error && shot.content.len() == 2);
    let front = agent.ok(EMULATOR_APP, json!({"op": "frontmost"}));
    assert_eq!(front["app"], "com.apple.Preferences");
    let apps = agent.ok(EMULATOR_APP, json!({"op": "list"}));
    assert!(apps["apps"].is_array());
    agent.ok(EMULATOR_BUTTON, json!({"name": "memory_warning"}));
    agent.ok(
        EMULATOR_APP,
        json!({"op": "terminate", "app": "com.apple.Preferences"}),
    );
    let logs = agent.ok(EMULATOR_LOGS, json!({"lines": 20, "since_s": 30}));
    assert!(logs["entries"].is_array());
    let status = agent.ok(EMULATOR_STATUS, json!({}));
    assert_eq!(status["session"]["state"], "live");
    assert!(status["session"]["input_blocked"].is_null());
    let stopped = agent.ok(EMULATOR_STOP, json!({"shutdown": true}));
    assert_eq!(stopped["shut_down"], true);
    assert!(!is_booted_in_simctl(&sim_a()));
}

/// P4's open item: an agent attaches the AVD, taps through Settings (Apps), takes
/// a screenshot; plus the platform actions and an APK when one is given.
#[test]
#[ignore = "needs the Android SDK and the AVD named by SOCODE_TEST_AVD (Pixel_4_XL_API_33)"]
fn android_agent_end_to_end() {
    let hub = hub(vec![android_backend()]);
    let agent = Agent::new(&hub, 2);
    let attached = agent.ok(EMULATOR_ATTACH, json!({"device": avd()}));
    assert_eq!(attached["platform"], "android");
    // From its top, not where an earlier run left it.
    agent.ok(
        EMULATOR_APP,
        json!({"op": "terminate", "app": "com.android.settings"}),
    );
    agent.ok(EMULATOR_LAUNCH, json!({"app": "com.android.settings"}));
    let apps = agent
        .wait_label("Apps", Duration::from_secs(30))
        .expect("Settings shows Apps");
    agent.ok(EMULATOR_TAP, json!({"x": apps.0, "y": apps.1}));
    assert!(agent
        .wait_label("Default apps", Duration::from_secs(15))
        .is_some());
    let shot = agent.call(EMULATOR_SCREENSHOT, json!({"max_size": 640}));
    assert!(!shot.is_error && shot.content.len() == 2);
    let front = agent.ok(EMULATOR_APP, json!({"op": "frontmost"}));
    assert_eq!(front["app"], "com.android.settings");
    assert!(front["pid"].as_u64().is_some());
    agent.ok(EMULATOR_BUTTON, json!({"name": "notifications"}));
    std::thread::sleep(Duration::from_millis(800));
    agent.ok(EMULATOR_BUTTON, json!({"name": "collapse_panels"}));
    agent.ok(
        EMULATOR_APP,
        json!({"op": "terminate", "app": "com.android.settings"}),
    );
    let apps = agent.ok(EMULATOR_APP, json!({"op": "list"}));
    assert!(apps["apps"].is_array());

    if let (Ok(apk), Ok(package)) = (
        std::env::var("SOCODE_TEST_APK"),
        std::env::var("SOCODE_TEST_APK_PACKAGE"),
    ) {
        agent.ok(EMULATOR_INSTALL, json!({"path": apk}));
        let listed = agent.ok(EMULATOR_APP, json!({"op": "list"}));
        assert!(listed.to_string().contains(&package), "{listed}");
        agent.ok(EMULATOR_LAUNCH, json!({"app": package}));
        std::thread::sleep(Duration::from_secs(2));
        let front = agent.ok(EMULATOR_APP, json!({"op": "frontmost"}));
        assert_eq!(front["app"], package.as_str());
        agent.ok(EMULATOR_APP, json!({"op": "clear_data", "app": package}));
        agent.ok(EMULATOR_APP, json!({"op": "uninstall", "app": package}));
        let listed = agent.ok(EMULATOR_APP, json!({"op": "list"}));
        assert!(!listed.to_string().contains(&package));
    }
    let stopped = agent.ok(EMULATOR_STOP, json!({"shutdown": true}));
    assert_eq!(stopped["shut_down"], true);
}

/// A14: two worktrees, each with its agent on its own simulator, at once.
#[test]
#[ignore = "needs the iOS Simulators SOCODE_TEST_SIM_A and SOCODE_TEST_SIM_B"]
fn two_worktrees_drive_two_simulators_in_parallel() {
    let hub = hub(vec![ios_backend()]);
    let runs: Vec<_> = [(1, sim_a()), (2, sim_b())]
        .into_iter()
        .map(|(session, name)| {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let agent = Agent::new(&hub, session);
                agent.ok(EMULATOR_ATTACH, json!({"device": name}));
                agent.ok(EMULATOR_LAUNCH, json!({"app": "com.apple.Preferences"}));
                let general = agent
                    .wait_label("General", Duration::from_secs(25))
                    .expect("General");
                agent.ok(EMULATOR_TAP, json!({"x": general.0, "y": general.1}));
                let opened = agent.wait_label("About", Duration::from_secs(10)).is_some();
                let status = agent.ok(EMULATOR_STATUS, json!({}));
                (agent, status, opened)
            })
        })
        .collect();
    let agents: Vec<_> = runs.into_iter().map(|r| r.join().unwrap()).collect();
    for (_, status, opened) in &agents {
        assert!(opened);
        assert_eq!(status["session"]["shared_with"], 0);
    }
    assert_ne!(
        agents[0].1["session"]["device"],
        agents[1].1["session"]["device"]
    );
    // Quit shuts down both: SOCode booted them.
    hub.quit();
    assert!(!is_booted_in_simctl(&sim_a()));
    assert!(!is_booted_in_simctl(&sim_b()));
}

/// A14: two worktrees share one Android emulator; one lets go, the other
/// keeps working, and the emulator stops with the last.
#[test]
#[ignore = "needs the Android SDK and the AVD named by SOCODE_TEST_AVD"]
fn two_worktrees_share_one_android_emulator() {
    let hub = hub(vec![android_backend()]);
    let one = Agent::new(&hub, 1);
    let two = Agent::new(&hub, 2);
    let first = one.ok(EMULATOR_ATTACH, json!({"device": avd()}));
    let second = two.ok(EMULATOR_ATTACH, json!({"device": avd()}));
    assert_eq!(first["device"], second["device"]);
    assert_eq!(second["reused"], true);
    assert_eq!(
        one.ok(EMULATOR_STATUS, json!({}))["session"]["shared_with"],
        1
    );
    let left = one.ok(EMULATOR_STOP, json!({"shutdown": true}));
    assert_eq!(left["shut_down"], false);
    assert_eq!(left["reason"], "shared");
    // The other worktree keeps its live device.
    two.ok(EMULATOR_LAUNCH, json!({"app": "com.android.settings"}));
    two.ok(EMULATOR_TAP, json!({"x": 0.5, "y": 0.5}));
    let shot = two.call(EMULATOR_SCREENSHOT, json!({"max_size": 320}));
    assert!(!shot.is_error);
    let status = two.ok(EMULATOR_STATUS, json!({}));
    assert_eq!(status["session"]["state"], "live");
    assert_eq!(status["session"]["shared_with"], 0);
    let last = two.ok(EMULATOR_STOP, json!({}));
    assert_eq!(last["shut_down"], true, "SOCode booted it, nobody uses it");
    let deadline = Instant::now() + Duration::from_secs(60);
    while adb_serials().contains("emulator-") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// A14: quit shuts down what SOCode booted and leaves a simulator the user
/// booted running. The "user" boot is this test's own `simctl boot`.
#[test]
#[ignore = "needs the iOS Simulators SOCODE_TEST_SIM_A and SOCODE_TEST_SIM_B"]
fn quit_leaves_a_user_booted_simulator_running() {
    let users = sim_b();
    let status = std::process::Command::new("xcrun")
        .args(["simctl", "boot", &users])
        .status()
        .unwrap();
    assert!(status.success());
    let hub = hub(vec![ios_backend()]);
    let one = Agent::new(&hub, 1);
    let two = Agent::new(&hub, 2);
    let theirs = one.ok(EMULATOR_ATTACH, json!({"device": users}));
    assert_eq!(theirs["booted_by_socode"], false);
    let ours = two.ok(EMULATOR_ATTACH, json!({"device": sim_a()}));
    assert_eq!(ours["booted_by_socode"], true);
    hub.quit();
    assert!(is_booted_in_simctl(&users), "the user's simulator runs on");
    assert!(!is_booted_in_simctl(&sim_a()), "SOCode's is shut down");
    let _ = std::process::Command::new("xcrun")
        .args(["simctl", "shutdown", &users])
        .status();
}

/// A16: switching a worktree's device. A simulator SOCode booted is shut
/// down when nobody else uses it; an Android emulator keeps running.
#[test]
#[ignore = "needs SOCODE_TEST_SIM_A, SOCODE_TEST_SIM_B, SOCODE_TEST_AVD and SOCODE_TEST_AVD_B"]
fn switching_a_worktrees_device() {
    let hub = hub(vec![ios_backend(), android_backend()]);
    let agent = Agent::new(&hub, 1);
    agent.ok(EMULATOR_ATTACH, json!({"device": sim_a()}));
    agent.ok(EMULATOR_ATTACH, json!({"device": sim_b()}));
    let deadline = Instant::now() + Duration::from_secs(30);
    while is_booted_in_simctl(&sim_a()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(
        !is_booted_in_simctl(&sim_a()),
        "the previous simulator is shut down"
    );
    assert!(is_booted_in_simctl(&sim_b()));

    agent.ok(EMULATOR_ATTACH, json!({"device": avd()}));
    assert!(
        !is_booted_in_simctl(&sim_b()) || {
            std::thread::sleep(Duration::from_secs(10));
            !is_booted_in_simctl(&sim_b())
        }
    );
    let first_serial = agent.device();
    agent.ok(EMULATOR_ATTACH, json!({"device": avd_b()}));
    assert!(
        adb_serials().contains(first_serial.as_str()),
        "the previous Android emulator keeps running"
    );
    // Quit shuts down both emulators SOCode booted (A14).
    hub.quit();
    let deadline = Instant::now() + Duration::from_secs(60);
    while adb_serials().contains("emulator-") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(!adb_serials().contains("emulator-"));
}
