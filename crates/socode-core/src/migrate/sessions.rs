//! Conversations held with Claude Code and Codex outside this app: in a
//! terminal, or through Orca, Superset and Conductor, which run the same
//! two. Each is one file of the agent's own, whoever started it, so the
//! tools' databases only say which files are theirs.
use super::{open_database, rows, Found};
use crate::provider::Kind;
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// How a conversation is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The agent's own file (`store::read_provider_session`).
    Provider,
    /// Cursor's database.
    Cursor,
}

/// A conversation held in another tool, and where it belongs here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutsideSession {
    pub reader: Reader,
    pub kind: Kind,
    pub id: String,
    pub file: PathBuf,
    /// The folder it ran in.
    pub folder: String,
    /// The project it is listed under.
    pub project: String,
    /// The project's worktree it ran in, while it exists.
    pub worktree: Option<String>,
    /// The name the tool gave it.
    pub title: Option<String>,
    /// Unix milliseconds.
    pub updated_at: u64,
}

/// A session file of an agent, before it has a project.
#[derive(Clone, Debug)]
pub(super) struct AgentFile {
    pub kind: Kind,
    pub id: String,
    pub file: PathBuf,
    pub folder: String,
    pub updated_at: u64,
}

impl AgentFile {
    pub(super) fn at(&self, place: Place, title: Option<String>) -> OutsideSession {
        OutsideSession {
            reader: Reader::Provider,
            kind: self.kind,
            id: self.id.clone(),
            file: self.file.clone(),
            folder: self.folder.clone(),
            project: place.project,
            worktree: place.worktree,
            title: title.filter(|title| !title.trim().is_empty()),
            updated_at: self.updated_at,
        }
    }
}

/// The project a folder is part of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub project: String,
    pub worktree: Option<String>,
}

/// Which project a folder belongs to: its repository's main checkout, or
/// the folder itself outside a repository.
pub(super) struct Places {
    home: PathBuf,
    known: HashMap<String, Option<Place>>,
}

impl Places {
    pub(super) fn new(home: &Path) -> Self {
        Self {
            home: home.to_owned(),
            known: HashMap::new(),
        }
    }

    /// `None` for a folder that is gone, and for one that is nobody's
    /// project: the home folder, an app's own data, a temporary folder.
    pub(super) fn of(&mut self, folder: &str) -> Option<Place> {
        if let Some(known) = self.known.get(folder) {
            return known.clone();
        }
        let place = self.look(Path::new(folder));
        self.known.insert(folder.to_owned(), place.clone());
        place
    }

    fn look(&self, folder: &Path) -> Option<Place> {
        if !folder.is_absolute() || !folder.is_dir() {
            return None;
        }
        let mut place = Place {
            project: folder.to_string_lossy().into_owned(),
            worktree: None,
        };
        let root = (folder.ancestors())
            .take_while(|dir| *dir != self.home)
            .find(|dir| dir.join(".git").exists());
        if let Some(root) = root {
            place.project = root.to_string_lossy().into_owned();
            if let Some(main) = main_checkout(root) {
                place.worktree = Some(place.project);
                place.project = main.to_string_lossy().into_owned();
            }
        }
        self.fits(Path::new(&place.project)).then_some(place)
    }

    fn fits(&self, project: &Path) -> bool {
        if project.parent().is_none() || project == self.home {
            return false;
        }
        match project.strip_prefix(&self.home) {
            Ok(rest) => (rest.components().next()).is_some_and(|first| {
                let first = first.as_os_str().to_string_lossy();
                !first.starts_with('.') && !matches!(&*first, "Library" | "AppData")
            }),
            Err(_) => !["/tmp", "/private", "/var", "/System", "/usr", "/opt"]
                .iter()
                .any(|outside| project.starts_with(outside)),
        }
    }
}

/// The main checkout of the worktree at `root`, whose `.git` is a file that
/// points into the main one's.
fn main_checkout(root: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(root.join(".git")).ok()?;
    let inside = root.join(link.trim().strip_prefix("gitdir:")?.trim());
    let worktrees = inside.parent()?;
    let git = worktrees.parent()?;
    let main = git.parent()?;
    (worktrees.file_name()? == "worktrees" && git.file_name()? == ".git" && main.is_dir())
        .then(|| main.to_owned())
}

fn modified(path: &Path) -> Option<u64> {
    let meta = std::fs::metadata(path).ok()?;
    let at = meta.modified().ok()?;
    let at = at.duration_since(std::time::UNIX_EPOCH).ok()?;
    (meta.is_file() && meta.len() > 0).then_some(at.as_millis() as u64)
}

/// At most this much of a file is read to find out what it is.
const HEAD: u64 = 4 * 1024 * 1024;

/// The sessions in the Claude Code home `home` that hold a conversation of
/// their own.
pub(super) fn claude(home: &Path) -> Vec<AgentFile> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let folders = std::fs::read_dir(home.join("projects"));
    for folder in folders.into_iter().flatten().flatten() {
        let entries = std::fs::read_dir(folder.path());
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            let id = (path.extension().is_some_and(|ext| ext == "jsonl"))
                .then(|| path.file_stem()?.to_str().map(str::to_owned))
                .flatten()
                .filter(|id| uuid::Uuid::parse_str(id).is_ok());
            let (Some(id), Some(updated_at)) = (id, modified(&path)) else {
                continue;
            };
            let Some(ran_in) = claude_folder(&path) else {
                continue;
            };
            if seen.insert(id.clone()) {
                files.push(AgentFile {
                    kind: Kind::Claude,
                    id,
                    file: path,
                    folder: ran_in,
                    updated_at,
                });
            }
        }
    }
    files
}

/// The folder a Claude Code session began in; `None` for a file without a
/// prompt of its own (a subagent's, or one that was never used).
fn claude_folder(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let reader = std::io::BufReader::new(file.take(HEAD));
    let mut folder = None;
    for line in reader.split(b'\n') {
        let Ok(line) = serde_json::from_slice::<serde_json::Value>(&line.ok()?) else {
            continue;
        };
        if folder.is_none() {
            folder = line["cwd"].as_str().map(str::to_owned);
        }
        if line["type"] == "user" && line["isSidechain"] != true {
            return folder;
        }
    }
    None
}

/// The threads in the Codex home `home` that it can resume: not the archived
/// ones, and not its subagents'.
pub(super) fn codex(home: &Path) -> Vec<AgentFile> {
    let mut files = Vec::new();
    let mut folders = vec![(home.join("sessions"), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let entries = std::fs::read_dir(folder);
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                // By year, month and day.
                if depth < 3 {
                    folders.push((path, depth + 1));
                }
            } else if let Some(file) = codex_file(path) {
                files.push(file);
            }
        }
    }
    // A thread packed since has both files for a moment.
    files.sort_by(|a, b| (&a.id, b.updated_at).cmp(&(&b.id, a.updated_at)));
    files.dedup_by(|a, b| a.id == b.id);
    files
}

fn codex_file(path: PathBuf) -> Option<AgentFile> {
    use std::io::Read;
    let name = path.file_name()?.to_str()?;
    let packed = name.ends_with(".jsonl.zst");
    if !name.starts_with("rollout-") || !(packed || name.ends_with(".jsonl")) {
        return None;
    }
    let updated_at = modified(&path)?;
    let file = std::fs::File::open(&path).ok()?;
    let reader: Box<dyn Read> = if packed {
        Box::new(zstd::stream::read::Decoder::new(file).ok()?)
    } else {
        Box::new(file)
    };
    let mut first = Vec::new();
    std::io::BufReader::new(reader.take(HEAD))
        .read_until(b'\n', &mut first)
        .ok()?;
    let line: serde_json::Value = serde_json::from_slice(&first).ok()?;
    let meta = &line["payload"];
    // A subagent's thread says so with an object in place of a name.
    if line["type"] != "session_meta" || meta["source"].is_object() {
        return None;
    }
    Some(AgentFile {
        kind: Kind::Codex,
        id: meta["id"].as_str()?.to_owned(),
        folder: meta["cwd"].as_str()?.to_owned(),
        file: path,
        updated_at,
    })
}

/// An agent's own sessions, with the projects they ran in.
pub(super) fn placed(files: &[AgentFile], places: &mut Places) -> Found {
    let mut sessions: Vec<OutsideSession> = (files.iter())
        .filter_map(|file| Some(file.at(places.of(&file.folder)?, None)))
        .collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
    Found {
        // The agents keep no list of their own, and a session shows only
        // under a project that is in the sidebar.
        projects: existing(sessions.iter().map(|s| s.project.clone()).collect()),
        sessions,
        ..Found::default()
    }
}

/// Superset: its projects, and the sessions that ran in its worktrees.
pub(super) fn superset(
    place: &Path,
    claude: &[AgentFile],
    codex: &[AgentFile],
    places: &mut Places,
) -> Found {
    let Some(db) = open_database(&place.join("local.db")) else {
        return Found::default();
    };
    let projects = rows(
        &db.conn,
        "SELECT main_repo_path FROM projects ORDER BY last_opened_at DESC",
        |row| row.get::<_, String>(0),
    );
    let worktrees: Vec<(String, String)> = rows(
        &db.conn,
        "SELECT w.path, p.main_repo_path FROM worktrees w JOIN projects p ON p.id=w.project_id",
        |row| Ok((row.get(0)?, row.get(1)?)),
    );
    let mut found = Found {
        projects: existing(projects),
        ..Found::default()
    };
    for file in claude.iter().chain(codex) {
        let Some((_, main)) = (worktrees.iter())
            .find(|(worktree, _)| Path::new(&file.folder).starts_with(Path::new(worktree)))
        else {
            continue;
        };
        if let Some(place) = place_or(places, &file.folder, main) {
            found.sessions.push(file.at(place, None));
        }
    }
    found
}

/// Conductor: its repositories and the sessions of its workspaces. Codex's
/// threads are under `claude_session_id` too.
pub(super) fn conductor(
    place: &Path,
    claude: &[AgentFile],
    codex: &[AgentFile],
    places: &mut Places,
) -> Found {
    let Some(db) = open_database(&place.join("conductor.db")) else {
        return Found::default();
    };
    let projects = rows(&db.conn, "SELECT root_path FROM repos", |row| {
        row.get::<_, String>(0)
    });
    let chats: Vec<(String, Option<String>, String)> = rows(
        &db.conn,
        "SELECT s.claude_session_id, s.title, r.root_path FROM sessions s
         JOIN workspaces w ON w.id=s.workspace_id JOIN repos r ON r.id=w.repository_id
         WHERE s.claude_session_id IS NOT NULL",
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    );
    let files = by_id(claude, codex);
    let mut found = Found {
        projects: existing(projects),
        ..Found::default()
    };
    for (id, title, main) in chats {
        if let Some(file) = files.get(id.as_str()) {
            if let Some(place) = place_or(places, &file.folder, &main) {
                found.sessions.push(file.at(place, title));
            }
        }
    }
    found
}

pub(super) fn by_id<'a>(
    claude: &'a [AgentFile],
    codex: &'a [AgentFile],
) -> HashMap<&'a str, &'a AgentFile> {
    (claude.iter().chain(codex))
        .map(|file| (file.id.as_str(), file))
        .collect()
}

/// Where a session of `folder` belongs; a worktree that was deleted leaves
/// its sessions with the project it was of.
pub(super) fn place_or(places: &mut Places, folder: &str, main: &str) -> Option<Place> {
    places.of(folder).or_else(|| {
        Path::new(main).is_dir().then(|| Place {
            project: main.to_owned(),
            worktree: None,
        })
    })
}

/// The folders that are still there, each once.
pub(super) fn existing(folders: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    (folders.into_iter())
        .map(|folder| match folder.trim_end_matches('/') {
            "" => folder,
            trimmed => trimmed.to_owned(),
        })
        .filter(|folder| Path::new(folder).is_dir() && seen.insert(crate::files::path_key(folder)))
        .collect()
}
