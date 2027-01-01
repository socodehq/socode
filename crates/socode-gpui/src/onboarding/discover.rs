//! What the onboarding looks up on this computer, each off the UI thread:
//! Git repositories in the usual folders, the agent CLIs and their sign-in,
//! the GitHub CLI's sign-in and the other apps' icons.
use super::model::Candidate;
use socode_core::provider::{self, Kind};
use std::path::{Path, PathBuf};

/// The folders searched for repositories, under the home folder: the ones
/// people and tools commonly keep code in. Only those holding one are shown.
const ROOTS: [&str; 15] = [
    "Developer",
    "Projects",
    "Code",
    "Dev",
    "src",
    "repos",
    "git",
    "workspace",
    "Sites",
    "IdeaProjects",
    "PycharmProjects",
    "WebstormProjects",
    "GolandProjects",
    "AndroidStudioProjects",
    "source/repos",
];

/// Go keeps repositories by host and owner (`go/src/github.com/me/tool`).
const GO_ROOT: &str = "go/src";

/// Searched only when the user asks: macOS asks for permission first.
const GUARDED_ROOTS: [&str; 2] = ["Documents", "Desktop"];

/// How far below a root a repository may sit (`~/Dev/_ext/orca`).
const DEPTH: usize = 2;

/// The folder `name` under `home`, with the case it has on the disk.
fn root(home: &Path, name: &str) -> Option<(PathBuf, String)> {
    let mut path = home.to_path_buf();
    for part in name.split('/') {
        let entry = (std::fs::read_dir(&path).ok()?.flatten()).find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(part)
        })?;
        path = entry.path();
    }
    let shown = path.strip_prefix(home).ok()?.to_string_lossy().into_owned();
    path.is_dir().then_some((path, format!("~/{shown}")))
}

fn search(home: &Path, name: &str, depth: usize, found: &mut Vec<Candidate>) {
    let Some((path, shown)) = root(home, name) else {
        return;
    };
    let mut repos = Vec::new();
    collect_repos(&path, depth, &mut repos);
    let mut repos: Vec<Candidate> = (repos.iter())
        .map(|path| candidate(path, shown.clone()))
        .collect();
    repos.sort_by_key(|c| (std::cmp::Reverse(c.changed), c.name.to_lowercase()));
    found.extend(repos);
}

/// The Git repositories in the usual folders under `home`, the last worked
/// on first in each, then `recent` folders the app already knows that are
/// not among them.
pub(crate) fn candidates(home: &Path, recent: &[String]) -> Vec<Candidate> {
    let mut found = Vec::new();
    for name in ROOTS {
        search(home, name, DEPTH, &mut found);
    }
    search(home, GO_ROOT, 3, &mut found);
    for path in recent {
        let key = socode_core::files::path_key(path);
        if found
            .iter()
            .any(|c: &Candidate| socode_core::files::path_key(&c.path) == key)
            || !Path::new(path).is_dir()
        {
            continue;
        }
        found.push(candidate(Path::new(path), "Recent".into()));
    }
    found
}

/// The repositories in Documents and on the Desktop.
pub(crate) fn guarded(home: &Path) -> Vec<Candidate> {
    let mut found = Vec::new();
    for name in GUARDED_ROOTS {
        search(home, name, DEPTH, &mut found);
    }
    found
}

/// When a repository was last worked on, Unix seconds: its last commit,
/// checkout or staging, whichever is newest.
fn changed(path: &Path) -> Option<i64> {
    let git = path.join(".git");
    ["logs/HEAD", "index", "HEAD"]
        .iter()
        .filter_map(|file| std::fs::metadata(git.join(file)).ok()?.modified().ok())
        .max()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|at| at.as_secs() as i64)
}

/// "Today", "Yesterday", "3 days ago", "2 weeks ago", "5 months ago".
pub(crate) fn ago(at: i64, now: i64) -> String {
    let count = |n: i64, unit: &str| {
        if n == 1 {
            format!("1 {unit} ago")
        } else {
            format!("{n} {unit}s ago")
        }
    };
    match (now - at).max(0) / 86_400 {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        days @ 2..=6 => count(days, "day"),
        days @ 7..=29 => count(days / 7, "week"),
        days @ 30..=364 => count(days / 30, "month"),
        days => count(days / 365, "year"),
    }
}

fn collect_repos(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        if hidden || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if path.join(".git").exists() {
            out.push(path);
        } else if depth > 1 {
            collect_repos(&path, depth - 1, out);
        }
    }
}

/// A folder as the Projects step lists it.
pub(crate) fn candidate(path: &Path, note: String) -> Candidate {
    Candidate {
        path: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        techs: techs(path),
        note,
        changed: changed(path),
        ticked: false,
        from: Vec::new(),
    }
}

/// What a folder is made of, from the files at its root: bundled file icon
/// keys, at most three. The languages are the ones the rest of the app
/// finds (`code::languages`); the rest is known by a file of its own.
pub(crate) fn techs(path: &Path) -> Vec<String> {
    use socode_core::code::languages::{self, ProjectLanguage};
    const OTHERS: [(&str, &str); 5] = [
        ("manage.py", "django"),
        ("Gemfile", "ruby"),
        ("pom.xml", "java"),
        ("docker-compose.yml", "docker"),
        ("compose.yaml", "docker"),
    ];
    let written_in = languages::at(path);
    let mut techs: Vec<String> = [
        ProjectLanguage::Rust,
        ProjectLanguage::Go,
        ProjectLanguage::Node,
        ProjectLanguage::Python,
    ]
    .into_iter()
    .filter(|language| written_in.contains(*language))
    .map(|language| language.icon().to_owned())
    .collect();
    for (file, icon) in OTHERS {
        if path.join(file).exists() && !techs.iter().any(|t| t == icon) {
            techs.push(icon.into());
        }
    }
    techs.truncate(3);
    techs
}

/// An agent CLI and how far it is set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Agent {
    pub kind: Kind,
    pub installed: bool,
    /// Signed in, as far as can be told without asking the CLI: Claude Code
    /// and Codex keep an account file; for the others an installed CLI
    /// counts.
    pub ready: bool,
    /// "me@example.com", "Not signed in", "Installed", "Not installed".
    pub detail: String,
}

/// Every agent SOCode works with, the installed ones first.
pub(crate) fn agents() -> Vec<Agent> {
    let profile = socode_core::accounts::Profile::default();
    let mut agents: Vec<Agent> = Kind::ALL
        .into_iter()
        .map(|kind| {
            let installed = provider::resolve(kind).is_some();
            let accounts = kind.subscription_usage();
            let identity = (installed && accounts)
                .then(|| profile.identity(kind))
                .flatten();
            let ready = installed && (!accounts || identity.is_some());
            let detail = if !installed {
                "Not installed".to_owned()
            } else if let Some(email) = identity.as_ref().and_then(|i| i.email.clone()) {
                email
            } else if ready && accounts {
                "Signed in".to_owned()
            } else if accounts {
                "Not signed in".to_owned()
            } else {
                "Installed".to_owned()
            };
            Agent {
                kind,
                installed,
                ready,
                detail,
            }
        })
        .collect();
    agents.sort_by_key(|a| !a.installed);
    agents
}

/// The GitHub CLI's sign-in: `None` without the CLI, else the login it is
/// signed in as (empty when it is signed in but did not say as whom), or
/// `Some(None)` when it is not signed in.
pub(crate) fn github() -> Option<Option<String>> {
    let gh = socode_core::scm::resolve_gui_binary("gh")?;
    let output = std::process::Command::new(gh)
        .args(["auth", "status", "--active", "--hostname", "github.com"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return Some(None);
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Some(Some(github_login(&text)))
}

/// The login `gh auth status` names: "Logged in to github.com account
/// octocat (keyring)" gives "octocat".
fn github_login(status: &str) -> String {
    status
        .split_once(" account ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_default()
        .to_owned()
}

/// The icon of the installed app called `name`, as a picture in `folder`.
/// macOS keeps it in the app as an .icns, which GPUI cannot draw.
#[cfg(target_os = "macos")]
pub(crate) fn app_icon(name: &str, folder: &Path) -> Option<PathBuf> {
    let bundle = [PathBuf::from("/Applications")]
        .into_iter()
        .chain(socode_core::accounts::home().map(|home| home.join("Applications")))
        .map(|dir| dir.join(format!("{name}.app/Contents")))
        .find(|dir| dir.is_dir())?;
    let plist = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIconFile", "raw", "-o", "-"])
        .arg(bundle.join("Info.plist"))
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let file = String::from_utf8(plist.stdout).ok()?;
    let file = file.trim();
    if file.is_empty() || file.contains('/') {
        return None;
    }
    let mut icns = bundle.join("Resources").join(file);
    if icns.extension().is_none() {
        icns.set_extension("icns");
    }
    std::fs::create_dir_all(folder).ok()?;
    let picture = folder.join(format!("{name}.png"));
    let drawn = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "png", "-Z", "128"])
        .arg(&icns)
        .arg("--out")
        .arg(&picture)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    (drawn.status.success() && picture.is_file()).then_some(picture)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn app_icon(_: &str, _: &Path) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onboard_finds_repositories_two_levels_down_and_skips_the_rest() {
        let home = tempfile::tempdir().unwrap();
        let make = |path: &str| std::fs::create_dir_all(home.path().join(path)).unwrap();
        make("Dev/socode/.git");
        make("Dev/_ext/orca/.git");
        make("Dev/notes");
        make("Dev/.hidden/.git");
        make("code/tool/.git");
        make("go/src/example.com/me/cli/.git");
        make("Documents/letter/.git");
        let touch = |path: &str, at: u64| {
            let file = std::fs::File::create(home.path().join(path)).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at);
            file.set_modified(at).unwrap();
        };
        touch("Dev/socode/.git/HEAD", 2_000);
        touch("Dev/_ext/orca/.git/HEAD", 1_000);
        std::fs::write(home.path().join("Dev/socode/Cargo.toml"), "").unwrap();
        let found = candidates(home.path(), &[]);
        let names: Vec<_> = found.iter().map(|c| c.name.as_str()).collect();
        // By folder, the last worked on first; the disk's own case.
        assert_eq!(names, ["tool", "socode", "orca", "cli"]);
        assert_eq!(found[1].techs, ["rust"]);
        assert_eq!(found[1].changed, Some(2_000));
        assert_eq!(found[0].note, "~/code");
        assert!(found.iter().all(|c| !c.on()));
        // Documents raises a macOS prompt: only when asked for.
        let guarded = guarded(home.path());
        assert_eq!(guarded.len(), 1);
        assert_eq!(guarded[0].note, "~/Documents");
    }

    #[test]
    fn onboard_says_when_a_repository_changed() {
        let day = 86_400;
        for (days, text) in [
            (0, "Today"),
            (1, "Yesterday"),
            (3, "3 days ago"),
            (8, "1 week ago"),
            (70, "2 months ago"),
            (800, "2 years ago"),
        ] {
            assert_eq!(ago(0, days * day), text);
        }
    }

    #[test]
    fn onboard_reads_the_github_login() {
        assert_eq!(
            github_login("github.com\n  - Logged in to github.com account octocat (keyring)\n"),
            "octocat"
        );
        assert_eq!(github_login("nothing"), "");
    }
}
