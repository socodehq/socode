//! What changed in a checkout, as one list and one unified patch: plugins'
//! `git.diff` (docs/native/plugins/host-api.md §3). Without a base it is
//! the working tree against `HEAD` (staged, unstaged and untracked files);
//! with one, the working tree against the merge base of that base and
//! `HEAD`, so a branch's commits and its uncommitted changes show together.
//! Synchronous: run it off the main thread.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

use serde::Serialize;

use super::{git_cmd, git_output, git_run, git_stdout, path_to_js, text_line_count};

/// The longest patch given, in bytes; longer ones are cut at a line end.
pub const MAX_PATCH_BYTES: usize = 1024 * 1024;
/// Untracked files diffed into the patch at most (each runs a `git`).
const MAX_UNTRACKED_PATCHES: usize = 200;

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct CheckoutDiffFile {
    /// Relative to the repository's top folder, `/`-separated.
    pub path: String,
    /// `added`, `modified`, `deleted`, `renamed`, `copied` or `typeChanged`.
    pub status: String,
    pub added: u64,
    pub removed: u64,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckoutDiff {
    pub files: Vec<CheckoutDiffFile>,
    pub patch: String,
    /// The patch was cut at [`MAX_PATCH_BYTES`] (or left untracked files out).
    pub truncated: bool,
}

/// The changes in the checkout at `cwd`, against `HEAD` or the merge base
/// of `base` and `HEAD`.
pub fn checkout_diff(cwd: &Path, base: Option<&str>) -> Result<CheckoutDiff, String> {
    let root = git_stdout(cwd, &["rev-parse", "--show-toplevel"])
        .ok_or_else(|| format!("{} is not a Git checkout", cwd.display()))?;
    let root = Path::new(&root);
    let head = git_stdout(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]);
    let from = match (base, head) {
        (Some(base), Some(_)) => merge_base(root, base)?,
        (Some(_), None) => return Err("The checkout has no commits yet".into()),
        (None, Some(head)) => head,
        // No commits yet: everything is new.
        (None, None) => git_stdout(root, &["hash-object", "-t", "tree", "/dev/null"])
            .ok_or("Could not read the checkout's changes")?,
    };
    let diff = |kind: &str| {
        git_run(
            root,
            &["diff", "-z", "-M", "--no-ext-diff", kind, &from, "--"],
        )
        .ok_or_else(|| "Could not read the checkout's changes".to_owned())
    };
    let counts = parse_numstat(&diff("--numstat")?);
    let statuses = parse_name_status(&diff("--name-status")?);
    let mut files: BTreeMap<String, CheckoutDiffFile> = BTreeMap::new();
    for (path, status) in statuses {
        let file = CheckoutDiffFile {
            path: path.clone(),
            status: status.to_owned(),
            added: 0,
            removed: 0,
        };
        files.insert(path, file);
    }
    for (path, added, removed) in counts {
        let file = files
            .entry(path.clone())
            .or_insert_with(|| CheckoutDiffFile {
                path,
                status: "modified".into(),
                added: 0,
                removed: 0,
            });
        file.added = added;
        file.removed = removed;
    }
    let untracked = untracked(root);
    for path in &untracked {
        files
            .entry(path.clone())
            .or_insert_with(|| CheckoutDiffFile {
                path: path.clone(),
                status: "added".into(),
                added: u64::try_from(text_line_count(&root.join(path))).unwrap_or(0),
                removed: 0,
            });
    }

    let mut patch = bounded_patch(root, &from)?;
    let mut truncated = patch.len() > MAX_PATCH_BYTES;
    for (index, path) in untracked.iter().enumerate() {
        if truncated || patch.len() > MAX_PATCH_BYTES {
            truncated = true;
            break;
        }
        if index == MAX_UNTRACKED_PATCHES {
            truncated = true;
            break;
        }
        let args = [
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--",
            "/dev/null",
            path.as_str(),
        ];
        if let Some(bytes) = git_output(root, &args) {
            patch.extend_from_slice(&bytes);
        }
    }
    let (patch, cut) = cut_patch(&patch, MAX_PATCH_BYTES);
    Ok(CheckoutDiff {
        files: files.into_values().collect(),
        patch,
        truncated: truncated || cut,
    })
}

/// The commit `base` and `HEAD` last share.
pub(super) fn merge_base(root: &Path, base: &str) -> Result<String, String> {
    if base.is_empty() || base.starts_with('-') || base.contains(['\0', '\n']) {
        return Err(format!("\"{base}\" is not a branch or commit"));
    }
    let commit = format!("{base}^{{commit}}");
    git_stdout(root, &["rev-parse", "--verify", "--quiet", &commit])
        .ok_or_else(|| format!("\"{base}\" is not a branch or commit here"))?;
    git_stdout(root, &["merge-base", &commit, "HEAD"])
        .ok_or_else(|| format!("{base} and HEAD share no history"))
}

/// Untracked, not ignored files (nested repositories left out).
fn untracked(root: &Path) -> Vec<String> {
    let Some(out) = git_run(
        root,
        &["ls-files", "-o", "--exclude-standard", "-z", "--", "."],
    ) else {
        return Vec::new();
    };
    out.split('\0')
        .filter(|path| !path.is_empty() && !path.ends_with('/'))
        .map(|path| path_to_js(Path::new(path)))
        .collect()
}

/// `git diff <from>` read up to just past [`MAX_PATCH_BYTES`]; a longer one
/// is stopped there rather than read whole.
fn bounded_patch(root: &Path, from: &str) -> Result<Vec<u8>, String> {
    let mut command = git_cmd();
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(root)
        .args(["diff", "-M", "--no-color", "--no-ext-diff", from, "--"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::process::spawn(&mut command).map_err(|error| error.to_string())?;
    let mut patch = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let _ = stdout
            .take(MAX_PATCH_BYTES as u64 + 1)
            .read_to_end(&mut patch);
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(patch)
}

/// `patch` as text, cut to at most `max` bytes at the end of a line.
/// Returns whether it was cut.
pub fn cut_patch(patch: &[u8], max: usize) -> (String, bool) {
    if patch.len() <= max {
        return (String::from_utf8_lossy(patch).into_owned(), false);
    }
    let head = &patch[..max];
    let end = head
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    (String::from_utf8_lossy(&patch[..end]).into_owned(), true)
}

/// `git diff -z --numstat`: `(path, added, removed)`; a binary file counts
/// 0. A rename is `added <TAB> removed <TAB> <NUL> old <NUL> new <NUL>` and
/// is named by its new path.
pub fn parse_numstat(text: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    let mut fields = text.split('\0');
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            let _old = fields.next();
            match fields.next() {
                Some(new) if !new.is_empty() => new,
                _ => continue,
            }
        } else {
            path
        };
        out.push((
            path_to_js(Path::new(path)),
            added.trim().parse().unwrap_or(0),
            removed.trim().parse().unwrap_or(0),
        ));
    }
    out
}

/// `git diff -z --name-status`: `(path, status)`. Renames and copies
/// (`R100 <NUL> old <NUL> new`) are named by their new path.
pub fn parse_name_status(text: &str) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let mut fields = text.split('\0');
    while let Some(code) = fields.next() {
        let Some(letter) = code.bytes().next() else {
            continue;
        };
        let two_paths = matches!(letter, b'R' | b'C');
        let path = if two_paths {
            let _old = fields.next();
            fields.next()
        } else {
            fields.next()
        };
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            break;
        };
        let status = match letter {
            b'A' => "added",
            b'D' => "deleted",
            b'R' => "renamed",
            b'C' => "copied",
            b'T' => "typeChanged",
            _ => "modified",
        };
        out.push((path_to_js(Path::new(path)), status));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numstat_reads_counts_binaries_and_renames() {
        let text = "3\t1\tsrc/a.rs\0-\t-\tlogo.png\x002\t0\t\0old.rs\0new.rs\0";
        assert_eq!(
            parse_numstat(text),
            [
                ("src/a.rs".to_owned(), 3, 1),
                ("logo.png".to_owned(), 0, 0),
                ("new.rs".to_owned(), 2, 0),
            ]
        );
        assert!(parse_numstat("").is_empty());
    }

    #[test]
    fn name_status_names_renames_by_their_new_path() {
        let text = "M\0src/a.rs\0A\0b.txt\0D\0gone.md\0R087\0old.rs\0new.rs\0C100\0x\0y\0T\0link\0";
        assert_eq!(
            parse_name_status(text),
            [
                ("src/a.rs".to_owned(), "modified"),
                ("b.txt".to_owned(), "added"),
                ("gone.md".to_owned(), "deleted"),
                ("new.rs".to_owned(), "renamed"),
                ("y".to_owned(), "copied"),
                ("link".to_owned(), "typeChanged"),
            ]
        );
    }

    #[test]
    fn patches_are_cut_at_a_line_end() {
        assert_eq!(cut_patch(b"a\nb\n", 10), ("a\nb\n".to_owned(), false));
        assert_eq!(
            cut_patch(b"one\ntwo\nthree\n", 10),
            ("one\ntwo\n".to_owned(), true)
        );
        assert_eq!(cut_patch(b"no-newline-here", 4), (String::new(), true));
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn repo() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@example.com"]);
        git(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "first"]);
        temp
    }

    #[test]
    fn a_checkout_diff_has_staged_unstaged_and_untracked_files() {
        let temp = repo();
        let dir = temp.path();
        std::fs::write(dir.join("a.txt"), "one\n2\nthree\n").unwrap();
        std::fs::write(dir.join("staged.txt"), "s\n").unwrap();
        git(dir, &["add", "staged.txt"]);
        std::fs::write(dir.join("new.txt"), "x\ny\n").unwrap();
        let diff = checkout_diff(dir, None).unwrap();
        let summary: Vec<_> = (diff.files.iter())
            .map(|f| (f.path.as_str(), f.status.as_str(), f.added, f.removed))
            .collect();
        assert_eq!(
            summary,
            [
                ("a.txt", "modified", 2, 1),
                ("new.txt", "added", 2, 0),
                ("staged.txt", "added", 1, 0),
            ]
        );
        assert!(diff.patch.contains("+++ b/new.txt"), "{}", diff.patch);
        assert!(diff.patch.contains("+three"));
        assert!(!diff.truncated);
    }

    #[test]
    fn against_a_base_the_branch_commits_show_too() {
        let temp = repo();
        let dir = temp.path();
        git(dir, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "b"]);
        assert!(checkout_diff(dir, None).unwrap().files.is_empty());
        let diff = checkout_diff(dir, Some("main")).unwrap();
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "b.txt");
        assert!(checkout_diff(dir, Some("--output=x")).is_err());
        assert!(checkout_diff(dir, Some("no-such-branch")).is_err());
    }
}
