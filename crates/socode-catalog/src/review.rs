//! What the community repository's CI says about a pull request
//! (docs/native/plugins/marketplace.md §6.2): who may change which folder,
//! the store lint, what the new version may do, and what a reviewer should
//! look at. It reads files only and runs nothing of the plugin's.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use socode_plugins::capabilities::Kind;
use socode_plugins::catalog::types::Shelf;
use socode_plugins::catalog::{Index, PluginEntry, Risk, signed};
use socode_plugins::store::Store;
use socode_plugins::version::Version;
use socode_plugins::{Error, Result, Tier, compat, consent, hash, host_api};

use crate::access_change;
use crate::sources::Source;

/// A line this long in a source file was not written by hand.
const MINIFIED_LINE: usize = 5_000;
const MAX_TEXT: u64 = 4 * 1024 * 1024;

pub struct Request<'a> {
    /// `plugins/` of the pull request, built.
    pub plugins: &'a Path,
    /// `plugins/` of the branch it goes to: maintainers are read there, so
    /// a pull request cannot make its author one.
    pub base: &'a Path,
    /// The GitHub login that opened it.
    pub author: &'a str,
    /// Paths it changes, from the repository's root.
    pub changed: &'a [String],
    /// The published catalog: `index.json` and `plugins/<key>.json`.
    pub listed: &'a Path,
}

#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    /// Problems outside any one plugin.
    pub errors: Vec<String>,
    pub plugins: Vec<PluginReview>,
}

#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginReview {
    pub key: String,
    pub version: String,
    /// The version in the store now.
    pub listed: Option<String>,
    pub removed: bool,
    /// These stop the merge.
    pub errors: Vec<String>,
    /// These are for the reviewer to look at.
    pub notes: Vec<String>,
    pub access: Vec<String>,
    /// Access the listed version did not have.
    pub new_access: Vec<String>,
    pub risk: Option<Risk>,
}

impl Review {
    pub fn passed(&self) -> bool {
        self.errors.is_empty() && self.plugins.iter().all(|p| p.errors.is_empty())
    }

    /// The comment on the pull request. Everything a plugin wrote is in code
    /// spans, so it cannot mention people or draw anything.
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let list = |out: &mut String, title: &str, lines: &[String]| {
            if !lines.is_empty() {
                let _ = writeln!(out, "**{title}**\n");
                for line in lines.iter().flat_map(|l| l.lines()) {
                    let _ = writeln!(out, "- {}", code(line));
                }
                out.push('\n');
            }
        };
        list(&mut out, "Must be fixed", &self.errors);
        for plugin in &self.plugins {
            let change = match (&plugin.listed, plugin.removed) {
                (_, true) => "leaves the store".to_owned(),
                (Some(old), _) => format!("{} → {}", code(old), code(&plugin.version)),
                (None, _) => format!("new, {}", code(&plugin.version)),
            };
            let _ = writeln!(out, "### {} ({change})\n", code(&plugin.key));
            list(&mut out, "Must be fixed", &plugin.errors);
            list(&mut out, "New access", &plugin.new_access);
            list(&mut out, "Everything it may do", &plugin.access);
            list(&mut out, "For the reviewer", &plugin.notes);
        }
        if self.passed() {
            out.push_str("The automatic checks passed. A person reviews it next.\n");
        }
        out
    }
}

fn code(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '`' => '\'',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    format!("`{}`", clean.trim())
}

pub fn review(request: &Request<'_>) -> Result<Review> {
    let mut review = Review::default();
    let mut folders: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for path in request.changed {
        match path.split('/').collect::<Vec<_>>().as_slice() {
            ["plugins", login, id, rest @ ..] if !rest.is_empty() => folders
                .entry(((*login).to_owned(), (*id).to_owned()))
                .or_default()
                .push(rest.join("/")),
            _ => review.errors.push(format!(
                "{path}: a plugin's pull request changes only plugins/<your login>/<plugin id>/"
            )),
        }
    }
    let index = listed_index(request.listed)?;
    for ((login, id), files) in &folders {
        review
            .plugins
            .push(plugin(request, &index, login, id, files)?);
    }
    Ok(review)
}

fn plugin(
    request: &Request<'_>,
    index: &Index,
    login: &str,
    id: &str,
    files: &[String],
) -> Result<PluginReview> {
    let mut out = PluginReview {
        key: format!("{}.{id}", login.to_ascii_lowercase()),
        ..PluginReview::default()
    };
    if !may_change(request, login, id) {
        out.errors.push(format!(
            "plugins/{login}/{id} belongs to {login}; {} is not one of its maintainers",
            request.author
        ));
    }
    let folder = request.plugins.join(login).join(id);
    if !folder.exists() {
        out.removed = true;
        return Ok(out);
    }
    let source = match Source::read(&folder, id, login, Shelf::Community) {
        Ok(source) => source,
        Err(error) => {
            out.errors.push(error.message);
            return Ok(out);
        }
    };
    let manifest = &source.manifest;
    out.key.clone_from(&source.key);
    out.version.clone_from(&manifest.version);
    out.access = consent::access_lines(manifest);
    out.risk = Some(Risk::of(manifest));
    out.errors.extend(source.lint());
    names(&source, index, &mut out);
    committed(&folder, files, &mut out);

    let tree = match source.assemble() {
        Ok(tree) => tree,
        // The lint has said it.
        Err(_) => return Ok(out),
    };
    shipped(&source, tree.path(), &mut out);

    match listed_entry(request.listed, &source.key)? {
        None => out.new_access.clone_from(&out.access),
        Some(entry) => {
            let newest = entry
                .releases
                .iter()
                .filter_map(|r| Version::parse(&r.version).ok().map(|v| (v, r)))
                .max_by(|a, b| a.0.cmp(&b.0));
            if let Some((version, release)) = newest {
                out.listed = Some(release.version.clone());
                out.new_access = access_change(release, manifest);
                let ours = Version::parse(&manifest.version)?;
                if ours < version {
                    out.errors
                        .push(format!("version {ours} is older than the listed {version}"));
                } else if ours == version
                    && hash::plugin_hash(tree.path(), manifest)? != release.content_hash
                {
                    out.errors.push(format!(
                        "its files changed but its version is still {version}; raise the version"
                    ));
                }
            }
        }
    }
    Ok(out)
}

fn may_change(request: &Request<'_>, login: &str, id: &str) -> bool {
    login.eq_ignore_ascii_case(request.author)
        || Store::read(&request.base.join(login).join(id))
            .ok()
            .flatten()
            .is_some_and(|store| {
                store
                    .maintainers
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(request.author))
            })
}

/// Names that pass for SOCode's or for another plugin's.
fn names(source: &Source, index: &Index, out: &mut PluginReview) {
    let name = &source.manifest.name;
    if !name.is_ascii() {
        out.errors
            .push("the name must be plain English letters".into());
    }
    let ours = fold(name);
    let id = fold(&source.manifest.id);
    for word in ["socode", "official"] {
        let folded = fold(word);
        if ours.contains(&folded) || id.contains(&folded) {
            out.errors
                .push(format!("the name must not contain \"{word}\""));
        }
    }
    for other in &index.plugins {
        if other.key == source.key {
            continue;
        }
        let theirs = fold(&other.name);
        if theirs == ours {
            out.errors.push(format!(
                "its name is taken by {} ({})",
                other.key, other.name
            ));
        } else if ours.len().min(theirs.len()) >= 6 && distance(&ours, &theirs) <= 2 {
            out.notes.push(format!(
                "its name is close to {} ({})",
                other.key, other.name
            ));
        }
    }
}

/// Lowercase letters, with characters that look alike read as one.
fn fold(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| match c {
            '0' => 'o',
            '1' | 'l' => 'i',
            '3' => 'e',
            '5' => 's',
            c => c,
        })
        .collect()
}

/// Levenshtein distance.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (diagonal + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diagonal = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

/// The files the author committed: no programs, no secrets, readable.
fn committed(folder: &Path, files: &[String], out: &mut PluginReview) {
    for name in files {
        let path = folder.join(name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue; // deleted
        };
        if meta.is_symlink() {
            out.errors.push(format!("{name} is a link"));
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        if meta.len() > MAX_TEXT {
            out.notes
                .push(format!("{name} is large ({} MiB)", meta.len() >> 20));
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if is_program(&bytes) {
            out.errors.push(format!(
                "{name} is a compiled program; send its source, CI builds it"
            ));
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        if let Some(what) = secret(text) {
            // Not the secret itself: the comment is public.
            out.errors.push(format!("{name} seems to hold {what}"));
        }
        let is_code = [".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx"]
            .iter()
            .any(|e| name.ends_with(e));
        if is_code && text.lines().any(|line| line.len() > MINIFIED_LINE) {
            out.errors.push(format!(
                "{name} is minified; send the source and let CI build it"
            ));
        }
    }
}

fn is_program(bytes: &[u8]) -> bool {
    const MAGIC: &[&[u8]] = &[
        b"\x7fELF",
        b"\xcf\xfa\xed\xfe",
        b"\xce\xfa\xed\xfe",
        b"\xca\xfe\xba\xbe",
        b"MZ\x90\x00",
        b"\x00asm",
    ];
    MAGIC.iter().any(|magic| bytes.starts_with(magic))
}

fn secret(text: &str) -> Option<&'static str> {
    if text.contains("-----BEGIN ") && text.contains("PRIVATE KEY-----") {
        return Some("a private key");
    }
    // The prefix and how many token characters must follow it.
    const TOKENS: &[(&str, usize, &str)] = &[
        ("ghp_", 36, "a GitHub token"),
        ("gho_", 36, "a GitHub token"),
        ("github_pat_", 50, "a GitHub token"),
        ("sk-ant-", 40, "an Anthropic key"),
        ("AKIA", 16, "an AWS key"),
        ("xoxb-", 30, "a Slack token"),
        ("sk_live_", 20, "a Stripe key"),
    ];
    TOKENS.iter().find_map(|(prefix, length, what)| {
        text.match_indices(prefix)
            .any(|(at, _)| {
                text[at + prefix.len()..]
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    .count()
                    >= *length
            })
            .then_some(*what)
    })
}

/// What ships, against what the manifest declares.
fn shipped(source: &Source, tree: &Path, out: &mut PluginReview) {
    let manifest = &source.manifest;
    let mut text = String::new();
    if let Ok(files) = hash::list_files(tree, &hash::binary_paths(manifest)) {
        for file in files {
            let name = file.path.to_string();
            if [".js", ".mjs", ".html"].iter().any(|e| name.ends_with(e))
                && let Ok(more) = std::fs::read_to_string(tree.join(&name))
            {
                text.push_str(&more);
                text.push('\n');
            }
        }
    }
    for pattern in ["eval(", "new Function("] {
        if text.contains(pattern) {
            out.notes
                .push(format!("its code uses {pattern}…), which can hide code"));
        }
    }
    let declared: BTreeSet<&str> = manifest
        .capabilities
        .iter()
        .flat_map(|c| c.hosts.iter().map(String::as_str))
        .collect();
    let unknown: BTreeSet<String> = hosts(&text)
        .into_iter()
        .filter(|host| {
            !declared.iter().any(|d| {
                *d == host
                    || d.strip_prefix("*.")
                        .is_some_and(|rest| host.ends_with(&format!(".{rest}")))
            })
        })
        .collect();
    if !unknown.is_empty() {
        let shown: Vec<_> = unknown.iter().take(12).map(String::as_str).collect();
        out.notes.push(format!(
            "its code names addresses it does not declare: {}",
            shown.join(", ")
        ));
    }
    if manifest.execution != Tier::Script {
        return;
    }
    let has: BTreeSet<Kind> = manifest.capabilities.iter().map(|c| c.kind).collect();
    // Of several that would do, those it declares, else the narrowest.
    let used: BTreeSet<Kind> = compat::scan_script_methods(&text)
        .iter()
        .filter_map(|name| host_api::find(name))
        .flat_map(|method| {
            let enough: Vec<Kind> = method.capabilities().collect();
            match enough.iter().any(|kind| has.contains(kind)) {
                true => enough.into_iter().filter(|k| has.contains(k)).collect(),
                false => enough.into_iter().take(1).collect::<Vec<_>>(),
            }
        })
        .collect();
    for kind in used.difference(&has) {
        out.notes.push(format!(
            "its code names a method of {}, which it does not declare; the call would be denied",
            kind.name()
        ));
    }
    for kind in has.difference(&used) {
        // Events and hooks need capabilities no method has.
        if host_api::METHODS
            .iter()
            .any(|m| m.capabilities().any(|k| k == *kind))
        {
            out.notes
                .push(format!("{} is declared but seems unused", kind.name()));
        }
    }
}

fn hosts(text: &str) -> BTreeSet<String> {
    ["https://", "http://", "wss://", "ws://"]
        .iter()
        .flat_map(|scheme| {
            text.match_indices(scheme).map(|(at, _)| {
                text[at + scheme.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                    .collect::<String>()
                    .to_lowercase()
            })
        })
        .filter(|host| host.contains('.') && host != "www.w3.org")
        .collect()
}

fn payload(path: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).map_err(|e| Error::io(path.display(), e))?;
    Ok(signed::open(&bytes)?.payload)
}

/// Read without checking its signature: the review only compares against
/// it, and the publish job checks what it signs again.
fn listed_index(listed: &Path) -> Result<Index> {
    Ok(Index::parse(&payload(&listed.join("index.json"))?)?.value)
}

fn listed_entry(listed: &Path, key: &str) -> Result<Option<PluginEntry>> {
    let path = listed.join("plugins").join(format!("{key}.json"));
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(PluginEntry::parse(&payload(&path)?, key)?.value))
}
