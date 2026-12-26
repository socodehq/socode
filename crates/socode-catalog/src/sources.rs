//! The plugin folders of a store repository (marketplace.md §4.2).

use std::path::{Path, PathBuf};

use socode_plugins::catalog::types::Shelf;
use socode_plugins::identity::{self, Origin};
use socode_plugins::store::{self, STORE_FILE, Store};
use socode_plugins::version::Version;
use socode_plugins::{Error, MANIFEST_FILE, Manifest, Result, install};

/// Official plugins are `socode.<id>`, whichever organization hosts them.
const OFFICIAL_PUBLISHER: &str = "socode";

/// Logins that cannot publish: `socode.dev/plugins/authors/<login>` is where
/// the author pages live.
const TAKEN_LOGINS: &[&str] = &["authors"];

/// Files that ship whatever `files` in `store.json` says.
const ALWAYS: &[&str] = &[
    MANIFEST_FILE,
    store::README_FILE,
    store::CHANGELOG_FILE,
    "LICENSE",
    "LICENSE.md",
    "LICENSE.txt",
    "NOTICE",
];

/// One plugin folder.
#[derive(Debug)]
pub struct Source {
    pub folder: PathBuf,
    /// The GitHub login that owns it; `socode` for official plugins.
    pub login: String,
    pub shelf: Shelf,
    pub key: String,
    pub manifest: Manifest,
    pub store: Store,
}

/// Every plugin under `plugins`, by key.
pub fn find(plugins: &Path, shelf: Shelf) -> Result<Vec<Source>> {
    let mut sources = Vec::new();
    for (name, folder) in folders(plugins)? {
        if shelf == Shelf::Community {
            if !store::is_github_login(&name) {
                return Err(Error::invalid(format!(
                    "plugins/{name} is not a GitHub login"
                )));
            }
            if TAKEN_LOGINS.contains(&name.to_ascii_lowercase().as_str()) {
                return Err(Error::new(
                    "publisher_reserved",
                    format!("plugins/{name}: this name is an address of the store"),
                ));
            }
            for (id, folder) in folders(&folder)? {
                sources.push(Source::read(&folder, &id, &name, shelf)?);
            }
        } else {
            sources.push(Source::read(&folder, &name, OFFICIAL_PUBLISHER, shelf)?);
        }
    }
    sources.sort_by(|a, b| a.key.cmp(&b.key));
    // `Acme` and `acme` are one login to GitHub and one publisher here.
    if let Some(pair) = sources.windows(2).find(|pair| pair[0].key == pair[1].key) {
        return Err(Error::invalid(format!("{} is there twice", pair[0].key)));
    }
    Ok(sources)
}

fn folders(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io(dir.display(), e))? {
        let entry = entry.map_err(|e| Error::io(dir.display(), e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().is_ok_and(|t| t.is_dir()) && !name.starts_with('.') {
            found.push((name, entry.path()));
        }
    }
    found.sort();
    Ok(found)
}

impl Source {
    pub(crate) fn read(folder: &Path, id: &str, login: &str, shelf: Shelf) -> Result<Self> {
        let within = |e: Error| Error::new(e.code, format!("{}: {}", folder.display(), e.message));
        let manifest = Manifest::read(folder).map_err(within)?;
        if manifest.id != id {
            return Err(within(Error::invalid(format!(
                "the folder is named {id}, the manifest says {}",
                manifest.id
            ))));
        }
        let publisher = identity::publisher_for(&Origin::Catalog {
            publisher: login.to_owned(),
            official: shelf == Shelf::Official,
        })
        .map_err(within)?;
        let store = Store::read(folder)
            .map_err(within)?
            .ok_or_else(|| within(Error::invalid(format!("add a {STORE_FILE}"))))?;
        Ok(Self {
            folder: folder.to_owned(),
            login: login.to_owned(),
            shelf,
            key: identity::plugin_key(&publisher, &manifest.id),
            manifest,
            store,
        })
    }

    /// Everything wrong with it, for one comment on the pull request.
    pub fn lint(&self) -> Vec<String> {
        let lint = match self.shelf {
            Shelf::Community => store::lint_community,
            _ => store::lint,
        };
        let mut problems = lint(&self.folder, &self.manifest);
        if let Err(error) = self.assemble() {
            problems.push(error.message);
        }
        problems
    }

    /// A copy of what ships: the whole folder without `store.json`, or the
    /// listed `files`. Checked as the app checks it at install.
    pub fn assemble(&self) -> Result<tempfile::TempDir> {
        let tree = tempfile::tempdir().map_err(|e| Error::io("temporary folder", e))?;
        if self.store.files.is_empty() {
            copy(&self.folder, tree.path(), true)?;
        } else {
            for name in ALWAYS {
                let from = self.folder.join(name);
                if from.exists() {
                    copy(&from, &tree.path().join(name), false)?;
                }
            }
            for name in &self.store.files {
                let from = self.folder.join(name);
                if !from.exists() {
                    return Err(Error::invalid(format!(
                        "\"{name}\" is in \"files\" but missing (build the plugin first)"
                    )));
                }
                copy(&from, &tree.path().join(name), false)?;
            }
        }
        // The floor is checked by the lint; this tool may be older than a
        // plugin's SOCode without being unable to read it.
        let any = Version {
            major: u64::MAX,
            minor: 0,
            patch: 0,
            pre: None,
        };
        install::inspect(tree.path(), &any)?;
        Ok(tree)
    }

    pub fn text(&self, name: &str) -> Result<String> {
        let path = self.folder.join(name);
        std::fs::read_to_string(&path).map_err(|e| Error::io(path.display(), e))
    }
}

fn copy(from: &Path, to: &Path, root: bool) -> Result<()> {
    let meta = std::fs::symlink_metadata(from).map_err(|e| Error::io(from.display(), e))?;
    if meta.is_file() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
        }
        std::fs::copy(from, to).map_err(|e| Error::io(from.display(), e))?;
        return Ok(());
    }
    if !meta.is_dir() {
        return Err(Error::invalid(format!(
            "{} is a link or special file; plugins cannot contain them",
            from.display()
        )));
    }
    std::fs::create_dir_all(to).map_err(|e| Error::io(to.display(), e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from.display(), e))? {
        let entry = entry.map_err(|e| Error::io(from.display(), e))?;
        let name = entry.file_name();
        if name == ".DS_Store" || (root && (name == ".git" || name == STORE_FILE)) {
            continue;
        }
        copy(&entry.path(), &to.join(&name), false)?;
    }
    Ok(())
}
