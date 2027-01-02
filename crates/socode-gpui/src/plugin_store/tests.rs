use std::sync::{Arc, Mutex};

use gpui::{
    AppContext, Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle,
    WindowOptions, point, px, size,
};
use serde_json::json;
use socode_core::plugin_catalog::Update;
use socode_core::plugins::socode_plugins::catalog::types::Release;
use socode_core::plugins::socode_plugins::catalog::{Collection, PluginEntry, Summary};
use socode_core::store::Store as Database;

use super::account::{People, Turn};
use super::discover::{Sort, found};
use super::installed::what_is_new;
use super::page::page_text;
use super::shelves::{groups, theme_name};
use super::state::{self, Standing, Store};
use super::{Place, PluginsView, Sheet, Tab};
use crate::settings::{Preferences, palette, theme_options};

const DRACULA: &str = "plugin:local.dracula-theme/dracula";

fn example() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/dracula-theme")
}

/// An app database whose data folder lists the Dracula example as a
/// development folder (not yet approved).
fn store(dir: &std::path::Path) -> crate::runtime::Database {
    let store = Database::open_monocode(&dir.join("monocode.db")).unwrap();
    socode_core::plugins::add_dev_folder(&store, &example()).unwrap();
    Arc::new(Mutex::new(store))
}

fn window(store: crate::runtime::Database, cx: &mut TestAppContext) -> WindowHandle<PluginsView> {
    cx.update(|cx| {
        cx.set_global(Preferences::default());
        crate::plugins::init(store, cx);
    });
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(1200.), px(2000.)),
                ))),
                ..Default::default()
            },
            |_, cx| cx.new(PluginsView::new),
        )
        .unwrap()
    });
    cx.run_until_parked();
    window
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center();
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
}

fn offered() -> bool {
    theme_options().iter().any(|(id, ..)| id == DRACULA)
}

fn summary(key: &str, name: &str, risk: &str, category: &str, installs: u64) -> Summary {
    let (login, author) = match key.starts_with("socode.") {
        true => ("socode", "SOCode"),
        false => ("acme", "Acme"),
    };
    serde_json::from_value(json!({
        "key": key, "name": name, "tagline": format!("{name} for tests."),
        "publisher": {"login": login, "name": author},
        "shelf": if key.starts_with("socode.") { "official" } else { "community" },
        "version": "1.2.0", "updatedAt": "2026-12-20T10:00:00Z", "execution": "script",
        "risk": risk, "categories": [category], "minimumSocode": "0.1.0",
        "size": {"download": 2048, "installed": 4096}, "installs": installs,
    }))
    .unwrap()
}

fn release(version: &str, minimum: &str) -> Release {
    serde_json::from_value(json!({
        "version": version, "contentHash": "a".repeat(64), "execution": "script",
        "capabilities": [{"kind": "net", "hosts": ["api.acme.dev"], "reason": "Reads your issues."}],
        "fingerprint": "spf1-test", "minimumSocode": minimum,
        "publishedAt": "2026-12-20T10:00:00Z",
        "commit": "a5b040936ba90c723330eb162aa2cd6488fc6fa0",
    }))
    .unwrap()
}

fn entry(s: &Summary) -> PluginEntry {
    PluginEntry {
        serial: 1,
        expires: "2027-01-01T00:00:00Z".into(),
        key: s.key.clone(),
        name: s.name.clone(),
        tagline: s.tagline.clone(),
        publisher: s.publisher.clone(),
        shelf: s.shelf,
        categories: s.categories.clone(),
        keywords: Vec::new(),
        icon: None,
        homepage: None,
        repository: None,
        license: Some("MIT".into()),
        contributions: json!({"commands": [{"id": "open", "title": "Open issue"}]}),
        releases: vec![release(&s.version, &s.minimum_socode)],
        readme: "# Title\n\nWords.".into(),
        changelog: "## 1.2.0\n\n- Faster.".into(),
        images: Vec::new(),
    }
}

fn index() -> Vec<Summary> {
    vec![
        summary("acme.issues", "Issues", "network", "productivity", 40),
        summary("socode.night", "Night", "colors-only", "themes", 90),
        summary("acme.deploy", "Deploy", "full-access", "cloud", 70),
    ]
}

#[gpui::test]
fn turning_a_theme_plugin_on_offers_its_theme_and_off_removes_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(store(dir.path()), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, "plugins-section-installed");

    // Found, waiting for the user: nothing it contributes is live yet.
    cx.update(|cx| {
        let plugins = cx.global::<crate::plugins::Plugins>();
        assert_eq!(plugins.list.len(), 1);
        assert_eq!(plugins.list[0].key(), "local.dracula-theme");
        assert!(!plugins.list[0].active());
    });
    assert!(!offered());

    // It runs no code, so one click turns it on.
    click(visual, "plugin-review-local.dracula-theme");
    assert!(offered());
    assert!(
        visual
            .debug_bounds("plugin-row-local.dracula-theme")
            .is_some()
    );
    click(visual, "plugin-settings-local.dracula-theme");
    click(visual, "plugin-theme-local.dracula-theme-dracula");
    cx.update(|cx| assert_eq!(cx.global::<Preferences>().workspace_theme, DRACULA));
    assert_eq!(palette(DRACULA, false).surface, 0x282a36);
    assert_eq!(palette(DRACULA, true).surface, 0xfffbeb);
    assert_eq!(
        crate::settings::palettes::plugin_ansi(DRACULA, false).unwrap()[1],
        0xff5555
    );
    assert!(visual.debug_bounds("plugins-toast").is_some());

    click(visual, "plugin-switch-local.dracula-theme");
    assert!(!offered());
    // An unknown theme id falls back to the default palette.
    assert_eq!(
        palette(DRACULA, false).surface,
        palette("default", false).surface
    );

    window
        .update(visual, |view, window, cx| {
            view.more_action("local.dracula-theme".into(), "forget", window, cx)
        })
        .unwrap();
    visual.run_until_parked();
    cx.update(|cx| assert!(cx.global::<crate::plugins::Plugins>().list.is_empty()));
}

#[gpui::test]
fn code_is_turned_on_only_after_its_access_was_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = tempfile::tempdir().unwrap();
    std::fs::write(
        plugin.path().join("socode-plugin.json"),
        r#"{"manifestVersion":1,"id":"ops","name":"Ops","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"native","pluginApi":1,
            "main":"main.py","runtime":"python3",
            "contributes":{"commands":[{"id":"deploy","title":"Ops: Deploy"}]}}"#,
    )
    .unwrap();
    std::fs::write(plugin.path().join("main.py"), "").unwrap();
    let database = Database::open_monocode(&dir.path().join("monocode.db")).unwrap();
    socode_core::plugins::add_dev_folder(&database, plugin.path()).unwrap();
    let window = window(Arc::new(Mutex::new(database)), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let active = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.global::<crate::plugins::Plugins>().list[0].active())
    };
    click(visual, "plugins-section-installed");

    click(visual, "plugin-review-local.ops");
    assert!(visual.debug_bounds("plugin-sheet").is_some());
    assert!(!active(cx), "the sheet only asks");
    click(visual, "plugin-sheet-cancel");
    assert!(visual.debug_bounds("plugin-sheet").is_none());
    assert!(!active(cx));

    click(visual, "plugin-review-local.ops");
    click(visual, "plugin-sheet-confirm");
    assert!(active(cx));

    // Off and on again: what was approved has not changed.
    click(visual, "plugin-switch-local.ops");
    assert!(!active(cx));
    click(visual, "plugin-switch-local.ops");
    assert!(visual.debug_bounds("plugin-sheet").is_none());
    assert!(active(cx));
}

#[gpui::test]
fn discover_leads_to_a_page_and_code_asks_before_it_installs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(store(dir.path()), cx);
    cx.update(|cx| {
        let store = cx.global_mut::<Store>();
        store.index = index();
        store.checked_at = Some(1);
        for s in index() {
            store.entries.insert(s.key.clone(), entry(&s).into());
        }
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("plugin-cover-socode.night").is_some());

    // SOCode's own plugins and the community's stand apart.
    let inside = |visual: &mut VisualTestContext, shelf, card| {
        let shelf = visual.debug_bounds(shelf).unwrap();
        shelf.contains(&visual.debug_bounds(card).unwrap().center())
    };
    assert!(inside(
        visual,
        "plugins-official",
        "plugin-card-socode.night"
    ));
    assert!(inside(
        visual,
        "plugins-community",
        "plugin-card-acme.issues"
    ));
    assert!(visual.debug_bounds("plugins-community-empty").is_none());

    // The button on a card asks; it does not open the page under it.
    click(visual, "plugin-action-acme.issues");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.place, Place::Discover);
            assert_eq!(
                view.sheet,
                Some(Sheet::Install {
                    key: "acme.issues".into(),
                    version: None
                })
            );
        })
        .unwrap();
    assert!(visual.debug_bounds("plugin-sheet-confirm").is_some());
    // What the app's window binds Escape to.
    visual.dispatch_action(crate::shell::DismissMenu);
    visual.run_until_parked();
    assert!(visual.debug_bounds("plugin-sheet").is_none());

    click(visual, "plugin-card-acme.issues");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.place, Place::Plugin("acme.issues".into()))
        })
        .unwrap();
    for tab in [
        "plugin-tab-adds",
        "plugin-tab-access",
        "plugin-tab-changelog",
    ] {
        click(visual, tab);
    }
    // Its author's card leads to the rest of their plugins.
    click(visual, "plugin-author-more");
    assert!(visual.debug_bounds("plugin-card-acme.deploy").is_some());
    assert!(visual.debug_bounds("plugins-official").is_none());
    window
        .update(visual, |view, _, cx| {
            view.clear_search(cx);
            view.go(Place::Plugin("acme.issues".into()), cx);
        })
        .unwrap();
    visual.run_until_parked();
    let (who, facts) = (
        visual.debug_bounds("plugin-author").unwrap(),
        visual.debug_bounds("plugin-facts").unwrap(),
    );
    assert!(
        who.bottom() < facts.top(),
        "the author stands above the facts"
    );
    click(visual, "plugins-back");
    window
        .update(visual, |view, _, cx| {
            assert_eq!(view.place, Place::Discover);
            view.follow(
                super::links::parse("socode://plugins/acme/issues@1.0.0").unwrap(),
                cx,
            );
            assert_eq!(view.place, Place::Plugin("acme.issues".into()));
            // An older version is a choice, never an install.
            assert_eq!(view.sheet, Some(Sheet::Versions("acme.issues".into())));
        })
        .unwrap();
}

#[test]
fn search_filters_and_orders() {
    let index = index();
    let names = |query: &str, category, filter, sort| -> Vec<String> {
        found(&index, query, category, filter, sort)
            .iter()
            .map(|s| s.name.clone())
            .collect()
    };
    let any = None;
    assert_eq!(
        names("", None, any, Sort::Installs),
        ["Night", "Deploy", "Issues"]
    );
    assert_eq!(
        names("", None, any, Sort::Name),
        ["Deploy", "Issues", "Night"]
    );
    assert_eq!(names("acme iss", None, any, Sort::Installs), ["Issues"]);
    assert_eq!(names("", Some("themes"), any, Sort::Installs), ["Night"]);
    assert_eq!(
        names("", None, Some("acme"), Sort::Name),
        ["Deploy", "Issues"]
    );
    assert_eq!(names("", None, Some("socode"), Sort::Name), ["Night"]);
    assert!(names("fortran", None, any, Sort::Name).is_empty());
}

#[test]
fn a_button_says_what_is_possible() {
    let mut store = Store {
        index: index(),
        ..Default::default()
    };
    store.index[0].minimum_socode = "99.0.0".into();
    store.index[2].targets = vec!["plan9-mips".into()];
    assert_eq!(
        store.standing("acme.issues", None),
        Standing::NeedsSocode("99.0.0".into())
    );
    assert_eq!(store.standing("acme.deploy", None), Standing::NotForThisMac);
    assert_eq!(store.standing("socode.night", None), Standing::Available);
}

#[test]
fn only_updates_without_new_access_go_on_their_own() {
    let update = |key: &str, new_access: &[&str]| Update {
        key: key.into(),
        name: key.into(),
        installed: "1.0.0".into(),
        release: release("1.2.0", "0.1.0"),
        new_access: new_access.iter().map(|s| s.to_string()).collect(),
    };
    let mut store = Store {
        updates: vec![
            update("acme.quiet", &[]),
            update("acme.asks", &["Connect to the hosts listed"]),
            update("acme.manual", &[]),
        ],
        ..Default::default()
    };
    assert_eq!(
        state::quiet_updates(&store, |_| true),
        ["acme.quiet", "acme.manual"]
    );
    // Off until the user turns it on, for all or for one plugin.
    assert!(state::quiet_updates(&store, |k| store.updates_itself(k)).is_empty());
    store.auto_update = true;
    store.own_auto_update.insert("acme.manual".into(), false);
    assert_eq!(
        state::quiet_updates(&store, |k| store.updates_itself(k)),
        ["acme.quiet"]
    );
}

#[test]
fn a_readme_loads_no_pictures_and_repeats_no_title() {
    assert_eq!(
        page_text("# Excalidraw\n\nDraw ![a cat](https://evil.example/cat.png) here.\n"),
        "Draw a cat here.\n"
    );
    // Code that only looks like a picture stays.
    let code = "Use `#![allow(x)]`.\n\n```\n![no](picture)\n```\n";
    assert_eq!(page_text(code), code);
    assert_eq!(page_text("Text\n\n# Later\n"), "Text\n\n# Later\n");
}

#[test]
fn an_update_quotes_its_own_changelog() {
    let log = "# Changelog\n\n## 1.2.0\n\n- `Faster` lists.\n- Fixes.\n\n## 1.2.0-beta\n\nOld.\n";
    assert_eq!(
        what_is_new(log, "1.2.0").as_deref(),
        Some("Faster lists. Fixes.")
    );
    assert_eq!(what_is_new(log, "1.2.0-beta").as_deref(), Some("Old."));
    assert_eq!(what_is_new(log, "1.2"), None);
}

#[test]
fn the_source_is_the_reviewed_commit() {
    let night = entry(&summary(
        "socode.night",
        "Night",
        "colors-only",
        "themes",
        0,
    ));
    assert_eq!(
        state::source_url(&night).unwrap(),
        "https://github.com/socodehq/official-plugins/tree/a5b040936ba90c723330eb162aa2cd6488fc6fa0/plugins/night"
    );
    let mut bad = night;
    bad.releases[0].commit = "../../evil".into();
    assert_eq!(state::source_url(&bad), None);
}

/// A content-only plugin with a shortcut and a palette alias for Settings,
/// plus a shortcut on a key the app already uses.
fn shortcut_plugin() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("socode-plugin.json"),
        r#"{"manifestVersion":1,"id":"settings-keys","name":"Settings keys","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"data",
            "contributes":{
              "keybindings":[
                {"key":"cmd-alt-shift-y","action":"App: Settings"},
                {"key":"cmd-,","action":"App: Search"}
              ],
              "commands":[{"id":"open-settings","title":"Open SOCode settings","action":"App: Settings"}]
            }}"#,
    )
    .unwrap();
    dir
}

fn binding_for(keys: &str, cx: &gpui::App) -> Option<&'static str> {
    // GPUI prints modifiers in its own order (alt-cmd-shift-y).
    let keys = keys
        .split(' ')
        .map(|k| gpui::Keystroke::parse(k).unwrap().unparse())
        .collect::<Vec<_>>()
        .join(" ");
    cx.key_bindings()
        .borrow()
        .bindings()
        .find(|b| {
            b.keystrokes()
                .iter()
                .map(|k| k.unparse())
                .collect::<Vec<_>>()
                .join(" ")
                == keys
        })
        .map(|b| b.action().name())
}

#[gpui::test]
fn plugin_shortcuts_add_free_keys_and_aliases_reach_builtin_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = shortcut_plugin();
    let store = Database::open_monocode(&dir.path().join("monocode.db")).unwrap();
    // Content-only: approved with the fingerprint discovery computes.
    socode_core::plugins::add_dev_folder(&store, plugin.path()).unwrap();
    let found = socode_core::plugins::load(
        &store,
        socode_core::plugins::socode_plugins::discovery::Verify::Lockfile,
    );
    socode_core::plugins::approve(&store, found[0].key(), found[0].fingerprint().unwrap()).unwrap();
    let store = Arc::new(Mutex::new(store));

    cx.update(|cx| {
        crate::shell::bind_keys(cx);
        crate::settings::apply_keybindings(&Preferences::default(), cx);
        crate::plugins::init(store, cx);
    });
    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(
            binding_for("cmd-alt-shift-y", cx),
            Some("workspace::OpenSettings")
        );
        // The app keeps its own key: the plugin's second shortcut is skipped.
        assert_eq!(binding_for("cmd-,", cx), Some("workspace::OpenSettings"));
        let aliases = cx.global::<crate::plugins::Plugins>().aliases();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].title, "Open SOCode settings");
        let action = crate::settings::builtin_action(&aliases[0].action, cx).unwrap();
        assert_eq!(action.name(), "workspace::OpenSettings");
    });

    // Turned off, its shortcut goes away.
    cx.update(|cx| crate::plugins::disable("local.settings-keys".into(), cx));
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(binding_for("cmd-alt-shift-y", cx), None));
}

#[gpui::test]
fn a_native_plugin_offers_its_commands_and_its_worker_waits_for_use(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let plugin = tempfile::tempdir().unwrap();
    std::fs::write(
        plugin.path().join("socode-plugin.json"),
        r#"{"manifestVersion":1,"id":"ops","name":"Ops","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"native","pluginApi":1,
            "main":"main.py","runtime":"python3",
            "contributes":{"commands":[{"id":"deploy","title":"Ops: Deploy"},
                                       {"id":"palette","title":"Palette","action":"App: Command Palette"}]}}"#,
    )
    .unwrap();
    std::fs::write(plugin.path().join("main.py"), "").unwrap();
    let store = Database::open_monocode(&dir.path().join("monocode.db")).unwrap();
    socode_core::plugins::add_dev_folder(&store, plugin.path()).unwrap();
    let found = socode_core::plugins::load(
        &store,
        socode_core::plugins::socode_plugins::discovery::Verify::Lockfile,
    );
    socode_core::plugins::approve(&store, found[0].key(), found[0].fingerprint().unwrap()).unwrap();
    cx.update(|cx| crate::plugins::init(Arc::new(Mutex::new(store)), cx));
    cx.run_until_parked();
    cx.update(|cx| {
        let commands = cx.global::<crate::plugins::Plugins>().handler_commands();
        assert_eq!(commands.len(), 1, "aliases are not worker commands");
        assert_eq!(commands[0].title, "Ops: Deploy");
        // No status items: nothing starts until a command runs.
        assert!(!crate::plugin_workers::running("local.ops", cx));
        assert!(cx.has_global::<crate::plugin_workers::Workers>());
    });
}

#[gpui::test]
fn a_plugin_turned_off_in_one_project_stays_on_in_the_others(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let project = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.join(".git")).unwrap();
        path.canonicalize().unwrap().to_string_lossy().into_owned()
    };
    let (web, api) = (project("web"), project("api"));
    let plugin = tempfile::tempdir().unwrap();
    std::fs::write(
        plugin.path().join("socode-plugin.json"),
        r#"{"manifestVersion":1,"id":"ops","name":"Ops","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"native","pluginApi":1,
            "main":"main.py","runtime":"python3",
            "capabilities":[{"kind":"editor:write"}],
            "contributes":{"commands":[{"id":"deploy","title":"Ops: Deploy"}],
                "buttons":[{"id":"go","title":"Go","command":"deploy",
                    "place":"editor.toolbar","icon":"play"}]}}"#,
    )
    .unwrap();
    std::fs::write(plugin.path().join("main.py"), "").unwrap();
    let database = Database::open_monocode(&dir.path().join("monocode.db")).unwrap();
    // The theme plugin has nothing a project could be without.
    for folder in [plugin.path(), &example()] {
        socode_core::plugins::add_dev_folder(&database, folder).unwrap();
    }
    let lockfile = socode_core::plugins::socode_plugins::discovery::Verify::Lockfile;
    for found in socode_core::plugins::load(&database, lockfile) {
        let fingerprint = found.fingerprint().expect("a valid manifest");
        socode_core::plugins::approve(&database, found.key(), fingerprint).unwrap();
    }
    cx.update(|cx| crate::plugin_workers::set_context(&web, cx));
    let window = window(Arc::new(Mutex::new(database)), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let commands = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            cx.global::<crate::plugins::Plugins>()
                .handler_commands()
                .len()
        })
    };
    let buttons = |cx: &mut VisualTestContext, project: &str| {
        let file = format!("{project}/a.rs");
        let place = socode_core::plugins::socode_plugins::contributions::ButtonPlace::EditorToolbar;
        cx.update(|_, cx| crate::plugin_buttons::buttons(place, Some(&file), false, cx).len())
    };
    assert_eq!((commands(visual), buttons(visual, &web)), (1, 1));

    click(visual, "plugins-section-installed");
    click(visual, "plugin-settings-local.dracula-theme");
    assert!(
        visual
            .debug_bounds("plugin-here-local.dracula-theme")
            .is_none()
    );
    click(visual, "plugin-settings-local.ops");
    click(visual, "plugin-here-local.ops");
    assert_eq!((commands(visual), buttons(visual, &web)), (0, 0));
    // A file of the other project keeps its button, and that project its
    // commands.
    assert_eq!(buttons(visual, &api), 1);
    visual.update(|_, cx| crate::plugin_workers::set_context(&api, cx));
    visual.run_until_parked();
    assert_eq!(commands(visual), 1);
    visual.update(|_, cx| {
        assert!(
            cx.global::<crate::plugins::Plugins>()
                .list
                .iter()
                .all(|p| p.active())
        );
        assert_eq!(
            crate::plugin_workers::project_for("local.ops"),
            Some(api.clone())
        );
        crate::plugin_workers::set_context(&web, cx);
        assert_eq!(crate::plugin_workers::project_for("local.ops"), None);
    });
    visual.run_until_parked();

    // The `⋯` menu says it too, and turns it on again.
    window
        .update(visual, |view, window, cx| {
            let label =
                (view.more_items("local.ops", cx).into_iter()).find_map(|item| match item {
                    crate::popover::MenuItem::Action(a) if &*a.id == "project" => {
                        Some(a.label.to_string())
                    }
                    _ => None,
                });
            assert_eq!(label.as_deref(), Some("Turn on in web"));
            view.more_action("local.ops".into(), "project", window, cx);
        })
        .unwrap();
    visual.run_until_parked();
    assert_eq!((commands(visual), buttons(visual, &web)), (1, 1));
}

fn account(ratings: serde_json::Value) -> socode_core::plugin_account::Account {
    serde_json::from_value(json!({"login": "ada", "rateFrom": null, "ratings": ratings})).unwrap()
}

fn own_rating() -> serde_json::Value {
    json!({"plugin": "acme.issues", "stars": 4, "text": "Fast.", "version": "1.2.0",
        "state": "ok", "countsAt": 1})
}

#[test]
fn a_plugin_is_rated_once_installed_and_with_a_receipt() {
    const DAY: i64 = 24 * 60 * 60;
    let mut people = People::default();
    let turn = |people: &People, installed| people.turn("acme.issues", installed, 10 * DAY);
    assert_eq!(turn(&people, false), Turn::Install);
    assert_eq!(turn(&people, true), Turn::NoReceipt);
    let page = people.pages.entry("acme.issues".into()).or_default();
    page.receipt = Some(10 * DAY);
    assert_eq!(turn(&people, true), Turn::Rate, "signing in comes after");
    people.account = Some(account(json!([])));
    assert_eq!(turn(&people, true), Turn::Rate);
    people.account.as_mut().unwrap().rate_from = Some(12 * DAY);
    assert_eq!(turn(&people, true), Turn::NewAccount(12 * DAY));
    // What was written can be changed, also after uninstalling.
    people.account = Some(account(json!([own_rating()])));
    assert!(matches!(turn(&people, false), Turn::Own(own) if own.stars == 4));
}

#[test]
fn one_persons_five_stars_do_not_come_first() {
    let mut index = index();
    let mut rate = |ix: usize, average, count| {
        index[ix].rating =
            Some(serde_json::from_value(json!({"average": average, "count": count})).unwrap());
    };
    rate(0, 5.0, 1);
    rate(2, 4.6, 80);
    let names: Vec<&str> = found(&index, "", None, None, Sort::Rated)
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["Deploy", "Issues", "Night"]);
}

#[gpui::test]
fn ratings_are_read_on_their_tab_and_written_after_signing_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(store(dir.path()), cx);
    let listed = summary("local.dracula-theme", "Dracula", "colors-only", "themes", 3);
    let key = listed.key.clone();
    cx.update(|cx| {
        let store = cx.global_mut::<Store>();
        store.entries.insert(key.clone(), entry(&listed).into());
        store.index = vec![listed];
        store.checked_at = Some(1);
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| {
            view.follow(
                super::links::parse("socode://plugins/local/dracula-theme/rate").unwrap(),
                cx,
            );
            assert_eq!(view.tab, Tab::Ratings);
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("plugin-own-rating").is_some());
    assert!(visual.debug_bounds("plugin-rate").is_none(), "no receipt");

    let reviews = serde_json::from_value(json!({
        "average": 4.5, "count": 2, "stars": [0, 0, 0, 1, 1], "pending": 1, "removed": 0,
        "reviews": [{"id": 7, "login": "grace", "stars": 5, "text": "Good\ncolors",
            "version": "1.0.0", "updatedAt": 5}],
        "next": 7,
    }))
    .unwrap();
    cx.update(|cx| {
        let page = cx.global_mut::<Store>().people.pages.get_mut(&key).unwrap();
        page.reviews = Some(reviews);
        page.receipt = Some(1);
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();

    // Nobody is signed in: the dialog asks for that first.
    click(visual, "plugin-rate");
    assert!(visual.debug_bounds("plugin-star-4").is_none());
    assert!(visual.debug_bounds("plugin-sheet-confirm").is_some());
    cx.update(|cx| {
        let people = &mut cx.global_mut::<Store>().people;
        people.login = Some("ada".into());
        people.account = Some(account(json!([])));
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    click(visual, "plugin-star-4");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.draft.as_ref().unwrap().stars, 4)
        })
        .unwrap();

    // Once it is saved the dialog closes and says so.
    cx.update(|cx| {
        cx.global_mut::<Store>().done = Some(state::Done {
            text: "Your rating is saved".into(),
        })
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("plugin-sheet").is_none());
    assert!(visual.debug_bounds("plugins-toast").is_some());
    click(visual, "plugins-section-installed");
    assert!(visual.debug_bounds("plugins-account").is_some());
}

#[test]
fn a_report_opens_the_form_on_the_plugins_page() {
    assert_eq!(
        super::state::report_url("acme.tool", "1.2.0", true),
        "https://socode.dev/plugins/acme/tool?report=1.2.0"
    );
    assert!(super::state::report_url("local.tool", "1.2.0", false).contains("/issues/new"));
}

#[gpui::test]
fn plugins_can_be_off_for_one_run_while_a_culprit_is_found(cx: &mut TestAppContext) {
    use crate::plugin_control::{self as control, Card};
    use socode_core::plugin_hold::{self, Hold};

    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_monocode(&dir.path().join("monocode.db")).unwrap();
    let folders: Vec<_> = ["one", "two", "three"]
        .map(|id| {
            let folder = tempfile::tempdir().unwrap();
            // "one" cannot run without "two".
            let requires = if id == "one" { r#""requires":["local.two"],"# } else { "" };
            std::fs::write(
                folder.path().join("socode-plugin.json"),
                format!(
                    r#"{{"manifestVersion":1,"id":"{id}","name":"{id}","version":"1.0.0",
                        "engines":{{"socode":">=0.1.0"}},"execution":"data",{requires}
                        "contributes":{{"commands":[{{"id":"s","title":"{id}","action":"App: Command Palette"}}]}}}}"#
                ),
            )
            .unwrap();
            socode_core::plugins::add_dev_folder(&database, folder.path()).unwrap();
            folder
        })
        .into();
    let lockfile = socode_core::plugins::socode_plugins::discovery::Verify::Lockfile;
    for found in socode_core::plugins::load(&database, lockfile) {
        let fingerprint = found.fingerprint().expect("a valid manifest");
        socode_core::plugins::approve(&database, found.key(), fingerprint).unwrap();
    }
    plugin_hold::set(Hold::All);
    let database = Arc::new(Mutex::new(database));
    let window = window(database.clone(), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let on = |visual: &mut VisualTestContext| -> Vec<String> {
        visual.run_until_parked();
        visual.update(|_, cx| {
            let plugins = cx.global::<crate::plugins::Plugins>();
            let mut on: Vec<_> = plugins.active().map(|(key, _)| key.to_owned()).collect();
            on.sort();
            on
        })
    };
    // A safe start: all off, none of it stored, and nothing asks for review.
    assert!(on(visual).is_empty());
    assert_eq!(visual.update(|_, cx| control::cards(cx)), [Card::SafeStart]);
    click(visual, "plugins-section-installed");
    visual.update(|_, cx| {
        for plugin in &cx.global::<crate::plugins::Plugins>().list {
            assert_eq!(super::installed::attention(plugin), None);
        }
    });
    assert!(socode_core::plugins::disabled(&database.lock().unwrap()).is_empty());

    // The search finds "two" and never runs "one" without it.
    visual.update(|_, cx| control::start_search(cx));
    let mut asked = 0;
    while visual.update(|_, cx| control::searching(cx)) {
        let running = on(visual);
        let has = |key: &str| running.iter().any(|k| k == key);
        assert!(has("local.two") || !has("local.one"), "{running:?}");
        let gone = !has("local.two");
        visual.update(|_, cx| control::answer(gone, cx));
        asked += 1;
        assert!(asked <= 3);
    }
    assert_eq!(
        visual.update(|_, cx| control::cards(cx)),
        [Card::Found("local.two".into())]
    );
    assert_eq!(
        on(visual),
        ["local.three"],
        "it waits for the user's choice"
    );

    // The page says so too, and gives everything back.
    click(visual, "plugins-monitor");
    assert!(
        visual
            .debug_bounds("plugin-monitor-row-local.three")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("plugin-monitor-row-local.two")
            .is_none()
    );
    click(visual, "plugins-held-release");
    assert_eq!(on(visual).len(), 3);
    assert!(visual.update(|_, cx| control::cards(cx)).is_empty());
    assert!(
        visual
            .debug_bounds("plugin-monitor-row-local.two")
            .is_some()
    );
    click(visual, "plugin-monitor-plugin");
    click(visual, "plugins-back");
    assert!(visual.debug_bounds("plugins-monitor").is_some());
    drop(folders);
}

#[gpui::test]
fn a_misbehaving_plugin_is_named_once(cx: &mut TestAppContext) {
    use crate::plugin_control::{self as control, Card};
    cx.update(|cx| {
        for (key, text) in [("a.b", "Slow."), ("a.c", "Stops."), ("a.b", "Stops.")] {
            control::trouble(key.into(), text.into(), cx);
        }
        let trouble = |key: &str| Card::Trouble {
            key: key.into(),
            text: "Stops.".into(),
        };
        assert_eq!(control::cards(cx), [trouble("a.c"), trouble("a.b")]);
    });
}

#[gpui::test]
fn a_click_on_a_plugins_picture_opens_it_with_the_others(cx: &mut TestAppContext) {
    use crate::image_lightbox::{Open, Source};
    use socode_core::plugins::socode_plugins::catalog::types::ImageRef;

    let dir = tempfile::tempdir().unwrap();
    let window = window(store(dir.path()), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(None));
    let listed = index().remove(0);
    let key = listed.key.clone();
    let image = |name: &str| ImageRef {
        url: name.into(),
        alt: format!("{name} alt"),
        caption: (name == "c").then(|| "The table".into()),
    };
    visual.update(|_, cx| {
        let seen = opened.clone();
        cx.on_action(move |open: &Open, _| *seen.borrow_mut() = Some(open.clone()));
        if !cx.has_global::<Store>() {
            cx.set_global(Store::default());
        }
        let store = cx.global_mut::<Store>();
        let mut entry = entry(&listed);
        entry.images = ["a", "b", "c"].map(image).into();
        store.entries.insert(key.clone(), entry.into());
        store.index = vec![listed];
        for name in ["a", "c"] {
            let file = dir.path().join(format!("{name}.webp"));
            (store.pictures).insert(name.into(), state::Picture::Ready(file));
        }
        store.pictures.insert("b".into(), state::Picture::Loading);
    });
    window
        .update(visual, |view, _, cx| view.go(Place::Plugin(key), cx))
        .unwrap();
    visual.run_until_parked();

    click(visual, "plugin-picture-1");
    assert_eq!(*opened.borrow(), None, "it is not here yet");
    click(visual, "plugin-picture-2");
    let open = opened.borrow_mut().take().unwrap();
    assert_eq!((open.items.len(), open.index), (2, 1));
    assert_eq!(open.items[1].alt, "The table");
    assert_eq!(
        open.items[1].source,
        Source::Path(dir.path().join("c.webp"))
    );
}

/// A plugin with a page for the right panel or the dock, and one for a tab.
fn panels_plugin(store: &Database) -> tempfile::TempDir {
    let plugin = tempfile::tempdir().unwrap();
    std::fs::write(
        plugin.path().join("socode-plugin.json"),
        r#"{"manifestVersion":1,"id":"board","name":"Board","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"web",
            "contributes":{"panels":[
                {"id":"main","title":"Board","icon":"web","area":"right",
                 "areas":["right","dock"],"entry":"panel.html"},
                {"id":"wide","title":"Wide","icon":"web","area":"tab","entry":"panel.html"}]}}"#,
    )
    .unwrap();
    std::fs::write(plugin.path().join("panel.html"), "<p>Board</p>").unwrap();
    socode_core::plugins::add_dev_folder(store, plugin.path()).unwrap();
    let lockfile = socode_core::plugins::socode_plugins::discovery::Verify::Lockfile;
    for found in socode_core::plugins::load(store, lockfile) {
        let fingerprint = found.fingerprint().expect("a valid manifest");
        socode_core::plugins::approve(store, found.key(), fingerprint).unwrap();
    }
    plugin
}

#[gpui::test]
fn a_panel_has_its_tab_until_it_is_turned_off_and_says_how_to_open_it(cx: &mut TestAppContext) {
    use crate::code_shell::panel_tabs;
    const MAIN: &str = "plugin:local.board/main";
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open_monocode(&dir.path().join("monocode.db")).unwrap();
    let _plugin = panels_plugin(&database);
    let database = Arc::new(Mutex::new(database));
    cx.update(crate::shell::bind_keys);
    let window = window(database.clone(), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let notes = |visual: &mut VisualTestContext| {
        visual.update(|_, cx| {
            crate::plugin_views::surfaces::settings::panel_lines("local.board", cx)
                .into_iter()
                .map(|line| line.note)
                .collect::<Vec<_>>()
        })
    };
    let shown =
        |visual: &mut VisualTestContext| visual.update(|_, cx| panel_tabs::is_shown(MAIN, cx));
    let saved = || {
        let db = database.lock().unwrap();
        db.setting("plugins.panels.local.board/main").unwrap()
    };
    // It is there at once, and nobody had to open it.
    assert!(shown(visual));
    assert_eq!(saved(), None);
    let keys = crate::settings::shortcut_label(if cfg!(target_os = "macos") {
        "cmd-p"
    } else {
        "ctrl-p"
    });
    assert_eq!(
        notes(visual),
        [
            "Has its tab in the right panel.".to_owned(),
            format!("Not shown. To open it, press {keys} and choose “Board: Open Wide”."),
        ]
    );

    click(visual, "plugins-section-installed");
    click(visual, "plugin-settings-local.board");
    click(visual, "plugin-panel-plugin:local.board/main");
    assert!(!shown(visual));
    assert_eq!(saved().as_deref(), Some(r#"{"shown":false}"#));
    assert!(notes(visual)[0].ends_with("choose “Board: Open Board”."));
    click(visual, "plugin-panel-plugin:local.board/main");
    assert!(shown(visual));

    // Closing the tab is turning it off, and moving it away is not.
    visual.update(|_, cx| panel_tabs::remove(MAIN, cx));
    visual.run_until_parked();
    assert_eq!(saved().as_deref(), Some(r#"{"shown":false}"#));
    click(visual, "plugin-panel-plugin:local.board/main");
    click(visual, "plugin-panel-place-plugin:local.board/main-dock");
    assert!(!shown(visual));
    assert_eq!(saved().as_deref(), Some(r#"{"shown":true,"area":"dock"}"#));
    assert!(notes(visual)[0].starts_with("Has its tab in the terminal dock"));
    // A panel with one place has nothing to pick.
    assert!(
        visual
            .debug_bounds("plugin-panel-place-plugin:local.board/wide-tab")
            .is_none()
    );

    // Its plugin turned off takes the tab along, and brings it back.
    click(visual, "plugin-panel-place-plugin:local.board/main-right");
    visual.update(|_, cx| crate::plugins::disable("local.board".into(), cx));
    visual.run_until_parked();
    assert!(!shown(visual));
    assert_eq!(saved().as_deref(), Some(r#"{"shown":true,"area":"right"}"#));
}

fn collections() -> Vec<Collection> {
    serde_json::from_value(json!([
        {"id": "covers", "title": "Covers", "plugins": ["socode.word"]},
        {"id": "files", "title": "Files", "description": "Beside your code.",
         "plugins": ["socode.sheet", "socode.word"]},
        {"id": "break", "title": "Take a break", "plugins": ["socode.lounge"]},
        {"id": "themes", "title": "Themes", "plugins": ["socode.theme-0"]},
        {"id": "gone", "title": "Nothing listed", "plugins": ["socode.gone"]},
    ]))
    .unwrap()
}

fn own_plugins() -> Vec<Summary> {
    let mut list = vec![
        summary("socode.word", "Word", "sealed", "editors", 9),
        summary("socode.sheet", "Sheet", "sealed", "editors", 8),
        summary("socode.lounge", "Lounge", "network", "productivity", 7),
        summary("socode.other", "Other", "sealed", "other", 6),
    ];
    list.extend((0..9).map(|ix| {
        let name = format!("Theme {ix}");
        summary(
            &format!("socode.theme-{ix}"),
            &name,
            "colors-only",
            "themes",
            0,
        )
    }));
    list
}

#[test]
fn every_plugin_is_in_one_collection() {
    let list = own_plugins();
    let told: Vec<(String, usize)> = (groups(&list, &collections()).iter())
        .map(|g| (g.id.clone(), g.plugins.len()))
        .collect();
    let want = [("files", 2), ("break", 1), ("themes", 9), ("more", 1)];
    assert_eq!(told, want.map(|(id, n)| (id.to_owned(), n)));
    // The order is the list's, not the collection's.
    assert_eq!(
        groups(&list, &collections())[0].plugins[0].key,
        "socode.word"
    );
    // A catalog with covers only leaves one shelf.
    assert!(groups(&list, &collections()[..1]).is_empty());

    assert_eq!(theme_name("GitHub Theme for SOCode"), "GitHub");
    assert_eq!(theme_name("Nord for SOCode"), "Nord");
    assert_eq!(theme_name("My Theme"), "My Theme");
}

#[gpui::test]
fn the_official_shelf_shows_collections_until_something_is_searched(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(store(dir.path()), cx);
    cx.update(|cx| {
        let store = cx.global_mut::<Store>();
        store.index = own_plugins();
        store.collections = collections();
        store.checked_at = Some(1);
        for s in own_plugins() {
            store.entries.insert(s.key.clone(), entry(&s).into());
        }
    });
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let inside = |visual: &mut VisualTestContext, group, card| {
        let group = visual.debug_bounds(group).unwrap();
        group.contains(&visual.debug_bounds(card).unwrap().center())
    };
    for (group, card) in [
        ("plugins-group-files", "plugin-card-socode.sheet"),
        ("plugins-group-break", "plugin-card-socode.lounge"),
        ("plugins-group-themes", "plugin-card-socode.theme-0"),
        ("plugins-group-more", "plugin-card-socode.other"),
    ] {
        assert!(inside(visual, group, card), "{card} is not in {group}");
    }

    // Two rows of themes, and the rest on request.
    assert!(visual.debug_bounds("plugin-card-socode.theme-8").is_none());
    window
        .update(visual, |view, _, cx| {
            view.scroll.scroll_to_bottom();
            cx.notify();
        })
        .unwrap();
    visual.run_until_parked();
    click(visual, "plugins-all-themes");
    assert!(visual.debug_bounds("plugin-card-socode.theme-8").is_some());

    window
        .update(visual, |view, _, cx| {
            view.category = Some("themes".into());
            cx.notify();
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("plugins-group-themes").is_none());
    assert!(visual.debug_bounds("plugin-card-socode.theme-8").is_some());
}
