//! The plugin service's UI-free half: where plugins live, their stored state
//! (enabled, consent, development folders), discovery with that state, and
//! loading what approved `data` plugins contribute. The package model itself
//! is the `socode-plugins` crate; the contract is
//! `docs/native/plugins/design.md`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub use socode_plugins;
use socode_plugins::consent::{self, State};
use socode_plugins::contributions::{SettingEntry, SettingScope, SettingType};
use socode_plugins::discovery::{self, Discovered, Location, Verify};
use socode_plugins::install;
use socode_plugins::theme::ThemeFile;
use socode_plugins::version::Version;
use socode_plugins::{Manifest, Tier};

use crate::store::Store;

/// `<data>/Plugins`: installed plugins and the lockfile.
pub fn plugins_root(data_dir: &Path) -> PathBuf {
    data_dir.join("Plugins")
}

/// `<data>/Plugin Data/<key>`: a plugin's own storage.
pub fn plugin_data_dir(data_dir: &Path, key: &str) -> PathBuf {
    data_dir.join("Plugin Data").join(key)
}

/// The running SOCode version, as plugins see it.
pub fn host_version() -> Version {
    Version::parse(socode_plugins::HOST_VERSION).unwrap_or(Version {
        major: 0,
        minor: 0,
        patch: 0,
        pre: None,
    })
}

const DISABLED: &str = "plugins.disabled";
const DEV_FOLDERS: &str = "plugins.devFolders";
const CONSENT_PREFIX: &str = "plugins.consent.";
/// `auto` or `manual`; `manual` until the user says otherwise
/// (marketplace.md §12).
const UPDATE_POLICY: &str = "plugins.updatePolicy";
/// A plugin's own `auto` or `manual`.
const UPDATE_PREFIX: &str = "plugins.updatePolicy.";

fn read_list(store: &Store, key: &str) -> Vec<String> {
    store
        .setting(key)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_list(store: &Store, key: &str, list: &[String]) -> Result<(), String> {
    let text = serde_json::to_string(list).map_err(|e| e.to_string())?;
    store.save_setting(key, &text)
}

pub fn disabled(store: &Store) -> BTreeSet<String> {
    read_list(store, DISABLED).into_iter().collect()
}

pub fn set_disabled(store: &Store, key: &str, disabled: bool) -> Result<(), String> {
    let mut list: BTreeSet<String> = read_list(store, DISABLED).into_iter().collect();
    if disabled {
        list.insert(key.to_owned());
    } else {
        list.remove(key);
    }
    write_list(store, DISABLED, &list.into_iter().collect::<Vec<_>>())
}

pub fn consent(store: &Store, key: &str) -> Option<String> {
    store
        .setting(&format!("{CONSENT_PREFIX}{key}"))
        .ok()
        .flatten()
}

/// Records the user's approval of exactly `fingerprint`, and turns it on.
pub fn approve(store: &Store, key: &str, fingerprint: &str) -> Result<(), String> {
    keep_consent(store, key, fingerprint)?;
    set_disabled(store, key, false)
}

/// Carries an approval over to `fingerprint`, for an update that asks for
/// nothing new. A plugin the user turned off stays off.
pub(crate) fn keep_consent(store: &Store, key: &str, fingerprint: &str) -> Result<(), String> {
    store.save_setting(&format!("{CONSENT_PREFIX}{key}"), fingerprint)
}

pub fn clear_consent(store: &Store, key: &str) -> Result<(), String> {
    store.delete_setting(&format!("{CONSENT_PREFIX}{key}"))
}

/// Whether plugins update by themselves, unless one says otherwise.
pub fn auto_update(store: &Store) -> bool {
    matches!(store.setting(UPDATE_POLICY), Ok(Some(v)) if v == "auto")
}

pub fn set_auto_update(store: &Store, auto: bool) -> Result<(), String> {
    store.save_setting(UPDATE_POLICY, if auto { "auto" } else { "manual" })
}

/// `key`'s own choice; `None` follows [`auto_update`].
pub fn plugin_auto_update(store: &Store, key: &str) -> Option<bool> {
    match store.setting(&format!("{UPDATE_PREFIX}{key}")) {
        Ok(Some(value)) => Some(value == "auto"),
        _ => None,
    }
}

pub fn set_plugin_auto_update(store: &Store, key: &str, auto: Option<bool>) -> Result<(), String> {
    let name = format!("{UPDATE_PREFIX}{key}");
    match auto {
        Some(auto) => store.save_setting(&name, if auto { "auto" } else { "manual" }),
        None => store.delete_setting(&name),
    }
}

pub fn dev_folders(store: &Store) -> Vec<PathBuf> {
    read_list(store, DEV_FOLDERS)
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

pub fn add_dev_folder(store: &Store, folder: &Path) -> Result<(), String> {
    let folder = folder.canonicalize().map_err(|e| e.to_string())?;
    let text = folder.to_string_lossy().into_owned();
    let mut list = read_list(store, DEV_FOLDERS);
    if !list.contains(&text) {
        list.push(text);
    }
    write_list(store, DEV_FOLDERS, &list)
}

pub fn remove_dev_folder(store: &Store, folder: &Path) -> Result<(), String> {
    let text = folder.to_string_lossy();
    let list: Vec<String> = read_list(store, DEV_FOLDERS)
        .into_iter()
        .filter(|f| f != text.as_ref())
        .collect();
    write_list(store, DEV_FOLDERS, &list)
}

/// One plugin as the app sees it: what discovery found plus its state.
#[derive(Debug, Clone)]
pub struct Plugin {
    pub discovered: Discovered,
    pub state: State,
    /// Why it stays off although the user turned it on: a plugin its
    /// manifest `requires` is not running ("Needs Base; turn it on first.").
    pub waiting: Option<String>,
    /// Kept off for this run only, by a safe start or the search for a
    /// culprit (`plugin_hold`).
    pub held: bool,
    /// The user approved exactly this access, also when it is off now: it
    /// can be turned on again without another review.
    pub reviewed: bool,
}

impl Plugin {
    pub fn key(&self) -> &str {
        &self.discovered.key
    }
    pub fn manifest(&self) -> Option<&Manifest> {
        self.discovered.loaded.as_ref().ok().map(|l| &l.manifest)
    }
    pub fn fingerprint(&self) -> Option<&str> {
        self.discovered
            .loaded
            .as_ref()
            .ok()
            .map(|l| l.fingerprint.as_str())
    }
    pub fn error(&self) -> Option<String> {
        self.discovered
            .loaded
            .as_ref()
            .err()
            .map(|e| e.message.clone())
    }
    pub fn dev_folder(&self) -> Option<&Path> {
        match &self.discovered.location {
            Location::Dev { folder } => Some(folder),
            Location::Installed { .. } => None,
        }
    }
    /// Approved, enabled and loaded, with every plugin it requires active:
    /// its contributions are live.
    pub fn active(&self) -> bool {
        self.state == State::Approved
            && self.discovered.loaded.is_ok()
            && self.waiting.is_none()
            && !self.held
    }
}

/// The stored plugin state, read in one go so discovery (which hashes
/// development folders) runs without holding the database.
#[derive(Debug, Clone)]
pub struct Stored {
    pub data_dir: PathBuf,
    pub disabled: BTreeSet<String>,
    pub dev_folders: Vec<PathBuf>,
    /// What is off in one project only.
    pub off_in: crate::plugin_scope::ByProject,
    pub consents: std::collections::BTreeMap<String, String>,
    /// What this process keeps off for now; not stored.
    pub hold: crate::plugin_hold::Hold,
}

pub fn stored(store: &Store) -> Option<Stored> {
    let data_dir = store.data_dir()?.to_owned();
    // The `plugin` CLI changes these from another process.
    if let Err(error) = store.refresh_settings("plugins.") {
        eprintln!("plugins: could not re-read plugin settings: {error}");
    }
    let consents = store
        .settings_by_prefix(CONSENT_PREFIX)
        .unwrap_or_default()
        .into_iter()
        .map(|(key, value)| (key[CONSENT_PREFIX.len()..].to_owned(), value))
        .collect();
    Some(Stored {
        data_dir,
        disabled: disabled(store),
        dev_folders: dev_folders(store),
        off_in: crate::plugin_scope::stored(store),
        consents,
        hold: crate::plugin_hold::current(),
    })
}

/// Discovers every plugin and joins it with its stored state.
pub fn load(store: &Store, verify: Verify) -> Vec<Plugin> {
    stored(store).map_or_else(Vec::new, |stored| load_stored(&stored, verify))
}

pub fn load_stored(stored: &Stored, verify: Verify) -> Vec<Plugin> {
    let root = plugins_root(&stored.data_dir);
    install::clean_staging(&root);
    let discovered = discovery::discover(&root, &stored.dev_folders, &host_version(), verify);
    let mut plugins: Vec<Plugin> = discovered
        .into_iter()
        .map(|discovered| {
            let disabled = stored.disabled.contains(&discovered.key);
            let state = match &discovered.loaded {
                Ok(loaded) => consent::state(
                    disabled,
                    stored.consents.get(&discovered.key).map(String::as_str),
                    &loaded.fingerprint,
                ),
                Err(_) if disabled => State::Disabled,
                Err(_) => State::Pending,
            };
            let reviewed = discovered.loaded.as_ref().is_ok_and(|loaded| {
                stored.consents.get(&discovered.key) == Some(&loaded.fingerprint)
            });
            Plugin {
                reviewed,
                discovered,
                state,
                waiting: None,
                held: false,
            }
        })
        .collect();
    crate::plugin_catalog::stop_killed(
        &mut plugins,
        &crate::plugin_catalog::cached_kills(&stored.data_dir),
    );
    apply_requires(&mut plugins);
    crate::plugin_hold::apply(&mut plugins, &stored.hold);
    plugins
}

/// Keeps off every plugin whose `requires` are not all active, with a line
/// saying which one it needs. A required plugin that is off turns off its
/// dependents, chains resolve, and plugins that need each other (a cycle)
/// all stay off.
fn apply_requires(plugins: &mut [Plugin]) {
    let entries: Vec<(&str, &[String], bool)> = plugins
        .iter()
        .map(|p| {
            let requires = p.manifest().map_or(&[][..], |m| m.requires.as_slice());
            (p.key(), requires, p.active())
        })
        .collect();
    let blocked = blocked_by_requires(&entries);
    let lines: Vec<(usize, String)> = blocked
        .into_iter()
        .map(|(ix, missing)| {
            let required = plugins.iter().find(|p| p.key() == missing);
            let name = required
                .and_then(|p| p.manifest().map(|m| m.name.clone()))
                .unwrap_or_else(|| missing.clone());
            // On but waiting itself (a chain or a cycle).
            let line =
                if required.is_some_and(|p| p.state == State::Approved && p.error().is_none()) {
                    format!("Needs {name}, which cannot run yet.")
                } else {
                    format!("Needs {name}; turn it on first.")
                };
            (ix, line)
        })
        .collect();
    for (ix, line) in lines {
        plugins[ix].waiting = Some(line);
    }
}

/// Which of `entries` (key, required keys, on by itself) must stay off, by
/// index, each with the first required key that does not run. A plugin
/// runs when it is on and everything it requires runs; built up from the
/// plugins that require nothing, so a cycle never runs.
fn blocked_by_requires(entries: &[(&str, &[String], bool)]) -> Vec<(usize, String)> {
    let mut running: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut added = false;
        for &(key, requires, on) in entries {
            if on && !running.contains(key) && requires.iter().all(|r| running.contains(r)) {
                running.insert(key.to_owned());
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut blocked = Vec::new();
    for (ix, &(key, requires, on)) in entries.iter().enumerate() {
        if !on || running.contains(key) {
            continue;
        }
        if let Some(missing) = requires.iter().find(|r| !running.contains(*r)) {
            blocked.push((ix, missing.clone()));
        }
    }
    blocked
}

/// The active plugins that cannot run where `off` are off: each requires one
/// of them, or one that requires one.
pub(crate) fn required_off(plugins: &[Plugin], off: &BTreeSet<String>) -> Vec<String> {
    let entries: Vec<(&str, &[String], bool)> = plugins
        .iter()
        .filter(|p| p.active())
        .map(|p| {
            let requires = p.manifest().map_or(&[][..], |m| m.requires.as_slice());
            (p.key(), requires, !off.contains(p.key()))
        })
        .collect();
    blocked_by_requires(&entries)
        .into_iter()
        .map(|(ix, _)| entries[ix].0.to_owned())
        .collect()
}

/// Whether turning the plugin off in one project changes anything there:
/// themes belong to the whole app.
pub fn has_project_parts(manifest: &Manifest) -> bool {
    let mut contributes = manifest.contributes.clone();
    contributes.themes.clear();
    contributes != Default::default()
}

/// A theme an active plugin contributes, parsed and checked.
#[derive(Debug, Clone)]
pub struct LoadedTheme {
    /// `plugin:<key>/<theme id>`, the value `workspace_theme` stores.
    pub id: String,
    pub title: String,
    pub file: ThemeFile,
}

/// Themes of active plugins. A theme file that fails to load is skipped
/// with its error; the plugin's other themes still load.
pub fn themes(plugins: &[Plugin]) -> (Vec<LoadedTheme>, Vec<String>) {
    let mut themes = Vec::new();
    let mut errors = Vec::new();
    for plugin in plugins.iter().filter(|p| p.active()) {
        let Some(manifest) = plugin.manifest() else {
            continue;
        };
        for entry in &manifest.contributes.themes {
            let path = plugin.discovered.root.join(&entry.path);
            let parsed = std::fs::read_to_string(&path)
                .map_err(|e| format!("{}: {e}", path.display()))
                .and_then(|text| ThemeFile::parse(&text).map_err(|e| e.message));
            match parsed {
                Ok(file) => themes.push(LoadedTheme {
                    id: format!("plugin:{}/{}", plugin.key(), entry.id),
                    title: entry.title.clone(),
                    file,
                }),
                Err(error) => errors.push(format!("{} theme {}: {error}", plugin.key(), entry.id)),
            }
        }
    }
    (themes, errors)
}

/// Approves a plugin that needs no review: a `data` plugin is approved by
/// the user's one click on Enable, with the fingerprint discovery computed.
pub fn one_click(plugin: &Plugin) -> bool {
    plugin.manifest().is_some_and(|m| m.execution == Tier::Data)
}

/// Installs the plugin in `folder` and approves it with the fingerprint the
/// user reviewed. Returns its key.
pub fn install_folder(
    store: &Store,
    folder: &Path,
    approved: Option<&str>,
) -> Result<String, String> {
    let data_dir = store.data_dir().ok_or("the app has no data folder")?;
    let root = plugins_root(data_dir);
    let staged = install::stage_folder(&root, folder, &host_version()).map_err(|e| e.message)?;
    let fingerprint = staged.fingerprint.clone();
    // Content-only plugins are installed and approved in one step. Others
    // are installed turned off: nothing of theirs runs until the user
    // reviews their access and turns them on (with that fingerprint).
    let consent = match approved {
        Some(approved) => Some(approved.to_owned()),
        None if staged.manifest.execution == Tier::Data => Some(fingerprint.clone()),
        None => None,
    };
    let installed = staged
        .commit(consent.as_deref().unwrap_or(&fingerprint))
        .map_err(|e| e.message)?;
    if let Some(consent) = consent {
        approve(store, &installed.key, &consent)?;
    }
    Ok(installed.key)
}

// ---- Values of declared settings (`contributes.settings`) -----------------

const SETTINGS_PREFIX: &str = "plugins.settings.";
/// Longest `string` or `text` value.
pub const MAX_TEXT_SETTING_BYTES: usize = 64 * 1024;

/// What the user set for one plugin's declared settings, stored as the
/// setting `plugins.settings.<key>`:
/// `{ "values": { "<setting>": … }, "projects": { "<project path>": { "<setting>": … } } }`.
/// `values` holds global settings, and the value a project-scoped setting has
/// in a project without its own; `projects` holds project-scoped values per
/// project. Settings left out are at their default. `secret` settings are
/// never here: they are keychain items (`settings.<setting>`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SettingValues {
    #[serde(default)]
    pub values: serde_json::Map<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub projects: std::collections::BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
}

impl SettingValues {
    fn is_empty(&self) -> bool {
        self.values.is_empty() && self.projects.is_empty()
    }
}

/// The keychain name a `secret` setting is kept under, as the plugin reads
/// it with `secrets.get`.
pub fn secret_setting_name(setting: &str) -> String {
    format!("settings.{setting}")
}

/// Whether `value` fits `entry`'s declared type (and its `enum` values).
pub fn check_setting_value(entry: &SettingEntry, value: &serde_json::Value) -> Result<(), String> {
    use serde_json::Value;
    let ok = match (entry.kind, value) {
        (SettingType::Boolean, Value::Bool(_)) => true,
        (SettingType::Number, Value::Number(n)) => n.as_f64().is_some_and(f64::is_finite),
        (SettingType::String | SettingType::Text, Value::String(text)) => {
            if text.len() > MAX_TEXT_SETTING_BYTES {
                return Err(format!("\"{}\" is at most 64 KiB of text", entry.title));
            }
            true
        }
        (SettingType::Enum, Value::String(text)) => {
            if !entry.options.iter().any(|o| o == text) {
                return Err(format!(
                    "\"{}\" must be one of {}",
                    entry.title,
                    entry.options.join(", ")
                ));
            }
            true
        }
        (SettingType::Secret, _) => {
            return Err(format!(
                "\"{}\" is kept in the keychain, not with the settings",
                entry.title
            ))
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        let expected = match entry.kind {
            SettingType::Boolean => "on or off",
            SettingType::Number => "a number",
            SettingType::Enum => "one of its choices",
            _ => "text",
        };
        Err(format!("\"{}\" must be {expected}", entry.title))
    }
}

/// What the user set for `key`'s settings; nothing when never set or
/// unreadable.
pub fn setting_values(store: &Store, key: &str) -> SettingValues {
    store
        .setting(&format!("{SETTINGS_PREFIX}{key}"))
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Every plugin's stored setting values, by plugin key.
pub fn all_setting_values(store: &Store) -> std::collections::BTreeMap<String, SettingValues> {
    store
        .settings_by_prefix(SETTINGS_PREFIX)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, text)| {
            let values = serde_json::from_str(&text).ok()?;
            Some((name[SETTINGS_PREFIX.len()..].to_owned(), values))
        })
        .collect()
}

fn write_setting_values(store: &Store, key: &str, values: &SettingValues) -> Result<(), String> {
    let name = format!("{SETTINGS_PREFIX}{key}");
    if values.is_empty() {
        return store.delete_setting(&name);
    }
    let text = serde_json::to_string(values).map_err(|e| e.to_string())?;
    store.save_setting(&name, &text)
}

/// Sets (`Some`) or resets to its default (`None`) one of `key`'s declared
/// settings, checked against `entries`. A project-scoped setting is set for
/// `project` when one is given; a global one ignores `project`. Returns
/// everything now stored for the plugin.
pub fn set_setting_value(
    store: &Store,
    key: &str,
    entries: &[SettingEntry],
    setting: &str,
    project: Option<&str>,
    value: Option<serde_json::Value>,
) -> Result<SettingValues, String> {
    let entry = entries
        .iter()
        .find(|e| e.key == setting)
        .ok_or_else(|| format!("the plugin declares no setting \"{setting}\""))?;
    if entry.kind == SettingType::Secret {
        return Err(format!(
            "\"{}\" is kept in the keychain, not with the settings",
            entry.title
        ));
    }
    if let Some(value) = &value {
        check_setting_value(entry, value)?;
    }
    let mut stored = setting_values(store, key);
    let project = project.filter(|p| !p.is_empty() && entry.scope == SettingScope::Project);
    match (project, value) {
        (Some(project), Some(value)) => {
            stored
                .projects
                .entry(project.to_owned())
                .or_default()
                .insert(setting.to_owned(), value);
        }
        (Some(project), None) => {
            if let Some(values) = stored.projects.get_mut(project) {
                values.remove(setting);
                if values.is_empty() {
                    stored.projects.remove(project);
                }
            }
        }
        (None, Some(value)) => {
            stored.values.insert(setting.to_owned(), value);
        }
        (None, None) => {
            stored.values.remove(setting);
        }
    }
    write_setting_values(store, key, &stored)?;
    Ok(stored)
}

/// Forgets every value set for `key`'s settings (secrets aside).
pub fn clear_setting_values(store: &Store, key: &str) -> Result<(), String> {
    store.delete_setting(&format!("{SETTINGS_PREFIX}{key}"))
}

/// The values of `entries` as a worker sees them in `project` (or with no
/// project): the project's own value, else the stored global one, else the
/// default. A stored value the manifest no longer allows (an `enum` value
/// that went away) falls back the same way. `secret` settings are left out.
pub fn resolve_settings(
    entries: &[SettingEntry],
    stored: &SettingValues,
    project: Option<&str>,
) -> serde_json::Map<String, serde_json::Value> {
    let project_values = project.and_then(|p| stored.projects.get(p));
    entries
        .iter()
        .filter(|e| e.kind != SettingType::Secret)
        .filter_map(|entry| {
            let own = project_values
                .filter(|_| entry.scope == SettingScope::Project)
                .and_then(|values| values.get(&entry.key));
            let value = own
                .into_iter()
                .chain(stored.values.get(&entry.key))
                .find(|v| check_setting_value(entry, v).is_ok())
                .cloned()
                .or_else(|| entry.default.clone())?;
            Some((entry.key.clone(), value))
        })
        .collect()
}

/// What the host answers `settings.get` from (`Granted::settings`):
/// `{ "values": {…}, "projects": { "<path>": {…} } }`, each map complete
/// (defaults filled in, secrets left out); a project not listed uses
/// `values`.
pub fn granted_settings(entries: &[SettingEntry], stored: &SettingValues) -> serde_json::Value {
    let projects: serde_json::Map<String, serde_json::Value> = stored
        .projects
        .keys()
        .map(|project| {
            (
                project.clone(),
                serde_json::Value::Object(resolve_settings(entries, stored, Some(project))),
            )
        })
        .collect();
    serde_json::json!({
        "values": resolve_settings(entries, stored, None),
        "projects": projects,
    })
}

/// The settings whose value differs between two [`granted_settings`]
/// documents, in any project; sorted.
pub fn changed_settings(old: &serde_json::Value, new: &serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    let empty = serde_json::Map::new();
    let map = |doc: &Value, project: Option<&str>| -> serde_json::Map<String, Value> {
        let values = doc
            .get("values")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        project
            .and_then(|p| doc.get("projects")?.get(p)?.as_object())
            .unwrap_or(values)
            .clone()
    };
    let projects: BTreeSet<String> = [old, new]
        .iter()
        .filter_map(|doc| doc.get("projects").and_then(Value::as_object))
        .flat_map(|projects| projects.keys().cloned())
        .collect();
    let mut changed = BTreeSet::new();
    for project in std::iter::once(None).chain(projects.iter().map(|p| Some(p.as_str()))) {
        let (a, b) = (map(old, project), map(new, project));
        for name in a.keys().chain(b.keys()) {
            if a.get(name) != b.get(name) {
                changed.insert(name.clone());
            }
        }
    }
    changed.into_iter().collect()
}

/// Keeps (`Some`, not empty) or removes `key`'s secret setting in the
/// keychain, through the same items `secrets.*` serves the plugin.
pub fn set_secret_setting(
    data_dir: &Path,
    key: &str,
    setting: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let name = secret_setting_name(setting);
    let (method, params) = match value.filter(|v| !v.is_empty()) {
        Some(value) => (
            "secrets.set",
            serde_json::json!({ "name": name, "value": value }),
        ),
        None => ("secrets.delete", serde_json::json!({ "name": name })),
    };
    crate::plugin_host::secrets::call(key, &plugin_data_dir(data_dir, key), method, &params)
        .map(|_| ())
        .map_err(|e| e.message)
}

/// The `secret` settings of `key` that hold a value now (from the plugin's
/// list of kept secrets; the keychain itself is not read).
pub fn kept_secret_settings(data_dir: &Path, key: &str) -> BTreeSet<String> {
    crate::plugin_host::secrets::names(&plugin_data_dir(data_dir, key))
        .into_iter()
        .filter_map(|name| name.strip_prefix("settings.").map(str::to_owned))
        .collect()
}

/// Removes an installed plugin, clearing its state first so a crash halfway
/// never leaves an approved, half-removed plugin.
pub fn uninstall(store: &Store, key: &str) -> Result<(), String> {
    let data_dir = store.data_dir().ok_or("the app has no data folder")?;
    clear_consent(store, key)?;
    set_disabled(store, key, false)?;
    clear_setting_values(store, key)?;
    crate::plugin_scope::forget(store, key)?;
    crate::plugin_account::forget_receipt(store, key)?;
    set_plugin_auto_update(store, key, None)?;
    install::uninstall(&plugins_root(data_dir), key).map_err(|e| e.message)?;
    let data = plugin_data_dir(data_dir, key);
    // Its keychain items go with it.
    crate::plugin_host::secrets::forget_all(key, &data);
    if data.exists() {
        std::fs::remove_dir_all(&data).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---- What active plugins give agents ---------------------------------------

/// An MCP server an active `native` plugin contributes, with
/// `${pluginRoot}` already replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpServer {
    /// The key of the plugin it comes from; `None` for SOCode's own.
    pub plugin: Option<String>,
    /// `plugin_<id>_<publisher>` (or `…_<name>` when a plugin has several).
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
}

/// Skills and MCP servers from active plugins, read when an agent starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentContributions {
    pub mcp_servers: Vec<AgentMcpServer>,
    /// A folder of generated Claude Code plugins holding plugin skills, for
    /// `claude --plugin-dir`. `None` when no active plugin has skills.
    pub claude_plugin_dir: Option<PathBuf>,
    /// The generated plugins in that folder, by plugin key.
    pub claude_plugins: Vec<(String, PathBuf)>,
    /// Claude Code's settings `hooks` running plugins' `agent.tool.before`
    /// (`crate::plugin_hooks::claude_settings_hooks`). `None` when no
    /// active plugin may hook agent tool calls.
    pub claude_hooks: Option<serde_json::Value>,
}

impl AgentContributions {
    /// The folders `claude --plugin-dir` takes.
    pub fn claude_plugin_dirs(&self) -> Vec<PathBuf> {
        match &self.claude_plugin_dir {
            Some(all) => vec![all.clone()],
            None => (self.claude_plugins.iter())
                .map(|(_, dir)| dir.clone())
                .collect(),
        }
    }

    /// Without the plugins in `off`.
    fn without(mut self, off: &BTreeSet<String>) -> Self {
        self.mcp_servers
            .retain(|s| s.plugin.as_ref().is_none_or(|key| !off.contains(key)));
        let before = self.claude_plugins.len();
        self.claude_plugins.retain(|(key, _)| !off.contains(key));
        if self.claude_plugins.len() != before {
            // The folder of them all has one too many.
            self.claude_plugin_dir = None;
        }
        self
    }
}

static AGENT_CONTRIBUTIONS: std::sync::RwLock<Option<AgentContributions>> =
    std::sync::RwLock::new(None);

/// What agents started in `cwd` from now on receive.
pub fn agent_contributions(cwd: &Path) -> AgentContributions {
    AGENT_CONTRIBUTIONS
        .read()
        .ok()
        .and_then(|c| c.clone())
        .unwrap_or_default()
        .without(&crate::plugin_scope::off_at(&cwd.to_string_lossy()))
}

/// Collects active plugins' skills and MCP servers, writes the Claude
/// plugin folder under `<data>/Plugin Data/.agents/claude`, and publishes
/// the result for provider launches. Runs off the main thread.
pub fn publish_agent_contributions(data_dir: &Path, plugins: &[Plugin]) -> Result<(), String> {
    let mut contributions = build_agent_contributions(data_dir, plugins)?;
    // SOCode's own plugin authoring tools, for every session: there is no
    // "plugin authoring" setting to gate them on yet.
    contributions
        .mcp_servers
        .extend(crate::plugin_mcp::agent_server(data_dir));
    // Which of its plugin agent tools Claude may call without asking.
    crate::plugin_mcp::publish_tools(plugins);
    if let Ok(mut current) = AGENT_CONTRIBUTIONS.write() {
        *current = Some(contributions);
    }
    Ok(())
}

pub fn build_agent_contributions(
    data_dir: &Path,
    plugins: &[Plugin],
) -> Result<AgentContributions, String> {
    let mut mcp_servers = Vec::new();
    let claude_root = data_dir.join("Plugin Data").join(".agents").join("claude");
    // Rebuilt from scratch so turned-off plugins disappear.
    if claude_root.exists() {
        std::fs::remove_dir_all(&claude_root).map_err(|e| e.to_string())?;
    }
    let mut claude_plugins = Vec::new();
    let mut tool_hooks = false;
    for plugin in plugins.iter().filter(|p| p.active()) {
        let Some(manifest) = plugin.manifest() else {
            continue;
        };
        tool_hooks |= manifest
            .contributes
            .hooks
            .iter()
            .any(|h| h.on == socode_plugins::hooks::TOOL_BEFORE)
            && crate::plugin_hooks::may_hook(
                socode_plugins::hooks::TOOL_BEFORE,
                &manifest.capabilities,
            );
        let root = plugin.discovered.root.to_string_lossy().into_owned();
        let data = plugin_data_dir(data_dir, plugin.key())
            .to_string_lossy()
            .into_owned();
        let target = socode_plugins::manifest::current_target();
        let substitute = |text: &str| {
            text.replace("${pluginRoot}", &root)
                .replace("${pluginData}", &data)
                .replace("${target}", target)
        };
        let publisher = plugin.key().split('.').next().unwrap_or("local");
        let several = manifest.contributes.mcp_servers.len() > 1;
        for server in &manifest.contributes.mcp_servers {
            let mut name = format!("plugin_{}_{}", manifest.id, publisher).replace('-', "_");
            if several {
                name = format!("{name}_{}", server.name.replace('-', "_"));
            }
            mcp_servers.push(AgentMcpServer {
                plugin: Some(plugin.key().to_owned()),
                name,
                command: substitute(&server.command),
                args: server.args.iter().map(|a| substitute(a)).collect(),
                env: server
                    .env
                    .iter()
                    .map(|(k, v)| (k.clone(), substitute(v)))
                    .collect(),
            });
        }
        if manifest.contributes.skills.is_empty() {
            continue;
        }
        // One generated Claude Code plugin per SOCode plugin; its skills
        // folder links to the plugin's own skill folders.
        let generated = claude_root.join(format!("socode-{}", plugin.key().replace('.', "-")));
        let skills_dir = generated.join("skills");
        std::fs::create_dir_all(generated.join(".claude-plugin")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&skills_dir).map_err(|e| e.to_string())?;
        let description = manifest
            .description
            .clone()
            .unwrap_or_else(|| format!("Skills from the SOCode plugin {}", manifest.name));
        let plugin_json = serde_json::json!({
            "name": format!("socode-{}", manifest.id),
            "version": manifest.version,
            "description": description,
        });
        std::fs::write(
            generated.join(".claude-plugin").join("plugin.json"),
            serde_json::to_string_pretty(&plugin_json).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        for skill in &manifest.contributes.skills {
            let source = plugin.discovered.root.join(&skill.path);
            let name = Path::new(&skill.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "skill".into());
            link_dir(&source, &skills_dir.join(name))?;
        }
        claude_plugins.push((plugin.key().to_owned(), generated));
    }
    let claude_hooks = tool_hooks
        .then(|| std::env::current_exe().ok())
        .flatten()
        .map(|executable| crate::plugin_hooks::claude_settings_hooks(&executable, data_dir));
    Ok(AgentContributions {
        mcp_servers,
        claude_plugin_dir: (!claude_plugins.is_empty()).then_some(claude_root),
        claude_plugins,
        claude_hooks,
    })
}

#[cfg(unix)]
fn link_dir(source: &Path, link: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(source, link).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn link_dir(source: &Path, link: &Path) -> Result<(), String> {
    // No symlink rights by default on Windows: copy the skill instead.
    std::fs::create_dir_all(link).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.path().is_file() {
            std::fs::copy(entry.path(), link.join(entry.file_name())).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// `-c mcp_servers.<name>.…` arguments for Codex running in `cwd`.
pub fn configure_codex(command: &mut std::process::Command, cwd: &Path) {
    for server in agent_contributions(cwd).mcp_servers {
        let toml_string = |text: &str| serde_json::Value::from(text).to_string();
        command.args([
            "-c",
            &format!(
                "mcp_servers.{}.command={}",
                server.name,
                toml_string(&server.command)
            ),
        ]);
        command.args([
            "-c",
            &format!(
                "mcp_servers.{}.args={}",
                server.name,
                serde_json::json!(server.args)
            ),
        ]);
        // A plugin's agent tool may run for two minutes; Codex's default
        // is 60 seconds.
        if server.name == crate::plugin_mcp::SERVER_NAME {
            command.args([
                "-c",
                &format!(
                    "mcp_servers.{}.tool_timeout_sec={}",
                    server.name,
                    crate::plugin_mcp::CODEX_TOOL_TIMEOUT_SECS
                ),
            ]);
        }
        if !server.env.is_empty() {
            // A TOML inline table: { KEY = "value", … }.
            let table = server
                .env
                .iter()
                .map(|(k, v)| format!("{k} = {}", toml_string(v)))
                .collect::<Vec<_>>()
                .join(", ");
            command.args([
                "-c",
                &format!("mcp_servers.{}.env={{ {table} }}", server.name),
            ]);
        }
    }
}

/// MCP servers for a Claude Code process running in `cwd`, by name.
pub fn claude_mcp_servers(cwd: &Path) -> Vec<(String, serde_json::Value)> {
    agent_contributions(cwd)
        .mcp_servers
        .into_iter()
        .map(|s| {
            (
                s.name,
                serde_json::json!({ "command": s.command, "args": s.args, "env": s.env }),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("monocode.db")).unwrap();
        (dir, store)
    }

    fn dracula() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/dracula-theme")
    }

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn required_plugins_that_are_off_keep_their_dependents_off() {
        let none = keys(&[]);
        let base = keys(&["a.base"]);
        let mid = keys(&["a.mid"]);
        // A chain: top needs mid needs base.
        let on = [
            ("a.base", &none[..], true),
            ("a.mid", &base[..], true),
            ("a.top", &mid[..], true),
        ];
        assert!(blocked_by_requires(&on).is_empty());
        // Base off: mid and top stay off, each naming what it needs.
        let base_off = [
            ("a.base", &none[..], false),
            ("a.mid", &base[..], true),
            ("a.top", &mid[..], true),
        ];
        assert_eq!(
            blocked_by_requires(&base_off),
            vec![(1, "a.base".to_owned()), (2, "a.mid".to_owned())]
        );
        // A plugin that is not installed at all.
        let missing = keys(&["a.gone"]);
        assert_eq!(
            blocked_by_requires(&[("a.x", &missing[..], true)]),
            vec![(0, "a.gone".to_owned())]
        );
        // Off plugins are not reported; only those the user turned on.
        assert!(blocked_by_requires(&[("a.x", &missing[..], false)]).is_empty());
    }

    #[test]
    fn plugins_that_need_each_other_never_run() {
        let needs_b = keys(&["a.b"]);
        let needs_a = keys(&["a.a"]);
        let needs_both = keys(&["a.a", "a.c"]);
        let none = keys(&[]);
        let cycle = [
            ("a.a", &needs_b[..], true),
            ("a.b", &needs_a[..], true),
            ("a.c", &none[..], true),
            ("a.d", &needs_both[..], true),
        ];
        assert_eq!(
            blocked_by_requires(&cycle),
            vec![
                (0, "a.b".to_owned()),
                (1, "a.a".to_owned()),
                (3, "a.a".to_owned())
            ]
        );
    }

    #[test]
    fn installs_a_theme_plugin_and_loads_its_theme() {
        let (_dir, store) = store();
        let key = install_folder(&store, &dracula(), None).unwrap();
        assert_eq!(key, "local.dracula-theme");
        let plugins = load(&store, Verify::Rehash);
        assert_eq!(plugins.len(), 1);
        assert!(plugins[0].active(), "{:?}", plugins[0].error());
        let (themes, errors) = themes(&plugins);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(themes[0].id, "plugin:local.dracula-theme/dracula");

        set_disabled(&store, &key, true).unwrap();
        let plugins = load(&store, Verify::Lockfile);
        assert_eq!(plugins[0].state, State::Disabled);
        assert!(themes_of(&plugins).is_empty());

        set_setting_value(
            &store,
            &key,
            &entries(),
            "autoPilot",
            None,
            Some(serde_json::json!(true)),
        )
        .unwrap();
        uninstall(&store, &key).unwrap();
        assert!(load(&store, Verify::Lockfile).is_empty());
        assert!(consent(&store, &key).is_none());
        assert_eq!(setting_values(&store, &key), SettingValues::default());
        assert!(store
            .setting("plugins.settings.local.dracula-theme")
            .unwrap()
            .is_none());
    }

    /// The settings of manifest.md §9's example.
    fn entries() -> Vec<SettingEntry> {
        serde_json::from_value(serde_json::json!([
            { "key": "namespace", "title": "Namespace", "type": "string", "default": "default",
              "scope": "project" },
            { "key": "autoPilot", "title": "Auto pilot", "type": "boolean", "default": false },
            { "key": "diffTheme", "title": "Diff theme", "type": "enum",
              "enum": ["dracula", "github-dark"], "default": "dracula" },
            { "key": "refreshSeconds", "title": "Refresh", "type": "number", "default": 60 },
            { "key": "notes", "title": "Notes", "type": "text" },
            { "key": "slackWebhook", "title": "Slack webhook", "type": "secret" }
        ]))
        .unwrap()
    }

    fn entry(key: &str) -> SettingEntry {
        entries().into_iter().find(|e| e.key == key).unwrap()
    }

    #[test]
    fn setting_values_are_checked_against_their_declaration() {
        use serde_json::json;
        assert!(check_setting_value(&entry("autoPilot"), &json!(true)).is_ok());
        assert!(check_setting_value(&entry("autoPilot"), &json!("yes")).is_err());
        assert!(check_setting_value(&entry("refreshSeconds"), &json!(2.5)).is_ok());
        assert!(check_setting_value(&entry("refreshSeconds"), &json!("60")).is_err());
        assert!(check_setting_value(&entry("diffTheme"), &json!("github-dark")).is_ok());
        assert!(check_setting_value(&entry("diffTheme"), &json!("monokai")).is_err());
        assert!(check_setting_value(&entry("namespace"), &json!("ops")).is_ok());
        assert!(check_setting_value(&entry("namespace"), &json!(3)).is_err());
        let long = "x".repeat(MAX_TEXT_SETTING_BYTES);
        assert!(check_setting_value(&entry("notes"), &json!(long)).is_ok());
        let longer = "x".repeat(MAX_TEXT_SETTING_BYTES + 1);
        assert!(check_setting_value(&entry("notes"), &json!(longer)).is_err());
        assert!(check_setting_value(&entry("slackWebhook"), &json!("https://x")).is_err());
    }

    #[test]
    fn setting_values_are_stored_per_plugin_and_project() {
        use serde_json::json;
        let (_dir, store) = store();
        let entries = entries();
        let set = |setting: &str, project: Option<&str>, value: Option<serde_json::Value>| {
            set_setting_value(&store, "local.ops", &entries, setting, project, value)
        };
        // Nothing stored: defaults, no secrets, no value for `notes`.
        let none = resolve_settings(&entries, &SettingValues::default(), None);
        assert_eq!(
            serde_json::Value::Object(none),
            json!({ "namespace": "default", "autoPilot": false, "diffTheme": "dracula",
                    "refreshSeconds": 60 })
        );

        set("autoPilot", Some("/p"), Some(json!(true))).unwrap();
        set("namespace", Some("/p"), Some(json!("ops"))).unwrap();
        set("namespace", None, Some(json!("shared"))).unwrap();
        assert!(set("diffTheme", None, Some(json!("monokai"))).is_err());
        assert!(set("slackWebhook", None, Some(json!("x"))).is_err());
        assert!(set("missing", None, Some(json!(1))).is_err());

        let stored = setting_values(&store, "local.ops");
        // A global setting ignores the project it was set from.
        let text = store
            .setting("plugins.settings.local.ops")
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            json!({ "values": { "autoPilot": true, "namespace": "shared" },
                    "projects": { "/p": { "namespace": "ops" } } })
        );
        assert_eq!(all_setting_values(&store)["local.ops"], stored);
        let in_p = resolve_settings(&entries, &stored, Some("/p"));
        assert_eq!(in_p["namespace"], "ops");
        assert_eq!(in_p["autoPilot"], true);
        let elsewhere = resolve_settings(&entries, &stored, Some("/q"));
        assert_eq!(elsewhere["namespace"], "shared");

        // Granted to the host: complete maps, per known project.
        let before = granted_settings(&entries, &stored);
        assert_eq!(before["values"]["namespace"], "shared");
        assert_eq!(before["projects"]["/p"]["namespace"], "ops");
        assert_eq!(before["projects"]["/p"]["diffTheme"], "dracula");
        assert!(before["values"].get("slackWebhook").is_none());

        // Resetting goes back to the fallback, then to the default.
        let after = set("namespace", Some("/p"), None).unwrap();
        assert!(after.projects.is_empty());
        let after = granted_settings(&entries, &after);
        assert_eq!(
            changed_settings(&before, &after),
            vec!["namespace".to_owned()]
        );
        assert!(changed_settings(&after, &after).is_empty());
        set("namespace", None, None).unwrap();
        let last = set("autoPilot", None, None).unwrap();
        assert_eq!(last, SettingValues::default());
        // Nothing left: the stored setting goes away.
        assert!(store
            .setting("plugins.settings.local.ops")
            .unwrap()
            .is_none());

        // A stored value the manifest no longer allows falls back.
        let mut stale = SettingValues::default();
        stale.values.insert("diffTheme".into(), json!("monokai"));
        assert_eq!(
            resolve_settings(&entries, &stale, None)["diffTheme"],
            "dracula"
        );

        clear_setting_values(&store, "local.ops").unwrap();
        assert_eq!(
            setting_values(&store, "local.ops"),
            SettingValues::default()
        );
    }

    #[test]
    fn changed_settings_compares_every_project() {
        use serde_json::json;
        let old = json!({ "values": { "a": 1, "b": 2 }, "projects": {} });
        let new = json!({ "values": { "a": 1, "b": 2 }, "projects": { "/p": { "a": 5, "b": 2 } } });
        assert_eq!(changed_settings(&old, &new), vec!["a".to_owned()]);
        assert_eq!(
            changed_settings(&serde_json::Value::Null, &old),
            vec!["a".to_owned(), "b".to_owned()]
        );
    }

    fn themes_of(plugins: &[Plugin]) -> Vec<LoadedTheme> {
        themes(plugins).0
    }

    #[test]
    fn agents_get_skills_and_mcp_servers_of_active_plugins_only() {
        let (dir, store) = store();
        let plugin = tempfile::tempdir().unwrap();
        std::fs::write(
            plugin.path().join("socode-plugin.json"),
            r#"{"manifestVersion":1,"id":"ops","name":"Ops","version":"1.0.0",
                "engines":{"socode":">=0.1.0"},"execution":"native",
                "contributes":{
                  "skills":[{"path":"skills/deploy"}],
                  "mcpServers":[{"name":"k8s","command":"${pluginRoot}/bin/k8s-mcp",
                                 "args":["--stdio"],"env":{"KUBE_CONTEXT":"prod"}}]
                }}"#,
        )
        .unwrap();
        std::fs::create_dir_all(plugin.path().join("skills/deploy")).unwrap();
        std::fs::write(
            plugin.path().join("skills/deploy/SKILL.md"),
            "---\nname: deploy\ndescription: Deploy\n---\n",
        )
        .unwrap();
        add_dev_folder(&store, plugin.path()).unwrap();

        // Not approved yet: agents get nothing.
        let plugins = load(&store, Verify::Lockfile);
        let none = build_agent_contributions(dir.path(), &plugins).unwrap();
        assert_eq!(none, AgentContributions::default());

        approve(&store, plugins[0].key(), plugins[0].fingerprint().unwrap()).unwrap();
        let plugins = load(&store, Verify::Lockfile);
        let built = build_agent_contributions(dir.path(), &plugins).unwrap();
        let root = plugin.path().canonicalize().unwrap();
        assert_eq!(
            built.mcp_servers,
            vec![AgentMcpServer {
                plugin: Some("local.ops".into()),
                name: "plugin_ops_local".into(),
                command: format!("{}/bin/k8s-mcp", root.display()),
                args: vec!["--stdio".into()],
                env: [("KUBE_CONTEXT".to_owned(), "prod".to_owned())].into(),
            }]
        );
        let claude = built.claude_plugin_dir.unwrap();
        let generated = claude.join("socode-local-ops");
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(generated.join(".claude-plugin/plugin.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["name"], "socode-ops");
        assert!(generated.join("skills/deploy/SKILL.md").is_file());

        // Codex gets the same server through -c overrides.
        publish_agent_contributions(dir.path(), &plugins).unwrap();
        let mut command = std::process::Command::new("codex");
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        configure_codex(&mut command, &project);
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"mcp_servers.plugin_ops_local.args=[\"--stdio\"]".to_owned()));
        assert!(args
            .contains(&"mcp_servers.plugin_ops_local.env={ KUBE_CONTEXT = \"prod\" }".to_owned()));

        // Off in one project: sessions there get neither, others do.
        let at = project.to_string_lossy().into_owned();
        crate::plugin_scope::set_off(&store, "local.ops", &at, true).unwrap();
        crate::plugin_scope::publish(crate::plugin_scope::stored(&store), &plugins);
        assert_eq!(crate::plugin_scope::projects_without("local.ops").len(), 1);
        let has_ops = |cwd: &Path| {
            let given = agent_contributions(cwd);
            let server = (given.mcp_servers.iter()).any(|s| s.name == "plugin_ops_local");
            assert_eq!(server, !given.claude_plugin_dirs().is_empty());
            server
        };
        assert!(!has_ops(&project));
        assert!(has_ops(dir.path()));
        crate::plugin_scope::set_off(&store, "local.ops", &at, false).unwrap();
        crate::plugin_scope::publish(crate::plugin_scope::stored(&store), &plugins);
        assert!(has_ops(&project));

        // Turned off: the generated folder goes away.
        set_disabled(&store, "local.ops", true).unwrap();
        let plugins = load(&store, Verify::Lockfile);
        let off = build_agent_contributions(dir.path(), &plugins).unwrap();
        assert!(off.mcp_servers.is_empty() && off.claude_plugin_dir.is_none());
        assert!(!claude.exists());
        publish_agent_contributions(dir.path(), &plugins).unwrap();
    }

    #[test]
    fn dev_folders_need_approval_and_are_listed() {
        let (_dir, store) = store();
        add_dev_folder(&store, &dracula()).unwrap();
        let plugins = load(&store, Verify::Lockfile);
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].state, State::Pending);
        assert!(plugins[0].dev_folder().is_some());
        assert!(one_click(&plugins[0]));
        let fingerprint = plugins[0].fingerprint().unwrap().to_owned();
        approve(&store, plugins[0].key(), &fingerprint).unwrap();
        assert!(load(&store, Verify::Lockfile)[0].active());
        remove_dev_folder(&store, plugins[0].dev_folder().unwrap()).unwrap();
        assert!(load(&store, Verify::Lockfile).is_empty());
    }
}
