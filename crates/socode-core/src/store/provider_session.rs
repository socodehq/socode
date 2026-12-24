//! Sessions that began outside the app, found by their id among the ones
//! Claude Code, Codex and Antigravity keep on this computer, for a chat that
//! resumes one. An id does not say whose it is, so the files do.
//!
//! Claude Code's files are read in `store/claude_session.rs`. Codex keeps a
//! thread as a rollout, `sessions/<date>/rollout-<time>-<id>.jsonl`, packed
//! with zstd once it is old; Antigravity keeps a conversation as
//! `conversations/<id>.db` with a readable log of its steps under
//! `brain/<id>/`. Both formats are the providers' own and change without
//! notice: a line that is not understood is left out and never an error.
use super::claude_import::{millis, result_text};
use super::claude_session::{read_settled_claude_session, History, SessionHistory};
use super::{place_claude_session, ClaudeSessionPlace};
use crate::{accounts::Profile, provider::Kind};
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

/// A provider's session a chat can continue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSession {
    pub kind: Kind,
    pub id: String,
    /// The file its earlier turns are read from.
    pub file: PathBuf,
}

/// Where a session is, seen from the folders a chat could resume it in.
#[derive(Debug, PartialEq, Eq)]
pub enum SessionPlace {
    /// No provider keeps a session of this id.
    Missing,
    /// It ran in this one of the folders asked about.
    Folder(usize, ProviderSession),
    /// It ran in a folder that was not asked about.
    Elsewhere(Kind, String),
    /// Codex has it archived and does not resume it.
    Archived,
}

/// Looks for the session `id` in the providers of `accounts`, in their order,
/// and for which of `folders` it ran in; among equals the earlier one.
pub fn find_provider_session(
    id: &str,
    accounts: &[(Kind, Profile)],
    folders: &[&str],
) -> SessionPlace {
    let gemini = crate::accounts::home().map(|home| home.join(".gemini/antigravity-cli"));
    (accounts.iter())
        .map(|(kind, account)| match kind {
            Kind::Claude => find_claude(account, id, folders),
            Kind::Codex => find_codex(account, id, folders),
            Kind::Antigravity => (gemini.as_deref()).map_or(SessionPlace::Missing, |home| {
                find_antigravity(home, id, folders)
            }),
            _ => SessionPlace::Missing,
        })
        .find(|place| *place != SessionPlace::Missing)
        .unwrap_or(SessionPlace::Missing)
}

/// The earlier turns of `session`; `None` when its file cannot be opened.
pub fn read_provider_session(session: &ProviderSession) -> Option<SessionHistory> {
    match session.kind {
        Kind::Claude => read_settled_claude_session(&session.file, 0, 0),
        Kind::Codex => read_codex(&session.file, &session.id),
        Kind::Antigravity => read_antigravity(&session.file, &session.id),
        _ => None,
    }
}

fn find_claude(account: &Profile, id: &str, folders: &[&str]) -> SessionPlace {
    let mut files = account.claude_session_files(id);
    match place_claude_session(&files, folders) {
        ClaudeSessionPlace::Missing => SessionPlace::Missing,
        ClaudeSessionPlace::Folder(ix, file) => {
            SessionPlace::Folder(ix, session(Kind::Claude, id, file))
        }
        ClaudeSessionPlace::Elsewhere(folder) => SessionPlace::Elsewhere(Kind::Claude, folder),
        // Not known to belong elsewhere: resumed where it was asked for, as
        // in `place`, and Claude Code says whether it can be.
        ClaudeSessionPlace::Unsure => {
            SessionPlace::Folder(0, session(Kind::Claude, id, files.swap_remove(0)))
        }
    }
}

/// The file of the Claude Code session `id` for a chat whose turns run in
/// `folder`; `None` when that folder's Claude Code has no such session.
pub(super) fn claude_session_file(account: &Profile, id: &str, folder: &str) -> Option<PathBuf> {
    match find_claude(account, id, &[folder]) {
        SessionPlace::Folder(_, session) => Some(session.file),
        _ => None,
    }
}

fn find_codex(account: &Profile, id: &str, folders: &[&str]) -> SessionPlace {
    let Some((file, archived)) = account.codex_session_file(id) else {
        return SessionPlace::Missing;
    };
    if archived {
        return SessionPlace::Archived;
    }
    // The first line describes the thread.
    let mut first = Vec::new();
    if let Some(mut reader) = open(&file) {
        let _ = reader.read_until(b'\n', &mut first);
    }
    let meta: Value = serde_json::from_slice(&first).unwrap_or_default();
    let folder = meta["payload"]["cwd"].as_str().map(str::to_owned);
    place(session(Kind::Codex, id, file), folder, folders)
}

fn find_antigravity(home: &Path, id: &str, folders: &[&str]) -> SessionPlace {
    let file = home.join("conversations").join(format!("{id}.db"));
    if !file.is_file() {
        return SessionPlace::Missing;
    }
    let folder = summary(home, id, "workspace_uris")
        .and_then(|uris| serde_json::from_str::<Vec<String>>(&uris).ok())
        .and_then(|uris| crate::code::lsp::client::uri_to_path(uris.first()?))
        .map(|folder| folder.to_string_lossy().into_owned());
    place(session(Kind::Antigravity, id, file), folder, folders)
}

fn session(kind: Kind, id: &str, file: PathBuf) -> ProviderSession {
    ProviderSession {
        kind,
        id: id.to_owned(),
        file,
    }
}

/// Codex and Antigravity resume a session in any folder, but its turns are
/// about the one it ran in: a chat elsewhere would edit the wrong files. A
/// session of a folder inside a checkout is that checkout's; one that does
/// not say where it ran is resumed where it was asked for.
fn place(session: ProviderSession, folder: Option<String>, folders: &[&str]) -> SessionPlace {
    let Some(folder) = folder else {
        return SessionPlace::Folder(0, session);
    };
    let resolve = |path: &str| std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    let ran_in = resolve(&folder);
    // The deepest one: a worktree may be inside the main checkout.
    let mut best: Option<(usize, usize)> = None;
    for (ix, candidate) in folders.iter().enumerate() {
        let candidate = resolve(candidate);
        let depth = candidate.components().count();
        if ran_in.starts_with(&candidate) && best.is_none_or(|(_, deepest)| depth > deepest) {
            best = Some((ix, depth));
        }
    }
    match best {
        Some((ix, _)) => SessionPlace::Folder(ix, session),
        None => SessionPlace::Elsewhere(session.kind, folder),
    }
}

/// The lines of a session file, unpacked when it is a packed one.
fn open(file: &Path) -> Option<BufReader<Box<dyn Read>>> {
    let opened = std::fs::File::open(file).ok()?;
    let reader: Box<dyn Read> = if file.extension().is_some_and(|ext| ext == "zst") {
        Box::new(zstd::stream::read::Decoder::new(opened).ok()?)
    } else {
        Box::new(opened)
    };
    Some(BufReader::new(reader))
}

/// Calls `each` with every line of `file` that is JSON.
fn lines(file: &Path, mut each: impl FnMut(Value)) -> Option<()> {
    let mut reader = open(file)?;
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return Some(()),
            Ok(_) => {
                if let Ok(value) = serde_json::from_slice(&line) {
                    each(value);
                }
            }
        }
    }
}

/// What Codex puts in the user's place: the folder's instructions and the
/// state of its environment.
const CODEX_NOTES: &[&str] = &[
    "# AGENTS.md instructions",
    "<environment_context>",
    "<in-app-browser-context",
    "<recommended_plugins>",
    "<skill>",
    "<subagent_notification>",
    "<turn_aborted>",
    "<user_instructions>",
    // An attached image is an item of its own between these two.
    "<image name=",
    "</image>",
];

/// A thread's own turns. One forked from another begins at the fork: what
/// came before is in the other thread's file.
fn read_codex(file: &Path, id: &str) -> Option<SessionHistory> {
    let mut history = History::default();
    lines(file, |line| {
        if line["type"] == "response_item" {
            codex_item(&mut history, &line["payload"], millis(&line["timestamp"]));
            history.bound();
        }
    })?;
    let mut history = history.finish();
    // Codex keeps the threads' names in one file; the last one counts.
    let index = (file.ancestors())
        .map(|folder| folder.join("session_index.jsonl"))
        .find(|index| index.is_file());
    if let Some(index) = index {
        lines(&index, |line| {
            if line["id"] == id {
                history.title = named(line["thread_name"].as_str()).or(history.title.take());
            }
        });
    }
    Some(history)
}

fn codex_item(history: &mut History, item: &Value, at: Option<u64>) {
    let id = item["call_id"].as_str().unwrap_or("");
    let name = item["name"].as_str().unwrap_or("Tool");
    let parts = |key: &str| item[key].as_array().into_iter().flatten();
    match item["type"].as_str().unwrap_or("") {
        "message" if item["role"] == "user" => {
            let said: Vec<&str> = parts("content")
                .filter_map(|part| match part["type"].as_str()? {
                    "input_image" => Some("[Image]"),
                    _ => part["text"].as_str(),
                })
                .filter(|text| {
                    let text = text.trim();
                    !text.is_empty() && !CODEX_NOTES.iter().any(|note| text.starts_with(note))
                })
                .collect();
            history.say("user", &said.join("\n\n"), at);
        }
        "message" if item["role"] == "assistant" => {
            for part in parts("content") {
                history.say("assistant", part["text"].as_str().unwrap_or(""), at);
            }
        }
        "reasoning" => {
            for part in parts("summary") {
                history.say("reasoning", part["text"].as_str().unwrap_or(""), at);
            }
        }
        "function_call" => {
            let arguments = item["arguments"].as_str().unwrap_or("");
            let input = match serde_json::from_str::<Value>(arguments) {
                Ok(mut input) => {
                    // The transcript draws a shell call from its `command`.
                    if input["command"].is_null() && input["cmd"].is_string() {
                        input["command"] = input["cmd"].take();
                        input.as_object_mut().map(|input| input.remove("cmd"));
                    }
                    serde_json::to_string_pretty(&input).unwrap_or_default()
                }
                Err(_) => arguments.to_owned(),
            };
            history.open_call(id, name, input);
        }
        "custom_tool_call" => {
            history.open_call(id, name, item["input"].as_str().unwrap_or("").to_owned());
        }
        "function_call_output" | "custom_tool_call_output" => {
            let output = &item["output"];
            let text = (output.as_str().map(str::to_owned))
                .unwrap_or_else(|| result_text(&serde_json::json!({ "content": output })));
            history.close_call(id, text, false);
        }
        // Encrypted items, compactions, and whatever a later Codex adds.
        _ => {}
    }
}

/// A conversation's turns, from the log beside its database; without a log
/// the chat starts empty.
fn read_antigravity(file: &Path, id: &str) -> Option<SessionHistory> {
    let home = file.parent()?.parent()?;
    let logs = home.join("brain").join(id).join(".system_generated/logs");
    let mut history = History::default();
    // Calls have no id: their results follow in the calls' order.
    let mut waiting = VecDeque::new();
    let mut read = |name: &str| {
        lines(&logs.join(name), |step| {
            antigravity_step(&mut history, &mut waiting, &step);
            history.bound();
        })
    };
    // The short log cuts long steps.
    if read("transcript_full.jsonl").is_none() {
        let _ = read("transcript.jsonl");
    }
    let mut history = history.finish();
    history.title = named(summary(home, id, "title").as_deref());
    Some(history)
}

fn antigravity_step(history: &mut History, waiting: &mut VecDeque<String>, step: &Value) {
    let at = millis(&step["created_at"]);
    let content = step["content"].as_str().unwrap_or("");
    match (
        step["source"].as_str().unwrap_or(""),
        step["type"].as_str().unwrap_or(""),
    ) {
        (_, "USER_INPUT") => {
            // What was typed, among notes on the time and the settings.
            let typed = (content.split_once("<USER_REQUEST>"))
                .and_then(|(_, rest)| rest.rsplit_once("</USER_REQUEST>"))
                .map_or(content, |(typed, _)| typed);
            history.say("user", typed.trim(), at);
        }
        ("MODEL", "PLANNER_RESPONSE") => {
            history.say("reasoning", step["thinking"].as_str().unwrap_or(""), at);
            history.say("assistant", content, at);
            waiting.clear();
            let calls = step["tool_calls"].as_array().into_iter().flatten();
            for (ix, call) in calls.enumerate() {
                let id = format!("step-{}-{ix}", step["step_index"]);
                let input = serde_json::to_string_pretty(&call["args"]).unwrap_or_default();
                history.open_call(&id, call["name"].as_str().unwrap_or("Tool"), input);
                waiting.push_back(id);
            }
        }
        ("MODEL", _) => {
            if let Some(id) = waiting.pop_front() {
                let stamp = |line: &&str| {
                    line.starts_with("Created At:") || line.starts_with("Completed At:")
                };
                let output: Vec<&str> = content.lines().skip_while(stamp).collect();
                history.close_call(&id, output.join("\n"), step["status"] == "ERROR");
            }
        }
        // Checkpoints and messages the system wrote for the model.
        _ => {}
    }
}

/// A column of what Antigravity's list of conversations says about `id`.
fn summary(home: &Path, id: &str, column: &'static str) -> Option<String> {
    let list = rusqlite::Connection::open_with_flags(
        home.join("conversation_summaries.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let _ = list.busy_timeout(std::time::Duration::from_secs(2));
    list.query_row(
        &format!("SELECT {column} FROM conversation_summaries WHERE conversation_id = ?1"),
        [id],
        |row| row.get::<_, String>(0),
    )
    .ok()
}

fn named(name: Option<&str>) -> Option<String> {
    (name.map(str::trim))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{ToolCall, ToolState};
    use serde_json::json;

    const ID: &str = "123e4567-e89b-42d3-a456-426614174000";

    fn write(file: &Path, lines: &[Value]) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(file, text.join("\n")).unwrap();
    }

    fn shown(history: &SessionHistory) -> Vec<(&str, &str)> {
        (history.rows.iter())
            .filter(|row| row.role != "tool")
            .map(|row| (row.role.as_str(), row.text.as_str()))
            .collect()
    }

    fn calls(history: &SessionHistory) -> Vec<ToolCall> {
        (history.rows.iter())
            .filter(|row| row.role == "tool")
            .map(|row| serde_json::from_str(&row.text).unwrap())
            .collect()
    }

    fn codex_account(root: &Path) -> (Profile, PathBuf) {
        let account = Profile::new("work", root);
        let home = account.home(Kind::Codex).unwrap();
        (account, home)
    }

    fn rollout(cwd: &str) -> Vec<Value> {
        let item = |payload: Value| {
            json!({"timestamp": "2025-03-04T10:00:00.000Z", "type": "response_item",
                "payload": payload})
        };
        let user = |text: &str| {
            item(json!({"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": text}]}))
        };
        vec![
            json!({"type": "session_meta", "payload": {"id": ID, "cwd": cwd}}),
            item(json!({"type": "message", "role": "developer",
                "content": [{"type": "input_text", "text": "You are an agent"}]})),
            user("# AGENTS.md instructions for /work\n\nBe brief"),
            user("<environment_context>\n</environment_context>"),
            user("List the files"),
            item(json!({"type": "reasoning", "encrypted_content": "x",
                "summary": [{"type": "summary_text", "text": "Look first"}]})),
            item(
                json!({"type": "function_call", "name": "exec_command", "call_id": "c1",
                "arguments": "{\"cmd\":\"ls\"}"}),
            ),
            item(json!({"type": "function_call_output", "call_id": "c1", "output": "a.rs"})),
            item(
                json!({"type": "custom_tool_call", "name": "exec", "call_id": "c2",
                "input": "text(1)"}),
            ),
            item(json!({"type": "custom_tool_call_output", "call_id": "c2",
                "output": [{"type": "input_text", "text": "1"}]})),
            json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "One."}}),
            item(json!({"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "One file."}]})),
        ]
    }

    #[test]
    fn a_codex_thread_is_found_by_its_id_and_read() {
        let root = tempfile::tempdir().unwrap();
        let (account, home) = codex_account(root.path());
        let file = home.join(format!("sessions/2025/03/04/rollout-2025-{ID}.jsonl"));
        write(&file, &rollout("/work/app/crates"));
        write(
            &home.join("session_index.jsonl"),
            &[
                json!({"id": ID, "thread_name": "Old name"}),
                json!({"id": "other", "thread_name": "Another"}),
                json!({"id": ID, "thread_name": "List files"}),
            ],
        );
        let accounts = [(Kind::Codex, account)];
        // A folder inside the checkout is the checkout's.
        let SessionPlace::Folder(1, found) =
            find_provider_session(ID, &accounts, &["/work/ap", "/work/app"])
        else {
            panic!("found in the second folder");
        };
        assert_eq!((found.kind, &found.file), (Kind::Codex, &file));
        let history = read_provider_session(&found).unwrap();
        assert_eq!(
            shown(&history),
            [
                ("user", "List the files"),
                ("reasoning", "Look first"),
                ("assistant", "One file."),
            ]
        );
        assert_eq!(history.title.as_deref(), Some("List files"));
        assert_eq!(history.rows[0].sent_at, Some(1_741_082_400_000));
        let calls = calls(&history);
        assert_eq!(calls[0].presentation().target, "ls");
        assert_eq!(calls[0].output, "a.rs");
        assert_eq!((&*calls[1].input, &*calls[1].output), ("text(1)", "1"));

        assert_eq!(
            find_provider_session(ID, &accounts, &["/work/other"]),
            SessionPlace::Elsewhere(Kind::Codex, "/work/app/crates".into())
        );
    }

    #[test]
    fn a_claude_session_that_does_not_say_its_folder_is_resumed_where_asked() {
        let root = tempfile::tempdir().unwrap();
        let account = Profile::new("work", root.path());
        let home = account.home(Kind::Claude).unwrap();
        let file = home.join(format!("projects/-work-silent/{ID}.jsonl"));
        write(&file, &[json!({"type": "mode"})]);
        let accounts = [(Kind::Claude, account)];
        let SessionPlace::Folder(0, found) =
            find_provider_session(ID, &accounts, &["/work/app", "/work/copy"])
        else {
            panic!("not refused");
        };
        assert_eq!((found.kind, found.file), (Kind::Claude, file));
    }

    #[test]
    fn a_packed_codex_thread_reads_the_same_and_an_archived_one_is_named() {
        let root = tempfile::tempdir().unwrap();
        let (account, home) = codex_account(root.path());
        let name = format!("rollout-2025-{ID}.jsonl.zst");
        let file = home.join("sessions/2025/03/04").join(&name);
        write(&file, &rollout("/work/app"));
        let packed = zstd::bulk::compress(&std::fs::read(&file).unwrap(), 1).unwrap();
        std::fs::write(&file, packed).unwrap();
        let accounts = [(Kind::Codex, account)];
        let SessionPlace::Folder(0, found) = find_provider_session(ID, &accounts, &["/work/app"])
        else {
            panic!("found");
        };
        assert_eq!(shown(&read_provider_session(&found).unwrap()).len(), 3);

        std::fs::create_dir_all(home.join("archived_sessions")).unwrap();
        std::fs::rename(&file, home.join("archived_sessions").join(&name)).unwrap();
        assert_eq!(
            find_provider_session(ID, &accounts, &["/work/app"]),
            SessionPlace::Archived
        );
    }

    #[test]
    fn an_antigravity_conversation_is_found_by_its_id_and_read() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert_eq!(
            find_antigravity(home, ID, &["/work/app"]),
            SessionPlace::Missing
        );
        std::fs::create_dir_all(home.join("conversations")).unwrap();
        std::fs::write(home.join(format!("conversations/{ID}.db")), "").unwrap();
        // Without a word on its folder it is resumed where it was asked for.
        assert!(matches!(
            find_antigravity(home, ID, &["/work/app"]),
            SessionPlace::Folder(0, _)
        ));
        let list = rusqlite::Connection::open(home.join("conversation_summaries.db")).unwrap();
        list.execute_batch(&format!(
            "CREATE TABLE conversation_summaries(conversation_id text, title text, workspace_uris text);
             INSERT INTO conversation_summaries VALUES('{ID}', 'Read the notes', '[\"file:///work/my%20app\"]');"
        ))
        .unwrap();
        let step = |ix: u32, source: &str, kind: &str, rest: Value| {
            let mut step = json!({"step_index": ix, "source": source, "type": kind,
                "status": "DONE", "created_at": "2025-03-04T10:00:00Z"});
            for (key, value) in rest.as_object().unwrap() {
                step[key] = value.clone();
            }
            step
        };
        write(
            &home.join(format!(
                "brain/{ID}/.system_generated/logs/transcript_full.jsonl"
            )),
            &[
                step(
                    0,
                    "USER_EXPLICIT",
                    "USER_INPUT",
                    json!({"content":
                    "<USER_REQUEST>\nRead both\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"}),
                ),
                step(
                    1,
                    "MODEL",
                    "PLANNER_RESPONSE",
                    json!({"thinking": "Two files",
                    "tool_calls": [{"name": "read_file", "args": {"Path": "a"}},
                        {"name": "read_file", "args": {"Path": "b"}}]}),
                ),
                step(
                    2,
                    "MODEL",
                    "GENERIC",
                    json!({"content":
                    "Created At: 1\nCompleted At: 2\nfirst"}),
                ),
                step(
                    3,
                    "MODEL",
                    "GENERIC",
                    json!({"content": "missing", "status": "ERROR"}),
                ),
                step(
                    4,
                    "SYSTEM",
                    "SYSTEM_MESSAGE",
                    json!({"content": "for the model"}),
                ),
                step(5, "MODEL", "PLANNER_RESPONSE", json!({"content": "Done."})),
            ],
        );
        let SessionPlace::Folder(1, found) =
            find_antigravity(home, ID, &["/work/other", "/work/my app"])
        else {
            panic!("found in the second folder");
        };
        let history = read_provider_session(&found).unwrap();
        assert_eq!(
            shown(&history),
            [
                ("user", "Read both"),
                ("reasoning", "Two files"),
                ("assistant", "Done."),
            ]
        );
        assert_eq!(history.title.as_deref(), Some("Read the notes"));
        let calls = calls(&history);
        assert_eq!(calls[0].output, "first");
        assert_eq!(calls[0].state, ToolState::Completed);
        assert_eq!(calls[1].output, "missing");
        assert_eq!(calls[1].state, ToolState::Failed);
    }

    #[test]
    fn the_deepest_checkout_has_the_session() {
        let found = session(Kind::Codex, ID, "x".into());
        let place = |folder: &str, folders: &[&str]| match place(
            found.clone(),
            Some(folder.into()),
            folders,
        ) {
            SessionPlace::Folder(ix, _) => Some(ix),
            _ => None,
        };
        let folders = ["/work/app", "/work/app/trees/one"];
        assert_eq!(place("/work/app/trees/one/src", &folders), Some(1));
        assert_eq!(place("/work/app/trees", &folders), Some(0));
        assert_eq!(place("/work", &folders), None);
    }
}
