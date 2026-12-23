//! A table's definition opened from its name in a console.

use super::edit::{server_source, settle};
use super::*;

fn catalog() -> sql::Catalog {
    let entry = |schema: &str, table: &str, kind| socode_core::db::CatalogEntry {
        schema: schema.into(),
        table: table.into(),
        kind,
        column: "id".into(),
        type_name: "integer".into(),
    };
    sql::Catalog::from_entries(vec![
        entry("audit", "items", TableKind::Table),
        entry("public", "items", TableKind::Table),
        entry("public", "Order Items", TableKind::Table),
        entry("public", "totals", TableKind::View),
        entry("shop", "owners", TableKind::Table),
    ])
}

#[test]
fn a_name_leads_to_the_table_the_catalog_knows() {
    let catalog = catalog();
    let at = |path: Option<&str>, text: &str, name: &str| {
        let offset = text.find(name).unwrap() + 1;
        sql::table_at(&catalog, path, text, offset).map(|(schema, table, _)| (schema, table))
    };
    let found = |schema: &str, table: &str| Some((schema.to_owned(), table.to_owned()));

    assert_eq!(
        at(None, "select * from items;", "items"),
        found("public", "items")
    );
    assert_eq!(
        at(None, "select * from ITEMS", "ITEMS"),
        found("public", "items")
    );
    assert_eq!(
        at(Some("audit, public"), "select * from items", "items"),
        found("audit", "items")
    );
    assert_eq!(
        at(None, "select * from audit.items", "items"),
        found("audit", "items")
    );
    assert_eq!(
        at(None, "select * from owners", "owners"),
        found("shop", "owners")
    );
    assert_eq!(
        at(None, "select * from \"Order Items\"", "Items"),
        found("public", "Order Items")
    );
    assert_eq!(
        at(None, "select * from public.\"Order Items\"", "Order"),
        found("public", "Order Items")
    );
    // An alias, in its own statement only.
    assert_eq!(
        at(None, "select ow.id from shop.owners ow", "ow.id"),
        found("shop", "owners")
    );
    assert_eq!(
        at(None, "select ow.id; select 1 from owners ow", "ow.id"),
        None
    );
    // Columns, keywords, comments, strings and unknown names lead nowhere.
    assert_eq!(at(None, "select i.items from totals i", "items"), None);
    assert_eq!(at(None, "select * from items", "select"), None);
    assert_eq!(at(None, "-- items\nselect 1", "items"), None);
    assert_eq!(at(None, "select 'items'", "items"), None);
    assert_eq!(at(None, "select * from missing", "missing"), None);
    assert_eq!(sql::table_at(&catalog, None, "", 0), None);
    assert_eq!(sql::table_at(&catalog, None, "ş.items", 3), None);
}

#[gpui::test]
fn a_definition_is_a_tab_beside_the_consoles(cx: &mut TestAppContext) {
    cx.update(input::bind);
    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            view.save_source(local_source("a"), None, cx);
            let source = view.consoles[0].source.clone();
            *view.catalog_for(&source).write().unwrap() = catalog();
            let editor = view.consoles[0].editor.clone();
            editor.update(cx, |input, cx| {
                input.set_text("select * from items".into(), cx);
            });
            window.focus(&editor.focus_handle(cx), cx);
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.dispatch_action(input::GoToDefinition);
    visual.run_until_parked();
    window
        .update(visual, |view, window, cx| {
            assert_eq!(view.shown_definition(), Some(0));
            assert_eq!(view.definitions[0].title(), "public.items");
            assert!(view.active_index().is_none(), "no console is acted on");
            let editor = &view.definitions[0].editor;
            assert!(editor.focus_handle(cx).is_focused(window));
            assert_eq!(view.notice.as_deref(), Some("Connect first"));
            assert_eq!(
                view.consoles[0].editor.read(cx).content.as_ref(),
                "select * from items"
            );
        })
        .unwrap();
    assert!(visual.debug_bounds("database-definition").is_some());

    // The console's tab brings it back; the definition keeps its own.
    window
        .update(visual, |view, window, cx| {
            let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
            view.activate(&source, id, window, cx);
            assert!(view.active_index().is_some());
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("database-definition").is_none());
    let tab = visual.debug_bounds("database-definition-tab-0").unwrap();
    visual.simulate_click(tab.center(), gpui::Modifiers::default());
    assert!(visual.debug_bounds("database-definition").is_some());

    // The same table has one tab; closing it goes back to the console.
    window
        .update(visual, |view, _, cx| {
            let source = view.consoles[0].source.clone();
            view.open_definition(&source, "public", "items", TableKind::Table, cx);
            assert_eq!(view.definitions.len(), 1);
        })
        .unwrap();
    visual.run_until_parked();
    let close = visual.debug_bounds("database-definition-close-0").unwrap();
    visual.simulate_click(close.center(), gpui::Modifiers::default());
    window
        .update(visual, |view, window, cx| {
            assert!(view.definitions.is_empty());
            let console = view.active_console().expect("the console again");
            assert!(console.editor.focus_handle(cx).is_focused(window));
        })
        .unwrap();
}

#[gpui::test]
fn a_definition_is_read_from_the_server(cx: &mut TestAppContext) {
    let Some(source) = server_source() else {
        return;
    };
    cx.executor().allow_parking();
    let other = runtime()
        .block_on(Connection::connect(&source, None))
        .unwrap();
    let run = |sql: &str| {
        runtime().block_on(other.execute(sql, 1)).unwrap();
    };
    run("drop schema if exists socode_definition cascade; \
         create schema socode_definition; \
         create table socode_definition.rules (id serial primary key, name varchar not null); \
         create index rules_name on socode_definition.rules (name)");
    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    window
        .update(cx, |view, _, cx| {
            view.save_source(source, None, cx);
            let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
            view.consoles[0]
                .editor
                .update(cx, |input, cx| input.set_text("select 1".into(), cx));
            view.run(&source, id, false, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            let source = view.consoles[0].source.clone();
            view.open_definition(&source, "socode_definition", "rules", TableKind::Table, cx);
            assert!(view.definitions[0].loading);
        })
        .unwrap();
    for _ in 0..500 {
        cx.run_until_parked();
        let loading = window
            .update(cx, |view, _, _| view.definitions[0].loading)
            .unwrap();
        if !loading {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let text = window
        .update(cx, |view, _, cx| {
            view.definitions[0].editor.read(cx).content.to_string()
        })
        .unwrap();
    run("drop schema socode_definition cascade");
    assert!(
        text.starts_with("create table socode_definition.rules ("),
        "{text}"
    );
    assert!(text.contains("PRIMARY KEY (id)"), "{text}");
    assert!(text.contains("CREATE INDEX rules_name"), "{text}");
}
