//! Rows staged in the grid: added, cloned and deleted rows, defaults, the
//! row form, the preview, what a submit and its undo leave in the grid, and
//! result tabs that keep what they staged.

use super::*;
use crate::database::edit::FieldMode;
use socode_core::db::edit::{Applied, ColumnMeta, ForeignKey, Spread, TableMeta, WriteError};

fn column(name: &str, base_type: &str, nullable: bool) -> ColumnMeta {
    ColumnMeta {
        name: name.into(),
        type_name: base_type.into(),
        base_type: base_type.into(),
        nullable,
        ..ColumnMeta::default()
    }
}

const COLUMNS: [&str; 5] = ["id", "name", "qty", "active", "owner_id"];

/// `public.items (id, name, qty, active, owner_id)`: `id` is filled by the
/// server, `owner_id` refers to `owners`, and `parts` goes with a deleted
/// item.
fn items() -> EditTarget {
    EditTarget {
        schema: "public".into(),
        table: "items".into(),
        columns: COLUMNS.iter().map(|c| Some((*c).to_owned())).collect(),
        key: vec![0],
        meta: TableMeta {
            columns: vec![
                ColumnMeta {
                    default: Some("nextval('items_id_seq')".into()),
                    ..column("id", "int4", false)
                },
                column("name", "text", false),
                column("qty", "int4", true),
                ColumnMeta {
                    default: Some("true".into()),
                    ..column("active", "bool", false)
                },
                column("owner_id", "int4", true),
            ],
            foreign_keys: vec![ForeignKey {
                name: "items_owner".into(),
                columns: vec!["owner_id".into()],
                schema: "public".into(),
                table: "owners".into(),
                ref_columns: vec!["id".into()],
            }],
            spreads: vec![Spread {
                schema: "public".into(),
                table: "parts".into(),
                columns: vec!["id".into()],
                on_delete: Some("cascade"),
                on_update: None,
            }],
        },
    }
}

fn cells(values: [Option<&str>; 5]) -> Vec<Option<String>> {
    values.iter().map(|v| v.map(str::to_owned)).collect()
}

fn items_result() -> QueryResult {
    QueryResult {
        statement: "select * from items".into(),
        columns: COLUMNS
            .iter()
            .map(|c| ResultColumn { name: (*c).into() })
            .collect(),
        rows: vec![
            cells([Some("1"), Some("bolt"), Some("5"), Some("true"), Some("7")]),
            cells([Some("2"), Some("nut"), None, Some("false"), None]),
            cells([Some("3"), Some("gear"), Some("1"), Some("true"), Some("7")]),
        ],
        ..sample()
    }
}

/// A key with Cmd held.
fn cmd(name: &str, shift: bool) -> gpui::KeyDownEvent {
    let mut event = key(name, shift);
    event.keystroke.modifiers.platform = true;
    event
}

/// A window whose first console shows `items`, on a source that can write.
fn open_items(cx: &mut TestAppContext, dir: &std::path::Path) -> WindowHandle<DatabaseView> {
    let window = open(cx, dir);
    window
        .update(cx, |view, _, cx| {
            let mut source = local_source("a");
            source.read_only = false;
            view.save_source(source, None, cx);
            let console = &mut view.consoles[0];
            console.all = vec![Arc::new(items_result())];
            console.targets = vec![Some(Ok(items()))];
            console.bools = vec![vec![3]];
            console.forget_tabs();
            console.select_result(0);
        })
        .unwrap();
    window
}

fn type_in_cell(
    view: &mut DatabaseView,
    text: &str,
    window: &mut Window,
    cx: &mut Context<DatabaseView>,
) {
    view.grid_key(&key("enter", false), window, cx);
    assert!(view.cell_edit.is_some(), "the cell opens its editor");
    view.cell_input
        .update(cx, |i, cx| i.set_text(text.into(), cx));
    view.commit_cell_edit(cx);
}

/// [`type_in_cell`] with the editor opened on `cell`, the selection kept.
fn type_in_cell_at(
    view: &mut DatabaseView,
    cell: (usize, usize),
    text: &str,
    window: &mut Window,
    cx: &mut Context<DatabaseView>,
) {
    view.open_cell(0, cell.0, cell.1, window, cx);
    assert!(view.cell_edit.is_some(), "the cell opens its editor");
    view.cell_input
        .update(cx, |i, cx| i.set_text(text.into(), cx));
    view.commit_cell_edit(cx);
}

fn shown_rows(view: &DatabaseView) -> Vec<Vec<Option<String>>> {
    view.shown_result(0).unwrap().rows.clone()
}

#[gpui::test]
fn rows_are_added_cloned_and_deleted_and_each_step_is_undone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            view.consoles[0].selected = Some((0, 1));
            view.grid_key(&cmd("n", false), window, cx);
            let console = &view.consoles[0];
            assert_eq!(console.result.as_ref().unwrap().rows.len(), 4);
            assert_eq!(
                console.selected,
                Some((3, 1)),
                "the cursor is on the new row"
            );
            assert_eq!(console.pending_summary(), "1 change (1 added)");

            type_in_cell(view, "washer", window, cx);
            assert_eq!(view.cell_value(0, 3, 1).as_deref(), Some("washer"));
            assert_eq!(view.consoles[0].pending(), 1, "a new row is one change");

            // A copy leaves the key to the server.
            view.consoles[0].selected = Some((0, 0));
            view.grid_key(&cmd("d", false), window, cx);
            assert_eq!(shown_rows(view).len(), 5);
            assert_eq!(view.cell_value(0, 4, 1).as_deref(), Some("bolt"));
            assert!(!view.consoles[0].edits.contains_key(&(4, 0)));
            assert_eq!(view.consoles[0].edits.get(&(4, 4)), Some(&Some("7".into())));

            // A loaded row is marked; its cells are not edited meanwhile.
            view.consoles[0].selected = Some((1, 1));
            view.grid_key(&cmd("backspace", false), window, cx);
            assert!(view.consoles[0].staged.deleted.contains(&1));
            assert_eq!(
                view.consoles[0].pending_summary(),
                "3 changes (2 added, 1 deleted)"
            );
            view.grid_key(&key("backspace", false), window, cx);
            view.grid_key(&key("enter", false), window, cx);
            assert!(view.cell_edit.is_none());
            assert!(!view.consoles[0].edits.keys().any(|(row, _)| *row == 1));
            view.grid_key(&cmd("backspace", false), window, cx);
            assert!(view.consoles[0].staged.deleted.is_empty(), "again keeps it");

            // A new row goes away, and the rows after it move up.
            view.consoles[0].selected = Some((3, 0));
            view.grid_key(&cmd("backspace", false), window, cx);
            assert_eq!(shown_rows(view).len(), 4);
            assert_eq!(view.cell_value(0, 3, 1).as_deref(), Some("bolt"));
            assert_eq!(view.consoles[0].staged.added, 1);

            view.grid_key(&cmd("z", false), window, cx);
            assert_eq!(shown_rows(view).len(), 5);
            assert_eq!(view.cell_value(0, 3, 1).as_deref(), Some("washer"));
            view.grid_key(&cmd("z", true), window, cx);
            assert_eq!(shown_rows(view).len(), 4);

            view.revert_edits(cx);
            assert_eq!(shown_rows(view), items_result().rows);
            assert_eq!(view.consoles[0].pending(), 0);
            view.grid_key(&cmd("z", false), window, cx);
            assert_eq!(shown_rows(view).len(), 4, "Revert is a step too");
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn a_typed_value_fills_the_block_and_nothing_typed_is_null(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            view.consoles[0].selected = Some((0, 2));
            type_in_cell(view, "", window, cx);
            assert_eq!(view.consoles[0].edits.get(&(0, 2)), Some(&None));
            view.consoles[0].selected = Some((0, 1));
            type_in_cell(view, "", window, cx);
            assert_eq!(
                view.consoles[0].edits.get(&(0, 1)),
                Some(&Some(String::new())),
                "in a text column it is the empty string"
            );
            view.revert_edits(cx);

            view.consoles[0].anchor = Some((0, 1));
            view.consoles[0].selected = Some((2, 2));
            type_in_cell(view, "9", window, cx);
            let rows = shown_rows(view);
            assert!(
                (rows.iter()).all(|r| r[1].as_deref() == Some("9") && r[2].as_deref() == Some("9"))
            );
            assert_eq!(view.consoles[0].pending(), 6);
            view.grid_key(&cmd("z", false), window, cx);
            assert_eq!(
                view.consoles[0].pending(),
                0,
                "one step takes the block back"
            );

            // Each column of a block reads nothing typed its own way.
            view.consoles[0].anchor = Some((0, 1));
            view.consoles[0].selected = Some((0, 2));
            type_in_cell(view, "", window, cx);
            let console = &view.consoles[0];
            assert_eq!(console.edits.get(&(0, 1)), Some(&Some(String::new())));
            assert_eq!(console.edits.get(&(0, 2)), Some(&None));
            view.revert_edits(cx);
            // An editor closed as it was opened stages nothing, in a block too.
            view.consoles[0].anchor = Some((0, 1));
            view.consoles[0].selected = Some((2, 2));
            type_in_cell(view, "1", window, cx);
            assert_eq!(view.consoles[0].pending(), 0);

            // A column the server computes is not edited.
            if let Some(Ok(target)) = &mut view.consoles[0].targets[0] {
                target.meta.columns[2].generated = true;
            }
            assert_eq!(
                view.column_editable(0, 2),
                Some(Err("The column is generated"))
            );
            assert_eq!(view.unset_label(0, 2), "generated");
            assert_eq!(view.unset_label(0, 0), "default");
            view.consoles[0].anchor = Some((0, 1));
            view.consoles[0].selected = Some((0, 2));
            type_in_cell_at(view, (0, 1), "9", window, cx);
            assert_eq!(view.consoles[0].edits.len(), 1, "only the name took it");
            view.revert_edits(cx);
            if let Some(Ok(target)) = &mut view.consoles[0].targets[0] {
                target.meta.columns[2].generated = false;
            }

            // A boolean is picked from its values, for the block too.
            view.consoles[0].anchor = Some((0, 3));
            view.consoles[0].selected = Some((1, 3));
            view.grid_key(&key("enter", false), window, cx);
            assert!(view.cell_edit.is_none());
            let open = view.grid_menu.take().expect("the list of values");
            view.run_grid_action("value:false", &open, window, cx);
            assert_eq!(view.consoles[0].edits.len(), 1, "row 2 already holds it");
            assert_eq!(view.cell_value(0, 0, 3).as_deref(), Some("false"));
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn a_cell_takes_its_default_and_goes_back_to_what_was_loaded(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            view.consoles[0].selected = Some((0, 3));
            view.set_default(0, cx);
            assert!(view.consoles[0].staged.defaults.contains(&(0, 3)));
            let sql = view.batch(0).unwrap().sql;
            assert_eq!(sql.len(), 1);
            assert!(sql[0].contains("\"active\" = DEFAULT"), "{}", sql[0]);

            let ids = view.grid_menu_ids(0, 0, 3);
            assert!(ids.contains(&"revert-cell") && ids.contains(&"revert-row"));
            let untouched = view.grid_menu_ids(0, 1, 3);
            assert!(!untouched.contains(&"revert-cell") && !untouched.contains(&"revert-row"));
            assert!(untouched.contains(&"delete") && untouched.contains(&"copy-as"));
            assert!(view.grid_menu_ids(0, 0, 4).contains(&"go"));
            assert!(
                !view.grid_menu_ids(0, 1, 4).contains(&"go"),
                "NULL leads nowhere"
            );
            assert!(view.grid_menu_ids(0, 0, 1).contains(&"go-table"));
            assert!(!view.grid_menu_ids(0, 1, 4).contains(&"go-table"));

            view.revert_cells(0, cx);
            assert_eq!(view.consoles[0].pending(), 0);
            assert!(view.consoles[0].staged.defaults.is_empty());

            // Typing over a default makes it a value again, and so does NULL.
            view.set_default(0, cx);
            view.consoles[0].selected = Some((0, 2));
            view.set_default(0, cx);
            assert_eq!(view.consoles[0].staged.defaults.len(), 2);
            type_in_cell(view, "8", window, cx);
            assert!(!view.consoles[0].staged.defaults.contains(&(0, 2)));
            view.consoles[0].selected = Some((0, 3));
            view.set_null(0, cx);
            assert!(view.consoles[0].staged.defaults.is_empty());
            view.revert_rows(0, cx);
            assert_eq!(view.consoles[0].pending(), 0);

            // A read-only source still copies rows and follows keys.
            view.sources[0].read_only = true;
            let ids = view.grid_menu_ids(0, 0, 4);
            for id in ["edit", "null", "form", "add", "clone", "delete"] {
                assert!(!ids.contains(&id), "{id} needs a source that can write");
            }
            assert!(ids.contains(&"go") && ids.contains(&"copy-as"));
            assert!(ids.contains(&"go-table"));
            view.grid_key(&cmd("n", false), window, cx);
            assert_eq!(shown_rows(view).len(), 3, "the key is not the grid's there");
            view.add_row(0, Vec::new(), cx);
            assert_eq!(shown_rows(view).len(), 3);
            assert_eq!(view.notice.as_deref(), Some("Read-only data source"));
        })
        .unwrap();
}

#[gpui::test]
fn result_tabs_keep_what_they_staged(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            let console = &mut view.consoles[0];
            let mut second = items_result();
            second.statement = "select * from items where qty > 0".into();
            console.all.push(Arc::new(second));
            console.targets.push(Some(Ok(items())));
            console.bools.push(vec![3]);

            view.consoles[0].selected = Some((0, 1));
            type_in_cell(view, "screw", window, cx);
            view.show_tab(0, 1, cx);
            let console = &view.consoles[0];
            assert_eq!((console.current, console.pending()), (1, 0));
            assert_eq!((console.pending_in(0), console.pending_all()), (1, 1));
            assert_eq!(view.cell_value(0, 0, 1).as_deref(), Some("bolt"));

            view.add_row(0, Vec::new(), cx);
            view.show_tab(0, 0, cx);
            let console = &view.consoles[0];
            assert_eq!(console.selected, Some((0, 1)), "the cursor comes back too");
            assert_eq!((console.pending(), console.pending_in(1)), (1, 1));
            assert_eq!(view.cell_value(0, 0, 1).as_deref(), Some("screw"));
            assert_eq!(
                console.all[1].rows.len(),
                4,
                "the other tab keeps its new row"
            );

            assert!(view.holds_edits(0, cx));
            assert_eq!(
                view.notice.as_deref(),
                Some("Submit or revert 2 changes first")
            );

            // A foreign key's row is a tab of its own, which can be closed.
            assert!(view.leads_somewhere(0, 0, 4));
            assert!(!view.leads_somewhere(0, 1, 4) && !view.leads_somewhere(0, 0, 1));
            let mut owner = sample();
            owner.statement = "SELECT * FROM \"public\".\"owners\" WHERE \"id\" = '7'".into();
            view.add_tab(0, owner, Vec::new(), None);
            let console = &view.consoles[0];
            assert_eq!((console.current, console.all.len()), (2, 3));
            assert!(!console.on_run_tab() && console.page().is_none());
            assert_eq!(console.pending_in(0), 1);

            view.show_tab(0, 0, cx);
            view.go_to_referenced(0, 0, 4, cx);
            assert_eq!(view.consoles[0].current, 2, "the row's tab is shown again");
            assert!(!view.consoles[0].running);

            view.close_tab(0, 1, cx);
            assert_eq!(view.consoles[0].all.len(), 3, "a run's tab does not close");
            view.close_tab(0, 2, cx);
            let console = &view.consoles[0];
            assert_eq!((console.current, console.all.len()), (1, 2));
            assert_eq!(
                console.pending(),
                1,
                "and the tab before it is shown as it was"
            );
        })
        .unwrap();
    cx.refresh().unwrap();
}

/// Deletes item 3, renames item 1 and adds a row named "washer".
fn stage_three(view: &mut DatabaseView, window: &mut Window, cx: &mut Context<DatabaseView>) {
    view.consoles[0].selected = Some((2, 0));
    view.toggle_delete_rows(0, cx);
    view.consoles[0].selected = Some((0, 1));
    type_in_cell(view, "screw", window, cx);
    view.add_row(0, vec![(1, Some("washer".into()))], cx);
}

#[gpui::test]
fn the_preview_lists_the_statements_and_what_they_spread_to(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            stage_three(view, window, cx);
            // A delete that goes on to another table is shown before it runs.
            view.submit_edits(cx);
            assert!(!view.consoles[0].running);
            let preview = view.change_preview.as_ref().expect("the preview");
            let labels: Vec<&str> = preview.lines.iter().map(|(label, _)| *label).collect();
            assert_eq!(labels, ["delete", "update", "insert"]);
            assert!(
                (preview.lines[0].1)
                    .starts_with("DELETE FROM \"public\".\"items\" WHERE \"id\" = '3'"),
                "{}",
                preview.lines[0].1
            );
            assert!(
                (preview.lines[2].1)
                    .starts_with("INSERT INTO \"public\".\"items\" (\"name\") VALUES ('washer')"),
                "{}",
                preview.lines[2].1
            );
            assert_eq!(
                preview.warnings,
                ["Deleting from items also deletes rows in public.parts (on delete cascade)."]
            );
            assert_eq!(preview.expect, None);

            // On a production source the word has to be typed.
            view.sources[0].production = true;
            view.grid_key(&cmd("p", true), window, cx);
            assert_eq!(
                view.change_preview.as_ref().unwrap().expect.as_deref(),
                Some("SUBMIT")
            );
            view.confirm_change_preview(cx);
            assert!(view.change_preview.is_some());
            assert_eq!(view.notice.as_deref(), Some("Type SUBMIT to go ahead"));
            view.confirm_input
                .update(cx, |input, cx| input.set_text("SUBMIT".into(), cx));
            view.confirm_change_preview(cx);
            assert!(view.change_preview.is_none());
            assert_eq!(
                view.notice.as_deref(),
                Some("The console's connection is closed")
            );
            assert_eq!(view.consoles[0].pending(), 3, "nothing staged is lost");
        })
        .unwrap();
    cx.refresh().unwrap();
}

fn applied(rows: Vec<Vec<Option<String>>>) -> Applied {
    let names: Vec<String> = COLUMNS.iter().map(|c| (*c).to_owned()).collect();
    Applied {
        rows: rows.into_iter().map(|row| (names.clone(), row)).collect(),
        in_transaction: false,
    }
}

#[gpui::test]
fn a_submit_shows_what_was_stored_and_can_be_undone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            stage_three(view, window, cx);

            // A row that changed since it was loaded: nothing is saved, and
            // the row is marked.
            let batch = view.batch(0).unwrap();
            let failed = WriteError {
                at: Some(1),
                matched: Some(0),
                message: String::new(),
                detail: None,
                hint: None,
            };
            view.finish_submit(0, batch, Some(Err(failed)), cx);
            assert_eq!(view.consoles[0].staged.failed, Some(0));
            let failure = view.consoles[0].staged.failure.clone().unwrap();
            assert_eq!(
                failure.title,
                "Row 1 (id = 1) was not updated. Nothing was saved."
            );
            assert!(failure.reason.starts_with("It matched no row"));
            assert_eq!(view.consoles[0].pending(), 3);
            assert!(view.consoles[0].last_submit.is_none());
            assert_eq!(
                view.undo_refusal(0),
                Some("Nothing was submitted in this console")
            );

            // The server's rows, booleans as it spells them.
            let batch = view.batch(0).unwrap();
            let stored = applied(vec![
                cells([Some("3"), Some("gear"), Some("1"), Some("t"), Some("7")]),
                cells([Some("1"), Some("screw"), Some("5"), Some("t"), Some("7")]),
                cells([Some("10"), Some("washer"), None, Some("t"), None]),
            ]);
            view.finish_submit(0, batch, Some(Ok(stored)), cx);
            assert_eq!(
                shown_rows(view),
                [
                    cells([Some("1"), Some("screw"), Some("5"), Some("true"), Some("7")]),
                    cells([Some("2"), Some("nut"), None, Some("false"), None]),
                    cells([Some("10"), Some("washer"), None, Some("true"), None]),
                ]
            );
            let console = &view.consoles[0];
            assert_eq!((console.pending(), console.staged.added), (0, 0));
            assert_eq!(console.note.as_deref(), Some("Saved 3 rows"));
            assert_eq!(view.undo_refusal(0), None);

            // The undo runs the other way round, and is shown first.
            view.undo_submit(0, false, cx);
            let preview = view.change_preview.as_ref().expect("the undo's statements");
            assert!(preview.undo);
            let labels: Vec<&str> = preview.lines.iter().map(|(label, _)| *label).collect();
            assert_eq!(labels, ["delete", "update", "insert"]);
            assert!(preview.lines[0].1.contains("\"id\" = '10'"));
            assert!(preview.lines[1].1.contains("\"name\" = 'bolt'"));
            assert!(preview.lines[2].1.contains("'gear'"));
            assert_eq!(preview.warnings.len(), 1, "child rows are not restored");
            view.close_edit_dialogs();

            let restored = applied(vec![
                cells([Some("10"), Some("washer"), None, Some("t"), None]),
                cells([Some("1"), Some("bolt"), Some("5"), Some("t"), Some("7")]),
                cells([Some("3"), Some("gear"), Some("1"), Some("t"), Some("7")]),
            ]);
            // A step staged and taken back after the submit holds the rows
            // as they were then.
            view.consoles[0].selected = Some((0, 1));
            type_in_cell(view, "x", window, cx);
            view.grid_key(&cmd("z", false), window, cx);
            assert_eq!(view.consoles[0].pending(), 0);
            view.finish_undo(0, Some(Ok(restored)), cx);
            assert_eq!(shown_rows(view), items_result().rows);
            assert!(view.consoles[0].last_submit.is_none());
            view.grid_key(&cmd("z", true), window, cx);
            assert_eq!(
                shown_rows(view),
                items_result().rows,
                "no step brings back rows the server no longer has"
            );
            assert_eq!(
                view.consoles[0].note.as_deref(),
                Some("The last submit was undone")
            );
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn the_row_form_stages_changed_fields_and_new_rows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let set = |view: &mut DatabaseView, col: usize, text: &str, cx: &mut Context<DatabaseView>| {
        let input = view.row_form.as_ref().unwrap().fields[col].input.clone();
        input.update(cx, |input, cx| input.set_text(text.into(), cx));
    };
    window
        .update(cx, |view, window, cx| {
            view.consoles[0].selected = Some((1, 1));
            view.grid_key(&cmd("e", false), window, cx);
            let form = view.row_form.as_ref().expect("the form");
            let modes: Vec<FieldMode> = form.fields.iter().map(|f| f.mode).collect();
            use FieldMode::{Null, Value};
            assert_eq!(modes, [Value, Value, Null, Value, Null]);
            set(view, 1, "nut M4", cx);
            set(view, 2, "12", cx);
        })
        .unwrap();
    window
        .update(cx, |view, _, cx| {
            assert_eq!(
                view.row_form.as_ref().unwrap().fields[2].mode,
                FieldMode::Value,
                "typing makes the field a value"
            );
            view.set_form_field(3, FieldMode::Default, None, cx);
        })
        .unwrap();
    window
        .update(cx, |view, window, cx| {
            assert_eq!(
                view.row_form.as_ref().unwrap().fields[3].mode,
                FieldMode::Default,
                "the form's own writing is not typing"
            );
            view.apply_row_form(cx);
            assert!(view.row_form.is_none());
            let console = &view.consoles[0];
            assert_eq!(console.edits.len(), 3, "untouched fields stage nothing");
            assert_eq!(console.edits.get(&(1, 1)), Some(&Some("nut M4".into())));
            assert_eq!(console.edits.get(&(1, 2)), Some(&Some("12".into())));
            assert!(console.staged.defaults.contains(&(1, 3)));
            view.revert_edits(cx);

            // A new row starts with every field on its default.
            view.open_row_form(0, true, window, cx);
            let form = view.row_form.as_ref().unwrap();
            assert!(form.fields.iter().all(|f| f.mode == FieldMode::Default));
            set(view, 1, "pin", cx);
        })
        .unwrap();
    window
        .update(cx, |view, _, cx| {
            view.apply_row_form(cx);
            assert_eq!(shown_rows(view).len(), 4);
            let sql = view.batch(0).unwrap().sql;
            assert_eq!(sql.len(), 1);
            assert!(
                sql[0].starts_with("INSERT INTO \"public\".\"items\" (\"name\") VALUES ('pin')"),
                "{}",
                sql[0]
            );
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn rows_are_copied_as_statements(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, _, cx| {
            view.consoles[0].anchor = Some((0, 0));
            view.consoles[0].selected = Some((1, 0));
            view.copy_as_sql(0, false, cx);
            let rows = items_result().rows;
            let expect = [
                items().row_insert_sql(&rows[0]),
                items().row_insert_sql(&rows[1]),
            ];
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some(expect.join("\n"))
            );
            assert_eq!(view.notice.as_deref(), Some("Copied 2 statements"));
            view.consoles[0].anchor = None;
            view.copy_as_sql(0, true, cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some(items().row_update_sql(&rows[1]))
            );
        })
        .unwrap();
}

/// The formats **Copy row as** offers on `cell`, by id.
fn copy_formats(
    view: &mut DatabaseView,
    cell: (usize, usize),
    window: &mut Window,
    cx: &mut Context<DatabaseView>,
) -> Vec<String> {
    view.open_grid_menu(0, cell.0, cell.1, gpui::Point::default(), window, cx);
    let open = view.grid_menu.take().expect("the cell menu");
    let menu = open.menu.read(cx);
    let formats = menu.items().iter().find_map(|item| match item {
        crate::popover::MenuItem::Action(action) if action.id.as_ref() == "copy-as" => {
            Some(action.submenu.iter().map(|a| a.id.to_string()).collect())
        }
        _ => None,
    });
    formats.unwrap_or_default()
}

/// What picking `id` in the cell menu of `cell` puts on the clipboard.
fn copied_as(
    view: &mut DatabaseView,
    id: &str,
    cell: (usize, usize),
    window: &mut Window,
    cx: &mut Context<DatabaseView>,
) -> String {
    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    view.open_grid_menu(0, cell.0, cell.1, gpui::Point::default(), window, cx);
    let open = view.grid_menu.take().expect("the cell menu");
    view.run_grid_action(id, &open, window, cx);
    (cx.read_from_clipboard().and_then(|c| c.text())).expect("text on the clipboard")
}

#[gpui::test]
fn the_cell_menu_copies_rows_in_every_format(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            // Also on a source that cannot write.
            view.sources[0].read_only = true;
            assert_eq!(
                copy_formats(view, (0, 0), window, cx),
                [
                    "copy-insert",
                    "copy-update",
                    "copy-json",
                    "copy-csv",
                    "copy-tsv",
                    "copy-markdown"
                ]
            );

            // One row is an object, with the types its columns have.
            let one = copied_as(view, "copy-json", (1, 2), window, cx);
            assert_eq!(
                one,
                r#"{"id": 2, "name": "nut", "qty": null, "active": false, "owner_id": null}"#
            );
            assert_eq!(view.notice.as_deref(), Some("Copied 1 row as JSON"));

            // Several are an array, whatever columns the selection covers.
            view.consoles[0].anchor = Some((0, 1));
            view.consoles[0].selected = Some((1, 2));
            let several = copied_as(view, "copy-json", (1, 2), window, cx);
            let several: serde_json::Value = serde_json::from_str(&several).unwrap();
            assert_eq!(several.as_array().map(Vec::len), Some(2));
            assert_eq!(several[0]["owner_id"], 7);
            assert_eq!(several[1]["name"], "nut");
            assert_eq!(view.notice.as_deref(), Some("Copied 2 rows as JSON"));

            assert_eq!(
                copied_as(view, "copy-csv", (1, 2), window, cx),
                "id,name,qty,active,owner_id\n1,bolt,5,true,7\n2,nut,,false,"
            );
            assert_eq!(view.notice.as_deref(), Some("Copied 2 rows as CSV"));
            assert_eq!(
                copied_as(view, "copy-tsv", (1, 2), window, cx),
                "id\tname\tqty\tactive\towner_id\n1\tbolt\t5\ttrue\t7\n2\tnut\t\tfalse\t"
            );
            assert_eq!(
                copied_as(view, "copy-markdown", (1, 2), window, cx),
                "| id | name | qty | active | owner_id |\n\
                 | --- | --- | --- | --- | --- |\n\
                 | 1 | bolt | 5 | true | 7 |\n\
                 | 2 | nut |  | false |  |"
            );
            assert_eq!(
                copied_as(view, "copy-insert", (1, 2), window, cx)
                    .lines()
                    .count(),
                2
            );
        })
        .unwrap();
}

#[gpui::test]
fn rows_are_copied_as_the_grid_shows_them(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            // A staged value is copied, and a text column's digits stay text.
            view.consoles[0].selected = Some((0, 1));
            type_in_cell(view, "42", window, cx);
            let staged = copied_as(view, "copy-json", (0, 1), window, cx);
            let staged: serde_json::Value = serde_json::from_str(&staged).unwrap();
            assert_eq!(staged["name"], "42");
            assert_eq!(staged["id"], 1);
            view.revert_edits(cx);

            // A join has no table to insert into, but its rows still copy.
            view.consoles[0].targets = vec![Some(Err("Columns are from several tables"))];
            assert_eq!(
                copy_formats(view, (0, 0), window, cx),
                ["copy-json", "copy-csv", "copy-tsv", "copy-markdown"]
            );
            let joined = copied_as(view, "copy-json", (0, 0), window, cx);
            let joined: serde_json::Value = serde_json::from_str(&joined).unwrap();
            assert_eq!(joined["active"], true, "a boolean of any result is one");
        })
        .unwrap();
}

#[gpui::test]
fn a_format_is_picked_from_the_drawn_submenu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    window
        .update(visual, |view, window, cx| {
            let at = gpui::point(gpui::px(200.), gpui::px(120.));
            view.open_grid_menu(0, 2, 1, at, window, cx);
        })
        .unwrap();
    for selector in ["menu-action-copy-as", "menu-action-copy-json"] {
        visual.run_until_parked();
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        visual.simulate_click(bounds.center(), gpui::Modifiers::default());
    }
    visual.run_until_parked();
    window
        .update(visual, |view, _, cx| {
            assert!(view.grid_menu.is_none());
            let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
            let row: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(row["name"], "gear");
        })
        .unwrap();
}

#[gpui::test]
fn the_strip_and_the_keys_work_in_the_drawn_grid(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let none = gpui::Modifiers::default();
    let click = |visual: &mut gpui::VisualTestContext, selector: &'static str| {
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        visual.simulate_click(bounds.center(), none);
    };
    assert!(visual.debug_bounds("database-edits-submit").is_none());
    click(visual, "database-row-add");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].staged.added, 1);
            assert_eq!(view.consoles[0].selected, Some((3, 0)));
        })
        .unwrap();
    // Enter edits the cell, Tab goes on to the next one that takes text
    // (past the boolean), Enter keeps the last value.
    window
        .update(visual, |view, window, cx| {
            view.select_cell(0, (3, 1), false);
            window.focus(&view.grid_focus, cx);
        })
        .unwrap();
    visual.simulate_keystrokes("enter");
    visual.simulate_input("pin");
    visual.simulate_keystrokes("tab");
    visual.simulate_input("4");
    visual.simulate_keystrokes("tab");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.cell_edit.as_ref().map(|e| (e.2, e.3)), Some((3, 4)));
        })
        .unwrap();
    visual.simulate_input("7");
    visual.simulate_keystrokes("enter");
    window
        .update(visual, |view, _, _| {
            assert!(view.cell_edit.is_none());
            let console = &view.consoles[0];
            assert_eq!(console.edits.get(&(3, 1)), Some(&Some("pin".into())));
            assert_eq!(console.edits.get(&(3, 2)), Some(&Some("4".into())));
            assert_eq!(console.edits.get(&(3, 4)), Some(&Some("7".into())));
        })
        .unwrap();
    click(visual, "database-edits-preview");
    assert!(visual.debug_bounds("database-changes-go").is_some());
    visual.simulate_keystrokes("escape");
    window
        .update(visual, |view, _, _| assert!(view.change_preview.is_none()))
        .unwrap();
    click(visual, "database-edits-revert");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].pending(), 0);
            assert_eq!(shown_rows(view).len(), 3);
        })
        .unwrap();

    // The keys bound in the grid.s own context.
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    window
        .update(visual, |view, window, cx| {
            view.select_cell(0, (0, 1), false);
            window.focus(&view.grid_focus, cx);
        })
        .unwrap();
    visual.simulate_keystrokes(&format!("{m}-n {m}-d {m}-backspace"));
    window
        .update(visual, |view, _, _| {
            let console = &view.consoles[0];
            assert_eq!(
                console.staged.added, 1,
                "added, cloned, and the clone removed"
            );
            assert_eq!(console.selected.map(|(row, _)| row), Some(3));
        })
        .unwrap();
    visual.simulate_keystrokes(&format!("{m}-z {m}-z {m}-z"));
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].pending(), 0)
        })
        .unwrap();
    visual.simulate_keystrokes(&format!("{m}-shift-z {m}-e"));
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].staged.added, 1);
            assert!(view.row_form.is_some());
        })
        .unwrap();
}

/// `SOCODE_TEST_PG=host:port:user:database`; the test below skips without it.
pub(super) fn server_source() -> Option<DataSource> {
    let spec = std::env::var("SOCODE_TEST_PG").ok()?;
    let mut parts = spec.splitn(4, ':');
    let mut source = DataSource::new("server");
    source.host = parts.next()?.to_owned();
    source.port = parts.next()?.parse().ok()?;
    source.user = parts.next()?.to_owned();
    source.database = parts.next()?.to_owned();
    source.read_only = false;
    Some(source)
}

/// Waits for console 0's run, submit or read to come back from the server.
pub(super) fn settle(window: WindowHandle<DatabaseView>, cx: &mut TestAppContext) {
    for _ in 0..1000 {
        cx.run_until_parked();
        let running = window
            .update(cx, |view, _, _| view.consoles[0].running)
            .unwrap();
        if !running {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the console is still running");
}

#[gpui::test]
fn staged_rows_are_written_to_a_server_and_taken_back(cx: &mut TestAppContext) {
    let Some(source) = server_source() else {
        return;
    };
    cx.executor().allow_parking();
    let other = runtime()
        .block_on(Connection::connect(&source, None))
        .unwrap();
    let ask = |sql: &str| {
        let result = runtime().block_on(other.execute(sql, 100)).unwrap();
        result.rows
    };
    ask("drop schema if exists socode_grid_edit cascade; \
         create schema socode_grid_edit; \
         create table socode_grid_edit.owners (id int primary key, name text not null); \
         create table socode_grid_edit.items (\
             id serial primary key, name text not null, qty int, \
             active boolean not null default true, \
             owner_id int references socode_grid_edit.owners (id)); \
         create table socode_grid_edit.parts (\
             id serial primary key, \
             item_id int references socode_grid_edit.items (id) on delete cascade); \
         insert into socode_grid_edit.owners values (7, 'ada'); \
         insert into socode_grid_edit.items (name, qty, active, owner_id) values \
             ('bolt', 5, true, 7), ('nut', null, false, null), ('gear', 1, true, 7); \
         insert into socode_grid_edit.parts (item_id) values (3), (3)");
    let names = || {
        ask("select name from socode_grid_edit.items order by id")
            .into_iter()
            .map(|row| row[0].clone().unwrap_or_default())
            .collect::<Vec<_>>()
    };

    let dir = tempfile::tempdir().unwrap();
    let window = open(cx, dir.path());
    window
        .update(cx, |view, _, cx| {
            view.save_source(source, None, cx);
            let (source, id) = (view.consoles[0].source.clone(), view.consoles[0].id);
            view.consoles[0].editor.update(cx, |input, cx| {
                input.set_text(
                    "select * from socode_grid_edit.items order by id".into(),
                    cx,
                )
            });
            view.run(&source, id, false, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, window, cx| {
            assert_eq!(view.consoles[0].error, None);
            assert_eq!(shown_rows(view).len(), 3);
            let target = view.edit_target(0).unwrap().expect("the table");
            assert_eq!(target.editor(3), socode_core::db::edit::Editor::Bool);
            assert!(target.foreign_key(4).is_some());
            assert_eq!(view.cell_value(0, 0, 3).as_deref(), Some("true"));
            stage_three(view, window, cx);
            // The delete takes the item's parts along: it is shown first.
            view.submit_edits(cx);
            let preview = view.change_preview.as_ref().expect("the preview");
            assert_eq!(preview.warnings.len(), 1, "{:?}", preview.warnings);
            view.confirm_change_preview(cx);
            assert!(view.consoles[0].running);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.notice, None);
            let rows = shown_rows(view);
            let shown: Vec<&str> = rows.iter().filter_map(|r| r[1].as_deref()).collect();
            assert_eq!(shown, ["screw", "nut", "washer"]);
            assert_eq!(rows[2][0].as_deref(), Some("4"), "the server's key");
            assert_eq!(rows[2][3].as_deref(), Some("true"), "and its default");
            assert_eq!(view.consoles[0].pending(), 0);
            // The row a foreign key refers to opens beside the result.
            view.go_to_referenced(0, 0, 4, cx);
        })
        .unwrap();
    assert_eq!(names(), ["screw", "nut", "washer"]);
    assert!(ask("select 1 from socode_grid_edit.parts").is_empty());
    settle(window, cx);
    window
        .update(cx, |view, _, cx| {
            let console = &view.consoles[0];
            assert_eq!((console.current, console.all.len()), (1, 2));
            assert_eq!(
                shown_rows(view),
                [vec![Some("7".into()), Some("ada".into())]]
            );
            assert!(view.edit_target(0).unwrap().is_ok(), "it can be edited too");
            view.show_tab(0, 0, cx);
            view.undo_submit(0, false, cx);
            assert!(view.change_preview.as_ref().unwrap().undo);
            view.confirm_change_preview(cx);
            assert!(view.consoles[0].running);
        })
        .unwrap();
    settle(window, cx);
    assert_eq!(names(), ["bolt", "nut", "gear"]);
    window
        .update(cx, |view, window, cx| {
            assert_eq!(view.notice, None);
            let rows = shown_rows(view);
            let shown: Vec<&str> = rows.iter().filter_map(|r| r[1].as_deref()).collect();
            assert_eq!(shown, ["bolt", "nut", "gear"]);
            assert_eq!(
                rows[2][0].as_deref(),
                Some("3"),
                "the deleted row has its key again"
            );

            // A row someone else changed is not overwritten.
            view.consoles[0].selected = Some((1, 1));
            type_in_cell(view, "nut M4", window, cx);
        })
        .unwrap();
    ask("update socode_grid_edit.items set name = 'hex nut' where id = 2");
    window
        .update(cx, |view, _, cx| view.submit_edits(cx))
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, _| {
            let failure = view.consoles[0].staged.failure.clone().unwrap();
            assert!(failure.title.starts_with("Row 2 (id = 2) was not updated"));
            assert!(failure.reason.starts_with("It matched no row"));
            assert_eq!(view.consoles[0].staged.failed, Some(1));
            assert_eq!(view.consoles[0].pending(), 1, "the edit is still there");
        })
        .unwrap();
    assert_eq!(names(), ["bolt", "hex nut", "gear"]);

    // A row another table still refers to: the server's own explanation
    // is shown in full.
    ask("create table socode_grid_edit.uses (\
             item_id int references socode_grid_edit.items (id)); \
         insert into socode_grid_edit.uses values (1)");
    window
        .update(cx, |view, _, cx| {
            view.revert_edits(cx);
            assert_eq!(view.consoles[0].staged.failure, None);
            view.consoles[0].selected = Some((0, 0));
            view.toggle_delete_rows(0, cx);
            view.submit_changes(0, true, cx);
        })
        .unwrap();
    settle(window, cx);
    window
        .update(cx, |view, _, _| {
            let failure = view.consoles[0].staged.failure.clone().unwrap();
            assert!(failure.title.starts_with("Row 1 (id = 1) was not deleted"));
            assert!(failure.reason.contains("violates foreign key constraint"));
            let detail = failure.detail.unwrap_or_default();
            assert!(detail.contains("still referenced from table"), "{detail}");
        })
        .unwrap();
    ask("drop schema socode_grid_edit cascade");
}

#[gpui::test]
fn a_refused_submit_is_explained_under_the_strip(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, _, cx| {
            view.consoles[0].selected = Some((2, 0));
            view.toggle_delete_rows(0, cx);
            let batch = view.batch(0).unwrap();
            let refused = WriteError {
                at: Some(0),
                matched: None,
                message: "update or delete on table \"items\" violates a constraint".into(),
                detail: Some("Key (id)=(3) is still referenced from table \"uses\".".into()),
                hint: None,
            };
            view.finish_submit(0, batch, Some(Err(refused)), cx);
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let at = |visual: &mut gpui::VisualTestContext, selector: &'static str| {
        (visual.debug_bounds(selector)).unwrap_or_else(|| panic!("{selector} is drawn"))
    };
    // Revert and Submit are beside the count, not across the strip.
    let form = at(visual, "database-row-form");
    let submit = at(visual, "database-edits-submit");
    assert!(submit.left() - form.right() < px(320.));
    let panel = at(visual, "database-failure");
    assert!(panel.top() >= submit.bottom());

    let none = gpui::Modifiers::default();
    let copy = at(visual, "database-failure-copy");
    visual.simulate_click(copy.center(), none);
    let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(
        copied.as_deref(),
        Some(
            "Row 3 (id = 3) was not deleted. Nothing was saved.\n\
             update or delete on table \"items\" violates a constraint\n\
             Detail: Key (id)=(3) is still referenced from table \"uses\"."
        )
    );
    let close = at(visual, "database-failure-close");
    visual.simulate_click(close.center(), none);
    assert!(visual.debug_bounds("database-failure").is_none());
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].pending(), 1, "the change is still staged")
        })
        .unwrap();
}

/// The Database view inside the workspace's key context, counting the
/// workspace actions that reach it.
struct Host {
    view: Entity<DatabaseView>,
    reached: Rc<Cell<u32>>,
    dismissed: Rc<Cell<u32>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (new, split) = (self.reached.clone(), self.reached.clone());
        let dismissed = self.dismissed.clone();
        div()
            .size_full()
            .key_context("Workspace")
            .on_action(
                cx.listener(move |_, _: &crate::shell::NewCodex, _, _| new.set(new.get() + 1)),
            )
            .on_action(
                cx.listener(move |_, _: &crate::shell::SplitRight, _, _| {
                    split.set(split.get() + 1)
                }),
            )
            .on_action(cx.listener(move |_, _: &crate::shell::DismissMenu, _, _| {
                dismissed.set(dismissed.get() + 1)
            }))
            .child(self.view.clone())
    }
}

#[gpui::test]
fn the_grids_keys_outrank_the_workspaces_and_fall_through_when_unused(cx: &mut TestAppContext) {
    cx.update(input::bind);
    cx.update(crate::shell::bind_keys);
    let dir = tempfile::tempdir().unwrap().keep();
    let reached = Rc::new(Cell::new(0));
    let dismissed = Rc::new(Cell::new(0));
    let (count, escapes) = (reached.clone(), dismissed.clone());
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), move |_, cx| {
            let view = cx.new(|cx| DatabaseView::new(dir, cx));
            cx.new(|_| Host {
                view,
                reached: count,
                dismissed: escapes,
            })
        })
        .unwrap()
    });
    let view = window.update(cx, |host, _, _| host.view.clone()).unwrap();
    window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                let mut source = local_source("a");
                source.read_only = false;
                view.save_source(source, None, cx);
                let console = &mut view.consoles[0];
                console.all = vec![Arc::new(items_result())];
                console.targets = vec![Some(Ok(items()))];
                console.forget_tabs();
                console.select_result(0);
                view.select_cell(0, (0, 1), false);
                window.focus(&view.grid_focus, cx);
            })
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    visual.simulate_keystrokes(&format!("{m}-n {m}-d"));
    view.update(visual, |view, _| {
        assert_eq!(view.consoles[0].staged.added, 2, "a row added and cloned")
    });
    assert_eq!(reached.get(), 0, "the workspace did not get the keys");

    // Escape closes what editing has open before the workspace hears of it:
    // a cell's editor (what was typed is dropped), the form, the preview.
    let before = view.update(visual, |view, _| view.consoles[0].edits.clone());
    visual.simulate_keystrokes("enter");
    visual.simulate_input("x");
    view.update(visual, |view, _| assert!(view.cell_edit.is_some()));
    visual.simulate_keystrokes("escape");
    view.update(visual, |view, _| {
        assert!(view.cell_edit.is_none());
        assert_eq!(view.consoles[0].edits, before, "nothing typed was kept");
    });
    visual.simulate_keystrokes(&format!("{m}-e"));
    view.update(visual, |view, _| assert!(view.row_form.is_some()));
    visual.simulate_keystrokes("escape");
    view.update(visual, |view, _| assert!(view.row_form.is_none()));
    visual.simulate_keystrokes(&format!("{m}-shift-p"));
    view.update(visual, |view, _| assert!(view.change_preview.is_some()));
    visual.simulate_keystrokes("escape");
    view.update(visual, |view, _| assert!(view.change_preview.is_none()));
    assert_eq!(dismissed.get(), 0);
    visual.simulate_keystrokes("escape");
    assert_eq!(
        dismissed.get(),
        1,
        "with nothing open the key is the workspace's"
    );

    // A grid that cannot be edited leaves the keys to the workspace.
    view.update(visual, |view, cx| {
        view.revert_edits(cx);
        view.sources[0].read_only = true;
        cx.notify();
    });
    visual.simulate_keystrokes(&format!("{m}-n {m}-d"));
    view.update(visual, |view, _| assert_eq!(view.consoles[0].pending(), 0));
    assert_eq!(reached.get(), 2);
}

#[gpui::test]
fn a_running_submit_keeps_its_result_and_is_cleared_wherever_it_ends(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            let console = &mut view.consoles[0];
            let mut second = items_result();
            second.statement = "select * from items where qty > 0".into();
            console.all.push(Arc::new(second));
            console.targets.push(Some(Ok(items())));
            console.bools.push(vec![3]);
            let mut owner = sample();
            owner.statement = "SELECT * FROM \"public\".\"owners\" WHERE \"id\" = '7'".into();
            view.add_tab(0, owner, Vec::new(), None);
            view.show_tab(0, 0, cx);

            view.add_row(0, vec![(1, Some("washer".into()))], cx);
            let batch = view.batch(0).unwrap();
            view.consoles[0].running = true;

            // While the statements run, what they were made from stays put.
            view.show_tab(0, 1, cx);
            assert_eq!(view.consoles[0].current, 0);
            assert_eq!(view.notice.as_deref(), Some("The console is running"));
            view.go_to_referenced(0, 0, 4, cx);
            assert_eq!(view.consoles[0].current, 0);
            view.grid_key(&cmd("z", false), window, cx);
            view.consoles[0].selected = Some((3, 1));
            view.revert_rows(0, cx);
            view.revert_cells(0, cx);
            let console = &view.consoles[0];
            assert_eq!((console.staged.added, console.edits.len()), (1, 1));

            // Even when another tab is shown as the answer comes, the rows
            // that were saved are not left to be saved again.
            view.consoles[0].switch_result(1);
            let stored = applied(vec![cells([
                Some("10"),
                Some("washer"),
                None,
                Some("t"),
                None,
            ])]);
            view.finish_submit(0, batch, Some(Ok(stored)), cx);
            let console = &view.consoles[0];
            assert_eq!(console.pending_all(), 0, "nothing is submitted twice");
            assert_eq!(
                console.all[0].rows[3],
                cells([Some("10"), Some("washer"), None, Some("true"), None])
            );
            view.show_tab(0, 0, cx);
            let console = &view.consoles[0];
            assert_eq!((console.staged.added, console.pending()), (0, 0));
            assert_eq!(shown_rows(view).len(), 4);

            // The undo belongs to the connection and to a source that writes.
            assert_eq!(view.undo_refusal(0), None);
            view.sources[0].read_only = true;
            assert_eq!(view.undo_refusal(0), Some("Read-only data source"));
            view.sources[0].read_only = false;
            let source = view.consoles[0].source.clone();
            view.disconnect_source(&source, cx);
            assert!(view.consoles[0].last_submit.is_none());
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn a_copy_leaves_to_the_server_what_its_row_left(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            // A new row's untouched cells are defaults in its copy too.
            view.consoles[0].selected = Some((0, 1));
            view.grid_key(&cmd("n", false), window, cx);
            type_in_cell(view, "pin", window, cx);
            view.grid_key(&cmd("d", false), window, cx);
            let console = &view.consoles[0];
            let copy: Vec<_> = console.edits.keys().filter(|(row, _)| *row == 4).collect();
            assert_eq!(copy, [&(4, 1)], "only the name was given");
            let sql = view.batch(0).unwrap().sql;
            assert!(
                sql[1].starts_with("INSERT INTO \"public\".\"items\" (\"name\") VALUES ('pin')"),
                "{}",
                sql[1]
            );
            view.revert_edits(cx);

            // So is a cell set to its default.
            view.consoles[0].selected = Some((0, 3));
            view.set_default(0, cx);
            view.grid_key(&cmd("d", false), window, cx);
            let console = &view.consoles[0];
            assert!(!console.edits.contains_key(&(3, 3)));
            assert_eq!(console.edits.get(&(3, 1)), Some(&Some("bolt".into())));
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn the_row_form_writes_only_the_fields_that_were_changed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    window
        .update(cx, |view, window, cx| {
            // An empty value of a type that is not text, as it was loaded.
            let console = &mut view.consoles[0];
            let mut result = items_result();
            result.rows[0][2] = Some(String::new());
            console.all = vec![Arc::new(result)];
            console.select_result(0);

            view.consoles[0].selected = Some((0, 3));
            view.set_default(0, cx);
            view.grid_key(&cmd("e", false), window, cx);
            let form = view.row_form.as_ref().expect("the form");
            assert_eq!(form.fields[2].mode, FieldMode::Value);
            assert_eq!(form.fields[3].mode, FieldMode::Default);
            view.set_form_field(3, FieldMode::Null, None, cx);
        })
        .unwrap();
    window
        .update(cx, |view, _, cx| {
            view.apply_row_form(cx);
            let console = &view.consoles[0];
            assert_eq!(console.edits.len(), 1, "{:?}", console.edits);
            assert_eq!(
                console.edits.get(&(0, 3)),
                Some(&None),
                "NULL replaces the default"
            );
            assert!(console.staged.defaults.is_empty());
            let sql = view.batch(0).unwrap().sql;
            assert!(sql[0].contains("\"active\" = NULL"), "{}", sql[0]);
        })
        .unwrap();
    cx.refresh().unwrap();
}

#[gpui::test]
fn only_a_plain_enter_goes_ahead_with_the_preview(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    window
        .update(visual, |view, window, cx| {
            // Deleting an item takes its parts along: Submit shows it first.
            view.consoles[0].selected = Some((2, 0));
            view.toggle_delete_rows(0, cx);
            window.focus(&view.grid_focus, cx);
        })
        .unwrap();
    visual.simulate_keystrokes(&format!("{m}-enter"));
    let open = |visual: &mut gpui::VisualTestContext| {
        window
            .update(visual, |view, _, _| {
                (view.change_preview.is_some(), view.notice.clone())
            })
            .unwrap()
    };
    assert_eq!(open(visual), (true, None));
    // The same key again, or a key that repeats, is not a yes.
    visual.simulate_keystrokes(&format!("{m}-enter"));
    assert_eq!(open(visual), (true, None));
    let mut held = key("enter", false);
    held.is_held = true;
    visual.simulate_event(held);
    assert_eq!(open(visual), (true, None));
    visual.simulate_keystrokes("enter");
    assert_eq!(
        open(visual),
        (false, Some("The console's connection is closed".into()))
    );
}

#[gpui::test]
fn a_selected_block_shows_what_is_typed_before_it_is_kept(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    window
        .update(visual, |view, window, cx| {
            view.consoles[0].anchor = Some((0, 1));
            view.consoles[0].selected = Some((2, 1));
            window.focus(&view.grid_focus, cx);
        })
        .unwrap();
    let names = |visual: &mut gpui::VisualTestContext| -> Vec<Option<Option<String>>> {
        window
            .update(visual, |view, _, cx| {
                (0..3)
                    .map(|row| view.typed_cells(0, row, 5, cx)[1].clone())
                    .collect()
            })
            .unwrap()
    };
    visual.simulate_keystrokes("enter");
    assert_eq!(names(visual), [None, None, None], "nothing typed yet");
    visual.simulate_input("x");
    let gear = Some(Some("gearx".to_owned()));
    let typed = names(visual);
    assert!(typed[0].is_some() && typed.iter().all(|cell| *cell == typed[0]));
    assert!(typed[0] == gear || typed[0] == Some(Some("x".into())));
    window
        .update(visual, |view, _, cx| {
            assert_eq!(view.consoles[0].pending(), 0, "only shown so far");
            assert_eq!(view.typed_cells(0, 0, 5, cx)[2], None, "outside the block");
        })
        .unwrap();
    // Escape: every row shows its own value again.
    visual.simulate_keystrokes("escape");
    assert_eq!(names(visual), [None, None, None]);
    window
        .update(visual, |view, _, _| {
            assert_eq!(shown_rows(view), items_result().rows)
        })
        .unwrap();
    // Enter keeps in every row what was shown.
    visual.simulate_keystrokes("enter");
    visual.simulate_input("x");
    visual.simulate_keystrokes("enter");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].pending(), 3);
            for row in shown_rows(view) {
                assert_eq!(Some(row[1].clone()), typed[0]);
            }
        })
        .unwrap();
}

#[gpui::test]
fn copied_cells_are_pasted_over_the_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let external = |text: &str, cx: &mut Context<DatabaseView>| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()))
    };
    window
        .update(cx, |view, window, cx| {
            let select = |view: &mut DatabaseView, from: (usize, usize), to: (usize, usize)| {
                view.consoles[0].anchor = (from != to).then_some(from);
                view.consoles[0].selected = Some(to);
            };
            let column = |view: &DatabaseView, col: usize| -> Vec<Option<String>> {
                shown_rows(view).iter().map(|r| r[col].clone()).collect()
            };
            let text = |t: &str| Some(t.to_owned());

            // One value goes to every selected cell, in one step.
            select(view, (0, 3), (0, 3));
            view.grid_key(&cmd("c", false), window, cx);
            select(view, (0, 3), (2, 3));
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(column(view, 3), [text("true"), text("true"), text("true")]);
            assert_eq!(view.consoles[0].pending(), 1, "two rows held it already");
            view.grid_key(&cmd("z", false), window, cx);
            assert_eq!(view.consoles[0].pending(), 0);

            // A copied NULL stays NULL, in a text column too.
            select(view, (1, 2), (1, 2));
            view.grid_key(&cmd("c", false), window, cx);
            select(view, (0, 1), (0, 1));
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(view.consoles[0].edits.get(&(0, 1)), Some(&None));
            view.revert_edits(cx);

            // A block is laid from the corner; what does not fit is told.
            select(view, (0, 1), (1, 2));
            view.grid_key(&cmd("c", false), window, cx);
            select(view, (2, 1), (2, 1));
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(column(view, 1), [text("bolt"), text("nut"), text("bolt")]);
            assert_eq!(column(view, 2)[2], text("5"));
            assert_eq!(
                view.notice.as_deref(),
                Some("2 values were not pasted: outside the result")
            );
            view.revert_edits(cx);

            // Text from elsewhere: a table, a line for each row, one value.
            external("a\t1\r\nb\t\r\n", cx);
            select(view, (0, 1), (0, 1));
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(column(view, 1), [text("a"), text("b"), text("gear")]);
            assert_eq!(column(view, 2), [text("1"), None, text("1")]);
            view.revert_edits(cx);
            external("x\ny\nz", cx);
            select(view, (0, 1), (2, 1));
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(column(view, 1), [text("x"), text("y"), text("z")]);
            view.revert_edits(cx);
            select(view, (0, 1), (0, 1));
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(column(view, 1)[0], text("x\ny\nz"), "one cell takes it all");
            view.revert_edits(cx);
            external("{\n\t\"a\": 1\n}", cx);
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(column(view, 1)[0], text("{\n\t\"a\": 1\n}"));
            view.revert_edits(cx);

            // Nothing is pasted where nothing can be written.
            view.sources[0].read_only = true;
            view.grid_key(&cmd("v", false), window, cx);
            assert_eq!(view.consoles[0].pending(), 0);
            assert_eq!(view.notice.as_deref(), Some("Read-only data source"));
        })
        .unwrap();
}

#[gpui::test]
fn the_menus_paste_reaches_the_grid_and_an_open_editor_keeps_its_own(cx: &mut TestAppContext) {
    cx.update(input::bind);
    let dir = tempfile::tempdir().unwrap();
    let window = open_items(cx, dir.path());
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    window
        .update(visual, |view, window, cx| {
            view.select_cell(0, (0, 1), false);
            window.focus(&view.grid_focus, cx);
            cx.write_to_clipboard(ClipboardItem::new_string("pin".into()));
        })
        .unwrap();
    visual.dispatch_action(input::Paste);
    let name = |visual: &mut gpui::VisualTestContext, row: usize| {
        window
            .update(visual, |view, _, _| view.cell_value(0, row, 1))
            .unwrap()
    };
    assert_eq!(name(visual, 0).as_deref(), Some("pin"));
    window
        .update(visual, |view, _, _| view.select_cell(0, (1, 1), false))
        .unwrap();
    visual.simulate_keystrokes(&format!("{m}-v"));
    assert_eq!(name(visual, 1).as_deref(), Some("pin"));
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.consoles[0].pending(), 2);
            view.select_cell(0, (2, 1), false);
        })
        .unwrap();
    visual.simulate_keystrokes(&format!("enter {m}-v"));
    window
        .update(visual, |view, _, cx| {
            assert!(view.cell_edit.is_some(), "the paste went into the editor");
            assert!(view.cell_input.read(cx).content.contains("pin"));
            assert_eq!(view.consoles[0].pending(), 2);
        })
        .unwrap();
}
