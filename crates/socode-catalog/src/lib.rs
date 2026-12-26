//! Builds the signed plugin catalog (docs/native/plugins/marketplace.md §5):
//! packages, plugin entries, the index, the featured list and the kill list,
//! in the folder layout `plugins.socode.dev/v1/` serves.
//!
//! The build is a pure function of the plugin folders, the catalog folder
//! (`roots/`, `featured.json`, `killlist.json`), the entries published
//! before, the signing key and the time. It ends by reading its own output
//! the way the app does, so a catalog the app would refuse is never
//! uploaded.

mod keys;
pub mod review;
mod sources;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use socode_plugins::capabilities::Capability;
use socode_plugins::catalog::trust::TrustState;
use socode_plugins::catalog::types::{ArtifactRef, Publisher, Rating, Shelf, Size};
use socode_plugins::catalog::{Featured, Index};
use socode_plugins::catalog::{
    FileType, KillList, PluginEntry, Release, Risk, Root, file_identity, signed,
};
use socode_plugins::contributions::Point;
use socode_plugins::lockfile::{format_rfc3339, parse_rfc3339};
use socode_plugins::version::Version;
use socode_plugins::{Error, Manifest, Result, consent, hash, package};

pub use keys::{NewRoot, decode_private, encode_private, make_root, new_key};
pub use sources::{Source, find};

/// How long a signed file is valid. A daily run signs everything again, so
/// a mirror can hold an old catalog back for a week at most.
pub const VALID_SECONDS: i64 = 7 * 24 * 60 * 60;

/// What a build works from.
pub struct Build<'a> {
    /// The shelves built now. A shelf left out keeps every entry it
    /// published before, also those it unlisted, so a publish gives both.
    pub shelves: &'a [ShelfSources<'a>],
    /// Holds `roots/<serial>.json`, `featured.json` and `killlist.json`.
    pub catalog: &'a Path,
    /// The catalog published before (its `plugins/*.json`), for release
    /// history and for the other shelf's plugins.
    pub previous: Option<&'a Path>,
    /// Where the catalog is written; must be empty or missing.
    pub out: &'a Path,
    /// The catalog key (PKCS#8).
    pub key: &'a [u8],
    pub reviewer: Option<&'a str>,
    /// GitHub logins with the Verified badge.
    pub verified: &'a [String],
    /// Installs by plugin key, as the store's Worker counted them
    /// (marketplace.md §8.3); a plugin without an entry shows none.
    pub counts: &'a BTreeMap<String, Counts>,
    pub now: i64,
}

/// One store repository's plugins.
#[derive(Debug, Clone, Copy)]
pub struct ShelfSources<'a> {
    pub shelf: Shelf,
    /// `plugins/<id>/` (official) or `plugins/<login>/<id>/` (community).
    pub plugins: &'a Path,
    /// The commit of the repository being published.
    pub commit: &'a str,
}

/// `GET /v1/counts.json`'s numbers for one plugin.
#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct Counts {
    #[serde(default)]
    pub installs: u64,
    #[serde(default)]
    pub installs7d: u64,
    /// Macs that had it on, on the best day of the last seven.
    #[serde(default)]
    pub active: u64,
    #[serde(default)]
    pub rating: Option<Rating>,
}

/// What a build did, printed by the command.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub serial: u64,
    pub plugins: usize,
    /// `key@version` of releases that were not in the catalog before.
    pub released: Vec<String>,
    /// Keys the built shelves listed before and no longer have.
    pub unlisted: Vec<String>,
    /// Community plugins that could not be packed, with the reason. Their
    /// listed release stays; a stranger's plugin must not stop the signing.
    pub failed: Vec<String>,
}

/// A plugin entry as its file says it. `PluginEntry` is the reading side;
/// this keeps fields a newer build may have written.
type Entry = serde_json::Map<String, Value>;

pub fn build(build: &Build<'_>) -> Result<Report> {
    let out = Output::new(build.out)?;
    let root = current_root(build.catalog)?;
    check_key(&root, build.key, build.now)?;

    let mut entries = previous_entries(build.previous, &root)?;
    let mut serial = u64::try_from(build.now).unwrap_or(0);
    for entry in entries.values() {
        let before = entry.get("serial").and_then(Value::as_u64).unwrap_or(0);
        serial = serial.max(before + 1);
    }

    let mut report = Report {
        serial,
        ..Report::default()
    };
    let mut problems = Vec::new();
    let mut summaries: BTreeMap<String, Value> = BTreeMap::new();
    for from in build.shelves {
        let sources = find(from.plugins, from.shelf)?;
        for source in &sources {
            match publish(build, from, source, entries.get(&source.key), &out) {
                Ok(published) => {
                    if published.new {
                        report
                            .released
                            .push(format!("{}@{}", source.key, published.version));
                    }
                    entries.insert(source.key.clone(), published.entry);
                }
                Err(error) => {
                    let line = format!("{}: {}", source.key, error.message);
                    if from.shelf == Shelf::Community {
                        report.failed.push(line);
                    } else {
                        problems.push(line);
                    }
                }
            }
        }
        // A folder that went away takes its plugin off the list. Its file
        // stays where it is served, so installed copies keep working.
        let shelf = serde_json::to_value(from.shelf).unwrap_or_default();
        entries.retain(|key, entry| {
            let keep = entry.get("shelf") != Some(&shelf)
                || sources.iter().any(|source| source.key == *key);
            if !keep {
                report.unlisted.push(key.clone());
            }
            keep
        });
    }
    if !problems.is_empty() {
        return Err(Error::new("plugins_invalid", problems.join("\n")));
    }

    let expires = format_rfc3339(build.now + VALID_SECONDS);
    let head = |kind: FileType, mut value: Value| {
        value["type"] = json!(kind.as_str());
        value["serial"] = json!(serial);
        value["expires"] = json!(expires);
        value
    };
    let sign = |value: &Value| -> Result<Vec<u8>> {
        let payload = serde_json::to_vec(value).map_err(|e| Error::new("io", e.to_string()))?;
        signed::seal(&payload, &[build.key])
    };
    for (key, entry) in &mut entries {
        let summary = entry
            .remove("summary")
            .ok_or_else(|| Error::invalid(format!("{key} has no summary")))?;
        // Only the index carries numbers: they change without a release.
        let mut listed = summary.clone();
        if let Some(counts) = build.counts.get(key) {
            listed["installs"] = json!(counts.installs);
            listed["installs7d"] = json!(counts.installs7d);
            listed["active"] = json!(counts.active);
            if let Some(rating) = counts.rating {
                listed["rating"] = json!(rating);
            }
        }
        summaries.insert(key.clone(), listed);
        let mut value = head(FileType::Plugin, Value::Object(entry.clone()));
        // Kept in the file so the next build lists plugins it does not have
        // the sources of; the app ignores it.
        value["summary"] = summary;
        out.write(&format!("plugins/{key}.json"), &sign(&value)?)?;
    }
    report.plugins = summaries.len();
    let index = head(
        FileType::Index,
        json!({ "catalogVersion": 1, "plugins": summaries.values().collect::<Vec<_>>() }),
    );
    out.write("index.json", &sign(&index)?)?;
    for (kind, name) in [
        (FileType::Featured, "featured.json"),
        (FileType::KillList, "killlist.json"),
    ] {
        let value = head(kind, read_json(&build.catalog.join(name))?);
        out.write(name, &sign(&value)?)?;
    }
    copy_roots(build.catalog, &out)?;
    check_output(build, &summaries)?;
    Ok(report)
}

struct Published {
    entry: Entry,
    version: String,
    new: bool,
}

/// Packs one plugin and adds its release to `before`.
fn publish(
    build: &Build<'_>,
    from: &ShelfSources<'_>,
    source: &Source,
    before: Option<&Entry>,
    out: &Output,
) -> Result<Published> {
    let problems = source.lint();
    if !problems.is_empty() {
        return Err(Error::invalid(problems.join("; ")));
    }
    let tree = source.assemble()?;
    let manifest = &source.manifest;
    let key = &source.key;
    let content_hash = hash::plugin_hash(tree.path(), manifest)?;
    let version = Version::parse(&manifest.version)?;
    let mut releases: Vec<Release> = match before.and_then(|entry| entry.get("releases")) {
        Some(list) => serde_json::from_value(list.clone())
            .map_err(|e| Error::invalid(format!("its published releases: {e}")))?,
        None => Vec::new(),
    };
    let newest = releases
        .iter()
        .filter_map(|r| Version::parse(&r.version).ok().map(|v| (v, r)))
        .max_by(|a, b| a.0.cmp(&b.0));
    let mut new = true;
    if let Some((listed, release)) = &newest {
        if version < *listed {
            return Err(Error::invalid(format!(
                "version {version} is older than the listed {listed}"
            )));
        }
        if version == *listed {
            if release.content_hash != content_hash {
                return Err(Error::invalid(format!(
                    "its files changed but its version is still {version}; raise the version"
                )));
            }
            new = false;
        }
    }

    let size = if new {
        let packed = package::pack(tree.path(), manifest)?;
        let size = Size {
            download: packed.len() as u64,
            installed: hash::list_files(tree.path(), &hash::binary_paths(manifest))?
                .iter()
                .map(|file| file.size)
                .sum(),
        };
        let access_change = match &newest {
            Some((_, release)) => access_change(release, manifest),
            None => Vec::new(),
        };
        let skills = socode_plugins::install::skill_hashes(tree.path(), manifest)?;
        releases.insert(
            0,
            Release {
                version: manifest.version.clone(),
                content_hash: content_hash.clone(),
                execution: manifest.execution,
                capabilities: manifest.capabilities.clone(),
                fingerprint: consent::fingerprint(
                    manifest,
                    &consent::Context {
                        content_hash: Some(&content_hash),
                        dev_path: None,
                        skill_hashes: &skills,
                    },
                ),
                artifacts: manifest
                    .artifacts
                    .iter()
                    .map(|(target, a)| {
                        let artifact = ArtifactRef {
                            url: a.url.clone(),
                            sha256: a.sha256.clone(),
                            size: a.size,
                        };
                        (target.clone(), artifact)
                    })
                    .collect(),
                size: Some(size),
                minimum_socode: manifest.engine()?.minimum.to_string(),
                plugin_api: manifest.plugin_api,
                requires: manifest.requires.clone(),
                published_at: format_rfc3339(build.now),
                commit: from.commit.to_owned(),
                reviewer: build.reviewer.map(str::to_owned),
                access_change,
            },
        );
        out.write(&format!("packages/{key}/{content_hash}.tar.zst"), &packed)?;
        size
    } else {
        releases[0].size.unwrap_or(Size {
            download: 0,
            installed: 0,
        })
    };

    let image = |path: &str| -> Result<String> {
        let file = tree.path().join(path);
        let bytes = std::fs::read(&file).map_err(|e| Error::io(file.display(), e))?;
        let extension = path.rsplit('.').next().unwrap_or("png").to_lowercase();
        let name = &hash::sha256_hex(&bytes)[..16];
        let url = format!("images/{key}/{name}.{extension}");
        out.write(&url, &bytes)?;
        Ok(url)
    };
    let icon = manifest.icon.as_deref().map(&image).transpose()?;
    let images = manifest
        .screenshots
        .iter()
        .map(|shot| {
            Ok(json!({ "url": image(&shot.path)?, "alt": shot.alt, "caption": shot.caption }))
        })
        .collect::<Result<Vec<_>>>()?;

    let publisher = Publisher {
        login: source.login.clone(),
        name: manifest
            .author
            .as_ref()
            .map_or_else(|| source.login.clone(), |author| author.name.clone()),
        verified: build
            .verified
            .iter()
            .any(|login| login.eq_ignore_ascii_case(&source.login)),
    };
    let contributes: BTreeMap<&str, usize> = Point::ALL
        .iter()
        .map(|point| (point.policy().key, manifest.contributes.count(*point)))
        .filter(|(_, count)| *count > 0)
        .collect();
    let targets: Vec<&str> = match &manifest.main {
        Some(socode_plugins::manifest::Main::Targets(targets)) => {
            targets.keys().map(String::as_str).collect()
        }
        _ => vec!["any"],
    };
    let listing = json!({
        "key": key,
        "name": manifest.name,
        "tagline": source.store.tagline.trim(),
        "publisher": publisher,
        "shelf": from.shelf,
        "categories": manifest.categories,
        "keywords": manifest.keywords,
        "icon": icon,
        "pricing": "free",
    });
    let mut summary = listing.clone();
    summary["version"] = json!(manifest.version);
    summary["updatedAt"] = json!(releases[0].published_at);
    summary["execution"] = json!(manifest.execution);
    summary["risk"] = json!(Risk::of(manifest));
    summary["targets"] = json!(targets);
    summary["minimumSocode"] = json!(releases[0].minimum_socode);
    summary["size"] = json!(size);
    summary["contributes"] = json!(contributes);

    let mut entry = listing;
    entry["homepage"] = json!(manifest.homepage);
    entry["repository"] = json!(manifest.repository);
    entry["support"] = json!(source.store.support);
    entry["license"] = json!(manifest.license);
    entry["maintainers"] = json!(source.store.maintainers);
    entry["contributions"] = json!(manifest.contributes);
    entry["releases"] = json!(releases);
    entry["readme"] = json!(source.text("README.md")?);
    entry["changelog"] = json!(source.text("CHANGELOG.md")?);
    entry["images"] = json!(images);
    entry["summary"] = summary;
    let Value::Object(entry) = entry else {
        unreachable!("json! built an object");
    };
    Ok(Published {
        entry,
        version: manifest.version.clone(),
        new,
    })
}

/// What the new release adds to the listed one, from what the catalog kept
/// of it: its tier and capabilities. Contributions are compared by the app
/// at install, which has both manifests.
fn access_change(before: &Release, manifest: &Manifest) -> Vec<String> {
    let old: Vec<String> = before
        .capabilities
        .iter()
        .map(Capability::canonical)
        .collect();
    let mut change = Vec::new();
    if manifest.execution > before.execution {
        change.push(manifest.execution.consent_text().to_owned());
    }
    let mut only_new = manifest.clone();
    only_new
        .capabilities
        .retain(|capability| !old.contains(&capability.canonical()));
    // The first line is the tier, handled above; the environment is not
    // known for the old release, so it is always shown.
    change.extend(consent::access_lines(&only_new).into_iter().skip(1));
    change
}

fn read_json(path: &Path) -> Result<Value> {
    let bytes = std::fs::read(path).map_err(|e| Error::io(path.display(), e))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
    if !value.is_object() {
        return Err(Error::invalid(format!(
            "{} is not an object",
            path.display()
        )));
    }
    Ok(value)
}

/// `roots/<serial>.json` files, oldest first.
fn root_files(catalog: &Path) -> Result<Vec<(u64, PathBuf)>> {
    let dir = catalog.join("roots");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let path = entry.map_err(|e| Error::io(dir.display(), e))?.path();
        let serial = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|serial| serial.parse::<u64>().ok());
        if let Some(serial) = serial {
            files.push((serial, path));
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(Error::invalid(format!(
            "{} has no roots; make one with \"socode-catalog root\"",
            dir.display()
        )));
    }
    Ok(files)
}

/// The newest root, after checking the whole chain the way a fresh app
/// walks it. The first root is trusted because the repository holds it;
/// apps check it against the keys built into them.
fn chain(catalog: &Path) -> Result<TrustState> {
    let mut trust: Option<TrustState> = None;
    for (serial, path) in root_files(catalog)? {
        let bytes = std::fs::read(&path).map_err(|e| Error::io(path.display(), e))?;
        let wrong = |e: Error| Error::new(e.code, format!("{}: {}", path.display(), e.message));
        let root = match &mut trust {
            Some(trust) => {
                let expected = trust.root.serial + 1;
                if serial != expected {
                    return Err(Error::invalid(format!("roots/{expected}.json is missing")));
                }
                trust.update_root(&bytes).map_err(wrong)?;
                &trust.root
            }
            None => {
                let own = Root::parse(&signed::open(&bytes).map_err(wrong)?.payload)
                    .map_err(wrong)?
                    .root_public_keys();
                &trust
                    .insert(TrustState::bootstrap(&bytes, &own).map_err(wrong)?)
                    .root
            }
        };
        if root.serial != serial {
            return Err(Error::invalid(format!(
                "{} holds root {}",
                path.display(),
                root.serial
            )));
        }
    }
    trust.ok_or_else(|| Error::invalid("no roots"))
}

fn current_root(catalog: &Path) -> Result<Root> {
    chain(catalog).map(|trust| trust.root)
}

fn check_key(root: &Root, key: &[u8], now: i64) -> Result<()> {
    if parse_rfc3339(&root.expires)? <= now + VALID_SECONDS {
        return Err(Error::new(
            "root_expiring",
            format!("the root expires at {}; make a new one first", root.expires),
        ));
    }
    let public = signed::public_key_of(key)?;
    // Valid for as long as the files signed with it.
    if root
        .catalog_public_keys(now + VALID_SECONDS)
        .contains(&public)
    {
        return Ok(());
    }
    Err(Error::new(
        "key_not_trusted",
        format!(
            "the newest root does not name catalog key {}, or it expires within a week",
            public.key_id()
        ),
    ))
}

/// The entries published before. Each must be signed by a catalog key some
/// root named: release history comes back from storage, and signing it
/// again unchecked would launder whatever someone put there.
fn previous_entries(previous: Option<&Path>, root: &Root) -> Result<BTreeMap<String, Entry>> {
    let mut entries = BTreeMap::new();
    let Some(dir) = previous
        .map(|dir| dir.join("plugins"))
        .filter(|d| d.is_dir())
    else {
        return Ok(entries);
    };
    let keys = root.catalog_public_keys(i64::MIN);
    for file in std::fs::read_dir(&dir).map_err(|e| Error::io(dir.display(), e))? {
        let path = file.map_err(|e| Error::io(dir.display(), e))?.path();
        let Some(key) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".json"))
        else {
            continue;
        };
        let bytes = std::fs::read(&path).map_err(|e| Error::io(path.display(), e))?;
        let file = signed::open(&bytes)?;
        if file.kind != FileType::Plugin || file.signers(&keys).is_empty() {
            return Err(Error::new(
                "catalog_signature",
                format!("the published entry of {key} is not signed by a catalog key"),
            ));
        }
        PluginEntry::parse(&file.payload, key)?;
        let entry: Entry = serde_json::from_slice(&file.payload)
            .map_err(|e| Error::invalid(format!("{key}: {e}")))?;
        entries.insert(key.to_owned(), entry);
    }
    Ok(entries)
}

fn copy_roots(catalog: &Path, out: &Output) -> Result<()> {
    let files = root_files(catalog)?;
    for (serial, path) in &files {
        let bytes = std::fs::read(path).map_err(|e| Error::io(path.display(), e))?;
        out.write(&format!("roots/{serial}.json"), &bytes)?;
        if Some((serial, path)) == files.last().map(|(s, p)| (s, p)) {
            out.write("root.json", &bytes)?;
        }
    }
    Ok(())
}

/// Reads the output the way the app will: signatures, expiry, and not one
/// entry skipped.
fn check_output(build: &Build<'_>, summaries: &BTreeMap<String, Value>) -> Result<()> {
    let mut trust = chain(build.catalog)?;
    let mut open = |name: &str, kind: FileType, key: Option<&str>| {
        let path = build.out.join(name);
        let bytes = std::fs::read(&path).map_err(|e| Error::io(path.display(), e))?;
        trust.open(&file_identity(kind, key), &bytes, kind, build.now)
    };
    let mut skipped = Vec::new();
    let index = Index::parse(&open("index.json", FileType::Index, None)?)?;
    skipped.extend(index.skipped);
    skipped.extend(Featured::parse(&open("featured.json", FileType::Featured, None)?)?.skipped);
    skipped.extend(KillList::parse(&open("killlist.json", FileType::KillList, None)?)?.skipped);
    for key in summaries.keys() {
        let name = format!("plugins/{key}.json");
        let payload = open(&name, FileType::Plugin, Some(key))?;
        skipped.extend(PluginEntry::parse(&payload, key)?.skipped);
    }
    if skipped.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = skipped
        .iter()
        .map(|s| format!("{}: {}", s.key, s.reason))
        .collect();
    Err(Error::new(
        "catalog_invalid",
        format!("the app would skip:\n{}", lines.join("\n")),
    ))
}

struct Output(PathBuf);

impl Output {
    fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir.display(), e))?;
        let mut entries = std::fs::read_dir(dir).map_err(|e| Error::io(dir.display(), e))?;
        if entries.next().is_some() {
            return Err(Error::invalid(format!("{} is not empty", dir.display())));
        }
        Ok(Self(dir.to_owned()))
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
        }
        std::fs::write(&path, bytes).map_err(|e| Error::io(path.display(), e))
    }
}

#[cfg(test)]
mod tests;
