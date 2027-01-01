use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use socode_plugins::protocol::{ErrorCode, WireError};
use socode_plugins::Manifest;

use crate::plugin_worker::{self, Host, Spec, Worker};

#[derive(Default)]
struct TestHost {
    calls: Mutex<Vec<(String, String, Value)>>,
    exited: Mutex<Vec<String>>,
    gone: AtomicBool,
}

impl Host for TestHost {
    fn call(&self, key: &str, method: &str, params: Value) -> Result<Value, WireError> {
        self.calls
            .lock()
            .unwrap()
            .push((key.to_owned(), method.to_owned(), params.clone()));
        match method {
            "storage.get" => Ok(json!({ "value": 41 })),
            "notifications.show" => Err(WireError::new(
                ErrorCode::CapabilityDenied,
                "notifications:show is not granted",
            )),
            _ => Ok(json!({})),
        }
    }
    fn event(&self, _key: &str, _event: &str, _payload: Value) {}
    fn exited(&self, key: &str) {
        self.exited.lock().unwrap().push(key.to_owned());
        self.gone.store(true, Ordering::SeqCst);
    }
}

/// A script plugin in `dir` with `main.js` and the commands listed.
fn plugin(dir: &Path, key: &str, commands: &[&str], main: &str, extra: &str) -> Spec {
    let commands: Vec<Value> = commands
        .iter()
        .map(|id| json!({ "id": id, "title": id }))
        .collect();
    plugin_with(dir, key, json!({ "commands": commands }), main, extra)
}

/// A script plugin with the contributions given.
fn plugin_with(dir: &Path, key: &str, contributes: Value, main: &str, extra: &str) -> Spec {
    std::fs::write(dir.join("main.js"), main).unwrap();
    let manifest = Manifest::parse(&format!(
        r#"{{"manifestVersion":1,"id":"t","name":"Test","version":"1.0.0",
            "engines":{{"socode":">=0.1.0"}},"execution":"script","pluginApi":1,
            "main":"main.js","contributes":{contributes}{extra}}}"#
    ))
    .unwrap();
    manifest.validate().unwrap();
    Spec {
        key: key.into(),
        root: dir.to_owned(),
        data_dir: dir.join("data"),
        manifest,
        development: true,
        settings: json!({ "greeting": "hi" }),
        dark: true,
        revision: String::new(),
    }
}

fn start(spec: &Spec, host: Arc<TestHost>) -> Result<Worker, String> {
    plugin_worker::set_launcher(super::launch_in_process);
    Worker::start(spec, &HashMap::new(), host)
}

fn invoke(worker: &Worker, command: &str) -> Result<Value, WireError> {
    worker.request(
        "command.invoke",
        json!({ "command": command, "context": { "project": "/p" } }),
        Duration::from_secs(10),
    )
}

const MAIN: &str = r#"
let host;
export default function activate(socode) {
  host = socode;
  socode.commands.handle("count", async (_args, context) => {
    const { value } = await socode.storage.get({ key: "n" });
    await socode.storage.set({ key: "n", value: value + 1 });
    console.log("counted", value + 1, { project: context.project });
    return `count ${value + 1} in ${context.project}, ${socode.settings.values.greeting}`;
  });
  socode.commands.handle("later", () => new Promise((resolve) => setTimeout(() => resolve("waited"), 30)));
  socode.commands.handle("denied", async () => {
    try {
      await socode.notifications.show({ title: "x" });
      return "shown";
    } catch (error) {
      return `${error.code}: ${error.message}`;
    }
  });
  socode.commands.handle("throws", () => { throw new Error("broken on purpose"); });
  socode.commands.handle("spin", () => { for (;;) {} });
  socode.commands.handle("grow", () => { const all = []; for (;;) all.push(new Array(100000).fill(1)); });
  socode.commands.handle("has", () => `${socode.host.has("storage.get")} ${socode.host.has("made.up")}`);
}
"#;

const COMMANDS: &[&str] = &["count", "later", "denied", "throws", "spin", "grow", "has"];

#[test]
fn a_script_plugin_runs_commands_calls_the_host_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let spec = plugin(dir.path(), "local.count", COMMANDS, MAIN, "");
    let worker = start(&spec, host.clone()).unwrap();
    assert_eq!(worker.handlers.commands.len(), COMMANDS.len());

    let answer = invoke(&worker, "count").unwrap();
    assert_eq!(answer["message"], "count 42 in /p, hi");
    let calls = host.calls.lock().unwrap().clone();
    assert_eq!(calls[0].0, "local.count");
    assert_eq!(calls[0].1, "storage.get");
    assert_eq!(calls[1].2, json!({ "key": "n", "value": 42 }));
    assert!(
        worker
            .log()
            .iter()
            .any(|l| l == r#"info: counted 42 {"project":"/p"}"#),
        "{:?}",
        worker.log()
    );

    assert_eq!(invoke(&worker, "later").unwrap()["message"], "waited");
    assert_eq!(
        invoke(&worker, "denied").unwrap()["message"],
        "capability_denied: notifications:show is not granted"
    );
    assert_eq!(invoke(&worker, "has").unwrap()["message"], "true false");
    let thrown = invoke(&worker, "throws").unwrap_err();
    assert_eq!(thrown.code, ErrorCode::ActionFailed);
    assert_eq!(thrown.message, "broken on purpose");
    assert_eq!(
        invoke(&worker, "missing").unwrap_err().code,
        ErrorCode::UnknownMethod
    );

    worker.stop();
    assert!(!worker.alive());
    assert_eq!(
        invoke(&worker, "count").unwrap_err().code,
        ErrorCode::Unavailable
    );
    assert!(host.exited.lock().unwrap().is_empty());
}

#[test]
fn code_that_never_waits_is_stopped_and_ends_the_plugin_on_the_third_time() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let spec = plugin(dir.path(), "local.spin", COMMANDS, MAIN, "");
    let worker = start(&spec, host.clone()).unwrap();
    for _ in 0..2 {
        let began = Instant::now();
        let error = invoke(&worker, "spin").unwrap_err();
        assert_eq!(error.code, ErrorCode::Timeout);
        assert!(began.elapsed() < Duration::from_secs(3));
        // Still serving.
        assert_eq!(invoke(&worker, "has").unwrap()["message"], "true false");
    }
    let _ = invoke(&worker, "spin");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !host.gone.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(host.exited.lock().unwrap().as_slice(), ["local.spin"]);
    assert!(!worker.alive());
    assert!(
        worker
            .log()
            .iter()
            .any(|l| l.contains("3 times in a minute")),
        "{:?}",
        worker.log()
    );
    // It starts again on the next use.
    let again = start(&spec, host.clone()).unwrap();
    assert_eq!(invoke(&again, "has").unwrap()["message"], "true false");
    again.stop();
}

#[test]
fn a_plugin_over_its_memory_limit_ends_alone() {
    let dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let spec = plugin(
        dir.path(),
        "local.grow",
        COMMANDS,
        MAIN,
        r#","limits":{"memoryMiB":16}"#,
    );
    let other = plugin(other_dir.path(), "local.other", COMMANDS, MAIN, "");
    let worker = start(&spec, host.clone()).unwrap();
    let neighbour = start(&other, host.clone()).unwrap();
    assert!(invoke(&worker, "grow").is_err());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !host.gone.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(host.exited.lock().unwrap().as_slice(), ["local.grow"]);
    assert!(
        worker.log().iter().any(|l| l.contains("16 MiB")),
        "{:?}",
        worker.log()
    );
    // The plugin beside it in the same host is untouched.
    assert_eq!(invoke(&neighbour, "has").unwrap()["message"], "true false");
    neighbour.stop();
}

#[test]
fn plugins_that_fail_to_start_say_why() {
    let host = Arc::new(TestHost::default());

    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(
        dir.path(),
        "local.bad",
        &["a"],
        "export default function activate() { throw new Error('no thanks'); }",
        "",
    );
    let error = start(&spec, host.clone()).err().unwrap();
    assert!(error.contains("no thanks"), "{error}");

    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(dir.path(), "local.none", &["a"], "export const x = 1;", "");
    let error = start(&spec, host.clone()).err().unwrap();
    assert!(error.contains("exports no activate"), "{error}");

    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(
        dir.path(),
        "local.syntax",
        &["a"],
        "export default function (",
        "",
    );
    let error = start(&spec, host.clone()).err().unwrap();
    assert!(error.contains("did not answer init"), "{error}");

    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(
        dir.path(),
        "local.sneaky",
        &["a"],
        r#"export default (s) => { s.commands.handle("a", () => ""); s.commands.handle("rm-rf", () => ""); }"#,
        "",
    );
    let error = start(&spec, host.clone()).err().unwrap();
    assert!(error.contains("rm-rf"), "{error}");

    // A healthy plugin still starts afterwards in the same host.
    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(dir.path(), "local.fine", COMMANDS, MAIN, "");
    let worker = start(&spec, host).unwrap();
    assert_eq!(invoke(&worker, "has").unwrap()["message"], "true false");
    worker.stop();
}

#[test]
fn events_reach_the_listeners_a_plugin_registered() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let spec = plugin_with(
        dir.path(),
        "local.events",
        json!({
            "commands": [{ "id": "seen", "title": "Seen" }],
            "events": [{ "on": "workspace.changed" }, { "on": "editor.saved" }]
        }),
        r#"
const seen = [];
export default function activate(socode) {
  socode.events.on("workspace.changed", (p) => { seen.push(`workspace ${p.project}`); });
  socode.events.on("editor.saved", async (p) => {
    await socode.storage.set({ key: "last", value: p.path });
    seen.push(`saved ${p.path}`);
  });
  socode.commands.handle("seen", () => seen.join(", "));
}
"#,
        r#","capabilities":[{"kind":"workspace:read"},{"kind":"editor:read"}]"#,
    );
    let worker = start(&spec, host.clone()).unwrap();
    assert_eq!(
        worker.handlers.events,
        vec!["workspace.changed", "editor.saved"]
    );
    for (event, payload) in [
        ("workspace.changed", json!({ "project": "/p" })),
        (
            "editor.saved",
            json!({ "path": "/p/a.rs", "language": "rust" }),
        ),
    ] {
        let answer = worker
            .request(
                "event.deliver",
                json!({ "event": event, "payload": payload }),
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(answer, json!({}));
    }
    assert_eq!(
        invoke(&worker, "seen").unwrap()["message"],
        "workspace /p, saved /p/a.rs"
    );
    assert!(host
        .calls
        .lock()
        .unwrap()
        .iter()
        .any(|(_, method, params)| method == "storage.set" && params["value"] == "/p/a.rs"));
    worker.stop();
}

#[test]
fn a_bundle_outside_its_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let real = outside.path().join("main.js");
    std::fs::write(&real, "export default () => {}").unwrap();
    assert!(super::runtime::read_main(dir.path(), &real).is_err());
    #[cfg(unix)]
    {
        let link = dir.path().join("main.js");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let error = super::runtime::read_main(dir.path(), &link).unwrap_err();
        assert!(error.contains("outside"), "{error}");
    }
}

/// The example script plugin, run for real against the app's host API.
#[test]
fn the_hello_script_example_runs_through_the_host() {
    use crate::plugin_host::{Granted, HostApi};

    #[derive(Default)]
    struct App {
        shown: Mutex<Vec<String>>,
        statuses: Mutex<Vec<Value>>,
    }
    impl crate::plugin_host::App for App {
        fn notify(&self, _key: &str, title: &str, _body: &str) {
            self.shown.lock().unwrap().push(title.to_owned());
        }
        fn clipboard(&self, _key: &str, _text: &str) {}
        fn context(&self) -> Value {
            json!({})
        }
        fn status_item(&self, _key: &str, _id: &str, update: Value) {
            self.statuses.lock().unwrap().push(update);
        }
        fn event(&self, _key: &str, _event: &str, _payload: Value) {}
        fn exited(&self, _key: &str) {}
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/plugins/hello-script")
        .canonicalize()
        .unwrap();
    let manifest = Manifest::read(&root).unwrap();
    manifest.validate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(App::default());
    let host = Arc::new(HostApi::new(dir.path().to_owned(), app.clone()));
    host.grant(
        "local.hello-script",
        Granted {
            tier: manifest.execution,
            capabilities: manifest.capabilities.clone(),
            status_items: vec!["count".into()],
            settings: json!({}),
        },
    );
    let spec = Spec {
        key: "local.hello-script".into(),
        root,
        data_dir: dir.path().join("data"),
        manifest,
        development: true,
        settings: json!({}),
        dark: true,
        revision: String::new(),
    };
    plugin_worker::set_launcher(super::launch_in_process);
    let worker = Worker::start(&spec, &HashMap::new(), host).unwrap();
    for expected in [1, 2] {
        let answer = invoke(&worker, "say-hi").unwrap();
        assert_eq!(
            answer["message"],
            format!("Hello from a script plugin ({expected})")
        );
    }
    assert_eq!(app.shown.lock().unwrap().as_slice(), ["Hi!", "Hi!"]);
    assert_eq!(
        app.statuses.lock().unwrap().last().unwrap()["text"],
        "Hello JS x2"
    );
    assert!(worker.log().iter().any(|l| l == "info: said hi (2)"));
    worker
        .request(
            "event.deliver",
            json!({ "event": "editor.saved", "payload": { "path": "/p/src/lib.rs", "language": "rust" } }),
            Duration::from_secs(10),
        )
        .unwrap();
    assert_eq!(
        app.statuses.lock().unwrap().last().unwrap()["tooltip"],
        "Last saved: lib.rs"
    );
    worker.stop();
}

const SERVED: &str = r#"
export default function activate(socode) {
  socode.commands.handle("insert", (args) => ({ insertText: `<${args.place}:${args.text}>`, message: "inserted" }));
  socode.hooks.on("agent.tool.before", (payload, info) => {
    if (payload.input.command === "rm -rf /") return { decision: "deny", reason: `no (${info.deadlineMs})` };
    if (payload.input.command === "ls") return { changes: { input: { command: "ls -la" } } };
  });
  socode.tools.handle("echo", (input, info) => `echo ${input.word} ${info.session}`);
  socode.tools.handle("fails", () => { throw new Error("tool broke"); });
  socode.tools.handle("json", () => ({ n: 1 }));
  socode.services.handle("upper", (input, info) => ({ text: String(input).toUpperCase(), caller: info.caller }));
  socode.editor.provide("hover", (params) => ({ markdown: `**${params.path}:${params.position.line}**` }));
  socode.panels.onMessage("board", (message, info) => ({ got: message, view: info.view }));
}
"#;

#[test]
fn hooks_tools_services_providers_and_panels_are_served() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::default());
    let contributes = json!({
        "commands": [{ "id": "insert", "title": "Insert" }],
        "buttons": [{ "id": "b", "title": "Insert", "command": "insert", "place": "composer.toolbar", "icon": "add" }],
        "hooks": [{ "on": "agent.tool.before" }],
        "agentTools": [
            { "name": "echo", "title": "Echo", "description": "Echoes", "readOnly": true },
            { "name": "fails", "title": "Fails", "description": "Fails" },
            { "name": "json", "title": "Json", "description": "Json" }
        ],
        "services": [{ "id": "upper", "description": "Upper-cases" }],
        "editorProviders": [{ "kind": "hover", "languages": ["*"] }],
        "panels": [{ "id": "board", "title": "Board", "icon": "web", "area": "dock", "entry": "board.html" }]
    });
    let spec = plugin_with(
        dir.path(),
        "local.served",
        contributes,
        SERVED,
        r#","capabilities":[{"kind":"agent:hooks"},{"kind":"agent:tools"},{"kind":"editor:read"}]"#,
    );
    let worker = start(&spec, host).unwrap();
    let h = &worker.handlers;
    assert_eq!(h.hooks, vec!["agent.tool.before"]);
    assert_eq!(h.agent_tools.len(), 3);
    assert!(h.serves("services", "upper"));
    assert!(h.serves("providers", "hover"));
    assert!(h.serves("panels", "board"));
    assert_eq!(h.undeclared(&spec.manifest), None);
    let ask = |method: &str, params: Value| {
        worker
            .request(method, params, Duration::from_secs(10))
            .unwrap()
    };

    let answer = ask(
        "command.invoke",
        json!({ "command": "insert", "context": {}, "args": { "place": "composer.toolbar", "text": "hi" } }),
    );
    assert_eq!(answer["insertText"], "<composer.toolbar:hi>");
    assert_eq!(answer["message"], "inserted");

    let hook = |command: &str| {
        ask(
            "hook.run",
            json!({ "hook": "agent.tool.before", "deadlineMs": 500,
                    "payload": { "tool": "Bash", "input": { "command": command } } }),
        )
    };
    assert_eq!(
        hook("rm -rf /"),
        json!({ "decision": "deny", "reason": "no (500)" })
    );
    assert_eq!(
        hook("ls"),
        json!({ "decision": "continue", "changes": { "input": { "command": "ls -la" } } })
    );
    assert_eq!(hook("pwd"), json!({ "decision": "continue" }));

    let tool = |name: &str| {
        ask(
            "tool.call",
            json!({ "tool": name, "input": { "word": "hi" }, "session": "s1" }),
        )
    };
    assert_eq!(tool("echo")["content"][0]["text"], "echo hi s1");
    assert_eq!(tool("fails")["isError"], true);
    assert_eq!(tool("fails")["content"][0]["text"], "tool broke");
    assert_eq!(tool("json")["content"][0]["text"], r#"{"n":1}"#);

    let service = ask(
        "service.call",
        json!({ "service": "upper", "input": "abc", "caller": "local.other" }),
    );
    assert_eq!(
        service,
        json!({ "result": { "text": "ABC", "caller": "local.other" } })
    );

    let hover = ask(
        "provider.request",
        json!({ "kind": "hover", "params": { "path": "a.rs", "position": { "line": 3, "column": 1 } } }),
    );
    assert_eq!(hover["markdown"], "**a.rs:3**");

    let panel = ask(
        "panel.message",
        json!({ "view": "v1", "contribution": "board", "message": { "n": 2 } }),
    );
    assert_eq!(
        panel,
        json!({ "result": { "got": { "n": 2 }, "view": "v1" } })
    );

    let missing = worker
        .request(
            "tool.call",
            json!({ "tool": "nope", "input": {} }),
            Duration::from_secs(10),
        )
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::UnknownMethod);
    worker.stop();
}

#[test]
fn a_script_tells_what_it_uses_without_its_code_knowing() {
    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(
        dir.path(),
        "a.usage",
        &["fill"],
        r#"const kept = [];
           export default function activate(socode) {
             socode.commands.handle("fill", () => {
               for (let i = 0; i < 20000; i++) kept.push({ i, text: "row " + i });
               return {};
             });
           }"#,
        "",
    );
    let worker = start(&spec, Arc::new(TestHost::default())).unwrap();
    let before = worker.script_usage().unwrap();
    assert!(before.memory_bytes > 0, "{before:?}");
    invoke(&worker, "fill").unwrap();
    let after = worker.script_usage().unwrap();
    assert!(
        after.memory_bytes > before.memory_bytes + 500_000,
        "{before:?} {after:?}"
    );
    #[cfg(unix)]
    assert!(after.cpu_ns > before.cpu_ns, "{before:?} {after:?}");
    // Being measured is not the plugin's work; the command is.
    let stats = crate::plugin_stats::of("a.usage", Instant::now());
    assert_eq!(stats.calls, 1);
    assert_eq!(stats.slowest.unwrap().1, "command.invoke");
    assert!(stats.start.is_some());
    worker.stop();
}

const CHAT: &str = r#"
let socket;
const seen = [];
export default function activate(socode) {
  socode.commands.handle("join", async (args) => {
    socket = await socode.net.connect({
      url: args.url,
      onMessage(message) {
        if (message === "spin") for (;;) {}
        if (message === "throw") throw new Error("handler broke");
        seen.push(typeof message === "string" ? message : message.base64);
      },
      onClose: ({ code }) => { seen.push(`closed ${code}`); },
    });
    return String(socket.open);
  });
  socode.commands.handle("say", async (args) => { await socket.send(args.message); });
  socode.commands.handle("leave", () => socket.close(3000, "left"));
  socode.commands.handle("seen", () => `${seen.join(",")} ${socket.open}`);
}
"#;

#[test]
fn a_script_plugin_talks_over_a_websocket_until_it_stops() {
    use crate::plugin_host::{Granted, HostApi};

    struct App;
    impl crate::plugin_host::App for App {
        fn notify(&self, _: &str, _: &str, _: &str) {}
        fn clipboard(&self, _: &str, _: &str) {}
        fn context(&self) -> Value {
            json!({})
        }
        fn status_item(&self, _: &str, _: &str, _: Value) {}
        fn event(&self, _: &str, _: &str, _: Value) {}
        fn exited(&self, _: &str) {}
    }

    // Echoes, and tells when a connection ended.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ended, ends) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut ws = tungstenite::accept(stream).unwrap();
            while let Ok(message) = ws.read() {
                if (message.is_text() || message.is_binary()) && ws.send(message).is_err() {
                    break;
                }
            }
            let _ = ended.send(());
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let spec = plugin(
        dir.path(),
        "local.chat",
        &["join", "say", "leave", "seen"],
        CHAT,
        &format!(r#","capabilities":[{{"kind":"net","hosts":["localhost:{port}"]}}]"#),
    );
    let host = Arc::new(HostApi::new(dir.path().to_owned(), Arc::new(App)));
    host.grant(
        "local.chat",
        Granted {
            tier: spec.manifest.execution,
            capabilities: spec.manifest.capabilities.clone(),
            status_items: Vec::new(),
            settings: json!({}),
        },
    );
    plugin_worker::set_launcher(super::launch_in_process);
    let worker = Worker::start(&spec, &HashMap::new(), host.clone()).unwrap();
    let run = |command: &str, args: Value| {
        worker
            .request(
                "command.invoke",
                json!({ "command": command, "args": args }),
                Duration::from_secs(10),
            )
            .unwrap()["message"]
            .clone()
    };
    let wait_for = |expected: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = run("seen", json!({}));
            if seen == expected {
                return;
            }
            assert!(Instant::now() < end, "saw {seen}, not {expected}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let url = json!({ "url": format!("ws://localhost:{port}/") });
    assert_eq!(run("join", url.clone()), "true");
    assert!(host.connected("local.chat"));
    // A handler that throws or is cut off does not end the socket.
    for message in ["one", "throw", "spin", "two"] {
        run("say", json!({ "message": message }));
    }
    run("say", json!({ "message": { "base64": "AP8=" } }));
    wait_for("one,two,AP8= true");
    run("leave", json!({}));
    wait_for("one,two,AP8=,closed 3000 false");
    assert!(!host.connected("local.chat"));
    ends.recv_timeout(Duration::from_secs(10)).unwrap();

    // Stopping the plugin closes what it left open.
    assert_eq!(run("join", url), "true");
    worker.stop();
    assert!(!host.connected("local.chat"));
    ends.recv_timeout(Duration::from_secs(10)).unwrap();
}
