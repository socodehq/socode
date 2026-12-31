//! The earlier turns of a Claude Code session, read from the file Claude Code
//! keeps it in, for a chat that resumes the session by its id
//! (`accounts::Profile::claude_session_files` finds its files and
//! `place_claude_session` the one that a folder's Claude Code resumes).
//!
//! The file is JSON Lines, one event per line in the order they happened: what
//! the user sent, each block of an answer (text, thinking, a tool call) and
//! each tool result, among many kinds of bookkeeping. Its format is Claude
//! Code's own and changes without notice, so a line that is not understood is
//! left out and never an error. Lines are taken in the file's order: the
//! links between them (`parentUuid`) fork at every tool call made beside
//! another and are missing where Claude Code continued an older file, so
//! they do not tell an abandoned branch from the conversation.
//!
//! The rows are history to look at: the chat has the session's id, so its
//! next turn resumes the session instead of handing these rows to the agent.
use super::claude_import::{begin, millis, result_text};
use crate::{
    files::path_key,
    tool::{ToolCall, ToolState},
    transcript::{Row, Transcript},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{BufRead, Seek},
    path::{Path, PathBuf},
};

mod list;
pub use list::{list_claude_sessions, ClaudeSessionEntry};

/// Rows beyond this are left out, oldest first, while the file is read: far
/// more than anyone scrolls back.
const MAX_ROWS: usize = 20_000;

/// What a provider's session file shows of its conversation.
#[derive(Debug, Default)]
pub struct SessionHistory {
    pub rows: Vec<Row>,
    /// The name the provider gave the session, when it has one.
    pub title: Option<String>,
    /// How much of a Claude Code file was read, in bytes: to its end, less a
    /// last line that is still being written.
    pub end: u64,
    /// Whether Claude Code's lines held messages, shown or not.
    pub messages: bool,
}

/// The conversation of the session file at `path`; `None` when the file
/// cannot be opened. A file that stops being readable part way gives what
/// came before.
pub fn read_claude_session(path: &Path) -> Option<SessionHistory> {
    read_claude_session_after(path, 0, 0)
}

/// `read_claude_session_after` up to the first tool call that still waits for
/// its result: rows are not changed once a chat has them, so a call shown
/// early would never get its output.
pub(super) fn read_settled_claude_session(
    path: &Path,
    from: u64,
    after: u64,
) -> Option<SessionHistory> {
    let mut until = u64::MAX;
    loop {
        let (read, waiting) = read_claude_session_until(path, from, after, until)?;
        // Of calls made together, one before the cut can have its result
        // after it: it waits too, then.
        let Some(at) = waiting else {
            return Some(read);
        };
        until = at;
    }
}

/// The conversation from the byte `from` on, without the messages sent at
/// `after` or before (epoch milliseconds; 0 for all).
pub(super) fn read_claude_session_after(
    path: &Path,
    from: u64,
    after: u64,
) -> Option<SessionHistory> {
    Some(read_claude_session_until(path, from, after, u64::MAX)?.0)
}

/// Also returns where the line of the first call without a result starts.
fn read_claude_session_until(
    path: &Path,
    from: u64,
    after: u64,
    until: u64,
) -> Option<(SessionHistory, Option<u64>)> {
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(std::io::SeekFrom::Start(from)).ok()?;
    let mut reader = std::io::BufReader::new(file);
    let mut history = History {
        after,
        ..Default::default()
    };
    let mut end = from;
    let mut line = Vec::new();
    while end < until {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let whole = line.ends_with(b"\n")
                    || serde_json::from_slice::<serde::de::IgnoredAny>(&line).is_ok();
                if !whole {
                    break;
                }
                history.at = end;
                history.line(&line);
                end += read as u64;
            }
        }
    }
    let waiting = history.waiting.values().min().copied();
    let read = SessionHistory {
        end,
        ..history.finish()
    };
    Some((read, waiting))
}

/// Where a session's files are, seen from the folders a chat could resume
/// it in. Claude Code keeps a session under the folder it ran in and
/// `claude --resume` looks nowhere else.
#[derive(Debug, PartialEq, Eq)]
pub enum ClaudeSessionPlace {
    /// No file: there is nothing to show, and Claude Code says whether the
    /// session exists.
    Missing,
    /// This one of the folders asked about has the session, in this file.
    Folder(usize, PathBuf),
    /// A folder that was not asked about has it: its path as the session
    /// recorded it.
    Elsewhere(String),
    /// There are files, and none says clearly which folder it is kept for
    /// (a name cut short, or lines without folders): Claude Code says
    /// whether the session can be resumed.
    Unsure,
}

/// Which of `folders`, the earlier ones first, the session with the files
/// `files` (`accounts::Profile::claude_session_files`) can be resumed in.
pub fn place_claude_session(files: &[PathBuf], folders: &[&str]) -> ClaudeSessionPlace {
    let recorded: Vec<Vec<String>> = files.iter().map(|file| recorded_folders(file)).collect();
    // Several folders have one name (`my_app` and `my-app`): a file under
    // a folder's name is that folder's unless it says it ran in another.
    let name_fits = |file: usize, folder: &str| {
        (kept_under(folder).iter()).any(|name| name_of(&files[file]) == name)
            && !kept_for_another(&recorded[file], name_of(&files[file]), &[folder])
    };
    for (ix, folder) in folders.iter().enumerate() {
        if let Some(file) = (0..files.len()).find(|file| name_fits(*file, folder)) {
            return ClaudeSessionPlace::Folder(ix, files[file].clone());
        }
    }
    // No name fits. A file whose name stands for a folder it recorded is
    // kept for that folder; of any other, only its lines say where it ran.
    let named =
        |ix: usize| (recorded[ix].iter()).find(|cwd| folder_name(cwd) == name_of(&files[ix]));
    for (ix, folder) in folders.iter().enumerate() {
        let ran_in = |file: usize| {
            named(file).is_none() && recorded[file].iter().any(|cwd| same_folder(cwd, folder))
        };
        if let Some(file) = (0..files.len()).find(|file| ran_in(*file)) {
            return ClaudeSessionPlace::Folder(ix, files[file].clone());
        }
    }
    if files.is_empty() {
        return ClaudeSessionPlace::Missing;
    }
    match (0..files.len()).map(named).collect::<Option<Vec<_>>>() {
        Some(folders) => ClaudeSessionPlace::Elsewhere(folders[0].clone()),
        None => ClaudeSessionPlace::Unsure,
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Whether a session file under the name `name`, with the folders `recorded`
/// in its lines, says it is kept for a folder that is none of `folders`:
/// the folders it recorded that the name stands for are all other ones. A
/// file that recorded no such folder says nothing.
fn kept_for_another(recorded: &[String], name: &str, folders: &[&str]) -> bool {
    let mut named = (recorded.iter()).filter(|cwd| folder_name(cwd) == name);
    let ours = |cwd: &String| folders.iter().any(|folder| same_folder(cwd, folder));
    named
        .next()
        .is_some_and(|first| !ours(first) && !named.any(ours))
}

/// The names Claude Code keeps the sessions of `folder` under: for its path
/// as given and, of a real folder, as resolved.
pub(crate) fn kept_under(folder: &str) -> Vec<String> {
    let folder = match folder.trim_end_matches('/') {
        "" => folder,
        trimmed => trimmed,
    };
    let resolved = std::fs::canonicalize(folder).ok();
    let mut names = vec![folder_name(folder)];
    names.extend((resolved.as_deref().and_then(Path::to_str)).map(folder_name));
    names
}

/// The name Claude Code keeps the sessions of the folder `cwd` under: the
/// path with a dash for every UTF-16 unit that is no ASCII letter or digit.
fn folder_name(cwd: &str) -> String {
    (cwd.encode_utf16())
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => byte as char,
            _ => '-',
        })
        .collect()
}

fn name_of(file: &Path) -> &str {
    (file.parent().and_then(Path::file_name))
        .and_then(|name| name.to_str())
        .unwrap_or("")
}

/// The folders the session in `file` says it ran in, from its first lines,
/// in their order.
fn recorded_folders(file: &Path) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Line {
        cwd: Option<String>,
    }
    let mut folders = Vec::new();
    let Ok(opened) = std::fs::File::open(file) else {
        return folders;
    };
    let mut reader = std::io::BufReader::new(opened);
    let mut line = Vec::new();
    for _ in 0..200 {
        line.clear();
        if !matches!(reader.read_until(b'\n', &mut line), Ok(read) if read > 0) {
            break;
        }
        match serde_json::from_slice(&line) {
            Ok(Line { cwd: Some(cwd) }) if !folders.contains(&cwd) => folders.push(cwd),
            _ => {}
        }
    }
    folders
}

/// The tags of the notes Claude Code writes in the user's place: commands
/// and their output, hooks, reminders, what the editor has open and
/// messages from tasks.
const NOTES: &[&str] = &[
    "bash-input",
    "bash-stderr",
    "bash-stdout",
    "ci-monitor-event",
    "command-args",
    "command-message",
    "command-name",
    "ide_diagnostics",
    "ide_opened_file",
    "ide_selection",
    "launch-selected-element",
    "local-command-caveat",
    "local-command-stderr",
    "local-command-stdout",
    "system-reminder",
    "task-notification",
    "user-prompt-submit-hook",
];

/// Whether `text` is one of Claude Code's notes rather than what the user
/// wrote, which may begin with a tag of its own.
fn note(text: &str) -> bool {
    // What stopping a turn leaves in the user's place.
    let stopped = (text.trim().strip_prefix("[Request interrupted by user"))
        .is_some_and(|rest| rest.ends_with(']') && !rest.contains('\n'));
    stopped
        || (text.trim_start().strip_prefix('<'))
            .and_then(|rest| rest.split_once('>'))
            .is_some_and(|(tag, _)| NOTES.contains(&tag))
}

/// The rows of a session file as its lines are read. Codex's and
/// Antigravity's files fill it too (`store/provider_session.rs`).
pub(super) struct History {
    transcript: Transcript,
    /// The most rows to keep (`MAX_ROWS`).
    cap: usize,
    /// Messages sent at this time or before are left out (`0`: none are).
    after: u64,
    /// How many rows were left out at the start so far.
    dropped: usize,
    /// Every tool call seen, by call id, with its row counted from the
    /// file's first while it waits for its result: a result is on a later
    /// line than its call.
    calls: HashMap<String, Option<usize>>,
    /// Where the line being read starts in the file.
    at: u64,
    /// The calls that can still get a result, with where their lines start.
    /// The next prompt ends the wait for one that was cut short.
    waiting: HashMap<String, u64>,
    /// The name the user or the app that ran the session gave it.
    custom_title: Option<String>,
    /// The name Claude Code made up from the conversation.
    ai_title: Option<String>,
    /// Whether a message of the session's own was seen, and one of a
    /// subagent's.
    own_lines: bool,
    subagent_lines: bool,
    /// The folders the lines say the session ran in, in their order.
    folders: Vec<String>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            transcript: Transcript::default(),
            cap: MAX_ROWS,
            after: 0,
            dropped: 0,
            calls: HashMap::new(),
            at: 0,
            waiting: HashMap::new(),
            custom_title: None,
            ai_title: None,
            own_lines: false,
            subagent_lines: false,
            folders: Vec::new(),
        }
    }
}

impl History {
    fn line(&mut self, line: &[u8]) {
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let name = |value: &Value| {
            (value.as_str().map(str::trim))
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        };
        if let Some(cwd) = line["cwd"].as_str() {
            if !self.folders.iter().any(|folder| folder == cwd) {
                self.folders.push(cwd.to_owned());
            }
        }
        let kind = line["type"].as_str().unwrap_or("");
        if self.after > 0
            && matches!(kind, "user" | "assistant")
            && millis(&line["timestamp"]).is_none_or(|at| at <= self.after)
        {
            return;
        }
        match kind {
            "custom-title" => {
                self.custom_title = name(&line["customTitle"]).or(self.custom_title.take())
            }
            "ai-title" => self.ai_title = name(&line["aiTitle"]).or(self.ai_title.take()),
            // A subagent's own conversation, kept beside the main one.
            "user" | "assistant" if line["isSidechain"] == true => self.subagent_lines = true,
            "user" => {
                self.own_lines = true;
                self.user(&line)
            }
            "assistant" => {
                self.own_lines = true;
                self.assistant(&line)
            }
            // Summaries, compaction marks, attachments, queue and file
            // bookkeeping, and whatever a later Claude Code adds.
            _ => {}
        }
        self.bound();
    }

    /// Called after each line, long before the file ends, so that a session
    /// of any length is read in a bounded space.
    pub(super) fn bound(&mut self) {
        if self.transcript.rows.len() > 2 * self.cap {
            self.trim();
        }
    }

    /// A message or a thought; nothing for a blank one.
    pub(super) fn say(&mut self, role: &str, text: &str, sent_at: Option<u64>) {
        if !text.trim().is_empty() {
            begin(&mut self.transcript, role, text, sent_at);
        }
    }

    /// Leaves the most recent `cap` rows, from the first prompt in them.
    fn trim(&mut self) {
        let rows = &mut self.transcript.rows;
        let Some(from) = rows.len().checked_sub(self.cap).filter(|from| *from > 0) else {
            return;
        };
        let prompt = (from..rows.len()).find(|&ix| rows[ix].role == "user" && rows[ix].first);
        let start = prompt.unwrap_or(from);
        rows.drain(..start);
        self.dropped += start;
    }

    fn user(&mut self, line: &Value) {
        let mut parts: Vec<&str> = Vec::new();
        match &line["message"]["content"] {
            Value::String(text) => parts.push(text),
            Value::Array(blocks) => {
                for block in blocks {
                    match block["type"].as_str().unwrap_or("") {
                        "tool_result" => self.result(block),
                        "text" => parts.extend(block["text"].as_str()),
                        "image" => parts.push("[Image]"),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        // Lines Claude Code wrote in the user's place: context for the
        // model, the summary a compaction leaves, and messages from tasks
        // and other agents.
        let origin = &line["origin"]["kind"];
        if line["isMeta"] == true
            || line["isCompactSummary"] == true
            || line["isVisibleInTranscriptOnly"] == true
            || !(origin.is_null() || origin == "human")
        {
            return;
        }
        // A note is a whole message, or a whole block beside what was typed.
        parts.retain(|text| !text.trim().is_empty() && !note(text));
        if !parts.is_empty() {
            self.waiting.clear();
            let sent_at = millis(&line["timestamp"]);
            begin(&mut self.transcript, "user", &parts.join("\n\n"), sent_at);
        }
    }

    fn assistant(&mut self, line: &Value) {
        // Claude Code's own words about a request that failed, not an answer.
        if line["isApiErrorMessage"] == true || line["message"]["model"] == "<synthetic>" {
            return;
        }
        let start = self.transcript.rows.len();
        for block in line["message"]["content"].as_array().into_iter().flatten() {
            let text = |key: &str| block[key].as_str().filter(|text| !text.trim().is_empty());
            match block["type"].as_str().unwrap_or("") {
                "text" => {
                    if let Some(text) = text("text") {
                        begin(&mut self.transcript, "assistant", text, None);
                    }
                }
                "thinking" => {
                    if let Some(text) = text("thinking") {
                        begin(&mut self.transcript, "reasoning", text, None);
                    }
                }
                "tool_use" => self.call(block),
                _ => {}
            }
        }
        if let Some(first) = self.transcript.rows.get_mut(start) {
            first.sent_at = millis(&line["timestamp"]);
        }
    }

    /// A tool call as the provider's own turns record it, so the transcript
    /// draws it the same way.
    fn call(&mut self, block: &Value) {
        self.open_call(
            block["id"].as_str().unwrap_or(""),
            block["name"].as_str().unwrap_or("Tool"),
            serde_json::to_string_pretty(&block["input"]).unwrap_or_default(),
        );
    }

    pub(super) fn open_call(&mut self, id: &str, name: &str, input: String) {
        // A call written twice is one call.
        if id.is_empty() || self.calls.contains_key(id) {
            return;
        }
        let mut call = ToolCall::new(id, name);
        call.input = input;
        call.refresh_agent_input();
        // History, never a call still running: one that was cut short stays
        // without output.
        call.state = ToolState::Completed;
        let row = self.transcript.begin("tool");
        self.transcript.rows[row].sent_at = None;
        self.transcript.rows[row].text = serde_json::to_string(&call).unwrap_or_default();
        self.calls.insert(id.to_owned(), Some(row + self.dropped));
        self.waiting.insert(id.to_owned(), self.at);
    }

    fn result(&mut self, block: &Value) {
        // Images are named, not copied: the session file keeps them whole.
        let output =
            (block["content"].as_str().map(str::to_owned)).unwrap_or_else(|| result_text(block));
        let id = block["tool_use_id"].as_str().unwrap_or("");
        self.close_call(id, output, block["is_error"] == true);
    }

    pub(super) fn close_call(&mut self, id: &str, output: String, failed: bool) {
        self.waiting.remove(id);
        let waiting = self.calls.get_mut(id);
        // Its first result, of a call whose row is still kept.
        let row = (waiting.and_then(Option::take)).and_then(|row| row.checked_sub(self.dropped));
        let Some(row) = row.and_then(|row| self.transcript.rows.get_mut(row)) else {
            return;
        };
        let Ok(mut call) = serde_json::from_str::<ToolCall>(&row.text) else {
            return;
        };
        call.output = output;
        call.bound_output();
        if failed {
            call.state = ToolState::Failed;
        }
        row.text = serde_json::to_string(&call).unwrap_or_default();
    }

    pub(super) fn finish(mut self) -> SessionHistory {
        self.trim();
        SessionHistory {
            rows: self.transcript.rows,
            title: self.custom_title.or(self.ai_title),
            end: 0,
            messages: self.own_lines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(lines: &[Value]) -> SessionHistory {
        let mut history = History::default();
        for line in lines {
            history.line(line.to_string().as_bytes());
        }
        history.finish()
    }

    fn user(at: &str, content: Value) -> Value {
        json!({"type": "user", "uuid": at, "parentUuid": null, "isSidechain": false,
            "timestamp": at, "cwd": "/work/project", "sessionId": "s",
            "message": {"role": "user", "content": content}})
    }

    fn assistant(at: &str, content: Value) -> Value {
        json!({"type": "assistant", "uuid": at, "parentUuid": null, "isSidechain": false,
            "timestamp": at, "cwd": "/work/project", "sessionId": "s",
            "message": {"id": "m", "role": "assistant", "model": "claude-test",
                "content": content}})
    }

    fn with(mut line: Value, key: &str, value: Value) -> Value {
        line[key] = value;
        line
    }

    fn shown(rows: &[Row]) -> Vec<(&str, &str)> {
        (rows.iter())
            .map(|row| (row.role.as_str(), row.text.as_str()))
            .collect()
    }

    fn tool(row: &Row) -> ToolCall {
        serde_json::from_str(&row.text).unwrap()
    }

    #[test]
    fn prompts_and_answers_keep_their_order_and_times() {
        let session = read(&[
            user("2025-03-04T10:00:00.000Z", json!("Rename the helper")),
            assistant(
                "2025-03-04T10:00:02.500Z",
                json!([{"type": "thinking", "thinking": "Find it first", "signature": "x"}]),
            ),
            assistant(
                "2025-03-04T10:00:03.000Z",
                json!([{"type": "text", "text": "Renamed it."}]),
            ),
            user(
                "2025-03-04T10:05:00.000Z",
                json!([{"type": "text", "text": "And the tests?"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}]),
            ),
            assistant(
                "2025-03-04T10:05:01.000Z",
                json!([{"type": "thinking", "thinking": "", "signature": "x"},
                    {"type": "text", "text": "They pass."}]),
            ),
        ]);
        assert_eq!(
            shown(&session.rows),
            [
                ("user", "Rename the helper"),
                ("reasoning", "Find it first"),
                ("assistant", "Renamed it."),
                ("user", "And the tests?\n\n[Image]"),
                ("assistant", "They pass."),
            ]
        );
        assert_eq!(session.rows[0].sent_at, Some(1_741_082_400_000));
        assert_eq!(session.rows[1].sent_at, Some(1_741_082_402_500));
        assert_eq!(session.rows[3].sent_at, Some(1_741_082_700_000));
        assert_eq!(session.title, None);
    }

    #[test]
    fn a_tool_call_takes_the_result_a_later_line_has() {
        let session = read(&[
            user("2025-03-04T10:00:00.000Z", json!("List the files")),
            assistant(
                "2025-03-04T10:00:01.000Z",
                json!([{"type": "tool_use", "id": "call-1", "name": "Bash",
                    "input": {"command": "ls", "description": "List files"}}]),
            ),
            assistant(
                "2025-03-04T10:00:01.100Z",
                json!([{"type": "tool_use", "id": "call-2", "name": "Read",
                    "input": {"file_path": "/work/project/missing.rs"}}]),
            ),
            assistant(
                "2025-03-04T10:00:01.200Z",
                json!([{"type": "tool_use", "id": "call-3", "name": "Read",
                    "input": {"file_path": "/work/project/logo.png"}}]),
            ),
            // Results of calls made together come back in any order.
            user(
                "2025-03-04T10:00:02.000Z",
                json!([{"type": "tool_result", "tool_use_id": "call-2", "is_error": true,
                    "content": "File does not exist."}]),
            ),
            user(
                "2025-03-04T10:00:02.100Z",
                json!([{"type": "tool_result", "tool_use_id": "call-1",
                    "content": [{"type": "text", "text": "main.rs"}, {"type": "text", "text": "lib.rs"}]}]),
            ),
            user(
                "2025-03-04T10:00:02.200Z",
                json!([{"type": "tool_result", "tool_use_id": "unknown", "content": "stray"}]),
            ),
            assistant(
                "2025-03-04T10:00:03.000Z",
                json!([{"type": "text", "text": "Two files."}]),
            ),
        ]);
        assert_eq!(
            (session.rows.iter().map(|row| row.role.as_str())).collect::<Vec<_>>(),
            ["user", "tool", "tool", "tool", "assistant"]
        );
        let bash = tool(&session.rows[1]);
        assert_eq!((bash.id.as_str(), bash.name.as_str()), ("call-1", "Bash"));
        assert_eq!(bash.state, ToolState::Completed);
        assert_eq!(bash.output, "main.rs\n\nlib.rs");
        let input: Value = serde_json::from_str(&bash.input).unwrap();
        assert_eq!(input["command"], "ls");
        let read = tool(&session.rows[2]);
        assert_eq!(read.state, ToolState::Failed);
        assert_eq!(read.output, "File does not exist.");
        // Cut short before its result: history, not a call still running.
        let unanswered = tool(&session.rows[3]);
        assert_eq!(unanswered.state, ToolState::Completed);
        assert_eq!(unanswered.output, "");
    }

    #[test]
    fn lines_claude_code_wrote_for_itself_are_left_out() {
        let at = "2025-03-04T10:00:00.000Z";
        let session = read(&[
            json!({"type": "summary", "summary": "An older name", "leafUuid": "x"}),
            json!({"type": "file-history-snapshot", "messageId": "x", "snapshot": {}}),
            json!({"type": "queue-operation", "operation": "enqueue", "content": "queued", "timestamp": at}),
            json!({"type": "last-prompt", "lastPrompt": "not a row", "sessionId": "s"}),
            json!({"type": "attachment", "attachment": {"type": "note"}, "timestamp": at}),
            user(at, json!("Shown")),
            with(
                user(at, json!("Context for the model")),
                "isMeta",
                json!(true),
            ),
            with(
                user(at, json!("The story so far")),
                "isCompactSummary",
                json!(true),
            ),
            with(
                user(at, json!("Transcript only")),
                "isVisibleInTranscriptOnly",
                json!(true),
            ),
            with(
                user(at, json!("Inside a subagent")),
                "isSidechain",
                json!(true),
            ),
            with(
                assistant(at, json!([{"type": "text", "text": "A subagent's answer"}])),
                "isSidechain",
                json!(true),
            ),
            with(
                user(at, json!("A task finished")),
                "origin",
                json!({"kind": "task-notification"}),
            ),
            with(user(at, json!("Typed")), "origin", json!({"kind": "human"})),
            user(at, json!("<system-reminder>Remember</system-reminder>")),
            user(at, json!("  <task-notification>\n<status>done</status>")),
            user(
                at,
                json!([{"type": "text", "text": "[Request interrupted by user]"}]),
            ),
            user(at, json!("[Request interrupted by user for tool use]")),
            user(
                at,
                json!([{"type": "text", "text": "<ide_opened_file>The user opened a file</ide_opened_file>"},
                    {"type": "text", "text": "[Request interrupted by user] is what it printed"}]),
            ),
            user(at, json!("<Vec<u8>> or a slice, which is better here?")),
            user(
                at,
                json!("<div> is never closed. <system-reminder> is not mine"),
            ),
            user(at, json!("<command-name>/clear</command-name>")),
            user(
                at,
                json!("<local-command-stdout>done</local-command-stdout>"),
            ),
            user(
                at,
                json!([{"type": "text", "text": "<system-reminder>Remember</system-reminder>"},
                    {"type": "text", "text": "Kept beside a reminder"}]),
            ),
            json!({"type": "system", "subtype": "compact_boundary", "content": "Compacted",
                "timestamp": at, "isSidechain": false}),
            with(
                assistant(at, json!([{"type": "text", "text": "The request failed"}])),
                "isApiErrorMessage",
                json!(true),
            ),
            json!({"type": "assistant", "timestamp": at, "message": {"model": "<synthetic>",
                "content": [{"type": "text", "text": "No response requested."}]}}),
            assistant(at, json!([{"type": "text", "text": "Answered"}])),
        ]);
        assert_eq!(
            shown(&session.rows),
            [
                ("user", "Shown"),
                ("user", "Typed"),
                ("user", "[Request interrupted by user] is what it printed"),
                ("user", "<Vec<u8>> or a slice, which is better here?"),
                (
                    "user",
                    "<div> is never closed. <system-reminder> is not mine"
                ),
                ("user", "Kept beside a reminder"),
                ("assistant", "Answered"),
            ]
        );
    }

    #[test]
    fn unknown_and_malformed_lines_are_skipped() {
        let mut history = History::default();
        let lines: [&[u8]; 9] = [
            b"",
            b"\n",
            b"not json at all\n",
            b"{\"type\": \"user\", \"message\": {\"content\": \"cut sho",
            b"[1, 2, 3]\n",
            b"\"user\"\n",
            b"{\"type\": \"a-kind-from-the-future\", \"message\": {\"content\": \"x\"}}\n",
            b"{\"type\": \"user\", \"message\": {\"content\": \"\xff\xfe\"}}\n",
            b"{\"type\": \"user\", \"timestamp\": 12, \"message\": {\"content\": \"No time\"}}\n",
        ];
        for line in lines {
            history.line(line);
        }
        // Fields of another shape than expected.
        for line in [
            json!({"type": "user"}),
            json!({"type": "user", "message": "text"}),
            json!({"type": "user", "message": {"content": 7}}),
            json!({"type": "user", "message": {"content": [7, {"type": "text"}, {"type": "tool_result"}]}}),
            json!({"type": "assistant", "message": {"content": "text"}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Bash"}, {"type": "text", "text": 3}]}}),
            json!({"type": 5}),
        ] {
            history.line(line.to_string().as_bytes());
        }
        let session = history.finish();
        assert_eq!(shown(&session.rows), [("user", "No time")]);
        assert_eq!(session.rows[0].sent_at, None);
    }

    #[test]
    fn the_session_s_own_name_is_its_title() {
        let named = |lines: &[Value]| read(lines).title;
        let ai = json!({"type": "ai-title", "aiTitle": "Made up", "sessionId": "s"});
        let custom =
            |name: &str| json!({"type": "custom-title", "customTitle": name, "sessionId": "s"});
        assert_eq!(named(std::slice::from_ref(&ai)).as_deref(), Some("Made up"));
        // The given name wins wherever it stands, and the last one given.
        assert_eq!(
            named(&[custom("First"), custom(" Second "), custom(" "), ai]).as_deref(),
            Some("Second")
        );
        assert_eq!(
            named(&[user("2025-03-04T10:00:00.000Z", json!("Hi"))]),
            None
        );
    }

    #[test]
    fn a_call_written_twice_is_one_row_with_its_first_result() {
        let at = "2025-03-04T10:00:00.000Z";
        let call = || {
            assistant(
                at,
                json!([{"type": "tool_use", "id": "call-1", "name": "Bash", "input": {"command": "ls"}}]),
            )
        };
        let result = |text: &str| {
            user(
                at,
                json!([{"type": "tool_result", "tool_use_id": "call-1", "content": text}]),
            )
        };
        let session = read(&[call(), call(), result("first"), call(), result("second")]);
        assert_eq!(session.rows.len(), 1);
        assert_eq!(tool(&session.rows[0]).output, "first");
    }

    fn capped(cap: usize) -> History {
        History {
            cap,
            ..History::default()
        }
    }

    #[test]
    fn a_very_long_session_keeps_its_most_recent_turns() {
        let at = "2025-03-04T10:00:00.000Z";
        let mut history = capped(10);
        for turn in 0..100 {
            history.line(
                user(at, json!(format!("Question {turn}")))
                    .to_string()
                    .as_bytes(),
            );
            let call = json!([{"type": "tool_use", "id": format!("call-{turn}"), "name": "Bash", "input": {}}]);
            history.line(assistant(at, call).to_string().as_bytes());
            // Never more than twice the cap, however long the file is.
            assert!(history.transcript.rows.len() <= 20);
            let result = json!([{"type": "tool_result", "tool_use_id": format!("call-{turn}"),
                "content": format!("Output {turn}")}]);
            history.line(user(at, result).to_string().as_bytes());
            let answer = json!([{"type": "text", "text": format!("Answer {turn}")}]);
            history.line(assistant(at, answer).to_string().as_bytes());
        }
        // The result of a call whose row is gone changes no other row.
        let late = json!([{"type": "tool_result", "tool_use_id": "call-0", "content": "late"}]);
        history.line(user(at, late).to_string().as_bytes());
        let rows = history.finish().rows;
        // Whole turns of three rows: it begins at a prompt.
        assert_eq!(rows.len(), 9);
        assert_eq!(shown(&rows)[0], ("user", "Question 97"));
        for (turn, rows) in (97..100).zip(rows.chunks(3)) {
            assert_eq!(tool(&rows[1]).id, format!("call-{turn}"));
            assert_eq!(tool(&rows[1]).output, format!("Output {turn}"));
            assert_eq!(rows[2].text, format!("Answer {turn}"));
        }
    }

    #[test]
    fn a_cap_window_without_a_prompt_keeps_the_last_rows() {
        let at = "2025-03-04T10:00:00.000Z";
        let mut history = capped(4);
        history.line(user(at, json!("One long task")).to_string().as_bytes());
        for step in 0..30 {
            let text = json!([{"type": "text", "text": format!("Step {step}")}]);
            history.line(assistant(at, text).to_string().as_bytes());
        }
        let rows = history.finish().rows;
        assert_eq!(
            (rows.iter().map(|row| row.text.as_str())).collect::<Vec<_>>(),
            ["Step 26", "Step 27", "Step 28", "Step 29"]
        );
    }

    #[test]
    fn a_session_is_resumed_in_the_folder_whose_name_its_file_is_under() {
        let home = tempfile::tempdir().unwrap();
        let keep = |folder: &str, cwd: &str| {
            let dir = home.path().join("projects").join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("session.jsonl");
            let lines = [
                json!({"type": "mode", "sessionId": "s"}).to_string(),
                "half a line".into(),
                user("2025-03-04T10:00:00.000Z", json!("Hi"))
                    .to_string()
                    .replace("/work/project", cwd),
            ];
            std::fs::write(&file, lines.join("\n")).unwrap();
            file
        };
        assert_eq!(folder_name("/work/my_app.v2"), "-work-my-app-v2");
        // One dash for each UTF-16 unit, two for a character beyond them.
        assert_eq!(folder_name("/a\u{e9}/\u{1f600}b"), "-a----b");

        assert_eq!(
            place_claude_session(&[], &["/work/app"]),
            ClaudeSessionPlace::Missing
        );
        let other = keep("-work-another", "/work/another");
        let app = keep("-work-app", "/work/app");
        let copy = keep("-work-app-copy", "/work/app-copy");
        let files = [other.clone(), app.clone(), copy.clone()];
        // The same id in several folders: the folder asked about first wins,
        // whatever the files' order.
        assert_eq!(
            place_claude_session(&files, &["/work/app", "/work/app-copy"]),
            ClaudeSessionPlace::Folder(0, app.clone())
        );
        // A process is never in "folder/".
        assert_eq!(
            place_claude_session(&files, &["/work/app/"]),
            ClaudeSessionPlace::Folder(0, app)
        );
        assert_eq!(
            place_claude_session(&files, &["/work/none", "/work/app-copy", "/work/app"]),
            ClaudeSessionPlace::Folder(1, copy)
        );
        // Under another folder only: named as the session recorded it.
        assert_eq!(
            place_claude_session(&[other], &["/work/app"]),
            ClaudeSessionPlace::Elsewhere("/work/another".into())
        );
        // A session that began in one folder and is kept under another is
        // named by the one that resumes it.
        let moved = home.path().join("projects").join("-work-moved");
        std::fs::create_dir_all(&moved).unwrap();
        let moved = moved.join("session.jsonl");
        std::fs::write(
            &moved,
            format!(
                "{}\n{}",
                json!({"type": "user", "cwd": "/work/began"}),
                json!({"type": "user", "cwd": "/work/moved"})
            ),
        )
        .unwrap();
        assert_eq!(
            place_claude_session(std::slice::from_ref(&moved), &["/work/began"]),
            ClaudeSessionPlace::Elsewhere("/work/moved".into())
        );
        // A real folder is also known by its resolved path.
        let real = std::fs::canonicalize(home.path()).unwrap();
        let resolved = keep(&folder_name(real.to_str().unwrap()), "/elsewhere");
        let asked = home.path().to_str().unwrap();
        assert_eq!(
            place_claude_session(std::slice::from_ref(&resolved), &[asked]),
            ClaudeSessionPlace::Folder(0, resolved)
        );
        // A name that stands for none of the folders the session recorded
        // (cut short and hashed, for one): any folder it ran in resumes it,
        // not only the first, and by its resolved path too.
        let long = format!("/work/{}", "deep/".repeat(60));
        let cut = home
            .path()
            .join("projects")
            .join(format!("{}-abc123", &folder_name(&long)[..200]));
        std::fs::create_dir_all(&cut).unwrap();
        let cut = cut.join("session.jsonl");
        let lines = [
            json!({"type": "user", "cwd": "/work/began"}),
            json!({"type": "user", "cwd": long}),
            json!({"type": "user", "cwd": real.to_str().unwrap()}),
        ];
        std::fs::write(&cut, lines.map(|line| line.to_string()).join("\n")).unwrap();
        let cut_files = std::slice::from_ref(&cut);
        assert_eq!(
            place_claude_session(cut_files, &[&long]),
            ClaudeSessionPlace::Folder(0, cut.clone())
        );
        assert_eq!(
            place_claude_session(cut_files, &["/work/none", asked]),
            ClaudeSessionPlace::Folder(1, cut.clone())
        );
        // Two folders with one name: the file is kept for the one it
        // recorded, and is another folder's for the other.
        let ours = keep("-work-my-app", "/work/my_app");
        let ours = std::slice::from_ref(&ours);
        assert_eq!(
            place_claude_session(ours, &["/work/my_app"]),
            ClaudeSessionPlace::Folder(0, ours[0].clone())
        );
        assert_eq!(
            place_claude_session(ours, &["/work/my-app", "/work/my.app"]),
            ClaudeSessionPlace::Elsewhere("/work/my_app".into())
        );
        // Not known to belong elsewhere: never refused.
        assert_eq!(
            place_claude_session(cut_files, &["/work/app"]),
            ClaudeSessionPlace::Unsure
        );
        let silent = home.path().join("projects").join("-work-silent");
        std::fs::create_dir_all(&silent).unwrap();
        let silent = silent.join("session.jsonl");
        std::fs::write(&silent, json!({"type": "mode"}).to_string()).unwrap();
        assert_eq!(
            place_claude_session(&[silent], &["/work/app"]),
            ClaudeSessionPlace::Unsure
        );
    }

    #[test]
    fn a_file_is_read_as_far_as_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        assert!(read_claude_session(&path).is_none(), "no file, no history");
        let lines = [
            json!({"type": "custom-title", "customTitle": "Helper rename", "sessionId": "s"})
                .to_string(),
            "{\"type\": \"user\", half a line".into(),
            user("2025-03-04T10:00:00.000Z", json!("Rename the helper")).to_string(),
            assistant(
                "2025-03-04T10:00:03.000Z",
                json!([{"type": "text", "text": "Renamed it."}]),
            )
            .to_string(),
        ];
        // The last line has no line break, as when Claude Code is writing.
        std::fs::write(&path, lines.join("\n")).unwrap();
        let history = read_claude_session(&path).unwrap();
        assert_eq!(history.title.as_deref(), Some("Helper rename"));
        assert_eq!(
            shown(&history.rows),
            [("user", "Rename the helper"), ("assistant", "Renamed it.")]
        );
        assert_eq!(history.rows[0].sent_at, Some(1_741_082_400_000));
    }
}
