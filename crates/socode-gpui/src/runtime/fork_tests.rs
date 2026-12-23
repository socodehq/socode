use super::*;
use socode_core::{
    agent::TurnInfo,
    store::{ForkPoint, PendingFork},
};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs a turn of `session` in a Codex that logs what it is asked and
/// answers `thread/fork` with `forked`; returns the status and the log.
fn turn(
    fixture: &Fixture,
    store: &Database,
    session: i64,
    prompt: &str,
    forked: &str,
) -> (String, Vec<serde_json::Value>) {
    let (binary, log) = (fixture.0.join("mock-codex"), fixture.0.join("log"));
    let _ = std::fs::remove_file(&log);
    let script = r#"#!/usr/bin/env python3
import json, sys
def send(value):
    print(json.dumps(value), flush=True)
for line in sys.stdin:
    value = json.loads(line)
    with open(LOG, 'a') as log:
        log.write(line)
    method = value.get('method')
    if method == 'initialize':
        send({'id': value['id'], 'result': {}})
    elif method == 'thread/fork':
        send({'id': value['id'], **FORKED})
    elif method in ('thread/start', 'thread/resume'):
        send({'id': value['id'], 'result': {'thread': {'id': 'fresh'}}})
    elif method == 'turn/start':
        send({'id': value['id'], 'result': {'turn': {'id': 'turn'}}})
        send({'method': 'item/agentMessage/delta', 'params': {'itemId': 'answer', 'delta': 'Answer'}})
        send({'method': 'turn/completed', 'params': {'turn': {'status': 'completed'}}})
        break
"#
    .replace("LOG", &format!("{:?}", log.to_str().unwrap()))
    .replace("FORKED", forked);
    std::fs::write(&binary, script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (summary, settings) = {
        let store = locked(store).unwrap();
        let summary = (store.sessions().unwrap().into_iter())
            .find(|found| found.id == session)
            .unwrap();
        (summary, store.agent_settings(session).unwrap().unwrap())
    };
    let (updates, receive) = async_channel::bounded(64);
    let (_controls, control_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn({
        let (store, prompt) = (store.clone(), prompt.to_owned());
        move || {
            run_turn_using(
                TurnInput {
                    summary,
                    prompt,
                    settings,
                },
                control_rx,
                store,
                Arc::new(AtomicBool::new(false)),
                updates,
                |_| Some(binary),
            );
        }
    });
    let status = loop {
        let update = receive.recv_blocking().expect("no final update");
        if update.finished {
            break update.status;
        }
    };
    worker.join().unwrap();
    let log = std::fs::read_to_string(&log).unwrap();
    let asked = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (status, asked)
}

fn forked_conversation() -> (Fixture, Database, i64) {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "socode-runtime-fork-{}-{}",
        std::process::id(),
        socode_core::checkpoint::new_turn_id()
    )));
    std::fs::create_dir_all(&fixture.0).unwrap();
    let mut store = Store::open_monocode(&fixture.0.join("sessions.db")).unwrap();
    let source = store.create("codex", fixture.0.to_str().unwrap()).unwrap();
    let mut transcript = Transcript::default();
    for (role, text) in [
        ("user", "Earlier question"),
        ("assistant", "Earlier answer"),
        ("user", "Later question"),
        ("assistant", "Later answer"),
    ] {
        transcript.begin(role);
        transcript.append(text);
    }
    store.write_rows(source.id, 0, &transcript.rows).unwrap();
    store.provider_id(source.id, "source").unwrap();
    let mut settings = Settings::default();
    settings.turns.insert(
        1,
        TurnInfo {
            provider: "codex".into(),
            provider_turn_id: Some("first".into()),
            ..Default::default()
        },
    );
    store.save_agent_settings(source.id, &settings).unwrap();
    let mut fork = store.prepare_fork(source.id, 1, false).unwrap();
    fork.locate();
    let id = store.create_fork(fork).unwrap().id;
    (fixture, Arc::new(Mutex::new(store)), id)
}

fn asked<'a>(log: &'a [serde_json::Value], method: &str) -> Option<&'a serde_json::Value> {
    log.iter().find(|value| value["method"] == method)
}

fn session_of(store: &Database, id: i64) -> Option<String> {
    (locked(store).unwrap().sessions().unwrap().into_iter())
        .find(|session| session.id == id)
        .unwrap()
        .provider_id
}

#[test]
fn the_first_turn_forks_the_session_and_the_next_one_resumes_the_fork() {
    let (fixture, store, id) = forked_conversation();
    let ok = "{'result': {'thread': {'id': 'forked'}}}";
    let (status, log) = turn(&fixture, &store, id, "Go on", ok);
    assert_eq!(status, "Ready");
    let fork = asked(&log, "thread/fork").unwrap();
    assert_eq!(fork["params"]["threadId"], "source");
    assert_eq!(fork["params"]["lastTurnId"], "first");
    let start = asked(&log, "turn/start").unwrap();
    assert_eq!(start["params"]["threadId"], "forked");
    assert!(
        !start.to_string().contains("Earlier answer"),
        "the session already has the earlier messages"
    );
    assert_eq!(session_of(&store, id).as_deref(), Some("forked"));
    assert_eq!(locked(&store).unwrap().pending_fork(id).unwrap(), None);

    let (_, log) = turn(&fixture, &store, id, "And on", ok);
    assert!(asked(&log, "thread/fork").is_none());
    assert_eq!(
        asked(&log, "thread/resume").unwrap()["params"]["threadId"],
        "forked"
    );
}

#[test]
fn a_refused_fork_continues_from_the_text() {
    let (fixture, store, id) = forked_conversation();
    let refused = "{'error': {'message': 'turn not found'}}";
    let (status, _) = turn(&fixture, &store, id, "Go on", refused);
    assert!(status.contains("turn not found"), "{status}");
    assert!(status.contains("Send the message again"), "{status}");
    assert_eq!(
        locked(&store).unwrap().pending_fork(id).unwrap(),
        Some(PendingFork::Text)
    );
    let (status, log) = turn(&fixture, &store, id, "Go on", refused);
    assert_eq!(status, "Ready");
    assert!(asked(&log, "thread/fork").is_none());
    let start = asked(&log, "turn/start").unwrap().to_string();
    assert!(start.contains("Earlier answer") && !start.contains("Later answer"));
    assert_eq!(locked(&store).unwrap().pending_fork(id).unwrap(), None);
}

#[test]
fn another_account_does_not_fork_the_session_of_the_first() {
    let (fixture, store, id) = forked_conversation();
    let point = ForkPoint {
        provider: "codex".into(),
        account_id: "another".into(),
        cwd: String::new(),
        session: "source".into(),
        turn: "first".into(),
    };
    locked(&store)
        .unwrap()
        .save_pending_fork(id, &PendingFork::Point(point))
        .unwrap();
    let (status, log) = turn(&fixture, &store, id, "Go on", "{}");
    assert_eq!(status, "Ready");
    assert!(asked(&log, "thread/start").is_some());
    let start = asked(&log, "turn/start").unwrap().to_string();
    assert!(start.contains("Earlier answer"));
}
