//! `store.json`: store-only data beside the manifest
//! (docs/native/plugins/marketplace.md §4.3), and the store lint every
//! catalog submission passes (§6.2).
//!
//! Nothing here is read by a running plugin, and `store.json` is not part of
//! consent: editing it never asks the user again. It does not ship either:
//! the publish job leaves it out of the package, so a new tagline needs no
//! new version.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::contributions::check_relative_path;
use crate::{Error, Manifest, Result, Tier};

pub const STORE_FILE: &str = "store.json";
pub const README_FILE: &str = "README.md";
pub const CHANGELOG_FILE: &str = "CHANGELOG.md";

const MAX_TAGLINE: usize = 80;
const MAX_MAINTAINERS: usize = 16;
const MAX_VIDEO_BYTES: u64 = 20 * 1024 * 1024;
const MAX_STORE_BYTES: u64 = 64 * 1024;

/// Licences a community plugin may use: OSI-approved, SPDX ids.
pub const LICENSES: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "MPL-2.0",
    "0BSD",
    "Unlicense",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
    "LGPL-3.0-only",
    "LGPL-3.0-or-later",
    "AGPL-3.0-only",
    "AGPL-3.0-or-later",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Store {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// One line under the name on cards and the plugin page.
    pub tagline: String,
    /// GitHub logins allowed to send releases besides the folder's owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub maintainers: Vec<String>,
    pub build: Build,
    /// Files and folders that ship, beside the manifest, README, CHANGELOG
    /// and licence. Empty ships the whole folder, which only a plugin
    /// without a build may do (sources and `node_modules` must not ship).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Video>,
    /// Where users ask for help: an `https` URL or a `mailto:` address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<String>,
    #[serde(default)]
    pub pricing: Pricing,
}

/// How the store's CI builds the plugin from its sources. Each kind has a
/// pinned CI image; the toolchain version is part of the reproducible build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Build {
    /// Shipped as written: themes, hand-written script modules, web pages
    /// without a bundler, single-file native programs with a `runtime`.
    None,
    /// `npm ci --ignore-scripts`, then `npm run <script>`.
    Npm {
        node: String,
        #[serde(default = "default_npm_script")]
        script: String,
    },
    Go {
        go: String,
    },
    Rust {
        rust: String,
    },
    Zig {
        zig: String,
    },
}

fn default_npm_script() -> String {
    "build".into()
}

impl Build {
    fn name(&self) -> &'static str {
        match self {
            Build::None => "none",
            Build::Npm { .. } => "npm",
            Build::Go { .. } => "go",
            Build::Rust { .. } => "rust",
            Build::Zig { .. } => "zig",
        }
    }

    /// Whether this build can produce a plugin of `tier`.
    fn fits(&self, tier: Tier) -> bool {
        match self {
            Build::None => true,
            Build::Npm { .. } => matches!(tier, Tier::Web | Tier::Script),
            Build::Go { .. } | Build::Rust { .. } | Build::Zig { .. } => tier == Tier::Native,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Video {
    /// MP4 or WebM, at most 20 MiB.
    pub path: String,
    /// PNG, JPEG or WebP shown before it plays.
    pub poster: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pricing {
    pub model: PricingModel,
}

/// Only `free` is accepted now; the field exists so paid plugins need no
/// format change (marketplace.md §14).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PricingModel {
    #[default]
    Free,
}

impl Store {
    pub fn parse(json: &str) -> Result<Self> {
        let store: Store = serde_json::from_str(json)
            .map_err(|error| Error::invalid(format!("{STORE_FILE}: {error}")))?;
        Ok(store)
    }

    /// Reads `store.json` from a plugin folder; `None` when there is none.
    pub fn read(root: &Path) -> Result<Option<Self>> {
        let path = root.join(STORE_FILE);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Error::invalid(format!("{STORE_FILE}: {error}"))),
        };
        if !meta.is_file() || meta.len() > MAX_STORE_BYTES {
            return Err(Error::invalid(format!(
                "{STORE_FILE} must be a regular file of at most 64 KiB"
            )));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|error| Error::invalid(format!("{STORE_FILE}: {error}")))?;
        Self::parse(&text).map(Some)
    }

    /// Checks the fields on their own and against the manifest.
    pub fn validate(&self, manifest: &Manifest) -> Result<()> {
        let tagline = self.tagline.trim();
        if tagline.is_empty()
            || tagline.chars().count() > MAX_TAGLINE
            || self.tagline.chars().any(char::is_control)
        {
            return Err(Error::invalid(format!(
                "tagline must be 1–{MAX_TAGLINE} characters on one line"
            )));
        }
        if self.maintainers.len() > MAX_MAINTAINERS {
            return Err(Error::invalid(format!(
                "at most {MAX_MAINTAINERS} maintainers"
            )));
        }
        for login in &self.maintainers {
            if !is_github_login(login) {
                return Err(Error::invalid(format!(
                    "maintainer \"{login}\" is not a GitHub login"
                )));
            }
        }
        self.validate_build(manifest.execution)?;
        for path in &self.files {
            check_relative_path(path)?;
        }
        if self.files.is_empty() && self.build != Build::None {
            return Err(Error::invalid(
                "a plugin with a build lists what ships in \"files\" (for example [\"dist\", \"images\"])",
            ));
        }
        if let Some(video) = &self.video {
            check_media(&video.path, &["mp4", "webm"], "video")?;
            check_media(
                &video.poster,
                &["png", "jpg", "jpeg", "webp"],
                "video poster",
            )?;
        }
        if let Some(support) = &self.support {
            let ok = (support.starts_with("https://") && support.len() > "https://".len())
                || (support.starts_with("mailto:") && support.contains('@'));
            if !ok {
                return Err(Error::invalid(
                    "support must be an https URL or a mailto: address",
                ));
            }
        }
        Ok(())
    }

    fn validate_build(&self, tier: Tier) -> Result<()> {
        if !self.build.fits(tier) {
            return Err(Error::invalid(format!(
                "a {} build cannot make a {} plugin",
                self.build.name(),
                tier.as_str()
            )));
        }
        let toolchain = match &self.build {
            Build::None => None,
            Build::Npm { node, script } => {
                if !is_script_name(script) {
                    return Err(Error::invalid(format!(
                        "npm script \"{script}\" must be letters, digits, '-', '_' or ':'"
                    )));
                }
                Some(("node", node))
            }
            Build::Go { go } => Some(("go", go)),
            Build::Rust { rust } => Some(("rust", rust)),
            Build::Zig { zig } => Some(("zig", zig)),
        };
        if let Some((name, version)) = toolchain
            && !is_toolchain_version(version)
        {
            return Err(Error::invalid(format!(
                "{name} must be a version like \"22\", \"1.23\" or \"1.85.0\""
            )));
        }
        Ok(())
    }

    /// Checks that the files `store.json` names exist and fit their limits.
    pub fn validate_files(&self, root: &Path) -> Result<()> {
        if let Some(video) = &self.video {
            let size = regular_file_size(root, &video.path)?;
            if size > MAX_VIDEO_BYTES {
                return Err(Error::invalid("the video must be at most 20 MiB"));
            }
            regular_file_size(root, &video.poster)?;
        }
        Ok(())
    }
}

/// Everything a catalog submission must meet beyond a valid manifest
/// (marketplace.md §6.2 "Store lint"). Returns every problem, not the first,
/// so CI can list them all in one comment and `plugin validate --store`
/// can print them together.
pub fn lint(root: &Path, manifest: &Manifest) -> Vec<String> {
    let mut problems = Vec::new();
    match Store::read(root) {
        Ok(Some(store)) => {
            if let Err(error) = store
                .validate(manifest)
                .and_then(|()| store.validate_files(root))
            {
                problems.push(error.to_string());
            }
        }
        Ok(None) => problems.push(format!("add a {STORE_FILE} (tagline and build)")),
        Err(error) => problems.push(error.to_string()),
    }

    match &manifest.icon {
        None => problems.push("add an icon (a 512×512 PNG or an SVG)".into()),
        Some(icon) => {
            let lower = icon.to_ascii_lowercase();
            if !(lower.ends_with(".png") || lower.ends_with(".svg")) {
                problems.push("the icon must be a PNG or an SVG".into());
            }
        }
    }
    let has_views = !manifest.contributes.modes.is_empty()
        || !manifest.contributes.panels.is_empty()
        || !manifest.contributes.custom_editors.is_empty();
    if has_views && manifest.screenshots.is_empty() {
        problems.push("a plugin with modes, panels or editors needs a screenshot".into());
    }

    match &manifest.license {
        Some(license) if LICENSES.contains(&license.as_str()) => {}
        Some(license) => problems.push(format!(
            "licence \"{license}\" is not accepted; use one of {}",
            LICENSES.join(", ")
        )),
        None => problems.push("set license to an OSI licence (for example MIT)".into()),
    }

    for capability in &manifest.capabilities {
        if capability
            .reason
            .as_deref()
            .is_none_or(|r| r.trim().is_empty())
        {
            problems.push(format!(
                "capability {} needs a reason (shown to users under its line)",
                capability.kind.name()
            ));
        }
    }

    // The declared SOCode floor must cover everything the plugin uses
    // (§12.1). Script bundles are scanned for host methods; components and
    // native plugins' calls come from the smoke test, which checks again.
    let mut methods = std::collections::BTreeSet::new();
    if manifest.execution == Tier::Script
        && let Some(main) = manifest.main_for_target(crate::manifest::current_target())
        && let Some(bundle) = read_text(root, main, 50 * 1024 * 1024)
    {
        methods = crate::compat::scan_script_methods(&bundle);
    }
    if let Err(error) =
        crate::compat::check_engine(manifest, &methods, &std::collections::BTreeSet::new())
    {
        problems.push(error.to_string());
    }

    match read_text(root, README_FILE, 1024 * 1024) {
        Some(readme) if readme.trim().len() >= 80 => {}
        Some(_) => problems.push(format!("{README_FILE} is too short to explain the plugin")),
        None => problems.push(format!("add a {README_FILE}")),
    }
    match read_text(root, CHANGELOG_FILE, 1024 * 1024) {
        Some(changelog) if changelog_has(&changelog, &manifest.version) => {}
        Some(_) => problems.push(format!(
            "{CHANGELOG_FILE} needs a \"## {}\" section",
            manifest.version
        )),
        None => problems.push(format!("add a {CHANGELOG_FILE}")),
    }
    problems
}

/// [`lint`] and what only the community shelf asks for: its programs are
/// built from the source a person reviewed, so none may come from elsewhere.
/// A pinned SHA-256 says which file is downloaded, not what it was built from.
pub fn lint_community(root: &Path, manifest: &Manifest) -> Vec<String> {
    let mut problems = lint(root, manifest);
    if !manifest.artifacts.is_empty() {
        problems.push(
            "remove \"artifacts\": community plugins cannot download programs; set \"build\" in store.json and CI builds them from your source"
                .into(),
        );
    }
    problems
}

/// Whether a changelog has a section for `version`: a line `## 1.2.0`,
/// `## 1.2.0 – 2026-12-20` or `## [1.2.0] - …`.
pub fn changelog_has(changelog: &str, version: &str) -> bool {
    changelog.lines().any(|line| {
        let Some(rest) = line.trim_end().strip_prefix("## ") else {
            return false;
        };
        let first = rest.split_whitespace().next().unwrap_or("");
        first.trim_start_matches('[').trim_end_matches(']') == version
    })
}

fn read_text(root: &Path, name: &str, max_bytes: u64) -> Option<String> {
    let path = root.join(name);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn check_media(path: &str, extensions: &[&str], what: &str) -> Result<()> {
    check_relative_path(path)?;
    let extension = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if !extensions.contains(&extension.as_str()) {
        return Err(Error::invalid(format!(
            "the {what} must be one of: {}",
            extensions.join(", ")
        )));
    }
    Ok(())
}

fn regular_file_size(root: &Path, relative: &str) -> Result<u64> {
    let meta = std::fs::symlink_metadata(root.join(relative)).map_err(|_| {
        Error::invalid(format!(
            "\"{relative}\" is named in {STORE_FILE} but missing"
        ))
    })?;
    if !meta.is_file() {
        return Err(Error::invalid(format!(
            "\"{relative}\" must be a regular file"
        )));
    }
    Ok(meta.len())
}

/// GitHub's login rule: 1–39 letters, digits or single inner dashes.
pub fn is_github_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn is_script_name(script: &str) -> bool {
    !script.is_empty()
        && script.len() <= 64
        && script
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
}

/// `22`, `1.23` or `1.85.0`: one to three numeric parts.
fn is_toolchain_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (1..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(execution: &str, extra: &str) -> Manifest {
        let main = match execution {
            "script" => r#""main": "dist/main.js", "pluginApi": 1,"#,
            _ => "",
        };
        Manifest::parse(&format!(
            r#"{{
              "manifestVersion": 1,
              "id": "linear-issues",
              "name": "Linear Issues",
              "version": "1.2.0",
              "engines": {{ "socode": ">=0.1.0" }},
              "execution": "{execution}",
              {main}
              {extra}
              "contributes": {{}}
            }}"#
        ))
        .unwrap()
    }

    const STORE: &str = r#"{
      "$schema": "https://socode.dev/schemas/socode-store-1.json",
      "tagline": "Your Linear issues beside the code.",
      "maintainers": ["acme", "jdoe"],
      "build": { "kind": "npm", "node": "22" },
      "files": ["dist", "images"],
      "support": "https://github.com/acme/linear-issues/issues",
      "pricing": { "model": "free" }
    }"#;

    #[test]
    fn parses_and_validates_a_store_file() {
        let store = Store::parse(STORE).unwrap();
        assert_eq!(
            store.build,
            Build::Npm {
                node: "22".into(),
                script: "build".into()
            }
        );
        assert_eq!(store.pricing.model, PricingModel::Free);
        store.validate(&manifest("script", "")).unwrap();
    }

    #[test]
    fn refuses_unknown_fields_and_paid_pricing() {
        assert!(Store::parse(r#"{"tagline":"x","build":{"kind":"none"},"price":3}"#).is_err());
        assert!(
            Store::parse(r#"{"tagline":"x","build":{"kind":"none"},"pricing":{"model":"paid"}}"#)
                .is_err()
        );
    }

    #[test]
    fn build_must_fit_the_tier() {
        let go = Store::parse(r#"{"tagline":"x","build":{"kind":"go","go":"1.23"}}"#).unwrap();
        let error = go.validate(&manifest("script", "")).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("a go build cannot make a script plugin")
        );
        let npm = Store::parse(r#"{"tagline":"x","build":{"kind":"npm","node":"lts"}}"#).unwrap();
        assert!(npm.validate(&manifest("script", "")).is_err());
        let none = Store::parse(r#"{"tagline":"x","build":{"kind":"none"}}"#).unwrap();
        none.validate(&manifest("data", "")).unwrap();
    }

    #[test]
    fn checks_tagline_maintainers_support_and_video() {
        let m = manifest("script", "");
        let mut store = Store::parse(STORE).unwrap();
        store.tagline = "x".repeat(81);
        assert!(store.validate(&m).is_err());
        store = Store::parse(STORE).unwrap();
        store.maintainers = vec!["-bad".into()];
        assert!(store.validate(&m).is_err());
        store = Store::parse(STORE).unwrap();
        store.support = Some("http://example.com".into());
        assert!(store.validate(&m).is_err());
        store.support = Some("mailto:help@example.com".into());
        store.validate(&m).unwrap();
        store.video = Some(Video {
            path: "images/demo.gif".into(),
            poster: "images/demo.png".into(),
        });
        assert!(store.validate(&m).is_err());
        store.video = Some(Video {
            path: "../demo.mp4".into(),
            poster: "images/demo.png".into(),
        });
        assert!(store.validate(&m).is_err());
    }

    #[test]
    fn lint_checks_the_socode_floor_against_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("dist")).unwrap();
        std::fs::write(
            dir.path().join("dist/main.js"),
            "export function activate(socode) { return socode.agents.usage({}); }",
        )
        .unwrap();
        let text = lint(dir.path(), &manifest("script", "")).join("\n");
        assert!(
            text.contains("`agents.usage`, added in SOCode 0.1.16"),
            "{text}"
        );
    }

    #[test]
    fn github_logins() {
        for ok in ["acme", "j-doe", "A1", &"a".repeat(39)] {
            assert!(is_github_login(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "a--b", "a_b", &"a".repeat(40)] {
            assert!(!is_github_login(bad), "{bad}");
        }
    }

    #[test]
    fn changelog_sections() {
        let log = "# Changelog\n\n## [1.2.0] - 2026-12-20\n- x\n\n## 1.1.0 – 2026-11-01\n";
        assert!(changelog_has(log, "1.2.0"));
        assert!(changelog_has(log, "1.1.0"));
        assert!(!changelog_has(log, "1.0.0"));
        assert!(!changelog_has("### 1.2.0", "1.2.0"));
    }

    #[test]
    fn lint_lists_every_problem_and_passes_a_complete_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bare = manifest("script", r#""capabilities": [{ "kind": "storage:own" }],"#);
        let problems = lint(root, &bare);
        let text = problems.join("\n");
        for expected in [
            "add a store.json",
            "add an icon",
            "set license",
            "capability storage:own needs a reason",
            "add a README.md",
            "add a CHANGELOG.md",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }

        std::fs::write(root.join(STORE_FILE), STORE).unwrap();
        std::fs::write(
            root.join(README_FILE),
            "Linear Issues shows your issues. ".repeat(4),
        )
        .unwrap();
        std::fs::write(
            root.join(CHANGELOG_FILE),
            "## 1.2.0 – 2026-12-20\n- First.\n",
        )
        .unwrap();
        let mut complete = manifest(
            "script",
            r#""license": "MIT", "icon": "images/icon.png",
               "capabilities": [{ "kind": "storage:own", "reason": "Keeps your filters." }],"#,
        );
        let floor = lint(root, &complete).join("\n");
        assert!(floor.contains("capability reason"), "{floor}");
        // Reasons ship in 0.1.22, so a store plugin needs that floor.
        complete.engines.socode = ">=0.1.22".into();
        assert_eq!(lint(root, &complete), Vec::<String>::new());
    }
}
