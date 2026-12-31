//! How much a checkout holds that its repository's default branch does not.
//! Synchronous: run it off the main thread.

use std::path::Path;

use super::checkout_diff::merge_base;
use super::{diff_stats_for, expand_home, git_head_branch, git_pr_base, git_remote_name};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchTotals {
    /// The branch compared with; `None` when it is `HEAD`.
    pub base: Option<String>,
    pub files: i64,
    pub additions: i64,
    pub deletions: i64,
}

/// The working tree at `cwd`, untracked files included, against the merge
/// base of `HEAD` and the default branch. On that branch, or without one,
/// against `HEAD`, as [`super::diff_stats`] counts.
pub fn branch_totals(cwd: &str) -> Result<BranchTotals, String> {
    let root = expand_home(Path::new(cwd));
    let compared = default_base(&root);
    let from = compared
        .as_ref()
        .map_or("HEAD", |(_, commit)| commit.as_str());
    let stats = diff_stats_for(&root, from);
    Ok(BranchTotals {
        base: compared.map(|(name, _)| name),
        files: stats.files,
        additions: stats.additions,
        deletions: stats.deletions,
    })
}

/// The default branch and the commit `HEAD` left it at.
fn default_base(root: &Path) -> Option<(String, String)> {
    // Without a branch name, only the default branch is looked up.
    let (name, compare) = git_pr_base(root, None, git_remote_name(root).as_deref())?;
    if git_head_branch(root).as_deref() == Some(name.as_str()) {
        return None;
    }
    let commit = merge_base(root, &compare).ok()?;
    Some((name, commit))
}

#[cfg(test)]
mod tests {
    use super::super::{add_numstat_map, diff_stats};
    use super::*;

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

    fn empty_repo() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@example.com"]);
        git(dir, &["config", "user.name", "T"]);
        temp
    }

    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", file]);
    }

    fn repo() -> tempfile::TempDir {
        let temp = empty_repo();
        commit(temp.path(), "a.txt", "one\ntwo\n");
        temp
    }

    fn totals(dir: &Path) -> BranchTotals {
        branch_totals(dir.to_str().unwrap()).unwrap()
    }

    fn expected(base: Option<&str>, files: i64, additions: i64, deletions: i64) -> BranchTotals {
        BranchTotals {
            base: base.map(str::to_owned),
            files,
            additions,
            deletions,
        }
    }

    #[test]
    fn the_default_branch_counts_uncommitted_changes() {
        let temp = repo();
        std::fs::write(temp.path().join("a.txt"), "one\n2\nthree\n").unwrap();
        assert_eq!(totals(temp.path()), expected(None, 1, 2, 1));
        let stats = diff_stats(temp.path()).unwrap();
        assert_eq!((stats.files, stats.additions, stats.deletions), (1, 2, 1));
    }

    #[test]
    fn a_branch_counts_commits_edits_and_untracked_files() {
        let temp = repo();
        let dir = temp.path();
        git(dir, &["checkout", "-q", "-b", "feature/sample"]);
        commit(dir, "b.txt", "b\n");
        std::fs::write(dir.join("a.txt"), "one\n2\n").unwrap();
        std::fs::write(dir.join("new.txt"), "x\ny\n").unwrap();
        assert_eq!(totals(dir), expected(Some("main"), 3, 4, 1));
    }

    #[test]
    fn commits_count_with_a_clean_tree() {
        let temp = repo();
        let dir = temp.path();
        git(dir, &["checkout", "-q", "-b", "feature/sample"]);
        commit(dir, "b.txt", "b\n");
        // What the default branch gained since is not the branch's.
        git(dir, &["checkout", "-q", "main"]);
        commit(dir, "main.txt", "m\n");
        git(dir, &["checkout", "-q", "feature/sample"]);
        assert_eq!(totals(dir), expected(Some("main"), 1, 1, 0));
    }

    #[test]
    fn the_remotes_default_branch_goes_before_the_local_one() {
        let temp = repo();
        let dir = temp.path();
        git(dir, &["remote", "add", "origin", "/nowhere/widgets"]);
        git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        commit(dir, "unpushed.txt", "u\n");
        git(dir, &["checkout", "-q", "-b", "feature/sample"]);
        commit(dir, "b.txt", "b\n");
        assert_eq!(totals(dir), expected(Some("main"), 2, 2, 0));
    }

    #[test]
    fn a_repository_without_commits_does_not_fail() {
        let temp = empty_repo();
        std::fs::write(temp.path().join("new.txt"), "x\n").unwrap();
        assert_eq!(totals(temp.path()), expected(None, 1, 1, 0));
    }

    #[test]
    fn numstat_counts_no_lines_for_binaries_and_follows_renames() {
        let mut files = Default::default();
        let text = "3\t1\tsrc/a.rs\0-\t-\tlogo.png\x002\t0\t\0old.rs\0new.rs\0";
        add_numstat_map(text, &mut files);
        let count = |path: &str| (files[path].additions, files[path].deletions);
        assert_eq!(files.len(), 3);
        assert_eq!(count("src/a.rs"), (3, 1));
        assert_eq!(count("logo.png"), (0, 0));
        assert_eq!(count("new.rs"), (2, 0));
    }
}
