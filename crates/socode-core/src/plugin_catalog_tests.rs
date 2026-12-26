//! End to end: a store repository built and signed by `socode-catalog`,
//! served over HTTP on this Mac, installed by the client.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;

use serde_json::json;
use socode_catalog::{build, make_root, new_key, Build, NewRoot};
use socode_plugins::catalog::types::Rating;
use socode_plugins::consent::State as Consent;

use super::*;

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 24 * 60 * 60;

struct World {
    dir: tempfile::TempDir,
    root_key: Vec<u8>,
    key: Vec<u8>,
    source: Source,
    store: Store,
    builds: std::cell::Cell<usize>,
}

/// Serves `<dir>/www` until the test process ends.
fn serve(www: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let path = request.split(' ').nth(1).unwrap_or("/").to_owned();
            let (status, body) = match std::fs::read(www.join(path[1..].split('?').next().unwrap()))
            {
                Ok(body) => ("200 OK", body),
                Err(_) => ("404 Not Found", Vec::new()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nX-Socode-Receipt: r1\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    url
}

impl World {
    /// A catalog with one theme, published once.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (root_key, root_public) = new_key().unwrap();
        let (key, public) = new_key().unwrap();
        let (_, root) = make_root(&NewRoot {
            previous: None,
            root_keys: std::slice::from_ref(&root_public),
            threshold: 1,
            catalog_keys: &[public],
            root_days: 365,
            catalog_days: 90,
            signers: std::slice::from_ref(&root_key),
            now: NOW,
        })
        .unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let world = Self {
            source: Source {
                url: serve(dir.path().join("www")),
                root_keys: vec![root_public],
            },
            store: Store::open(&data.join("socode.db")).unwrap(),
            dir,
            root_key,
            key,
            builds: std::cell::Cell::new(0),
        };
        world.write("repo/catalog/roots/1.json", &root);
        world.write("repo/catalog/featured.json", br#"{"collections":[]}"#);
        world.write("repo/catalog/killlist.json", br#"{"entries":[]}"#);
        world.theme("1.0.0", json!({}));
        world.publish(NOW);
        world
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn plugin(&self, id: &str, version: &str, own: serde_json::Value) {
        let mut manifest = json!({
            "manifestVersion": 1, "id": id, "name": id, "version": version,
            "license": "MIT", "icon": "icon.svg", "engines": { "socode": ">=0.1.0" },
        });
        for (name, value) in own.as_object().unwrap() {
            manifest[name] = value.clone();
        }
        let folder = format!("repo/plugins/{id}");
        let file = |name: &str| format!("{folder}/{name}");
        self.write(&file("socode-plugin.json"), manifest.to_string().as_bytes());
        self.write(&file("icon.svg"), b"<svg/>");
        self.write(
            &file("store.json"),
            br#"{"tagline":"A plugin for tests.","build":{"kind":"none"}}"#,
        );
        self.write(
            &file("README.md"),
            "A plugin the store's tests install. ".repeat(8).as_bytes(),
        );
        self.write(&file("CHANGELOG.md"), format!("## {version}\n").as_bytes());
    }

    fn theme(&self, version: &str, extra: serde_json::Value) {
        let mut own = json!({
            "execution": "data",
            "contributes": { "themes": [{ "id": "night", "title": "Night", "path": "night.json" }] },
        });
        for (name, value) in extra.as_object().unwrap() {
            own[name] = value.clone();
        }
        self.plugin("night", version, own);
        self.write("repo/plugins/night/night.json", b"{}");
    }

    /// Without capabilities: their reasons need the SOCode after this one
    /// (`REASON_SINCE`), which this build would rightly refuse.
    fn command(&self, version: &str, execution: &str) {
        let mut own = json!({
            "execution": execution, "pluginApi": 1, "main": "main.js",
            "contributes": { "commands": [{ "id": "go", "title": "Go" }] },
        });
        if execution == "native" {
            own["runtime"] = json!("node");
        }
        self.plugin("helper", version, own);
        self.write(
            "repo/plugins/helper/main.js",
            format!("// {version}\n").as_bytes(),
        );
    }

    /// Builds the catalog and puts it online.
    fn publish(&self, now: i64) {
        let www = self.path("www");
        let n = self.builds.get();
        self.builds.set(n + 1);
        let counts = [(
            "socode.night".to_owned(),
            socode_catalog::Counts {
                installs: 12,
                installs7d: 3,
                active: 7,
                rating: Some(Rating {
                    average: 4.5,
                    count: 2,
                }),
            },
        )]
        .into();
        let out = self.path(&format!("build-{n}"));
        let previous = www.exists().then_some(www.as_path());
        build(&Build {
            shelves: &[socode_catalog::ShelfSources {
                shelf: Shelf::Official,
                plugins: &self.path("repo/plugins"),
                commit: "4be1c0d2a8f0e6c3b1a9d7e5f3c1b9a7d5e3f1c9",
            }],
            catalog: &self.path("repo/catalog"),
            previous,
            out: &out,
            key: &self.key,
            reviewer: None,
            verified: &[],
            counts: &counts,
            now,
        })
        .unwrap();
        // Over what is there, as an upload does: old packages stay.
        copy(&out, &www);
    }

    fn catalog(&self) -> Catalog {
        Catalog::new(self.source.clone(), &self.path("data"))
    }

    fn install(&self, key: &str, version: Option<&str>, now: i64) -> Result<Outcome> {
        let installed = plugins::load(&self.store, Verify::Lockfile);
        let prepared = self.catalog().prepare(key, version, &installed, now)?;
        finish(&self.store, prepared, None)
    }

    fn installed(&self, key: &str) -> Plugin {
        plugins::load(&self.store, Verify::Rehash)
            .into_iter()
            .find(|p| p.key() == key)
            .unwrap()
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let to = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy(&path, &to);
        } else {
            std::fs::copy(&path, &to).unwrap();
        }
    }
}

#[test]
fn a_theme_installs_from_the_signed_catalog_in_one_step() {
    let world = World::new();
    let catalog = world.catalog();
    assert!(catalog.refresh(NOW, false).unwrap());
    assert!(!catalog.refresh(NOW + 60, false).unwrap(), "nothing is due");
    assert_eq!(catalog.index().unwrap().plugins[0].key, "socode.night");

    let outcome = world.install("socode.night", None, NOW).unwrap();
    assert!(outcome.approved);
    let plugin = world.installed("socode.night");
    assert!(plugin.active(), "{:?}", plugin.error());
    let downloads = world.path("data/Plugins/catalog/downloads");
    assert_eq!(std::fs::read_dir(downloads).unwrap().count(), 0);

    // An update of a theme the user turned off leaves it off.
    plugins::set_disabled(&world.store, "socode.night", true).unwrap();
    world.theme("1.1.0", json!({}));
    world.publish(NOW + DAY);
    let outcome = world.install("socode.night", None, NOW + DAY).unwrap();
    assert_eq!(outcome.version, "1.1.0");
    assert_eq!(world.installed("socode.night").state, Consent::Disabled);

    // The version before is still in the store.
    let older = world.install("socode.night", Some("1.0.0"), NOW + DAY);
    assert_eq!(older.unwrap().version, "1.0.0");
}

#[test]
fn an_update_is_quiet_until_it_asks_for_more() {
    let world = World::new();
    let key = "socode.helper";
    world.command("1.0.0", "script");
    world.publish(NOW + 1);
    let outcome = world.install(key, None, NOW + 1).unwrap();
    assert!(!outcome.approved, "code waits for a review");
    let plugin = world.installed(key);
    assert_eq!(plugin.state, Consent::Pending);

    // Never approved: an update is no approval either.
    world.command("1.0.1", "script");
    world.publish(NOW + 2);
    assert!(!world.install(key, None, NOW + 2).unwrap().approved);

    let fingerprint = world.installed(key).fingerprint().unwrap().to_owned();
    plugins::approve(&world.store, key, &fingerprint).unwrap();
    world.command("1.0.2", "script");
    world.publish(NOW + 3);
    let outcome = world.install(key, None, NOW + 3).unwrap();
    assert!(outcome.approved && outcome.access_change.is_empty());
    assert!(world.installed(key).active());

    world.command("1.1.0", "native");
    world.publish(NOW + 4);
    let outcome = world.install(key, None, NOW + 4).unwrap();
    assert!(!outcome.approved && !outcome.access_change.is_empty());
    assert_eq!(world.installed(key).state, Consent::Pending);
}

#[test]
fn a_killed_plugin_stops_also_offline_and_does_not_install() {
    let world = World::new();
    world.install("socode.night", None, NOW).unwrap();
    world.write(
        "repo/catalog/killlist.json",
        br#"{"entries":[{"key":"socode.night","reason":"It breaks the editor.","at":"2027-01-15T08:00:00Z"}]}"#,
    );
    world.publish(NOW + 3600);
    assert!(world.catalog().refresh(NOW + 3600, false).unwrap());
    std::fs::remove_dir_all(world.path("www")).unwrap();
    let plugin = world.installed("socode.night");
    assert!(!plugin.active());
    assert!(plugin.error().unwrap().contains("It breaks the editor."));

    world.publish(NOW + 7200);
    let error = world.install("socode.night", None, NOW + 7200).unwrap_err();
    assert_eq!(error.code, "plugin_killed");
}

#[test]
fn a_plugin_for_a_newer_socode_says_so() {
    let world = World::new();
    let newer = json!({ "engines": { "socode": ">=99.0.0" } });
    world.theme("2.0.0", newer);
    world.publish(NOW + 1);
    let error = world.install("socode.night", None, NOW + 1).unwrap_err();
    assert_eq!(error.code, "engine_unsupported");
    assert!(error.message.contains("update SOCode"), "{error}");
    assert!(error.message.contains("socode.night@1.0.0"), "{error}");
}

#[test]
fn tampered_old_and_foreign_catalogs_are_refused() {
    let world = World::new();
    let old = std::fs::read(world.path("www/index.json")).unwrap();
    world.publish(NOW + DAY);
    world.catalog().refresh(NOW + DAY, true).unwrap();
    world.write("www/index.json", &old);
    let error = world.catalog().refresh(NOW + DAY, true).unwrap_err();
    assert_eq!(error.code, "catalog_rollback");
    let error = world.catalog().refresh(NOW + 30 * DAY, true).unwrap_err();
    assert_eq!(error.code, "catalog_expired");

    // A changed package under a signed name.
    let packages = world.path("www/packages/socode.night");
    let package = std::fs::read_dir(&packages).unwrap().next().unwrap();
    let stranger = tempfile::tempdir().unwrap();
    copy(&world.path("repo/plugins/night"), stranger.path());
    std::fs::write(stranger.path().join("night.json"), b"{ }").unwrap();
    let manifest = Manifest::read(stranger.path()).unwrap();
    let bytes = package::pack(stranger.path(), &manifest).unwrap();
    std::fs::write(package.unwrap().path(), bytes).unwrap();
    let error = world.install("socode.night", None, NOW + DAY).unwrap_err();
    assert_eq!(error.code, "catalog_mismatch");

    // Another root key: nothing of this catalog is believed.
    let mut other = world.source.clone();
    other.root_keys = vec![new_key().unwrap().1];
    let error = Catalog::new(other, &world.path("data"))
        .refresh(NOW + DAY, true)
        .unwrap_err();
    assert_eq!(error.code, "catalog_signature");
}

#[test]
fn a_rotated_root_is_followed() {
    let world = World::new();
    world.catalog().refresh(NOW, true).unwrap();
    let first = std::fs::read(world.path("repo/catalog/roots/1.json")).unwrap();
    let first = socode_plugins::catalog::signed::open(&first).unwrap();
    let first = socode_plugins::catalog::Root::parse(&first.payload).unwrap();
    let (new_root, new_public) = new_key().unwrap();
    let catalog_public = socode_plugins::catalog::signed::public_key_of(&world.key).unwrap();
    let (_, second) = make_root(&NewRoot {
        previous: Some(&first),
        root_keys: &[new_public],
        threshold: 1,
        catalog_keys: &[catalog_public],
        root_days: 365,
        catalog_days: 90,
        signers: &[world.root_key.clone(), new_root],
        now: NOW,
    })
    .unwrap();
    world.write("repo/catalog/roots/2.json", &second);
    world.publish(NOW + DAY);
    world.catalog().refresh(NOW + DAY, true).unwrap();

    // A fresh app that still has only the first key walks the chain.
    let fresh = tempfile::tempdir().unwrap();
    let catalog = Catalog::new(world.source.clone(), fresh.path());
    catalog.refresh(NOW + DAY, true).unwrap();
    assert_eq!(catalog.state().unwrap().trust.root.serial, 2);
}

#[test]
fn the_store_page_works_from_what_was_fetched() {
    let world = World::new();
    let catalog = world.catalog();
    assert!(catalog.checked_at().is_none());
    assert!(catalog.refresh(NOW, false).unwrap());
    assert_eq!(catalog.checked_at(), Some(NOW));
    let summary = catalog.index().unwrap().plugins.remove(0);
    assert_eq!((summary.installs, summary.installs_7d), (12, 3));
    assert_eq!(summary.active, 7);
    assert_eq!(summary.rating.map(|r| (r.average, r.count)), Some((4.5, 2)));

    assert!(catalog.cached_entry("socode.night").is_none());
    let (entry, _) = catalog.entry("socode.night", NOW).unwrap();
    assert_eq!(entry.license.as_deref(), Some("MIT"));
    let added = socode_plugins::catalog::adds(&entry.contributions);
    assert_eq!(added[0].title, "Night");
    let icon = entry.icon.clone().unwrap();
    let picture = catalog.image(&icon).unwrap();
    assert_eq!(std::fs::read(&picture).unwrap(), b"<svg/>");

    // Offline, both still answer.
    std::fs::remove_dir_all(world.path("www")).unwrap();
    assert_eq!(catalog.cached_entry("socode.night").unwrap(), entry);
    assert_eq!(catalog.image(&icon).unwrap(), picture);
}

#[test]
fn only_the_catalogs_own_pictures_are_fetched() {
    let world = World::new();
    let catalog = world.catalog();
    for name in [
        "../secrets/key.png",
        "images/socode.night/../../state.json",
        "images/socode.night/readme.md",
        "images/not a key/0123456789abcdef.png",
        "https://example.com/images/socode.night/0123456789abcdef.png",
    ] {
        assert_eq!(
            catalog.image(name).unwrap_err().code,
            "plugin_invalid",
            "{name}"
        );
    }
    // Other bytes under a name the catalog gave.
    let name = "images/socode.night/0123456789abcdef.png";
    world.write(&format!("www/{name}"), b"not the picture");
    assert_eq!(catalog.image(name).unwrap_err().code, "catalog_mismatch");
}

#[test]
fn old_pictures_go_when_there_are_too_many() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("socode.night");
    std::fs::create_dir_all(&folder).unwrap();
    for (ix, name) in ["old", "newer", "newest"].iter().enumerate() {
        let path = folder.join(name);
        std::fs::write(&path, [0; 10]).unwrap();
        let at = std::time::UNIX_EPOCH + Duration::from_secs(1000 + ix as u64);
        let file = std::fs::File::options().append(true).open(&path).unwrap();
        file.set_modified(at).unwrap();
    }
    trim_images(dir.path(), 20);
    assert!(!folder.join("old").exists());
    assert!(folder.join("newer").exists() && folder.join("newest").exists());
}

#[test]
fn updates_say_what_they_add_before_they_install() {
    let world = World::new();
    let key = "socode.helper";
    world.command("1.0.0", "script");
    world.publish(NOW + 1);
    world.install(key, None, NOW + 1).unwrap();
    let load = || plugins::load(&world.store, Verify::Lockfile);
    assert!(!load()[0].reviewed);
    let fingerprint = world.installed(key).fingerprint().unwrap().to_owned();
    plugins::approve(&world.store, key, &fingerprint).unwrap();
    assert!(load()[0].reviewed);

    let catalog = world.catalog();
    catalog.refresh(NOW + 1, true).unwrap();
    assert!(catalog.updates(&load(), NOW + 1).unwrap().is_empty());

    world.command("1.0.1", "script");
    world.publish(NOW + 2);
    world.command("1.1.0", "native");
    world.publish(NOW + 3);
    catalog.refresh(NOW + 3, true).unwrap();
    let updates = catalog.updates(&load(), NOW + 3).unwrap();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].installed, "1.0.0");
    assert_eq!(updates[0].release.version, "1.1.0");
    assert!(!updates[0].new_access.is_empty());

    let quiet = catalog
        .prepare(key, Some("1.0.1"), &load(), NOW + 3)
        .unwrap();
    assert_eq!(review(&load(), &quiet), Some(Vec::new()));
    let more = catalog.prepare(key, None, &load(), NOW + 3).unwrap();
    assert!(!review(&load(), &more).unwrap().is_empty());
    // Allowed on the sheet: on at once.
    let fingerprint = more.staged.fingerprint.clone();
    assert!(
        finish(&world.store, more, Some(&fingerprint))
            .unwrap()
            .approved
    );
    assert!(world.installed(key).active());
}

#[test]
fn a_download_says_why() {
    let world = World::new();
    let key = "socode.night";
    let reason = |version: &str| {
        let installed = plugins::load(&world.store, Verify::Lockfile);
        Reason::of(&installed, key, version)
    };
    assert_eq!(reason("1.0.0"), Reason::Install);
    world.install(key, None, NOW).unwrap();
    assert_eq!(reason("1.0.0"), Reason::Repair);
    assert_eq!(reason("1.1.0"), Reason::Update);
}

#[test]
fn plugins_update_by_themselves_only_when_told_to() {
    let world = World::new();
    let store = &world.store;
    assert!(!plugins::auto_update(store));
    plugins::set_auto_update(store, true).unwrap();
    assert!(plugins::auto_update(store));
    assert_eq!(plugins::plugin_auto_update(store, "socode.night"), None);
    plugins::set_plugin_auto_update(store, "socode.night", Some(false)).unwrap();
    assert_eq!(
        plugins::plugin_auto_update(store, "socode.night"),
        Some(false)
    );
    plugins::uninstall(store, "socode.night").unwrap();
    assert_eq!(plugins::plugin_auto_update(store, "socode.night"), None);
}

#[test]
fn the_daily_count_names_store_plugins_that_are_on() {
    use crate::{plugin_active, telemetry};
    let world = World::new();
    let data = world.path("data");
    world.install("socode.night", None, NOW).unwrap();
    // A development folder is nobody's business.
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("socode-plugin.json"),
        r#"{"manifestVersion":1,"id":"own","name":"own","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"data","contributes":{}}"#,
    )
    .unwrap();
    plugins::add_dev_folder(&world.store, folder.path()).unwrap();
    let due = |url: &str, now: i64| {
        let list = plugins::load(&world.store, Verify::Lockfile);
        plugin_active::due(&world.store, &data, url, &list, now)
    };
    let url = world.source.url.as_str();
    // nextest gives every test its own process.
    std::env::remove_var("SOCODE_USAGE_COUNTS");
    assert_eq!(due(url, NOW), None, "a development build does not count");
    std::env::set_var("SOCODE_USAGE_COUNTS", "1");
    telemetry::set_sharing(&data, false).unwrap();
    assert_eq!(due(url, NOW), None);
    telemetry::set_sharing(&data, true).unwrap();
    assert_eq!(due("https://elsewhere.example/v1/", NOW), None);

    assert_eq!(due(url, NOW), Some(vec!["socode.night".into()]));
    assert_eq!(due(url, NOW + 60), None, "once a day");
    plugins::set_disabled(&world.store, "socode.night", true).unwrap();
    assert_eq!(due(url, NOW + DAY), None, "it is off");
    plugins::set_disabled(&world.store, "socode.night", false).unwrap();
    assert_eq!(due(url, NOW + DAY), Some(vec!["socode.night".into()]));
    std::env::remove_var("SOCODE_USAGE_COUNTS");
}
