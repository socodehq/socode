//! The plugin store's client (docs/native/plugins/marketplace.md §5): keeps
//! a verified copy of the signed catalog under `<data>/Plugins/catalog/`,
//! and installs from it. What to believe is decided by
//! `socode_plugins::catalog`; this module fetches, stores and installs.
//!
//! Nothing here runs until the app has root keys built in
//! (`PINNED_ROOT_KEYS`): without them [`official`] is `None` and the app
//! never contacts the catalog.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use socode_plugins::catalog::trust::pinned_root_keys;
use socode_plugins::catalog::types::Shelf;
use socode_plugins::catalog::{
    file_identity, killed, select, Compatibility, Featured, FileType, Host, Index, KillList,
    PluginEntry, PublicKey, Release, TrustState,
};
use socode_plugins::discovery::{Location, Verify};
use socode_plugins::identity::{self, Origin};
use socode_plugins::install::{self, Staged};
use socode_plugins::lockfile::{write_atomic, Source as InstalledFrom};
use socode_plugins::manifest::current_target;
use socode_plugins::{consent, hash, package, Error, Manifest, Result, Tier};

use crate::plugins::{self, host_version, plugins_root, Plugin};
use crate::store::Store;

const OFFICIAL_URL: &str = "https://plugins.socode.dev/v1/";
/// Development builds only: another catalog and its root keys (base64,
/// comma-separated), for trying a catalog built on this Mac.
const URL_ENV: &str = "SOCODE_PLUGIN_CATALOG_URL";
const ROOT_KEYS_ENV: &str = "SOCODE_PLUGIN_CATALOG_ROOT_KEYS";

const KILL_LIST_SECONDS: i64 = 60 * 60;
const INDEX_SECONDS: i64 = 6 * 60 * 60;
/// How often the app looks whether something is due.
pub const TICK: Duration = Duration::from_secs(15 * 60);

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;
/// Roots a client may be behind; one a year is expected.
const MAX_ROOT_STEPS: usize = 64;

/// A catalog and the keys that vouch for it.
#[derive(Debug, Clone)]
pub struct Source {
    /// Ends in `/`.
    pub url: String,
    pub root_keys: Vec<PublicKey>,
}

/// The catalog this build uses; `None` until it has root keys.
pub fn official() -> Option<Source> {
    #[cfg(debug_assertions)]
    if let (Ok(url), Ok(keys)) = (std::env::var(URL_ENV), std::env::var(ROOT_KEYS_ENV)) {
        let root_keys = keys
            .split(',')
            .map(|key| PublicKey::from_base64(key.trim()))
            .collect::<Result<Vec<_>>>();
        return match root_keys {
            Ok(root_keys) => Some(Source {
                url: format!("{}/", url.trim_end_matches('/')),
                root_keys,
            }),
            Err(error) => {
                eprintln!("plugins: {ROOT_KEYS_ENV}: {error}");
                None
            }
        };
    }
    #[cfg(not(debug_assertions))]
    let _ = (URL_ENV, ROOT_KEYS_ENV);
    let root_keys = pinned_root_keys().ok()?;
    (!root_keys.is_empty()).then(|| Source {
        url: OFFICIAL_URL.to_owned(),
        root_keys,
    })
}

fn catalog_dir(data_dir: &Path) -> PathBuf {
    plugins_root(data_dir).join("catalog")
}

/// The kill list as last fetched, also when that was long ago: a stopped
/// plugin stays stopped offline.
pub fn cached_kills(data_dir: &Path) -> KillList {
    let path = catalog_dir(data_dir).join("killlist.json");
    let Ok(payload) = std::fs::read(&path) else {
        return KillList::default();
    };
    match KillList::parse(&payload) {
        Ok(list) => list.value,
        Err(error) => {
            eprintln!("plugins: {}: {error}", path.display());
            KillList::default()
        }
    }
}

/// Turns every installed plugin the kill list names into one that failed to
/// load, so it is in no registry. Development folders are the user's own.
pub(crate) fn stop_killed(plugins: &mut [Plugin], kills: &KillList) {
    for plugin in plugins {
        let found = &mut plugin.discovered;
        if !matches!(found.location, Location::Installed { .. }) {
            continue;
        }
        let Ok(loaded) = &found.loaded else {
            continue;
        };
        if let Some(reason) = killed(kills, &found.key, &loaded.content_hash) {
            found.loaded = Err(stopped(&loaded.manifest.name, reason));
        }
    }
}

fn stopped(name: &str, reason: &str) -> Error {
    Error::new(
        "plugin_killed",
        format!("SOCode stopped {name} from running: {reason}"),
    )
}

/// What the client remembers between runs.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    /// The catalog this is about. Another URL or other pinned keys start
    /// over: an app update that pins new keys must not keep the old chain.
    url: String,
    pinned: Vec<String>,
    trust: TrustState,
    /// Unix seconds of the last good fetch, by file name.
    #[serde(default)]
    checked: BTreeMap<String, i64>,
}

pub struct Catalog {
    source: Source,
    data_dir: PathBuf,
    dir: PathBuf,
}

/// A release from the catalog, checked and staged, not yet installed.
pub struct Prepared {
    pub staged: Staged,
    pub release: Release,
}

/// What installing did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub key: String,
    pub version: String,
    /// It may run; otherwise it waits for the user's review.
    pub approved: bool,
    /// What an update asks for beyond the version the user approved.
    pub access_change: Vec<String>,
}

impl Catalog {
    pub fn new(source: Source, data_dir: &Path) -> Self {
        Self {
            source,
            data_dir: data_dir.to_owned(),
            dir: catalog_dir(data_dir),
        }
    }

    /// The plugins on offer, as last fetched.
    pub fn index(&self) -> Option<Index> {
        let payload = std::fs::read(self.dir.join("index.json")).ok()?;
        Index::parse(&payload).ok().map(|index| index.value)
    }

    pub fn featured(&self) -> Option<Featured> {
        let payload = std::fs::read(self.dir.join("featured.json")).ok()?;
        Featured::parse(&payload).ok().map(|list| list.value)
    }

    /// Fetches what is due (the kill list hourly, the rest every 6 hours),
    /// or everything with `force`. Returns whether anything was fetched.
    /// The kill list comes first: a broken index must not hold it back.
    pub fn refresh(&self, now: i64, force: bool) -> Result<bool> {
        let _lock = self.lock()?;
        let mut state = self.state();
        let due = |state: &Option<State>, name: &str, seconds: i64| {
            let checked = state.as_ref().and_then(|s| s.checked.get(name)).copied();
            // A clock that went back must not stop checks.
            force
                || !self.dir.join(name).exists()
                || checked.is_none_or(|at| at > now || now - at >= seconds)
        };
        let kills = due(&state, "killlist.json", KILL_LIST_SECONDS);
        let index = due(&state, "index.json", INDEX_SECONDS);
        if !kills && !index {
            return Ok(false);
        }
        let mut state = self.current_root(state.take())?;
        if kills {
            self.update(&mut state, "killlist.json", FileType::KillList, now)?;
        }
        if index {
            self.update(&mut state, "featured.json", FileType::Featured, now)?;
            self.update(&mut state, "index.json", FileType::Index, now)?;
        }
        Ok(true)
    }

    /// One plugin's entry and the kill list, both fetched now.
    pub fn entry(&self, key: &str, now: i64) -> Result<(PluginEntry, KillList)> {
        // The key becomes part of a URL and a path.
        if identity::split_key(key).is_none() {
            return Err(Error::invalid(format!("\"{key}\" is not a plugin key")));
        }
        let _lock = self.lock()?;
        let mut state = self.current_root(self.state())?;
        self.update(&mut state, "killlist.json", FileType::KillList, now)?;
        let bytes = self
            .get(&format!("plugins/{key}.json"))?
            .ok_or_else(|| Error::new("not_found", format!("the store has no plugin {key}")))?;
        let id = file_identity(FileType::Plugin, Some(key));
        let payload = state.trust.open(&id, &bytes, FileType::Plugin, now)?;
        let entry = PluginEntry::parse(&payload, key)?.value;
        if entry.shelf == Shelf::Private {
            return Err(Error::invalid(format!(
                "{key} is marked private in a public catalog"
            )));
        }
        self.save(&state)?;
        Ok((entry, cached_kills(&self.data_dir)))
    }

    /// Downloads and checks a release: `version`, or the newest this SOCode
    /// can run. Slow (network); needs no database.
    pub fn prepare(&self, key: &str, version: Option<&str>, now: i64) -> Result<Prepared> {
        let (entry, kills) = self.entry(key, now)?;
        let release = pick(&entry, &kills, version)?.clone();
        let name = format!("packages/{key}/{}.tar.zst", release.content_hash);
        let package = fetch(
            &format!("{}{name}", self.source.url),
            package::MAX_PACKAGE_BYTES,
            Redirects::Refuse,
        )?
        .ok_or_else(|| Error::new("catalog_unavailable", format!("{name} is missing")))?;

        let downloads = self.dir.join("downloads");
        std::fs::create_dir_all(&downloads).map_err(|e| Error::io(downloads.display(), e))?;
        let folder =
            tempfile::tempdir_in(&downloads).map_err(|e| Error::io(downloads.display(), e))?;
        let tree = folder.path().join("plugin");
        package::unpack(&package, &tree)?;
        let manifest = Manifest::read(&tree)?;
        manifest.validate()?;
        // Before its artifact's URL is believed.
        release.check_matches(&manifest, &hash::plugin_hash(&tree, &manifest)?)?;
        if let Some((path, artifact)) = manifest.artifact_for(current_target()) {
            let limit = artifact.size.min(MAX_ARTIFACT_BYTES);
            // Release assets redirect to a storage host; their SHA-256 is
            // checked when the tree is staged.
            let bytes = fetch(&artifact.url, limit, Redirects::Follow)?.ok_or_else(|| {
                Error::new("artifact_missing", format!("{} is gone", artifact.url))
            })?;
            let file = tree.join(path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
            }
            std::fs::write(&file, bytes).map_err(|e| Error::io(file.display(), e))?;
        }

        let publisher = identity::split_key(key).map_or("", |(publisher, _)| publisher);
        let staged = install::stage(
            &plugins_root(&self.data_dir),
            &tree,
            &Origin::Catalog {
                publisher: publisher.to_owned(),
                official: entry.shelf == Shelf::Official,
            },
            InstalledFrom::Catalog {
                catalog: self.source.url.clone(),
                serial: entry.serial,
                publisher: publisher.to_owned(),
            },
            &host_version(),
        )?;
        if staged.key != key {
            return Err(Error::new(
                "catalog_mismatch",
                format!("the package of {key} holds {}", staged.key),
            ));
        }
        release.check_matches(&staged.manifest, &staged.content_hash)?;
        Ok(Prepared { staged, release })
    }

    /// Held while the state changes: the app and the `plugin` command may
    /// both refresh, and one must not forget the serials the other saw.
    fn lock(&self) -> Result<std::fs::File> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::io(self.dir.display(), e))?;
        let path = self.dir.join(".lock");
        let file = std::fs::File::create(&path).map_err(|e| Error::io(path.display(), e))?;
        file.lock().map_err(|e| Error::io(path.display(), e))?;
        Ok(file)
    }

    fn pinned(&self) -> Vec<String> {
        self.source.root_keys.iter().map(|k| k.key_id()).collect()
    }

    fn state(&self) -> Option<State> {
        let bytes = std::fs::read(self.dir.join("state.json")).ok()?;
        let state: State = serde_json::from_slice(&bytes).ok()?;
        (state.url == self.source.url && state.pinned == self.pinned()).then_some(state)
    }

    fn save(&self, state: &State) -> Result<()> {
        let bytes = serde_json::to_vec(state).map_err(|e| Error::new("io", e.to_string()))?;
        write_atomic(&self.dir.join("state.json"), &bytes)
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let url = format!("{}{name}", self.source.url);
        fetch(&url, MAX_FILE_BYTES, Redirects::Refuse)
    }

    /// `state` with the newest root, following the chain one root at a time.
    fn current_root(&self, state: Option<State>) -> Result<State> {
        let mut state = match state {
            Some(state) => state,
            None => State {
                url: self.source.url.clone(),
                pinned: self.pinned(),
                trust: self.bootstrap()?,
                checked: BTreeMap::new(),
            },
        };
        for _ in 0..MAX_ROOT_STEPS {
            let next = state.trust.root.serial + 1;
            let Some(bytes) = self.get(&format!("roots/{next}.json"))? else {
                break;
            };
            state.trust.update_root(&bytes)?;
        }
        self.save(&state)?;
        Ok(state)
    }

    /// The first trusted root: the current one when the built-in keys
    /// signed it, else the first of the chain, which they did.
    fn bootstrap(&self) -> Result<TrustState> {
        let missing = || Error::new("catalog_unavailable", "the catalog has no root.json");
        let current = self.get("root.json")?.ok_or_else(missing)?;
        TrustState::bootstrap(&current, &self.source.root_keys).or_else(|error| {
            match self.get("roots/1.json")? {
                Some(first) => TrustState::bootstrap(&first, &self.source.root_keys),
                None => Err(error),
            }
        })
    }

    /// Fetches, verifies and keeps one of the catalog's lists.
    fn update(&self, state: &mut State, name: &str, kind: FileType, now: i64) -> Result<()> {
        let bytes = self
            .get(name)?
            .ok_or_else(|| Error::new("catalog_unavailable", format!("{name} is missing")))?;
        let identity = file_identity(kind, None);
        let payload = state.trust.open(&identity, &bytes, kind, now)?;
        // One that cannot be read must not replace one that can.
        match kind {
            FileType::KillList => drop(KillList::parse(&payload)?),
            FileType::Featured => drop(Featured::parse(&payload)?),
            _ => drop(Index::parse(&payload)?),
        }
        write_atomic(&self.dir.join(name), &payload)?;
        state.checked.insert(name.to_owned(), now);
        self.save(state)
    }
}

/// The release to install, or why there is none.
fn pick<'a>(
    entry: &'a PluginEntry,
    kills: &'a KillList,
    version: Option<&str>,
) -> Result<&'a Release> {
    let name = &entry.name;
    let host = Host::current();
    let refuse = |code: &'static str, message: String| Err(Error::new(code, message));
    let Some(version) = version else {
        return match select(entry, &host, kills) {
            Compatibility::Ok(release) => Ok(release),
            Compatibility::NeedsNewerSocode {
                needed, fallback, ..
            } => {
                let older = fallback.map_or(String::new(), |release| {
                    format!(", or install {}@{}", entry.key, release.version)
                });
                refuse(
                    "engine_unsupported",
                    format!(
                        "{name} needs SOCode {needed} or later (this is {}); update SOCode{older}",
                        host_version()
                    ),
                )
            }
            Compatibility::NotForThisMac => refuse(
                "target_unsupported",
                format!("{name} has no version for this Mac"),
            ),
            Compatibility::NeedsPluginUpdate => refuse(
                "plugin_api_unsupported",
                format!("{name} needs an update from its author to run on this SOCode"),
            ),
            Compatibility::Killed { reason } => Err(stopped(name, reason)),
        };
    };
    let Some(release) = entry.release(version) else {
        return refuse("not_found", format!("{name} has no version {version}"));
    };
    if let Some(reason) = killed(kills, &entry.key, &release.content_hash) {
        return Err(stopped(name, reason));
    }
    if !release.runs_on(&host_version()) {
        return refuse(
            "engine_unsupported",
            format!(
                "{name} {version} needs SOCode {} or later (this is {}); update SOCode",
                release.minimum_socode,
                host_version()
            ),
        );
    }
    if !host.can_run(release) {
        return refuse(
            "target_unsupported",
            format!("{name} {version} cannot run on this Mac"),
        );
    }
    Ok(release)
}

/// Installs a prepared release. `approved` is the fingerprint the user
/// reviewed. Without it a new content-only plugin is turned on, an update
/// that asks for nothing new keeps the approval it had, and anything else is
/// installed waiting for review. A plugin the user turned off stays off.
pub fn finish(store: &Store, prepared: Prepared, approved: Option<&str>) -> Result<Outcome> {
    let staged = prepared.staged;
    let database = |e: String| Error::new("database", e);
    let before = plugins::load(store, Verify::Lockfile)
        .into_iter()
        .find(|p| p.key() == staged.key && p.dev_folder().is_none());
    // The version before, when the user had approved it as it is now.
    let consented = before.as_ref().and_then(|plugin| {
        let same_source = matches!(
            &plugin.discovered.location,
            Location::Installed { source } if source.identity() == staged.source.identity()
        );
        let current = plugins::consent(store, &staged.key);
        (same_source && current.as_deref() == plugin.fingerprint())
            .then(|| plugin.manifest())
            .flatten()
    });
    let change = consented.map(|old| {
        (
            consent::access_growth(old, &staged.manifest).is_empty(),
            consent::access_change(old, &staged.manifest),
        )
    });
    let (quiet, access_change) = change.unwrap_or_default();
    let content_only = staged.manifest.execution == Tier::Data;

    let fingerprint = staged.fingerprint.clone();
    let version = staged.manifest.version.clone();
    let key = staged.commit(approved.unwrap_or(&fingerprint))?.key;
    if approved.is_some() || (content_only && before.is_none()) {
        plugins::approve(store, &key, &fingerprint).map_err(database)?;
    } else if quiet || content_only {
        plugins::keep_consent(store, &key, &fingerprint).map_err(database)?;
    }
    Ok(Outcome {
        approved: approved.is_some() || quiet || content_only,
        key,
        version,
        access_change,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Redirects {
    Follow,
    Refuse,
}

/// GETs `url`, at most `limit` bytes; `None` when it does not exist. HTTPS
/// only; development builds also take this Mac's own HTTP servers.
fn fetch(url: &str, limit: u64, redirects: Redirects) -> Result<Option<Vec<u8>>> {
    let offline = |e: String| Error::new("catalog_unavailable", format!("{url}: {e}"));
    let parsed = url::Url::parse(url).map_err(|e| Error::invalid(format!("{url}: {e}")))?;
    let local = cfg!(debug_assertions)
        && parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
    if parsed.scheme() != "https" && !local {
        return Err(Error::invalid(format!("{url} is not an https address")));
    }
    let agent = ureq::AgentBuilder::new()
        .https_only(!local)
        .redirects(if redirects == Redirects::Follow { 5 } else { 0 })
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent(concat!("SOCode/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = match agent.get(url).call() {
        Ok(response) if response.status() == 200 => response,
        Ok(response) => return Err(offline(format!("status {}", response.status()))),
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(ureq::Error::Status(status, _)) => return Err(offline(format!("status {status}"))),
        Err(error) => return Err(offline(error.to_string())),
    };
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| offline(e.to_string()))?;
    if bytes.len() as u64 > limit {
        return Err(Error::new(
            "too_large",
            format!("{url} is larger than {limit} bytes"),
        ));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
#[path = "plugin_catalog_tests.rs"]
mod tests;
