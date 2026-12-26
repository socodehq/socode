//! The payloads of the catalog files (marketplace.md §5), parsed after
//! `trust` has verified them.
//!
//! Forward compatibility: unknown fields are ignored everywhere here,
//! because catalogs grow and every SOCode already out there must keep
//! reading them (marketplace.md §9.1). Two things stay strict:
//! - `catalogVersion`: a newer one is refused as a whole ("Update SOCode
//!   to read this catalog"), since its shape may mean something else;
//! - capabilities: a release with a capability kind this app does not know
//!   is skipped, because the app could not enforce it.
//!
//! One bad plugin (or one bad release of a plugin) is skipped and reported,
//! never the whole file (packaging.md §11).

use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::risk::Risk;
use super::signed::FileType;
use crate::capabilities::{self, Capability};
use crate::identity::{self, Origin};
use crate::lockfile::parse_rfc3339;
use crate::manifest::TARGETS;
use crate::version::{EngineRange, Version};
use crate::{Error, Manifest, Result, Tier, consent};

/// The newest catalog format this build reads.
pub const CATALOG_VERSION: u32 = 1;
pub const MAX_PLUGINS: usize = 20_000;
pub const MAX_RELEASES: usize = 500;
const MAX_NAME: usize = 80;
const MAX_LINE: usize = 300;
const MAX_URL: usize = 1024;
const MAX_LIST: usize = 32;
const MAX_MARKDOWN: usize = 512 * 1024;

/// The only pricing this build understands (§14 reserves the rest).
pub const FREE: &str = "free";

/// A parsed file and what was left out of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed<T> {
    pub value: T,
    pub skipped: Vec<Skipped>,
}

/// One entry left out, by key (`key@version` for a release).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub key: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shelf {
    Official,
    Community,
    Private,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publisher {
    /// The author's GitHub login (or the private catalog's publisher).
    pub login: String,
    pub name: String,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Size {
    pub download: u64,
    pub installed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rating {
    pub average: f64,
    pub count: u64,
}

/// One plugin in `index.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub key: String,
    pub name: String,
    pub tagline: String,
    pub publisher: Publisher,
    pub shelf: Shelf,
    pub version: String,
    pub updated_at: String,
    pub execution: Tier,
    pub risk: Risk,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub targets: Vec<String>,
    pub minimum_socode: String,
    pub size: Size,
    #[serde(default)]
    pub installs: u64,
    #[serde(default, rename = "installs7d")]
    pub installs_7d: u64,
    /// Macs that had it on, on the best day of the last seven.
    #[serde(default)]
    pub active: u64,
    #[serde(default)]
    pub rating: Option<Rating>,
    #[serde(default)]
    pub icon: Option<String>,
    /// Contribution point name → count (`commands: 4`).
    #[serde(default)]
    pub contributes: BTreeMap<String, u32>,
    #[serde(default = "free")]
    pub pricing: String,
}

fn free() -> String {
    FREE.to_owned()
}

/// `index.json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub serial: u64,
    pub expires: String,
    pub catalog_version: u32,
    pub plugins: Vec<Summary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRef {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// One release in `plugins/<key>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub content_hash: String,
    pub execution: Tier,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// The consent fingerprint the app will compute (`spf1-…`).
    pub fingerprint: String,
    /// By target (`darwin-arm64`); targets this build does not know are
    /// dropped when parsing.
    #[serde(default)]
    pub artifacts: BTreeMap<String, ArtifactRef>,
    /// Package and unpacked sizes, without the binary of a target.
    #[serde(default)]
    pub size: Option<Size>,
    pub minimum_socode: String,
    #[serde(default)]
    pub plugin_api: Option<u32>,
    #[serde(default)]
    pub requires: Vec<String>,
    pub published_at: String,
    pub commit: String,
    #[serde(default)]
    pub reviewer: Option<String>,
    /// Consent lines added since the release before it.
    #[serde(default)]
    pub access_change: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRef {
    pub url: String,
    #[serde(default)]
    pub alt: String,
    #[serde(default)]
    pub caption: Option<String>,
}

/// `plugins/<key>.json`. Releases are sorted newest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntry {
    pub serial: u64,
    pub expires: String,
    pub key: String,
    pub name: String,
    pub tagline: String,
    pub publisher: Publisher,
    pub shelf: Shelf,
    pub categories: Vec<String>,
    pub keywords: Vec<String>,
    pub icon: Option<String>,
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub license: Option<String>,
    /// The newest version's `contributes`, for [`super::adds`]. Left as
    /// JSON: a contribution this build does not know must not hide the page.
    pub contributions: Value,
    pub releases: Vec<Release>,
    pub readme: String,
    pub changelog: String,
    pub images: Vec<ImageRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub banner: Option<String>,
    pub plugins: Vec<String>,
}

/// `featured.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Featured {
    pub serial: u64,
    pub expires: String,
    pub collections: Vec<Collection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kill {
    pub key: String,
    /// Empty: every version of the plugin.
    #[serde(default)]
    pub content_hashes: Vec<String>,
    pub reason: String,
    pub at: String,
}

/// `killlist.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillList {
    pub serial: u64,
    pub expires: String,
    pub entries: Vec<Kill>,
}

// ---------------------------------------------------------------- parsing

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    #[serde(rename = "type")]
    kind: String,
    serial: u64,
    expires: String,
    #[serde(default)]
    catalog_version: Option<u32>,
}

/// Reads the common header, checks the type and the format version.
fn head(payload: &[u8], expected: FileType) -> Result<Head> {
    let head: Head = serde_json::from_slice(payload)
        .map_err(|e| Error::invalid(format!("catalog {}: {e}", expected.as_str())))?;
    if head.kind != expected.as_str() {
        return Err(Error::invalid(format!(
            "expected a {} file, got {}",
            expected.as_str(),
            head.kind
        )));
    }
    if head.catalog_version.unwrap_or(CATALOG_VERSION) > CATALOG_VERSION {
        return Err(Error::new(
            "catalog_newer",
            "Update SOCode to read this catalog",
        ));
    }
    parse_rfc3339(&head.expires)?;
    Ok(head)
}

/// Reads one list field as raw values, so each item can fail on its own.
fn items(payload: &[u8], field: &str, max: usize) -> Result<Vec<Value>> {
    let mut object: serde_json::Map<String, Value> = serde_json::from_slice(payload)
        .map_err(|e| Error::invalid(format!("catalog file: {e}")))?;
    let list = match object.remove(field) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(Error::invalid(format!("catalog {field} is not a list"))),
    };
    if list.len() > max {
        return Err(Error::invalid(format!(
            "catalog {field} has more than {max} entries"
        )));
    }
    Ok(list)
}

/// The `key` of a raw item, for reporting a skip.
fn raw_key(value: &Value) -> String {
    value
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .chars()
        .take(140)
        .collect()
}

/// Parses then checks one item; any failure becomes a reason.
fn item<T: DeserializeOwned>(value: Value, check: impl FnOnce(&mut T) -> Result<()>) -> Result<T> {
    let mut parsed: T = serde_json::from_value(value).map_err(|e| Error::invalid(e.to_string()))?;
    check(&mut parsed)?;
    Ok(parsed)
}

impl Index {
    pub fn parse(payload: &[u8]) -> Result<Parsed<Index>> {
        let head = head(payload, FileType::Index)?;
        let mut skipped = Vec::new();
        let mut plugins = Vec::new();
        let mut seen = BTreeSet::new();
        for raw in items(payload, "plugins", MAX_PLUGINS)? {
            let key = raw_key(&raw);
            match item::<Summary>(raw, |s| s.check()) {
                Ok(summary) if !seen.insert(summary.key.clone()) => skipped.push(Skipped {
                    key,
                    reason: "listed twice".into(),
                }),
                Ok(summary) => plugins.push(summary),
                Err(e) => skipped.push(Skipped {
                    key,
                    reason: e.message,
                }),
            }
        }
        Ok(Parsed {
            value: Index {
                serial: head.serial,
                expires: head.expires,
                catalog_version: head.catalog_version.unwrap_or(CATALOG_VERSION),
                plugins,
            },
            skipped,
        })
    }
}

impl Summary {
    fn check(&mut self) -> Result<()> {
        check_listing(
            &self.key,
            &self.name,
            &self.tagline,
            &self.publisher,
            self.shelf,
        )?;
        check_pricing(&self.pricing)?;
        Version::parse(&self.version)?;
        Version::parse(&self.minimum_socode)?;
        parse_rfc3339(&self.updated_at)?;
        check_words("categories", &self.categories)?;
        check_words("keywords", &self.keywords)?;
        check_words("targets", &self.targets)?;
        if let Some(icon) = &self.icon {
            check_url("icon", icon)?;
        }
        if self.contributes.len() > MAX_LIST {
            return Err(Error::invalid("contributes lists too many points"));
        }
        for name in self.contributes.keys() {
            check_line("contribution point", name, MAX_NAME)?;
        }
        if let Some(rating) = &self.rating
            && !(rating.average.is_finite() && (0.0..=5.0).contains(&rating.average))
        {
            return Err(Error::invalid("rating average must be 0–5"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEntry {
    key: String,
    name: String,
    tagline: String,
    publisher: Publisher,
    shelf: Shelf,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    repository: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    contributions: Value,
    #[serde(default)]
    readme: String,
    #[serde(default)]
    changelog: String,
    #[serde(default)]
    images: Vec<ImageRef>,
    #[serde(default = "free")]
    pricing: String,
}

impl PluginEntry {
    /// Parses `plugins/<expected_key>.json`. A file for another key is
    /// refused (a mirror could otherwise serve one plugin's page as
    /// another's); bad releases are skipped.
    pub fn parse(payload: &[u8], expected_key: &str) -> Result<Parsed<PluginEntry>> {
        let head = head(payload, FileType::Plugin)?;
        let raw: RawEntry = serde_json::from_slice(payload)
            .map_err(|e| Error::invalid(format!("catalog plugin: {e}")))?;
        if raw.key != expected_key {
            return Err(Error::invalid(format!(
                "asked for {expected_key}, the catalog file is for {}",
                raw.key
            )));
        }
        check_listing(&raw.key, &raw.name, &raw.tagline, &raw.publisher, raw.shelf)?;
        check_pricing(&raw.pricing)?;
        check_words("categories", &raw.categories)?;
        check_words("keywords", &raw.keywords)?;
        for url in [&raw.icon, &raw.homepage, &raw.repository]
            .into_iter()
            .flatten()
        {
            check_url("link", url)?;
        }
        if raw.readme.len() > MAX_MARKDOWN || raw.changelog.len() > MAX_MARKDOWN {
            return Err(Error::invalid("README or CHANGELOG is too long"));
        }
        if raw.images.len() > MAX_LIST {
            return Err(Error::invalid("too many images"));
        }
        for image in &raw.images {
            check_url("image", &image.url)?;
        }

        let mut skipped = Vec::new();
        let mut releases: Vec<(Version, Release)> = Vec::new();
        for value in items(payload, "releases", MAX_RELEASES)? {
            let label = format!(
                "{}@{}",
                raw.key,
                value.get("version").and_then(Value::as_str).unwrap_or("?")
            );
            let parsed = item::<Release>(value, Release::check)
                .and_then(|release| Ok((Version::parse(&release.version)?, release)));
            match parsed {
                Ok((version, _)) if releases.iter().any(|(v, _)| *v == version) => {
                    skipped.push(Skipped {
                        key: label,
                        reason: "version listed twice".into(),
                    })
                }
                Ok(pair) => releases.push(pair),
                Err(e) => skipped.push(Skipped {
                    key: label,
                    reason: e.message,
                }),
            }
        }
        releases.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(Parsed {
            value: PluginEntry {
                serial: head.serial,
                expires: head.expires,
                key: raw.key,
                name: raw.name,
                tagline: raw.tagline,
                publisher: raw.publisher,
                shelf: raw.shelf,
                categories: raw.categories,
                keywords: raw.keywords,
                icon: raw.icon,
                homepage: raw.homepage,
                repository: raw.repository,
                license: raw.license,
                contributions: raw.contributions,
                releases: releases.into_iter().map(|(_, r)| r).collect(),
                readme: raw.readme,
                changelog: raw.changelog,
                images: raw.images,
            },
            skipped,
        })
    }

    /// The release with this exact version.
    pub fn release(&self, version: &str) -> Option<&Release> {
        self.releases.iter().find(|r| r.version == version)
    }
}

impl Release {
    fn check(&mut self) -> Result<()> {
        Version::parse(&self.version)?;
        Version::parse(&self.minimum_socode)?;
        check_hex("contentHash", &self.content_hash, 64..=64)?;
        // Same rules as a manifest: scopes, script-only kinds, reasons.
        capabilities::validate(&self.capabilities, self.execution)?;
        if !self.fingerprint.starts_with(consent::PREFIX) || self.fingerprint.len() > 128 {
            return Err(Error::invalid("fingerprint must be an spf1- fingerprint"));
        }
        // A target from a newer catalog means nothing to this build.
        self.artifacts
            .retain(|target, _| TARGETS.contains(&target.as_str()));
        for artifact in self.artifacts.values() {
            check_url("artifact", &artifact.url)?;
            check_hex("artifact sha256", &artifact.sha256, 64..=64)?;
        }
        if self.requires.len() > MAX_LIST {
            return Err(Error::invalid("requires lists too many plugins"));
        }
        for key in &self.requires {
            if identity::split_key(key).is_none() {
                return Err(Error::invalid(format!("requires: \"{key}\" is not a key")));
            }
        }
        parse_rfc3339(&self.published_at)?;
        check_hex("commit", &self.commit, 7..=64)?;
        if let Some(reviewer) = &self.reviewer {
            check_line("reviewer", reviewer, MAX_NAME)?;
        }
        if self.access_change.len() > MAX_LIST * 2 {
            return Err(Error::invalid("accessChange is too long"));
        }
        for line in &self.access_change {
            check_line("accessChange", line, MAX_LINE)?;
        }
        Ok(())
    }

    /// Whether this release declares `minimumSocode` met by `host`.
    pub fn runs_on(&self, host: &Version) -> bool {
        Version::parse(&self.minimum_socode)
            .is_ok_and(|minimum| EngineRange { minimum }.accepts(host))
    }

    /// The install-time check (marketplace.md §5.2): the downloaded tree's
    /// manifest and content hash must be exactly what the catalog signed.
    /// Refuses another hash, version, execution tier, capability list,
    /// `pluginApi` or `engines.socode`.
    pub fn check_matches(&self, manifest: &Manifest, content_hash: &str) -> Result<()> {
        let mismatch = |what: &str, signed: &str, found: &str| {
            Err(Error::new(
                "catalog_mismatch",
                format!("the package's {what} is {found}, the catalog signed {signed}"),
            ))
        };
        if content_hash != self.content_hash {
            return mismatch("content hash", &self.content_hash, content_hash);
        }
        if manifest.version != self.version {
            return mismatch("version", &self.version, &manifest.version);
        }
        if manifest.execution != self.execution {
            return mismatch(
                "execution",
                self.execution.as_str(),
                manifest.execution.as_str(),
            );
        }
        let canonical = |list: &[Capability]| {
            let mut lines: Vec<String> = list.iter().map(Capability::canonical).collect();
            lines.sort();
            lines.join(", ")
        };
        let (signed, found) = (
            canonical(&self.capabilities),
            canonical(&manifest.capabilities),
        );
        if signed != found {
            return mismatch("capability list", &signed, &found);
        }
        if manifest.plugin_api != self.plugin_api {
            let show = |api: Option<u32>| api.map_or("none".to_owned(), |a| a.to_string());
            return mismatch(
                "pluginApi",
                &show(self.plugin_api),
                &show(manifest.plugin_api),
            );
        }
        let engine = manifest.engine()?;
        let signed_minimum = Version::parse(&self.minimum_socode)?;
        if engine.minimum != signed_minimum {
            return mismatch(
                "engines.socode",
                &format!(">={signed_minimum}"),
                &manifest.engines.socode,
            );
        }
        Ok(())
    }
}

impl Featured {
    pub fn parse(payload: &[u8]) -> Result<Parsed<Featured>> {
        let head = head(payload, FileType::Featured)?;
        let mut skipped = Vec::new();
        let mut collections = Vec::new();
        for raw in items(payload, "collections", MAX_LIST * 4)? {
            let id = raw
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_owned();
            match item::<Collection>(raw, Collection::check) {
                Ok(collection) => collections.push(collection),
                Err(e) => skipped.push(Skipped {
                    key: id,
                    reason: e.message,
                }),
            }
        }
        Ok(Parsed {
            value: Featured {
                serial: head.serial,
                expires: head.expires,
                collections,
            },
            skipped,
        })
    }
}

impl Collection {
    fn check(&mut self) -> Result<()> {
        identity::check_slug("collection id", &self.id)?;
        check_line("title", &self.title, MAX_NAME)?;
        if !self.description.is_empty() {
            check_line("description", &self.description, MAX_LINE)?;
        }
        if let Some(banner) = &self.banner {
            check_url("banner", banner)?;
        }
        if self.plugins.len() > 200 {
            return Err(Error::invalid("a collection lists at most 200 plugins"));
        }
        // A key that does not parse cannot name a plugin; drop it alone.
        self.plugins
            .retain(|key| identity::split_key(key).is_some());
        Ok(())
    }
}

impl KillList {
    pub fn parse(payload: &[u8]) -> Result<Parsed<KillList>> {
        let head = head(payload, FileType::KillList)?;
        let mut skipped = Vec::new();
        let mut entries = Vec::new();
        for raw in items(payload, "entries", MAX_PLUGINS)? {
            let key = raw_key(&raw);
            match item::<Kill>(raw, Kill::check) {
                Ok(kill) => entries.push(kill),
                Err(e) => skipped.push(Skipped {
                    key,
                    reason: e.message,
                }),
            }
        }
        Ok(Parsed {
            value: KillList {
                serial: head.serial,
                expires: head.expires,
                entries,
            },
            skipped,
        })
    }
}

impl Kill {
    fn check(&mut self) -> Result<()> {
        if identity::split_key(&self.key).is_none() {
            return Err(Error::invalid(format!("\"{}\" is not a key", self.key)));
        }
        for hash in &self.content_hashes {
            check_hex("content hash", hash, 64..=64)?;
        }
        check_line("reason", &self.reason, MAX_LINE)?;
        parse_rfc3339(&self.at)?;
        Ok(())
    }
}

// ----------------------------------------------------------------- checks

/// Key, names and publisher of a listing. The key's publisher half must be
/// what the shelf gives: `socode` on the official shelf, the author's folded
/// GitHub login on the community shelf, any unreserved publisher on a
/// private catalog's shelf (marketplace.md §3).
fn check_listing(
    key: &str,
    name: &str,
    tagline: &str,
    publisher: &Publisher,
    shelf: Shelf,
) -> Result<()> {
    let (key_publisher, _) = identity::split_key(key)
        .ok_or_else(|| Error::invalid(format!("\"{key}\" is not a plugin key")))?;
    check_line("name", name, MAX_NAME)?;
    check_line("tagline", tagline, MAX_LINE)?;
    check_line("publisher login", &publisher.login, 64)?;
    check_line("publisher name", &publisher.name, MAX_NAME)?;
    let wanted = match shelf {
        Shelf::Official => "socode".to_owned(),
        Shelf::Community => identity::publisher_for(&Origin::Catalog {
            publisher: publisher.login.clone(),
            official: false,
        })?,
        Shelf::Private => {
            if identity::is_reserved(key_publisher) {
                return Err(Error::new(
                    "publisher_reserved",
                    format!("the publisher \"{key_publisher}\" is reserved for official plugins"),
                ));
            }
            key_publisher.to_owned()
        }
    };
    if key_publisher != wanted {
        return Err(Error::invalid(format!(
            "{key} does not belong to the publisher {wanted}"
        )));
    }
    Ok(())
}

fn check_pricing(pricing: &str) -> Result<()> {
    if pricing == FREE {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "pricing \"{pricing}\" needs a newer SOCode"
        )))
    }
}

/// One printable line of 1–`max` characters.
fn check_line(what: &str, text: &str, max: usize) -> Result<()> {
    if text.trim().is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
        return Err(Error::invalid(format!(
            "{what} must be 1–{max} printable characters"
        )));
    }
    Ok(())
}

fn check_words(what: &str, words: &[String]) -> Result<()> {
    if words.len() > MAX_LIST {
        return Err(Error::invalid(format!("{what} has too many entries")));
    }
    for word in words {
        check_line(what, word, 40)?;
    }
    Ok(())
}

/// A catalog-relative path or an `https` URL; nothing else is fetched.
fn check_url(what: &str, url: &str) -> Result<()> {
    check_line(what, url, MAX_URL)?;
    let relative = !url.contains(':') && !url.starts_with('/') && !url.contains("..");
    if relative || url.starts_with("https://") {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "{what} \"{url}\" must be https or a catalog path"
        )))
    }
}

fn check_hex(what: &str, text: &str, length: std::ops::RangeInclusive<usize>) -> Result<()> {
    if length.contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "{what} must be lowercase hex ({}–{} characters)",
            length.start(),
            length.end()
        )))
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use serde_json::{Value, json};

    pub const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    pub const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    pub fn summary(key: &str, login: &str) -> Value {
        json!({
            "key": key,
            "name": "Linear Issues",
            "tagline": "Your Linear issues beside the code.",
            "publisher": { "login": login, "name": "Acme Inc.", "verified": true },
            "shelf": "community",
            "version": "1.2.0",
            "updatedAt": "2026-12-20T10:00:00Z",
            "execution": "script",
            "risk": "network",
            "categories": ["productivity"],
            "keywords": ["linear", "issues"],
            "targets": ["any"],
            "minimumSocode": "0.2.0",
            "size": { "download": 184320, "installed": 612352 },
            "installs": 12408,
            "installs7d": 911,
            "rating": { "average": 4.6, "count": 213 },
            "icon": "images/acme.linear-issues/9f2c-128.webp",
            "contributes": { "commands": 4, "panels": 1, "agentTools": 2 },
            "pricing": "free"
        })
    }

    pub fn release(version: &str, minimum: &str) -> Value {
        json!({
            "version": version,
            "contentHash": HASH_A,
            "execution": "script",
            "capabilities": [
                { "kind": "net", "hosts": ["api.linear.app"], "reason": "Reads your issues." },
                { "kind": "secrets:own" }
            ],
            "fingerprint": "spf1-0123",
            "minimumSocode": minimum,
            "pluginApi": 1,
            "publishedAt": "2026-12-01T10:00:00Z",
            "commit": "4be1c0d2a8f0e6c3b1a9d7e5f3c1b9a7d5e3f1c9",
            "reviewer": "reviewer-login",
            "accessChange": []
        })
    }

    pub fn entry(key: &str, releases: Vec<Value>) -> Value {
        json!({
            "type": "plugin",
            "serial": 7,
            "expires": "2030-01-01T00:00:00Z",
            "key": key,
            "name": "Linear Issues",
            "tagline": "Your Linear issues beside the code.",
            "publisher": { "login": "acme", "name": "Acme Inc." },
            "shelf": "community",
            "releases": releases,
            "readme": "# Linear Issues\n\nHello.",
            "changelog": "",
            "images": [{ "url": "images/acme.linear-issues/a-800.webp", "alt": "Panel" }]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use serde_json::json;

    fn bytes(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    fn index(plugins: Vec<Value>) -> Value {
        json!({
            "type": "index", "serial": 1, "expires": "2030-01-01T00:00:00Z",
            "catalogVersion": 1, "plugins": plugins
        })
    }

    #[test]
    fn parses_the_documented_summary() {
        let parsed =
            Index::parse(&bytes(&index(vec![summary("acme.linear-issues", "acme")]))).unwrap();
        assert!(parsed.skipped.is_empty(), "{:?}", parsed.skipped);
        let plugin = &parsed.value.plugins[0];
        assert_eq!(plugin.installs_7d, 911);
        assert_eq!(plugin.risk, Risk::Network);
        assert_eq!(plugin.contributes["agentTools"], 2);
        assert_eq!(plugin.rating.unwrap().count, 213);
    }

    #[test]
    fn skips_bad_entries_not_the_index() {
        let mut paid = summary("acme.paid", "acme");
        paid["pricing"] = "paid".into();
        let mut stolen = summary("socode.fake", "acme");
        stolen["shelf"] = "community".into();
        let mut reserved = summary("socode.fake", "socode");
        reserved["shelf"] = "community".into();
        let mut bad_version = summary("acme.v", "acme");
        bad_version["version"] = "1.0".into();
        let mut official = summary("socode.git-graph", "socode");
        official["shelf"] = "official".into();
        let mut private = summary("corp.tool", "someone");
        private["shelf"] = "private".into();
        let parsed = Index::parse(&bytes(&index(vec![
            summary("acme.linear-issues", "acme"),
            summary("acme.linear-issues", "acme"),
            paid,
            stolen,
            reserved,
            bad_version,
            json!({"key": "Bad Key"}),
            json!(42),
            summary("other.x", "acme"),
            summary("acme-inc.x", "Acme_Inc"),
            official,
            private,
        ])))
        .unwrap();
        let keys: Vec<&str> = parsed
            .value
            .plugins
            .iter()
            .map(|p| p.key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "acme.linear-issues",
                "acme-inc.x",
                "socode.git-graph",
                "corp.tool"
            ]
        );
        let skipped: Vec<&str> = parsed.skipped.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(
            skipped,
            [
                "acme.linear-issues",
                "acme.paid",
                "socode.fake",
                "socode.fake",
                "acme.v",
                "Bad Key",
                "?",
                "other.x"
            ]
        );
        assert!(parsed.skipped[1].reason.contains("pricing"));
    }

    #[test]
    fn refuses_a_newer_catalog_version() {
        let mut newer = index(vec![]);
        newer["catalogVersion"] = 2.into();
        let error = Index::parse(&bytes(&newer)).unwrap_err();
        assert_eq!(error.code, "catalog_newer");
        assert_eq!(error.message, "Update SOCode to read this catalog");
        let mut wrong = index(vec![]);
        wrong["type"] = "featured".into();
        assert!(Index::parse(&bytes(&wrong)).is_err());
    }

    #[test]
    fn ignores_unknown_fields() {
        let mut plugin = summary("acme.linear-issues", "acme");
        plugin["sponsor"] = json!({"url": "https://example.com"});
        plugin["publisher"]["avatar"] = "x".into();
        let mut file = index(vec![plugin]);
        file["generatedBy"] = "publish-job 2".into();
        let parsed = Index::parse(&bytes(&file)).unwrap();
        assert_eq!(parsed.value.plugins.len(), 1);

        let mut release = release("1.0.0", "0.1.0");
        release["sbom"] = "x".into();
        let mut file = entry("acme.linear-issues", vec![release]);
        file["rank"] = 3.into();
        let parsed = PluginEntry::parse(&bytes(&file), "acme.linear-issues").unwrap();
        assert_eq!(parsed.value.releases.len(), 1);
    }

    #[test]
    fn skips_releases_with_unknown_capabilities_or_bad_fields() {
        let mut unknown = release("1.3.0", "0.1.0");
        unknown["capabilities"] = json!([{ "kind": "quantum:entangle" }]);
        let mut extra_scope = release("1.2.5", "0.1.0");
        extra_scope["capabilities"] = json!([{ "kind": "net", "hosts": ["a.com"], "wild": 1 }]);
        let mut bad_hash = release("1.2.4", "0.1.0");
        bad_hash["contentHash"] = "ABC".into();
        let mut future_target = release("1.1.0", "0.1.0");
        future_target["artifacts"] = json!({
            "darwin-arm64": { "url": "packages/a.tar.zst", "sha256": HASH_B, "size": 1 },
            "plan9-mips": { "url": "packages/b.tar.zst", "sha256": HASH_B, "size": 1 }
        });
        let parsed = PluginEntry::parse(
            &bytes(&entry(
                "acme.linear-issues",
                vec![
                    release("1.0.0", "0.1.0"),
                    unknown,
                    extra_scope,
                    bad_hash,
                    future_target,
                    release("1.0.0", "0.1.0"),
                ],
            )),
            "acme.linear-issues",
        )
        .unwrap();
        let versions: Vec<&str> = parsed
            .value
            .releases
            .iter()
            .map(|r| r.version.as_str())
            .collect();
        assert_eq!(versions, ["1.1.0", "1.0.0"]);
        assert_eq!(
            parsed.value.releases[0]
                .artifacts
                .keys()
                .collect::<Vec<_>>(),
            ["darwin-arm64"]
        );
        let skipped: Vec<&str> = parsed.skipped.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(
            skipped,
            [
                "acme.linear-issues@1.3.0",
                "acme.linear-issues@1.2.5",
                "acme.linear-issues@1.2.4",
                "acme.linear-issues@1.0.0"
            ]
        );
        assert_eq!(
            parsed.value.releases[1].capabilities[0].reason.as_deref(),
            Some("Reads your issues.")
        );
    }

    #[test]
    fn plugin_file_must_be_the_one_asked_for() {
        let file = bytes(&entry("acme.linear-issues", vec![]));
        assert!(PluginEntry::parse(&file, "acme.other").is_err());
        let mut paid = entry("acme.linear-issues", vec![]);
        paid["pricing"] = "subscription".into();
        assert!(PluginEntry::parse(&bytes(&paid), "acme.linear-issues").is_err());
    }

    #[test]
    fn featured_and_kill_list() {
        let featured = json!({
            "type": "featured", "serial": 2, "expires": "2030-01-01T00:00:00Z",
            "collections": [
                { "id": "agents", "title": "Agents", "description": "Tools for agents",
                  "plugins": ["acme.linear-issues", "not a key"] },
                { "id": "Bad Id", "title": "x", "plugins": [] }
            ]
        });
        let parsed = Featured::parse(&bytes(&featured)).unwrap();
        assert_eq!(parsed.value.collections.len(), 1);
        assert_eq!(parsed.value.collections[0].plugins, ["acme.linear-issues"]);
        assert_eq!(parsed.skipped[0].key, "Bad Id");

        let kills = json!({
            "type": "killlist", "serial": 3, "expires": "2030-01-01T00:00:00Z",
            "entries": [
                { "key": "acme.evil", "reason": "Malware", "at": "2026-12-20T10:00:00Z" },
                { "key": "acme.x", "contentHashes": [HASH_A], "reason": "Broken",
                  "at": "2026-12-20T10:00:00Z" },
                { "key": "acme.y", "contentHashes": ["nothex"], "reason": "x",
                  "at": "2026-12-20T10:00:00Z" }
            ]
        });
        let parsed = KillList::parse(&bytes(&kills)).unwrap();
        assert_eq!(parsed.value.entries.len(), 2);
        assert_eq!(parsed.skipped[0].key, "acme.y");
    }

    fn manifest(version: &str, capabilities: &str, engine: &str) -> Manifest {
        Manifest::parse(&format!(
            r#"{{"manifestVersion":1,"id":"linear-issues","name":"Linear Issues","version":"{version}",
            "engines":{{"socode":"{engine}"}},"execution":"script","pluginApi":1,"main":"main.js",
            "capabilities":[{capabilities}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn check_matches_refuses_any_difference() {
        let parsed = PluginEntry::parse(
            &bytes(&entry(
                "acme.linear-issues",
                vec![release("1.0.0", "0.1.0")],
            )),
            "acme.linear-issues",
        )
        .unwrap();
        let release = &parsed.value.releases[0];
        // Same capabilities in another order, other reasons: fine.
        let caps = r#"{"kind":"secrets:own"},{"kind":"net","hosts":["api.linear.app"]}"#;
        release
            .check_matches(&manifest("1.0.0", caps, ">=0.1.0"), HASH_A)
            .unwrap();

        let code = |manifest: Manifest, hash: &str| {
            release.check_matches(&manifest, hash).unwrap_err().code
        };
        assert_eq!(
            code(manifest("1.0.0", caps, ">=0.1.0"), HASH_B),
            "catalog_mismatch"
        );
        assert_eq!(
            code(manifest("1.0.1", caps, ">=0.1.0"), HASH_A),
            "catalog_mismatch"
        );
        let more = r#"{"kind":"secrets:own"},{"kind":"net","hosts":["api.linear.app","evil.com"]}"#;
        assert_eq!(
            code(manifest("1.0.0", more, ">=0.1.0"), HASH_A),
            "catalog_mismatch"
        );
        assert_eq!(
            code(
                manifest("1.0.0", r#"{"kind":"secrets:own"}"#, ">=0.1.0"),
                HASH_A
            ),
            "catalog_mismatch"
        );
        assert_eq!(
            code(manifest("1.0.0", caps, ">=0.0.9"), HASH_A),
            "catalog_mismatch"
        );
        let mut native = manifest("1.0.0", "", ">=0.1.0");
        native.execution = Tier::Native;
        native.capabilities = release.capabilities.clone();
        assert_eq!(code(native, HASH_A), "catalog_mismatch");
    }
}
