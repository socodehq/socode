//! The instruction files agents read for a folder, for display: found by
//! their names alone, never opened, created or changed.
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// The instruction files agents read for `folder`: the user's own first, then
/// from the outermost folder inwards.
pub fn list(folder: &Path, claude_home: Option<&Path>, codex_home: Option<&Path>) -> Vec<PathBuf> {
    let repository = folder
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(folder);
    // Without the filesystem root, which has no parent.
    let mut dirs: Vec<&Path> = folder
        .ancestors()
        .filter(|dir| dir.parent().is_some())
        .collect();
    dirs.reverse();

    let mut found: Vec<PathBuf> = Vec::new();
    found.extend(claude_home.map(|home| home.join("CLAUDE.md")));
    found.extend(codex_home.and_then(agents_file));
    for dir in dirs {
        found.extend(["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"].map(|n| dir.join(n)));
        if dir.starts_with(repository) {
            found.extend(agents_file(dir));
        }
    }
    let mut seen = HashSet::new();
    found.retain(|path| path.is_file() && path.canonicalize().is_ok_and(|real| seen.insert(real)));
    found
}

fn agents_file(dir: &Path) -> Option<PathBuf> {
    ["AGENTS.override.md", "AGENTS.md"]
        .map(|name| dir.join(name))
        .into_iter()
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, fs, time::SystemTime};

    fn add(path: PathBuf) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "Made-up instructions.\n").unwrap();
        path
    }

    #[test]
    fn user_files_come_first_then_folders_from_the_outermost_inwards() {
        let temp = tempfile::tempdir().unwrap();
        let (claude, codex) = (temp.path().join("claude"), temp.path().join("codex"));
        let repo = temp.path().join("work/widgets");
        let folder = repo.join("parts");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&folder).unwrap();
        let expected = [
            add(claude.join("CLAUDE.md")),
            add(codex.join("AGENTS.md")),
            add(repo.join("CLAUDE.md")),
            add(repo.join(".claude/CLAUDE.md")),
            add(repo.join("CLAUDE.local.md")),
            add(repo.join("AGENTS.md")),
            add(folder.join("CLAUDE.md")),
            add(folder.join("AGENTS.md")),
        ];
        assert_eq!(list(&folder, Some(&claude), Some(&codex)), expected);
        assert_eq!(list(&folder, None, None), expected[2..]);
    }

    #[test]
    fn folders_above_the_repository_give_only_claude_files() {
        let temp = tempfile::tempdir().unwrap();
        let outer = temp.path().join("work");
        let repo = outer.join("widgets");
        let above = add(outer.join("CLAUDE.md"));
        add(outer.join("AGENTS.md"));
        let own = add(repo.join("AGENTS.md"));
        // Without a repository only the folder itself counts.
        assert_eq!(list(&repo, None, None), [above.clone(), own.clone()]);
        // A worktree's `.git` is a file.
        fs::write(repo.join(".git"), "gitdir: /work/none\n").unwrap();
        assert_eq!(list(&repo, None, None), [above, own]);
    }

    #[test]
    fn an_override_hides_the_agents_file_beside_it() {
        let temp = tempfile::tempdir().unwrap();
        let codex = temp.path().join("codex");
        let folder = temp.path().join("widgets");
        add(codex.join("AGENTS.md"));
        let user = add(codex.join("AGENTS.override.md"));
        add(folder.join("AGENTS.md"));
        let own = add(folder.join("AGENTS.override.md"));
        assert_eq!(list(&folder, None, Some(&codex)), [user, own]);
    }

    #[test]
    fn folders_missing_and_relative_paths_are_not_listed() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("CLAUDE.md")).unwrap();
        assert!(list(temp.path(), None, None).is_empty());
        assert!(list(&temp.path().join("none"), None, None).is_empty());
        assert!(list(Path::new("no-such-folder/here"), None, None).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_reached_twice_is_listed_once() {
        let temp = tempfile::tempdir().unwrap();
        add(temp.path().join("AGENTS.md"));
        let link = temp.path().join("CLAUDE.md");
        std::os::unix::fs::symlink("AGENTS.md", &link).unwrap();
        assert_eq!(list(temp.path(), None, None), [link]);
    }

    #[test]
    fn listing_changes_nothing() {
        fn tree(dir: &Path, out: &mut BTreeMap<PathBuf, SystemTime>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    tree(&path, out);
                }
                let changed = fs::metadata(&path).unwrap().modified().unwrap();
                out.insert(path, changed);
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let folder = temp.path().join("widgets");
        fs::create_dir_all(&home).unwrap();
        add(folder.join("CLAUDE.md"));
        let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
        tree(temp.path(), &mut before);
        assert_eq!(list(&folder, Some(&home), Some(&home)).len(), 1);
        tree(temp.path(), &mut after);
        assert_eq!(before, after);
    }
}
