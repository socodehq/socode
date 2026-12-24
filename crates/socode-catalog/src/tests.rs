use super::*;
use socode_plugins::catalog::{Compatibility, Host, select};

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 24 * 60 * 60;

/// A store repository with one theme, its catalog folder and keys.
struct Repo {
    dir: tempfile::TempDir,
    root_key: Vec<u8>,
    key: Vec<u8>,
}

impl Repo {
    fn new() -> Self {
        let (root_key, root_public) = new_key().unwrap();
        let (key, public) = new_key().unwrap();
        let repo = Self {
            dir: tempfile::tempdir().unwrap(),
            root_key,
            key,
        };
        let (serial, file) = make_root(&NewRoot {
            previous: None,
            root_keys: &[root_public],
            threshold: 1,
            catalog_keys: &[public],
            root_days: 365,
            catalog_days: 90,
            signers: std::slice::from_ref(&repo.root_key),
            now: NOW,
        })
        .unwrap();
        repo.write(&format!("catalog/roots/{serial}.json"), &file);
        repo.write("catalog/featured.json", br#"{"collections":[]}"#);
        repo.write("catalog/killlist.json", br#"{"entries":[]}"#);
        repo.theme("1.0.0", "#111111");
        repo
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn theme(&self, version: &str, color: &str) {
        let manifest = json!({
            "manifestVersion": 1, "id": "night", "name": "Night", "version": version,
            "license": "MIT", "icon": "icon.svg", "engines": { "socode": ">=0.1.0" },
            "execution": "data",
            "contributes": { "themes": [{ "id": "night", "title": "Night", "path": "night.json" }] },
        });
        self.write(
            "plugins/night/socode-plugin.json",
            manifest.to_string().as_bytes(),
        );
        self.write(
            "plugins/night/night.json",
            format!("{{\"c\":\"{color}\"}}").as_bytes(),
        );
        self.write("plugins/night/icon.svg", b"<svg/>");
        self.write(
            "plugins/night/store.json",
            br#"{"tagline":"A dark theme.","build":{"kind":"none"}}"#,
        );
        self.write(
            "plugins/night/README.md",
            "Night is a dark theme for the app, the editor and terminals. Pick it in Settings."
                .as_bytes(),
        );
        self.write(
            "plugins/night/CHANGELOG.md",
            format!("## {version}\n").as_bytes(),
        );
    }

    fn build(&self, out: &str, previous: Option<&str>, now: i64) -> Result<Report> {
        let previous = previous.map(|name| self.path(name));
        build(&Build {
            plugins: &self.path("plugins"),
            shelf: Shelf::Official,
            catalog: &self.path("catalog"),
            previous: previous.as_deref(),
            out: &self.path(out),
            key: &self.key,
            commit: "4be1c0d2a8f0e6c3b1a9d7e5f3c1b9a7d5e3f1c9",
            reviewer: None,
            verified: &[],
            counts: &Default::default(),
            now,
        })
    }

    fn entry(&self, out: &str) -> PluginEntry {
        let bytes = std::fs::read(self.path(out).join("plugins/socode.night.json")).unwrap();
        PluginEntry::parse(&signed::open(&bytes).unwrap().payload, "socode.night")
            .unwrap()
            .value
    }
}

#[test]
fn a_build_lists_packs_and_keeps_history() {
    let repo = Repo::new();
    let report = repo.build("one", None, NOW).unwrap();
    assert_eq!(report.released, ["socode.night@1.0.0"]);

    // Nothing changed: signed again, no new release, history kept.
    let again = repo.build("two", Some("one"), NOW + DAY).unwrap();
    assert!(again.released.is_empty() && again.serial > report.serial);

    repo.theme("1.1.0", "#222222");
    let third = repo.build("three", Some("two"), NOW + 2 * DAY).unwrap();
    assert_eq!(third.released, ["socode.night@1.1.0"]);
    let entry = repo.entry("three");
    let versions: Vec<&str> = entry.releases.iter().map(|r| r.version.as_str()).collect();
    assert_eq!(versions, ["1.1.0", "1.0.0"]);

    // The package is the release the entry signed.
    let release = &entry.releases[0];
    let name = format!(
        "three/packages/socode.night/{}.tar.zst",
        release.content_hash
    );
    let tree = repo.path("tree");
    package::unpack(&std::fs::read(repo.path(&name)).unwrap(), &tree).unwrap();
    assert!(!tree.join("store.json").exists());
    let manifest = Manifest::read(&tree).unwrap();
    let content_hash = hash::plugin_hash(&tree, &manifest).unwrap();
    release.check_matches(&manifest, &content_hash).unwrap();
    assert!(matches!(
        select(&entry, &Host::current(), &KillList::default()),
        Compatibility::Ok(r) if r.version == "1.1.0"
    ));
}

#[test]
fn changed_files_need_a_new_version_and_versions_only_grow() {
    let repo = Repo::new();
    repo.theme("1.1.0", "#111111");
    repo.build("one", None, NOW).unwrap();
    repo.theme("1.1.0", "#222222");
    let error = repo.build("two", Some("one"), NOW + DAY).unwrap_err();
    assert!(error.message.contains("raise the version"), "{error}");
    repo.theme("1.0.0", "#111111");
    let error = repo.build("three", Some("one"), NOW + DAY).unwrap_err();
    assert!(error.message.contains("older than the listed"), "{error}");
}

#[test]
fn a_removed_folder_is_unlisted() {
    let repo = Repo::new();
    repo.build("one", None, NOW).unwrap();
    std::fs::remove_dir_all(repo.path("plugins/night")).unwrap();
    let report = repo.build("two", Some("one"), NOW + DAY).unwrap();
    assert_eq!(report.unlisted, ["socode.night"]);
    assert_eq!(report.plugins, 0);
}

#[test]
fn history_from_storage_must_be_signed() {
    let repo = Repo::new();
    repo.build("one", None, NOW).unwrap();
    let path = repo.path("one/plugins/socode.night.json");
    let payload = signed::open(&std::fs::read(&path).unwrap())
        .unwrap()
        .payload;
    let (stranger, _) = new_key().unwrap();
    std::fs::write(&path, signed::seal(&payload, &[&stranger]).unwrap()).unwrap();
    let error = repo.build("two", Some("one"), NOW + DAY).unwrap_err();
    assert_eq!(error.code, "catalog_signature");
}

#[test]
fn only_a_key_the_root_names_and_keeps_signs() {
    let mut repo = Repo::new();
    let error = repo.build("late", None, NOW + 84 * DAY).unwrap_err();
    assert_eq!(error.code, "key_not_trusted", "expires within the week");
    repo.key = new_key().unwrap().0;
    let error = repo.build("other", None, NOW).unwrap_err();
    assert_eq!(error.code, "key_not_trusted");
}

#[test]
fn a_new_root_needs_the_old_keys() {
    let repo = Repo::new();
    let first = current_root(&repo.path("catalog")).unwrap();
    let (new_root, new_public) = new_key().unwrap();
    let make = |signers: &[Vec<u8>]| {
        make_root(&NewRoot {
            previous: Some(&first),
            root_keys: std::slice::from_ref(&new_public),
            threshold: 1,
            catalog_keys: &[],
            root_days: 365,
            catalog_days: 90,
            signers,
            now: NOW,
        })
    };
    assert!(make(std::slice::from_ref(&new_root)).is_err());
    assert!(make(std::slice::from_ref(&repo.root_key)).is_err());
    let (serial, file) = make(&[new_root.clone(), repo.root_key.clone()]).unwrap();
    assert_eq!(serial, 2);
    repo.write("catalog/roots/2.json", &file);
    assert_eq!(current_root(&repo.path("catalog")).unwrap().serial, 2);
}
