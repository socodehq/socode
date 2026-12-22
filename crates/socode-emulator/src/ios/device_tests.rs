//! Integration tests on a real iOS Simulator, run by hand (P3's "Done").
//!
//! They need `SOCODE_TEST_SIM_UDID` naming a simulator the tester booted
//! (or left shut down: the boot test boots it) and `socode-sim-helper`
//! built beside the test binary:
//!
//! ```text
//! cargo build --manifest-path crates/socode-gpui/Cargo.toml -p socode-emulator --bin socode-sim-helper
//! SOCODE_TEST_SIM_UDID=<udid> cargo nextest run --manifest-path crates/socode-gpui/Cargo.toml \
//!     -p socode-emulator --run-ignored only --test-threads 1 ios::device_tests
//! ```
//!
//! They drive Settings (`com.apple.Preferences`), so run them on a
//! simulator nobody else is using, and shut it down afterwards.

use super::backend::IosBackend;
use crate::contract::{
    AxNode, Button, DeviceId, EmulatorBackend, InputEvent, LogQuery, Orientation, PermissionOp,
    Phase, StopScope, TouchPoint,
};
use crate::error::ErrorCode;
use std::time::{Duration, Instant};

fn udid() -> DeviceId {
    DeviceId::new(std::env::var("SOCODE_TEST_SIM_UDID").expect("set SOCODE_TEST_SIM_UDID"))
}

fn attached() -> (IosBackend, DeviceId) {
    let backend = IosBackend::default();
    let device = udid();
    backend.ensure_booted(device.as_str()).unwrap();
    backend.start_session(&device).unwrap();
    (backend, device)
}

fn flatten<'a>(nodes: &'a [AxNode], out: &mut Vec<&'a AxNode>) {
    for node in nodes {
        out.push(node);
        flatten(&node.children, out);
    }
}

/// Polls the AX tree until a node labelled `label` shows up.
fn wait_for_label(
    backend: &IosBackend,
    device: &DeviceId,
    label: &str,
    limit: Duration,
) -> Option<AxNode> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(nodes) = backend.accessibility(device, 500) {
            let mut all = Vec::new();
            flatten(&nodes, &mut all);
            if let Some(node) = all.into_iter().find(|n| n.label == label) {
                return Some(node.clone());
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Polls the AX tree until some node's value contains `text`.
fn wait_for_value(backend: &IosBackend, device: &DeviceId, text: &str, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(nodes) = backend.accessibility(device, 500) {
            let mut all = Vec::new();
            flatten(&nodes, &mut all);
            if all.iter().any(|n| n.value.contains(text)) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn center(node: &AxNode) -> (f64, f64) {
    (
        node.frame.x + node.frame.width / 2.0,
        node.frame.y + node.frame.height / 2.0,
    )
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn boot_attach_and_frames() {
    let backend = IosBackend::default();
    let device = udid();
    let availability = backend.availability();
    assert!(availability.available, "{:?}", availability.problem);
    assert!(backend.owns(device.as_str()));
    let boot = backend.ensure_booted(device.as_str()).unwrap();
    eprintln!("booted_by_socode: {}", boot.booted_by_socode);
    let info = backend.start_session(&device).unwrap();
    assert!(backend.session_alive(&info));
    assert!(backend.running_device_ids().unwrap().contains(&device));
    let frames = backend.frame_source(&device).unwrap();
    frames.wait_newer(0, Duration::from_secs(5));
    let frame = frames.latest().expect("a first frame");
    assert_eq!(
        frame.buffer.pixel_format(),
        crate::contract::PIXEL_FORMAT_BGRA
    );
    // A second start reuses the live session.
    let again = backend.start_session(&device).unwrap();
    assert_eq!(again, info);
    backend.stop_session(&device, StopScope::default());
    assert!(!backend.session_alive(&info));
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn settings_through_ax_tap_gesture_type_and_buttons() {
    let (backend, device) = attached();
    assert_eq!(
        backend.input_blocked(&device),
        None,
        "Device Hub must not hold input"
    );
    backend
        .launch(&device, "com.apple.Preferences", None, &[])
        .unwrap();
    let general = wait_for_label(&backend, &device, "General", Duration::from_secs(20))
        .expect("Settings shows General");
    eprintln!("General at {:?}", general.frame);
    let front = backend.frontmost_app(&device).unwrap();
    assert_eq!(front.bundle_id.as_deref(), Some("com.apple.Preferences"));
    let (x, y) = center(&general);
    backend.tap(&device, x, y).unwrap();
    let about = wait_for_label(&backend, &device, "About", Duration::from_secs(10))
        .expect("General opens and shows About");
    eprintln!("About at {:?}", about.frame);
    // Back with an edge swipe from the left.
    let points: Vec<TouchPoint> = (0..=10)
        .map(|i| {
            let phase = match i {
                0 => Phase::Begin,
                10 => Phase::End,
                _ => Phase::Move,
            };
            TouchPoint {
                phase,
                x: 0.01 + 0.06 * f64::from(i),
                y: 0.5,
                edge: Some(TouchPoint::EDGE_LEFT),
            }
        })
        .collect();
    backend.gesture(&device, &points).unwrap();
    assert!(wait_for_label(&backend, &device, "General", Duration::from_secs(10)).is_some());
    // Typing into Settings' search field.
    let mut all = Vec::new();
    let nodes = backend.accessibility(&device, 500).unwrap();
    flatten(&nodes, &mut all);
    let search = all
        .iter()
        .find(|n| n.role.contains("SearchField") || n.role.contains("TextField"))
        .map(|n| center(n));
    if let Some((x, y)) = search {
        backend.tap(&device, x, y).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        backend.type_text(&device, "Wi").unwrap();
        assert!(
            wait_for_value(&backend, &device, "Wi", Duration::from_secs(5)),
            "the typed text shows up"
        );
        // Non-US text goes through the pasteboard (open question 9).
        backend.type_text(&device, "ş").unwrap();
        // Smart paste may put a space before it ("Wi ş").
        let pasted = wait_for_value(&backend, &device, "ş", Duration::from_secs(5));
        eprintln!("paste of non-US text reached the field: {pasted}");
        assert!(pasted);
        backend.button(&device, Button::Backspace).unwrap();
    } else {
        eprintln!("no search field found; skipped typing");
    }
    // The tab's input channel.
    let sink = backend.input_sink(&device).unwrap();
    sink.send(InputEvent::ReleaseAll).unwrap();
    backend.button(&device, Button::SwipeHome).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    backend.button(&device, Button::Home).unwrap();
    backend.button(&device, Button::VolumeUp).unwrap();
    backend.button(&device, Button::VolumeDown).unwrap();
    assert_eq!(
        backend.button(&device, Button::Back).unwrap_err().code,
        ErrorCode::Unsupported
    );
    backend.toggle_software_keyboard(&device).unwrap();
    backend.toggle_software_keyboard(&device).unwrap();
    backend.memory_warning(&device).unwrap();
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn rotate_and_back() {
    let (backend, device) = attached();
    // Settings stays portrait on iPhones; Safari turns.
    backend.open_url(&device, "https://example.com").unwrap();
    std::thread::sleep(Duration::from_secs(3));
    backend.rotate(&device, Orientation::LandscapeLeft).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let turned = backend.ui_orientation(&device);
    eprintln!("ui orientation after landscape_left: {turned:?}");
    // The swipe home follows the turned screen (home indicator on the
    // framebuffer's right edge).
    assert_eq!(
        backend.frontmost_app(&device).unwrap().bundle_id.as_deref(),
        Some("com.apple.mobilesafari")
    );
    backend.button(&device, Button::SwipeHome).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let front = backend.frontmost_app(&device).map(|f| f.bundle_id);
    eprintln!("frontmost after a landscape swipe home: {front:?}");
    assert_ne!(
        front.ok().flatten().as_deref(),
        Some("com.apple.mobilesafari")
    );
    backend.rotate(&device, Orientation::Portrait).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    eprintln!(
        "ui orientation after portrait: {:?}",
        backend.ui_orientation(&device)
    );
    assert_eq!(turned, Some(3));
    assert_eq!(backend.ui_orientation(&device), Some(1));
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn apps_urls_logs_privacy_exec_and_screenshots() {
    let (backend, device) = attached();
    backend
        .launch(&device, "com.apple.Preferences", None, &[])
        .unwrap();
    backend.open_url(&device, "https://example.com").unwrap();
    backend
        .permission(
            &device,
            PermissionOp::Grant,
            Some("com.apple.mobilesafari"),
            Some("location"),
        )
        .unwrap();
    backend
        .permission(
            &device,
            PermissionOp::Reset,
            Some("com.apple.mobilesafari"),
            Some("location"),
        )
        .unwrap();
    assert_eq!(
        backend
            .permission(
                &device,
                PermissionOp::Grant,
                Some("com.apple.mobilesafari"),
                Some("camera")
            )
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    let started = Instant::now();
    let entries = backend
        .logs(
            &device,
            &LogQuery {
                lines: 50,
                app: Some("com.apple.Preferences".into()),
                min_level: None,
                since: Some(Duration::from_secs(60)),
            },
        )
        .unwrap();
    eprintln!("{} log entries in {:?}", entries.len(), started.elapsed());
    assert!(!entries.is_empty());
    assert!(entries.len() <= 50);
    let apps = backend.exec(&device, "listapps {device}").unwrap();
    assert!(apps.contains("com.apple.Preferences"));
    assert_eq!(
        backend.exec(&device, "shutdown {device}").unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    let shot = backend.screenshot(&device).unwrap();
    assert_eq!(shot.mime, "image/png");
    assert!(shot.width > 0 && shot.height > shot.width);
    // An .app outside any project: Settings' own bundle cannot be
    // installed, so only the validation runs here.
    assert_eq!(
        backend
            .install(&device, std::path::Path::new("/nonexistent/My.app"), false)
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    if let Ok(app) = std::env::var("SOCODE_TEST_SIM_APP") {
        backend
            .install(&device, std::path::Path::new(&app), true)
            .unwrap();
    }
    backend
        .push_notification(
            &device,
            "com.apple.Preferences",
            &serde_json::json!({"aps": {"alert": "SOCode test"}}),
        )
        .unwrap();
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn device_hub_detection_agrees_with_notifyutil() {
    let (backend, device) = attached();
    let from_helper = backend.device_hub_active(&device);
    let output = super::simctl::Simctl::default()
        .run(
            &[
                "spawn",
                device.as_str(),
                "notifyutil",
                "-g",
                super::simctl::DEVICE_HUB_KEY,
            ],
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(from_helper, super::simctl::device_hub_active(&output));
    assert_eq!(
        backend.repair_input(&device, false).unwrap_err().code,
        ErrorCode::InvalidArgument,
        "repair needs confirmation"
    );
    backend.stop_session(&device, StopScope::default());
}

#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn a_killed_helper_restarts_once() {
    let (backend, device) = attached();
    let before = backend.session_debug(&device).unwrap()["helper_pid"]
        .as_u64()
        .unwrap();
    // SAFETY: our own helper process.
    unsafe { libc::kill(before as i32, libc::SIGKILL) };
    std::thread::sleep(Duration::from_millis(500));
    backend.tap(&device, 0.5, 0.02).unwrap();
    let after = backend.session_debug(&device).unwrap();
    assert_ne!(after["helper_pid"].as_u64().unwrap(), before);
    assert_eq!(after["restarts"], 1);
    let frames = backend.frame_source(&device).unwrap();
    let seen = frames.generation();
    frames.wait_newer(seen, Duration::from_secs(5));
    assert!(
        !frames.is_disconnected(),
        "the restarted helper feeds the same source"
    );
    let pid = after["helper_pid"].as_u64().unwrap();
    // SAFETY: as above.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    std::thread::sleep(Duration::from_millis(500));
    let error = backend.tap(&device, 0.5, 0.02).unwrap_err();
    assert_eq!(error.code, ErrorCode::HelperFailed);
    backend.stop_session(&device, StopScope::default());
}

/// Helpers of `udid` that this test process started and that still run.
fn our_helpers(udid: &str) -> Vec<u32> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
        .unwrap();
    let me = std::process::id();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid: u32 = parts.next()?.parse().ok()?;
            let ppid: u32 = parts.next()?.parse().ok()?;
            let rest: Vec<&str> = parts.collect();
            (ppid == me
                && rest
                    .first()
                    .is_some_and(|c| c.ends_with("socode-sim-helper"))
                && rest.iter().any(|a| a.eq_ignore_ascii_case(udid)))
            .then_some(pid)
        })
        .collect()
}

/// Round 2 (R1): a tab switching away still sends its last `ReleaseAll`
/// through the old input sink after the hub stopped the session; that
/// must not restart the helper (it did, and logged `device_not_booted`
/// once the simulator was shut down).
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn a_stopped_session_never_restarts_its_helper() {
    let (backend, device) = attached();
    let sink = backend.input_sink(&device).unwrap();
    assert_eq!(our_helpers(device.as_str()).len(), 1);
    backend.stop_session(&device, StopScope::default());
    std::thread::sleep(Duration::from_millis(500));
    assert!(our_helpers(device.as_str()).is_empty());
    let _ = sink.send(InputEvent::ReleaseAll);
    let _ = sink.send(InputEvent::Touch {
        fingers: vec![TouchPoint::new(Phase::Begin, 0.5, 0.5)],
    });
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        our_helpers(device.as_str()).is_empty(),
        "a helper came back after stop_session"
    );
    assert!(backend.session_debug(&device).is_none());
}

/// L9: a paused stream sends no frame ticks, yet its surface keeps the
/// live picture (agents' screenshots read it), and a resume ticks at once.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn a_paused_stream_keeps_its_surface_live() {
    use crate::hub::screenshot::read_frame;
    let (backend, device) = attached();
    let frames = backend.frame_source(&device).unwrap();
    frames.wait_newer(0, Duration::from_secs(5));
    backend
        .launch(&device, "com.apple.Preferences", None, &[])
        .unwrap();
    assert!(wait_for_label(&backend, &device, "General", Duration::from_secs(20)).is_some());
    backend.pause_stream(&device, true);
    std::thread::sleep(Duration::from_millis(800));
    let before = read_frame(&frames.latest().unwrap().buffer, 64).unwrap();
    let paused_at = frames.generation();
    // The screen changes a lot: the home screen replaces Settings.
    backend.button(&device, Button::Home).unwrap();
    assert!(wait_for_label(&backend, &device, "Messages", Duration::from_secs(10)).is_some());
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(frames.generation(), paused_at, "no ticks while paused");
    let after = read_frame(&frames.latest().unwrap().buffer, 64).unwrap();
    assert_ne!(before.pixels, after.pixels, "the surface is drawn in place");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(frames.generation(), paused_at, "still no ticks");
    let started = Instant::now();
    backend.pause_stream(&device, false);
    let seen = frames.wait_newer(paused_at, Duration::from_secs(2));
    assert!(seen > paused_at, "a resume ticks at once");
    eprintln!("resumed in {:?} ({paused_at} -> {seen})", started.elapsed());
    backend.stop_session(&device, StopScope::default());
}

/// F1 end to end without Device Hub (round 2): the guest's flag set as
/// Device Hub sets it is detected (the tab's `input_blocked`, which reads it
/// with `notifyutil`, and the agent tools' check, which asks the helper),
/// agent input answers `emulator_input_blocked`, repair needs confirmation,
/// clears the flag, restarts backboardd and the helper, and input works
/// again. With only the flag set real input may still reach the device:
/// what is checked is SOCode's detection, answers and repair.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID); restarts its backboardd"]
fn simulated_device_hub_takeover_is_blocked_and_repaired() {
    let (backend, device) = attached();
    let notifyutil = || {
        let out = std::process::Command::new("xcrun")
            .args(["simctl", "spawn", device.as_str(), "notifyutil", "-g"])
            .arg(super::simctl::DEVICE_HUB_KEY)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    backend.set_device_hub_flag(&device, true).unwrap();
    assert!(notifyutil().ends_with(" 1"), "{}", notifyutil());
    eprintln!("device hub: flag set");
    let blocked = backend.input_blocked(&device).expect("the tab sees it");
    assert!(blocked.contains("Device Hub"), "{blocked}");
    assert!(backend.device_hub_active(&device));
    for error in [
        backend.tap(&device, 0.5, 0.5).unwrap_err(),
        backend.button(&device, Button::Home).unwrap_err(),
        backend
            .gesture(
                &device,
                &[
                    TouchPoint::new(Phase::Begin, 0.5, 0.6),
                    TouchPoint::new(Phase::End, 0.5, 0.4),
                ],
            )
            .unwrap_err(),
    ] {
        assert_eq!(error.code, ErrorCode::InputBlocked, "{error}");
    }
    if !super::backend::device_hub_typing() {
        assert_eq!(
            backend.type_text(&device, "a").unwrap_err().code,
            ErrorCode::InputBlocked
        );
    }
    eprintln!("device hub: agent input blocked");
    let unconfirmed = backend.repair_input(&device, false).unwrap_err();
    assert_eq!(unconfirmed.code, ErrorCode::InvalidArgument);
    assert!(notifyutil().ends_with(" 1"), "nothing ran unconfirmed");
    let pid = backend.session_debug(&device).unwrap()["helper_pid"].clone();
    eprintln!("device hub: repairing");
    backend.repair_input(&device, true).unwrap();
    assert!(notifyutil().ends_with(" 0"), "{}", notifyutil());
    assert_eq!(backend.input_blocked(&device), None);
    assert_ne!(
        backend.session_debug(&device).unwrap()["helper_pid"],
        pid,
        "a fresh helper"
    );
    // Neither the old helper's end nor the repair leaves the stream
    // marked disconnected (the next tick clears a stale mark).
    std::thread::sleep(Duration::from_secs(2));
    let frames = backend.frame_source(&device).unwrap();
    frames.wait_newer(frames.generation(), Duration::from_secs(2));
    assert!(!backend.frame_source(&device).unwrap().is_disconnected());
    eprintln!("device hub: repaired");
    // Input works again once SpringBoard is back after backboardd.
    // SpringBoard comes back a few seconds after backboardd.
    std::thread::sleep(Duration::from_secs(3));
    let general = (0..2).find_map(|_| {
        let _ = backend.launch(&device, "com.apple.Preferences", None, &[]);
        wait_for_label(&backend, &device, "General", Duration::from_secs(20))
    });
    let general = general.expect("Settings after the repair");
    let (x, y) = center(&general);
    backend.tap(&device, x, y).unwrap();
    assert!(
        wait_for_label(&backend, &device, "About", Duration::from_secs(10)).is_some(),
        "the tap after the repair opened General: {:?}",
        labels(&backend, &device)
    );
    backend.stop_session(&device, StopScope::default());
}

/// Shuts the simulator down at the end.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID); shuts it down"]
fn device_gone_then_shutdown() {
    let (backend, device) = attached();
    let info = backend.start_session(&device).unwrap();
    let started = Instant::now();
    super::simctl::Simctl::default()
        .check(
            "simctl shutdown",
            &["shutdown", device.as_str()],
            Duration::from_secs(30),
        )
        .unwrap();
    while backend.session_alive(&info) && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("session gone after {:?}", started.elapsed());
    assert!(!backend.session_alive(&info));
    assert!(backend.frame_source(&device).unwrap().is_disconnected());
    backend.stop_session(
        &device,
        StopScope {
            helper_pid: None,
            include_orphaned: true,
        },
    );
    backend.shutdown(&device).unwrap();
}

/// Prints the AX tree and saves a screenshot to `SOCODE_TEST_SIM_SHOT`
/// (when set), for looking at what the other tests see.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn print_ax_tree() {
    let (backend, device) = attached();
    if let Ok(url) = std::env::var("SOCODE_TEST_SIM_URL") {
        backend.open_url(&device, &url).unwrap();
        std::thread::sleep(Duration::from_secs(3));
    }
    let nodes = backend.accessibility(&device, 500).unwrap();
    println!("{}", serde_json::to_string_pretty(&nodes).unwrap());
    if let Ok(path) = std::env::var("SOCODE_TEST_SIM_SHOT") {
        std::fs::write(path, backend.screenshot(&device).unwrap().bytes).unwrap();
    }
    backend.stop_session(&device, StopScope::default());
}

/// Labels of the AX tree's nodes, for a quick look at what is on screen.
fn labels(backend: &IosBackend, device: &DeviceId) -> Vec<String> {
    let mut all = Vec::new();
    let nodes = backend.accessibility(device, 500).unwrap_or_default();
    flatten(&nodes, &mut all);
    all.iter()
        .filter(|n| !n.label.is_empty())
        .map(|n| n.label.clone())
        .collect()
}

fn screenshot_to(device: &DeviceId, name: &str) {
    let dir = std::env::var("SOCODE_TEST_SHOTS").unwrap_or_default();
    if !dir.is_empty() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::process::Command::new("xcrun")
            .args(["simctl", "io", device.as_str(), "screenshot"])
            .arg(format!("{dir}/{name}.png"))
            .output();
    }
}

/// Round 2 (R1): `home` closes an open app switcher and lands on the home
/// screen from an app (Face ID devices: the home gesture, which goes home
/// from the switcher too; devices with a home button: the Indigo press,
/// which in the switcher goes back to the app, as on the device). `SOCODE_TEST_SHOTS=<dir>` keeps
/// pictures of each step.
#[test]
#[ignore = "needs an iOS simulator (SOCODE_TEST_SIM_UDID)"]
fn home_closes_the_app_switcher() {
    let (backend, device) = attached();
    // The dock's Messages icon shows on the home screen only.
    let dock = "Messages";
    for from_switcher in [true, false] {
        let step = if from_switcher { "switcher" } else { "app" };
        backend
            .launch(&device, "com.apple.Preferences", None, &[])
            .unwrap();
        let launched = wait_for_label(&backend, &device, "General", Duration::from_secs(20));
        screenshot_to(&device, &format!("home-before-{step}"));
        assert!(
            launched.is_some(),
            "Settings: {:?}",
            labels(&backend, &device)
        );
        if from_switcher {
            backend.button(&device, Button::Recents).unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            let open = labels(&backend, &device);
            screenshot_to(&device, "home-switcher-open");
            if open.iter().any(|l| l == dock) {
                // The double Indigo press does not always open the switcher
                // on a device with a home button (iPhone SE: sometimes the
                // home screen).
                eprintln!("the app switcher did not open here: {open:?}");
                continue;
            }
            assert!(open.iter().any(|l| l == "Settings"), "switcher: {open:?}");
        }
        backend.button(&device, Button::Home).unwrap();
        let home = wait_for_label(&backend, &device, dock, Duration::from_secs(5));
        screenshot_to(&device, &format!("home-from-{step}"));
        if home.is_none() && from_switcher {
            // A home button in the switcher goes back to the app, as on a
            // real iPhone SE: the switcher is closed all the same.
            let back = wait_for_label(&backend, &device, "General", Duration::from_secs(5));
            assert!(
                back.is_some(),
                "still in the switcher: {:?}",
                labels(&backend, &device)
            );
            eprintln!("home closed the switcher back into the app");
            continue;
        }
        assert!(
            home.is_some(),
            "home from the {step}: {:?}",
            labels(&backend, &device)
        );
    }
    backend.stop_session(&device, StopScope::default());
}

/// L2 and L3 (R5): `simctl io recordVideo` writes the file once stopped,
/// and the log stream's command line prints unified log lines.
#[test]
#[ignore = "needs SOCODE_TEST_SIM_UDID"]
fn recording_and_log_stream() {
    use crate::contract::DeviceAction;
    let (backend, device) = attached();
    let folder = std::env::temp_dir().join(format!("socode-r5-rec-{}", std::process::id()));
    let path = folder.join(".socode/recordings/ios.mp4");
    backend
        .action(
            &device,
            &DeviceAction::StartRecording { path: path.clone() },
        )
        .expect("start recording");
    assert!(backend.recording(&device).is_some());
    std::thread::sleep(Duration::from_secs(3));
    backend
        .action(&device, &DeviceAction::StopRecording)
        .expect("stop recording");
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    assert!(size > 1000, "{size} bytes");
    // A session stopping ends a recording too.
    backend
        .action(
            &device,
            &DeviceAction::StartRecording {
                path: folder.join("b.mp4"),
            },
        )
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    backend.stop_session(&device, StopScope::default());
    assert!(backend.recording(&device).is_none());
    assert!(std::fs::metadata(folder.join("b.mp4")).is_ok_and(|m| m.len() > 0));

    let stream = backend
        .action(&device, &DeviceAction::LogStream { pid: None })
        .unwrap();
    let argv: Vec<String> = serde_json::from_value(stream["argv"].clone()).unwrap();
    let mut child = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut buf = [0u8; 4096];
    let n = std::io::Read::read(&mut out, &mut buf).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(n > 0, "log stream printed nothing");
    let _ = std::fs::remove_dir_all(&folder);
}
