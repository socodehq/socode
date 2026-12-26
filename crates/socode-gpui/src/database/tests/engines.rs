//! SQLite files and MongoDB collections in the view: the same edits, keys,
//! plans and exports PostgreSQL tables have.

use super::edit::settle;
use super::*;
use socode_core::db::ExportFormat;

/// A database file with owners and their items.
fn shop(dir: &std::path::Path) -> DataSource {
    let path = dir.join("shop.db");
    std::fs::write(&path, "").unwrap();
    let mut source = DataSource::new_of(DbKind::Sqlite, "shop");
    source.database = path.to_string_lossy().into_owned();
    source.read_only = false;
    let conn = runtime()
        .block_on(Connection::connect(&source, None))
        .unwrap();
    for sql in [
        "create table owners (id integer primary key, name text not null)",
        "create table items (id integer primary key, name text not null, price real, \
         owner_id int references owners (id))",
        "insert into owners values (7, 'ada')",
        "insert into items values (1, 'bolt', 1.5, 7), (2, 'nut', null, null)",
    ] {
        runtime().block_on(conn.execute(sql, 0)).unwrap();
    }
    source
}

fn run(window: WindowHandle<DatabaseView>, text: &str, cx: &mut TestAppContext) {
    window
        .update(cx, |view, _, cx| {
            let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
            view.consoles[0]
                .editor
                .update(cx, |input, cx| input.set_text(text.into(), cx));
            view.run(&source, id, false, cx);
        })
        .unwrap();
    settle(window, cx);
}

fn rows(view: &DatabaseView) -> Vec<Vec<Option<String>>> {
    view.shown_result(0).unwrap().rows.clone()
}

fn names(view: &DatabaseView) -> Vec<String> {
    (rows(view).iter())
        .map(|r| r[1].clone().unwrap_or_default())
        .collect()
}

fn stage(view: &mut DatabaseView, at: (usize, usize), text: &str, cx: &mut Context<DatabaseView>) {
    view.set_cell(0, at.0, at.1, Some(text.to_owned()));
    cx.notify();
}

#[gpui::test]
fn a_sqlite_files_rows_are_edited_followed_and_put_back(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let source = shop(dir.path());
    let window = open(cx, dir.path());
    window
        .update(cx, |view, _, cx| view.save_source(source, None, cx))
        .unwrap();
    run(window, "select * from items order by id", cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.consoles[0].error, None);
            assert_eq!(names(view), ["bolt", "nut"]);
            assert!(view.edit_target(0).unwrap().is_ok());
            let menu = view.grid_menu_ids(0, 0, 3);
            assert!(
                menu.contains(&"go") && menu.contains(&"go-table"),
                "{menu:?}"
            );
            stage(view, (0, 1), "screw", cx);
            stage(view, (1, 2), "2", cx);
            view.submit_changes(0, false, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.consoles[0].staged.failure, None);
            assert_eq!(names(view), ["screw", "nut"]);
            assert_eq!(rows(view)[1][2].as_deref(), Some("2.0"), "stored as a real");
            view.go_to_referenced(0, 0, 3, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(names(view), ["ada"]);
            view.show_tab(0, 0, cx);
            view.undo_submit(0, true, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(names(view), ["bolt", "nut"]);
            view.copy_as_sql(0, false, cx);
            view.open_export(cx);
            assert_eq!(view.export_table.read(cx).content.as_str(), "items");
        })
        .unwrap();
}

#[gpui::test]
fn a_sqlite_plan_draws_only_the_columns_it_has(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let source = shop(dir.path());
    let window = open(cx, dir.path());
    for analyze in [false, true] {
        window
            .update(cx, |view, _, cx| {
                if view.consoles.is_empty() {
                    view.save_source(source.clone(), None, cx);
                }
                let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
                view.consoles[0].editor.update(cx, |input, cx| {
                    input.set_text(
                        "select * from items i join owners o on o.id = i.owner_id".into(),
                        cx,
                    )
                });
                view.explain(&source, id, analyze, cx);
            })
            .unwrap();
        settle(window, cx);
        window
            .update(cx, |view, _, _| {
                let plan = view.consoles[0].plan.as_ref().expect("a tree");
                assert!(!plan.plan.costs && plan.lines().len() >= 3);
                assert_eq!(plan.plan.analyzed, analyze);
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("database-plan-row-1").is_some());
    }
}

#[gpui::test]
fn a_sqlite_source_is_a_file_in_the_dialog(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    let path = dir.path().join("new notes.db");
    window
        .update(cx, |view, window, cx| {
            view.open_dialog(None, window, cx);
            let (dialog, _) = view.dialog.as_ref().unwrap();
            dialog.clone().update(cx, |dialog, cx| {
                dialog.set_kind(DbKind::Sqlite, cx);
                assert_eq!(dialog.collect(cx).unwrap_err(), "Choose the SQLite file");
                dialog.make_file(&path, cx);
                let source = dialog.collect(cx).unwrap();
                assert_eq!(source.name, "new notes");
                assert_eq!(source.database, path.to_string_lossy());
                assert!(!source.read_only && source.tunnel.is_none());
                assert!(source.host.is_empty() && source.port == 0);
                assert!(!source.save_password, "a file has no password");
                // A file that is there keeps what it holds.
                std::fs::write(&path, "kept").unwrap();
                dialog.make_file(&path, cx);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept");
                // Back to a server: the path is not its database.
                dialog.set_kind(DbKind::Postgres, cx);
                let source = dialog.collect(cx).unwrap();
                assert_eq!((source.port, source.database.as_str()), (5432, ""));
            });
        })
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn a_mongodb_console_asks_for_its_parameters(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    window
        .update(cx, |view, _, cx| {
            view.save_source(mongo_source("m", true), None, cx);
            let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
            view.consoles[0].editor.update(cx, |input, cx| {
                input.set_text(
                    "db.users.deleteMany({ $or: [{ name: {{who}} }] })".into(),
                    cx,
                )
            });
            view.run(&source, id, false, cx);
            assert_eq!(view.param_inputs.len(), 1, "$or is an operator");
            view.param_inputs[0]
                .1
                .update(cx, |i, cx| i.set_text("\"ada\"".into(), cx));
            view.submit_params(cx);
            let (error, bound) = view.consoles[0].error.clone().unwrap();
            assert!(error.message.contains("read-only"));
            assert_eq!(bound, "db.users.deleteMany({ $or: [{ name: \"ada\" }] })");
        })
        .unwrap();
}

/// `SOCODE_TEST_MONGO=host:port`; the test below skips without it.
fn mongo_server(database: &str) -> Option<DataSource> {
    let spec = std::env::var("SOCODE_TEST_MONGO").ok()?;
    let (host, port) = spec.rsplit_once(':')?;
    let mut source = mongo_source("server", false);
    source.host = host.to_owned();
    source.port = port.parse().ok()?;
    source.database = database.to_owned();
    Some(source)
}

#[gpui::test]
fn a_collections_documents_are_edited_followed_and_put_back(cx: &mut TestAppContext) {
    let Some(source) = mongo_server("socode_grid_edit") else {
        return;
    };
    cx.executor().allow_parking();
    let other = runtime()
        .block_on(Connection::connect(&source, None))
        .unwrap();
    let ask = |text: &str| {
        let result = runtime().block_on(other.execute(text, 100)).unwrap();
        result.rows
    };
    ask("db.dropDatabase()");
    ask("db.owners.insertOne({ _id: 7, name: 'ada' })");
    ask(
        "db.items.insertMany([{ _id: 1, name: 'bolt', price: 1.5, owner_id: 7 }, \
         { _id: 2, name: 'nut' }, { _id: 3, name: 'gear', price: 2.5 }])",
    );
    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    window
        .update(cx, |view, _, cx| view.save_source(source, None, cx))
        .unwrap();
    let all = "db.items.find().sort({ _id: 1 })";
    run(window, all, cx);
    let before = window
        .update(cx, |view, _, cx| {
            assert_eq!(view.consoles[0].error, None);
            let before = rows(view);
            let columns = view.shown_result(0).unwrap().columns.clone();
            let at = |name: &str| columns.iter().position(|c| c.name == name).unwrap();
            assert_eq!((at("_id"), at("name")), (0, 1));
            let menu = view.grid_menu_ids(0, 0, at("owner_id"));
            assert!(menu.contains(&"go"), "{menu:?}");
            stage(view, (0, 1), "screw", cx);
            // A field is taken out, and a document deleted.
            view.consoles[0].selected = Some((0, at("price")));
            view.set_default(0, cx);
            view.consoles[0].selected = Some((2, 0));
            view.toggle_delete_rows(0, cx);
            view.submit_changes(0, true, cx);
            before
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.consoles[0].staged.failure, None);
            assert_eq!(names(view), ["screw", "nut"]);
            let columns = view.shown_result(0).unwrap().columns.clone();
            let owner = columns.iter().position(|c| c.name == "owner_id").unwrap();
            view.go_to_referenced(0, 0, owner, cx);
        })
        .unwrap();
    assert_eq!(ask("db.items.find({ price: { $exists: true } })").len(), 0);
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(names(view), ["ada"]);
            view.show_tab(0, 0, cx);
            view.undo_submit(0, true, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.consoles[0].staged.failure, None);
            assert_eq!(rows(view), before);
            view.open_export(cx);
            assert_eq!(view.export_table.read(cx).content.as_str(), "db.items");
            view.copy_result(ExportFormat::SqlInserts, cx);
            let copied = cx.read_from_clipboard().unwrap().text().unwrap();
            assert_eq!(copied.matches(".insertOne({ _id: ").count(), 3, "{copied}");
        })
        .unwrap();
    assert_eq!(ask("db.items.find({ price: 1.5, name: 'bolt' })").len(), 1);
    ask("db.dropDatabase()");
}
