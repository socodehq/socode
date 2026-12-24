//! A turn in a chat whose Claude Code session went on elsewhere.
use super::*;
use std::{io::Write, os::unix::fs::PermissionsExt, path::PathBuf};

const ID: &str = "123e4567-e89b-42d3-a456-426614174000";

struct Fixture {
    root: PathBuf,
    file: PathBuf,
    store: Database,
    session: i64,
    settings: Settings,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        socode_core::provider::forget_session(
            Kind::Claude,
            ID,
            &self.settings.account.id,
            &self.root,
        );
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn said(kind: &str, text: &str) -> String {
    let at = (chrono::Utc::now() + chrono::Duration::milliseconds(20)).to_rfc3339();
    let line = serde_json::json!({"type": kind, "timestamp": at,
        "message": {"role": kind, "content": [{"type": "text", "text": text}]}});
    format!("{line}\n")
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "socode-runtime-catch-up-{}-{}",
            std::process::id(),
            socode_core::checkpoint::new_turn_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut store = Store::open_monocode(&root.join("sessions.db")).unwrap();
        let mut book = store.provider_accounts().unwrap();
        let account = book.add(Kind::Claude, "Work").unwrap();
        store.save_provider_accounts(&book).unwrap();
        let settings = Settings {
            account: socode_core::accounts::Profile::new(&account.id, &root),
            ..Default::default()
        };
        let folder: String = (root.to_str().unwrap().chars())
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let home = settings.account.home(Kind::Claude).unwrap();
        let folder = home.join("projects").join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let session = store.create("claude", root.to_str().unwrap()).unwrap().id;
        store.provider_id(session, ID).unwrap();
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Earlier");
        store.write_rows(session, 0, &transcript.rows).unwrap();
        Self {
            file: folder.join(format!("{ID}.jsonl")),
            root,
            store: Arc::new(Mutex::new(store)),
            session,
            settings,
        }
    }
    fn elsewhere(&self, text: &str) {
        std::thread::sleep(Duration::from_millis(5));
        let mut file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&self.file)
            .unwrap();
        file.write_all(said("user", text).as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(25));
    }

    /// Runs a turn in a Claude Code that keeps its file as the real one does
    /// and answers with its process id. Returns the rows a view that shows the
    /// chat's `shown` rows and the prompt ends with.
    fn turn(&self, prompt: &str) -> Vec<String> {
        let binary = self.root.join("claude");
        let script = r#"#!/usr/bin/env python3
import datetime, json, os, sys
def send(v): print(json.dumps(v), flush=True)
def keep(kind, text):
    at = datetime.datetime.now(datetime.timezone.utc).isoformat()
    with open(FILE, 'a') as f:
        f.write(json.dumps({'type': kind, 'timestamp': at, 'message': {'role': kind,
            'content': [{'type': 'text', 'text': text}]}}) + '\n')
for line in sys.stdin:
    v = json.loads(line)
    if v.get('type') == 'control_request':
        send({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': v['request_id']}})
    elif v.get('type') == 'user':
        answer = 'pid %d' % os.getpid()
        keep('user', 'own prompt')
        keep('assistant', answer)
        send({'type': 'system', 'subtype': 'init', 'session_id': 'SESSION'})
        send({'type': 'assistant', 'session_id': 'SESSION', 'parent_tool_use_id': None,
            'message': {'id': 'm', 'role': 'assistant', 'content': [{'type': 'text', 'text': answer}]}})
        send({'type': 'result', 'subtype': 'success', 'session_id': 'SESSION', 'result': answer})
"#
        .replace("FILE", &format!("{:?}", self.file.to_str().unwrap()))
        .replace("SESSION", ID);
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (summary, mut view) = {
            let store = locked(&self.store).unwrap();
            let summary = (store.sessions().unwrap().into_iter())
                .find(|found| found.id == self.session)
                .unwrap();
            (summary, store.load(self.session).unwrap().rows)
        };
        // Painted before the worker starts, as `submit_prompt` does.
        let mut painted = Transcript::default();
        painted.begin("user");
        painted.append(prompt);
        painted.begin("assistant");
        view.extend(painted.rows);
        let (updates, receive) = async_channel::bounded(64);
        let (_controls, control_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn({
            let (store, prompt) = (self.store.clone(), prompt.to_owned());
            let settings = self.settings.clone();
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
        loop {
            let update = receive.recv_blocking().expect("no final update");
            assert!(
                update.start <= view.len() || update.rows.is_empty(),
                "patches are contiguous"
            );
            for (ix, row) in update.rows.into_iter().enumerate() {
                let ix = update.start + ix;
                if ix < view.len() {
                    view[ix] = row;
                } else {
                    view.push(row);
                }
            }
            if update.finished {
                assert_eq!(update.status, "Ready");
                break;
            }
        }
        worker.join().unwrap();
        let view: Vec<_> = view.into_iter().map(|row| row.text).collect();
        assert_eq!(view, self.saved(), "the view shows what was saved");
        view
    }

    fn saved(&self) -> Vec<String> {
        let rows = locked(&self.store)
            .unwrap()
            .load(self.session)
            .unwrap()
            .rows;
        rows.into_iter().map(|row| row.text).collect()
    }
}

#[test]
fn what_was_said_elsewhere_comes_before_the_prompt_and_reaches_the_agent() {
    let test = "runtime::catch_up_tests::what_was_said_elsewhere_comes_before_the_prompt_and_reaches_the_agent";
    // The idle processes are the whole test binary's.
    if !runs_alone(test) {
        return;
    }
    provider::configure_idle_agents(1);
    let f = Fixture::new();
    f.elsewhere("Said elsewhere");
    let first = f.turn("One");
    assert_eq!(first[..3], ["Earlier", "Said elsewhere", "One"]);
    assert_eq!(first.len(), 4);

    // The turn's own lines are not added, and its idle process goes on.
    let second = f.turn("Two");
    assert_eq!(second[..4], first[..]);
    assert_eq!(second[4], "Two");
    assert_eq!(second[5], first[3], "the same process answered");

    f.elsewhere("Elsewhere again");
    let third = f.turn("Three");
    assert_eq!(third[..6], second[..]);
    assert_eq!(third[6..8], ["Elsewhere again", "Three"]);
    assert_ne!(third[8], first[3], "an idle process does not know of it");
    assert_eq!(third.len(), 9);
}
