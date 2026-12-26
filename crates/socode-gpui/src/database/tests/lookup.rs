//! Going from a cell to a row of any table: the list of tables, the list of
//! columns, and the tab the row opens in.

use super::edit::{server_source, settle};
use super::*;
use crate::database::lookup::{column_rows, table_rows};
use crate::popover::MenuItem;
use socode_core::db::{CatalogEntry, ColumnInfo, TableKind};

/// (id, label, value) of each row, and a note as its text alone.
fn shown(items: Vec<MenuItem>) -> Vec<(String, String, String)> {
    (items.into_iter())
        .map(|item| match item {
            MenuItem::Action(a) => (
                a.id.to_string(),
                a.label.to_string(),
                a.value.unwrap_or_default().to_string(),
            ),
            MenuItem::Note(text) => (String::new(), text.to_string(), String::new()),
            _ => panic!("only rows and notes"),
        })
        .collect()
}

fn names(items: Vec<MenuItem>) -> Vec<String> {
    (shown(items).into_iter())
        .map(|(_, table, schema)| format!("{schema}.{table}"))
        .collect()
}

#[test]
fn the_list_of_tables_filters_and_tells_schemas_apart() {
    let tables: Vec<(String, String)> = [
        ("crm", "orders"),
        ("public", "old_orders"),
        ("public", "order_lines"),
        ("public", "orders"),
        ("public", "users"),
    ]
    .map(|(schema, table)| (schema.to_owned(), table.to_owned()))
    .to_vec();
    assert_eq!(table_rows(&tables, "").len(), 5);
    // The name itself first, then names that start with it, then the rest.
    assert_eq!(
        names(table_rows(&tables, "ORDERS")),
        ["crm.orders", "public.orders", "public.old_orders"]
    );
    assert_eq!(names(table_rows(&tables, "crm.or")), ["crm.orders"]);
    assert_eq!(
        shown(table_rows(&tables, "users"))[0].0,
        "table:4",
        "an id is the table's place in the whole list"
    );
    assert_eq!(shown(table_rows(&tables, "zzz"))[0].1, "No matching tables");
    assert_eq!(
        shown(table_rows(&[], ""))[0].1,
        "The tables are not loaded yet"
    );

    let many: Vec<_> = (0..500)
        .map(|n| ("public".to_owned(), format!("t{n:03}")))
        .collect();
    let rows = shown(table_rows(&many, "t"));
    assert_eq!(rows.len(), 201);
    assert_eq!(rows[200].1, "300 more: type to narrow the list");
}

#[test]
fn the_list_of_columns_starts_with_the_key() {
    let columns: Vec<ColumnInfo> = [("note", false), ("a", true), ("b", true)]
        .map(|(name, primary_key)| ColumnInfo {
            name: name.into(),
            type_name: "text".into(),
            nullable: false,
            default: None,
            primary_key,
        })
        .to_vec();
    let labels = |query: &str| -> Vec<String> {
        (shown(column_rows(&columns, query)).into_iter())
            .map(|(id, label, _)| format!("{id} {label}"))
            .collect()
    };
    assert_eq!(labels(""), ["column:1 a", "column:2 b", "column:0 note"]);
    assert_eq!(labels("NO"), ["column:0 note"]);
    assert_eq!(labels("x"), [" No matching columns"]);
}

fn entry(schema: &str, table: &str) -> CatalogEntry {
    CatalogEntry {
        schema: schema.into(),
        table: table.into(),
        kind: TableKind::Table,
        column: "id".into(),
        type_name: "integer".into(),
    }
}

/// A console that shows [`sample`], beside a catalog of two tables.
fn open_sample(cx: &mut TestAppContext, dir: &std::path::Path) -> WindowHandle<DatabaseView> {
    let window = open(cx, dir);
    window
        .update(cx, |view, _, cx| {
            view.save_source(local_source("a"), None, cx);
            let console = &mut view.consoles[0];
            console.all = vec![Arc::new(sample())];
            console.forget_tabs();
            console.select_result(0);
            let source = console.source.clone();
            *view.catalog_for(&source).write().unwrap() =
                sql::Catalog::from_entries(vec![entry("public", "orders"), entry("crm", "users")]);
        })
        .unwrap();
    window
}

#[gpui::test]
fn the_list_of_tables_works_from_the_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_sample(cx, dir.path());
    cx.update(crate::popover::bind);
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let open_list = |visual: &mut gpui::VisualTestContext| {
        window
            .update(visual, |view, window, cx| {
                let at = gpui::point(gpui::px(200.), gpui::px(120.));
                view.open_grid_menu(0, 0, 0, at, window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        let entry = visual.debug_bounds("menu-action-go-table").expect("drawn");
        visual.simulate_click(entry.center(), gpui::Modifiers::default());
        visual.run_until_parked();
    };
    open_list(visual);
    assert!(visual.debug_bounds("menu-action-table:0").is_some());
    visual.simulate_input("ord");
    visual.run_until_parked();
    window
        .update(visual, |view, _, cx| {
            let lookup = view.row_lookup.as_ref().expect("the list");
            assert_eq!(lookup.menu.read(cx).query(cx), "ord");
            assert_eq!(names(lookup.menu.read(cx).rows(cx)), ["public.orders"]);
        })
        .unwrap();

    // Escape closes only the list, and gives the grid its keys back.
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    window
        .update(visual, |view, window, _| {
            assert!(view.row_lookup.is_none());
            assert!(view.grid_focus.is_focused(window));
        })
        .unwrap();

    // Enter picks from the field and from the rows. Without a connection
    // that is said, and the result stays.
    for keys in ["enter", "down enter"] {
        open_list(visual);
        visual.simulate_input("user");
        visual.simulate_keystrokes(keys);
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                assert!(view.row_lookup.is_none(), "{keys}");
                assert_eq!(
                    view.notice.take().as_deref(),
                    Some("The console's connection is closed")
                );
                assert_eq!(view.consoles[0].all.len(), 1);
            })
            .unwrap();
    }
}

#[gpui::test]
fn tables_that_load_late_join_the_open_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_sample(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            let source = view.consoles[0].source.clone();
            let loaded = std::mem::take(&mut *view.catalog_for(&source).write().unwrap());
            view.open_row_lookup((0, 0, 0), gpui::Point::default(), window, cx);
            let rows = |view: &DatabaseView, cx: &gpui::App| {
                let lookup = view.row_lookup.as_ref().unwrap();
                shown(lookup.menu.read(cx).rows(cx))
            };
            assert_eq!(rows(view, cx)[0].1, "The tables are not loaded yet");
            *view.catalog_for(&source).write().unwrap() = loaded;
            view.catalog_loaded(&source, cx);
            assert_eq!(rows(view, cx).len(), 2);
        })
        .unwrap();
}

/// Picks `id` in the open list, once it has it.
fn pick(window: WindowHandle<DatabaseView>, cx: &mut TestAppContext, id: &str) {
    window
        .update(cx, |view, window, cx| {
            view.pick_in_lookup(id, window, cx);
        })
        .unwrap();
    settle(window, cx);
}

#[gpui::test]
fn a_cell_leads_to_rows_of_any_table_on_a_server(cx: &mut TestAppContext) {
    let Some(source) = server_source() else {
        return;
    };
    cx.executor().allow_parking();
    let other = runtime()
        .block_on(Connection::connect(&source, None))
        .unwrap();
    runtime()
        .block_on(other.execute(
            "drop schema if exists socode_lookup cascade; \
             create schema socode_lookup; \
             create table socode_lookup.\"Users\" (id int primary key, name text); \
             create table socode_lookup.members (team int, person int, primary key (team, person)); \
             insert into socode_lookup.\"Users\" values (7, 'ada'); \
             insert into socode_lookup.members values (1, 7), (2, 7), (2, 8)",
            0,
        ))
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    window
        .update(cx, |view, _, cx| {
            view.save_source(source, None, cx);
            let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
            view.consoles[0].editor.update(cx, |input, cx| {
                input.set_text("select 7 as hit, 'x' as word, 99 as miss".into(), cx)
            });
            view.run(&source, id, false, cx);
        })
        .unwrap();
    settle(window, cx);
    // Opens the list on a cell of the first tab and picks a table by name.
    let go = |cx: &mut TestAppContext, col: usize, table: &str| {
        let id = window
            .update(cx, |view, window, cx| {
                view.notice = None;
                view.show_tab(0, 0, cx);
                let source = view.consoles[0].source.clone();
                *view.catalog_for(&source).write().unwrap() = sql::Catalog::from_entries(vec![
                    entry("socode_lookup", "Users"),
                    entry("socode_lookup", "members"),
                ]);
                view.open_row_lookup((0, 0, col), gpui::Point::default(), window, cx);
                let lookup = view.row_lookup.as_ref().unwrap();
                let rows = shown(lookup.menu.read(cx).rows(cx));
                (rows.into_iter().find(|(_, label, _)| label == table))
                    .unwrap()
                    .0
            })
            .unwrap();
        pick(window, cx, &id);
    };
    let state = |cx: &mut TestAppContext| {
        window
            .update(cx, |view, _, _| {
                let console = &view.consoles[0];
                let rows = view.shown_result(0).unwrap().rows.len();
                (console.current, console.all.len(), rows)
            })
            .unwrap()
    };

    go(cx, 0, "Users");
    assert_eq!(state(cx), (1, 2, 1), "the row opens in a tab of its own");
    go(cx, 0, "Users");
    assert_eq!(state(cx), (1, 2, 1), "and again in the same one");
    go(cx, 2, "Users");
    assert_eq!(state(cx), (2, 3, 0), "no match is an empty tab");

    go(cx, 1, "Users");
    assert_eq!(state(cx), (0, 3, 1), "an error leaves the result");
    window
        .update(cx, |view, _, _| {
            let notice = view.notice.as_deref().unwrap_or_default();
            assert!(notice.contains("invalid input syntax"), "{notice}");
        })
        .unwrap();

    // A key of two columns: the column is asked for.
    go(cx, 0, "members");
    window
        .update(cx, |view, _, cx| {
            let lookup = view.row_lookup.as_ref().expect("the list of columns");
            let rows = shown(lookup.menu.read(cx).rows(cx));
            let labels: Vec<&str> = rows.iter().map(|(_, label, _)| label.as_str()).collect();
            assert_eq!(labels, ["team", "person"]);
        })
        .unwrap();
    pick(window, cx, "column:1");
    assert_eq!(state(cx), (3, 4, 2));
    window
        .update(cx, |view, _, cx| {
            view.close_tab(0, 3, cx);
            assert_eq!(view.consoles[0].all.len(), 3);
        })
        .unwrap();
}
