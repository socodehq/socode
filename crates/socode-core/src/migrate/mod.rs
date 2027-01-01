//! What the onboarding can bring over from the other developer tools on this
//! computer: their projects, conversations, saved commands, shortcuts, API
//! collections and database connections.
//!
//! Everything here only reads, and none of these formats is promised by the
//! tool that writes it: what is not understood is left out and never an
//! error. MonoCode is read in `store/monocode_import.rs` and browsers in
//! `browser/import`.
mod api;
mod connections;
mod editors;
mod orca;
mod sessions;
#[cfg(test)]
mod tests;

use crate::automations::AutomationUpsert;
use crate::project_scan::FoundDatabase;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use api::{read_file, ApiCollection, ApiEnvironment};
pub use sessions::{OutsideSession, Reader};

/// A tool something can be brought over from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tool {
    Orca,
    Superset,
    Conductor,
    ClaudeCode,
    Codex,
    Cursor,
    VsCode,
    Zed,
    Postman,
    Insomnia,
    TablePlus,
    DBeaver,
}

/// A command saved in a tool, for an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedCommand {
    /// The project it is for; `None` for every project.
    pub project: Option<String>,
    pub name: String,
    pub command: String,
}

/// A shortcut the user gave a command of an editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    /// The command's name here ("App: Command Palette").
    pub command: &'static str,
    /// As `cmd-shift-p`.
    pub keys: String,
}

/// What a tool holds.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Folders, the last used first.
    pub projects: Vec<String>,
    /// The newest first.
    pub sessions: Vec<OutsideSession>,
    pub commands: Vec<SavedCommand>,
    /// Switched off.
    pub automations: Vec<AutomationUpsert>,
    pub shortcuts: Vec<Shortcut>,
    pub collections: Vec<Arc<ApiCollection>>,
    pub environments: Vec<Arc<ApiEnvironment>>,
    pub databases: Vec<FoundDatabase>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
            && self.sessions.is_empty()
            && self.commands.is_empty()
            && self.automations.is_empty()
            && self.shortcuts.is_empty()
            && self.collections.is_empty()
            && self.environments.is_empty()
            && self.databases.is_empty()
    }

    /// The sessions changed since `since` (Unix milliseconds).
    pub fn sessions_since(&self, since: u64) -> usize {
        (self.sessions.iter())
            .filter(|session| session.updated_at >= since)
            .count()
    }
}

/// Where apps keep their data for the user whose home is `home`.
fn support(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        home.join("AppData/Roaming")
    } else {
        home.join(".config")
    }
}

impl Tool {
    pub const ALL: [Self; 12] = [
        Self::Orca,
        Self::Superset,
        Self::Conductor,
        Self::ClaudeCode,
        Self::Codex,
        Self::Cursor,
        Self::VsCode,
        Self::Zed,
        Self::Postman,
        Self::Insomnia,
        Self::TablePlus,
        Self::DBeaver,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Orca => "orca",
            Self::Superset => "superset",
            Self::Conductor => "conductor",
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::Zed => "zed",
            Self::Postman => "postman",
            Self::Insomnia => "insomnia",
            Self::TablePlus => "tableplus",
            Self::DBeaver => "dbeaver",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Orca => "Orca",
            Self::Superset => "Superset",
            Self::Conductor => "Conductor",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::Zed => "Zed",
            Self::Postman => "Postman",
            Self::Insomnia => "Insomnia",
            Self::TablePlus => "TablePlus",
            Self::DBeaver => "DBeaver",
        }
    }

    /// The folder its data is in.
    pub fn place(self, home: &Path) -> PathBuf {
        let support = support(home);
        match self {
            Self::Orca => support.join("orca"),
            Self::Superset => home.join(".superset"),
            Self::Conductor => support.join("com.conductor.app"),
            Self::ClaudeCode => home.join(".claude"),
            Self::Codex => home.join(".codex"),
            Self::Cursor => support.join("Cursor"),
            Self::VsCode => support.join("Code"),
            Self::Zed if cfg!(target_os = "linux") => home.join(".local/share/zed"),
            Self::Zed => support.join("Zed"),
            Self::Postman => support.join("Postman"),
            Self::Insomnia => support.join("Insomnia"),
            Self::TablePlus if cfg!(windows) => home.join("AppData/Local/com.tinyapp.TablePlus"),
            Self::TablePlus => support.join("com.tinyapp.TablePlus"),
            Self::DBeaver if cfg!(target_os = "macos") => home.join("Library/DBeaverData"),
            Self::DBeaver if cfg!(windows) => support.join("DBeaverData"),
            Self::DBeaver => home.join(".local/share/DBeaverData"),
        }
    }
}

/// Every tool with data for the user whose home is `home`, with what it
/// holds. It reads many files: off the UI thread. Postman is there without
/// data too: its collections are in the cloud, and come from a file.
pub fn find(home: &Path) -> Vec<(Tool, Found)> {
    let claude = sessions::claude(&home.join(".claude"));
    let codex = sessions::codex(&home.join(".codex"));
    let mut places = sessions::Places::new(home);
    Tool::ALL
        .into_iter()
        .filter_map(|tool| {
            let place = tool.place(home);
            if !place.is_dir() {
                return None;
            }
            let mut found = match tool {
                Tool::Orca => orca::read(&place, &claude, &codex, &mut places),
                Tool::Superset => sessions::superset(&place, &claude, &codex, &mut places),
                Tool::Conductor => sessions::conductor(&place, &claude, &codex, &mut places),
                Tool::ClaudeCode => sessions::placed(&claude, &mut places),
                Tool::Codex => sessions::placed(&codex, &mut places),
                Tool::Cursor => editors::cursor(&place, &mut places),
                Tool::VsCode => editors::vscode(&place, &mut places),
                Tool::Zed => editors::zed(&place, &mut places),
                Tool::Postman => api::postman(&place),
                Tool::Insomnia => api::insomnia(&place),
                Tool::TablePlus => connections::tableplus(&place),
                Tool::DBeaver => connections::dbeaver(&place),
            };
            found
                .sessions
                .sort_by(|a, b| (b.updated_at, &a.id).cmp(&(a.updated_at, &b.id)));
            (!found.is_empty() || tool == Tool::Postman).then_some((tool, found))
        })
        .collect()
}

/// Another app's SQLite database, opened to be read while the app may be
/// running. One whose log nobody has open cannot be read in place without
/// writing beside it: then it is read as it was at its last checkpoint, or
/// from a copy when the log holds something and is small enough to copy.
pub(crate) struct Foreign {
    pub conn: Connection,
    /// The copy, deleted with this.
    _copy: Option<tempfile::TempDir>,
}

const MOST_COPIED: u64 = 512 * 1024 * 1024;

pub(crate) fn open_database(path: &Path) -> Option<Foreign> {
    let size = std::fs::metadata(path).ok().filter(|m| m.is_file())?.len();
    let readable = |conn: &Connection| {
        conn.busy_timeout(std::time::Duration::from_secs(5)).is_ok()
            && conn
                .query_row("SELECT count(*) FROM sqlite_master", [], |row| {
                    row.get::<_, i64>(0)
                })
                .is_ok()
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if let Ok(conn) = Connection::open_with_flags(path, flags) {
        if readable(&conn) {
            return Some(Foreign { conn, _copy: None });
        }
    }
    let beside = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let log = std::fs::metadata(beside("-wal")).map_or(0, |m| m.len());
    if log > 0 && size + log <= MOST_COPIED {
        let folder = tempfile::tempdir().ok()?;
        let copy = folder.path().join("copy.db");
        std::fs::copy(path, &copy).ok()?;
        std::fs::copy(beside("-wal"), folder.path().join("copy.db-wal")).ok()?;
        let conn = Connection::open(&copy).ok()?;
        return readable(&conn).then_some(Foreign {
            conn,
            _copy: Some(folder),
        });
    }
    let mut uri = url::Url::from_file_path(path).ok()?;
    uri.set_query(Some("immutable=1"));
    let conn =
        Connection::open_with_flags(uri.as_str(), flags | OpenFlags::SQLITE_OPEN_URI).ok()?;
    readable(&conn).then_some(Foreign { conn, _copy: None })
}

/// The rows `sql` gives, each read by `read`; none when the query does not
/// fit this version of the database.
fn rows<T>(
    conn: &Connection,
    sql: &str,
    mut read: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> Vec<T> {
    let Ok(mut query) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(found) = query.query_map([], |row| read(row)) else {
        return Vec::new();
    };
    found.flatten().collect()
}

fn json_file(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
