//! What SOCode-related things take on disk, for the Memory panel's "Disk
//! usage" page, and the one action each offers to free some of it.
//!
//! Nothing here runs on its own: the panel calls [`scan`] from a background
//! thread when the user asks, shows the [`Report`] and keeps it with
//! [`save`] so the page opens with the last figures. [`plan`] only lists what
//! to measure (a few git calls per project, no tree walks); [`measure`] walks
//! one tree the way `du` does.
//!
//! Every destructive action is checked again in [`apply`], however the
//! target was found: a report read back from disk is only a suggestion.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The section of the page a target is shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Group {
    BuildOutput,
    Worktrees,
    SOCode,
}

/// What the row's button does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// A Cargo `target/` folder; `dir` holds the `Cargo.toml` beside it.
    CargoClean { dir: PathBuf },
    /// A folder a package manager brings back (`node_modules`).
    Remove { path: PathBuf },
    /// A merged, clean worktree; the app removes it with its own worktree
    /// code, which also tidies its sessions.
    RemoveWorktree {
        repo: PathBuf,
        path: PathBuf,
        branch: Option<String>,
    },
    /// A folder that holds only cache data: its contents go, it stays.
    ClearCache { path: PathBuf },
    /// Nothing is safe to free from here; the app shows it in Finder.
    Reveal { path: PathBuf },
}

impl Action {
    /// Whether carrying it out gives the target's space back.
    fn frees(&self) -> bool {
        !matches!(self, Action::Reveal { .. })
    }
}

/// One row of the page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// The path as a string, stable across scans.
    pub id: String,
    pub group: Group,
    pub name: String,
    pub detail: String,
    pub path: PathBuf,
    /// `None`: shown but kept (SOCode's own data).
    pub action: Option<Action>,
    /// Allocated bytes; `None` until measured or when unreadable.
    pub size: Option<u64>,
}

/// The result of one [`scan`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub scanned_at_ms: u64,
    pub targets: Vec<Target>,
}

impl Report {
    /// What the targets' actions would give back.
    pub fn freeable(&self) -> u64 {
        self.targets
            .iter()
            .filter(|t| t.action.as_ref().is_some_and(Action::frees))
            .filter_map(|t| t.size)
            .sum()
    }

    pub fn total(&self) -> u64 {
        self.targets.iter().filter_map(|t| t.size).sum()
    }
}

/// Where [`scan`] is, given before each target is measured.
#[derive(Clone, Debug)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub current: String,
}

/// What to look at: the projects the user has open, SOCode's data folder and
/// the home folder (the simulators live under it).
pub struct Inputs {
    pub projects: Vec<PathBuf>,
    pub data_dir: PathBuf,
    pub home: PathBuf,
}

/// A broken or huge repository must not hold the page up.
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
/// A clean build of a large workspace can take a while to delete.
const CARGO_TIMEOUT: Duration = Duration::from_secs(600);
/// Past these a single target is not worth the wait: it is shown unmeasured.
const MAX_ENTRIES: u64 = 2_000_000;
const MAX_TIME: Duration = Duration::from_secs(120);
const THREADS: usize = 8;

/// Chromium's cache folder names. Each holds only data it fetches or
/// compiles again; none holds cookies, passwords or site storage.
const CACHE_NAMES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "ShaderCache",
    "GrShaderCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "GPUPersistentCache",
];

/// Lists what to measure, without measuring.
pub fn plan(inputs: &Inputs) -> Vec<Target> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    let mut push = |target: Target, targets: &mut Vec<Target>| {
        let key = std::fs::canonicalize(&target.path).unwrap_or_else(|_| target.path.clone());
        if seen.insert(key) {
            targets.push(target);
        }
    };
    let mut projects: Vec<PathBuf> = Vec::new();
    for project in &inputs.projects {
        let Ok(project) = std::fs::canonicalize(project) else {
            continue;
        };
        if project.is_dir() && !projects.contains(&project) {
            projects.push(project);
        }
    }
    for project in &projects {
        for target in build_output(project) {
            push(target, &mut targets);
        }
    }
    for project in &projects {
        for target in worktrees(project) {
            push(target, &mut targets);
        }
    }
    for target in socode_targets(inputs) {
        push(target, &mut targets);
    }
    targets
}

/// Measures every target in [`plan`]'s order.
pub fn scan(inputs: &Inputs, cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Report {
    let mut targets = plan(inputs);
    let total = targets.len();
    for (done, target) in targets.iter_mut().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        progress(Progress {
            done,
            total,
            current: target.name.clone(),
        });
        target.size = measure(&target.path, cancel);
    }
    subtract_nested(&mut targets, &inputs.data_dir);
    Report {
        scanned_at_ms: now_ms(),
        targets,
    }
}

/// The data folder's figure includes whatever other row sits inside it;
/// without this the page would count those bytes twice.
fn subtract_nested(targets: &mut [Target], data_dir: &Path) {
    let data_dir = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let inside: u64 = targets
        .iter()
        .filter(|t| t.path != data_dir && t.path.starts_with(&data_dir))
        .filter_map(|t| t.size)
        .sum();
    if let Some(own) = targets
        .iter_mut()
        .find(|t| t.path == data_dir && t.action.is_none())
    {
        own.size = own.size.map(|size| size.saturating_sub(inside));
    }
}

/// Measures one directory tree's allocated bytes, as `du` counts them.
pub fn measure(path: &Path, cancel: &AtomicBool) -> Option<u64> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let root = std::fs::symlink_metadata(path).ok()?;
    if !root.is_dir() {
        return Some(root.blocks() * 512);
    }
    let walk = Walk {
        dev: root.dev(),
        cancel,
        stop: AtomicBool::new(false),
        entries: AtomicU64::new(1),
        bytes: AtomicU64::new(root.blocks() * 512),
        linked: Mutex::new(HashSet::new()),
        started: Instant::now(),
    };
    let children: Vec<PathBuf> = std::fs::read_dir(path)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    let queue = Mutex::new(children);
    let threads = THREADS
        .min(queue.lock().map(|q| q.len()).unwrap_or(0))
        .max(1);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop());
                match next {
                    Some(child) if !walk.stopped() => walk.tree(child),
                    _ => break,
                }
            });
        }
    });
    if walk.stopped() {
        return None;
    }
    Some(walk.bytes.load(Ordering::Relaxed))
}

/// The shared state of one [`measure`].
struct Walk<'a> {
    dev: u64,
    cancel: &'a AtomicBool,
    /// Set past the budget, so every thread gives up.
    stop: AtomicBool,
    entries: AtomicU64,
    bytes: AtomicU64,
    /// Files with more than one link, so each is counted once.
    linked: Mutex<HashSet<(u64, u64)>>,
    started: Instant,
}

impl Walk<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.load(Ordering::Relaxed)
    }

    fn tree(&self, top: PathBuf) {
        let mut stack = vec![top];
        while let Some(path) = stack.pop() {
            let entries = self.entries.fetch_add(1, Ordering::Relaxed) + 1;
            // The clock is read every so often: it costs more than a counter.
            if entries > MAX_ENTRIES
                || (entries.is_multiple_of(1024) && self.started.elapsed() > MAX_TIME)
            {
                self.stop.store(true, Ordering::Relaxed);
            }
            if self.stopped() {
                return;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            // A mounted volume inside the tree is not what it takes.
            if meta.dev() != self.dev {
                continue;
            }
            if meta.nlink() > 1 && !meta.is_dir() {
                let fresh = self
                    .linked
                    .lock()
                    .map(|mut seen| seen.insert((meta.dev(), meta.ino())))
                    .unwrap_or(true);
                if !fresh {
                    continue;
                }
            }
            self.bytes.fetch_add(meta.blocks() * 512, Ordering::Relaxed);
            if meta.is_dir() {
                // An unreadable folder is skipped; the rest still counts.
                if let Ok(read) = std::fs::read_dir(&path) {
                    stack.extend(read.flatten().map(|entry| entry.path()));
                }
            }
        }
    }
}

/// Carries out a target's action. Blocking: `cargo clean` and large deletes
/// take a while.
pub fn apply(action: &Action) -> Result<(), String> {
    match action {
        Action::CargoClean { dir } => cargo_clean(dir),
        Action::Remove { path } => {
            check_folder(path)?;
            if path.file_name().and_then(|n| n.to_str()) != Some("node_modules") {
                return Err("Only node_modules folders are removed from here.".into());
            }
            std::fs::remove_dir_all(path)
                .map_err(|e| format!("Could not remove {}: {e}.", path.display()))
        }
        Action::ClearCache { path } => {
            check_folder(path)?;
            if !is_cache_folder(path) {
                return Err(format!(
                    "{} is not a cache folder SOCode clears.",
                    path.display()
                ));
            }
            clear_contents(path)
        }
        Action::RemoveWorktree { .. } => {
            Err("Worktrees are removed and handled by the app.".into())
        }
        Action::Reveal { .. } => Err("Revealing a folder is handled by the app.".into()),
    }
}

/// The checks every destructive action makes, whatever the report said.
fn check_folder(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| format!("{} is no longer there.", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a link, so it is left alone.",
            path.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("{} is not a folder.", path.display()));
    }
    let real = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}.", path.display()))?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home = home.and_then(|h| std::fs::canonicalize(h).ok());
    if real.parent().is_none() || home.as_deref() == Some(real.as_path()) {
        return Err(format!("{} is too broad to delete.", path.display()));
    }
    // SOCode's data folder holds the database; it is never a cache or a
    // build output, whatever a report read back from disk says.
    if real.join("socode.db").exists() || real.join("monocode.db").exists() {
        return Err(format!("{} holds SOCode's data.", path.display()));
    }
    Ok(())
}

/// Chromium's own cache folders, and the `Browser` folder under
/// `~/Library/Caches/<data folder>` where it keeps a profile's HTTP and code
/// caches on macOS.
fn is_cache_folder(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if CACHE_NAMES.contains(&name) {
        return true;
    }
    name == "Browser"
        && path
            .parent()
            .and_then(Path::parent)
            .is_some_and(|caches| caches.ends_with("Library/Caches"))
}

fn clear_contents(path: &Path) -> Result<(), String> {
    let read =
        std::fs::read_dir(path).map_err(|e| format!("Could not open {}: {e}.", path.display()))?;
    let mut failed = 0usize;
    for entry in read.flatten() {
        let child = entry.path();
        let gone = match std::fs::symlink_metadata(&child) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&child),
            Ok(_) => std::fs::remove_file(&child),
            Err(e) => Err(e),
        };
        if gone.is_err() {
            failed += 1;
        }
    }
    match failed {
        0 => Ok(()),
        1 => Err("One item could not be removed.".into()),
        n => Err(format!("{n} items could not be removed.")),
    }
}

fn cargo_clean(dir: &Path) -> Result<(), String> {
    check_folder(dir)?;
    if !dir.join("Cargo.toml").is_file() {
        return Err(format!("{} has no Cargo.toml.", dir.display()));
    }
    let target = dir.join("target");
    // Named explicitly: a CARGO_TARGET_DIR in SOCode's environment or a
    // `.cargo/config.toml` would otherwise point `cargo clean` elsewhere.
    let mut command = Command::new(cargo_path());
    command
        .args(["clean", "--target-dir"])
        .arg(&target)
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR");
    if run(command, CARGO_TIMEOUT).is_some() {
        return Ok(());
    }
    // Without cargo (or when it failed) the folder itself goes, once it is
    // plainly the build output beside that Cargo.toml.
    check_folder(&target)?;
    std::fs::remove_dir_all(&target).map_err(|e| {
        format!(
            "cargo clean failed and {} could not be removed: {e}.",
            target.display()
        )
    })
}

/// `cargo` from PATH, else where rustup puts it: an app started from the
/// Dock has a short PATH.
fn cargo_path() -> PathBuf {
    let found = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("cargo"))
            .find(|path| path.is_file())
    });
    found.unwrap_or_else(|| {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        home.join(".cargo/bin/cargo")
    })
}

/// Runs `command` and answers its standard output when it succeeds within
/// `timeout`; a command still running then is killed.
fn run(mut command: Command, timeout: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Read on the side, or a chatty command fills the pipe and never exits.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        out
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.join().ok()?;
    status.filter(|s| s.success()).map(|_| out)
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    run(command, GIT_TIMEOUT)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn target(
    group: Group,
    name: String,
    detail: &str,
    path: PathBuf,
    action: Option<Action>,
) -> Target {
    Target {
        id: path.to_string_lossy().into_owned(),
        group,
        name,
        detail: detail.into(),
        path,
        action,
        size: None,
    }
}

/// Real folders, not links, that are not hidden or themselves build output.
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = read
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| {
            let name = file_name(path);
            !name.starts_with('.') && name != "node_modules" && name != "target"
        })
        .collect();
    dirs.sort();
    dirs
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// `target/` beside a `Cargo.toml` and `node_modules/` beside a
/// `package.json`, at the project root and up to two folders down: SOCode's
/// own workspace manifest sits in `crates/socode-gpui`.
fn build_output(project: &Path) -> Vec<Target> {
    let mut dirs = vec![project.to_path_buf()];
    for child in subfolders(project) {
        dirs.extend(subfolders(&child));
        dirs.push(child);
    }
    dirs.sort();
    let project_name = file_name(project);
    let label = |path: &Path| {
        let rel = path.strip_prefix(project).unwrap_or(path);
        format!("{project_name}/{}", rel.display())
    };
    let mut out = Vec::new();
    for dir in dirs {
        let build = dir.join("target");
        if dir.join("Cargo.toml").is_file() && is_real_dir(&build) {
            out.push(target(
                Group::BuildOutput,
                label(&build),
                "Rust build cache · rebuilt when needed",
                build,
                Some(Action::CargoClean { dir: dir.clone() }),
            ));
        }
        let modules = dir.join("node_modules");
        if dir.join("package.json").is_file() && is_real_dir(&modules) {
            out.push(target(
                Group::BuildOutput,
                label(&modules),
                "npm install brings it back",
                modules.clone(),
                Some(Action::Remove { path: modules }),
            ));
        }
    }
    out
}

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Default, PartialEq)]
struct Worktree {
    path: PathBuf,
    branch: Option<String>,
    locked: bool,
    bare: bool,
}

fn parse_worktrees(text: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut tree = Worktree::default();
        for line in block.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                tree.path = PathBuf::from(path);
            } else if let Some(branch) = line.strip_prefix("branch ") {
                let short = branch.strip_prefix("refs/heads/").unwrap_or(branch);
                tree.branch = Some(short.to_string());
            } else if line == "locked" || line.starts_with("locked ") {
                tree.locked = true;
            } else if line == "bare" {
                tree.bare = true;
            }
        }
        if !tree.path.as_os_str().is_empty() {
            out.push(tree);
        }
    }
    out
}

/// The branch work is merged into: what `origin/HEAD` names, else `main`,
/// else `master`.
fn default_branch(repo: &Path) -> Option<String> {
    if let Some(head) = git(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        let head = head.trim();
        if !head.is_empty() {
            return Some(head.to_string());
        }
    }
    ["main", "master"]
        .into_iter()
        .find(|name| {
            git(
                repo,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{name}"),
                ],
            )
            .is_some()
        })
        .map(str::to_string)
}

/// Linked worktrees whose branch is merged and which hold no uncommitted
/// changes: removing them loses nothing.
fn worktrees(project: &Path) -> Vec<Target> {
    let Some(list) = git(project, &["worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    let trees = parse_worktrees(&list);
    // The first entry is the main worktree, which is never offered.
    let Some((main, linked)) = trees.split_first() else {
        return Vec::new();
    };
    if linked.is_empty() {
        return Vec::new();
    }
    let Some(base) = default_branch(&main.path) else {
        return Vec::new();
    };
    let Some(merged) = git(
        &main.path,
        &["branch", "--format=%(refname:short)", "--merged", &base],
    ) else {
        return Vec::new();
    };
    let merged: HashSet<&str> = merged.lines().map(str::trim).collect();
    let base_tip = git(&main.path, &["rev-parse", &base]);
    let base_short = base.rsplit('/').next().unwrap_or(&base);
    let repo_name = file_name(&main.path);
    let now = now_ms() / 1000;
    let mut out = Vec::new();
    for tree in linked {
        let Some(branch) = tree.branch.as_deref() else {
            continue;
        };
        if tree.locked || tree.bare || branch == base_short || !merged.contains(branch) {
            continue;
        }
        if !is_real_dir(&tree.path) {
            continue;
        }
        // A branch still at the base's tip was most likely just started, not
        // merged: there is nothing in it yet.
        if base_tip.is_some() && git(&main.path, &["rev-parse", branch]) == base_tip {
            continue;
        }
        match git(&tree.path, &["status", "--porcelain"]) {
            Some(status) if status.trim().is_empty() => {}
            _ => continue,
        }
        let when = git(&main.path, &["log", "-1", "--format=%ct", branch])
            .and_then(|t| t.trim().parse::<u64>().ok());
        let detail = match when {
            Some(at) => format!(
                "{repo_name} · merged {}",
                relative_time(now.saturating_sub(at))
            ),
            None => format!("{repo_name} · merged"),
        };
        out.push(target(
            Group::Worktrees,
            branch.to_string(),
            &detail,
            tree.path.clone(),
            Some(Action::RemoveWorktree {
                repo: main.path.clone(),
                path: tree.path.clone(),
                branch: Some(branch.to_string()),
            }),
        ));
    }
    out
}

/// "6 days ago", from an age in seconds.
fn relative_time(secs: u64) -> String {
    let (n, unit) = match secs {
        0..60 => return "just now".into(),
        60..3_600 => (secs / 60, "minute"),
        3_600..86_400 => (secs / 3_600, "hour"),
        86_400..2_592_000 => (secs / 86_400, "day"),
        2_592_000..31_536_000 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural} ago")
}

/// Where Chromium keeps the HTTP and code caches of SOCode's browser. The
/// profiles live in `<data folder>/Browser`; on macOS Chromium moves their
/// caches to the same path under `~/Library/Caches` instead of Application
/// Support, so that folder holds only cache data (no cookies, passwords or
/// site storage, which stay beside the profile).
fn web_cache_dir(data_dir: &Path, home: &Path) -> Option<PathBuf> {
    let rel = data_dir
        .strip_prefix(home.join("Library/Application Support"))
        .ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    Some(home.join("Library/Caches").join(rel).join("Browser"))
}

fn socode_targets(inputs: &Inputs) -> Vec<Target> {
    let mut out = Vec::new();
    if let Some(cache) = web_cache_dir(&inputs.data_dir, &inputs.home).filter(|p| is_real_dir(p)) {
        out.push(target(
            Group::SOCode,
            "Web page cache".into(),
            "Sign-ins and passwords stay",
            cache.clone(),
            Some(Action::ClearCache { path: cache }),
        ));
    }
    let devices = inputs.home.join("Library/Developer/CoreSimulator/Devices");
    if is_real_dir(&devices) {
        out.push(target(
            Group::SOCode,
            "Simulator devices".into(),
            "Managed by Xcode",
            devices.clone(),
            Some(Action::Reveal { path: devices }),
        ));
    }
    if let Ok(data) = std::fs::canonicalize(&inputs.data_dir) {
        if data.is_dir() {
            out.push(target(
                Group::SOCode,
                "Conversations and settings".into(),
                "Kept",
                data,
                None,
            ));
        }
    }
    out
}

fn report_path(data_dir: &Path) -> PathBuf {
    data_dir.join("disk-usage.json")
}

/// The last saved report, so the page opens with figures before a new scan.
pub fn load(data_dir: &Path) -> Option<Report> {
    let text = std::fs::read_to_string(report_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save(data_dir: &Path, report: &Report) -> std::io::Result<()> {
    let path = report_path(data_dir);
    let json = serde_json::to_vec_pretty(report).map_err(std::io::Error::other)?;
    // Written beside and renamed, so a crash never leaves half a file.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, &path)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = fs::canonicalize(dir.path()).unwrap();
        (dir, path)
    }

    fn blocks(path: &Path) -> u64 {
        fs::symlink_metadata(path).unwrap().blocks() * 512
    }

    #[test]
    fn measure_counts_blocks_and_a_hard_link_once_without_following_links() {
        let (_guard, root) = tmp();
        let (_outside_guard, outside) = tmp();
        let tree = root.join("tree");
        fs::create_dir_all(tree.join("sub")).unwrap();
        let file = tree.join("sub/data.bin");
        fs::write(&file, vec![7u8; 100_000]).unwrap();
        fs::hard_link(&file, tree.join("twin.bin")).unwrap();
        let big = outside.join("big.bin");
        fs::write(&big, vec![1u8; 1_000_000]).unwrap();
        std::os::unix::fs::symlink(&big, tree.join("link")).unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("dir-link")).unwrap();

        let expected = blocks(&tree)
            + blocks(&tree.join("sub"))
            + blocks(&file)
            + blocks(&tree.join("link"))
            + blocks(&tree.join("dir-link"));
        let cancel = AtomicBool::new(false);
        let measured = measure(&tree, &cancel).unwrap();
        assert_eq!(measured, expected);
        assert!(measured >= 100_000);
        assert!(measured < 1_000_000);
        // Allocated blocks, not the length: an empty file takes none.
        let empty = root.join("empty");
        fs::write(&empty, b"").unwrap();
        assert_eq!(measure(&empty, &cancel), Some(blocks(&empty)));
    }

    #[test]
    fn measure_returns_none_when_cancelled_or_missing() {
        let (_guard, root) = tmp();
        fs::write(root.join("a"), b"hello").unwrap();
        assert_eq!(measure(&root, &AtomicBool::new(true)), None);
        assert_eq!(
            measure(&root.join("missing"), &AtomicBool::new(false)),
            None
        );
    }

    fn inputs(projects: Vec<PathBuf>, root: &Path) -> Inputs {
        Inputs {
            projects,
            data_dir: root.join("no-data"),
            home: root.join("no-home"),
        }
    }

    #[test]
    fn plan_finds_build_output_beside_its_manifest() {
        let (_guard, root) = tmp();
        let project = root.join("app");
        let gpui = project.join("crates/gpui");
        fs::create_dir_all(gpui.join("target/debug")).unwrap();
        fs::write(gpui.join("Cargo.toml"), "[package]").unwrap();
        // A target folder without a manifest is someone else's.
        fs::create_dir_all(project.join("crates/other/target")).unwrap();
        let web = project.join("web");
        fs::create_dir_all(web.join("node_modules/left-pad")).unwrap();
        fs::write(web.join("package.json"), "{}").unwrap();
        fs::create_dir_all(project.join("loose/node_modules")).unwrap();

        let targets = plan(&inputs(vec![project.clone()], &root));
        let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["app/crates/gpui/target", "app/web/node_modules"]);
        assert_eq!(
            targets[0].action,
            Some(Action::CargoClean { dir: gpui.clone() })
        );
        assert_eq!(targets[0].id, gpui.join("target").to_string_lossy());
        assert_eq!(
            targets[1].action,
            Some(Action::Remove {
                path: web.join("node_modules")
            })
        );
        assert!(targets.iter().all(|t| t.group == Group::BuildOutput));
        // The same project twice is listed once.
        assert_eq!(
            plan(&inputs(vec![project.clone(), project], &root)).len(),
            2
        );
    }

    #[test]
    fn plan_lists_the_socode_rows() {
        let (_guard, root) = tmp();
        let home = root.join("home");
        let data = home.join("Library/Application Support/SOCode");
        let cache = home.join("Library/Caches/SOCode/Browser");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(cache.join("Default/Cache")).unwrap();
        fs::create_dir_all(home.join("Library/Developer/CoreSimulator/Devices")).unwrap();
        let targets = plan(&Inputs {
            projects: vec![],
            data_dir: data.clone(),
            home: home.clone(),
        });
        let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Web page cache",
                "Simulator devices",
                "Conversations and settings"
            ]
        );
        assert_eq!(targets[0].action, Some(Action::ClearCache { path: cache }));
        assert!(matches!(targets[1].action, Some(Action::Reveal { .. })));
        assert_eq!(targets[2].action, None);
    }

    fn row(size: u64, action: Option<Action>) -> Target {
        target(Group::SOCode, "x".into(), "", PathBuf::from("/x"), action).with_size(size)
    }

    impl Target {
        fn with_size(mut self, size: u64) -> Self {
            self.size = Some(size);
            self
        }
    }

    #[test]
    fn freeable_leaves_out_reveal_and_kept_rows() {
        let path = PathBuf::from("/p");
        let report = Report {
            scanned_at_ms: 1,
            targets: vec![
                row(1, Some(Action::CargoClean { dir: path.clone() })),
                row(2, Some(Action::Remove { path: path.clone() })),
                row(
                    4,
                    Some(Action::RemoveWorktree {
                        repo: path.clone(),
                        path: path.clone(),
                        branch: None,
                    }),
                ),
                row(8, Some(Action::ClearCache { path: path.clone() })),
                row(16, Some(Action::Reveal { path })),
                row(32, None),
            ],
        };
        assert_eq!(report.freeable(), 15);
        assert_eq!(report.total(), 63);
    }

    #[test]
    fn nested_rows_are_not_counted_twice() {
        let data = PathBuf::from("/data");
        let mut targets = vec![
            target(Group::SOCode, "c".into(), "", data.join("cache"), None).with_size(30),
            target(Group::SOCode, "d".into(), "", data.clone(), None).with_size(100),
        ];
        subtract_nested(&mut targets, &data);
        assert_eq!(targets[1].size, Some(70));
    }

    #[test]
    fn report_round_trips_through_its_file() {
        let (_guard, root) = tmp();
        assert!(load(&root).is_none());
        let report = Report {
            scanned_at_ms: 42,
            targets: vec![row(
                9,
                Some(Action::Remove {
                    path: root.join("node_modules"),
                }),
            )],
        };
        save(&root, &report).unwrap();
        let back = load(&root).unwrap();
        assert_eq!(back.scanned_at_ms, 42);
        assert_eq!(back.targets, report.targets);
    }

    #[test]
    fn apply_refuses_what_it_should_not_delete() {
        let (_guard, root) = tmp();
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("main.rs"), "fn main() {}").unwrap();
        assert!(apply(&Action::Remove { path: src.clone() }).is_err());
        assert!(src.join("main.rs").exists());
        // A link named node_modules is not followed.
        let link = root.join("node_modules");
        std::os::unix::fs::symlink(&src, &link).unwrap();
        assert!(apply(&Action::Remove { path: link }).is_err());
        assert!(apply(&Action::ClearCache { path: src.clone() }).is_err());
        assert!(src.join("main.rs").exists());
        assert!(apply(&Action::Reveal { path: src.clone() }).is_err());
        assert!(apply(&Action::CargoClean { dir: src }).is_err());
    }

    #[test]
    fn apply_removes_node_modules_and_clears_a_cache() {
        let (_guard, root) = tmp();
        let modules = root.join("node_modules");
        fs::create_dir_all(modules.join("pkg")).unwrap();
        apply(&Action::Remove {
            path: modules.clone(),
        })
        .unwrap();
        assert!(!modules.exists());

        let cache = root.join("Library/Caches/SOCode/Browser");
        fs::create_dir_all(cache.join("Default/Cache")).unwrap();
        fs::write(cache.join("Default/Cache/entry"), b"x").unwrap();
        apply(&Action::ClearCache {
            path: cache.clone(),
        })
        .unwrap();
        assert!(cache.is_dir());
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    }

    #[test]
    fn parses_worktree_porcelain() {
        let text = "worktree /r\nHEAD abc\nbranch refs/heads/main\n\n\
                    worktree /w\nHEAD def\nbranch refs/heads/feat/x\nlocked\n\n\
                    worktree /d\nHEAD 123\ndetached\n";
        let trees = parse_worktrees(text);
        assert_eq!(trees.len(), 3);
        assert_eq!(trees[1].branch.as_deref(), Some("feat/x"));
        assert!(trees[1].locked);
        assert_eq!(trees[2].branch, None);
    }

    #[test]
    fn relative_times_read_naturally() {
        assert_eq!(relative_time(5), "just now");
        assert_eq!(relative_time(3 * 3_600), "3 hours ago");
        assert_eq!(relative_time(86_400), "1 day ago");
        assert_eq!(relative_time(6 * 86_400), "6 days ago");
        assert_eq!(relative_time(65 * 86_400), "2 months ago");
    }

    fn git_ok(dir: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[test]
    fn plan_offers_a_merged_clean_worktree() {
        let (_guard, root) = tmp();
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        if !git_ok(&repo, &["init", "-q", "-b", "main"]) {
            eprintln!("git is not available; skipping");
            return;
        }
        fs::write(repo.join("a.txt"), "a").unwrap();
        assert!(git_ok(&repo, &["add", "."]));
        assert!(git_ok(&repo, &["commit", "-q", "-m", "first"]));
        assert!(git_ok(&repo, &["checkout", "-q", "-b", "feat/done"]));
        fs::write(repo.join("b.txt"), "b").unwrap();
        assert!(git_ok(&repo, &["add", "."]));
        assert!(git_ok(&repo, &["commit", "-q", "-m", "work"]));
        assert!(git_ok(&repo, &["checkout", "-q", "main"]));
        assert!(git_ok(
            &repo,
            &["merge", "-q", "--no-ff", "-m", "merge", "feat/done"]
        ));
        // A branch with work of its own that is not merged.
        assert!(git_ok(&repo, &["branch", "feat/open"]));
        let done = root.join("wt-done");
        let open = root.join("wt-open");
        assert!(git_ok(
            &repo,
            &["worktree", "add", "-q", done.to_str().unwrap(), "feat/done"]
        ));
        assert!(git_ok(
            &repo,
            &["worktree", "add", "-q", open.to_str().unwrap(), "feat/open"]
        ));
        fs::write(open.join("c.txt"), "c").unwrap();
        assert!(git_ok(&open, &["add", "."]));
        assert!(git_ok(&open, &["commit", "-q", "-m", "open work"]));

        let targets = plan(&inputs(vec![repo.clone()], &root));
        let trees: Vec<&Target> = targets
            .iter()
            .filter(|t| t.group == Group::Worktrees)
            .collect();
        assert_eq!(trees.len(), 1, "{targets:?}");
        assert_eq!(trees[0].name, "feat/done");
        assert!(trees[0].detail.starts_with("repo · merged "));
        assert_eq!(
            trees[0].action,
            Some(Action::RemoveWorktree {
                repo: repo.clone(),
                path: done.clone(),
                branch: Some("feat/done".into()),
            })
        );

        // Uncommitted changes keep it off the list.
        fs::write(done.join("dirty.txt"), "x").unwrap();
        let targets = plan(&inputs(vec![repo], &root));
        assert!(targets.iter().all(|t| t.group != Group::Worktrees));
    }
}
