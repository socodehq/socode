//! Plugins the user turned off in one project
//! (docs/native/plugins/packaging.md §5). A plugin that is off in a project
//! adds nothing there: its editors, commands, buttons, panels, agent tools,
//! skills and hooks stay away from the project's files and sessions, and it
//! is not told what happens in it. It keeps running for the other projects,
//! and its themes, which belong to the whole app, stay.
//!
//! A project is its main checkout: worktrees and folders inside a repository
//! follow the repository. What is off is published here when plugins load,
//! so whoever is about to use a plugin asks [`off_at`] with the folder or
//! file it is about.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use serde_json::Value;

use crate::plugins::{required_off, Plugin};
use crate::store::Store;

/// `plugins.projectDisabled.<project>`: a JSON list of plugin keys.
const PREFIX: &str = "plugins.projectDisabled.";
/// Paths whose answer is remembered; past this the memory starts over.
const MAX_KNOWN: usize = 4096;

/// Plugin keys by project folder.
pub type ByProject = BTreeMap<String, BTreeSet<String>>;

/// The project `path` belongs to, as it is stored; `None` when no project is
/// open (chats outside projects run in `~`).
pub fn project_of(path: &str) -> Option<String> {
    if path.is_empty() || path == "~" {
        return None;
    }
    let root = crate::github_auth::canonical_project_root(Path::new(path));
    Some(root.to_string_lossy().into_owned())
}

/// What the user turned off, by project.
pub fn stored(store: &Store) -> ByProject {
    store
        .settings_by_prefix(PREFIX)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, text)| {
            let keys: BTreeSet<String> = serde_json::from_str(&text).ok()?;
            (!keys.is_empty()).then(|| (name[PREFIX.len()..].to_owned(), keys))
        })
        .collect()
}

fn write(store: &Store, project: &str, keys: &BTreeSet<String>) -> Result<(), String> {
    let name = format!("{PREFIX}{project}");
    if keys.is_empty() {
        return store.delete_setting(&name);
    }
    let text = serde_json::to_string(keys).map_err(|e| e.to_string())?;
    store.save_setting(&name, &text)
}

/// Turns `key` off or on again in the project `path` belongs to.
pub fn set_off(store: &Store, key: &str, path: &str, off: bool) -> Result<(), String> {
    let project = project_of(path).ok_or("no project is open")?;
    let all = stored(store);
    // Turned on again where it was turned off: a folder without a
    // repository may lie inside a project that has the plugin off.
    let project = (!off)
        .then(|| owner(&all, path).cloned())
        .flatten()
        .unwrap_or(project);
    let mut keys = all.get(&project).cloned().unwrap_or_default();
    if off {
        keys.insert(key.to_owned());
    } else {
        keys.remove(key);
    }
    write(store, &project, &keys)
}

/// Forgets `key` in every project, for a plugin that was removed.
pub fn forget(store: &Store, key: &str) -> Result<(), String> {
    for (project, mut keys) in stored(store) {
        if keys.remove(key) {
            write(store, &project, &keys)?;
        }
    }
    Ok(())
}

/// `own` with the plugins that cannot run in a project because one they
/// require is off there.
pub fn with_dependents(own: &ByProject, plugins: &[Plugin]) -> ByProject {
    own.iter()
        .map(|(project, off)| {
            let mut all = off.clone();
            all.extend(required_off(plugins, off));
            (project.clone(), all)
        })
        .collect()
}

/// The entry of `projects` that `path` (a folder or a file, which need not
/// exist yet) falls under.
fn owner<'a>(projects: &'a ByProject, path: &str) -> Option<&'a String> {
    let path = settled(&crate::scm::expand_home(Path::new(path)));
    // The nearest folder that is there says which repository it is.
    let there = path.ancestors().find(|p| p.exists())?;
    let root = crate::github_auth::canonical_project_root(there);
    if let Some((project, _)) = projects.get_key_value(root.to_string_lossy().as_ref()) {
        return Some(project);
    }
    // A repository is a project of its own, whatever folder it lies in.
    if root.join(".git").exists() {
        return None;
    }
    path.ancestors()
        .find_map(|p| projects.get_key_value(p.to_string_lossy().as_ref()))
        .map(|(project, _)| project)
}

/// `path` with the part of it that exists spelled as the disk does.
fn settled(path: &Path) -> PathBuf {
    for there in path.ancestors() {
        if let (Ok(real), Ok(rest)) = (there.canonicalize(), path.strip_prefix(there)) {
            return if rest.as_os_str().is_empty() {
                real
            } else {
                real.join(rest)
            };
        }
    }
    path.to_owned()
}

/// The plugins of `projects` that are off for `path`.
pub fn find(projects: &ByProject, path: &str) -> BTreeSet<String> {
    owner(projects, path)
        .and_then(|project| projects.get(project))
        .cloned()
        .unwrap_or_default()
}

#[derive(Default)]
struct Published {
    projects: ByProject,
    /// Answers already found, by path.
    known: HashMap<String, Arc<BTreeSet<String>>>,
}

static PUBLISHED: LazyLock<Mutex<Published>> = LazyLock::new(Default::default);
/// Whether anything is off anywhere: the fast path for everyone.
static ANY: AtomicBool = AtomicBool::new(false);
static NOTHING: LazyLock<Arc<BTreeSet<String>>> = LazyLock::new(Default::default);
/// What the user turned off, without the dependents, for the screens.
static OWN: LazyLock<RwLock<ByProject>> = LazyLock::new(Default::default);

/// Makes `own` (from [`stored`]) what [`off_at`] answers from.
pub fn publish(own: ByProject, plugins: &[Plugin]) {
    let projects = with_dependents(&own, plugins);
    let any = projects.values().any(|keys| !keys.is_empty());
    if let Ok(mut published) = PUBLISHED.lock() {
        *published = Published {
            projects,
            known: HashMap::new(),
        };
    }
    if let Ok(mut current) = OWN.write() {
        *current = own;
    }
    ANY.store(any, Ordering::SeqCst);
}

/// The plugins that add nothing for `path`, a folder or a file. Cheap enough
/// to ask on every frame.
pub fn off_at(path: &str) -> Arc<BTreeSet<String>> {
    if !ANY.load(Ordering::SeqCst) || path.is_empty() || path == "~" {
        return NOTHING.clone();
    }
    let Ok(mut published) = PUBLISHED.lock() else {
        return NOTHING.clone();
    };
    if let Some(known) = published.known.get(path) {
        return known.clone();
    }
    let off = Arc::new(find(&published.projects, path));
    // A path that is not there yet may become part of another repository.
    if Path::new(path).exists() {
        if published.known.len() >= MAX_KNOWN {
            published.known.clear();
        }
        published.known.insert(path.to_owned(), off.clone());
    }
    off
}

/// Whether `key` adds nothing for `path`.
pub fn is_off(key: &str, path: &str) -> bool {
    off_at(path).contains(key)
}

/// The projects the user turned `key` off in.
pub fn projects_without(key: &str) -> Vec<String> {
    OWN.read().map_or_else(
        |_| Vec::new(),
        |own| {
            own.iter()
                .filter(|(_, keys)| keys.contains(key))
                .map(|(project, _)| project.clone())
                .collect()
        },
    )
}

/// Where a hook or an event happens: the folder or file its payload names.
pub fn place(payload: &Value) -> Option<&str> {
    ["project", "cwd", "path"]
        .into_iter()
        .filter_map(|name| payload.get(name)?.as_str())
        .find(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn off(project: &Path, keys: &[&str]) -> ByProject {
        let keys = keys.iter().map(|k| (*k).to_owned()).collect();
        [(project.to_string_lossy().into_owned(), keys)].into()
    }

    fn at(projects: &ByProject, path: &Path) -> bool {
        find(projects, &path.to_string_lossy()).contains("a.tool")
    }

    #[test]
    fn a_worktree_and_new_files_follow_the_main_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let main = root.join("app");
        let tree = root.join("elsewhere/app-fix");
        let gitdir = main.join(".git/worktrees/app-fix");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::create_dir_all(tree.join("src")).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}", gitdir.display())).unwrap();

        let projects = off(&main, &["a.tool"]);
        assert!(at(&projects, &main));
        assert!(at(&projects, &main.join("src/not-there-yet.rs")));
        assert!(at(&projects, &tree.join("src")));
        assert!(at(&projects, &tree.join("src/new.rs")));
        assert!(!at(&projects, &root.join("elsewhere")));
        assert!(!at(&projects, &root.join("app-two")));
    }

    #[test]
    fn a_folder_without_a_repository_covers_what_is_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let nested = root.join("notes/tool");
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        let projects = off(&root.join("notes"), &["a.tool"]);
        assert!(at(&projects, &root.join("notes/today.md")));
        // A repository inside it is a project of its own.
        assert!(!at(&projects, &nested.join("main.rs")));
    }

    #[test]
    fn turning_it_off_and_on_is_stored_per_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("socode.db")).unwrap();
        let project = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.join(".git")).unwrap();
            path.canonicalize().unwrap().to_string_lossy().into_owned()
        };
        let (one, two) = (project("one"), project("two"));
        set_off(&store, "a.tool", &one, true).unwrap();
        set_off(&store, "b.tool", &one, true).unwrap();
        set_off(&store, "a.tool", &two, true).unwrap();
        assert!(set_off(&store, "a.tool", "~", true).is_err());
        assert_eq!(stored(&store).len(), 2);

        set_off(&store, "a.tool", &one, false).unwrap();
        assert!(!find(&stored(&store), &one).contains("a.tool"));
        assert!(find(&stored(&store), &one).contains("b.tool"));
        assert!(find(&stored(&store), &two).contains("a.tool"));

        forget(&store, "a.tool").unwrap();
        assert_eq!(stored(&store).keys().collect::<Vec<_>>(), [&one]);
    }

    #[test]
    fn a_payload_names_its_place() {
        let of = |v: Value| place(&v).map(str::to_owned);
        assert_eq!(
            of(serde_json::json!({"cwd": "/a", "path": "/b"})),
            Some("/a".into())
        );
        assert_eq!(
            of(serde_json::json!({"cwd": "", "path": "/b"})),
            Some("/b".into())
        );
        assert_eq!(of(serde_json::json!({"session": "1"})), None);
    }
}
