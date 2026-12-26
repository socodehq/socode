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
        self.theme_in("plugins/night", version, color);
    }

    fn theme_in(&self, folder: &str, version: &str, color: &str) {
        let manifest = json!({
            "manifestVersion": 1, "id": "night", "name": "Night", "version": version,
            "license": "MIT", "icon": "icon.svg", "engines": { "socode": ">=0.1.0" },
            "execution": "data",
            "contributes": { "themes": [{ "id": "night", "title": "Night", "path": "night.json" }] },
        });
        self.write(
            &format!("{folder}/socode-plugin.json"),
            manifest.to_string().as_bytes(),
        );
        self.write(
            &format!("{folder}/night.json"),
            format!("{{\"c\":\"{color}\"}}").as_bytes(),
        );
        self.write(&format!("{folder}/icon.svg"), b"<svg/>");
        self.write(
            &format!("{folder}/store.json"),
            br#"{"tagline":"A dark theme.","build":{"kind":"none"}}"#,
        );
        self.write(
            &format!("{folder}/README.md"),
            "Night is a dark theme for the app, the editor and terminals. Pick it in Settings."
                .as_bytes(),
        );
        self.write(
            &format!("{folder}/CHANGELOG.md"),
            format!("## {version}\n").as_bytes(),
        );
    }

    fn build(&self, out: &str, previous: Option<&str>, now: i64) -> Result<Report> {
        let previous = previous.map(|name| self.path(name));
        let commit = "4be1c0d2a8f0e6c3b1a9d7e5f3c1b9a7d5e3f1c9";
        let (official, community) = (self.path("plugins"), self.path("community"));
        let mut shelves = vec![ShelfSources {
            shelf: Shelf::Official,
            plugins: &official,
            commit,
        }];
        if community.is_dir() {
            shelves.push(ShelfSources {
                shelf: Shelf::Community,
                plugins: &community,
                commit,
            });
        }
        build(&Build {
            shelves: &shelves,
            catalog: &self.path("catalog"),
            previous: previous.as_deref(),
            out: &self.path(out),
            key: &self.key,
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
fn both_shelves_share_one_catalog() {
    let repo = Repo::new();
    repo.theme_in("community/Acme/night", "1.0.0", "#111111");
    let first = repo.build("one", None, NOW).unwrap();
    assert_eq!(first.released, ["socode.night@1.0.0", "acme.night@1.0.0"]);

    // A community plugin that cannot be packed keeps its listed release and
    // does not stop the others from being signed.
    repo.theme_in("community/Acme/night", "1.0.0", "#222222");
    repo.theme("1.1.0", "#333333");
    let second = repo.build("two", Some("one"), NOW + DAY).unwrap();
    assert_eq!(second.released, ["socode.night@1.1.0"]);
    assert_eq!(second.plugins, 2);
    assert!(
        second.failed.len() == 1 && second.failed[0].starts_with("acme.night: "),
        "{:?}",
        second.failed
    );

    // Unlisting works per shelf.
    std::fs::remove_dir_all(repo.path("community/Acme/night")).unwrap();
    let third = repo.build("three", Some("two"), NOW + 2 * DAY).unwrap();
    assert_eq!(third.unlisted, ["acme.night"]);
    assert_eq!(third.plugins, 1);
}

#[test]
fn an_address_of_the_store_is_no_publisher() {
    let repo = Repo::new();
    repo.theme_in("community/Authors/night", "1.0.0", "#111111");
    let error = repo.build("one", None, NOW).unwrap_err();
    assert_eq!(error.code, "publisher_reserved");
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

fn review(repo: &Repo, author: &str, changed: &[&str]) -> review::Review {
    let changed: Vec<String> = changed.iter().map(|c| (*c).to_owned()).collect();
    review::review(&review::Request {
        plugins: &repo.path("community"),
        base: &repo.path("base"),
        author,
        changed: &changed,
        listed: &repo.path("one"),
    })
    .unwrap()
}

/// A listed community plugin `acme.dusk` 1.0.0, also on the base branch.
fn listed() -> Repo {
    let repo = Repo::new();
    for side in ["community", "base"] {
        let folder = format!("{side}/acme/dusk");
        repo.theme_in(&folder, "1.0.0", "#111111");
        let path = repo.path(&format!("{folder}/socode-plugin.json"));
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text.replace("\"id\":\"night\"", "\"id\":\"dusk\"");
        std::fs::write(path, text.replace("\"Night\"", "\"Dusk Colors\"")).unwrap();
    }
    let report = repo.build("one", None, NOW).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    repo
}

#[test]
fn a_review_lets_authors_change_only_their_folders() {
    let repo = listed();
    let ok = review(&repo, "Acme", &["plugins/acme/dusk/README.md"]);
    assert!(ok.passed(), "{ok:?}");
    assert_eq!(ok.plugins[0].listed.as_deref(), Some("1.0.0"));

    assert!(!review(&repo, "mallory", &["plugins/acme/dusk/README.md"]).passed());
    assert!(!review(&repo, "acme", &[".github/workflows/check.yml"]).passed());

    // Naming oneself a maintainer in the pull request changes nothing.
    let store = br#"{"tagline":"A dark theme.","maintainers":["mallory"],"build":{"kind":"none"}}"#;
    repo.write("community/acme/dusk/store.json", store);
    assert!(!review(&repo, "mallory", &["plugins/acme/dusk/store.json"]).passed());
    repo.write("base/acme/dusk/store.json", store);
    assert!(review(&repo, "mallory", &["plugins/acme/dusk/store.json"]).passed());
}

#[test]
fn a_review_finds_what_must_not_ship() {
    let repo = listed();
    repo.write("community/acme/dusk/night.json", b"{\"c\":\"#999999\"}");
    repo.write("community/acme/dusk/tool", b"\xcf\xfa\xed\xfe....");
    let key = format!("const key = \"ghp_{}\";", "a".repeat(36));
    repo.write("community/acme/dusk/key.js", key.as_bytes());
    repo.write("community/acme/dusk/min.js", "x".repeat(6_000).as_bytes());
    let found = review(
        &repo,
        "acme",
        &[
            "plugins/acme/dusk/night.json",
            "plugins/acme/dusk/tool",
            "plugins/acme/dusk/key.js",
            "plugins/acme/dusk/min.js",
        ],
    );
    let text = found.plugins[0].errors.join("\n");
    for expected in [
        "raise the version",
        "compiled program",
        "a GitHub token",
        "minified",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert!(!found.markdown().contains("ghp_"), "the comment is public");
}

#[test]
fn a_community_plugin_downloads_no_programs() {
    let repo = listed();
    let native = |folder: &str| {
        let path = repo.path(&format!("{folder}/socode-plugin.json"));
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["version"] = json!("2.0.0");
        manifest["execution"] = json!("native");
        manifest["pluginApi"] = json!(1);
        manifest["main"] = json!({ "darwin-arm64": "bin/tool" });
        manifest["artifacts"] = json!({ "darwin-arm64": {
            "url": "https://example.com/tool", "sha256": "0".repeat(64), "size": 1
        } });
        std::fs::write(path, manifest.to_string()).unwrap();
        repo.write(&format!("{folder}/CHANGELOG.md"), b"## 2.0.0\n");
    };
    native("community/acme/dusk");
    let found = review(&repo, "acme", &["plugins/acme/dusk/socode-plugin.json"]);
    let refused = |text: &str| text.contains("cannot download programs");
    assert!(refused(&found.plugins[0].errors.join("\n")), "{found:?}");

    // The publish job refuses it as well, and the listed release stays.
    let report = repo.build("two", Some("one"), NOW + DAY).unwrap();
    assert!(refused(&report.failed.join("\n")), "{report:?}");
    assert!(report.released.is_empty() && report.unlisted.is_empty());

    // Official plugins may: the team builds those programs.
    native("plugins/night");
    let official = find(&repo.path("plugins"), Shelf::Official).unwrap();
    assert!(!refused(&official[0].lint().join("\n")));
}

#[test]
fn a_review_guards_names() {
    let repo = listed();
    let rename = |name: &str| {
        let path = repo.path("community/acme/dusk/socode-plugin.json");
        let text = std::fs::read_to_string(repo.path("base/acme/dusk/socode-plugin.json")).unwrap();
        std::fs::write(path, text.replace("Dusk Colors", name)).unwrap();
        let found = review(&repo, "acme", &["plugins/acme/dusk/socode-plugin.json"]);
        found.plugins[0].errors.join("\n")
    };
    for name in ["NIGHT", "N1ght", "Nlght"] {
        assert!(rename(name).contains("taken by socode.night"), "{name}");
    }
    let fine = rename("Evening Colors");
    assert!(
        !fine.contains("name is") && !fine.contains("must not"),
        "{fine}"
    );
    assert!(rename("Official Colors").contains("official"));
    assert!(rename("S0Code Colors").contains("socode"));
}
