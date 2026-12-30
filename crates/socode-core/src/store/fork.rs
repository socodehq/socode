//! A new conversation that starts as a copy of another one up to one of its
//! turns ("Fork from here"). The source is only read.
//!
//! The rows are copied at once; the provider's session is forked by the first
//! turn (`claude --resume <id> --fork-session --resume-session-at <message>`,
//! Codex's `thread/fork`), so a fork nobody writes in costs no process. Until
//! then the new conversation keeps where to fork in the setting `fork:<id>`.
//! With no such point (another provider, a turn the provider's session no
//! longer has) the first turn hands the copied messages over as text, as it
//! does for any conversation without a provider session.
use super::*;
use crate::{agent::Settings, provider::Kind};
use std::io::BufRead;
use std::path::PathBuf;

/// The end of a turn in a provider's session.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForkPoint {
    pub provider: String,
    pub account_id: String,
    pub cwd: String,
    /// The provider's session to fork.
    pub session: String,
    /// The last thing the fork keeps: Claude Code's message, Codex's turn.
    pub turn: String,
}

/// What the next turn of a forked conversation starts from.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PendingFork {
    Point(ForkPoint),
    /// The provider refused the point: the copied messages, as text.
    Text,
}

/// A fork read from its source and not created yet.
#[derive(Debug)]
pub struct Fork {
    source: Session,
    settings: Settings,
    rows: Vec<Row>,
    session: Option<String>,
    /// The provider's id of the turn, when it was recorded.
    turn: Option<String>,
    completed_at: Option<u64>,
    point: Option<ForkPoint>,
}

/// Whether `kind` can fork its own session at a turn.
pub fn supports_fork(kind: Kind) -> bool {
    matches!(kind, Kind::Claude | Kind::Codex)
}

fn key(id: i64) -> String {
    format!("fork:{id}")
}

impl Store {
    /// Reads what a fork of `source` after the turn at row `turn` keeps.
    /// Messages sent while that turn ran belong to it. `running` says the
    /// conversation's last turn has not finished.
    pub fn prepare_fork(&self, source: i64, turn: usize, running: bool) -> Result<Fork, String> {
        if let Some(reason) = self.edit_recovery_reason(source)? {
            return Err(reason);
        }
        let session = (self.sessions()?.into_iter())
            .find(|session| session.id == source)
            .ok_or("Conversation no longer exists")?;
        let mut settings = self.agent_settings(source)?.unwrap_or_default();
        let mut rows = self.load(source)?.rows;
        if turn == 0 || turn > rows.len() || !rows[..turn].iter().any(Row::is_prompt) {
            return Err("Conversation changed; reopen it before forking".into());
        }
        let root = (settings.turns.get(&turn))
            .and_then(|info| info.joined_turn)
            .unwrap_or(turn);
        let last = (settings.turns.iter())
            .filter(|(_, info)| info.joined_turn == Some(root))
            .map(|(row, _)| *row)
            .fold(turn, usize::max);
        let end = (last..rows.len())
            .find(|&row| rows[row].is_prompt())
            .unwrap_or(rows.len());
        if running && end == rows.len() {
            return Err("Wait for the turn to finish before forking from it".into());
        }
        rows.truncate(end);
        let info = settings.turns.get(&root).cloned().unwrap_or_default();
        settings.turns.retain(|row, _| *row < end);
        // A fork that has not started yet has no session: its source's does.
        let provider_session = match self.pending_fork(source)? {
            Some(PendingFork::Point(point)) => Some(point.session),
            Some(PendingFork::Text) => None,
            None => session.provider_id.clone(),
        };
        let same_provider = settings.pending_provider_switch.is_none()
            && (info.provider.is_empty() || info.provider == session.provider);
        if settings.account.root.is_none() && settings.account.id != crate::accounts::DEFAULT {
            settings.account.root = self.data_dir().map(Path::to_path_buf);
        }
        Ok(Fork {
            session: provider_session
                .filter(|_| same_provider && supports_fork(Kind::from_id(&session.provider))),
            source: session,
            settings,
            rows,
            turn: info.provider_turn_id,
            completed_at: info.completed_at,
            point: None,
        })
    }

    /// Creates the conversation `fork` describes.
    pub fn create_fork(&mut self, fork: Fork) -> Result<Session, String> {
        let source = &fork.source;
        let created = self.create(&source.provider, &source.cwd)?;
        let result = self.fill_fork(created.id, fork);
        if result.is_err() {
            let _ = self.delete(created.id);
        }
        result
    }

    fn fill_fork(&mut self, id: i64, fork: Fork) -> Result<Session, String> {
        let Fork {
            source,
            settings,
            mut rows,
            point,
            ..
        } = fork;
        self.copy_thread_files(source.id, id, &mut rows)?;
        self.write_rows(id, 0, &rows)?;
        let title = source.title.trim_end_matches(" (fork)");
        self.title(id, &format!("{title} (fork)"))?;
        self.save_agent_settings(
            id,
            &Settings {
                revision: crate::response::now_ms() * 1_000_000,
                account: settings.account,
                model: settings.model,
                effort: settings.effort,
                access: settings.access,
                fast: settings.fast,
                service_tier: settings.service_tier,
                thinking: settings.thinking,
                auto_compact: settings.auto_compact,
                model_settings: settings.model_settings,
                worktree_cwd: settings.worktree_cwd,
                worktree_removed: settings.worktree_removed,
                turns: settings.turns,
                // What the user granted to the source alone (app access, a
                // connected project) stays with it.
                ..Settings::default()
            },
        )?;
        if let Some(point) = point {
            self.save_pending_fork(id, &PendingFork::Point(point))?;
        }
        (self.sessions()?.into_iter())
            .find(|session| session.id == id)
            .ok_or_else(|| "The forked conversation was not saved".into())
    }

    /// Copies the files the app keeps with `source` and `rows` show, so that
    /// deleting the source leaves the fork whole.
    fn copy_thread_files(&self, source: i64, id: i64, rows: &mut [Row]) -> Result<(), String> {
        let (Some(from), Some(to)) = (
            self.thread_attachments_dir(source)?,
            self.thread_attachments_dir(id)?,
        ) else {
            return Ok(());
        };
        let Ok(entries) = std::fs::read_dir(&from) else {
            return Ok(());
        };
        // Rows hold paths both as text and inside JSON.
        let written = |path: &Path| {
            let path = path.to_string_lossy().into_owned();
            let json = serde_json::Value::from(path.as_str()).to_string();
            (path, json[1..json.len() - 1].to_owned())
        };
        for entry in entries.flatten() {
            let (old, new) = (entry.path(), to.join(entry.file_name()));
            let ((old_text, old_json), (new_text, new_json)) = (written(&old), written(&new));
            let mut copied = false;
            for row in rows.iter_mut() {
                if !row.text.contains(&old_text) && !row.text.contains(&old_json) {
                    continue;
                }
                if !copied {
                    std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
                    std::fs::copy(&old, &new).map_err(|e| e.to_string())?;
                    copied = true;
                }
                row.text = row.text.replace(&old_json, &new_json);
                if old_text != old_json {
                    row.text = row.text.replace(&old_text, &new_text);
                }
            }
        }
        Ok(())
    }

    /// Where the next turn of `id` forks from; `None` once it has.
    pub fn pending_fork(&self, id: i64) -> Result<Option<PendingFork>, String> {
        self.setting(&key(id))?
            .map(|saved| serde_json::from_str(&saved).map_err(|e| e.to_string()))
            .transpose()
    }
    pub fn save_pending_fork(&self, id: i64, fork: &PendingFork) -> Result<(), String> {
        let saved = serde_json::to_string(fork).map_err(|e| e.to_string())?;
        self.save_setting(&key(id), &saved)
    }
    pub fn clear_pending_fork(&self, id: i64) -> Result<(), String> {
        self.delete_setting(&key(id))
    }
}

impl Fork {
    /// Finds the turn in the provider's session. It reads Claude Code's file,
    /// which can be large: off the UI thread and without the store.
    pub fn locate(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let turn = if self.source.provider == Kind::Claude.id() {
            let files = self.settings.account.claude_session_files(&session);
            let answer = last_answer(&self.rows);
            (files.iter()).find_map(|file| {
                claude_message(
                    file,
                    self.turn.as_deref(),
                    answer.as_deref(),
                    self.completed_at,
                )
            })
        } else {
            self.turn.clone()
        };
        self.point = turn.map(|turn| ForkPoint {
            provider: self.source.provider.clone(),
            account_id: self.settings.account.id.clone(),
            cwd: (self.settings.worktree_cwd.clone()).unwrap_or_else(|| self.source.cwd.clone()),
            session,
            turn,
        });
    }
}

/// The text the last turn of `rows` ends with; `None` when it ends otherwise.
fn last_answer(rows: &[Row]) -> Option<String> {
    let start = rows.iter().rposition(|row| row.first)?;
    let text: String = rows[start..].iter().map(|row| row.text.as_str()).collect();
    (rows[start].role == "assistant" && !text.trim().is_empty()).then(|| text.trim().to_owned())
}

/// The message of the session file `file` a fork ends at: `recorded` when the
/// file has it, else the one that says `answer`, nearest to `at` when several
/// do (a turn from before messages were recorded). A message from before a
/// compaction is no longer part of what Claude Code resumes.
fn claude_message(
    file: &PathBuf,
    recorded: Option<&str>,
    answer: Option<&str>,
    at: Option<u64>,
) -> Option<String> {
    let mut reader = std::io::BufReader::new(std::fs::File::open(file).ok()?);
    let mut found = None;
    let mut same: Vec<(String, Option<u64>)> = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        if !matches!(reader.read_until(b'\n', &mut line), Ok(read) if read > 0) {
            break;
        }
        let Ok(line) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        if line["subtype"] == "compact_boundary" {
            found = None;
            same.clear();
            continue;
        }
        let Some(uuid) = line["uuid"].as_str() else {
            continue;
        };
        if line["type"] != "assistant" || line["isSidechain"] == true {
            continue;
        }
        if recorded == Some(uuid) {
            found = Some(uuid.to_owned());
        }
        let says = (line["message"]["content"].as_array().into_iter().flatten())
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .any(|text| Some(text.trim()) == answer);
        if says {
            same.push((uuid.to_owned(), claude_import::millis(&line["timestamp"])));
        }
    }
    if found.is_some() {
        return found;
    }
    match (same.len(), at) {
        (0 | 1, _) => same.pop(),
        (_, Some(at)) => same
            .into_iter()
            .min_by_key(|(_, sent)| sent.map_or(u64::MAX, |sent| sent.abs_diff(at))),
        _ => None,
    }
    .map(|(uuid, _)| uuid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::TurnInfo;
    use serde_json::json;

    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("socode-fork-{}", crate::mono::new_id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Two turns, a message sent while the second ran, and a third turn.
    fn conversation(store: &mut Store, provider: &str) -> Session {
        let session = store.create(provider, "/project").unwrap();
        let mut transcript = Transcript::default();
        for (role, text) in [
            ("user", "One"),
            ("assistant", "First"),
            ("user", "Two"),
            ("assistant", "Second"),
            ("user", "Steer"),
            ("assistant", "Steered"),
            ("user", "Three"),
            ("assistant", "Third"),
        ] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        store.title(session.id, "Work").unwrap();
        store.provider_id(session.id, "thread").unwrap();
        let mut settings = Settings {
            operator_enabled: true,
            auto_compact: Some(crate::auto_compact::AutoCompact::Tokens(300_000)),
            ..Default::default()
        };
        for (row, id, joined_turn) in [
            (1, "turn-1", None),
            (3, "turn-2", None),
            (5, "turn-2", Some(3)),
            (7, "turn-3", None),
        ] {
            settings.turns.insert(
                row,
                TurnInfo {
                    provider: provider.into(),
                    provider_turn_id: Some(id.into()),
                    joined_turn,
                    ..Default::default()
                },
            );
        }
        store.save_agent_settings(session.id, &settings).unwrap();
        session
    }

    fn stores() -> [Store; 2] {
        [
            Store::open(Path::new(":memory:")).unwrap(),
            Store::open_monocode(Path::new(":memory:")).unwrap(),
        ]
    }

    fn fork(store: &mut Store, source: i64, turn: usize) -> Session {
        let mut fork = store.prepare_fork(source, turn, false).unwrap();
        fork.locate();
        store.create_fork(fork).unwrap()
    }

    #[test]
    fn a_fork_keeps_the_conversation_up_to_its_turn_and_leaves_the_source_alone() {
        for mut store in stores() {
            let source = conversation(&mut store, "codex");
            let before = store.load(source.id).unwrap().rows;
            let made = fork(&mut store, source.id, 1);
            assert_eq!(store.load(made.id).unwrap().rows, before[..2]);
            assert_eq!(made.title, "Work (fork)");
            assert_eq!(made.provider_id, None);
            assert!(made.has_messages);
            let settings = store.agent_settings(made.id).unwrap().unwrap();
            assert_eq!(settings.turns.keys().collect::<Vec<_>>(), [&1]);
            assert!(!settings.operator_enabled);
            assert_eq!(
                settings.auto_compact,
                Some(crate::auto_compact::AutoCompact::Tokens(300_000))
            );
            let Some(PendingFork::Point(point)) = store.pending_fork(made.id).unwrap() else {
                panic!("no fork point");
            };
            assert_eq!(
                (point.session.as_str(), point.turn.as_str()),
                ("thread", "turn-1")
            );
            assert_eq!(store.load(source.id).unwrap().rows, before);
            assert_eq!(store.pending_fork(source.id).unwrap(), None);

            // A fork of a fork that has not started forks the same session.
            let again = fork(&mut store, made.id, 1);
            assert_eq!(again.title, "Work (fork)");
            assert_eq!(
                store.pending_fork(again.id).unwrap(),
                Some(PendingFork::Point(point))
            );
        }
    }

    #[test]
    fn a_message_sent_during_the_turn_is_forked_with_it() {
        for mut store in stores() {
            let source = conversation(&mut store, "codex");
            for turn in [3, 5] {
                let made = fork(&mut store, source.id, turn);
                assert_eq!(store.load(made.id).unwrap().rows.len(), 6);
                assert!(matches!(
                    store.pending_fork(made.id).unwrap(),
                    Some(PendingFork::Point(point)) if point.turn == "turn-2"
                ));
            }
        }
    }

    #[test]
    fn only_a_finished_turn_is_forked() {
        for mut store in stores() {
            let source = conversation(&mut store, "codex");
            assert!(store.prepare_fork(source.id, 7, true).is_err());
            assert!(store.prepare_fork(source.id, 1, true).is_ok());
            assert!(store.prepare_fork(source.id, 40, false).is_err());
            assert!(store.prepare_fork(source.id, 0, false).is_err());
        }
    }

    #[test]
    fn a_provider_without_forks_continues_from_the_text() {
        for mut store in stores() {
            let source = conversation(&mut store, "opencode");
            let made = fork(&mut store, source.id, 1);
            assert_eq!(made.provider_id, None);
            assert_eq!(store.pending_fork(made.id).unwrap(), None);
        }
    }

    #[test]
    fn the_fork_has_its_own_copy_of_the_files_kept_with_the_source() {
        let folder = Folder::new();
        let mut store = Store::open_monocode(&folder.0.join("socode.db")).unwrap();
        let source = store.create("codex", "/project").unwrap();
        let own = store.thread_attachments_dir(source.id).unwrap().unwrap();
        std::fs::create_dir_all(&own).unwrap();
        for name in ["shown.png", "later.png"] {
            std::fs::write(own.join(name), name).unwrap();
        }
        let mut transcript = Transcript::default();
        for name in ["shown.png", "later.png"] {
            transcript.begin("user");
            transcript.append("Look");
            transcript.attach_files(&[own.join(name)]);
            transcript.begin("assistant");
            transcript.append("Seen");
        }
        store.write_rows(source.id, 0, &transcript.rows).unwrap();
        let made = fork(&mut store, source.id, 2);
        store.delete(source.id).unwrap();
        let rows = store.load(made.id).unwrap().rows;
        let paths: Vec<_> = (rows.iter())
            .flat_map(|row| crate::transcript::attachments::paths(row).unwrap())
            .collect();
        assert_eq!(paths.len(), 1);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"shown.png");
        assert!(!paths[0].with_file_name("later.png").exists());
    }

    #[test]
    fn claude_messages_are_found_by_id_then_by_text_and_not_before_a_compaction() {
        let folder = Folder::new();
        let file = folder.0.join("session.jsonl");
        let says = |uuid: &str, minute: u32, text: &str| {
            json!({"type":"assistant","uuid":uuid,"isSidechain":false,
                "timestamp":format!("2025-03-04T10:{minute:02}:00.000Z"),
                "message":{"content":[{"type":"text","text":text}]}})
            .to_string()
        };
        let at = |minute: u32| {
            claude_import::millis(&json!(format!("2025-03-04T10:{minute:02}:05.000Z")))
        };
        let mut lines = vec![
            says("a", 1, "Done."),
            says("b", 5, "Done."),
            says("c", 9, "All set"),
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let find = |recorded, answer, at| claude_message(&file, recorded, answer, at);
        assert_eq!(find(Some("a"), Some("All set"), None).as_deref(), Some("a"));
        assert_eq!(
            find(Some("gone"), Some("All set"), None).as_deref(),
            Some("c")
        );
        assert_eq!(find(None, Some("Done."), at(5)).as_deref(), Some("b"));
        assert_eq!(find(None, Some("Done."), at(1)).as_deref(), Some("a"));
        assert_eq!(find(None, Some("Done."), None), None);
        assert_eq!(find(None, None, at(5)), None);

        lines.insert(
            2,
            json!({"type":"system","subtype":"compact_boundary","uuid":"x"}).to_string(),
        );
        std::fs::write(&file, lines.join("\n")).unwrap();
        assert_eq!(find(Some("a"), Some("Done."), at(1)), None);
        assert_eq!(find(Some("c"), None, None).as_deref(), Some("c"));
    }
}
