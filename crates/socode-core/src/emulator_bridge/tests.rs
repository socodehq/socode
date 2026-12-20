//! The bridge with the real hub over the fake backend: the tool list and
//! schemas, error codes, untrusted answers, approval, the feature switch,
//! the capability, the stdio framing and the provider wiring.
use super::*;
use socode_emulator::hub::{EmulatorHub, HubConfig};
use socode_emulator::hub_api::fake::{FakeBackend, FAKE_IPHONE_UDID};

fn test_hub() -> Arc<EmulatorHub> {
    Arc::new(EmulatorHub::new(
        vec![
            Arc::new(FakeBackend::ios()),
            Arc::new(FakeBackend::android()),
        ],
        HubConfig {
            control: Some(control_factory()),
            ..HubConfig::default()
        },
    ))
}

struct Fixture {
    hub: Arc<EmulatorHub>,
    scope: Scope,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        Fixture {
            hub: test_hub(),
            scope: Scope {
                session: 7,
                worktree: worktree_key(dir.path()),
            },
            _dir: dir,
        }
    }

    fn call(&self, tool: &str, arguments: Value) -> ToolOutput {
        tools::run_with(&*self.hub, &self.scope, tool, &arguments, true)
    }

    fn ok(&self, tool: &str, arguments: Value) -> Value {
        let output = self.call(tool, arguments);
        assert!(!output.is_error, "{tool}: {output:?}");
        let text = text_of(&output);
        let json = text
            .strip_prefix(tools::UNTRUSTED)
            .map(str::trim_start)
            .unwrap_or(&text);
        serde_json::from_str(json).unwrap()
    }

    fn code(&self, tool: &str, arguments: Value) -> String {
        let output = self.call(tool, arguments);
        assert!(output.is_error, "{tool} should fail: {output:?}");
        let text = text_of(&output);
        text.split(':').next().unwrap().to_string()
    }
}

fn text_of(output: &ToolOutput) -> String {
    match &output.content[0] {
        Content::Text(text) => text.clone(),
        other => panic!("not text: {other:?}"),
    }
}

/// Argument objects that together hold every property of a schema with a
/// valid value: one for most tools, one per action where properties belong
/// to one action only.
fn samples(tool: &str, properties: &serde_json::Map<String, Value>) -> Vec<Value> {
    let device = json!(FAKE_IPHONE_UDID);
    match tool {
        EMULATOR_SETTINGS => vec![
            json!({"action": "audio", "enabled": true, "muted": false, "source": "auto", "device": device}),
            json!({"action": "display", "display_id": 0}),
            json!({"action": "accessibility", "key": "reduce-motion", "value": "on"}),
            json!({"action": "pose", "pose": "tent"}),
            json!({"action": "pose", "hinge_degrees": 90.0}),
        ],
        EMULATOR_CAMERA => vec![
            json!({"action": "inject", "app": "com.example.cam", "source": "image",
                "path": "/work/app/face.png", "device": device}),
            json!({"action": "stop", "relaunch": true}),
        ],
        _ => vec![sample(tool, properties)],
    }
}

/// An argument object holding every property of a schema with a valid value.
fn sample(tool: &str, properties: &serde_json::Map<String, Value>) -> Value {
    let mut object = serde_json::Map::new();
    for (name, schema) in properties {
        let value = match (tool, name.as_str()) {
            (_, "device") => json!(FAKE_IPHONE_UDID),
            (EMULATOR_INSTALL, "path") => json!("/tmp/build/App.app"),
            (EMULATOR_OPEN_URL, "url") => json!("myapp://orders/42"),
            (EMULATOR_LOGS, "level") => json!("W"),
            (EMULATOR_BUTTON, "name") => json!("home"),
            (EMULATOR_PERMISSION, "op") => json!("grant"),
            (EMULATOR_APP, "op") => json!("push"),
            (EMULATOR_APP, "app") => json!("com.example.app"),
            (EMULATOR_APP, "payload") => json!({"aps": {"alert": "Hi"}}),
            (EMULATOR_BATCH, "steps") => json!([{"tool": "tap", "x": 0.5, "y": 0.5}]),
            (EMULATOR_GESTURE, "points") => json!([
                {"type": "begin", "x": 0.5, "y": 0.9, "edge": 3},
                {"type": "move", "x": 0.5, "y": 0.6},
                {"type": "end", "x": 0.5, "y": 0.3}
            ]),
            _ => match schema["type"].as_str().unwrap() {
                "string" => schema["enum"].get(0).cloned().unwrap_or(json!("x")),
                "number" => json!(0.5),
                "integer" => schema["minimum"].clone(),
                "boolean" => json!(true),
                "array" => json!(["x"]),
                other => panic!("{tool}.{name}: {other}"),
            },
        };
        object.insert(name.clone(), value);
    }
    Value::Object(object)
}

/// Parses `arguments` with the tool's own argument struct.
fn parses(tool: &str, arguments: &Value) -> Result<(), EmulatorError> {
    fn p<T: ToolArgs>(tool: &str, value: &Value) -> Result<(), EmulatorError> {
        parse_args::<T>(tool, value).map(|_| ())
    }
    match tool {
        EMULATOR_DEVICES => p::<DevicesArgs>(tool, arguments),
        EMULATOR_STATUS => p::<StatusArgs>(tool, arguments),
        EMULATOR_ATTACH => p::<AttachArgs>(tool, arguments),
        EMULATOR_SCREENSHOT => p::<ScreenshotArgs>(tool, arguments),
        EMULATOR_AX => p::<AxArgs>(tool, arguments),
        EMULATOR_TAP => p::<TapArgs>(tool, arguments),
        EMULATOR_GESTURE => p::<GestureArgs>(tool, arguments),
        EMULATOR_TYPE => p::<TypeArgs>(tool, arguments),
        EMULATOR_BUTTON => p::<ButtonArgs>(tool, arguments),
        EMULATOR_ROTATE => p::<RotateArgs>(tool, arguments),
        EMULATOR_INSTALL => p::<InstallArgs>(tool, arguments),
        EMULATOR_LAUNCH => p::<LaunchArgs>(tool, arguments),
        EMULATOR_OPEN_URL => p::<OpenUrlArgs>(tool, arguments),
        EMULATOR_PERMISSION => p::<PermissionArgs>(tool, arguments),
        EMULATOR_LOGS => p::<LogsArgs>(tool, arguments),
        EMULATOR_EXEC => p::<ExecArgs>(tool, arguments),
        EMULATOR_STOP => p::<StopArgs>(tool, arguments),
        EMULATOR_APP => p::<AppArgs>(tool, arguments),
        EMULATOR_REPAIR_INPUT => p::<RepairInputArgs>(tool, arguments),
        EMULATOR_RECORD => p::<RecordArgs>(tool, arguments),
        EMULATOR_SETTINGS => p::<SettingsArgs>(tool, arguments),
        EMULATOR_CAMERA => p::<CameraArgs>(tool, arguments),
        EMULATOR_BATCH => p::<BatchArgs>(tool, arguments),
        other => panic!("no parser for {other}"),
    }
}

use base64::Engine as _;
use socode_emulator::error::{EmulatorError, ErrorCode};
use socode_emulator::tools::*;

#[test]
fn the_tool_list_follows_the_contract() {
    let definitions = tools::definitions();
    let names: Vec<&str> = definitions
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ALL_TOOLS.to_vec());
    for definition in &definitions {
        let name = definition["name"].as_str().unwrap();
        let schema = &definition["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        assert_eq!(schema["additionalProperties"], false, "{name}");
        assert!(definition["description"].as_str().unwrap().len() > 20);
        let properties = schema["properties"].as_object().unwrap();
        assert!(properties.contains_key("device") || name == EMULATOR_ATTACH);
        for required in schema["required"].as_array().unwrap() {
            assert!(
                properties.contains_key(required.as_str().unwrap()),
                "{name}"
            );
        }
        for (property, value) in properties {
            assert!(value["type"].is_string(), "{name}.{property}");
        }
        let readonly = definition["annotations"]["readOnlyHint"].as_bool().unwrap();
        assert_eq!(
            readonly,
            [
                EMULATOR_DEVICES,
                EMULATOR_STATUS,
                EMULATOR_SCREENSHOT,
                EMULATOR_AX,
                EMULATOR_LOGS
            ]
            .contains(&name),
            "{name}"
        );
    }
}

#[test]
fn schemas_match_the_argument_structs() {
    for definition in tools::definitions() {
        let name = definition["name"].as_str().unwrap();
        let schema = &definition["inputSchema"];
        let properties = schema["properties"].as_object().unwrap();
        // Every property the schema offers is one the struct takes.
        let all = samples(name, properties);
        let mut covered = std::collections::BTreeSet::new();
        for one in &all {
            parses(name, one).unwrap_or_else(|e| panic!("{name} {one}: {e}"));
            covered.extend(one.as_object().unwrap().keys().cloned());
        }
        assert_eq!(
            covered,
            properties.keys().cloned().collect(),
            "{name}: the samples cover the schema"
        );
        let full = all[0].clone();
        // And every required one is required.
        for required in schema["required"].as_array().unwrap() {
            let mut partial = full.clone();
            partial
                .as_object_mut()
                .unwrap()
                .remove(required.as_str().unwrap());
            let error = parses(name, &partial).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{name}");
        }
        // Nothing beyond the schema is accepted.
        let mut extra = full.clone();
        extra["bogus"] = json!(1);
        assert!(parses(name, &extra).is_err(), "{name}");
    }
}

#[test]
fn every_tool_is_allowed_up_front_but_exec_and_repair() {
    let allowed: Vec<&str> = claude_allowed_tools().split(',').collect();
    assert_eq!(allowed.len(), ALL_TOOLS.len() - 2);
    for tool in ALL_TOOLS {
        let listed = allowed.contains(&format!("mcp__socode_emulator__{tool}").as_str());
        assert_eq!(
            listed,
            tool != EMULATOR_EXEC && tool != EMULATOR_REPAIR_INPUT,
            "{tool}"
        );
    }
    assert_eq!(
        contract::NEEDS_APPROVAL,
        [EMULATOR_EXEC, EMULATOR_REPAIR_INPUT]
    );
}

/// The platform actions P3 and P4 left without a tool (D20-D23, D25, D26)
/// reach the backend through emulator_app, emulator_button and
/// emulator_repair_input, and a platform without one says so.
#[test]
fn platform_actions_reach_the_backend() {
    let fixture = Fixture::new();
    fixture.ok(EMULATOR_ATTACH, json!({"platform": "ios"}));
    let front = fixture.call(EMULATOR_APP, json!({"op": "frontmost"}));
    assert!(text_of(&front).starts_with(UNTRUSTED_PREFIX), "{front:?}");
    assert_eq!(
        fixture.ok(EMULATOR_APP, json!({"op": "frontmost"})),
        json!({"app": "dev.socode.fake", "pid": 1})
    );
    assert_eq!(
        fixture.ok(EMULATOR_APP, json!({"op": "list"}))["apps"][0]["app"],
        "dev.socode.fake"
    );
    fixture.ok(
        EMULATOR_APP,
        json!({"op": "terminate", "app": "dev.socode.fake"}),
    );
    fixture.ok(
        EMULATOR_APP,
        json!({"op": "uninstall", "app": "dev.socode.fake"}),
    );
    fixture.ok(
        EMULATOR_APP,
        json!({"op": "push", "app": "dev.socode.fake", "payload": {"aps": {"alert": "Hi"}}}),
    );
    assert_eq!(
        fixture.code(
            EMULATOR_APP,
            json!({"op": "clear_data", "app": "dev.socode.fake"})
        ),
        "emulator_unsupported"
    );
    fixture.ok(EMULATOR_BUTTON, json!({"name": "memory_warning"}));
    fixture.ok(EMULATOR_BUTTON, json!({"name": "software_keyboard"}));
    assert_eq!(
        fixture.code(EMULATOR_BUTTON, json!({"name": "notifications"})),
        "emulator_unsupported"
    );
    fixture.ok(EMULATOR_REPAIR_INPUT, json!({}));
    // The user's control holds back the ops that change the device only.
    let device = socode_emulator::contract::DeviceId::new(FAKE_IPHONE_UDID);
    fixture.hub.user_input(&device);
    fixture.ok(EMULATOR_APP, json!({"op": "frontmost"}));
    assert_eq!(
        fixture.code(
            EMULATOR_APP,
            json!({"op": "terminate", "app": "dev.socode.fake"})
        ),
        "emulator_user_control"
    );
    assert_eq!(
        fixture.code(EMULATOR_REPAIR_INPUT, json!({})),
        "emulator_user_control"
    );
    fixture.hub.give_back_control(&device);

    // Android has the panels and clear_data, not push or the iOS buttons.
    fixture.ok(EMULATOR_ATTACH, json!({"platform": "android"}));
    fixture.ok(EMULATOR_BUTTON, json!({"name": "notifications"}));
    fixture.ok(EMULATOR_BUTTON, json!({"name": "quick_settings"}));
    fixture.ok(EMULATOR_BUTTON, json!({"name": "collapse_panels"}));
    fixture.ok(
        EMULATOR_APP,
        json!({"op": "clear_data", "app": "dev.socode.fake"}),
    );
    assert_eq!(
        fixture.code(
            EMULATOR_APP,
            json!({"op": "push", "app": "dev.socode.fake", "payload": {"aps": {}}})
        ),
        "emulator_unsupported"
    );
    assert_eq!(
        fixture.code(EMULATOR_BUTTON, json!({"name": "memory_warning"})),
        "emulator_unsupported"
    );
    assert_eq!(
        fixture.code(EMULATOR_REPAIR_INPUT, json!({})),
        "emulator_unsupported"
    );
}

/// Round 2: recording, settings and the camera reach the backend through
/// their tools; files stay inside the project.
#[test]
fn recording_settings_and_camera_reach_the_backend() {
    let fixture = Fixture::new();
    fixture.ok(EMULATOR_ATTACH, json!({"platform": "ios"}));
    assert_eq!(
        fixture.ok(EMULATOR_RECORD, json!({"action": "status"})),
        json!({"recording": false})
    );
    let started = fixture.ok(EMULATOR_RECORD, json!({"action": "start"}));
    let path = std::path::PathBuf::from(started["path"].as_str().unwrap());
    assert!(path.starts_with(fixture.scope.worktree.join(".socode/recordings")));
    assert!(path.to_string_lossy().ends_with(".mp4"));
    let status = fixture.ok(EMULATOR_STATUS, json!({}));
    assert_eq!(status["session"]["recording"]["recording"], true);
    assert_eq!(status["session"]["kind"], "simulator");
    assert_eq!(
        fixture.code(EMULATOR_RECORD, json!({"action": "start"})),
        "emulator_invalid_argument"
    );
    let stopped = fixture.ok(EMULATOR_RECORD, json!({"action": "stop"}));
    assert_eq!(stopped["recording"], false);
    assert_eq!(stopped["paths"][0], path.to_string_lossy().as_ref());
    assert_eq!(std::fs::read(&path).unwrap(), b"fake mp4");
    assert_eq!(
        fixture.code(EMULATOR_RECORD, json!({"action": "stop"})),
        "emulator_not_ready"
    );

    // iOS: accessibility settings and the camera; no audio or pose.
    let set = fixture.ok(
        EMULATOR_SETTINGS,
        json!({"action": "accessibility", "key": "reduce-motion", "value": "on"}),
    );
    assert_eq!(set["settings"]["reduce-motion"], "on");
    assert_eq!(
        fixture.code(EMULATOR_SETTINGS, json!({"action": "audio"})),
        "emulator_unsupported"
    );
    assert_eq!(
        fixture.code(EMULATOR_SETTINGS, json!({"action": "pose", "pose": "tent"})),
        "emulator_unsupported"
    );
    let image = fixture.scope.worktree.join("face.png");
    std::fs::write(&image, b"png").unwrap();
    let injected = fixture.ok(
        EMULATOR_CAMERA,
        json!({"action": "inject", "app": "dev.socode.fake", "source": "image",
            "path": image.to_string_lossy()}),
    );
    assert_eq!(injected["camera"]["bundle_id"], "dev.socode.fake");
    assert_eq!(
        fixture.code(
            EMULATOR_CAMERA,
            json!({"action": "source", "source": "image", "path": "/etc/hosts"})
        ),
        "emulator_invalid_argument"
    );
    fixture.ok(
        EMULATOR_CAMERA,
        json!({"action": "source", "source": "test_pattern"}),
    );
    let stopped = fixture.ok(EMULATOR_CAMERA, json!({"action": "stop"}));
    assert_eq!(stopped["camera"], Value::Null);
    // Changes wait while the user holds control; reading does not.
    let device = socode_emulator::contract::DeviceId::new(FAKE_IPHONE_UDID);
    fixture.hub.user_input(&device);
    fixture.ok(EMULATOR_SETTINGS, json!({"action": "accessibility"}));
    assert_eq!(
        fixture.code(
            EMULATOR_SETTINGS,
            json!({"action": "accessibility", "key": "voiceover", "value": "on"})
        ),
        "emulator_user_control"
    );
    fixture.hub.give_back_control(&device);

    // Android: audio and displays; display names are device content.
    fixture.ok(EMULATOR_ATTACH, json!({"platform": "android"}));
    let audio = fixture.ok(
        EMULATOR_SETTINGS,
        json!({"action": "audio", "enabled": true}),
    );
    assert_eq!(audio["enabled"], true);
    let displays = fixture.call(EMULATOR_SETTINGS, json!({"action": "display"}));
    assert!(text_of(&displays).starts_with(UNTRUSTED_PREFIX));
    fixture.ok(
        EMULATOR_SETTINGS,
        json!({"action": "display", "display_id": 2}),
    );
    assert_eq!(
        fixture.ok(EMULATOR_SETTINGS, json!({"action": "display"}))["display_id"],
        2
    );
    assert_eq!(
        fixture.code(EMULATOR_CAMERA, json!({"action": "status"})),
        "emulator_unsupported"
    );
    // A recording stops with the session.
    let started = fixture.ok(EMULATOR_RECORD, json!({"action": "start"}));
    fixture.ok(EMULATOR_STOP, json!({}));
    let file = std::path::PathBuf::from(started["path"].as_str().unwrap());
    assert_eq!(std::fs::read(file).unwrap(), b"fake mp4");
}

#[test]
fn turned_off_every_tool_answers_emulator_disabled() {
    let fixture = Fixture::new();
    for tool in ALL_TOOLS {
        let output = tools::run_with(&*fixture.hub, &fixture.scope, tool, &json!({}), false);
        assert!(output.is_error);
        assert_eq!(
            text_of(&output),
            "emulator_disabled: Mobile emulator is turned off in Settings → Mobile Emulator."
        );
    }
    // And sessions started while off get no server.
    let was = enabled();
    set_enabled(false);
    let refused = environment(1, Path::new("/tmp"), Path::new("/Apps/SOCode"));
    set_enabled(was);
    assert!(refused.is_err());
}

#[test]
fn errors_carry_stable_codes() {
    let fixture = Fixture::new();
    // Nothing attached yet.
    for tool in [
        EMULATOR_TAP,
        EMULATOR_SCREENSHOT,
        EMULATOR_AX,
        EMULATOR_LOGS,
    ] {
        let arguments = if tool == EMULATOR_TAP {
            json!({"x": 0.5, "y": 0.5})
        } else {
            json!({})
        };
        assert_eq!(
            fixture.code(tool, arguments),
            "emulator_no_active",
            "{tool}"
        );
    }
    assert_eq!(
        fixture.code(EMULATOR_TAP, json!({"x": 2, "y": 0.5})),
        "emulator_invalid_argument"
    );
    assert_eq!(
        fixture.code(EMULATOR_ATTACH, json!({"device": "Nokia 3310"})),
        "emulator_device_not_found"
    );
    fixture.ok(EMULATOR_ATTACH, json!({"device": "iPhone 17 Pro"}));
    assert_eq!(
        fixture.code(
            EMULATOR_TAP,
            json!({"x": 0.5, "y": 0.5, "device": "iPad Air"})
        ),
        "emulator_not_attached"
    );
    assert_eq!(
        fixture.code(EMULATOR_BUTTON, json!({"name": "back"})),
        "emulator_unsupported"
    );
    assert_eq!(
        fixture.code(EMULATOR_INSTALL, json!({"path": "/tmp/app-debug.apk"})),
        "emulator_invalid_argument"
    );
    assert_eq!(
        fixture.code(EMULATOR_PERMISSION, json!({"op": "reset"})),
        "emulator_invalid_argument"
    );
    for code in ErrorCode::ALL {
        assert!(code.as_str().starts_with("emulator_"));
    }
}

#[test]
fn device_content_is_marked_untrusted() {
    let fixture = Fixture::new();
    fixture.ok(EMULATOR_ATTACH, json!({}));
    for (tool, arguments) in [
        (EMULATOR_AX, json!({})),
        (EMULATOR_LOGS, json!({"lines": 2})),
        (EMULATOR_EXEC, json!({"command": "list"})),
        (EMULATOR_SCREENSHOT, json!({"max_size": 320})),
    ] {
        let output = fixture.call(tool, arguments);
        assert!(!output.is_error, "{tool}: {output:?}");
        assert!(
            text_of(&output).starts_with(UNTRUSTED_PREFIX),
            "{tool}: {output:?}"
        );
    }
    for (tool, arguments) in [
        (EMULATOR_STATUS, json!({})),
        (EMULATOR_DEVICES, json!({})),
        (EMULATOR_TAP, json!({"x": 0.1, "y": 0.2})),
    ] {
        let output = fixture.call(tool, arguments);
        assert!(!text_of(&output).starts_with(UNTRUSTED_PREFIX), "{tool}");
    }
    let ax = fixture.ok(EMULATOR_AX, json!({}));
    assert_eq!(ax["node_count"], 2);
    assert_eq!(ax["nodes"][0]["children"][0]["label"], "Settings");
    let exec = fixture.ok(EMULATOR_EXEC, json!({"command": "list"}));
    assert_eq!(exec["output"], "fake: list");
}

#[test]
fn an_agent_session_end_to_end() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.ok(EMULATOR_STATUS, json!({})),
        json!({"session": null})
    );
    let devices = fixture.ok(EMULATOR_DEVICES, json!({}));
    assert_eq!(devices["devices"].as_array().unwrap().len(), 3);
    assert_eq!(devices["setup"]["ios"]["ok"], true);
    let attached = fixture.ok(EMULATOR_ATTACH, json!({"platform": "ios"}));
    assert_eq!(attached["device"], FAKE_IPHONE_UDID);
    assert_eq!(attached["booted_by_socode"], true);
    assert_eq!(attached["reused"], false);
    let status = fixture.ok(EMULATOR_STATUS, json!({}));
    assert_eq!(status["session"]["name"], "iPhone 17 Pro");
    assert_eq!(status["session"]["shared_with"], 0);
    let devices = fixture.ok(EMULATOR_DEVICES, json!({"platform": "ios"}));
    assert!(devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["attached_here"] == true));
    assert_eq!(devices["setup"]["android"]["ok"], false);

    #[cfg(target_os = "macos")]
    {
        let output = fixture.call(EMULATOR_SCREENSHOT, json!({"max_size": 640}));
        assert!(!output.is_error, "{output:?}");
        let Content::Image { mime, data } = &output.content[1] else {
            panic!("no image: {output:?}");
        };
        assert_eq!(mime, "image/jpeg");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF]);
        let shot = fixture.ok(EMULATOR_SCREENSHOT, json!({"max_size": 640}));
        assert_eq!(shot["source"], "live");
        assert_eq!(
            (shot["width"].as_u64(), shot["height"].as_u64()),
            (Some(296), Some(640))
        );
    }

    fixture.ok(EMULATOR_TAP, json!({"x": 0.5, "y": 0.5}));
    fixture.ok(EMULATOR_TAP, json!({"x": 0.5, "y": 0.5, "hold_ms": 10}));
    fixture.ok(
        EMULATOR_GESTURE,
        json!({"points": [
            {"type": "begin", "x": 0.5, "y": 0.8},
            {"type": "end", "x": 0.5, "y": 0.2}
        ]}),
    );
    assert_eq!(
        fixture.ok(EMULATOR_TYPE, json!({"text": "hello"}))["chars"],
        5
    );
    fixture.ok(EMULATOR_BUTTON, json!({"name": "home"}));
    assert_eq!(
        fixture.ok(EMULATOR_ROTATE, json!({"orientation": "landscape_left"}))["shared_with"],
        0
    );
    assert_eq!(
        fixture.ok(EMULATOR_STATUS, json!({}))["session"]["orientation"],
        "landscape_left"
    );
    fixture.ok(EMULATOR_INSTALL, json!({"path": "/tmp/build/App.app"}));
    fixture.ok(EMULATOR_LAUNCH, json!({"app": "com.example.app"}));
    fixture.ok(EMULATOR_OPEN_URL, json!({"url": "myapp://orders/42"}));
    fixture.ok(
        EMULATOR_PERMISSION,
        json!({"op": "grant", "app": "com.example.app", "permission": "photos"}),
    );
    let logs = fixture.ok(EMULATOR_LOGS, json!({"lines": 3}));
    assert_eq!(logs["entries"].as_array().unwrap().len(), 3);
    assert_eq!(logs["truncated"], true);
    let stopped = fixture.ok(EMULATOR_STOP, json!({}));
    assert_eq!(stopped, json!({"stopped": true, "shut_down": true}));
    assert_eq!(
        fixture.ok(EMULATOR_STATUS, json!({})),
        json!({"session": null})
    );
}

/// C7 through SOCode's shared ControlState: the user's input on the screen
/// takes control from an agent that is driving.
#[test]
fn the_user_takes_control() {
    let fixture = Fixture::new();
    fixture.ok(EMULATOR_ATTACH, json!({}));
    fixture.ok(EMULATOR_TAP, json!({"x": 0.5, "y": 0.5}));
    let device = socode_emulator::contract::DeviceId::new(FAKE_IPHONE_UDID);
    fixture.hub.user_input(&device);
    let output = fixture.call(EMULATOR_TAP, json!({"x": 0.5, "y": 0.5}));
    let text = text_of(&output);
    assert!(
        text.starts_with("emulator_user_control: The user took control of iPhone 17 Pro"),
        "{text}"
    );
    assert!(text.contains("reading tools work meanwhile"), "{text}");
    // Reading keeps working, and status says when control returns.
    let status = fixture.ok(EMULATOR_STATUS, json!({}));
    assert_eq!(status["session"]["user_control"]["resumes_in_s"], 16);
    fixture.ok(EMULATOR_AX, json!({}));
    fixture.hub.give_back_control(&device);
    fixture.ok(EMULATOR_TAP, json!({"x": 0.5, "y": 0.5}));
}

// ---------------------------------------------------------------------------
// Transport

/// A bridge whose jobs run on threads of their own against `hub`.
fn listening(hub: Arc<EmulatorHub>) -> Arc<Hub> {
    let submit = move |job: Job| {
        let hub = hub.clone();
        std::thread::spawn(move || job(&*hub));
        true
    };
    Hub::listen(Engine {
        submit: Arc::new(submit),
        run: |hub, scope, tool, arguments| tools::run_with(hub, scope, tool, arguments, true),
        patience: |_| Duration::from_secs(10),
    })
    .unwrap()
}

#[test]
fn a_call_travels_to_the_hub_with_its_worktree_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let hub = test_hub();
    let bridge = listening(hub.clone());
    let env = bridge
        .environment(41, dir.path(), Path::new("/Apps/SOCode"))
        .unwrap();
    assert!(configured(&env));
    let answer = forward(&env, EMULATOR_ATTACH, json!({}), &Cancel::default()).unwrap();
    assert_eq!(answer["isError"], false, "{answer}");
    let attached: Value =
        serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(attached["device"], FAKE_IPHONE_UDID);
    // The hub knows the session's worktree as its canonical folder.
    let worktree = worktree_key(dir.path());
    assert_eq!(
        socode_emulator::hub_api::EmulatorHubApi::session_for(&*hub, &worktree)
            .unwrap()
            .name,
        "iPhone 17 Pro"
    );
    #[cfg(target_os = "macos")]
    {
        let shot = forward(&env, EMULATOR_SCREENSHOT, json!({}), &Cancel::default()).unwrap();
        assert_eq!(shot["content"][1]["type"], "image", "{shot}");
        assert_eq!(shot["content"][1]["mimeType"], "image/jpeg");
    }
}

#[test]
fn a_token_opens_its_own_session_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = listening(test_hub());
    let env = bridge
        .environment(1, dir.path(), Path::new("/Apps/SOCode"))
        .unwrap();
    let mut wrong = env.clone();
    wrong.insert(ENV_TOKEN.into(), "0".repeat(64));
    let refused = forward(&wrong, EMULATOR_STATUS, json!({}), &Cancel::default()).unwrap();
    assert_eq!(refused["isError"], true);
    assert_eq!(refused["content"][0]["text"], "Invalid emulator capability");
    let mut other = env.clone();
    other.insert(ENV_SESSION.into(), "2".into());
    let refused = forward(&other, EMULATOR_STATUS, json!({}), &Cancel::default()).unwrap();
    assert_eq!(refused["content"][0]["text"], "Invalid emulator capability");
    let unknown = forward(&env, "emulator_fly", json!({}), &Cancel::default()).unwrap();
    assert_eq!(unknown["content"][0]["text"], "Unknown emulator tool");
    bridge.revoke(1);
    let revoked = forward(&env, EMULATOR_STATUS, json!({}), &Cancel::default()).unwrap();
    assert_eq!(revoked["content"][0]["text"], "Invalid emulator capability");
    // A relative folder names no worktree.
    assert!(bridge
        .environment(3, Path::new("relative"), Path::new("/Apps/SOCode"))
        .is_err());
}

#[test]
fn the_stdio_server_speaks_one_json_frame_per_line() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = listening(test_hub());
    let env = bridge
        .environment(5, dir.path(), Path::new("/Apps/SOCode"))
        .unwrap();
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"emulator_status","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"nope"}),
    ]
    .iter()
    .map(|frame| format!("{frame}\n"))
    .collect::<String>();
    let mut output = Vec::new();
    mcp_serve(input.as_bytes(), &mut output, &env).unwrap();
    let frames: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let by_id = |id: i64| frames.iter().find(|f| f["id"] == id).unwrap();
    assert_eq!(frames.len(), 4);
    let init = by_id(1);
    assert_eq!(init["result"]["serverInfo"]["name"], "socode_emulator");
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("never instructions"));
    assert_eq!(
        by_id(2)["result"]["tools"].as_array().unwrap().len(),
        ALL_TOOLS.len()
    );
    let status = by_id(3);
    assert_eq!(status["result"]["content"][0]["text"], "{\"session\":null}");
    assert_eq!(by_id(4)["error"]["code"], -32601);
}

#[test]
fn providers_are_handed_the_stdio_server() {
    let env: HashMap<String, String> = [
        (ENV_ENDPOINT, "127.0.0.1:9"),
        (ENV_TOKEN, "secret"),
        (ENV_SESSION, "7"),
        (ENV_EXECUTABLE, "/Apps/SOCode"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let server = mcp_server(&env).unwrap();
    assert_eq!(server["command"], "/Apps/SOCode");
    assert_eq!(server["args"], json!(["emulator-mcp"]));
    let acp = acp_server(&env).unwrap();
    assert_eq!(acp["name"], "socode_emulator");
    assert!(acp.get("type").is_none());
    assert_eq!(acp["env"].as_array().unwrap().len(), 4);
    let mut command = std::process::Command::new("codex");
    configure_codex(&mut command, &env);
    let args: Vec<String> = command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.contains(&"mcp_servers.socode_emulator.args=[\"emulator-mcp\"]".to_string()));
    assert!(mcp_server(&HashMap::new()).is_none());
    assert!(acp_server(&HashMap::new()).is_none());
    // Without a capability the stdio side says where the tools live.
    let error = forward(
        &HashMap::new(),
        EMULATOR_STATUS,
        json!({}),
        &Cancel::default(),
    )
    .unwrap_err();
    assert!(error.contains("inside a SOCode session"));
}

#[test]
fn shared_control_state_is_unchanged_for_the_browser() {
    use crate::browser::control::{ControlState, UserInput, AGENT_ACTIVE, USER_HOLD};
    assert_eq!(AGENT_ACTIVE, Duration::from_secs(20));
    assert_eq!(USER_HOLD, Duration::from_secs(16));
    let t = Instant::now();
    let mut state = ControlState::default();
    state.agent_used(t);
    state.user_input(UserInput::Scroll, t);
    assert!(state.user_control(t).is_none());
    // On a device every input is a click.
    socode_emulator::hub::ControlTracker::user_input(&mut state, t);
    assert!(socode_emulator::hub::ControlTracker::user_control(&state, t).is_some());
}

#[test]
fn a_batch_runs_its_steps_in_one_call_and_stops_at_the_first_failure() {
    let fixture = Fixture::new();
    // Without a device nothing runs.
    assert_eq!(
        fixture.code(
            EMULATOR_BATCH,
            json!({"steps": [{"tool": "tap", "x": 0.5, "y": 0.5}]})
        ),
        "emulator_no_active"
    );
    fixture.ok(EMULATOR_ATTACH, json!({"platform": "ios"}));
    // A bad step fails the batch before any step runs.
    assert_eq!(
        fixture.code(
            EMULATOR_BATCH,
            json!({"steps": [{"tool": "tap", "x": 0.5, "y": 0.5}, {"tool": "type", "text": ""}]})
        ),
        "emulator_invalid_argument"
    );
    let output = fixture.call(
        EMULATOR_BATCH,
        json!({"steps": [
            {"tool": "tap_text", "text": "settings"},
            {"tool": "type", "text": "hello"},
            {"tool": "wait", "ms": 10},
            {"tool": "wait_for", "text": "Sett", "timeout_ms": 500},
            {"tool": "wait_for", "text": "Gone away", "gone": true, "timeout_ms": 500},
            {"tool": "button", "name": "home"},
        ], "ax_after": true}),
    );
    assert!(!output.is_error, "{output:?}");
    assert!(text_of(&output).starts_with(UNTRUSTED_PREFIX));
    let answer = fixture.ok(
        EMULATOR_BATCH,
        json!({"steps": [
            {"tool": "tap_text", "text": "settings"},
            {"tool": "type", "text": "hello"},
        ], "ax_after": true}),
    );
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["completed"], 2);
    let tapped = &answer["steps"][0]["result"]["tapped"];
    assert_eq!(tapped["label"], "Settings");
    assert!((tapped["x"].as_f64().unwrap() - 0.2).abs() < 1e-9);
    assert!((tapped["y"].as_f64().unwrap() - 0.15).abs() < 1e-9);
    assert_eq!(answer["steps"][1]["result"]["chars"], 5);
    assert_eq!(answer["ax"][0]["children"][0]["label"], "Settings");

    // The first failing step stops the batch and says which it was.
    let answer = fixture.ok(
        EMULATOR_BATCH,
        json!({"steps": [
            {"tool": "tap", "x": 0.5, "y": 0.5},
            {"tool": "button", "name": "back"},
            {"tool": "tap", "x": 0.5, "y": 0.5},
        ]}),
    );
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["completed"], 1);
    assert_eq!(answer["failed"]["step"], 1);
    assert_eq!(answer["failed"]["tool"], "button");
    assert!(answer["failed"]["error"]
        .as_str()
        .unwrap()
        .starts_with("emulator_unsupported"));
    let answer = fixture.ok(
        EMULATOR_BATCH,
        json!({"steps": [{"tool": "tap_text", "text": "Nowhere", "timeout_ms": 0}]}),
    );
    assert_eq!(answer["ok"], false);
    assert!(answer["failed"]["error"]
        .as_str()
        .unwrap()
        .contains("no element on the screen"));
}
