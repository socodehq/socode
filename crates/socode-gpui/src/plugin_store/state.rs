//! What the store knows and does (docs/native/plugins/marketplace.md §5.2,
//! §12): the catalog as last fetched, the plugins with updates, downloads in
//! progress, and the actions behind the screen's buttons. Everything slow
//! runs off the main thread; the screen reads this global and never waits.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Global};
use socode_core::plugin_active;
use socode_core::plugin_catalog::{self, Catalog, Prepared, Source, Update};
use socode_core::plugins::socode_plugins::catalog::types::Shelf;
use socode_core::plugins::socode_plugins::catalog::{
    Collection, Index, KillList, PluginEntry, Summary, killed,
};
use socode_core::plugins::socode_plugins::manifest::current_target;
use socode_core::plugins::socode_plugins::version::Version;
use socode_core::plugins::{self, Plugin, host_version};
use socode_core::store::Store as Database;

use crate::plugins::Plugins;
use crate::runtime::locked;

/// A download the user or an automatic update started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    Installing,
    Updating,
}

/// A picture of the catalog on its way to the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Picture {
    Loading,
    Ready(PathBuf),
    /// Asked for again after [`retry_wait`], or on the next fetch of the
    /// catalog.
    Missing,
}

/// A downloaded update that asks for more than the user approved.
pub(crate) struct Review {
    pub key: String,
    pub version: String,
    /// The new access, in the consent screen's words.
    pub lines: Vec<String>,
    prepared: Prepared,
}

/// Something that finished, for the screen to say once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Done {
    pub text: String,
}

#[derive(Default)]
pub(crate) struct Store {
    /// The catalog's plugins, as listed.
    pub index: Vec<Summary>,
    pub collections: Vec<Collection>,
    pub kills: KillList,
    /// Plugin pages read since the app started, by key.
    pub entries: BTreeMap<String, Rc<PluginEntry>>,
    /// Why a plugin's page could not be read.
    pub entry_errors: BTreeMap<String, String>,
    pub(super) loading: BTreeSet<String>,
    pub(super) pictures: HashMap<String, Picture>,
    /// How often each picture that is not here yet has failed.
    pub(super) picture_failures: HashMap<String, u32>,
    pub updates: Vec<Update>,
    pub busy: BTreeMap<String, Busy>,
    /// Why the last install or update of a plugin did not happen.
    pub failures: BTreeMap<String, String>,
    pub review: Option<Review>,
    pub done: Option<Done>,
    /// When the catalog was last fetched, Unix seconds.
    pub checked_at: Option<i64>,
    pub checking: bool,
    /// The last fetch failed; what is shown is from [`Self::checked_at`].
    pub offline: Option<String>,
    /// `plugins.updatePolicy`: on only when the user turned it on.
    pub auto_update: bool,
    /// Plugins with their own choice.
    pub own_auto_update: BTreeMap<String, bool>,
    /// Ratings, and who gives them here.
    pub people: super::account::People,
}
impl Global for Store {}

/// What a plugin's button offers, on this Mac now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Busy(Busy),
    /// SOCode stopped it; why.
    Killed(String),
    /// Installed, with a newer version; whether it asks for more access.
    Update {
        version: String,
        asks: bool,
    },
    Installed,
    /// Not installed, and its newest version needs this SOCode.
    NeedsSocode(String),
    NotForThisMac,
    Available,
}

impl Store {
    pub(crate) fn summary(&self, key: &str) -> Option<&Summary> {
        self.index.iter().find(|s| s.key == key)
    }

    pub(crate) fn update(&self, key: &str) -> Option<&Update> {
        self.updates.iter().find(|u| u.key == key)
    }

    /// Whether `key` updates by itself.
    pub(crate) fn updates_itself(&self, key: &str) -> bool {
        self.own_auto_update
            .get(key)
            .copied()
            .unwrap_or(self.auto_update)
    }

    /// Why the kill list stops `key` as installed, or every version of it.
    pub(crate) fn stopped(&self, key: &str) -> Option<&str> {
        killed(&self.kills, key, "")
    }

    pub(crate) fn standing(&self, key: &str, installed: Option<&Plugin>) -> Standing {
        if let Some(busy) = self.busy.get(key) {
            return Standing::Busy(*busy);
        }
        if let Some(reason) = installed.and_then(stopped_reason) {
            return Standing::Killed(reason);
        }
        if let Some(reason) = self.stopped(key) {
            return Standing::Killed(reason.to_owned());
        }
        if installed.is_some() {
            return match self.update(key) {
                Some(update) => Standing::Update {
                    version: update.release.version.clone(),
                    asks: !update.new_access.is_empty(),
                },
                None => Standing::Installed,
            };
        }
        let Some(summary) = self.summary(key) else {
            return Standing::Available;
        };
        if !for_this_mac(summary) {
            return Standing::NotForThisMac;
        }
        if !runs_here(summary) {
            return Standing::NeedsSocode(summary.minimum_socode.clone());
        }
        Standing::Available
    }
}

/// The kill list's reason, from an installed plugin it stopped.
pub(crate) fn stopped_reason(plugin: &Plugin) -> Option<String> {
    let error = plugin.discovered.loaded.as_ref().err()?;
    if error.code != "plugin_killed" {
        return None;
    }
    let reason = error.message.split_once(": ").map(|(_, reason)| reason);
    Some(reason.unwrap_or(&error.message).to_owned())
}

pub(crate) fn runs_here(summary: &Summary) -> bool {
    Version::parse(&summary.minimum_socode).is_ok_and(|needed| host_version() >= needed)
}

pub(crate) fn for_this_mac(summary: &Summary) -> bool {
    summary.targets.is_empty()
        || summary
            .targets
            .iter()
            .any(|target| target == "any" || target == current_target())
}

/// The folder of the plugin's source at the commit the reviewers read.
pub(crate) fn source_url(entry: &PluginEntry) -> Option<String> {
    let commit = &entry.releases.first()?.commit;
    if commit.len() < 7 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (publisher, id) = entry.key.split_once('.')?;
    Some(match entry.shelf {
        Shelf::Official => {
            format!("https://github.com/socodehq/official-plugins/tree/{commit}/plugins/{id}")
        }
        Shelf::Community => format!(
            "https://github.com/socodehq/community-plugins/tree/{commit}/plugins/{publisher}/{id}"
        ),
        Shelf::Private => return None,
    })
}

/// Where a problem with a plugin is told to its reviewers: the form on its
/// page, which asks nobody to sign in. A plugin the store does not list has
/// no page.
pub(crate) fn report_url(key: &str, version: &str, listed: bool) -> String {
    if !listed {
        return "https://github.com/socodehq/socode/issues/new".to_owned();
    }
    let mut url = url::Url::parse(&super::links::web_url(key)).expect("a key makes an address");
    url.query_pairs_mut().append_pair("report", version);
    url.into()
}

pub(crate) fn installed<'a>(key: &str, cx: &'a App) -> Option<&'a Plugin> {
    cx.try_global::<Plugins>()?
        .list
        .iter()
        .find(|p| p.key() == key)
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn all_installed(cx: &App) -> Vec<Plugin> {
    cx.try_global::<Plugins>()
        .map(|p| p.list.clone())
        .unwrap_or_default()
}

/// The store's catalog; `None` in a build without its keys, and in tests,
/// which stay offline.
pub(super) fn source() -> Option<Source> {
    if cfg!(test) {
        return None;
    }
    plugin_catalog::official()
}

/// Runs `work` with the catalog off the main thread, then `then` on it.
/// False when this build has no catalog.
fn with_catalog<R: Send + 'static>(
    cx: &mut App,
    work: impl FnOnce(&Catalog, &crate::runtime::Database) -> Result<R, String> + Send + 'static,
    then: impl FnOnce(Result<R, String>, &mut App) + 'static,
) -> bool {
    let (Some(source), Some(database)) = (source(), crate::plugins::store(cx)) else {
        return false;
    };
    let task = cx.background_executor().spawn(async move {
        let data_dir = locked(&database)?
            .data_dir()
            .map(|d| d.to_owned())
            .ok_or("the app has no data folder")?;
        work(&Catalog::new(source, &data_dir), &database)
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            then(result, cx);
            cx.refresh_windows();
        });
    })
    .detach();
    true
}

struct Snapshot {
    index: Option<Index>,
    collections: Vec<Collection>,
    kills: KillList,
    checked_at: Option<i64>,
    updates: Option<Vec<Update>>,
    auto_update: bool,
    own_auto_update: BTreeMap<String, bool>,
    login: Option<String>,
    /// Something new was fetched.
    fetched: bool,
    error: Option<String>,
}

/// Starts the store: reads what the last run fetched, then keeps the
/// catalog and the kill list current while the app runs.
pub(crate) fn init(cx: &mut App) {
    cx.set_global(Store::default());
    if source().is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.update(|cx| refresh(false, cx));
            cx.background_executor().timer(plugin_catalog::TICK).await;
        }
    })
    .detach();
}

/// Fetches what is due, or everything with `force` ("Check now").
pub(crate) fn refresh(force: bool, cx: &mut App) {
    if !cx.has_global::<Store>() || cx.global::<Store>().checking {
        return;
    }
    let started = with_catalog(
        cx,
        move |catalog, database| {
            let refreshed = catalog.refresh(now(), force);
            // After the fetch: the list just loaded from disk, not the
            // app's copy, which may still be loading at launch.
            let list = plugins::load(
                &*locked(database)?,
                socode_core::plugins::socode_plugins::discovery::Verify::Lockfile,
            );
            let updates = catalog.updates(&list, now());
            let store = locked(database)?;
            count_active(&store, &list);
            Ok(Snapshot {
                index: catalog.index(),
                collections: catalog
                    .featured()
                    .map(|f| f.collections)
                    .unwrap_or_default(),
                kills: match store.data_dir() {
                    Some(dir) => plugin_catalog::cached_kills(dir),
                    None => KillList::default(),
                },
                checked_at: catalog.checked_at(),
                auto_update: plugins::auto_update(&store),
                login: socode_core::plugin_account::login(&store),
                own_auto_update: list
                    .iter()
                    .filter_map(|p| {
                        let own = plugins::plugin_auto_update(&store, p.key())?;
                        Some((p.key().to_owned(), own))
                    })
                    .collect(),
                fetched: matches!(refreshed, Ok(true)),
                error: refreshed
                    .err()
                    .or(updates.as_ref().err().cloned())
                    .map(|e| e.message),
                updates: updates.ok(),
            })
        },
        |result, cx| {
            let this = cx.global_mut::<Store>();
            this.checking = false;
            match result {
                Ok(snapshot) => {
                    let fetched = snapshot.fetched;
                    this.take(snapshot);
                    if fetched {
                        // A plugin the kill list names stops now.
                        crate::plugins::reload(cx);
                    }
                    update_quietly(cx);
                }
                Err(error) => this.offline = Some(error),
            }
        },
    );
    cx.global_mut::<Store>().checking = started;
    cx.refresh_windows();
}

/// Once a day, says which store plugins are on (docs/native/privacy.md).
fn count_active(store: &Database, list: &[Plugin]) {
    let (Some(source), Some(data_dir)) = (source(), store.data_dir()) else {
        return;
    };
    let Some(keys) = plugin_active::due(store, data_dir, &source.url, list, now()) else {
        return;
    };
    // On its own: the screen does not wait for it.
    let _ = std::thread::Builder::new()
        .name("plugin-active".into())
        .spawn(move || {
            if let Err(error) = plugin_active::send(&source.url, &keys) {
                log::debug!("plugins: the daily count: {error}");
            }
        });
}

impl Store {
    fn take(&mut self, snapshot: Snapshot) {
        if let Some(error) = &snapshot.error {
            log::warn!("plugins: the store's catalog: {error}");
        }
        if snapshot.fetched {
            // New versions may have new pages; pictures that failed may
            // be there now.
            self.entries.clear();
            self.entry_errors.clear();
            self.pictures.retain(|_, p| *p != Picture::Missing);
            self.picture_failures.clear();
        }
        self.index = snapshot.index.map(|i| i.plugins).unwrap_or_default();
        self.collections = snapshot.collections;
        self.kills = snapshot.kills;
        self.checked_at = snapshot.checked_at;
        self.offline = snapshot.error;
        self.auto_update = snapshot.auto_update;
        self.own_auto_update = snapshot.own_auto_update;
        // Somebody may have signed in while the snapshot was made.
        if self.people.account.is_none() {
            self.people.login = snapshot.login;
        }
        if let Some(updates) = snapshot.updates {
            self.updates = updates;
        }
    }
}

/// Reads `key`'s page: what was fetched before at once, then the current
/// one. Does nothing while it is here or on its way.
pub(crate) fn open_entry(key: &str, cx: &mut App) {
    let Some(this) = cx.try_global::<Store>() else {
        return;
    };
    if this.entries.contains_key(key)
        || this.entry_errors.contains_key(key)
        || this.loading.contains(key)
        || this.summary(key).is_none()
    {
        return;
    }
    cx.global_mut::<Store>().loading.insert(key.to_owned());
    let wanted = key.to_owned();
    let key = key.to_owned();
    let started = with_catalog(
        cx,
        move |catalog, _| {
            catalog
                .entry(&wanted, now())
                .map(|(entry, _)| entry)
                .or_else(|error| catalog.cached_entry(&wanted).ok_or(error.message))
        },
        move |result, cx| {
            let this = cx.global_mut::<Store>();
            this.loading.remove(&key);
            match result {
                Ok(entry) => {
                    this.entries.insert(key, Rc::new(entry));
                }
                Err(error) => {
                    this.entry_errors.insert(key, error);
                }
            }
        },
    );
    if !started {
        cx.global_mut::<Store>().loading.clear();
    }
}

/// Asks for a page again after it could not be read.
pub(crate) fn retry_entry(key: &str, cx: &mut App) {
    cx.global_mut::<Store>().entry_errors.remove(key);
    open_entry(key, cx);
}

/// The icon of `key`: the catalog's once it is here, or the plugin's own.
pub(crate) fn icon_file(key: &str, cx: &mut App) -> Option<PathBuf> {
    let listed = (cx.try_global::<Store>())
        .and_then(|s| s.summary(key))
        .map(|s| s.icon.clone());
    match listed {
        Some(name) => picture(&name?, cx),
        None => {
            let plugin = installed(key, cx)?;
            let icon = plugin.manifest()?.icon.as_ref()?;
            Some(plugin.discovered.root.join(icon))
        }
    }
}

/// The file of a catalog picture, once it is here; asks for it the first
/// time.
pub(crate) fn picture(name: &str, cx: &mut App) -> Option<PathBuf> {
    match cx.try_global::<Store>()?.pictures.get(name) {
        Some(Picture::Ready(path)) => return Some(path.clone()),
        Some(_) => return None,
        None => {}
    }
    let pictures = &mut cx.global_mut::<Store>().pictures;
    pictures.insert(name.to_owned(), Picture::Loading);
    let wanted = name.to_owned();
    let name = name.to_owned();
    with_catalog(
        cx,
        move |catalog, _| catalog.image(&wanted).map_err(|e| e.message),
        move |result, cx| {
            let picture = match result {
                Ok(path) => {
                    let store = cx.global_mut::<Store>();
                    store.picture_failures.remove(&name);
                    Picture::Ready(path)
                }
                Err(error) => {
                    log::warn!("plugins: {error}");
                    retry_picture(name.clone(), cx);
                    Picture::Missing
                }
            };
            cx.global_mut::<Store>().pictures.insert(name, picture);
        },
    );
    None
}

/// How long a picture that failed `failures` times waits before the screen
/// may ask for it again; `None` once it has failed too often.
fn retry_wait(failures: u32) -> Option<Duration> {
    (1..=5)
        .contains(&failures)
        .then(|| Duration::from_secs(2 * 4u64.pow(failures - 1)))
}

/// Counts a picture's failure and lets the screen ask for it again later: a
/// moment without a connection must not leave a plugin without its icon.
fn retry_picture(name: String, cx: &mut App) {
    let failures = &mut cx.global_mut::<Store>().picture_failures;
    let count = failures.entry(name.clone()).or_default();
    *count += 1;
    let Some(wait) = retry_wait(*count) else {
        return;
    };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            let pictures = &mut cx.global_mut::<Store>().pictures;
            if pictures.get(&name) == Some(&Picture::Missing) {
                pictures.remove(&name);
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Downloads and installs `version` of `key` (the newest that runs here
/// without one). `approved` is the fingerprint of the access the user just
/// allowed on the sheet. An update that turns out to ask for more waits as
/// [`Store::review`]; `quiet` ones (automatic) only mark the update.
pub(crate) fn install(
    key: String,
    version: Option<String>,
    approved: Option<String>,
    quiet: bool,
    cx: &mut App,
) {
    let list = all_installed(cx);
    let known = list.iter().any(|p| p.key() == key);
    let this = cx.global_mut::<Store>();
    if this.busy.contains_key(&key) {
        return;
    }
    this.failures.remove(&key);
    let busy = if known {
        Busy::Updating
    } else {
        Busy::Installing
    };
    this.busy.insert(key.clone(), busy);
    let wanted = key.clone();
    let started = with_catalog(
        cx,
        move |catalog, database| {
            let prepared = catalog
                .prepare(&wanted, version.as_deref(), &list, now())
                .map_err(|e| e.message)?;
            if approved.is_none() {
                let lines = plugin_catalog::review(&list, &prepared).unwrap_or_default();
                if !lines.is_empty() {
                    return Ok(Err(Box::new(Review {
                        key: wanted,
                        version: prepared.release.version.clone(),
                        lines,
                        prepared,
                    })));
                }
            }
            finish(database, prepared, approved.as_deref()).map(Ok)
        },
        move |result, cx| {
            let this = cx.global_mut::<Store>();
            this.busy.remove(&key);
            match result {
                Ok(Ok(outcome)) => installed_now(outcome, known, quiet, cx),
                Ok(Err(review)) => {
                    if let Some(update) = this.updates.iter_mut().find(|u| u.key == review.key) {
                        update.new_access = review.lines.clone();
                    }
                    if !quiet {
                        this.review = Some(*review);
                    }
                }
                Err(error) => {
                    log::warn!("plugins: {key}: {error}");
                    if !quiet {
                        failed(this, key, error);
                    }
                }
            }
        },
    );
    if !started {
        cx.global_mut::<Store>().busy.clear();
    }
    cx.refresh_windows();
}

fn finish(
    database: &crate::runtime::Database,
    prepared: Prepared,
    approved: Option<&str>,
) -> Result<plugin_catalog::Outcome, String> {
    let store: &Database = &*locked(database)?;
    plugin_catalog::finish(store, prepared, approved).map_err(|e| e.message)
}

fn installed_now(outcome: plugin_catalog::Outcome, known: bool, quiet: bool, cx: &mut App) {
    let this = cx.global_mut::<Store>();
    let name = this
        .summary(&outcome.key)
        .map_or_else(|| outcome.key.clone(), |s| s.name.clone());
    // An older version installed on purpose still has its update.
    this.updates
        .retain(|u| u.key != outcome.key || u.release.version != outcome.version);
    if !quiet {
        this.done = Some(Done {
            text: match (known, outcome.approved) {
                (true, _) => format!("{name} {} is ready", outcome.version),
                (false, true) => format!("{name} is installed"),
                (false, false) => format!("{name} is installed and waits for your review"),
            },
        });
    }
    crate::plugins::reload(cx);
}

/// The user allowed what [`Store::review`] asks for.
pub(crate) fn allow_review(cx: &mut App) {
    let Some(review) = cx.global_mut::<Store>().review.take() else {
        return;
    };
    let key = review.key.clone();
    cx.global_mut::<Store>()
        .busy
        .insert(key.clone(), Busy::Updating);
    let fingerprint = review.prepared.staged.fingerprint.clone();
    with_catalog(
        cx,
        move |_, database| finish(database, review.prepared, Some(&fingerprint)),
        move |result, cx| {
            cx.global_mut::<Store>().busy.remove(&key);
            match result {
                Ok(outcome) => installed_now(outcome, true, false, cx),
                Err(error) => failed(cx.global_mut::<Store>(), key, error),
            }
        },
    );
    cx.refresh_windows();
}

/// Says that an install or update did not happen, and keeps why.
fn failed(this: &mut Store, key: String, error: String) {
    let name = this
        .summary(&key)
        .map_or_else(|| key.clone(), |s| s.name.clone());
    this.done = Some(Done {
        text: format!("{name} was not installed: {error}"),
    });
    this.failures.insert(key, error);
}

/// "Update all": every update that asks for nothing new.
pub(crate) fn update_all(cx: &mut App) {
    for key in quiet_updates(cx.global::<Store>(), |_| true) {
        install(key, None, None, false, cx);
    }
}

/// Installs what may update by itself and is not in use; the rest is tried
/// again at the next check.
fn update_quietly(cx: &mut App) {
    let running: BTreeSet<String> = all_installed(cx)
        .iter()
        .filter(|p| crate::plugin_workers::running(p.key(), cx))
        .map(|p| p.key().to_owned())
        .collect();
    let this = cx.global::<Store>();
    let keys = quiet_updates(this, |key| {
        this.updates_itself(key) && !running.contains(key)
    });
    for key in keys {
        install(key, None, None, true, cx);
    }
}

pub(crate) fn quiet_updates(store: &Store, may: impl Fn(&str) -> bool) -> Vec<String> {
    store
        .updates
        .iter()
        .filter(|u| u.new_access.is_empty() && !store.busy.contains_key(&u.key) && may(&u.key))
        .map(|u| u.key.clone())
        .collect()
}

/// "Update plugins automatically".
pub(crate) fn set_auto_update(auto: bool, cx: &mut App) {
    cx.global_mut::<Store>().auto_update = auto;
    crate::plugins::change(cx, move |store| plugins::set_auto_update(store, auto));
    if auto {
        update_quietly(cx);
    }
    cx.refresh_windows();
}

/// One plugin's own choice; `None` follows the switch for all.
pub(crate) fn set_own_auto_update(key: String, auto: Option<bool>, cx: &mut App) {
    let this = cx.global_mut::<Store>();
    match auto {
        Some(auto) => this.own_auto_update.insert(key.clone(), auto),
        None => this.own_auto_update.remove(&key),
    };
    crate::plugins::change(cx, move |store| {
        plugins::set_plugin_auto_update(store, &key, auto)
    });
    update_quietly(cx);
    cx.refresh_windows();
}

impl Store {
    /// Why the kill list stops this exact release.
    pub(crate) fn stopped_release(&self, key: &str, content_hash: &str) -> Option<&str> {
        killed(&self.kills, key, content_hash)
    }
}

/// Whether this build knows the store at all.
pub(crate) fn has_catalog() -> bool {
    source().is_some()
}

/// This SOCode's version.
pub(crate) fn host() -> String {
    host_version().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_failed_picture_may_be_asked_for_again(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut store = Store::default();
            store.pictures.insert("a".into(), Picture::Missing);
            cx.set_global(store);
            retry_picture("a".into(), cx);
        });
        let waits = |cx: &mut gpui::TestAppContext| {
            cx.run_until_parked();
            cx.update(|cx| cx.global::<Store>().pictures.contains_key("a"))
        };
        assert!(waits(cx), "not at once");
        cx.executor().advance_clock(Duration::from_secs(2));
        assert!(!waits(cx));
        assert_eq!(retry_wait(5), Some(Duration::from_secs(512)));
        assert_eq!(retry_wait(6), None);
    }
}
