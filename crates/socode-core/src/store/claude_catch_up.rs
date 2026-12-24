//! Keeps a chat level with its Claude Code session when the conversation goes
//! on outside the app (Claude's desktop app, a terminal, another editor).
//!
//! Claude Code adds every turn to the session's one file, the app's own turns
//! included. A mark per chat says how far into that file the chat is: what
//! comes after it was said elsewhere and is added at the chat's end. Rows a
//! chat already has are never changed.
use super::claude_session::{read_claude_session_after, read_settled_claude_session};
use super::provider_session::claude_session_file;
use super::{ProviderSession, Store};
use crate::{accounts::Profile, transcript::Row};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How much of a session's file a chat shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    /// The provider's session the file is of.
    session: String,
    /// The bytes of the file that are in the chat.
    end: u64,
    /// When the app's last turn ended. Its last lines can reach the file
    /// after `end` was taken; they are older than this.
    #[serde(default)]
    at: u64,
    /// The process of the app that runs a turn of the chat. One that is not
    /// this process quit during the turn, and `end` is from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    running: Option<u32>,
}

pub(super) fn key(id: i64) -> String {
    format!("claude-read:{id}")
}

/// What was said in a chat's session since the chat last had all of it.
pub struct Unseen {
    pub rows: Vec<Row>,
    /// Whether Claude Code knows more than a process started before it does;
    /// not every message has a row (a compaction's summary).
    pub messages: bool,
    /// The mark this was read from and the one it leads to.
    from: Option<Mark>,
    to: Mark,
}

/// A chat and the Claude Code session it continues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeChat {
    pub id: i64,
    pub session: String,
    pub account: Profile,
    /// The folder its turns run in.
    pub folder: String,
}

/// The end of a session's file (`ClaudeChat::caught_up`).
pub struct CaughtUp(Mark);

/// Where the chat is in its session, read before the file.
pub struct ClaudePlace {
    mark: Option<Mark>,
    /// When the chat's rows last changed.
    changed: u64,
}

impl ClaudeChat {
    /// The session's file, for a chat whose folder has it. It reads folders.
    pub fn file(&self) -> Option<PathBuf> {
        claude_session_file(&self.account, &self.session, &self.folder)
    }

    /// The turns the chat does not have; `None` when there are none. It finds
    /// and reads a file that can be large: off the UI thread and without the
    /// store.
    ///
    /// A tool call that still runs elsewhere, and what follows it, comes once
    /// it has its result; with `unsettled` it comes as it is, for a turn that
    /// starts in the chat now.
    pub fn unseen(&self, place: ClaudePlace, unsettled: bool) -> Option<Unseen> {
        let file = self.file()?;
        let length = std::fs::metadata(&file).ok()?.len();
        let (from, after) = match &place.mark {
            // The chat went on to another session, or the file was written
            // anew: nothing says what of it the chat has.
            Some(mark) if mark.session != self.session || mark.end > length => {
                return Some(self.level(place.mark, length));
            }
            // The turn's own lines are being written, for whichever window it
            // runs in.
            Some(mark) if mark.running == Some(std::process::id()) => return None,
            Some(mark) if mark.running.is_some() => (mark.end, place.changed),
            Some(mark) => (mark.end, mark.at),
            // A chat from before there were marks: what is newer than its
            // last change.
            None => (0, place.changed),
        };
        if from == length {
            return None;
        }
        let read = if unsettled {
            read_claude_session_after(&file, from, after)?
        } else {
            read_settled_claude_session(&file, from, after)?
        };
        if read.end == from {
            return None;
        }
        Some(Unseen {
            to: Mark {
                session: self.session.clone(),
                end: read.end,
                at: after,
                running: None,
            },
            rows: read.rows,
            messages: read.messages,
            from: place.mark,
        })
    }

    fn level(&self, from: Option<Mark>, end: u64) -> Unseen {
        let to = Mark {
            session: self.session.clone(),
            end,
            at: crate::time::now_ms(),
            running: None,
        };
        Unseen {
            rows: Vec::new(),
            messages: false,
            from,
            to,
        }
    }

    /// The chat has all of the session: a turn of the app ended, and its lines
    /// are in the file and its rows in the chat. What was said elsewhere
    /// during it counts as shown too, since nothing tells the two apart.
    /// Off the UI thread and without the store, as `unseen`.
    pub fn caught_up(&self) -> CaughtUp {
        let length = self
            .file()
            .and_then(|file| std::fs::metadata(file).ok())
            .map_or(0, |file| file.len());
        CaughtUp(self.level(None, length).to)
    }
}

impl Store {
    fn claude_mark(&self, id: i64) -> Result<Option<Mark>, String> {
        // One that cannot be read counts as none.
        Ok(self
            .setting(&key(id))?
            .and_then(|saved| serde_json::from_str(&saved).ok()))
    }

    fn save_claude_mark(&self, id: i64, mark: &Mark) -> Result<(), String> {
        let saved = serde_json::to_string(mark).map_err(|e| e.to_string())?;
        self.save_setting(&key(id), &saved)
    }

    /// Where the chat `id` is in its session.
    pub fn claude_place(&self, id: i64) -> Result<ClaudePlace, String> {
        Ok(ClaudePlace {
            mark: self.claude_mark(id)?,
            changed: self.changed_at(id)?,
        })
    }

    /// Adds `unseen` to the chat after the `shown` rows its history loaded
    /// with. False when the chat moved on since it was read; nothing is
    /// written then.
    pub fn add_unseen(&mut self, id: i64, shown: usize, unseen: &Unseen) -> Result<bool, String> {
        if self.claude_mark(id)? != unseen.from {
            return Ok(false);
        }
        // The rows first: a mark without them would lose the turns.
        if !unseen.rows.is_empty() {
            self.write_rows(id, shown, &unseen.rows)?;
        }
        self.save_claude_mark(id, &unseen.to)?;
        Ok(true)
    }

    /// The chat `id` was made with what `session`'s file held up to `end`.
    pub fn resumed_claude(
        &self,
        id: i64,
        session: &ProviderSession,
        end: u64,
    ) -> Result<(), String> {
        let mark = Mark {
            session: session.id.clone(),
            end,
            at: 0,
            running: None,
        };
        self.save_claude_mark(id, &mark)
    }

    /// A turn of the app starts in the chat, which has all of its session.
    pub fn claude_turn_started(&self, id: i64) -> Result<(), String> {
        match self.claude_mark(id)? {
            Some(mark) => self.save_claude_mark(
                id,
                &Mark {
                    running: Some(std::process::id()),
                    ..mark
                },
            ),
            None => Ok(()),
        }
    }

    pub fn claude_turn_ended(&self, id: i64, caught_up: &CaughtUp) -> Result<(), String> {
        self.save_claude_mark(id, &caught_up.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Kind;
    use serde_json::json;
    use std::io::Write;

    const ID: &str = "123e4567-e89b-42d3-a456-426614174000";

    /// A chat of `/work/app` on the session `ID` of an account in a folder
    /// of the test, and the session's file.
    struct Fixture {
        _root: tempfile::TempDir,
        store: Store,
        chat: ClaudeChat,
        file: PathBuf,
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open_monocode(&root.path().join("sessions.db")).unwrap();
        let account = Profile::new("work", root.path());
        let folder = account
            .home(Kind::Claude)
            .unwrap()
            .join("projects/-work-app");
        std::fs::create_dir_all(&folder).unwrap();
        let session = store.create("claude", "/work/app").unwrap();
        Fixture {
            store,
            file: folder.join(format!("{ID}.jsonl")),
            chat: ClaudeChat {
                id: session.id,
                session: ID.into(),
                account,
                folder: "/work/app".into(),
            },
            _root: root,
        }
    }

    fn at(offset_ms: i64) -> String {
        (chrono::Utc::now() + chrono::Duration::milliseconds(offset_ms)).to_rfc3339()
    }

    fn said(kind: &str, text: &str, at: &str) -> String {
        let line = json!({"type": kind, "cwd": "/work/app", "timestamp": at,
            "message": {"role": kind, "content": [{"type": "text", "text": text}]}});
        format!("{line}\n")
    }

    impl Fixture {
        fn append(&self, text: &str) {
            let mut file = std::fs::File::options()
                .create(true)
                .append(true)
                .open(&self.file)
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }

        fn shown(&self) -> Vec<String> {
            let rows = self.store.load(self.chat.id).unwrap().rows;
            rows.into_iter().map(|row| row.text).collect()
        }

        /// Whether there was anything to look at.
        fn catch_up(&mut self) -> bool {
            let shown = self.shown().len();
            let place = self.store.claude_place(self.chat.id).unwrap();
            let Some(unseen) = self.chat.unseen(place, false) else {
                return false;
            };
            assert!(self.store.add_unseen(self.chat.id, shown, &unseen).unwrap());
            true
        }

        /// The chat as resuming the session by its id makes it.
        fn resume(&mut self) {
            let session = ProviderSession {
                kind: Kind::Claude,
                id: ID.into(),
                file: self.file.clone(),
            };
            let history = crate::store::read_provider_session(&session).unwrap();
            self.store
                .write_rows(self.chat.id, 0, &history.rows)
                .unwrap();
            self.store
                .resumed_claude(self.chat.id, &session, history.end)
                .unwrap();
        }

        /// A turn of the app: its rows, and its lines in the file.
        fn own_turn(&mut self, text: &str) {
            self.store.claude_turn_started(self.chat.id).unwrap();
            let shown = self.shown().len();
            let mut turn = crate::transcript::Transcript::default();
            turn.begin("user");
            turn.append(text);
            self.store
                .write_rows(self.chat.id, shown, &turn.rows)
                .unwrap();
            self.append(&said("user", text, &at(0)));
        }

        fn end_turn(&self) {
            let caught_up = self.chat.caught_up();
            self.store
                .claude_turn_ended(self.chat.id, &caught_up)
                .unwrap();
        }
    }

    #[test]
    fn turns_from_elsewhere_are_added_once_and_whole() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.resume();
        assert!(!f.catch_up(), "nothing new");
        // Lines are not in the order of their times.
        f.append(&said("user", "Second", "2025-03-04T11:00:05Z"));
        let answer = said("assistant", "Answer", "2025-03-04T11:00:01Z");
        let (half, rest) = answer.split_at(40);
        f.append(half);
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Second"], "a half line waits");
        f.append(rest);
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Second", "Answer"]);
        assert!(!f.catch_up());
    }

    #[test]
    fn a_tool_call_comes_with_its_result() {
        let line = |kind: &str, block: serde_json::Value| {
            let line = json!({"type": kind, "timestamp": "2025-03-04T11:00:00Z",
                "message": {"role": kind, "content": [block]}});
            format!("{line}\n")
        };
        let call = |id: &str| {
            line(
                "assistant",
                json!({"type": "tool_use", "id": id, "name": "Bash", "input": {}}),
            )
        };
        let result = |id: &str| {
            line(
                "user",
                json!({"type": "tool_result", "tool_use_id": id, "content": format!("out {id}")}),
            )
        };
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.append(&call("a"));
        f.resume();
        assert_eq!(f.shown(), ["First"], "the call runs while it is resumed");
        f.append(&result("a"));
        f.append(&said("assistant", "Next", "2025-03-04T11:00:00Z"));
        f.append(&call("b"));
        f.append(&call("c"));
        f.append(&result("c"));
        assert!(f.catch_up());
        let shown = f.shown();
        assert_eq!(shown.len(), 3);
        assert!(shown[1].contains("out a"));
        assert_eq!(shown[2], "Next");
        assert!(!f.catch_up(), "one of two still runs");
        f.append(&result("b"));
        assert!(f.catch_up());
        let shown = f.shown();
        assert_eq!(shown.len(), 5);
        assert!(shown[3].contains("out b") && shown[4].contains("out c"));

        // Of two made together the first one ends first.
        f.append(&call("e"));
        f.append(&call("g"));
        f.append(&result("e"));
        assert!(!f.catch_up(), "its result comes after the other call");
        f.append(&result("g"));
        assert!(f.catch_up());
        let shown = f.shown();
        assert_eq!(shown.len(), 7);
        assert!(shown[5].contains("out e") && shown[6].contains("out g"));

        // One that was cut short is not waited for after the next prompt,
        // nor by a turn of the app.
        f.append(&call("d"));
        assert!(!f.catch_up());
        let place = f.store.claude_place(f.chat.id).unwrap();
        assert_eq!(f.chat.unseen(place, true).unwrap().rows.len(), 1);
        f.append(&said("user", "Go on", "2025-03-04T11:00:00Z"));
        assert!(f.catch_up());
        assert_eq!(f.shown().len(), 9);
        assert_eq!(f.shown()[8], "Go on");
    }

    #[test]
    fn the_apps_own_turns_are_not_added_again() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.resume();
        f.own_turn("Mine");
        let late = said("assistant", "Written late", &at(0));
        std::thread::sleep(std::time::Duration::from_millis(3));
        f.end_turn();
        f.append(&late);
        f.append(&said("user", "Elsewhere", &at(50)));
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Mine", "Elsewhere"]);
    }

    #[test]
    fn a_chat_without_a_mark_gets_what_is_newer_than_its_rows() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        let read = crate::store::read_claude_session(&f.file).unwrap();
        f.store.write_rows(f.chat.id, 0, &read.rows).unwrap();
        f.append(&said("user", "Elsewhere", &at(50)));
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Elsewhere"]);
        assert!(!f.catch_up());
    }

    #[test]
    fn a_turn_the_app_quit_in_is_not_added_again() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.resume();
        let sent = at(-5);
        f.store.claude_turn_started(f.chat.id).unwrap();
        f.append(&said("user", "Mine", &sent));
        assert!(!f.catch_up(), "the turn is running");
        let mark = f.store.claude_mark(f.chat.id).unwrap().unwrap();
        let quit = Mark {
            running: Some(std::process::id() + 1),
            ..mark
        };
        f.store.save_claude_mark(f.chat.id, &quit).unwrap();
        let mut turn = crate::transcript::Transcript::default();
        turn.begin("user");
        turn.append("Mine");
        f.store.write_rows(f.chat.id, 1, &turn.rows).unwrap();
        f.append(&said("user", "Elsewhere", &at(50)));
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Mine", "Elsewhere"]);
    }

    #[test]
    fn another_session_or_a_shorter_file_starts_over_at_its_end() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.append(&said("user", "Second", "2025-03-04T10:00:01Z"));
        f.resume();
        std::fs::write(&f.file, said("user", "Else", "2025-03-04T12:00:00Z")).unwrap();
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Second"]);
        assert!(!f.catch_up());
        let other = "00000000-0000-4000-8000-000000000001";
        f.file = f.file.with_file_name(format!("{other}.jsonl"));
        f.chat.session = other.into();
        f.append(&said("user", "Another", "2025-03-04T12:00:00Z"));
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Second"]);
        f.append(&said("user", "Later", &at(50)));
        assert!(f.catch_up());
        assert_eq!(f.shown(), ["First", "Second", "Later"]);
    }

    #[test]
    fn nothing_is_added_to_a_chat_that_moved_on() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.resume();
        f.append(&said("user", "Second", "2025-03-04T11:00:00Z"));
        let place = f.store.claude_place(f.chat.id).unwrap();
        let unseen = f.chat.unseen(place, false).unwrap();
        f.end_turn();
        assert!(!f.store.add_unseen(f.chat.id, 1, &unseen).unwrap());
        assert_eq!(f.shown(), ["First"]);
    }

    #[test]
    fn a_deleted_chat_leaves_no_mark() {
        let mut f = fixture();
        f.append(&said("user", "First", "2025-03-04T10:00:00Z"));
        f.resume();
        let key = key(f.chat.id);
        assert!(f.store.setting(&key).unwrap().is_some());
        f.store.delete(f.chat.id).unwrap();
        assert!(f.store.setting(&key).unwrap().is_none());
    }
}
