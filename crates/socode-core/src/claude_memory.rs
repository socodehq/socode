//! Where Claude Code keeps a project's auto memory: found by listing
//! folders, never by reading the notes, and never created or changed.
use crate::store::kept_under;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub dir: PathBuf,
    /// `MEMORY.md`, when it exists.
    pub index: Option<PathBuf>,
    /// The other `*.md` files, sorted by name.
    pub notes: Vec<PathBuf>,
}

/// The memory folder under `home`, Claude Code's config folder, of the first
/// of `roots` that has one with a note in it. All worktrees of a repository
/// share the main checkout's, so its root goes first. `None` too when the
/// user's settings move the folder.
pub fn find(home: &Path, roots: &[&str]) -> Option<Memory> {
    if moved(home) {
        return None;
    }
    roots
        .iter()
        .flat_map(|root| kept_under(root))
        .find_map(|name| list(home.join("projects").join(name).join("memory")))
}

fn moved(home: &Path) -> bool {
    std::fs::read(home.join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_slice::<Value>(&text).ok())
        .is_some_and(|settings| settings["autoMemoryDirectory"].is_string())
}

fn list(dir: PathBuf) -> Option<Memory> {
    let mut notes: Vec<PathBuf> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        // The entry's own type: a symlink is no file here.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect();
    if notes.is_empty() {
        return None;
    }
    notes.sort();
    let index = notes
        .iter()
        .position(|path| path.file_name().is_some_and(|name| name == "MEMORY.md"))
        .map(|at| notes.remove(at));
    Some(Memory { dir, index, notes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, fs, time::SystemTime};

    const MAIN: &str = "/work/widgets";
    const WORKTREE: &str = "/work/trees/sample";

    fn add(home: &Path, project: &str, files: &[&str]) -> PathBuf {
        let dir = home.join("projects").join(project).join("memory");
        fs::create_dir_all(&dir).unwrap();
        for file in files {
            fs::write(dir.join(file), "A made-up note.\n").unwrap();
        }
        dir
    }

    #[test]
    fn a_checkout_has_its_index_and_sorted_notes() {
        let home = tempfile::tempdir().unwrap();
        let files = ["style.md", "MEMORY.md", "build.md", "other.txt"];
        let dir = add(home.path(), "-work-widgets", &files);
        fs::create_dir(dir.join("folder.md")).unwrap();
        assert_eq!(
            find(home.path(), &[MAIN]),
            Some(Memory {
                index: Some(dir.join("MEMORY.md")),
                notes: vec![dir.join("build.md"), dir.join("style.md")],
                dir,
            })
        );
    }

    #[test]
    fn a_worktree_uses_the_main_checkouts_folder() {
        let home = tempfile::tempdir().unwrap();
        let own = add(home.path(), "-work-trees-sample", &["MEMORY.md"]);
        let roots = [MAIN, WORKTREE];
        assert_eq!(find(home.path(), &roots).unwrap().dir, own);
        let main = add(home.path(), "-work-widgets", &["MEMORY.md"]);
        assert_eq!(find(home.path(), &roots).unwrap().dir, main);
    }

    #[test]
    fn no_folder_or_an_empty_one_is_no_memory() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(find(home.path(), &[MAIN]), None);
        add(home.path(), "-work-widgets", &[]);
        assert_eq!(find(home.path(), &[MAIN]), None);
    }

    #[test]
    fn notes_without_an_index_are_sorted() {
        let home = tempfile::tempdir().unwrap();
        let dir = add(home.path(), "-work-widgets", &["b.md", "c.md", "a.md"]);
        let memory = find(home.path(), &[MAIN]).unwrap();
        assert_eq!(memory.index, None);
        assert_eq!(memory.notes, ["a.md", "b.md", "c.md"].map(|n| dir.join(n)));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_notes_are_skipped() {
        let home = tempfile::tempdir().unwrap();
        let outside = home.path().join("outside.md");
        fs::write(&outside, "Elsewhere.\n").unwrap();
        let dir = add(home.path(), "-work-widgets", &[]);
        std::os::unix::fs::symlink(&outside, dir.join("link.md")).unwrap();
        assert_eq!(find(home.path(), &[MAIN]), None);
    }

    #[test]
    fn a_moved_folder_is_not_guessed() {
        let home = tempfile::tempdir().unwrap();
        add(home.path(), "-work-widgets", &["MEMORY.md"]);
        let settings = home.path().join("settings.json");
        fs::write(&settings, r#"{"theme":"dark"}"#).unwrap();
        assert!(find(home.path(), &[MAIN]).is_some());
        fs::write(&settings, r#"{"autoMemoryDirectory":"/work/notes"}"#).unwrap();
        assert_eq!(find(home.path(), &[MAIN]), None);
    }

    #[test]
    fn a_custom_home_has_its_own_memory() {
        let temp = tempfile::tempdir().unwrap();
        let custom = temp.path().join("accounts/claude/sample");
        let dir = add(&custom, "-work-widgets", &["MEMORY.md"]);
        assert_eq!(find(&custom, &[MAIN]).unwrap().dir, dir);
        assert_eq!(find(&temp.path().join(".claude"), &[MAIN]), None);
    }

    #[test]
    fn finding_changes_nothing() {
        fn tree(dir: &Path, out: &mut BTreeMap<PathBuf, (Option<Vec<u8>>, SystemTime)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let changed = fs::metadata(&path).unwrap().modified().unwrap();
                let contents = path.is_file().then(|| fs::read(&path).unwrap());
                if path.is_dir() {
                    tree(&path, out);
                }
                out.insert(path, (contents, changed));
            }
        }
        let home = tempfile::tempdir().unwrap();
        add(home.path(), "-work-widgets", &["MEMORY.md", "a.md"]);
        add(home.path(), "-work-empty", &[]);
        fs::write(home.path().join("settings.json"), "{}").unwrap();
        let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
        tree(home.path(), &mut before);
        assert!(find(home.path(), &["/work/none", "/work/empty", MAIN]).is_some());
        tree(home.path(), &mut after);
        assert_eq!(before, after);
    }

    #[test]
    fn paths_are_encoded_as_session_folders_are() {
        let home = tempfile::tempdir().unwrap();
        let root = "/work/my_app v1.0/\u{15f}";
        let dir = add(home.path(), "-work-my-app-v1-0--", &["MEMORY.md"]);
        assert_eq!(kept_under(root)[0], "-work-my-app-v1-0--");
        assert_eq!(find(home.path(), &[root]).unwrap().dir, dir);
    }
}
