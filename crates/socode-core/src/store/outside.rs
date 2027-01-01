//! Copies of the conversations other developer tools hold
//! (`crate::migrate`), as sessions of their projects.
//!
//! One that Claude Code or Codex can resume where it belongs here goes on
//! where it stopped. Any other is history: it has no provider id, so the
//! first new turn hands the earlier conversation to the agent as text. Each
//! is copied once; a deleted copy does not come back with a later import.
use super::claude_import::prompt_title;
use super::claude_session::{History, SessionHistory};
use super::provider_session::{find_provider_session, read_provider_session, SessionPlace};
use super::{ProviderSession, Store};
use crate::migrate::{open_database, OutsideSession, Reader};
use crate::{accounts::Profile, provider::Kind};
use serde_json::{json, Value};

/// A conversation read from its tool, ready to be saved.
pub struct OutsideCopy {
    history: SessionHistory,
    /// What continues it, when it can be continued.
    resumes: Option<ProviderSession>,
}

/// Reads `session`; `None` when nothing the user said is in it. It reads a
/// file that can be large: off the UI thread and without the store.
pub fn read_outside_session(session: &OutsideSession) -> Option<OutsideCopy> {
    let own = ProviderSession {
        kind: session.kind,
        id: session.id.clone(),
        file: session.file.clone(),
    };
    let history = match session.reader {
        Reader::Provider => read_provider_session(&own)?,
        Reader::Cursor => read_cursor(session)?,
    };
    if !history.rows.iter().any(|row| row.role == "user") {
        return None;
    }
    let runs_in = session.worktree.as_deref().unwrap_or(&session.project);
    let resumes = match session.reader {
        // Found where a turn of the chat would look for it: another
        // account's, and one of another folder, cannot be resumed.
        Reader::Provider => match find_provider_session(
            &session.id,
            &[(session.kind, Profile::default())],
            &[runs_in],
        ) {
            SessionPlace::Folder(_, found) if found.file == session.file => Some(own),
            _ => None,
        },
        Reader::Cursor => None,
    };
    Some(OutsideCopy { history, resumes })
}

impl OutsideCopy {
    /// It goes on in the agent's own session.
    pub fn resumable(&self) -> bool {
        self.resumes.is_some()
    }
}

fn key(session: &OutsideSession) -> String {
    format!("import:session:{}:{}", session.kind.id(), session.id)
}

impl Store {
    /// An earlier import copied `session`.
    pub fn outside_session_known(&self, session: &OutsideSession) -> Result<bool, String> {
        Ok(self.setting(&key(session))?.is_some())
    }

    /// Saves `copy` as a session of the project it belongs to.
    pub fn add_outside_session(
        &mut self,
        session: &OutsideSession,
        copy: OutsideCopy,
    ) -> Result<(), String> {
        let OutsideCopy { history, resumes } = copy;
        let saved = self.create(session.kind.id(), &session.project)?;
        if session.worktree.is_some() {
            self.save_agent_settings(
                saved.id,
                &crate::agent::Settings {
                    worktree_cwd: session.worktree.clone(),
                    ..Default::default()
                },
            )?;
        }
        self.write_rows(saved.id, 0, &history.rows)?;
        let title = (session.title.clone())
            .or(history.title)
            .unwrap_or_else(|| prompt_title(&history.rows));
        self.title(saved.id, title.trim())?;
        if let Some(own) = resumes {
            self.provider_id(saved.id, &own.id)?;
            if own.kind == Kind::Claude {
                self.resumed_claude(saved.id, &own, history.end)?;
            }
        }
        let created = (history.rows.iter()).find_map(|row| row.sent_at);
        let created = created
            .unwrap_or(session.updated_at)
            .min(session.updated_at);
        self.set_session_times(saved.id, created, session.updated_at)?;
        // Last, so that a copy cut short is made again instead of kept in part.
        self.save_setting(
            &key(session),
            &json!({ "session_id": saved.id }).to_string(),
        )
    }
}

impl Store {
    /// Adds an automation of another tool, once; whether it was added now.
    pub fn add_outside_automation(
        &self,
        automation: &crate::automations::AutomationUpsert,
    ) -> Result<bool, String> {
        let key = format!("import:automation:{}", automation.id);
        if self.setting(&key)?.is_some() {
            return Ok(false);
        }
        crate::automations::ensure_tables(&self.conn).map_err(|e| e.to_string())?;
        crate::automations::add(&self.conn, automation.clone())?;
        self.save_setting(&key, "1")?;
        Ok(true)
    }
}

/// A conversation of Cursor's: the list of its messages, then each of them,
/// every one a row of a database that is only ever asked for these.
fn read_cursor(session: &OutsideSession) -> Option<SessionHistory> {
    let db = open_database(&session.file)?;
    let value = |key: &str| -> Option<Value> {
        let text: String = (db.conn)
            .query_row(
                "SELECT CAST(value AS TEXT) FROM cursorDiskKV WHERE key=?1",
                [key],
                |row| row.get(0),
            )
            .ok()?;
        serde_json::from_str(&text).ok()
    };
    let id = &session.id;
    let about = value(&format!("composerData:{id}"))?;
    let mut history = History::default();
    let listed = about["fullConversationHeadersOnly"].as_array();
    for message in listed.into_iter().flatten() {
        let Some(bubble) = message["bubbleId"].as_str() else {
            continue;
        };
        if let Some(bubble) = value(&format!("bubbleId:{id}:{bubble}")) {
            cursor_message(&mut history, &bubble);
            history.bound();
        }
    }
    // Older conversations hold their messages themselves.
    for bubble in about["conversation"].as_array().into_iter().flatten() {
        cursor_message(&mut history, bubble);
        history.bound();
    }
    let mut history = history.finish();
    history.title = about["name"].as_str().map(str::to_owned);
    Some(history)
}

fn cursor_message(history: &mut History, bubble: &Value) {
    let text = bubble["text"].as_str().unwrap_or("");
    let at = super::claude_import::millis(&bubble["createdAt"]);
    if bubble["type"] == 1 {
        history.say("user", text, at);
        return;
    }
    history.say(
        "reasoning",
        bubble["thinking"]["text"].as_str().unwrap_or(""),
        at,
    );
    history.say("assistant", text, at);
    let call = &bubble["toolFormerData"];
    if let (Some(name), Some(id)) = (
        call["name"].as_str(),
        (call["toolCallId"].as_str()).or(bubble["bubbleId"].as_str()),
    ) {
        let input = (call["params"].as_str().filter(|text| !text.is_empty()))
            .or(call["rawArgs"].as_str())
            .unwrap_or("");
        let input = serde_json::from_str::<Value>(input)
            .and_then(|input| serde_json::to_string_pretty(&input))
            .unwrap_or_else(|_| input.to_owned());
        history.open_call(id, name, input);
        history.close_call(
            id,
            call["result"].as_str().unwrap_or("").to_owned(),
            call["status"] == "error",
        );
    }
}
