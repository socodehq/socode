//! The onboarding view on its own: its steps and what Done would apply.
use super::*;
use gpui::{
    Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle, WindowOptions, point,
    size,
};
use socode_core::db::source::{AgentAccess, DataSource, DbKind};
use socode_core::project_scan::{FoundDatabase, Scan};

const PROJECT: &str = "/work/shop";

fn window(mode: Mode, cx: &mut TestAppContext) -> WindowHandle<OnboardingView> {
    window_in(mode, None, cx)
}

fn window_in(
    mode: Mode,
    data_dir: Option<PathBuf>,
    cx: &mut TestAppContext,
) -> WindowHandle<OnboardingView> {
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(1200.), px(860.)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    OnboardingView::new(
                        Setting {
                            mode,
                            saved: Saved {
                                prefs: crate::settings::Preferences::fresh_install(),
                                projects: vec![PROJECT.into()],
                                ..Saved::default()
                            },
                            data_dir,
                            home: PathBuf::from("/nowhere"),
                            recent: Vec::new(),
                            discover: false,
                        },
                        cx,
                    )
                })
            },
        )
        .unwrap()
    });
    cx.run_until_parked();
    window
}

/// A database found in the project's `.env` without its password.
fn found_without_password() -> FoundDatabase {
    let mut source = DataSource::new_of(DbKind::MongoDb, "analytics");
    source.host = "localhost".into();
    source.database = "analytics".into();
    source.user = "app".into();
    FoundDatabase {
        source,
        password: None,
        origin: "api/.env.local - MONGO_URL".into(),
        missing: vec![Missing::Password],
    }
}

#[gpui::test]
fn onboard_database_with_a_missing_password_opens_only_its_fix_fields(cx: &mut TestAppContext) {
    let window = window(Mode::Project(PROJECT.into()), cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.step(), Step::Setup);
            view.set_scan(
                PROJECT,
                Scan {
                    databases: vec![found_without_password()],
                    ..Scan::default()
                },
                cx,
            );
            // Nothing is asked about a database until it is ticked.
            assert!(view.changes().is_empty());
            view.draft.setups.get_mut(PROJECT).unwrap().databases[0].ticked = true;
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let mark = visual
        .debug_bounds("onboard-db-trouble-0")
        .expect("the orange mark names what is missing");
    assert!(visual.debug_bounds("onboard-fix").is_none());
    visual.simulate_click(mark.center(), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("onboard-fix").is_some());
    assert!(visual.debug_bounds("onboard-fix-password").is_some());
    for other in ["onboard-fix-database", "onboard-fix-user"] {
        assert!(visual.debug_bounds(other).is_none(), "{other}");
    }
    assert!(visual.debug_bounds("onboard-fix-test").is_some());
    // Typing the password and Done fills the source in.
    window
        .update(visual, |view, _, cx| {
            let input = view.fix.as_ref().unwrap().fields[0].1.clone();
            input.update(cx, |input, cx| input.set_text("s3cret".into(), cx));
            view.apply_fix(cx);
            let pick = &view.draft.setups[PROJECT].databases[0];
            assert!(pick.found.missing.is_empty());
            let changes = view.changes();
            match changes.as_slice() {
                [
                    Change::AddDatabase {
                        source,
                        password,
                        project,
                        ..
                    },
                ] => {
                    assert_eq!(project, PROJECT);
                    assert_eq!(password.as_deref(), Some("s3cret"));
                    // Passwords always go to the Keychain.
                    assert!(source.save_password);
                    assert_eq!(source.projects, [PROJECT]);
                }
                other => panic!("{other:?}"),
            }
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("onboard-fix").is_none());
    assert!(visual.debug_bounds("onboard-db-trouble-0").is_none());
    // Its access menu is in the row too, and leaves the tick alone.
    press("onboard-db-access-0", visual);
    press("onboard-db-access-0-off", visual);
    window
        .update(visual, |view, _, _| {
            let pick = &view.draft.setups[PROJECT].databases[0];
            assert!(pick.ticked);
            assert_eq!(AgentAccess::of(&pick.found.source), AgentAccess::Off);
        })
        .unwrap();
}

#[gpui::test]
fn onboard_every_step_draws_and_back_and_skip_move_along(cx: &mut TestAppContext) {
    let window = window(Mode::First, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    // Welcome fills the card: its way in, and no step rail beside it.
    assert!(visual.debug_bounds("onboard-start").is_some());
    assert!(visual.debug_bounds("onboard-step-migrate").is_none());
    for step in Step::ALL {
        window
            .update(visual, |view, _, cx| view.go(step, cx))
            .unwrap();
        visual.run_until_parked();
        let selector: &'static str = match step {
            Step::Welcome => "onboard-start",
            Step::Migrate => "onboard-step-migrate",
            Step::Appearance => "onboard-theme-harbor",
            Step::Layout => "onboard-place-inbox-menu",
            Step::Agents => "onboard-kept-5",
            Step::Projects => "onboard-project-0",
            Step::Setup => "onboard-setup-0",
            Step::Connections => "onboard-service-jira",
            Step::Plugins => "onboard-step-plugins",
            Step::Review => "onboard-review-plugins",
        };
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    window
        .update(visual, |view, _, cx| {
            view.go(Step::Layout, cx);
            view.back(cx);
            assert_eq!(view.step(), Step::Appearance);
            view.next(cx);
            view.next(cx);
            assert_eq!(view.step(), Step::Agents);
        })
        .unwrap();
}

fn press(selector: &'static str, visual: &mut VisualTestContext) {
    let bounds = visual.debug_bounds(selector).expect(selector);
    visual.simulate_click(bounds.center(), Default::default());
    visual.run_until_parked();
}

#[gpui::test]
fn onboard_agent_choices_are_clicked_into_changes(cx: &mut TestAppContext) {
    let window = window(Mode::Again, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| view.go(Step::Agents, cx))
        .unwrap();
    visual.run_until_parked();
    press("onboard-kept-10", visual);
    press("onboard-stop-0", visual);
    window
        .update(visual, |view, _, _| {
            assert_eq!(
                view.changes(),
                [Change::IdleAgents(10), Change::IdleTimeout(0)]
            );
        })
        .unwrap();
}

#[gpui::test]
fn onboard_layout_choices_are_clicked_into_changes(cx: &mut TestAppContext) {
    let window = window(Mode::Again, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| view.go(Step::Layout, cx))
        .unwrap();
    visual.run_until_parked();
    press("onboard-place-redis-top", visual);
    press("onboard-switch-chats", visual);
    press("tools-on", visual);
    window
        .update(visual, |view, _, _| {
            let changes = view.changes();
            assert_eq!(
                changes[0],
                Change::Place {
                    app: "redis".into(),
                    to: crate::settings::SidebarPlace::Top
                }
            );
            let Change::Layout { from, to } = &changes[1] else {
                panic!("{changes:?}")
            };
            assert!(from.chats != to.chats && to.tool_bar && !from.tool_bar);
            assert_eq!(changes.len(), 2);
        })
        .unwrap();
}

/// An app found on the computer: ticked in Migrate, its projects are in
/// Projects, and taken out there they are out of Migrate.
#[gpui::test]
fn onboard_migrated_projects_reach_the_sidebar_list(cx: &mut TestAppContext) {
    use migrate::{App as Other, Holds, Source};
    let window = window(Mode::First, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| {
            view.draft.sources = vec![Source::new(
                Other::Monocode,
                "~/x".into(),
                Holds::Monocode(socode_core::store::MonocodeData {
                    projects: vec!["/work/blog".into()],
                    sessions: 9,
                    recent_sessions: 4,
                    notes: 0,
                    automations: 0,
                }),
            )];
            view.go(Step::Migrate, cx);
        })
        .unwrap();
    visual.run_until_parked();
    press("onboard-app-check-monocode", visual);
    press("onboard-sessions-all", visual);
    window
        .update(visual, |view, _, cx| {
            assert!(view.draft.sources[0].all_sessions);
            assert_eq!(view.draft.chosen().len(), 2);
            view.go(Step::Projects, cx);
        })
        .unwrap();
    visual.run_until_parked();
    press("onboard-remove-1", visual);
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.draft.chosen().len(), 1);
            assert!(view.draft.sources[0].projects.is_empty());
            // The sessions are still wanted.
            assert!(matches!(
                view.changes().as_slice(),
                [Change::ImportMonocode(pick)] if pick.sessions && pick.all_sessions
            ));
        })
        .unwrap();
}

#[test]
fn onboard_a_refused_password_is_told_from_an_unreachable_server() {
    let failed = |text: &str| Probe::Failed(text.into()).refused_login();
    assert!(failed("password authentication failed for user \"app\""));
    assert!(!failed("Connection refused (os error 61)"));
    assert!(!Probe::Passed.refused_login());
}

/// An added plugin's button takes it back out of the setup.
#[gpui::test]
fn onboard_an_added_plugin_can_be_taken_back(cx: &mut TestAppContext) {
    use crate::plugin_store::state::Store;
    const KEY: &str = "socode.spreadsheet";
    let listed = serde_json::from_value(serde_json::json!({
        "key": KEY, "name": "Spreadsheet", "tagline": "Opens workbooks.",
        "publisher": {"login": "socode", "name": "SOCode"}, "shelf": "official",
        "version": "1.0.0", "updatedAt": "2026-12-25T10:00:00Z",
        "execution": "script", "risk": "limited", "minimumSocode": "0.1.0",
        "size": {"download": 2048, "installed": 4096},
    }))
    .unwrap();
    cx.update(|cx| {
        let mut store = Store::default();
        store.index = vec![listed];
        cx.set_global(store);
    });
    let window = window(Mode::First, cx);
    window
        .update(cx, |view, _, cx| {
            view.go(Step::Plugins, cx);
            view.draft.plugins.push(model::PluginPick {
                key: KEY.into(),
                name: "Spreadsheet".into(),
                version: "1.0.0".into(),
                fingerprint: "spf1-test".into(),
            });
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    press("onboard-install-socode.spreadsheet", visual);
    window
        .update(visual, |view, _, _| assert!(view.draft.plugins.is_empty()))
        .unwrap();
    assert!(
        visual
            .debug_bounds("onboard-install-socode.spreadsheet")
            .is_some()
    );
}

/// A tool with something of everything that goes through Project setup.
fn tool(project: &str) -> migrate::Source {
    use socode_core::migrate::{ApiCollection, ApiEnvironment, Found, SavedCommand, Tool};
    let command = |project: Option<&str>, name: &str| SavedCommand {
        project: project.map(str::to_owned),
        name: name.into(),
        command: format!("run {name}"),
    };
    let collection = |name: &str| {
        std::sync::Arc::new(ApiCollection {
            name: name.into(),
            requests: 2,
            json: "{}".into(),
        })
    };
    let mut database = found_without_password();
    database.origin = "Orca".into();
    database.password = Some("hunter2".into());
    database.missing.clear();
    let found = Found {
        projects: vec![project.into()],
        commands: vec![command(Some(project), "site"), command(None, "anywhere")],
        collections: vec![collection("Shop"), collection("Billing")],
        environments: vec![std::sync::Arc::new(ApiEnvironment {
            name: "Staging".into(),
            collection: Some(1),
            json: "{}".into(),
        })],
        databases: vec![database],
        ..Found::default()
    };
    migrate::Source::new(
        migrate::App::Tool(Tool::Orca),
        "~/orca".into(),
        migrate::Holds::Tool {
            found: found.into(),
            recent: 0,
        },
    )
}

/// What Migrate ticks is in Project setup, where it can be changed: a
/// project's own commands ticked, those for every project offered, the
/// connections under All projects, and the collections to be given out.
#[gpui::test]
fn onboard_migrated_items_reach_project_setup(cx: &mut TestAppContext) {
    let window = window(Mode::First, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let blog = "/work/blog";
    window
        .update(visual, |view, _, cx| {
            view.draft.sources = vec![tool(blog)];
            view.go(Step::Migrate, cx);
        })
        .unwrap();
    visual.run_until_parked();
    press("onboard-app-check-orca", visual);
    window
        .update(visual, |view, _, cx| {
            view.set_scan(blog, Scan::default(), cx);
            let commands = &view.draft.setups[blog].techs[0];
            assert_eq!(commands.from, Some("Orca"));
            let ticked: Vec<bool> = commands.actions.iter().map(|a| a.ticked).collect();
            assert_eq!(ticked, [true, false]);
            assert!(view.draft.setups[model::EVERYWHERE].databases[0].ticked);
            assert_eq!(view.draft.collections_left(), 2);
            view.go(Step::Setup, cx);
        })
        .unwrap();
    visual.run_until_parked();
    // All projects comes first, then the sidebar's project, then the new one.
    press("onboard-setup-2", visual);
    press("onboard-collection-1", visual);
    window
        .update(visual, |view, _, cx| {
            assert_eq!(view.draft.collections_left(), 1);
            let changes = view.changes();
            let added = (changes.iter()).find_map(|change| match change {
                Change::AddCollections {
                    project,
                    collections,
                    environments,
                } => Some((project.as_str(), collections.len(), environments.len())),
                _ => None,
            });
            assert_eq!(added, Some((blog, 1, 1)));
            let source = (changes.iter()).find_map(|change| match change {
                Change::AddDatabase { source, .. } => Some(source),
                _ => None,
            });
            assert!(source.unwrap().projects.is_empty(), "every project sees it");
            view.go(Step::Review, cx);
        })
        .unwrap();
    visual.run_until_parked();
    // Cleared in Migrate, they are gone from Project setup.
    window
        .update(visual, |view, _, cx| {
            view.draft.tick_source(0);
            view.bring(cx);
            assert!(view.draft.setups[blog].techs.is_empty());
            assert!(!view.draft.setups.contains_key(model::EVERYWHERE));
            assert!(view.changes().is_empty());
        })
        .unwrap();
}

/// A setup left unfinished goes on after a restart, as far as what it is
/// about is found again, and is forgotten once finished.
#[gpui::test]
fn onboard_choices_outlive_a_restart_without_passwords(cx: &mut TestAppContext) {
    use socode_core::project_scan::{Suggestion, Technology};
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().to_path_buf();
    let blog = folder.path().join("blog");
    std::fs::create_dir(&blog).unwrap();
    let blog = blog.to_string_lossy().into_owned();
    let scan = || {
        let suggestion = |name: &str| Suggestion {
            name: name.into(),
            command: format!("make {name}"),
            sure: true,
            ..Suggestion::default()
        };
        Scan {
            technologies: vec![Technology {
                id: "make".into(),
                name: "Make".into(),
                suggestions: vec![suggestion("dev"), suggestion("test")],
                ..Technology::default()
            }],
            databases: vec![found_without_password()],
            ..Scan::default()
        }
    };
    let first = window_in(Mode::First, Some(data.clone()), cx);
    let before = first
        .update(cx, |view, _, cx| {
            view.restore(cx);
            assert_eq!(view.step(), Step::Welcome);
            view.draft.sources = vec![tool(&blog)];
            view.draft.tick_source(0);
            view.scan_chosen(cx);
            view.set_scan(&blog, scan(), cx);
            view.draft.tick_project(PROJECT, false);
            view.draft.appearance.theme = "moss".into();
            view.draft.layout.chats = !view.draft.layout.chats;
            let setup = view.draft.setups.get_mut(&blog).unwrap();
            setup.techs[1].actions[1].ticked = true;
            // Migrate's own comes ticked; cleared, it stays cleared.
            setup.techs[0].actions[0].ticked = false;
            let pick = &mut setup.databases[0];
            pick.ticked = true;
            pick.found.password = Some("typed-secret".into());
            AgentAccess::Off.apply(&mut pick.found.source);
            (view.draft.collections.entry(blog.clone()).or_default()).insert(("orca", 1));
            view.go(Step::Setup, cx);
            view.leave(cx);
            view.changes()
        })
        .unwrap();
    let file = data.join("onboarding.json");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("typed-secret") && !text.contains("hunter2"));

    let again = window_in(Mode::First, Some(data.clone()), cx);
    again
        .update(cx, |view, _, cx| {
            view.restore(cx);
            assert_eq!(view.step(), Step::Setup);
            assert_eq!(view.draft.appearance.theme, "moss");
            // Left again before anything was found: nothing is lost.
            view.keep();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
            view.draft.sources = vec![tool(&blog)];
            view.settle_sources(cx);
            view.set_scan(&blog, scan(), cx);
            let setup = &view.draft.setups[&blog];
            let ticked = |ix: usize| -> Vec<bool> {
                setup.techs[ix].actions.iter().map(|a| a.ticked).collect()
            };
            assert_eq!(ticked(0), [false, false]);
            assert_eq!(ticked(1), [false, true]);
            let pick = &setup.databases[0];
            assert_eq!(AgentAccess::of(&pick.found.source), AgentAccess::Off);
            assert_eq!(pick.found.password, None, "asked for again");
            let lines =
                |changes: &[Change]| -> Vec<String> { changes.iter().map(Change::line).collect() };
            assert_eq!(lines(&view.changes()), lines(&before));
            view.keep();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
            view.finish(cx);
            view.keep();
            assert!(!file.exists());
        })
        .unwrap();
}

/// A file exported from Postman is read where its app is shown.
#[gpui::test]
fn onboard_an_exported_collection_is_read_from_its_file(cx: &mut TestAppContext) {
    use migrate::{App as Other, Holds, Item, Source};
    use socode_core::migrate::{Found, Tool};
    let folder = tempfile::tempdir().unwrap();
    let export = folder.path().join("shop.json");
    std::fs::write(
        &export,
        serde_json::json!({
            "info": {"name": "Shop", "schema":
                "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [{"name": "List", "request": {"method": "GET", "url": "https://x.test"}}],
        })
        .to_string(),
    )
    .unwrap();
    let broken = folder.path().join("broken.json");
    std::fs::write(&broken, "[]").unwrap();
    let app = Other::Tool(Tool::Postman);
    let window = window(Mode::First, cx);
    window
        .update(cx, |view, _, cx| {
            let holds = Holds::Tool {
                found: Found::default().into(),
                recent: 0,
            };
            view.draft.sources = vec![Source::new(app, "~/p".into(), holds)];
            view.read_exports(app, vec![export, broken], cx);
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |view, _, _| {
            let source = &view.draft.sources[0];
            assert_eq!(source.chosen(), [Item::Collections]);
            assert_eq!(source.files.len(), 1);
            let (_, error) = view.import_error.as_ref().unwrap();
            assert!(error.starts_with("broken.json: "), "{error}");
        })
        .unwrap();
}
