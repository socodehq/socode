//! Which release of a catalog plugin this SOCode installs, and what the
//! store says when none fits (marketplace.md §12.1).

use super::types::{KillList, PluginEntry, Release};
use crate::version::Version;
use crate::{PLUGIN_API, Tier};

/// The oldest host API major this build still serves. Raised only when a
/// release drops an API major; plugins on it then "need an update".
pub const OLDEST_PLUGIN_API: u32 = 1;

/// What the running app can run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub version: Version,
    pub plugin_api: u32,
    pub target: String,
}

impl Host {
    /// This build: [`crate::HOST_VERSION`], [`PLUGIN_API`] and the current
    /// target.
    pub fn current() -> Self {
        Self {
            version: Version::parse(crate::HOST_VERSION).expect("the crate version parses"),
            plugin_api: PLUGIN_API,
            target: crate::manifest::current_target().to_owned(),
        }
    }

    fn target_ok(&self, release: &Release) -> bool {
        release.execution != Tier::Native
            || release.artifacts.is_empty()
            || release.artifacts.contains_key(&self.target)
    }

    fn api_ok(&self, release: &Release) -> bool {
        release
            .plugin_api
            .is_none_or(|api| (OLDEST_PLUGIN_API..=self.plugin_api).contains(&api))
    }

    /// Whether this host can install and run `release`.
    pub fn can_run(&self, release: &Release) -> bool {
        self.target_ok(release) && self.api_ok(release) && release.runs_on(&self.version)
    }
}

/// What the store shows for a plugin on this host.
#[derive(Debug, Clone, PartialEq)]
pub enum Compatibility<'a> {
    /// Install this release (the newest this host can run).
    Ok(&'a Release),
    /// The newest release for this Mac needs a newer SOCode. `fallback` is
    /// the newest release this SOCode can run, if any ("Install 1.1.0").
    NeedsNewerSocode {
        needed: Version,
        newest: &'a Release,
        fallback: Option<&'a Release>,
    },
    /// No release ships a binary for this target.
    NotForThisMac,
    /// Every release for this target needs a host API this build does not
    /// serve (or the catalog had no readable release): "Needs an update from
    /// its author".
    NeedsPluginUpdate,
    /// The kill list stops the plugin or every release of it.
    Killed { reason: &'a str },
}

/// Picks the release to offer. Releases on the kill list are left out as if
/// they were not listed, so neither an install nor a fallback lands on one.
pub fn select<'a>(entry: &'a PluginEntry, host: &Host, kills: &'a KillList) -> Compatibility<'a> {
    let mut releases: Vec<(&Release, Option<Version>)> = entry
        .releases
        .iter()
        .map(|r| (r, Version::parse(&r.version).ok()))
        .collect();
    // Newest first, whatever order the file had.
    releases.sort_by(|a, b| b.1.cmp(&a.1));
    let mut killed_reason = None;
    let live: Vec<&Release> = releases
        .into_iter()
        .map(|(release, _)| release)
        .filter(
            |release| match killed(kills, &entry.key, &release.content_hash) {
                Some(reason) => {
                    killed_reason = Some(reason);
                    false
                }
                None => true,
            },
        )
        .collect();
    if live.is_empty() {
        return match killed_reason {
            Some(reason) => Compatibility::Killed { reason },
            None => Compatibility::NeedsPluginUpdate,
        };
    }

    let for_target: Vec<&Release> = live.into_iter().filter(|r| host.target_ok(r)).collect();
    let Some(newest) = for_target.first().copied() else {
        return Compatibility::NotForThisMac;
    };
    let runnable = for_target.iter().copied().find(|r| host.can_run(r));
    if !newest.runs_on(&host.version)
        && let Ok(needed) = Version::parse(&newest.minimum_socode)
    {
        return Compatibility::NeedsNewerSocode {
            needed,
            newest,
            fallback: runnable,
        };
    }
    match runnable {
        Some(release) => Compatibility::Ok(release),
        None => Compatibility::NeedsPluginUpdate,
    }
}

/// Why the kill list stops `key` at `content_hash`, if it does. An entry
/// with no content hashes stops every version.
pub fn killed<'a>(list: &'a KillList, key: &str, content_hash: &str) -> Option<&'a str> {
    list.entries
        .iter()
        .find(|kill| {
            kill.key == key
                && (kill.content_hashes.is_empty()
                    || kill.content_hashes.iter().any(|h| h == content_hash))
        })
        .map(|kill| kill.reason.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::types::Kill;
    use crate::catalog::types::testing::{HASH_A, HASH_B, entry, release};
    use serde_json::{Value, json};

    const KEY: &str = "acme.linear-issues";

    fn plugin(releases: Vec<Value>) -> PluginEntry {
        let parsed =
            PluginEntry::parse(&serde_json::to_vec(&entry(KEY, releases)).unwrap(), KEY).unwrap();
        assert!(parsed.skipped.is_empty(), "{:?}", parsed.skipped);
        parsed.value
    }

    fn host(version: &str) -> Host {
        Host {
            version: Version::parse(version).unwrap(),
            plugin_api: 1,
            target: "darwin-arm64".into(),
        }
    }

    fn version<'a>(compatibility: &Compatibility<'a>) -> &'a str {
        match compatibility {
            Compatibility::Ok(release) => &release.version,
            other => panic!("{other:?}"),
        }
    }

    fn native(version: &str, targets: &[&str]) -> Value {
        let mut value = release(version, "0.1.0");
        value["execution"] = "native".into();
        value["capabilities"] = json!([{ "kind": "storage:own" }]);
        let artifacts: serde_json::Map<String, Value> = targets
            .iter()
            .map(|t| {
                (
                    (*t).to_owned(),
                    json!({ "url": "packages/x.tar.zst", "sha256": HASH_B, "size": 1 }),
                )
            })
            .collect();
        value["artifacts"] = Value::Object(artifacts);
        value
    }

    #[test]
    fn picks_the_newest_runnable() {
        let entry = plugin(vec![release("1.0.0", "0.1.0"), release("1.1.0", "0.1.5")]);
        assert_eq!(
            version(&select(&entry, &host("0.2.0"), &KillList::default())),
            "1.1.0"
        );
        // A prerelease host runs releases for its own version.
        assert_eq!(
            version(&select(&entry, &host("0.1.5-dev"), &KillList::default())),
            "1.1.0"
        );
    }

    #[test]
    fn newer_socode_with_and_without_fallback() {
        let entry = plugin(vec![release("1.1.0", "0.1.0"), release("2.0.0", "0.3.0")]);
        match select(&entry, &host("0.2.4"), &KillList::default()) {
            Compatibility::NeedsNewerSocode {
                needed,
                newest,
                fallback,
            } => {
                assert_eq!(needed.to_string(), "0.3.0");
                assert_eq!(newest.version, "2.0.0");
                assert_eq!(fallback.unwrap().version, "1.1.0");
            }
            other => panic!("{other:?}"),
        }
        let only_new = plugin(vec![release("2.0.0", "0.3.0")]);
        assert!(matches!(
            select(&only_new, &host("0.2.4"), &KillList::default()),
            Compatibility::NeedsNewerSocode { fallback: None, .. }
        ));
    }

    #[test]
    fn targets_and_plugin_api() {
        let entry = plugin(vec![native("1.0.0", &["linux-x64"])]);
        assert_eq!(
            select(&entry, &host("0.2.0"), &KillList::default()),
            Compatibility::NotForThisMac
        );
        // The newest dropped this Mac; an older one still ships for it.
        let entry = plugin(vec![
            native("1.0.0", &["darwin-arm64"]),
            native("2.0.0", &["linux-x64"]),
        ]);
        assert_eq!(
            version(&select(&entry, &host("0.2.0"), &KillList::default())),
            "1.0.0"
        );

        let mut future = release("1.0.0", "0.1.0");
        future["pluginApi"] = 2.into();
        let entry = plugin(vec![future]);
        assert_eq!(
            select(&entry, &host("0.2.0"), &KillList::default()),
            Compatibility::NeedsPluginUpdate
        );
        let mut newer_host = host("0.2.0");
        newer_host.plugin_api = 2;
        let entry = plugin(vec![release("1.0.0", "0.1.0")]);
        assert_eq!(
            version(&select(&entry, &newer_host, &KillList::default())),
            "1.0.0"
        );
        assert_eq!(
            select(&plugin(vec![]), &host("0.2.0"), &KillList::default()),
            Compatibility::NeedsPluginUpdate
        );
    }

    #[test]
    fn kill_list() {
        let kill = |hashes: Vec<&str>| KillList {
            serial: 1,
            expires: "2030-01-01T00:00:00Z".into(),
            entries: vec![Kill {
                key: KEY.into(),
                content_hashes: hashes.into_iter().map(str::to_owned).collect(),
                reason: "Malware".into(),
                at: "2026-12-20T10:00:00Z".into(),
            }],
        };
        let all = kill(vec![]);
        assert_eq!(killed(&all, KEY, HASH_A), Some("Malware"));
        assert_eq!(killed(&all, "acme.other", HASH_A), None);
        let one = kill(vec![HASH_B]);
        assert_eq!(killed(&one, KEY, HASH_A), None);
        assert_eq!(killed(&one, KEY, HASH_B), Some("Malware"));

        let entry = plugin(vec![release("1.0.0", "0.1.0")]);
        assert_eq!(
            select(&entry, &host("0.2.0"), &all),
            Compatibility::Killed { reason: "Malware" }
        );
        // A killed newest release falls back to the one before it.
        let mut bad = release("1.1.0", "0.1.0");
        bad["contentHash"] = HASH_B.into();
        let entry = plugin(vec![release("1.0.0", "0.1.0"), bad]);
        assert_eq!(version(&select(&entry, &host("0.2.0"), &one)), "1.0.0");
    }
}
