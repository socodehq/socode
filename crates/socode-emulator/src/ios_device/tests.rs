//! Tests of the devicectl parsers (fixtures captured with devicectl 651.32
//! on Xcode 27, names and identifiers replaced) and of the backend with a
//! fake devicectl and a fake screen.

use super::devicectl::{self, DevicectlRunner, PhysicalDevice, Transport};
use super::*;
use crate::contract::{
    Button, DeviceAction, DeviceId, DeviceKind, DeviceState, EmulatorBackend, FormFactor,
    FrameSource, InputEvent, LogQuery, Orientation, Platform, StopScope, StreamKind,
};
use crate::error::{EmulatorError, ErrorCode};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LIST_DEVICES: &str = include_str!("fixtures/list_devices.json");
const DETAILS: &str = include_str!("fixtures/info_details.json");
const LOCK_STATE: &str = include_str!("fixtures/info_lock_state.json");
const APPS_LOCKED: &str = include_str!("fixtures/info_apps_locked.json");

/// The placeholder iPhone of the fixtures.
const IPHONE: &str = "00008140-0000000000000001";

fn document(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn result(text: &str) -> Value {
    devicectl::result_of(document(text), "test").unwrap()
}

// ---------------------------------------------------------------------------
// Parsing

#[test]
fn lists_only_physical_iphones_and_ipads() {
    let devices = devicectl::parse_devices(&result(LIST_DEVICES));
    // The fixture also has a simulator and an Apple Watch.
    assert_eq!(devices.len(), 1);
    let phone = &devices[0];
    assert_eq!(phone.udid, IPHONE);
    assert_eq!(phone.identifier, "11111111-2222-4333-8444-555555555555");
    assert_eq!(phone.name, "Test iPhone");
    assert_eq!(phone.device_type, "iPhone");
    assert_eq!(phone.model.as_deref(), Some("iPhone 16 Pro"));
    assert_eq!(phone.product_type.as_deref(), Some("iPhone17,1"));
    assert_eq!(phone.os_version.as_deref(), Some("27.0"));
    assert_eq!(phone.transport, Transport::Network);
    assert_eq!(phone.pairing_state, "paired");
    assert_eq!(phone.boot_state.as_deref(), Some("booted"));
    assert_eq!(phone.developer_mode, Some(true));
    assert_eq!(phone.unavailable_reason(), None);
}

#[test]
fn a_device_row_is_physical_ios_and_booted() {
    let phone = &devicectl::parse_devices(&result(LIST_DEVICES))[0];
    let row = phone.to_device();
    assert_eq!(row.platform, Platform::Ios);
    assert_eq!(row.kind, DeviceKind::Physical);
    assert_eq!(row.state, DeviceState::Booted);
    assert_eq!(row.id, DeviceId::new(IPHONE));
    assert_eq!(row.os_version.as_deref(), Some("iOS 27.0"));
    assert_eq!(row.form_factor, FormFactor::Phone);
    assert_eq!(row.runtime_id, None);
}

#[test]
fn details_parse_like_a_list_entry() {
    let phone = PhysicalDevice::parse(&result(DETAILS)).unwrap();
    assert_eq!(phone.udid, IPHONE);
    assert_eq!(phone.name, "Test iPhone");
    assert_eq!(phone.transport, Transport::Network);
}

#[test]
fn only_the_deprecated_fields_still_parse() {
    // devicectl before `properties` existed.
    let entry = json!({
        "identifier": "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE",
        "connectionProperties": {"pairingState": "paired", "transportType": "wired"},
        "deviceProperties": {"bootState": "booted", "name": "Test iPad", "osVersionNumber": "26.1",
                             "developerModeStatus": "disabled"},
        "hardwareProperties": {"deviceType": "iPad", "platform": "iOS", "reality": "physical",
                               "udid": "00008112-0000000000000003", "marketingName": "iPad Air"}
    });
    let ipad = PhysicalDevice::parse(&entry).unwrap();
    assert_eq!(ipad.transport, Transport::Usb);
    assert_eq!(ipad.developer_mode, Some(false));
    let row = ipad.to_device();
    assert_eq!(row.os_version.as_deref(), Some("iPadOS 26.1"));
    assert_eq!(row.form_factor, FormFactor::Tablet);
    assert_eq!(row.name, "Test iPad");
}

#[test]
fn unreachable_and_unpaired_devices_are_unavailable() {
    let base = result(LIST_DEVICES)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["identifier"] == "11111111-2222-4333-8444-555555555555")
        .unwrap()
        .clone();

    let mut gone = base.clone();
    gone["properties"]["connection"]
        .as_object_mut()
        .unwrap()
        .remove("transportType");
    gone["connectionProperties"]
        .as_object_mut()
        .unwrap()
        .remove("transportType");
    let row = PhysicalDevice::parse(&gone).unwrap().to_device();
    assert_eq!(row.state, DeviceState::Unavailable);
    assert!(row.unavailable_reason.unwrap().contains("not connected"));

    let mut unpaired = base;
    unpaired["properties"]["connection"]["pairingState"] = json!("unpaired");
    let row = PhysicalDevice::parse(&unpaired).unwrap().to_device();
    assert_eq!(row.state, DeviceState::Unavailable);
    assert!(row.unavailable_reason.unwrap().contains("Trust"));
}

#[test]
fn a_locked_device_answers_device_unavailable() {
    let error =
        devicectl::result_of(document(APPS_LOCKED), "devicectl device info apps").unwrap_err();
    assert_eq!(error.code, ErrorCode::DeviceUnavailable);
    assert!(
        error.message.contains("developer disk image"),
        "{}",
        error.message
    );
    assert!(error.message.contains("still locked"), "{}", error.message);
    assert!(error.message.ends_with("Unlock the device and try again."));
}

#[test]
fn other_errors_answer_command_failed() {
    let doc = json!({
        "info": {"outcome": "failed"},
        "error": {"code": 1, "domain": "x", "userInfo": {
            "NSLocalizedDescription": {"string": "Something broke."}}}
    });
    let error = devicectl::result_of(doc, "devicectl x").unwrap_err();
    assert_eq!(error.code, ErrorCode::CommandFailed);
    assert_eq!(error.message, "devicectl x: Something broke.");
    let bare = devicectl::result_of(json!({"info": {"outcome": "failed"}}), "devicectl y");
    assert_eq!(bare.unwrap_err().code, ErrorCode::CommandFailed);
}

#[test]
fn lock_state() {
    assert_eq!(devicectl::parse_locked(&result(LOCK_STATE)), Some(true));
}

/// The shape devicectl documents for `device info apps` and `device info
/// processes` (not captured here: the paired phone was locked).
fn apps_result() -> Value {
    json!({"apps": [
        {"bundleIdentifier": "com.example.first", "name": "First", "version": "1.2",
         "bundleVersion": "7", "url": "file:///private/var/containers/Bundle/Application/AAAA/First.app/"},
        {"bundleIdentifier": "com.example.second", "name": "Second",
         "url": "file:///private/var/containers/Bundle/Application/BBBB/Second.app/"},
        {"name": "no id"}
    ]})
}

fn processes_result() -> Value {
    json!({"runningProcesses": [
        {"processIdentifier": 1, "executable": "file:///sbin/launchd"},
        {"processIdentifier": 812,
         "executable": "file:///var/containers/Bundle/Application/AAAA/First.app/First"},
        {"processIdentifier": 900}
    ]})
}

#[test]
fn apps_processes_and_pids() {
    let apps = devicectl::parse_apps(&apps_result());
    assert_eq!(apps.len(), 2);
    assert_eq!(apps[0].bundle_id, "com.example.first");
    assert_eq!(apps[0].version.as_deref(), Some("1.2"));
    assert_eq!(apps[1].version, None);
    let processes = devicectl::parse_processes(&processes_result());
    assert_eq!(processes.len(), 3);
    // `/private/var` and `/var` are the same folder.
    assert_eq!(devicectl::pid_of_app(&apps[0], &processes), Some(812));
    assert_eq!(devicectl::pid_of_app(&apps[1], &processes), None);
    assert_eq!(
        devicectl::parse_launched_pid(&json!({"process": {"processIdentifier": 42}})),
        Some(42)
    );
}

#[test]
fn hardware_udids() {
    assert!(devicectl::is_hardware_udid(IPHONE));
    assert!(devicectl::is_hardware_udid(&"a1".repeat(20)));
    // Simulator UDIDs belong to the simulator backend.
    assert!(!devicectl::is_hardware_udid(
        "33333333-4444-4555-8666-777777777777"
    ));
    assert!(!devicectl::is_hardware_udid("00008140-00000000000000Z1"));
    assert_eq!(
        devicectl::normalized_udid("00008140-000a0000000000b1"),
        "00008140000A0000000000B1"
    );
}

#[test]
fn png_size() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(1179u32.to_be_bytes());
    png.extend(2556u32.to_be_bytes());
    assert_eq!(devicectl::png_size(&png), Some((1179, 2556)));
    assert_eq!(devicectl::png_size(b"GIF89a"), None);
}

#[test]
fn arguments() {
    assert_eq!(
        devicectl::launch_args(IPHONE, "com.example.first", &["-flag".into()]),
        [
            "device",
            "process",
            "launch",
            "--device",
            IPHONE,
            "--terminate-existing",
            "com.example.first",
            "--",
            "-flag"
        ]
    );
    assert_eq!(
        devicectl::install_args(IPHONE, Path::new("/tmp/A.app")),
        ["device", "install", "app", "--device", IPHONE, "/tmp/A.app"]
    );
    assert_eq!(
        devicectl::terminate_args(IPHONE, 812),
        [
            "device",
            "process",
            "terminate",
            "--device",
            IPHONE,
            "--pid",
            "812"
        ]
    );
    assert_eq!(
        devicectl::open_url_args(IPHONE, "https://example.com"),
        [
            "device",
            "process",
            "openURL",
            "--device",
            IPHONE,
            "https://example.com"
        ]
    );
}

// ---------------------------------------------------------------------------
// The backend with fakes

/// A devicectl that answers from a table and records every call.
struct FakeDevicectl {
    transport: Mutex<&'static str>,
    calls: Mutex<Vec<Vec<String>>>,
}

impl FakeDevicectl {
    fn new(transport: &'static str) -> Arc<Self> {
        Arc::new(FakeDevicectl {
            transport: Mutex::new(transport),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }

    fn called(&self, prefix: &[&str]) -> bool {
        self.calls()
            .iter()
            .any(|c| c.len() >= prefix.len() && c.iter().zip(prefix).all(|(a, b)| a == b))
    }
}

impl DevicectlRunner for FakeDevicectl {
    fn run(&self, args: &[String], _timeout: Duration) -> Result<Value, EmulatorError> {
        self.calls.lock().unwrap().push(args.to_vec());
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["list", "devices"] => {
                let mut list = result(LIST_DEVICES);
                for device in list["devices"].as_array_mut().unwrap() {
                    if device["properties"]["hardware"]["reality"] == "physical" {
                        let transport = *self.transport.lock().unwrap();
                        for connection in ["/properties/connection", "/connectionProperties"] {
                            let connection = device
                                .pointer_mut(connection)
                                .unwrap()
                                .as_object_mut()
                                .unwrap();
                            if transport.is_empty() {
                                connection.remove("transportType");
                            } else {
                                connection.insert("transportType".into(), json!(transport));
                            }
                        }
                    }
                }
                Ok(list)
            }
            ["device", "info", "details", ..] => Ok(result(DETAILS)),
            ["device", "info", "lockState", ..] => Ok(result(LOCK_STATE)),
            ["device", "info", "apps", ..] => Ok(apps_result()),
            ["device", "info", "processes", ..] => Ok(processes_result()),
            ["device", "orientation", ..] => Err(EmulatorError::new(
                ErrorCode::CommandFailed,
                "devicectl device orientation set: The operation is not supported.",
            )),
            ["device", "capture", "screenshot", .., "--destination", path] => {
                let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
                png.extend(1206u32.to_be_bytes());
                png.extend(2622u32.to_be_bytes());
                std::fs::write(path, png).unwrap();
                Ok(json!({}))
            }
            ["device", "process" | "install" | "uninstall", ..] => Ok(json!({})),
            _ => panic!("unexpected devicectl call {words:?}"),
        }
    }
}

/// A screen that counts opens and can be unplugged.
#[derive(Default)]
struct FakeScreens {
    opened: AtomicUsize,
    alive: Arc<AtomicBool>,
    fail: AtomicBool,
}

struct FakeStream(Arc<AtomicBool>);

impl ScreenStream for FakeStream {
    fn is_alive(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl ScreenOpener for FakeScreens {
    fn open(
        &self,
        udid: &str,
        _frames: FrameSource,
    ) -> Result<Box<dyn ScreenStream>, EmulatorError> {
        assert_eq!(udid, IPHONE);
        if self.fail.load(Ordering::SeqCst) {
            return Err(EmulatorError::new(
                ErrorCode::DeviceUnavailable,
                "The device's screen did not appear on this Mac.",
            ));
        }
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.alive.store(true, Ordering::SeqCst);
        Ok(Box::new(FakeStream(self.alive.clone())))
    }
}

fn backend(transport: &'static str) -> (IosDeviceBackend, Arc<FakeDevicectl>, Arc<FakeScreens>) {
    let runner = FakeDevicectl::new(transport);
    let screens = Arc::new(FakeScreens::default());
    (
        IosDeviceBackend::new(runner.clone(), screens.clone()),
        runner,
        screens,
    )
}

fn iphone() -> DeviceId {
    DeviceId::new(IPHONE)
}

#[test]
fn capabilities_say_what_works() {
    let (backend, _, _) = backend("wired");
    let caps = backend.capabilities();
    assert!(caps.install && caps.launch && caps.open_url && caps.screenshot_fallback);
    assert!(!caps.permissions && !caps.accessibility && !caps.logs && !caps.rotate);
    assert_eq!(backend.platform(), Platform::Ios);
    assert!(Button::ALL.iter().all(|b| !backend.supports_button(*b)));
}

#[test]
fn lists_resolves_and_owns_hardware_udids() {
    let (backend, _, _) = backend("localNetwork");
    let devices = backend.list_devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(backend.resolve("test iphone").unwrap(), iphone());
    assert_eq!(backend.resolve("Test").unwrap(), iphone());
    assert_eq!(
        backend
            .resolve("11111111-2222-4333-8444-555555555555")
            .unwrap(),
        iphone()
    );
    assert_eq!(
        backend.resolve("Pixel").unwrap_err().code,
        ErrorCode::DeviceNotFound
    );
    assert!(backend.owns(IPHONE));
    assert!(!backend.owns("33333333-4444-4555-8666-777777777777"));
    assert_eq!(backend.running_device_ids(), Some(vec![iphone()]));
    let outcome = backend.ensure_booted("Test iPhone").unwrap();
    assert!(!outcome.booted_by_socode);
    assert!(backend.availability().available);
}

#[test]
fn usb_sessions_mirror_the_screen() {
    let (backend, _, screens) = backend("wired");
    let info = backend.start_session(&iphone()).unwrap();
    assert_eq!(info.platform, Platform::Ios);
    assert!(!info.booted_by_socode);
    assert!(!matches!(info.stream, StreamKind::IosSurface { .. }));
    assert_eq!(screens.opened.load(Ordering::SeqCst), 1);
    assert!(backend.session_alive(&info));
    assert_eq!(backend.screen_note(&iphone()), None);
    let frames = backend.frame_source(&iphone()).unwrap();
    assert!(!frames.is_disconnected());
    // A second start reuses the live mirror.
    backend.start_session(&iphone()).unwrap();
    assert_eq!(screens.opened.load(Ordering::SeqCst), 1);
    // The cable is pulled: the session dies and a new start opens again.
    screens.alive.store(false, Ordering::SeqCst);
    assert!(!backend.session_alive(&info));
    backend.start_session(&iphone()).unwrap();
    assert_eq!(screens.opened.load(Ordering::SeqCst), 2);
    backend.stop_session(&iphone(), StopScope::default());
    assert!(backend.frame_source(&iphone()).is_none());
    // Never turned off.
    backend.shutdown(&iphone()).unwrap();
}

#[test]
fn network_sessions_have_no_screen() {
    let (backend, _, screens) = backend("localNetwork");
    let info = backend.start_session(&iphone()).unwrap();
    assert_eq!(screens.opened.load(Ordering::SeqCst), 0);
    assert!(backend.session_alive(&info));
    assert_eq!(
        backend.screen_note(&iphone()).as_deref(),
        Some(SCREEN_NEEDS_CABLE)
    );
    let frames = backend.frame_source(&iphone()).unwrap();
    assert!(frames.is_disconnected());
    assert!(frames.latest().is_none());
}

#[test]
fn a_failed_mirror_keeps_the_session_with_a_note() {
    let (backend, _, screens) = backend("wired");
    screens.fail.store(true, Ordering::SeqCst);
    backend.start_session(&iphone()).unwrap();
    assert!(backend
        .screen_note(&iphone())
        .unwrap()
        .contains("did not appear"));
}

#[test]
fn input_is_unsupported() {
    let (backend, _, _) = backend("wired");
    let id = iphone();
    for error in [
        backend.tap(&id, 0.5, 0.5).unwrap_err(),
        backend.gesture(&id, &[]).unwrap_err(),
        backend.type_text(&id, "hi").unwrap_err(),
    ] {
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert_eq!(error.message, TOUCH_UNSUPPORTED);
    }
    assert_eq!(
        backend.button(&id, Button::Home).unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        backend.accessibility(&id, 100).unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        backend
            .logs(
                &id,
                &LogQuery {
                    lines: 10,
                    app: None,
                    min_level: None,
                    since: None
                }
            )
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        backend.exec(&id, "ls").unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        backend
            .rotate(&id, Orientation::LandscapeLeft)
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    assert!(backend.input_sink(&id).is_none());
    backend.start_session(&id).unwrap();
    let sink = backend.input_sink(&id).unwrap();
    sink.send(InputEvent::ReleaseAll).unwrap();
    let error = sink
        .send(InputEvent::Text { text: "a".into() })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Unsupported);
    assert_eq!(backend.input_blocked(&id), None);
}

#[test]
fn apps_launch_install_and_stop_through_devicectl() {
    let (backend, runner, _) = backend("localNetwork");
    let id = iphone();
    let apps = backend.action(&id, &DeviceAction::ListApps).unwrap();
    assert_eq!(
        apps["apps"][0],
        json!({"app": "com.example.first", "name": "First", "version": "1.2"})
    );

    backend
        .launch(&id, "com.example.first", None, &["-x".into()])
        .unwrap();
    assert!(runner.called(&["device", "process", "launch", "--device", IPHONE]));

    let stopped = backend
        .action(
            &id,
            &DeviceAction::Terminate {
                app: "com.example.first".into(),
            },
        )
        .unwrap();
    assert_eq!(stopped["was_running"], true);
    assert!(runner.called(&[
        "device",
        "process",
        "terminate",
        "--device",
        IPHONE,
        "--pid",
        "812"
    ]));
    let idle = backend
        .action(
            &id,
            &DeviceAction::Terminate {
                app: "com.example.second".into(),
            },
        )
        .unwrap();
    assert_eq!(idle["was_running"], false);
    assert_eq!(
        backend
            .action(
                &id,
                &DeviceAction::Terminate {
                    app: "com.example.none".into()
                }
            )
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );

    backend
        .action(
            &id,
            &DeviceAction::Uninstall {
                app: "com.example.first".into(),
            },
        )
        .unwrap();
    assert!(runner.called(&[
        "device",
        "uninstall",
        "app",
        "--device",
        IPHONE,
        "com.example.first"
    ]));

    backend.open_url(&id, "https://example.com").unwrap();
    assert!(runner.called(&["device", "process", "openURL"]));

    let dir = std::env::temp_dir().join(format!("socode-ios-device-test-{}", std::process::id()));
    let app = dir.join("Built.app");
    std::fs::create_dir_all(&app).unwrap();
    backend.install(&id, &app, false).unwrap();
    assert!(runner.called(&["device", "install", "app", "--device", IPHONE]));
    assert_eq!(
        backend
            .install(&id, &dir.join("Built.apk"), false)
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    std::fs::remove_dir_all(&dir).unwrap();

    for action in [
        DeviceAction::FrontmostApp,
        DeviceAction::MemoryWarning,
        DeviceAction::RepairInput,
    ] {
        assert_eq!(
            backend.action(&id, &action).unwrap_err().code,
            ErrorCode::Unsupported
        );
    }
}

#[test]
fn info_and_screenshot_fallback() {
    let (backend, _, _) = backend("localNetwork");
    let id = iphone();
    let info = backend.info(&id).unwrap();
    assert_eq!(info["name"], "Test iPhone");
    assert_eq!(info["model"], "iPhone 16 Pro");
    assert_eq!(info["connection"], "network");
    assert_eq!(info["locked"], true);
    assert_eq!(info["screen"], SCREEN_NEEDS_CABLE);
    let image = backend.screenshot(&id).unwrap();
    assert_eq!((image.width, image.height), (1206, 2622));
    assert_eq!(image.mime, "image/png");
}

#[test]
fn unavailable_devices_refuse_sessions() {
    let (backend, _, _) = backend("");
    let devices = backend.list_devices().unwrap();
    assert_eq!(devices[0].state, DeviceState::Unavailable);
    assert_eq!(backend.running_device_ids(), Some(vec![]));
    let error = backend.start_session(&iphone()).unwrap_err();
    assert_eq!(error.code, ErrorCode::DeviceUnavailable);
    assert!(error.message.starts_with("Test iPhone: "));
}

/// Read-only checks against the real devicectl and AVFoundation: lists
/// paired devices, reads each one's details, and lists the capture
/// devices. Run with `--ignored` on a Mac with Xcode.
#[test]
#[ignore]
fn real_devicectl_read_only() {
    let backend = IosDeviceBackend::default();
    let devices = backend.list_devices().unwrap();
    eprintln!("{} physical device(s)", devices.len());
    for device in &devices {
        eprintln!(
            "  {:?} {:?} {:?} {:?}",
            device.kind, device.state, device.os_version, device.form_factor
        );
        if device.is_available() {
            match backend.info(&device.id) {
                Ok(info) => eprintln!(
                    "  info: connection {} locked {}",
                    info["connection"], info["locked"]
                ),
                Err(error) => eprintln!("  info failed: {error}"),
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let found = super::capture::list_capture_devices().unwrap();
        eprintln!("{} muxed capture device(s)", found.len());
        for device in found {
            eprintln!("  model {:?}", device.model_id);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn capture_device_is_picked_by_udid_or_as_the_only_ios_screen() {
    use super::capture::{pick_capture_device, CaptureDeviceInfo};
    let info = |id: &str, model: &str| CaptureDeviceInfo {
        unique_id: id.into(),
        name: "Test iPhone".into(),
        model_id: model.into(),
    };
    let udid = "00008140-0000000000000001";
    // macOS 27 names the screen with a UUID of its own: the only iOS screen wins.
    let one = [
        info("CAPTURE-CARD", "UVC Camera"),
        info("11111111-2222-4333-8444-555555555555", "iOS Device"),
    ];
    assert_eq!(pick_capture_device(&one, udid), Some(1));
    // A unique id that is the UDID wins over other iOS screens.
    let two = [
        info("11111111-2222-4333-8444-555555555555", "iOS Device"),
        info("000081400000000000000001", "iOS Device"),
    ];
    assert_eq!(pick_capture_device(&two, udid), Some(1));
    // Two iOS screens and no UDID match: ambiguous.
    let ambiguous = [
        info("11111111-2222-4333-8444-555555555555", "iOS Device"),
        info("66666666-7777-4888-8999-AAAAAAAAAAAA", "iOS Device"),
    ];
    assert_eq!(pick_capture_device(&ambiguous, udid), None);
    assert_eq!(pick_capture_device(&[], udid), None);
}
