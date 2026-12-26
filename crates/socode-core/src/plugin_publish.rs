//! `plugin publish`: sends a plugin's sources to the community store as a
//! pull request, with the user's own GitHub login (docs/native/plugins/
//! marketplace.md §6.1). The author never touches the store repository by
//! hand, and nothing but the pull request gives anyone a way into the store.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use socode_plugins::{store, Manifest};

use crate::inbox::{run_gh, run_git_raw};
use crate::plugins_cli::Failure;

const STORE: &str = "socodehq/community-plugins";
const MAX_BYTES: u64 = 50 * 1024 * 1024;

pub struct Options<'a> {
    /// Whose folder it goes to, for a maintainer of someone else's plugin.
    pub owner: Option<&'a str>,
    /// Only say what would be sent.
    pub dry_run: bool,
}

fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    (code, message.into())
}

fn github(message: String) -> Failure {
    fail("github_failed", message)
}

pub fn publish(folder: &Path, options: &Options<'_>) -> Result<Value, Failure> {
    let folder = folder
        .canonicalize()
        .map_err(|e| fail("not_found", format!("{}: {e}", folder.display())))?;
    let manifest = Manifest::read(&folder).map_err(|e| (e.code, e.message))?;
    let problems = store::lint_community(&folder, &manifest);
    if !problems.is_empty() {
        return Err(fail("store_not_ready", problems.join("\n")));
    }
    if let Some(owner) = options.owner.filter(|o| !store::is_github_login(o)) {
        return Err(fail("usage", format!("\"{owner}\" is not a GitHub login")));
    }
    let files = sources(&folder)?;
    if options.dry_run {
        return Ok(json!({
            "ok": true,
            "id": manifest.id,
            "version": manifest.version,
            "store": format!("https://github.com/{STORE}"),
            "files": files,
            "access": crate::plugins_cli::access(&manifest),
        }));
    }

    let temp = tempfile::tempdir().map_err(|e| fail("io", e.to_string()))?;
    let login = run_gh(temp.path(), &["api", "user", "--jq", ".login"], false).map_err(github)?;
    if !store::is_github_login(&login) {
        return Err(github("GitHub did not say who is signed in".into()));
    }
    run_gh(temp.path(), &["repo", "fork", STORE, "--clone=false"], true).map_err(github)?;
    let upstream = format!("https://github.com/{STORE}.git");
    let target = format!(
        "plugins/{}/{}",
        options.owner.unwrap_or(&login),
        manifest.id
    );
    let clone = checkout(temp.path(), &upstream, &target).map_err(github)?;
    let update = clone.join(&target).join("socode-plugin.json").exists();
    let title = format!(
        "{} {} {}",
        if update { "Update" } else { "Add" },
        manifest.name,
        manifest.version
    );
    commit(&clone, &folder, &files, &target, &title, &login)?;

    // One branch per plugin, made and only ever written by this command, so
    // publishing again updates the pull request that is open.
    let branch = format!("plugin/{}", manifest.id);
    push(
        &clone,
        &format!("https://github.com/{login}/community-plugins.git"),
        &branch,
    )
    .map_err(github)?;
    let head = format!("{login}:{branch}");
    let open = run_gh(
        &clone,
        &[
            "api",
            &format!("repos/{STORE}/pulls?state=open&head={head}"),
            "--jq",
            ".[0].html_url // \"\"",
        ],
        true,
    )
    .map_err(github)?;
    let url = if open.is_empty() {
        run_gh(
            &clone,
            &[
                "api",
                &format!("repos/{STORE}/pulls"),
                "-f",
                &format!("title={title}"),
                "-f",
                &format!("head={head}"),
                "-f",
                "base=main",
                "-f",
                &format!("body={}", body(&folder, &manifest)),
                "--jq",
                ".html_url",
            ],
            false,
        )
        .map_err(github)?
    } else {
        open.clone()
    };
    Ok(json!({
        "ok": true,
        "id": manifest.id,
        "version": manifest.version,
        "pullRequest": url,
        "updated": !open.is_empty(),
        "next": "the store's checks answer in a comment on the pull request; a person reviews it after them",
    }))
}

/// What the author writes in Git: everything `.gitignore` leaves, whether or
/// not the folder is a repository. Build output stays out, CI makes its own.
fn sources(folder: &Path) -> Result<Vec<String>, Failure> {
    let index = tempfile::tempdir().map_err(|e| fail("io", e.to_string()))?;
    let git = |args: &[&str]| run_git_raw(folder, args).map_err(|e| fail("git_failed", e));
    let git_dir = format!("--git-dir={}", index.path().display());
    git(&["init", "--quiet", "--bare", &index.path().to_string_lossy()])?;
    let listed = git(&[
        &git_dir,
        "--work-tree=.",
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
    ])?;
    let mut files = Vec::new();
    let mut bytes = 0;
    for name in listed.split('\0').filter(|n| !n.is_empty()) {
        let parts: Vec<&str> = name.split('/').collect();
        let last = parts.last().copied().unwrap_or_default();
        if parts.contains(&"node_modules") || parts.contains(&".git") || last == ".DS_Store" {
            continue;
        }
        // The pull request is public at once, before any check runs.
        if last == ".env"
            || last.starts_with(".env.")
            || [".pem", ".key", ".p12"].iter().any(|e| last.ends_with(e))
        {
            return Err(fail(
                "secret_file",
                format!("{name} may hold a secret; remove it or add it to .gitignore"),
            ));
        }
        let meta = std::fs::symlink_metadata(folder.join(name))
            .map_err(|e| fail("io", format!("{name}: {e}")))?;
        if !meta.is_file() {
            return Err(fail(
                "plugin_invalid",
                format!("{name} is a link, a repository or a special file"),
            ));
        }
        bytes += meta.len();
        files.push(name.to_owned());
    }
    if bytes > MAX_BYTES {
        return Err(fail(
            "too_large",
            "the sources are over 50 MiB; add what is not a source to .gitignore",
        ));
    }
    files.sort();
    Ok(files)
}

/// The store repository with only the plugin's folder checked out.
fn checkout(temp: &Path, upstream: &str, target: &str) -> Result<PathBuf, String> {
    run_git_raw(
        temp,
        &[
            "clone",
            "--quiet",
            "--depth=1",
            "--filter=blob:none",
            "--sparse",
            upstream,
            "store",
        ],
    )?;
    let clone = temp.join("store");
    run_git_raw(&clone, &["sparse-checkout", "set", target])?;
    Ok(clone)
}

/// Replaces the plugin's folder in the clone with `files` and commits it.
fn commit(
    clone: &Path,
    folder: &Path,
    files: &[String],
    target: &str,
    title: &str,
    login: &str,
) -> Result<(), Failure> {
    let io = |e: std::io::Error| fail("io", e.to_string());
    let to = clone.join(target);
    if to.exists() {
        std::fs::remove_dir_all(&to).map_err(io)?;
    }
    for name in files {
        let file = to.join(name);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::copy(folder.join(name), file).map_err(io)?;
    }
    let git = |args: &[&str]| run_git_raw(clone, args).map_err(|e| fail("git_failed", e));
    git(&["add", "--all", "--force", "--", target])?;
    if git(&["status", "--porcelain"])?.trim().is_empty() {
        return Err(fail(
            "nothing_changed",
            "the store already has exactly these files",
        ));
    }
    // GitHub's no-reply address: a public commit must not show the user's own.
    git(&[
        "-c",
        &format!("user.name={login}"),
        "-c",
        &format!("user.email={login}@users.noreply.github.com"),
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        title,
    ])?;
    Ok(())
}

/// A new fork takes GitHub a few seconds to make.
fn push(clone: &Path, fork: &str, branch: &str) -> Result<(), String> {
    let to = format!("HEAD:refs/heads/{branch}");
    let mut tries = 0;
    loop {
        match run_git_raw(clone, &["push", "--quiet", "--force", fork, &to]) {
            Ok(_) => return Ok(()),
            Err(error) if tries >= 4 => return Err(error),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

fn body(folder: &Path, manifest: &Manifest) -> String {
    let changelog = std::fs::read_to_string(folder.join(store::CHANGELOG_FILE)).unwrap_or_default();
    let mut text = manifest.description.clone().unwrap_or_default();
    let changes = section(&changelog, &manifest.version);
    if !changes.is_empty() {
        text = format!("{text}\n\n### {}\n\n{changes}", manifest.version);
    }
    text.trim().to_owned()
}

/// The lines under `## <version>` of a changelog.
fn section(changelog: &str, version: &str) -> String {
    let lines: Vec<&str> = changelog
        .lines()
        .skip_while(|line| !(line.starts_with("## ") && store::changelog_has(line, version)))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .collect();
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn only_sources_are_sent_and_secrets_stop_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, ".gitignore", "dist/\n");
        write(root, "src/main.ts", "x");
        write(root, "dist/main.js", "x");
        write(root, "node_modules/a/index.js", "x");
        write(root, ".DS_Store", "x");
        assert_eq!(sources(root).unwrap(), [".gitignore", "src/main.ts"]);
        write(root, ".env", "TOKEN=1");
        assert_eq!(sources(root).unwrap_err().0, "secret_file");
        std::fs::remove_file(root.join(".env")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", root.join("link")).unwrap();
        assert_eq!(sources(root).unwrap_err().0, "plugin_invalid");
    }

    #[test]
    fn a_plugin_is_committed_and_pushed_to_its_own_branch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |at: &Path, args: &[&str]| run_git_raw(at, args).unwrap();
        let (seed, fork) = (root.join("seed"), root.join("fork.git"));
        write(&seed, "plugins/acme/tool/old.js", "old");
        write(&seed, "README.md", "store");
        git(&seed, &["init", "--quiet", "-b", "main"]);
        git(&seed, &["add", "."]);
        git(
            &seed,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                "seed",
            ],
        );
        git(root, &["clone", "--quiet", "--bare", "seed", "fork.git"]);
        let plugin = root.join("plugin");
        write(&plugin, "main.js", "new");

        let target = "plugins/acme/tool";
        let clone = checkout(root, &format!("file://{}", seed.display()), target).unwrap();
        let files = vec!["main.js".to_owned()];
        commit(&clone, &plugin, &files, target, "Update Tool 2.0.0", "acme").unwrap();
        push(&clone, &fork.to_string_lossy(), "plugin/tool").unwrap();

        let tree = git(&fork, &["ls-tree", "-r", "--name-only", "plugin/tool"]);
        assert_eq!(tree.trim(), "README.md\nplugins/acme/tool/main.js");
        let author = git(&fork, &["log", "-1", "--format=%ae %s", "plugin/tool"]);
        assert_eq!(
            author.trim(),
            "acme@users.noreply.github.com Update Tool 2.0.0"
        );
        let again = commit(&clone, &plugin, &files, target, "x", "acme").unwrap_err();
        assert_eq!(again.0, "nothing_changed");
    }

    #[test]
    fn the_pull_request_quotes_the_version_s_changes() {
        let log = "# Changes\n\n## 2.0.0 – 2026-12-25\n- New.\n\n## 1.0.0\n- Old.\n";
        assert_eq!(section(log, "2.0.0"), "- New.");
        assert_eq!(section(log, "3.0.0"), "");
    }
}
