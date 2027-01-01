//! What the onboarding brings over from MonoCode, the app SOCode began as a
//! fork of: its projects, conversations, notes and automations.
//!
//! MonoCode keeps running on its own database, which is only ever read here.
//! Both apps share the schema, so a conversation is copied as the row it is,
//! under the same id. Each item is copied once: one that is already here, or
//! that was deleted here after an earlier import, is left alone.
use super::Store;
use crate::provider::Kind;
use rusqlite::{params, types::Value as Sql, Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};

/// The installed app's database, in its data folder
/// ([`crate::app_dirs::installed_data_dir`]): `socode.db`, or `monocode.db`
/// where it was not renamed yet.
pub fn monocode_database() -> PathBuf {
    crate::app_dirs::database_in(&crate::app_dirs::installed_data_dir())
}

/// The setting listing every id an import copied, so that what is deleted
/// here does not come back with a later import.
const COPIED: &str = "import:monocode";

/// A conversation that can be brought over: the user wrote in it, it is
/// neither a draft nor another app part's worker, and it is not a remote
/// machine's.
const OFFERED: &str = "sidebar_hidden=0 AND inbox_ask IS NULL AND is_draft=0 \
                       AND has_user_message=1 AND cwd NOT LIKE '%://%'";

/// What a MonoCode install holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonocodeData {
    /// Folders with conversations, the last used first.
    pub projects: Vec<String>,
    pub sessions: usize,
    /// Those that changed since the time asked for.
    pub recent_sessions: usize,
    pub notes: usize,
    pub automations: usize,
}

impl MonocodeData {
    pub fn is_empty(&self) -> bool {
        self.sessions == 0 && self.notes == 0 && self.automations == 0
    }
}

/// MonoCode's database, open for reading.
pub struct MonocodeSource {
    conn: Connection,
}

fn text(error: rusqlite::Error) -> String {
    error.to_string()
}

fn columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    let mut query = conn
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .map_err(text)?;
    let names = query.query_map([table], |row| row.get(0)).map_err(text)?;
    names.collect::<rusqlite::Result<_>>().map_err(text)
}

/// The columns both `from` and `to` have in `table`, in a fixed order.
fn common(from: &Connection, to: &Connection, table: &str) -> Result<Vec<String>, String> {
    let there = columns(from, table)?;
    let mut both: Vec<String> = (columns(to, table)?.into_iter())
        .filter(|name| there.contains(name))
        .collect();
    both.sort();
    Ok(both)
}

/// The row `id` of `table`, as (column, value).
fn read_row(
    conn: &Connection,
    table: &str,
    columns: &[String],
    id: &str,
) -> Result<Option<Vec<(String, Sql)>>, String> {
    conn.query_row(
        &format!("SELECT {} FROM {table} WHERE id=?1", columns.join(",")),
        [id],
        |row| {
            (columns.iter().enumerate())
                .map(|(ix, name)| Ok((name.clone(), row.get(ix)?)))
                .collect()
        },
    )
    .optional()
    .map_err(text)
}

fn insert_row(conn: &Connection, table: &str, row: Vec<(String, Sql)>) -> Result<bool, String> {
    let names: Vec<&str> = row.iter().map(|(name, _)| name.as_str()).collect();
    let slots = vec!["?"; names.len()].join(",");
    let sql = format!(
        "INSERT OR IGNORE INTO {table}({}) VALUES({slots})",
        names.join(",")
    );
    let values = rusqlite::params_from_iter(row.into_iter().map(|(_, value)| value));
    Ok(conn.execute(&sql, values).map_err(text)? > 0)
}

fn set(row: &mut [(String, Sql)], column: &str, value: Sql) {
    if let Some(slot) = row.iter_mut().find(|(name, _)| name == column) {
        slot.1 = value;
    }
}

impl MonocodeSource {
    /// The database of the MonoCode installed for this user, if there is one.
    pub fn installed() -> Option<PathBuf> {
        let path = crate::app_dirs::monocode_data_dir().join("monocode.db");
        path.is_file().then_some(path)
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let fail = |error: String| format!("{}: {error}", path.display());
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| fail(text(e)))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| fail(text(e)))?;
        let found = columns(&conn, "sessions").map_err(fail)?;
        let needed = [
            "id",
            "cwd",
            "harness",
            "blocks_json",
            "updated_at",
            "has_user_message",
            "is_draft",
            "sidebar_hidden",
            "inbox_ask",
        ];
        if let Some(missing) = needed.iter().find(|name| !found.contains(**name)) {
            return Err(fail(format!(
                "this MonoCode is too old to bring over (no {missing})"
            )));
        }
        Ok(Self { conn })
    }

    fn has(&self, table: &str) -> bool {
        columns(&self.conn, table).is_ok_and(|columns| !columns.is_empty())
    }

    fn ids(&self, sql: &str, since: i64) -> Result<Vec<String>, String> {
        let mut query = self.conn.prepare(sql).map_err(text)?;
        let rows = query.query_map([since], |row| row.get(0)).map_err(text)?;
        rows.collect::<rusqlite::Result<_>>().map_err(text)
    }

    /// The conversations changed since `since` (Unix milliseconds), the
    /// newest first.
    pub fn sessions(&self, since: i64) -> Result<Vec<String>, String> {
        let mut query = self
            .conn
            .prepare(&format!(
                "SELECT id,harness FROM sessions WHERE {OFFERED} AND updated_at>=?1
                 ORDER BY updated_at DESC,id"
            ))
            .map_err(text)?;
        let rows = query
            .query_map([since], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(text)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(text)?;
        Ok((rows.into_iter())
            .filter(|(_, provider)| Kind::parse(provider).is_some())
            .map(|(id, _)| id)
            .collect())
    }

    pub fn notes(&self) -> Result<Vec<String>, String> {
        if !self.has("notes") {
            return Ok(Vec::new());
        }
        let kind = if columns(&self.conn, "notes")?.contains("content_kind") {
            "content_kind='note' AND"
        } else {
            ""
        };
        self.ids(
            &format!("SELECT id FROM notes WHERE {kind} updated_at>=?1 ORDER BY updated_at,id"),
            0,
        )
    }

    pub fn automations(&self) -> Result<Vec<String>, String> {
        if !self.has("automations") {
            return Ok(Vec::new());
        }
        self.ids(
            "SELECT id FROM automations WHERE updated_at>=?1 ORDER BY id",
            0,
        )
    }

    /// What there is to bring over; `since` splits off the recent sessions.
    pub fn data(&self, since: i64) -> Result<MonocodeData, String> {
        let mut query = self
            .conn
            .prepare(&format!(
                "SELECT cwd FROM sessions WHERE {OFFERED} GROUP BY cwd ORDER BY MAX(updated_at) DESC"
            ))
            .map_err(text)?;
        let projects = query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(text)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(text)?;
        Ok(MonocodeData {
            // A folder that is gone cannot be a project.
            projects: (projects.into_iter())
                .filter(|path| Path::new(path).is_dir())
                .collect(),
            sessions: self.sessions(0)?.len(),
            recent_sessions: self.sessions(since)?.len(),
            notes: self.notes()?.len(),
            automations: self.automations()?.len(),
        })
    }
}

impl Store {
    /// The ids earlier imports copied.
    pub fn monocode_copied(&self) -> Result<BTreeSet<String>, String> {
        Ok(match self.setting(COPIED)? {
            Some(saved) => serde_json::from_str(&saved).unwrap_or_default(),
            None => BTreeSet::new(),
        })
    }

    pub fn save_monocode_copied(&self, ids: &BTreeSet<String>) -> Result<(), String> {
        self.save_setting(
            COPIED,
            &serde_json::to_string(ids).map_err(|e| e.to_string())?,
        )
    }

    fn imports_here(&self) -> Result<(), String> {
        if self.shared.is_none() {
            return Err("This store cannot take MonoCode's data".into());
        }
        self.shared_writable()
    }

    /// Copies one conversation, unless it is here already. Nothing it had
    /// queued is sent, and it uses the agent's own account here.
    pub fn copy_monocode_session(&self, source: &MonocodeSource, id: &str) -> Result<bool, String> {
        self.imports_here()?;
        let columns = common(&source.conn, &self.conn, "sessions")?;
        let Some(mut row) = read_row(&source.conn, "sessions", &columns, id)? else {
            return Ok(false);
        };
        set(&mut row, "queued_messages_json", Sql::Text("[]".into()));
        for column in ["queue_status", "provider_account_id", "automation_id"] {
            set(&mut row, column, Sql::Null);
        }
        insert_row(&self.conn, "sessions", row)
    }

    /// Copies one note. Another note's address is not taken over: the copy
    /// gets one of its own.
    pub fn copy_monocode_note(&self, source: &MonocodeSource, id: &str) -> Result<bool, String> {
        self.imports_here()?;
        super::notes::ensure_notes_table(&self.conn).map_err(text)?;
        let columns = common(&source.conn, &self.conn, "notes")?;
        let Some(mut row) = read_row(&source.conn, "notes", &columns, id)? else {
            return Ok(false);
        };
        let slug = (row.iter()).find_map(|(name, value)| match value {
            Sql::Text(slug) if name == "slug" => Some(slug.clone()),
            _ => None,
        });
        if let Some(slug) = slug {
            let taken = |slug: &str| {
                self.conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM notes WHERE slug=?1 AND id<>?2)",
                        params![slug, id],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(text)
            };
            let mut free = slug.clone();
            let mut n = 2;
            while taken(&free)? {
                free = format!("{slug}-{n}");
                n += 1;
            }
            set(&mut row, "slug", Sql::Text(free));
        }
        insert_row(&self.conn, "notes", row)
    }

    /// Copies one automation, switched off: MonoCode may still run its own.
    pub fn copy_monocode_automation(
        &self,
        source: &MonocodeSource,
        id: &str,
    ) -> Result<bool, String> {
        self.imports_here()?;
        crate::automations::ensure_tables(&self.conn).map_err(text)?;
        let columns = common(&source.conn, &self.conn, "automations")?;
        let Some(mut row) = read_row(&source.conn, "automations", &columns, id)? else {
            return Ok(false);
        };
        let definition = (row.iter()).find_map(|(name, value)| match value {
            Sql::Text(json) if name == "definition_json" => serde_json::from_str(json).ok(),
            _ => None,
        });
        // One this build cannot read would break the list of automations.
        let Some(mut definition): Option<Value> = definition else {
            return Ok(false);
        };
        definition["enabled"] = Value::Bool(false);
        if serde_json::from_value::<crate::automations::Automation>(definition.clone()).is_err() {
            return Ok(false);
        }
        set(
            &mut row,
            "definition_json",
            Sql::Text(definition.to_string()),
        );
        set(&mut row, "enabled", Sql::Integer(0));
        insert_row(&self.conn, "automations", row)
    }
}

pub fn native_model(model: &str, provider: &str) -> Option<String> {
    let model = model.trim();
    let model = model.strip_prefix(&format!("{provider}:")).unwrap_or(model);
    let model = model.split('[').next().unwrap_or(model);
    if model.is_empty() || model == "default" {
        return None;
    }
    let model = if provider == "claude"
        && !model.starts_with("claude-")
        && model.chars().any(|c| c.is_ascii_digit())
    {
        format!("claude-{}", model.replace('.', "-"))
    } else {
        model.into()
    };
    Some(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A MonoCode database with SOCode's own schema, which it shares.
    fn monocode(dir: &Path) -> (PathBuf, Connection) {
        let path = dir.join("monocode.db");
        drop(Store::open_monocode(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        super::super::notes::ensure_notes_table(&conn).unwrap();
        crate::automations::ensure_tables(&conn).unwrap();
        (path, conn)
    }

    fn session(conn: &Connection, id: &str, cwd: &str, provider: &str, updated: i64) {
        conn.execute(
            "INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,provider_session_id,
               blocks_json,created_at,updated_at,has_user_message,queued_messages_json,
               provider_account_id)
             VALUES(?1,?2,?3,'codex:test','supervised','Saved','thread',?4,1,?5,1,'[{}]','work')",
            params![
                id,
                cwd,
                provider,
                json!([{"role":"user","text":"Hello"}]).to_string(),
                updated
            ],
        )
        .unwrap();
    }

    #[test]
    fn counts_what_can_be_brought_over() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_string_lossy().into_owned();
        let (path, conn) = monocode(dir.path());
        session(&conn, "old", &project, "codex", 100);
        session(&conn, "new", &project, "claude", 300);
        session(&conn, "gone", "/no/such/folder", "claude", 400);
        session(&conn, "remote", "ssh://host/project", "claude", 400);
        session(&conn, "unknown", &project, "future-provider", 400);
        session(&conn, "hidden", &project, "claude", 400);
        session(&conn, "draft", &project, "claude", 400);
        conn.execute_batch(
            "UPDATE sessions SET sidebar_hidden=1 WHERE id='hidden';
             UPDATE sessions SET is_draft=1 WHERE id='draft';",
        )
        .unwrap();
        let source = MonocodeSource::open(&path).unwrap();
        assert_eq!(source.sessions(0).unwrap(), ["gone", "new", "old"]);
        let data = source.data(300).unwrap();
        assert_eq!(data.projects, [project]);
        assert_eq!((data.sessions, data.recent_sessions), (3, 2));
        assert!(!data.is_empty());
    }

    #[test]
    fn copies_a_conversation_once_and_leaves_the_source_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = monocode(dir.path());
        session(&conn, "chat", "/work/shop", "codex", 200);
        let source = MonocodeSource::open(&path).unwrap();
        let store = Store::open_monocode(&dir.path().join("socode.db")).unwrap();
        assert!(store.copy_monocode_session(&source, "chat").unwrap());
        let saved = &store.sessions().unwrap()[0];
        assert_eq!(
            (saved.title.as_str(), saved.updated_at, saved.has_messages),
            ("Saved", 200, true)
        );
        assert_eq!(saved.provider_id.as_deref(), Some("thread"));
        assert_eq!(store.load(saved.id).unwrap().rows[0].text, "Hello");
        // Nothing queued there is sent from here, nor under an account that
        // is not known here.
        let (queue, account): (String, Option<String>) = store
            .conn
            .query_row(
                "SELECT queued_messages_json,provider_account_id FROM sessions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((queue.as_str(), account), ("[]", None));
        store.title(saved.id, "Renamed here").unwrap();
        assert!(!store.copy_monocode_session(&source, "chat").unwrap());
        assert_eq!(store.sessions().unwrap()[0].title, "Renamed here");
        let there: String = conn
            .query_row("SELECT queued_messages_json FROM sessions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(there, "[{}]");
    }

    #[test]
    fn a_note_whose_address_is_taken_gets_another() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = monocode(dir.path());
        let add = |conn: &Connection, id: &str| {
            conn.execute(
                "INSERT INTO notes(id,slug,title,body,created_at,updated_at)
                 VALUES(?1,'plan','Plan',?1,1,1)",
                [id],
            )
            .unwrap();
        };
        add(&conn, "theirs");
        let source = MonocodeSource::open(&path).unwrap();
        let store = Store::open_monocode(&dir.path().join("socode.db")).unwrap();
        super::super::notes::ensure_notes_table(&store.conn).unwrap();
        add(&store.conn, "mine");
        for id in source.notes().unwrap() {
            assert!(store.copy_monocode_note(&source, &id).unwrap());
        }
        let mut slugs: Vec<_> = (store.list_notes().unwrap().into_iter())
            .map(|note| (note.id, note.slug))
            .collect();
        slugs.sort();
        assert_eq!(
            slugs,
            [
                ("mine".to_owned(), "plan".to_owned()),
                ("theirs".to_owned(), "plan-2".to_owned())
            ]
        );
    }

    #[test]
    fn an_automation_arrives_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let (path, conn) = monocode(dir.path());
        let definition = json!({
            "id": "nightly", "name": "Nightly", "prompt": "Run the tests", "harness": "codex",
            "model": "codex:default", "cwd": "/work/shop", "workspaceMode": "current",
            "reuseSession": false, "runtimeMode": "supervised", "scheduleKind": "daily",
            "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 60,
            "enabled": true, "nextRunAt": 5, "createdAt": 1, "updatedAt": 1
        });
        for (id, json) in [
            ("nightly", definition.to_string()),
            ("odd", r#"{"id":"odd"}"#.to_owned()),
        ] {
            conn.execute(
                "INSERT INTO automations VALUES(?1,?2,1,5,1)",
                params![id, json],
            )
            .unwrap();
        }
        let source = MonocodeSource::open(&path).unwrap();
        let store = Store::open_monocode(&dir.path().join("socode.db")).unwrap();
        assert!(store.copy_monocode_automation(&source, "nightly").unwrap());
        assert!(!store.copy_monocode_automation(&source, "odd").unwrap());
        let (json, enabled): (String, i64) = store
            .conn
            .query_row(
                "SELECT definition_json,enabled FROM automations",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        let saved: Value = serde_json::from_str(&json).unwrap();
        assert_eq!((saved["enabled"].as_bool(), enabled), (Some(false), 0));
    }

    #[test]
    fn a_missing_or_foreign_database_is_refused_and_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.db");
        assert!(MonocodeSource::open(&path).is_err());
        assert!(!path.exists());
        let other = dir.path().join("other.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE sessions(id TEXT);")
            .unwrap();
        assert!(MonocodeSource::open(&other).is_err());
    }

    #[test]
    fn model_picker_keys_are_translated_to_provider_model_ids() {
        assert_eq!(
            native_model("codex:gpt-6.1-sol", "codex").as_deref(),
            Some("gpt-6.1-sol")
        );
        assert_eq!(
            native_model("claude:opus-4.8[effort=high]", "claude").as_deref(),
            Some("claude-opus-4-8")
        );
        assert_eq!(
            native_model("claude:sonnet", "claude").as_deref(),
            Some("sonnet")
        );
        assert_eq!(
            native_model("opencode:provider/model", "opencode").as_deref(),
            Some("provider/model")
        );
        assert_eq!(native_model("codex:default", "codex"), None);
    }
}
