//! What the result grid stages beyond a cell's new value: added, cloned and
//! deleted rows, cells set to their default, undo while staging, the row
//! form, the preview of the statements, submit and its undo, the cell menu,
//! referenced rows as result tabs and rows copied as SQL.
//!
//! A new row is a real row at the end of the shown result (`Staged::added`
//! counts them); its cells are edits like any other, and a cell without one
//! takes the column's default.

use super::*;
use socode_core::db::edit::{Applied, Editor, WriteError};
use socode_core::db::{ColumnKind, ExportFormat, ExportOptions};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Cells = HashMap<(usize, usize), Option<String>>;

gpui::actions!(
    database,
    [
        AddRow,
        CloneRow,
        DeleteRow,
        EditRow,
        UndoStaged,
        RedoStaged,
        PreviewChanges,
        SubmitChanges,
        Dismiss
    ]
);

/// The grid's own keys. They are bound in its context because the
/// workspace binds some of the same keys, and a binding outranks the
/// grid's key listener.
pub(crate) fn bind(cx: &mut gpui::App) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let context = Some("DatabaseGrid");
    let key = |keys: &str| format!("{modifier}-{keys}");
    cx.bind_keys([
        gpui::KeyBinding::new(&key("n"), AddRow, context),
        gpui::KeyBinding::new(&key("d"), CloneRow, context),
        gpui::KeyBinding::new(&key("backspace"), DeleteRow, context),
        gpui::KeyBinding::new(&key("delete"), DeleteRow, context),
        gpui::KeyBinding::new(&key("e"), EditRow, context),
        gpui::KeyBinding::new(&key("z"), UndoStaged, context),
        gpui::KeyBinding::new(&key("shift-z"), RedoStaged, context),
        gpui::KeyBinding::new(&key("shift-p"), PreviewChanges, context),
        gpui::KeyBinding::new(&key("enter"), SubmitChanges, context),
        // Escape is the workspace's too, and its action would take the key
        // before the view's dialogs and editors saw it.
        gpui::KeyBinding::new("escape", Dismiss, Some("Database")),
    ]);
}

const NEW_ROW: u32 = 0x4ade80;
const GONE_ROW: u32 = 0xf87171;

/// What is staged on a result besides its edited cells.
#[derive(Clone, Default)]
pub(super) struct Staged {
    /// How many rows at the end of the result are new.
    pub(super) added: usize,
    /// Loaded rows marked for deletion.
    pub(super) deleted: BTreeSet<usize>,
    /// Edited cells of loaded rows that take their column's default.
    pub(super) defaults: HashSet<(usize, usize)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The row the last submit failed on.
    pub(super) failed: Option<usize>,
    /// Why the last submit or its undo wrote nothing, until it is closed or
    /// something else is staged.
    pub(super) failure: Option<Failure>,
}

/// A refused submit as the panel under the strip shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Failure {
    pub(super) title: String,
    pub(super) reason: String,
    pub(super) detail: Option<String>,
    pub(super) hint: Option<String>,
}

impl Failure {
    fn new(title: String, error: WriteError) -> Self {
        Self {
            title,
            reason: error.reason(),
            detail: error.detail,
            hint: error.hint,
        }
    }

    pub(super) fn text(&self) -> String {
        let detail = self.detail.iter().map(|t| format!("Detail: {t}"));
        let hint = self.hint.iter().map(|t| format!("Hint: {t}"));
        [self.title.clone(), self.reason.clone()]
            .into_iter()
            .chain(detail)
            .chain(hint)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Cells copied from a grid and the clipboard text they became.
pub(super) struct Copied {
    text: String,
    cells: Vec<Vec<Option<String>>>,
}

/// Clipboard text from elsewhere as cells, to paste over `rows` selected
/// rows. Tabs make it a table; lines alone do only when there is one for each
/// selected row, as a value may have lines of its own.
fn pasted_block(text: &str, rows: usize) -> Vec<Vec<Option<String>>> {
    let whole = || vec![vec![Some(text.to_owned())]];
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    let lines: Vec<&str> = (trimmed.split('\n'))
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let json = trimmed.trim_start().starts_with(['{', '['])
        && serde_json::from_str::<serde_json::Value>(trimmed).is_ok();
    if json {
        return whole();
    }
    if trimmed.contains('\t') {
        return (lines.iter())
            .map(|line| line.split('\t').map(|cell| Some(cell.to_owned())).collect())
            .collect();
    }
    match lines.len() {
        1 => vec![vec![Some(lines[0].to_owned())]],
        n if rows > 1 && n == rows => (lines.iter())
            .map(|line| vec![Some((*line).to_owned())])
            .collect(),
        _ => whole(),
    }
}

/// Everything staged on a result at one moment, for Cmd+Z.
#[derive(Clone)]
struct Snapshot {
    result: Option<Arc<QueryResult>>,
    edits: Cells,
    added: usize,
    deleted: BTreeSet<usize>,
    defaults: HashSet<(usize, usize)>,
}

/// A result tab that is not the shown one: what it had staged and where the
/// grid was.
pub(super) struct Parked {
    edits: Cells,
    staged: Staged,
    selected: Option<(usize, usize)>,
    anchor: Option<(usize, usize)>,
    scroll: (f32, f32),
    widths: Vec<f32>,
}

/// Beside each of a console's results.
#[derive(Default)]
pub(super) struct Tabs {
    parked: Vec<Option<Parked>>,
    /// The tab was opened from a foreign key, not by the last run.
    pub(super) opened: Vec<bool>,
}

/// One statement of the undo of a submit.
struct UndoStep {
    label: &'static str,
    sql: String,
    /// The row as the grid shows it after the submit, to find it again.
    shown: Option<Vec<Option<String>>>,
    /// The undo puts a deleted row back.
    restores: bool,
    /// The undo removes an added row.
    removes: bool,
}

/// A format **Copy row as** offers.
#[derive(Clone, Copy)]
enum RowFormat {
    Insert,
    Update,
    Export(ExportFormat),
}

impl RowFormat {
    const ALL: [Self; 6] = [
        Self::Insert,
        Self::Update,
        Self::Export(ExportFormat::Json),
        Self::Export(ExportFormat::Csv),
        Self::Export(ExportFormat::Tsv),
        Self::Export(ExportFormat::Markdown),
    ];

    /// Its entry in the cell menu.
    fn id(self) -> &'static str {
        match self {
            Self::Insert | Self::Export(ExportFormat::SqlInserts) => "copy-insert",
            Self::Update => "copy-update",
            Self::Export(ExportFormat::Json) => "copy-json",
            Self::Export(ExportFormat::Csv) => "copy-csv",
            Self::Export(ExportFormat::Tsv) => "copy-tsv",
            Self::Export(ExportFormat::Markdown) => "copy-markdown",
        }
    }

    fn label(self, kind: DbKind) -> &'static str {
        match self {
            Self::Insert if kind == DbKind::MongoDb => "insertOne",
            Self::Update if kind == DbKind::MongoDb => "updateOne",
            Self::Insert => "SQL INSERT",
            Self::Update => "SQL UPDATE",
            Self::Export(format) => format.label_for(kind),
        }
    }
}

/// What undoes a console's last submit.
pub(super) struct LastSubmit {
    statement: String,
    target: EditTarget,
    bools: Vec<usize>,
    steps: Vec<UndoStep>,
    /// The submit spread to other tables, which the undo does not reach.
    lossy: bool,
}

enum Item {
    Delete { row: usize },
    Update { edit: RowEdit },
    Insert { row: usize },
}

impl Item {
    fn label(&self) -> &'static str {
        match self {
            Self::Delete { .. } => "delete",
            Self::Update { .. } => "update",
            Self::Insert { .. } => "insert",
        }
    }

    fn row(&self) -> usize {
        match self {
            Self::Delete { row } | Self::Insert { row } => *row,
            Self::Update { edit } => edit.row,
        }
    }
}

/// The statements that write what is staged, in the order they run.
pub(super) struct Batch {
    target: EditTarget,
    items: Vec<Item>,
    pub(super) sql: Vec<String>,
    warnings: Vec<String>,
    result: Arc<QueryResult>,
    bools: Vec<usize>,
}

/// The statements about to run, shown before they do.
pub(super) struct ChangePreview {
    key: (String, u32),
    pub(super) undo: bool,
    pub(super) lines: Vec<(&'static str, String)>,
    pub(super) warnings: Vec<String>,
    /// On a production source: what has to be typed to go ahead.
    pub(super) expect: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FieldMode {
    Value,
    Null,
    Default,
}

pub(super) struct FormField {
    pub(super) col: usize,
    name: String,
    type_name: String,
    key: bool,
    required: bool,
    nullable: bool,
    has_default: bool,
    writable: bool,
    /// Values to pick from: a boolean's or an enum's.
    choices: Vec<String>,
    pub(super) input: Entity<Input>,
    pub(super) mode: FieldMode,
    /// The mode and the text the form opened the field with.
    opened: (FieldMode, String),
    /// The text the form wrote into the field itself, until the field
    /// reports it: that change is not the user's typing.
    written: Option<String>,
}

/// Every column of one row, edited together.
pub(super) struct RowForm {
    key: (String, u32),
    /// The row being edited; `None` adds a row.
    row: Option<usize>,
    table: String,
    pub(super) fields: Vec<FormField>,
    _subscriptions: Vec<Subscription>,
}

/// The menu of a grid cell: its actions, or the values to pick from.
pub(super) struct GridMenu {
    key: (String, u32),
    row: usize,
    col: usize,
    anchor: gpui::Point<gpui::Pixels>,
    pub(super) menu: Entity<Menu>,
    _events: Subscription,
}

/// How many changes `edits` and `staged` hold on a result of `rows` rows:
/// edited cells of loaded rows that stay, added rows and deleted rows.
fn pending(edits: &Cells, staged: &Staged, rows: usize) -> usize {
    let loaded = rows.saturating_sub(staged.added);
    let cells = (edits.keys())
        .filter(|(row, _)| *row < loaded && !staged.deleted.contains(row))
        .count();
    cells + staged.added + staged.deleted.len()
}

impl Console {
    fn rows(&self) -> usize {
        self.result.as_ref().map_or(0, |r| r.rows.len())
    }

    /// The rows that came from the server; the rest are new.
    pub(super) fn loaded(&self) -> usize {
        self.rows().saturating_sub(self.staged.added)
    }

    /// The changes staged on the shown result.
    pub(super) fn pending(&self) -> usize {
        pending(&self.edits, &self.staged, self.rows())
    }

    /// The changes staged on result tab `tab`.
    pub(super) fn pending_in(&self, tab: usize) -> usize {
        if tab == self.current {
            return self.pending();
        }
        let parked = self.tabs.parked.get(tab).and_then(Option::as_ref);
        match (parked, self.all.get(tab)) {
            (Some(parked), Some(result)) => {
                pending(&parked.edits, &parked.staged, result.rows.len())
            }
            _ => 0,
        }
    }

    /// The changes staged on every result tab.
    pub(super) fn pending_all(&self) -> usize {
        (0..self.all.len().max(1))
            .map(|tab| self.pending_in(tab))
            .sum()
    }

    /// "3 changes (1 added, 1 deleted)" for the shown result.
    pub(super) fn pending_summary(&self) -> String {
        let mut parts = Vec::new();
        if self.staged.added > 0 {
            parts.push(format!("{} added", self.staged.added));
        }
        if !self.staged.deleted.is_empty() {
            parts.push(format!("{} deleted", self.staged.deleted.len()));
        }
        let total = changes(self.pending());
        if parts.is_empty() {
            total
        } else {
            format!("{total} ({})", parts.join(", "))
        }
    }

    /// Whether the shown tab is one of the last run's (a foreign key's tab
    /// has no page and no sort).
    pub(super) fn on_run_tab(&self) -> bool {
        !self.tabs.opened.get(self.current).copied().unwrap_or(false)
    }

    /// The table page the shown tab is, when it is one.
    pub(super) fn page(&self) -> Option<&Paging> {
        self.paging.as_ref().filter(|_| self.on_run_tab())
    }

    /// Makes `result` the shown result, in its tab too.
    fn set_shown(&mut self, result: QueryResult) {
        let result = Arc::new(result);
        if let Some(slot) = self.all.get_mut(self.current) {
            *slot = result.clone();
        }
        self.result = Some(result);
    }

    fn now(&self) -> Snapshot {
        Snapshot {
            result: self.result.clone(),
            edits: self.edits.clone(),
            added: self.staged.added,
            deleted: self.staged.deleted.clone(),
            defaults: self.staged.defaults.clone(),
        }
    }

    /// Remembers what is staged, before a change to it.
    pub(super) fn snapshot(&mut self) {
        let now = self.now();
        self.staged.undo.push(now);
        self.staged.redo.clear();
        self.staged.failed = None;
        self.staged.failure = None;
    }

    fn put(&mut self, snapshot: Snapshot) {
        if let Some(result) = snapshot.result {
            if let Some(slot) = self.all.get_mut(self.current) {
                *slot = result.clone();
            }
            self.result = Some(result);
        }
        self.edits = snapshot.edits;
        self.staged.added = snapshot.added;
        self.staged.deleted = snapshot.deleted;
        self.staged.defaults = snapshot.defaults;
        self.staged.failed = None;
        self.staged.failure = None;
        self.keep_selection_inside();
    }

    /// Takes the last staging step back; false when there is none.
    pub(super) fn undo_staged(&mut self) -> bool {
        let Some(before) = self.staged.undo.pop() else {
            return false;
        };
        let now = self.now();
        self.staged.redo.push(now);
        self.put(before);
        true
    }

    pub(super) fn redo_staged(&mut self) -> bool {
        let Some(after) = self.staged.redo.pop() else {
            return false;
        };
        let now = self.now();
        self.staged.undo.push(now);
        self.put(after);
        true
    }

    /// Rows can go away under the cursor: it stays on a row that exists.
    fn keep_selection_inside(&mut self) {
        let rows = self.rows();
        let inside = |cell: Option<(usize, usize)>| {
            cell.and_then(|(row, col)| (rows > 0).then(|| (row.min(rows - 1), col)))
        };
        self.selected = inside(self.selected);
        self.anchor = inside(self.anchor);
    }

    /// Drops everything staged on the shown result; its new rows go away.
    pub(super) fn drop_staged(&mut self) {
        if self.staged.added > 0
            && let Some(shown) = self.result.clone()
        {
            let mut result = (*shown).clone();
            result.rows.truncate(self.loaded());
            self.set_shown(result);
        }
        self.edits.clear();
        self.staged = Staged::default();
        self.keep_selection_inside();
    }

    /// "Revert": drops what is staged, as a step Cmd+Z takes back.
    pub(super) fn revert_staged(&mut self) {
        self.snapshot();
        let undo = std::mem::take(&mut self.staged.undo);
        self.drop_staged();
        self.staged.undo = undo;
    }

    /// Takes new row `row` out of the result, with its cells.
    fn remove_new_row(&mut self, row: usize) {
        let Some(shown) = self.result.clone() else {
            return;
        };
        if row < self.loaded() || row >= shown.rows.len() {
            return;
        }
        let mut result = (*shown).clone();
        result.rows.remove(row);
        self.set_shown(result);
        self.staged.added -= 1;
        self.edits = std::mem::take(&mut self.edits)
            .into_iter()
            .filter(|((r, _), _)| *r != row)
            .map(|((r, c), value)| ((if r > row { r - 1 } else { r }, c), value))
            .collect();
    }

    /// Shows result tab `i`, keeping what the shown tab has staged and where
    /// its grid is, and bringing back the same of tab `i`.
    pub(super) fn switch_result(&mut self, i: usize) {
        if i == self.current || i >= self.all.len() {
            return;
        }
        let leaving = Parked {
            edits: std::mem::take(&mut self.edits),
            staged: std::mem::take(&mut self.staged),
            selected: self.selected,
            anchor: self.anchor,
            scroll: (self.scroll_x, self.scroll_y),
            widths: self.widths.clone(),
        };
        self.tabs.parked.resize_with(self.all.len(), || None);
        self.tabs.parked[self.current] = Some(leaving);
        let back = self.tabs.parked[i].take();
        self.select_result(i);
        if let Some(parked) = back {
            self.edits = parked.edits;
            self.staged = parked.staged;
            self.selected = parked.selected;
            self.anchor = parked.anchor;
            (self.scroll_x, self.scroll_y) = parked.scroll;
            if parked.widths.len() == self.widths.len() {
                self.widths = parked.widths;
            }
        }
    }

    /// A run replaced every result: nothing of the old tabs is left.
    pub(super) fn forget_tabs(&mut self) {
        self.tabs = Tabs::default();
        self.staged = Staged::default();
        self.edits.clear();
    }
}

/// A small icon button whose tooltip is `label`, dimmed and inert when it
/// cannot act (the label then says why).
fn strip_button(
    id: &'static str,
    label: impl Into<SharedString>,
    path: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(tip(label))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded_md()
        .when(on, |d| d.cursor_pointer().hover(|s| s.bg(content(0.1))))
        .child(icon(path, 13.).text_color(content(if on { 0.6 } else { 0.22 })))
}

fn chip(
    id: (&'static str, usize),
    label: impl Into<SharedString>,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(18.))
        .px(px(6.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(10.5))
        .text_color(content(if on { 1. } else { 0.55 }))
        .bg(if on {
            accent_color().opacity(0.35)
        } else {
            content(0.07)
        })
        .hover(|s| s.bg(content(0.14)))
        .child(label.into())
}

impl DatabaseView {
    /// The table the shown result's rows come from, whether or not the
    /// source lets them be written.
    pub(super) fn table_target(&self, ix: usize) -> Option<&EditTarget> {
        let console = self.consoles.get(ix)?;
        console
            .targets
            .get(console.current)?
            .as_ref()?
            .as_ref()
            .ok()
    }

    /// Whether rows of the shown result can be staged now, or why not.
    pub(super) fn stageable(&self, ix: usize) -> Result<(), &'static str> {
        match self.edit_target(ix) {
            None => Err("This result cannot be edited"),
            Some(Err(reason)) => Err(reason),
            Some(Ok(_)) if self.consoles[ix].running => Err("The console is running"),
            Some(Ok(_)) => Ok(()),
        }
    }

    /// Closes the open editors, then says whether a change can be staged
    /// (showing why not).
    fn staging(&mut self, ix: usize, cx: &mut Context<Self>) -> bool {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        if let Err(reason) = self.stageable(ix) {
            self.notice = Some(reason.into());
            cx.notify();
            return false;
        }
        true
    }

    /// Whether console `ix` is running, which it then says. A submit under
    /// way was made from what is staged and from the result that is shown:
    /// neither changes until it is back, or its rows would stay staged and
    /// be written a second time.
    fn busy(&mut self, ix: usize, cx: &mut Context<Self>) -> bool {
        let running = self.consoles[ix].running;
        if running {
            self.notice = Some("The console is running".into());
            cx.notify();
        }
        running
    }

    /// The rows the selection touches; the cursor's row when one cell is
    /// selected.
    pub(super) fn selected_rows(&self, ix: usize) -> Vec<usize> {
        let Some(console) = self.consoles.get(ix) else {
            return Vec::new();
        };
        match (self.selected_span(ix), console.selected) {
            (Some((rows, _)), _) => rows.filter(|row| *row < console.rows()).collect(),
            (None, Some((row, _))) if row < console.rows() => vec![row],
            _ => Vec::new(),
        }
    }

    /// The selected cells; the cursor cell when it is alone.
    fn selected_cells(&self, ix: usize) -> Vec<(usize, usize)> {
        let Some(console) = self.consoles.get(ix) else {
            return Vec::new();
        };
        match (self.selected_span(ix), console.selected) {
            (Some((rows, cols)), _) => rows
                .flat_map(|row| cols.clone().map(move |col| (row, col)))
                .collect(),
            (None, Some(cell)) => vec![cell],
            _ => Vec::new(),
        }
    }

    /// The cells a value typed into `(row, col)` goes to: every editable
    /// cell of the selected block when the cell is part of one.
    pub(super) fn fill_cells(&self, ix: usize, row: usize, col: usize) -> Vec<(usize, usize)> {
        let block = self.selected_span(ix).filter(|(rows, cols)| {
            rows.contains(&row)
                && cols.contains(&col)
                && (rows.start() != rows.end() || cols.start() != cols.end())
        });
        match block {
            Some((rows, cols)) => rows
                .flat_map(|r| cols.clone().map(move |c| (r, c)))
                .filter(|(_, c)| self.column_editable(ix, *c) == Some(Ok(())))
                .collect(),
            None => vec![(row, col)],
        }
    }

    /// What each of the first `cols` cells of `row` would hold if the open
    /// cell editor were closed now: `None` for a cell it does not write.
    /// The other cells of a selected block show it while it is typed.
    pub(super) fn typed_cells(
        &self,
        ix: usize,
        row: usize,
        cols: usize,
        cx: &gpui::App,
    ) -> Vec<Option<Option<String>>> {
        let mut typed = vec![None; cols];
        let (Some(console), Some((source, id, at_row, at_col))) =
            (self.consoles.get(ix), self.cell_edit.as_ref())
        else {
            return typed;
        };
        let here = *source == console.source && *id == console.id;
        let Some((rows, span)) = self.selected_span(ix).filter(|(rows, span)| {
            here && rows.contains(&row) && rows.contains(at_row) && span.contains(at_col)
        }) else {
            return typed;
        };
        let text = self.cell_input.read(cx).content.to_string();
        if (rows.start() == rows.end() && span.start() == span.end())
            || console.staged.deleted.contains(&row)
            || text == self.cell_value(ix, *at_row, *at_col).unwrap_or_default()
        {
            return typed;
        }
        for col in span.filter(|col| *col < cols) {
            if self.column_editable(ix, col) == Some(Ok(())) {
                typed[col] = Some(self.typed_value(ix, col, text.clone()));
            }
        }
        typed
    }

    /// What typed `text` means for column `col`: nothing typed is NULL,
    /// except in a text column, where it is the empty string.
    pub(super) fn typed_value(&self, ix: usize, col: usize, text: String) -> Option<String> {
        let empty_is_null = text.is_empty()
            && (self.table_target(ix))
                .and_then(|target| target.column_meta(col))
                .is_some_and(|column| column.nullable && !column.is_text());
        (!empty_is_null).then_some(text)
    }

    /// Adds a row holding `values` (the rest take their defaults) and puts
    /// the cursor on it.
    pub(super) fn add_row(
        &mut self,
        ix: usize,
        values: Vec<(usize, Option<String>)>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if !self.staging(ix, cx) {
            return None;
        }
        let refusal = (self.edit_target(ix))
            .and_then(Result::ok)
            .and_then(|target| target.can_add().err());
        if let Some(reason) = refusal {
            self.notice = Some(reason.into());
            cx.notify();
            return None;
        }
        let console = &mut self.consoles[ix];
        let mut result = (**console.result.as_ref()?).clone();
        console.snapshot();
        result.rows.push(vec![None; result.columns.len()]);
        let row = result.rows.len() - 1;
        console.set_shown(result);
        console.staged.added += 1;
        for (col, value) in values {
            console.edits.insert((row, col), value);
        }
        let col = console.selected.map_or(0, |(_, col)| col);
        self.select_cell(ix, (row, col), false);
        self.reveal_cell(ix, (row, col));
        cx.notify();
        Some(row)
    }

    /// Adds a copy of each selected row.
    pub(super) fn clone_rows(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.staging(ix, cx) {
            return;
        }
        let rows = self.selected_rows(ix);
        let (Some(Ok(target)), Some(shown)) = (self.edit_target(ix), self.shown_result(ix)) else {
            return;
        };
        if let Err(reason) = target.can_clone() {
            self.notice = Some(reason.into());
            cx.notify();
            return;
        }
        // A cell its row leaves to the server (a new row's untouched cell,
        // one set to its default) is left to the server in the copy too.
        let console = &self.consoles[ix];
        let loaded = console.loaded();
        let unset = |row: usize, col: usize| {
            if row >= loaded {
                !console.edits.contains_key(&(row, col))
            } else {
                console.staged.defaults.contains(&(row, col))
            }
        };
        let copies: Vec<Vec<(usize, Option<String>)>> = rows
            .iter()
            .filter_map(|&row| Some((row, shown.rows.get(row)?)))
            .map(|(row, cells)| {
                let mut values = target.clone_values(cells);
                values.retain(|(col, _)| !unset(row, *col));
                values
            })
            .collect();
        for values in copies {
            self.add_row(ix, values, cx);
        }
    }

    /// Marks the selected rows for deletion, or takes the mark off when they
    /// all have it. A new row goes away.
    pub(super) fn toggle_delete_rows(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.staging(ix, cx) {
            return;
        }
        let rows = self.selected_rows(ix);
        if rows.is_empty() {
            return;
        }
        let console = &mut self.consoles[ix];
        let loaded = console.loaded();
        let (old, new): (Vec<usize>, Vec<usize>) = rows.into_iter().partition(|row| *row < loaded);
        console.snapshot();
        let restore = !old.is_empty() && old.iter().all(|row| console.staged.deleted.contains(row));
        for row in old {
            if restore {
                console.staged.deleted.remove(&row);
            } else {
                console.staged.deleted.insert(row);
            }
        }
        for row in new.into_iter().rev() {
            console.remove_new_row(row);
        }
        console.keep_selection_inside();
        cx.notify();
    }

    /// Sets the selected cells to their column's default.
    pub(super) fn set_default(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.staging(ix, cx) {
            return;
        }
        let cells: Vec<(usize, usize)> = (self.selected_cells(ix).into_iter())
            .filter(|(_, col)| self.column_editable(ix, *col) == Some(Ok(())))
            .collect();
        if cells.is_empty() {
            return;
        }
        let console = &mut self.consoles[ix];
        let loaded = console.loaded();
        console.snapshot();
        for cell in cells {
            if cell.0 >= loaded {
                // A new row's cell without a value is its default.
                console.edits.remove(&cell);
            } else if !console.staged.deleted.contains(&cell.0) {
                console.edits.insert(cell, None);
                console.staged.defaults.insert(cell);
            }
        }
        cx.notify();
    }

    /// Sets the selected cells to NULL.
    pub(super) fn set_null(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.staging(ix, cx) {
            return;
        }
        let cells: Vec<(usize, usize)> = (self.selected_cells(ix).into_iter())
            .filter(|(_, col)| self.column_editable(ix, *col) == Some(Ok(())))
            .collect();
        if cells.is_empty() {
            return;
        }
        self.consoles[ix].snapshot();
        for (row, col) in cells {
            self.set_cell(ix, row, col, None);
        }
        cx.notify();
    }

    /// Copies `cells` as `text`, and keeps them for a paste into a grid.
    pub(super) fn copy_cells(
        &mut self,
        text: String,
        cells: Vec<Vec<Option<String>>>,
        cx: &mut Context<Self>,
    ) {
        self.copied = Some(Copied {
            text: text.clone(),
            cells,
        });
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Pastes into the selected cells: one value goes to all of them, a
    /// block is laid from their top left corner (and repeated when the
    /// selection is a whole number of blocks).
    pub(super) fn paste_cells(&mut self, ix: usize, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        // A copied NULL is empty text, which the clipboard gives back as
        // nothing; an image or a file is not that.
        let blank = (item.iter().flat_map(|item| item.entries()))
            .all(|entry| matches!(entry, gpui::ClipboardEntry::String(_)));
        let null_copied = blank && (self.copied.as_ref()).is_some_and(|c| c.text.is_empty());
        let text = match item.and_then(|item| item.text()) {
            Some(text) => text,
            None if null_copied => String::new(),
            None => return,
        };
        if !self.staging(ix, cx) {
            return;
        }
        let Some((rows, cols)) = self.selected_span(ix).or_else(|| {
            let (row, col) = self.consoles[ix].selected?;
            Some((row..=row, col..=col))
        }) else {
            return;
        };
        let selected = (rows.end() - rows.start() + 1, cols.end() - cols.start() + 1);
        // Text from elsewhere has no NULLs: a column reads an empty field
        // as it reads nothing typed.
        let own = (self.copied.as_ref())
            .filter(|copied| copied.text == text)
            .map(|copied| copied.cells.clone());
        let foreign = own.is_none();
        let block = own.unwrap_or_else(|| pasted_block(&text, selected.0));
        let size = (block.len(), block.iter().map(Vec::len).max().unwrap_or(0));
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let repeats = selected.0 % size.0 == 0 && selected.1 % size.1 == 0;
        let (height, width) = if repeats { selected } else { size };
        let grid = (self.consoles[ix].rows(), self.consoles[ix].widths.len());
        let (mut cells, mut left_out, mut reason) = (Vec::new(), 0, None);
        for r in 0..height {
            for c in 0..width {
                let Some(value) = block[r % size.0].get(c % size.1) else {
                    continue;
                };
                let (row, col) = (rows.start() + r, cols.start() + c);
                if row >= grid.0 || col >= grid.1 {
                    left_out += 1;
                    continue;
                }
                if self.consoles[ix].staged.deleted.contains(&row) {
                    left_out += 1;
                    reason = Some("The row is marked for deletion");
                    continue;
                }
                if let Some(Err(why)) = self.column_editable(ix, col) {
                    left_out += 1;
                    reason = Some(why);
                    continue;
                }
                let value = match value {
                    Some(text) if foreign => self.typed_value(ix, col, text.clone()),
                    value => value.clone(),
                };
                cells.push((row, col, value));
            }
        }
        if left_out > 0 {
            self.notice = Some(format!(
                "{left_out} value{} not pasted: {}",
                if left_out == 1 { " was" } else { "s were" },
                reason.unwrap_or("outside the result")
            ));
        }
        if !cells.is_empty() {
            self.consoles[ix].snapshot();
            for (row, col, value) in cells {
                self.set_cell(ix, row, col, value);
            }
        }
        cx.notify();
    }

    /// Puts the selected cells back to what was loaded.
    pub(super) fn revert_cells(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        if self.busy(ix, cx) {
            return;
        }
        let cells = self.selected_cells(ix);
        let console = &mut self.consoles[ix];
        console.snapshot();
        for cell in cells {
            console.edits.remove(&cell);
            console.staged.defaults.remove(&cell);
        }
        cx.notify();
    }

    /// Drops everything staged for the selected rows.
    pub(super) fn revert_rows(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        if self.busy(ix, cx) {
            return;
        }
        let rows = self.selected_rows(ix);
        let console = &mut self.consoles[ix];
        let loaded = console.loaded();
        console.snapshot();
        for row in rows.into_iter().rev() {
            if row >= loaded {
                console.remove_new_row(row);
            } else {
                console.edits.retain(|(r, _), _| *r != row);
                console.staged.defaults.retain(|(r, _)| *r != row);
                console.staged.deleted.remove(&row);
            }
        }
        console.keep_selection_inside();
        cx.notify();
    }

    /// The keys of an editable grid that are not about one cell's text.
    /// Answers whether it took the key.
    pub(super) fn edit_key(
        &mut self,
        ix: usize,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !(modifiers.platform || modifiers.control) || modifiers.alt {
            return false;
        }
        let command = match (event.keystroke.key.as_str(), modifiers.shift) {
            ("n", false) => "add",
            ("d", false) => "clone",
            ("backspace" | "delete", false) => "delete",
            ("e", false) => "form",
            ("z", false) => "undo",
            ("z", true) => "redo",
            ("p", true) => "preview",
            ("enter", false) => "submit",
            _ => return false,
        };
        self.edit_command(ix, command, window, cx)
    }

    /// Runs one of the grid's editing commands on console `ix`. False when
    /// the grid has nothing for it, so the key keeps its meaning elsewhere.
    pub(super) fn edit_command(
        &mut self,
        ix: usize,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let editable = self.edit_target(ix).is_some_and(|target| target.is_ok());
        if !editable || self.consoles[ix].plan.is_some() {
            return false;
        }
        match command {
            "add" => {
                self.add_row(ix, Vec::new(), cx);
            }
            "clone" => self.clone_rows(ix, cx),
            "delete" => self.toggle_delete_rows(ix, cx),
            "form" => self.open_row_form(ix, false, window, cx),
            "undo" => {
                self.commit_cell_edit(cx);
                if !self.busy(ix, cx) {
                    self.consoles[ix].undo_staged();
                }
            }
            "redo" => {
                if !self.busy(ix, cx) {
                    self.consoles[ix].redo_staged();
                }
            }
            "preview" => {
                self.commit_cell_edit(cx);
                if self.consoles[ix].pending() == 0 {
                    return false;
                }
                self.open_change_preview(ix, false, cx);
            }
            "submit" => {
                self.commit_cell_edit(cx);
                if self.consoles[ix].pending() == 0 {
                    return false;
                }
                self.submit_edits(cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// One of the grid's bound keys: its command, or the key goes on to
    /// whoever else binds it.
    pub(super) fn edit_action(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Under the form or the preview the grid's keys do nothing, and go
        // no further: Cmd+Enter that opened the preview is not, pressed
        // again, the Enter that goes ahead with it.
        if self.row_form.is_some() || self.change_preview.is_some() {
            return;
        }
        let taken =
            (self.active_index()).is_some_and(|ix| self.edit_command(ix, command, window, cx));
        if !taken {
            cx.propagate();
        }
    }

    /// Escape: closes the innermost thing editing has open (a cell's menu,
    /// the row form or the preview, a cell's editor without keeping what was
    /// typed, a cell's popover). False when nothing was open.
    pub(super) fn dismiss_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.grid_menu.take().is_some()
            || self.row_lookup.take().is_some()
            || self.close_edit_dialogs()
        {
            self.focus_grid = true;
        } else if self.cell_edit.take().is_some() {
            window.focus(&self.grid_focus, cx);
        } else if self.cell_preview.is_some() {
            self.focus_grid = true;
            self.close_preview(false, cx);
        } else {
            return false;
        }
        cx.notify();
        true
    }

    /// Tab in a cell's editor: keeps its value and edits the next cell that
    /// takes typed text (the one before with `back`), in the next row at a
    /// row's end.
    pub(super) fn edit_next_cell(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source, id, row, col)) = self.cell_edit.clone() else {
            return;
        };
        self.commit_cell_edit(cx);
        self.focus_grid = true;
        cx.notify();
        let Some(ix) = self.console_index(&source, id) else {
            return;
        };
        let Some(result) = self.consoles[ix].result.clone() else {
            return;
        };
        let (rows, cols) = (result.rows.len(), result.columns.len());
        let mut at = row * cols + col;
        loop {
            at = match (back, at) {
                (true, 0) => return,
                (true, _) => at - 1,
                (false, _) if at + 1 >= rows * cols => return,
                (false, _) => at + 1,
            };
            let (r, c) = (at / cols, at % cols);
            let typed = self.column_editable(ix, c) == Some(Ok(()))
                && !self.consoles[ix].staged.deleted.contains(&r)
                && (self.table_target(ix))
                    .is_none_or(|target| matches!(target.editor(c), Editor::Text | Editor::Json))
                && !(self.cell_value(ix, r, c)).is_some_and(|v| v.contains('\n'));
            if typed {
                self.select_cell(ix, (r, c), false);
                self.focus_grid = false;
                self.open_cell(ix, r, c, window, cx);
                return;
            }
        }
    }

    // ---- the cell menu and the lists of values ----

    fn show_grid_menu(
        &mut self,
        (ix, row, col): (usize, usize, usize),
        label: &'static str,
        items: Vec<MenuItem>,
        anchor: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let console = &self.consoles[ix];
        let key = (console.source.clone(), console.id);
        let menu = cx.new(|cx| Menu::new(label, items, window, cx));
        let events = cx.subscribe_in(&menu, window, |this, _, event: &MenuEvent, window, cx| {
            let Some(open) = this.grid_menu.take() else {
                return;
            };
            this.focus_grid = true;
            if let MenuEvent::Picked(id, _) = event {
                this.run_grid_action(id, &open, window, cx);
            }
            cx.notify();
        });
        self.grid_menu = Some(GridMenu {
            key,
            row,
            col,
            anchor,
            menu,
            _events: events,
        });
        cx.notify();
    }

    /// A boolean's or an enum's values under the cell, when the column has
    /// such a list. Answers whether it opened.
    pub(super) fn open_value_list(
        &mut self,
        ix: usize,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = self.table_target(ix) else {
            return false;
        };
        let labels: Vec<String> = match target.editor(col) {
            Editor::Bool => vec!["true".into(), "false".into()],
            Editor::Enum(labels) => labels,
            Editor::Json | Editor::Text => return false,
        };
        let nullable = target.column_meta(col).is_none_or(|c| c.nullable);
        let mut items: Vec<MenuItem> = labels
            .into_iter()
            .map(|label| MenuAction::new(format!("value:{label}"), label).into())
            .collect();
        if nullable {
            items.push(MenuItem::Separator);
            items.push(MenuAction::new("pick-null", "NULL").into());
        }
        self.reveal_cell(ix, (row, col));
        let cell = self.cell_bounds(ix, row, col);
        let under = gpui::point(cell.origin.x, cell.origin.y + cell.size.height);
        self.show_grid_menu((ix, row, col), "Cell values", items, under, window, cx);
        true
    }

    /// Right click on a cell: what can be done with it and its row.
    pub(super) fn open_grid_menu(
        &mut self,
        ix: usize,
        row: usize,
        col: usize,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        // A click outside the selection moves it; one inside keeps the block.
        let inside = (self.selected_cells(ix)).contains(&(row, col));
        if !inside {
            self.select_cell(ix, (row, col), false);
        }
        let ids = self.grid_menu_ids(ix, row, col);
        let kind = self.kind_of(&self.consoles[ix].source);
        let default_label = (self.table_target(ix)).map_or("Set DEFAULT", |t| t.default_label());
        let action = |id: &'static str| -> MenuItem {
            let (label, shortcut) = match id {
                "edit" => ("Edit", "↩"),
                "form" => ("Edit row…", "⌘E"),
                "paste" => ("Paste", "⌘V"),
                "null" => ("Set NULL", "⌫"),
                "default" => (default_label, ""),
                "revert-cell" => ("Revert cell", ""),
                "revert-row" => ("Revert row", ""),
                "add" => ("Add row", "⌘N"),
                "clone" => ("Clone row", "⌘D"),
                "delete" => ("Delete row", "⌘⌫"),
                "restore" => ("Keep row", "⌘⌫"),
                "go" => ("Go to referenced row", ""),
                "go-table" => ("Go to row in table…", ""),
                "copy" => ("Copy", "⌘C"),
                "copy-row" => ("Copy row", "⇧⌘C"),
                _ => ("Copy row as", ""),
            };
            let item = MenuAction::new(id, label);
            if id == "copy-as" {
                let formats = (self.row_formats(ix).into_iter())
                    .map(|format| MenuAction::new(format.id(), format.label(kind)))
                    .collect();
                return item.submenu(formats).into();
            }
            let item = if id == "delete" { item.danger() } else { item };
            if shortcut.is_empty() {
                item.into()
            } else {
                item.shortcut(shortcut).into()
            }
        };
        let mut items = Vec::new();
        for group in ids.split(|id| *id == "-") {
            if group.is_empty() {
                continue;
            }
            if !items.is_empty() {
                items.push(MenuItem::Separator);
            }
            items.extend(group.iter().map(|id| action(id)));
        }
        self.show_grid_menu((ix, row, col), "Cell actions", items, at, window, cx);
    }

    /// The cell menu's entries for `(row, col)`, `"-"` between its groups.
    pub(super) fn grid_menu_ids(&self, ix: usize, row: usize, col: usize) -> Vec<&'static str> {
        let console = &self.consoles[ix];
        let editable = self.column_editable(ix, col) == Some(Ok(()));
        let stageable = self.stageable(ix).is_ok();
        let deleted = console.staged.deleted.contains(&row);
        let new = row >= console.loaded();
        let mut ids = Vec::new();
        if editable && !deleted {
            ids.extend(["edit", "paste", "null", "default"]);
        }
        if stageable && !deleted {
            ids.push("form");
        }
        if console.edits.contains_key(&(row, col)) {
            ids.push("revert-cell");
        }
        if deleted || new || console.edits.keys().any(|(r, _)| *r == row) {
            ids.push("revert-row");
        }
        ids.push("-");
        if stageable {
            ids.extend(["add", "clone", if deleted { "restore" } else { "delete" }]);
        }
        ids.push("-");
        let referenced = (self.table_target(ix))
            .zip(self.shown_result(ix))
            .is_some_and(|(target, shown)| {
                (target.foreign_key(col).zip(shown.rows.get(row)))
                    .is_some_and(|(key, cells)| target.referenced_sql(key, cells).is_some())
            });
        if referenced {
            ids.push("go");
        }
        if self.kind_of(&console.source) != DbKind::Redis && self.cell_value(ix, row, col).is_some()
        {
            ids.push("go-table");
        }
        ids.push("-");
        ids.extend(["copy", "copy-row", "copy-as"]);
        ids
    }

    pub(super) fn run_grid_action(
        &mut self,
        id: &str,
        open: &GridMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.console_index(&open.key.0, open.key.1) else {
            return;
        };
        let (row, col) = (open.row, open.col);
        if let Some(label) = id.strip_prefix("value:") {
            self.pick_value(ix, row, col, Some(label.to_owned()), cx);
            return;
        }
        if let Some(format) = RowFormat::ALL.into_iter().find(|f| f.id() == id) {
            self.copy_rows_as(ix, format, cx);
            return;
        }
        match id {
            "pick-null" => self.pick_value(ix, row, col, None, cx),
            "null" => self.set_null(ix, cx),
            "paste" => self.paste_cells(ix, cx),
            "edit" => {
                self.focus_grid = false;
                self.open_cell(ix, row, col, window, cx)
            }
            "form" => self.open_row_form(ix, false, window, cx),
            "default" => self.set_default(ix, cx),
            "revert-cell" => self.revert_cells(ix, cx),
            "revert-row" => self.revert_rows(ix, cx),
            "add" => {
                self.add_row(ix, Vec::new(), cx);
            }
            "clone" => self.clone_rows(ix, cx),
            "delete" | "restore" => self.toggle_delete_rows(ix, cx),
            "go" => self.go_to_referenced(ix, row, col, cx),
            "go-table" => self.open_row_lookup((ix, row, col), open.anchor, window, cx),
            "copy" => {
                let value = self.cell_value(ix, row, col);
                self.copy_cells(value.clone().unwrap_or_default(), vec![vec![value]], cx);
            }
            "copy-row" => {
                if let Some(shown) = self.shown_result(ix) {
                    let cells: Vec<Vec<Option<String>>> = (self.selected_rows(ix).iter())
                        .filter_map(|row| shown.rows.get(*row).cloned())
                        .collect();
                    let text: Vec<String> = cells.iter().map(|row| grid::row_tsv(row)).collect();
                    self.copy_cells(text.join("\n"), cells, cx);
                }
            }
            _ => {}
        }
    }

    /// A value picked from a cell's list goes to the cell, or to the block
    /// it is part of.
    fn pick_value(
        &mut self,
        ix: usize,
        row: usize,
        col: usize,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.staging(ix, cx) {
            return;
        }
        self.consoles[ix].snapshot();
        for (r, c) in self.fill_cells(ix, row, col) {
            self.set_cell(ix, r, c, value.clone());
        }
        cx.notify();
    }

    pub(super) fn grid_menu_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.grid_menu.as_ref()?;
        Some(
            menu_popover(&open.menu, Anchor::Point(open.anchor), cx)
                .gap(0.)
                .into_any_element(),
        )
    }

    // ---- rows in other formats, and referenced rows ----

    /// What **Copy row as** offers: statements only for a table's rows.
    fn row_formats(&self, ix: usize) -> Vec<RowFormat> {
        let table = self.table_target(ix).is_some();
        (RowFormat::ALL.into_iter())
            .filter(|format| table || matches!(format, RowFormat::Export(_)))
            .collect()
    }

    fn copy_rows_as(&mut self, ix: usize, format: RowFormat, cx: &mut Context<Self>) {
        match format {
            RowFormat::Insert => self.copy_as_sql(ix, false, cx),
            RowFormat::Update => self.copy_as_sql(ix, true, cx),
            RowFormat::Export(format) => self.copy_as_text(ix, format, cx),
        }
    }

    /// What each column of the shown result holds, as far as it is known:
    /// booleans in any result, the other types in one table's.
    pub(super) fn column_kinds(&self, ix: usize) -> Vec<ColumnKind> {
        let Some(console) = self.consoles.get(ix) else {
            return Vec::new();
        };
        let bools = console.bools.get(console.current);
        let target = self.table_target(ix);
        (0..console.result.as_ref().map_or(0, |r| r.columns.len()))
            .map(|col| {
                if bools.is_some_and(|bools| bools.contains(&col)) {
                    return ColumnKind::Bool;
                }
                (target.and_then(|t| t.column_meta(col)))
                    .map_or(ColumnKind::Unknown, |column| column.kind())
            })
            .collect()
    }

    /// Puts the selected rows, with every column of the result, on the
    /// clipboard.
    fn copy_as_text(&mut self, ix: usize, format: ExportFormat, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let Some(shown) = self.shown_result(ix) else {
            return;
        };
        let rows: Vec<Vec<Option<String>>> = (self.selected_rows(ix).iter())
            .filter_map(|row| shown.rows.get(*row).cloned())
            .collect();
        if rows.is_empty() {
            return;
        }
        let columns: Vec<String> = shown.columns.iter().map(|c| c.name.clone()).collect();
        let options = ExportOptions {
            kinds: self.column_kinds(ix),
            language: self.kind_of(&self.consoles[ix].source),
            ..ExportOptions::default()
        };
        let text = socode_core::db::copy_rows(format, &columns, &rows, &options);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notice = Some(format!(
            "Copied {} row{} as {}",
            rows.len(),
            if rows.len() == 1 { "" } else { "s" },
            format.label()
        ));
        cx.notify();
    }

    /// Puts the selected rows on the clipboard as INSERTs or UPDATEs.
    pub(super) fn copy_as_sql(&mut self, ix: usize, update: bool, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        let (Some(target), Some(shown)) = (self.table_target(ix), self.shown_result(ix)) else {
            return;
        };
        let statements: Vec<String> = (self.selected_rows(ix).iter())
            .filter_map(|row| shown.rows.get(*row))
            .map(|row| {
                if update {
                    target.row_update_sql(row)
                } else {
                    target.row_insert_sql(row)
                }
            })
            .collect();
        if statements.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(statements.join("\n")));
        self.notice = Some(format!(
            "Copied {} statement{}",
            statements.len(),
            if statements.len() == 1 { "" } else { "s" }
        ));
        cx.notify();
    }

    /// Whether `(row, col)` holds a foreign key that leads to a row.
    pub(super) fn leads_somewhere(&self, ix: usize, row: usize, col: usize) -> bool {
        self.referenced_statement(ix, row, col).is_some()
    }

    fn referenced_statement(&self, ix: usize, row: usize, col: usize) -> Option<String> {
        let target = self.table_target(ix)?;
        let key = target.foreign_key(col)?;
        let shown = self.shown_result(ix)?;
        target.referenced_sql(key, shown.rows.get(row)?)
    }

    /// Opens the row a foreign key cell refers to as another result tab of
    /// the console (the tab it already has, when it was opened before).
    pub(super) fn go_to_referenced(
        &mut self,
        ix: usize,
        row: usize,
        col: usize,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        let Some(sql) = self.referenced_statement(ix, row, col) else {
            self.notice = Some("This cell does not refer to a row".into());
            cx.notify();
            return;
        };
        self.open_rows(ix, sql, "The referenced row could not be read", cx);
    }

    /// The console's connection, when a statement can go over it now; says
    /// why not otherwise.
    pub(super) fn idle_connection(
        &mut self,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> Option<Arc<Connection>> {
        if self.busy(ix, cx) {
            return None;
        }
        let conn = (self.consoles[ix].conn.clone()).filter(|c| !c.is_closed());
        if conn.is_none() {
            self.notice = Some("The console's connection is closed".into());
            cx.notify();
        }
        conn
    }

    /// Opens what `sql` reads as another result tab of the console (the tab
    /// it already has, when it was opened before). `lost` is said when no
    /// answer comes.
    pub(super) fn open_rows(
        &mut self,
        ix: usize,
        sql: String,
        lost: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.busy(ix, cx) {
            return;
        }
        let console = &self.consoles[ix];
        if let Some(tab) = console.all.iter().position(|r| r.statement == sql) {
            self.consoles[ix].switch_result(tab);
            cx.notify();
            return;
        }
        let Some(conn) = self.idle_connection(ix, cx) else {
            return;
        };
        let console = &self.consoles[ix];
        let limit = self.limit;
        let key = (console.source.clone(), console.id);
        let work = async move {
            let mut result = conn.look_up(&sql, limit).await?;
            let (bools, target) = if conn.kind().edits_rows() {
                let (bools, target) = conn.describe_result(&sql, true).await;
                (bools, Some(target))
            } else {
                (Vec::new(), None)
            };
            for row in &mut result.rows {
                spell_bools(row, &bools);
            }
            Ok::<_, DbError>((result, bools, target))
        };
        let task = self.spawn_db(cx, work, move |this, out, cx| {
            let Some(ix) = this.console_index(&key.0, key.1) else {
                return;
            };
            let console = &mut this.consoles[ix];
            console.running = false;
            console.task = None;
            match out {
                Some(Ok((result, bools, target))) => this.add_tab(ix, result, bools, target),
                Some(Err(error)) => this.notice = Some(error.message),
                None => this.notice = Some(lost.into()),
            }
            cx.notify();
        });
        self.consoles[ix].running = true;
        self.consoles[ix].task = Some(task);
        cx.notify();
    }

    /// Adds `result` as a result tab that can be closed, and shows it.
    pub(super) fn add_tab(
        &mut self,
        ix: usize,
        result: QueryResult,
        bools: Vec<usize>,
        target: Editable,
    ) {
        let console = &mut self.consoles[ix];
        let before = console.all.len();
        console.targets.resize(before, None);
        console.bools.resize(before, Vec::new());
        console.tabs.opened.resize(before, false);
        console.all.push(Arc::new(result));
        console.targets.push(target);
        console.bools.push(bools);
        console.tabs.opened.push(true);
        console.error = None;
        console.plan = None;
        self.results_hidden = false;
        self.consoles[ix].switch_result(before);
    }

    /// Closes a tab opened from a cell. One with staged changes stays.
    pub(super) fn close_tab(&mut self, ix: usize, tab: usize, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        if self.busy(ix, cx) {
            return;
        }
        let console = &mut self.consoles[ix];
        if !console.tabs.opened.get(tab).copied().unwrap_or(false) || console.all.len() < 2 {
            return;
        }
        let pending = console.pending_in(tab);
        if pending > 0 {
            self.notice = Some(format!("Submit or revert {} first", changes(pending)));
            cx.notify();
            return;
        }
        if tab == console.current {
            console.switch_result(if tab == 0 { 1 } else { tab - 1 });
        }
        console.all.remove(tab);
        if tab < console.tabs.opened.len() {
            console.tabs.opened.remove(tab);
        }
        if tab < console.targets.len() {
            console.targets.remove(tab);
        }
        if tab < console.bools.len() {
            console.bools.remove(tab);
        }
        if tab < console.tabs.parked.len() {
            console.tabs.parked.remove(tab);
        }
        if console.current > tab {
            console.current -= 1;
        }
        cx.notify();
    }

    /// A result tab was pressed: show it, with what it had staged.
    pub(super) fn show_tab(&mut self, ix: usize, tab: usize, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        if tab != self.consoles[ix].current && self.busy(ix, cx) {
            return;
        }
        self.consoles[ix].switch_result(tab);
        cx.notify();
    }

    // ---- the statements, their preview, submit and undo ----

    pub(super) fn batch(&self, ix: usize) -> Option<Batch> {
        let target = self.edit_target(ix)?.ok()?.clone();
        let console = &self.consoles[ix];
        let result = console.result.clone()?;
        let loaded = console.loaded();
        let (mut items, mut sql) = (Vec::new(), Vec::new());
        for &row in &console.staged.deleted {
            if let Some(original) = result.rows.get(row).filter(|_| row < loaded) {
                sql.push(target.delete_sql(original));
                items.push(Item::Delete { row });
            }
        }
        let mut by_row: BTreeMap<usize, Vec<(usize, Option<String>)>> = BTreeMap::new();
        for (&(row, col), value) in &console.edits {
            if !console.staged.deleted.contains(&row) && row < result.rows.len() {
                by_row.entry(row).or_default().push((col, value.clone()));
            }
        }
        let mut edited = Vec::new();
        let mut new_rows = BTreeMap::new();
        for (row, mut cells) in by_row {
            cells.sort_by_key(|(col, _)| *col);
            if row >= loaded {
                new_rows.insert(row, cells);
                continue;
            }
            edited.extend(cells.iter().map(|(col, _)| *col));
            let defaults: Vec<usize> = (cells.iter().map(|(col, _)| *col))
                .filter(|col| console.staged.defaults.contains(&(row, *col)))
                .collect();
            let edit = RowEdit {
                row,
                original: result.rows[row].clone(),
                changes: cells,
            };
            sql.push(target.update_sql_with(&edit, &defaults));
            items.push(Item::Update { edit });
        }
        for row in loaded..result.rows.len() {
            sql.push(target.insert_sql(&new_rows.remove(&row).unwrap_or_default()));
            items.push(Item::Insert { row });
        }
        let warnings = target.spread_warnings(!console.staged.deleted.is_empty(), &edited);
        let bools = (console.bools.get(console.current).cloned()).unwrap_or_default();
        Some(Batch {
            target,
            items,
            sql,
            warnings,
            result,
            bools,
        })
    }

    /// Shows the statements a submit (or the undo of the last one) would
    /// run, before it does.
    pub(super) fn open_change_preview(&mut self, ix: usize, undo: bool, cx: &mut Context<Self>) {
        let console = &self.consoles[ix];
        let key = (console.source.clone(), console.id);
        let (lines, mut warnings) = if undo {
            let Some(last) = &console.last_submit else {
                return;
            };
            let lines = (last.steps.iter())
                .map(|step| (step.label, step.sql.clone()))
                .collect();
            let lossy = last.lossy.then(|| {
                "Rows the database removed or changed in other tables during the submit \
                 are not restored."
                    .to_owned()
            });
            (lines, lossy.into_iter().collect::<Vec<_>>())
        } else {
            let Some(batch) = self.batch(ix) else {
                return;
            };
            let lines = (batch.items.iter().zip(batch.sql))
                .map(|(item, sql)| (item.label(), sql))
                .collect::<Vec<_>>();
            (lines, batch.warnings)
        };
        if lines.is_empty() {
            self.notice = Some("Nothing is staged".into());
            cx.notify();
            return;
        }
        warnings.dedup();
        let production = self.source(&key.0).is_some_and(|s| s.production);
        let expect = production.then(|| if undo { "UNDO" } else { "SUBMIT" }.to_owned());
        self.confirm_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.change_preview = Some(ChangePreview {
            key,
            undo,
            lines,
            warnings,
            expect,
        });
        cx.notify();
    }

    /// The preview's button, or Enter in its confirmation field.
    pub(super) fn confirm_change_preview(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.change_preview else {
            return;
        };
        let expect = preview.expect.clone();
        if !self.typed_confirmation(expect.as_deref(), cx) {
            return;
        }
        let Some(preview) = self.change_preview.take() else {
            return;
        };
        self.focus_grid = true;
        let Some(ix) = self.console_index(&preview.key.0, preview.key.1) else {
            return;
        };
        if preview.undo {
            self.undo_submit(ix, true, cx);
        } else {
            self.submit_changes(ix, true, cx);
        }
    }

    /// Writes what is staged on the shown result as one transaction. On a
    /// production source, and when the database would carry a change on to
    /// other tables, the statements are shown first.
    pub(super) fn submit_changes(&mut self, ix: usize, confirmed: bool, cx: &mut Context<Self>) {
        if self.consoles[ix].running || self.consoles[ix].pending() == 0 {
            return;
        }
        match self.edit_target(ix) {
            Some(Ok(_)) => {}
            Some(Err(reason)) => {
                self.notice = Some(format!("{reason}: the changes cannot be saved"));
                cx.notify();
                return;
            }
            None => return,
        }
        let Some(batch) = self.batch(ix) else {
            return;
        };
        let console = &self.consoles[ix];
        let production = self.source(&console.source).is_some_and(|s| s.production);
        if !confirmed && (production || !batch.warnings.is_empty()) {
            self.open_change_preview(ix, false, cx);
            return;
        }
        let Some(conn) = console.conn.clone().filter(|c| !c.is_closed()) else {
            self.notice = Some("The console's connection is closed".into());
            cx.notify();
            return;
        };
        let key = (console.source.clone(), console.id);
        let statements = batch.sql.clone();
        let work = async move { conn.write_statements(&statements).await };
        let task = self.spawn_db(cx, work, move |this, out, cx| {
            if let Some(ix) = this.console_index(&key.0, key.1) {
                this.finish_submit(ix, batch, out, cx);
            }
        });
        self.consoles[ix].staged.failed = None;
        self.consoles[ix].staged.failure = None;
        self.consoles[ix].running = true;
        self.consoles[ix].task = Some(task);
        cx.notify();
    }

    /// A submit came back: the grid shows what the server stored and the
    /// way to undo it is kept, or the failed row is marked.
    pub(super) fn finish_submit(
        &mut self,
        ix: usize,
        batch: Batch,
        out: Option<Result<Applied, WriteError>>,
        cx: &mut Context<Self>,
    ) {
        let console = &mut self.consoles[ix];
        console.running = false;
        console.task = None;
        cx.notify();
        let applied = match out {
            Some(Ok(applied)) => applied,
            Some(Err(error)) => {
                let item = error.at.and_then(|at| batch.items.get(at));
                let title = match item {
                    Some(item) => {
                        let row = item.row();
                        console.staged.failed = Some(row);
                        let shown = batch.result.rows.get(row).cloned().unwrap_or_default();
                        let named = batch.target.describe_row(row, &shown);
                        let what = match item {
                            Item::Insert { .. } => format!("New row {} was not added", row + 1),
                            Item::Update { .. } => format!("{named} was not updated"),
                            Item::Delete { .. } => format!("{named} was not deleted"),
                        };
                        format!("{what}. {}", error.outcome())
                    }
                    None => error.outcome().to_owned(),
                };
                console.staged.failure = Some(Failure::new(title, error));
                return;
            }
            None => {
                self.notice = Some("The changes were not saved".into());
                return;
            }
        };
        let Batch {
            target,
            items,
            warnings,
            result,
            bools,
            ..
        } = batch;
        let blank = vec![None; result.columns.len()];
        let mut rows = result.rows.clone();
        let mut removed = Vec::new();
        let mut steps = Vec::new();
        for (at, (item, (columns, cells))) in items.iter().zip(applied.rows).enumerate() {
            match item {
                Item::Delete { row } => {
                    steps.push(UndoStep {
                        label: "insert",
                        sql: target.undo_delete_sql(&columns, &cells, applied.literals.get(at)),
                        shown: None,
                        restores: true,
                        removes: false,
                    });
                    removed.push(*row);
                }
                Item::Update { edit } => {
                    let returned = target.returned(&columns, cells);
                    let mut after = target.patch(&edit.original, returned);
                    let sql = target.undo_update_sql(edit, &after);
                    spell_bools(&mut after, &bools);
                    rows[edit.row] = after.clone();
                    steps.push(UndoStep {
                        label: "update",
                        sql,
                        shown: Some(after),
                        restores: false,
                        removes: false,
                    });
                }
                Item::Insert { row } => {
                    let returned = target.returned(&columns, cells);
                    let mut after = target.patch(&blank, returned);
                    let sql = target.undo_insert_sql(&after);
                    spell_bools(&mut after, &bools);
                    rows[*row] = after.clone();
                    steps.push(UndoStep {
                        label: "delete",
                        sql,
                        shown: Some(after),
                        restores: false,
                        removes: true,
                    });
                }
            }
        }
        removed.sort_unstable();
        for row in removed.into_iter().rev() {
            rows.remove(row);
        }
        // The last statement is undone first.
        steps.reverse();
        let saved = format!(
            "Saved {} row{}",
            items.len(),
            if items.len() == 1 { "" } else { "s" }
        );
        let still_shown =
            (console.result.as_ref()).is_some_and(|shown| Arc::ptr_eq(shown, &result));
        if still_shown {
            let mut patched = (*result).clone();
            patched.rows = rows;
            console.set_shown(patched);
            console.edits.clear();
            console.staged = Staged::default();
            console.keep_selection_inside();
            console.note = Some(if applied.in_transaction {
                "Saved in your open transaction: COMMIT to keep it".into()
            } else {
                saved
            });
        } else {
            // Another result is shown by now: the saved rows are still taken
            // out of what their tab has staged, or they would be written
            // again.
            if let Some(tab) = console.all.iter().position(|r| Arc::ptr_eq(r, &result)) {
                let mut patched = (*result).clone();
                patched.rows = rows;
                console.all[tab] = Arc::new(patched);
                if let Some(Some(parked)) = console.tabs.parked.get_mut(tab) {
                    parked.edits.clear();
                    parked.staged = Staged::default();
                }
            }
            self.notice = Some(saved);
        }
        self.consoles[ix].last_submit = Some(LastSubmit {
            statement: result.statement.clone(),
            target,
            bools,
            steps,
            lossy: !warnings.is_empty(),
        });
    }

    /// Why the last submit cannot be undone now; `None` when it can.
    pub(super) fn undo_refusal(&self, ix: usize) -> Option<&'static str> {
        let console = &self.consoles[ix];
        if console.last_submit.is_none() {
            Some("Nothing was submitted in this console")
        } else if self.source(&console.source).is_none_or(|s| s.read_only) {
            Some("Read-only data source")
        } else if console.running {
            Some("The console is running")
        } else if console.pending_all() > 0 {
            Some("Submit or revert the pending changes first")
        } else {
            None
        }
    }

    /// Runs the statements that put back what the last submit changed,
    /// after showing them.
    pub(super) fn undo_submit(&mut self, ix: usize, confirmed: bool, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        if let Some(reason) = self.undo_refusal(ix) {
            self.notice = Some(reason.into());
            cx.notify();
            return;
        }
        if !confirmed {
            self.open_change_preview(ix, true, cx);
            return;
        }
        let console = &self.consoles[ix];
        let Some(conn) = console.conn.clone().filter(|c| !c.is_closed()) else {
            self.notice = Some("The console's connection is closed".into());
            cx.notify();
            return;
        };
        let statements: Vec<String> = (console.last_submit.iter())
            .flat_map(|last| last.steps.iter().map(|step| step.sql.clone()))
            .collect();
        let key = (console.source.clone(), console.id);
        let work = async move { conn.write_statements(&statements).await };
        let task = self.spawn_db(cx, work, move |this, out, cx| {
            if let Some(ix) = this.console_index(&key.0, key.1) {
                this.finish_undo(ix, out, cx);
            }
        });
        self.consoles[ix].staged.failed = None;
        self.consoles[ix].staged.failure = None;
        self.consoles[ix].running = true;
        self.consoles[ix].task = Some(task);
        cx.notify();
    }

    pub(super) fn finish_undo(
        &mut self,
        ix: usize,
        out: Option<Result<Applied, WriteError>>,
        cx: &mut Context<Self>,
    ) {
        let console = &mut self.consoles[ix];
        console.running = false;
        console.task = None;
        cx.notify();
        let applied = match out {
            Some(Ok(applied)) => applied,
            Some(Err(error)) => {
                let title = if error.partly_written {
                    "Only some of the changes were undone: refresh to see them."
                } else {
                    "Nothing was undone."
                };
                let mut failure = Failure::new(title.to_owned(), error.clone());
                if error.matched.is_some() {
                    failure.reason = "The rows changed since the submit.".to_owned();
                }
                console.staged.failure = Some(failure);
                return;
            }
            None => {
                self.notice = Some("The submit was not undone".into());
                return;
            }
        };
        let Some(last) = console.last_submit.take() else {
            return;
        };
        let shown = (console.result.clone())
            .filter(|result| result.statement == last.statement && console.pending() == 0);
        let Some(shown) = shown else {
            self.notice = Some("The last submit was undone: run the query again to see it".into());
            return;
        };
        let blank = vec![None; shown.columns.len()];
        let mut rows = shown.rows.clone();
        let same_key = |a: &[Option<String>], b: &[Option<String>]| {
            last.target.key.iter().all(|&k| a.get(k) == b.get(k))
        };
        for (step, (columns, cells)) in last.steps.iter().zip(applied.rows) {
            let returned = last.target.returned(&columns, cells);
            let at = (step.shown.as_ref())
                .and_then(|was| rows.iter().position(|row| same_key(row, was)));
            match (step.restores, step.removes, at) {
                (true, _, _) => {
                    let mut back = last.target.patch(&blank, returned);
                    spell_bools(&mut back, &last.bools);
                    rows.push(back);
                }
                (_, true, Some(at)) => {
                    rows.remove(at);
                }
                (_, false, Some(at)) => {
                    let mut back = last.target.patch(&rows[at], returned);
                    spell_bools(&mut back, &last.bools);
                    rows[at] = back;
                }
                _ => {}
            }
        }
        let mut patched = (*shown).clone();
        patched.rows = rows;
        console.set_shown(patched);
        // The steps staged since the submit hold its rows: none comes back.
        console.staged = Staged::default();
        console.keep_selection_inside();
        console.note = Some("The last submit was undone".into());
    }

    // ---- the row form ----

    /// Opens every column of the cursor's row (or of a new row) as a form.
    pub(super) fn open_row_form(
        &mut self,
        ix: usize,
        new_row: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.staging(ix, cx) {
            return;
        }
        let console = &self.consoles[ix];
        let row = if new_row {
            None
        } else {
            match console.selected {
                Some((row, _)) if !console.staged.deleted.contains(&row) => Some(row),
                _ => {
                    self.notice = Some("Select a row to edit".into());
                    cx.notify();
                    return;
                }
            }
        };
        let (Some(Ok(target)), Some(shown)) = (self.edit_target(ix), self.shown_result(ix)) else {
            return;
        };
        if new_row && let Err(reason) = target.can_add() {
            self.notice = Some(reason.into());
            cx.notify();
            return;
        }
        let target = target.clone();
        let key = (console.source.clone(), console.id);
        let loaded = console.loaded();
        let mut fields = Vec::new();
        let mut subscriptions = Vec::new();
        for (col, column) in shown.columns.iter().enumerate() {
            let meta = target.column_meta(col);
            let value = row.and_then(|row| shown.rows.get(row)?.get(col).cloned().flatten());
            let unset = match row {
                None => true,
                Some(row) if row >= loaded => !console.edits.contains_key(&(row, col)),
                Some(row) => console.staged.defaults.contains(&(row, col)),
            };
            let mode = match (&value, unset) {
                (_, true) => FieldMode::Default,
                (None, false) => FieldMode::Null,
                (Some(_), false) => FieldMode::Value,
            };
            let editor = target.editor(col);
            let long = matches!(editor, Editor::Json)
                || value.as_deref().is_some_and(|v| v.contains('\n'));
            let input = cx.new(|cx| {
                let mut input = if long {
                    let mut input = Input::cell_value(cx);
                    input.set_placeholder("", cx);
                    input
                } else {
                    Input::field(column.name.clone(), "", content(0.35), cx)
                };
                input.set_font_size(12.);
                input.set_text(value.clone().unwrap_or_default(), cx);
                input
            });
            let at = fields.len();
            subscriptions.push(
                cx.subscribe(&input, move |this, input, _: &input::Changed, cx| {
                    let text = input.read(cx).content.to_string();
                    let Some(field) = (this.row_form.as_mut()).and_then(|f| f.fields.get_mut(at))
                    else {
                        return;
                    };
                    if field.written.take().is_some_and(|written| written == text) {
                        return;
                    }
                    // Typing in a field makes it a value again.
                    if field.mode != FieldMode::Value {
                        field.mode = FieldMode::Value;
                        cx.notify();
                    }
                }),
            );
            subscriptions.push(cx.subscribe(&input, |this, _, _: &input::Submitted, cx| {
                this.apply_row_form(cx)
            }));
            fields.push(FormField {
                col,
                name: column.name.clone(),
                type_name: meta.map(|m| m.type_name.clone()).unwrap_or_default(),
                key: target.key.contains(&col),
                required: meta.is_some_and(|m| !m.nullable && !m.has_default()),
                nullable: meta.is_none_or(|m| m.nullable),
                has_default: meta.is_some_and(|m| m.has_default()),
                writable: target.writable(col),
                choices: match editor {
                    Editor::Bool => vec!["true".into(), "false".into()],
                    Editor::Enum(labels) => labels,
                    Editor::Json | Editor::Text => Vec::new(),
                },
                input,
                mode,
                opened: (mode, value.unwrap_or_default()),
                written: None,
            });
        }
        let first = fields.iter().find(|f| f.writable).map(|f| f.input.clone());
        self.row_form = Some(RowForm {
            key,
            row,
            table: format!("{}.{}", target.schema, target.table),
            fields,
            _subscriptions: subscriptions,
        });
        if let Some(input) = first {
            window.focus(&input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Makes field `at` of the form NULL, its default, or one of its values.
    pub(super) fn set_form_field(
        &mut self,
        at: usize,
        mode: FieldMode,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = (self.row_form.as_mut()).and_then(|form| form.fields.get_mut(at)) else {
            return;
        };
        let text = text.unwrap_or_default();
        field.written = Some(text.clone());
        field.mode = mode;
        let input = field.input.clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
        cx.notify();
    }

    /// Stages what the form holds: the row's changed cells, or a new row.
    pub(super) fn apply_row_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.row_form.take() else {
            return;
        };
        self.focus_grid = true;
        cx.notify();
        let Some(ix) = self.console_index(&form.key.0, form.key.1) else {
            return;
        };
        // A field left as the form opened it stages nothing, for a new row
        // too: it is on its default there.
        let held: Vec<(usize, FieldMode, String)> = (form.fields.iter())
            .filter(|field| field.writable)
            .map(|field| {
                let text = field.input.read(cx).content.to_string();
                (field, text)
            })
            .filter(|(field, text)| {
                let same_text = field.mode != FieldMode::Value || *text == field.opened.1;
                !(field.mode == field.opened.0 && same_text)
            })
            .map(|(field, text)| (field.col, field.mode, text))
            .collect();
        let value = |this: &Self, col: usize, mode: FieldMode, text: String| match mode {
            FieldMode::Value => this.typed_value(ix, col, text),
            FieldMode::Null | FieldMode::Default => None,
        };
        let Some(row) = form.row else {
            let values = (held.into_iter())
                .filter(|(_, mode, _)| *mode != FieldMode::Default)
                .map(|(col, mode, text)| (col, value(self, col, mode, text)))
                .collect();
            self.add_row(ix, values, cx);
            return;
        };
        if self.stageable(ix).is_err() {
            return;
        }
        self.consoles[ix].snapshot();
        let loaded = self.consoles[ix].loaded();
        for (col, mode, text) in held {
            let cell = (row, col);
            if mode != FieldMode::Default {
                // The loaded value again is no edit; `set_cell` sees to it.
                let new = value(self, col, mode, text);
                self.set_cell(ix, row, col, new);
                continue;
            }
            let console = &mut self.consoles[ix];
            if row >= loaded {
                console.edits.remove(&cell);
            } else if !console.staged.defaults.contains(&cell) {
                console.edits.insert(cell, None);
                console.staged.defaults.insert(cell);
            }
        }
    }

    pub(super) fn close_edit_dialogs(&mut self) -> bool {
        let open = self.row_form.is_some() || self.change_preview.is_some();
        self.row_form = None;
        self.change_preview = None;
        self.focus_grid |= open;
        open
    }

    // ---- drawing ----

    /// What a cell left to the server says: a generated column has no
    /// default, the server computes it.
    pub(super) fn unset_label(&self, ix: usize, col: usize) -> &'static str {
        let generated = (self.table_target(ix))
            .and_then(|target| target.column_meta(col))
            .is_some_and(|column| column.generated);
        if generated {
            "generated"
        } else if self.kind_of(&self.consoles[ix].source) == DbKind::MongoDb {
            "no field"
        } else {
            "default"
        }
    }

    /// The colour a row is tinted with: new, to be deleted, or the one the
    /// last submit failed on.
    pub(super) fn row_tint(&self, ix: usize, row: usize) -> Option<gpui::Hsla> {
        let console = self.consoles.get(ix)?;
        if console.staged.failed == Some(row) {
            Some(rgb(GONE_ROW).opacity(0.28).into())
        } else if console.staged.deleted.contains(&row) {
            Some(rgb(GONE_ROW).opacity(0.14).into())
        } else if console.staged.added > 0 && row >= console.loaded() {
            Some(rgb(NEW_ROW).opacity(0.12).into())
        } else {
            None
        }
    }

    /// The strip above an editable grid: rows, what is staged, and submit.
    pub(super) fn edit_strip(&mut self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let console = self.consoles.get(ix)?;
        let pending = console.pending();
        let running = console.running;
        let has_table = self.edit_target(ix).is_some_and(|target| target.is_ok());
        let can_undo = console.last_submit.is_some();
        if !has_table && pending == 0 && !can_undo {
            return None;
        }
        let stage = self.stageable(ix);
        let target = self.edit_target(ix).and_then(Result::ok);
        let add = stage.and_then(|()| target.map_or(Ok(()), |t| t.can_add()));
        let clone = stage.and_then(|()| target.map_or(Ok(()), |t| t.can_clone()));
        let has_rows = !self.selected_rows(ix).is_empty();
        let on_rows = stage.and(if has_rows {
            Ok(())
        } else {
            Err("Select a row first")
        });
        let label = |what: &str, state: Result<(), &'static str>| match state {
            Ok(()) => what.to_owned(),
            Err(reason) => format!("{what}: {reason}"),
        };
        let undo_refusal = self.undo_refusal(ix);
        let summary = console.pending_summary();
        let strip = div()
            .h(px(30.))
            .flex_shrink_0()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(2.))
            .border_b_1()
            .border_color(content(0.07))
            .text_size(px(12.))
            .text_color(content(0.7))
            .child(
                strip_button(
                    "database-row-add",
                    label("Add row (⌘N)", add),
                    "plus",
                    add.is_ok(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.add_row(ix, Vec::new(), cx);
                })),
            )
            .child(
                strip_button(
                    "database-row-clone",
                    label("Clone row (⌘D)", clone.and(on_rows)),
                    "copy",
                    clone.and(on_rows).is_ok(),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.clone_rows(ix, cx))),
            )
            .child(
                strip_button(
                    "database-row-delete",
                    label("Delete row (⌘⌫)", on_rows),
                    "minus",
                    on_rows.is_ok(),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete_rows(ix, cx))),
            )
            .child(
                strip_button(
                    "database-row-form",
                    label("Edit row in a form (⌘E)", on_rows),
                    "pencil",
                    on_rows.is_ok(),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.open_row_form(ix, false, window, cx)
                    }),
                ),
            )
            .child(div().w(px(8.)))
            .when(pending > 0, |d| {
                d.child(div().mr(px(6.)).child(summary))
                    .child(
                        strip_button(
                            "database-edits-preview",
                            "Preview changes (⇧⌘P)",
                            "eye",
                            !running,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.commit_cell_edit(cx);
                            this.open_change_preview(ix, false, cx)
                        })),
                    )
                    .child(
                        modal::disabled(
                            crate::project_settings::button("database-edits-revert", "Revert")
                                .debug_selector(|| "database-edits-revert".into())
                                .h(px(22.)),
                            running,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.revert_edits(cx))),
                    )
                    .child(div().w(px(4.)))
                    .child(
                        modal::disabled(
                            modal::primary_button("database-edits-submit", "Submit")
                                .debug_selector(|| "database-edits-submit".into())
                                .h(px(22.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .text_size(px(12.)),
                            running,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.submit_edits(cx))),
                    )
            })
            .child(div().flex_1())
            .when(can_undo, |d| {
                d.child(
                    strip_button(
                        "database-undo-submit",
                        match undo_refusal {
                            Some(reason) => format!("Undo last submit: {reason}"),
                            None => "Undo last submit".to_owned(),
                        },
                        "undo",
                        undo_refusal.is_none(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.undo_submit(ix, false, cx))),
                )
            });
        Some(strip.into_any_element())
    }

    /// Why nothing was written, in full, between the strip and the grid.
    pub(super) fn failure_panel(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let failure = self.consoles.get(ix)?.staged.failure.clone()?;
        let text = failure.text();
        let line = |t: String| div().text_color(content(0.7)).child(t);
        Some(
            div()
                .id("database-failure")
                .debug_selector(|| "database-failure".into())
                .role(Role::Alert)
                .flex_shrink_0()
                .max_h(px(160.))
                .overflow_y_scroll()
                .px(px(10.))
                .py(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .border_b_1()
                .border_color(content(0.07))
                .bg(rgb(GONE_ROW).opacity(0.12))
                .text_size(px(12.5))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_color(rgb(0xf87171))
                                .font_weight(FontWeight::MEDIUM)
                                .child(failure.title),
                        )
                        .child(div().text_color(content(0.9)).child(failure.reason))
                        .children(failure.detail.map(|t| line(format!("Detail: {t}"))))
                        .children(failure.hint.map(|t| line(format!("Hint: {t}")))),
                )
                .child(
                    strip_button("database-failure-copy", "Copy error", "copy", true).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
                        },
                    ),
                )
                .child(
                    strip_button("database-failure-close", "Close", "x", true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(console) = this.consoles.get_mut(ix) {
                                console.staged.failure = None;
                            }
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn change_preview_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let preview = self.change_preview.as_ref()?;
        let text: Vec<String> = (preview.lines.iter())
            .map(|(_, sql)| format!("{sql};"))
            .collect();
        let text = text.join("\n");
        let (copy, send) = (text.clone(), text);
        let key = preview.key.clone();
        let count = preview.lines.len();
        let title = if preview.undo {
            "Undo last submit"
        } else {
            "Preview changes"
        };
        let go = if preview.undo { "Undo" } else { "Submit" };
        let card = modal::card().w(px(780.)).child(
            modal::card_body()
                .gap(px(10.))
                .child(modal::title(title))
                .child(modal::body(if self.kind_of(&key.0) == DbKind::MongoDb {
                    format!(
                        "{count} call{}. Each must change exactly one document, or nothing is {}: \
                         they run in one transaction, or on a server without transactions are \
                         taken back when a later one fails.",
                        if count == 1 { "" } else { "s" },
                        if preview.undo { "undone" } else { "saved" }
                    )
                } else {
                    format!(
                        "{count} statement{} in one transaction. Each must change exactly one \
                         row, or nothing is {}.",
                        if count == 1 { "" } else { "s" },
                        if preview.undo { "undone" } else { "saved" }
                    )
                }))
                .children(preview.warnings.iter().map(|warning| {
                    div()
                        .rounded(px(6.))
                        .bg(rgb(0xfb923c).opacity(0.16))
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .text_color(content(0.9))
                        .child(warning.clone())
                }))
                .child(
                    div()
                        .id("database-changes-sql")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .bg(content(0.05))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .font_family(crate::fonts::mono())
                        .text_size(px(12.))
                        .children(preview.lines.iter().map(|(label, sql)| {
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .w(px(46.))
                                        .flex_shrink_0()
                                        .text_color(content(0.4))
                                        .child(*label),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_color(content(0.9))
                                        .child(SharedString::from(sql.clone())),
                                )
                        })),
                )
                .when_some(preview.expect.clone(), |d, expect| {
                    d.child(modal::body(format!(
                        "This is a production data source. Type {expect} to go ahead."
                    )))
                    .child(
                        div()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(content(0.12))
                            .bg(content(0.04))
                            .px_2()
                            .py(px(6.))
                            .child(self.confirm_input.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            crate::project_settings::button("database-changes-copy", "Copy")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                })),
                        )
                        .child(
                            crate::project_settings::button(
                                "database-changes-console",
                                "Send to console",
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(ix) = this.console_index(&key.0, key.1) {
                                        this.append_to_console(ix, &send, cx);
                                    }
                                    this.close_edit_dialogs();
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            crate::project_settings::button("database-changes-cancel", "Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_edit_dialogs();
                                    cx.notify();
                                })),
                        )
                        .child(
                            modal::primary_button("database-changes-go", go)
                                .debug_selector(|| "database-changes-go".into())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.confirm_change_preview(cx)),
                                ),
                        ),
                ),
        );
        Some(
            modal::overlay("database-changes", card, {
                let weak = cx.weak_entity();
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.close_edit_dialogs();
                        cx.notify();
                    });
                }
            })
            .into_any_element(),
        )
    }

    pub(super) fn row_form_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.row_form.as_ref()?;
        let title = match form.row {
            Some(row) => format!("Edit row {} · {}", row + 1, form.table),
            None => format!("New row · {}", form.table),
        };
        let badge = |text: &'static str| {
            div()
                .px(px(4.))
                .rounded(px(3.))
                .bg(content(0.08))
                .text_size(px(9.5))
                .text_color(content(0.55))
                .child(text)
        };
        let lines = form.fields.iter().enumerate().map(|(at, field)| {
            let mode = field.mode;
            let mut chips = div().flex().flex_wrap().gap(px(4.));
            if field.writable {
                for choice in &field.choices {
                    let text = choice.clone();
                    chips = chips.child(
                        chip(
                            (
                                "database-form-choice",
                                at * 64 + chips_len(&field.choices, choice),
                            ),
                            choice.clone(),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_form_field(at, FieldMode::Value, Some(text.clone()), cx)
                        })),
                    );
                }
                if field.nullable {
                    chips = chips.child(
                        chip(("database-form-null", at), "NULL", mode == FieldMode::Null).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.set_form_field(at, FieldMode::Null, None, cx)
                            }),
                        ),
                    );
                }
                if field.has_default {
                    chips = chips.child(
                        chip(
                            ("database-form-default", at),
                            "default",
                            mode == FieldMode::Default,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_form_field(at, FieldMode::Default, None, cx)
                        })),
                    );
                }
            }
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .py(px(5.))
                .border_b_1()
                .border_color(content(0.05))
                .child(
                    div()
                        .w(px(190.))
                        .flex_shrink_0()
                        .pt(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(content(0.85))
                                .child(field.name.clone()),
                        )
                        .when(field.key, |d| d.child(badge("PK")))
                        .when(field.required, |d| d.child(badge("required"))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.12))
                                .bg(content(if field.writable { 0.04 } else { 0.01 }))
                                .px_2()
                                .py(px(4.))
                                .when(!field.writable, |d| d.opacity(0.5))
                                .child(if field.writable {
                                    field.input.clone().into_any_element()
                                } else {
                                    div()
                                        .text_size(px(12.))
                                        .child(field.input.read(cx).content.to_string())
                                        .into_any_element()
                                }),
                        )
                        .child(chips),
                )
                .child(
                    div()
                        .w(px(130.))
                        .flex_shrink_0()
                        .pt(px(6.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(content(0.4))
                        .child(if field.writable {
                            field.type_name.clone()
                        } else {
                            "not written".to_owned()
                        }),
                )
        });
        let card = modal::card().w(px(720.)).child(
            modal::card_body()
                .gap(px(10.))
                .child(modal::title(title))
                .child(
                    div()
                        .id("database-form-fields")
                        .max_h(px(460.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(lines),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            crate::project_settings::button("database-form-cancel", "Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_edit_dialogs();
                                    cx.notify();
                                })),
                        )
                        .child(
                            modal::primary_button("database-form-apply", "Apply")
                                .on_click(cx.listener(|this, _, _, cx| this.apply_row_form(cx))),
                        ),
                ),
        );
        Some(
            modal::overlay("database-row-form", card, {
                let weak = cx.weak_entity();
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.close_edit_dialogs();
                        cx.notify();
                    });
                }
            })
            .into_any_element(),
        )
    }
}

/// A choice's place in its list, for its element id.
fn chips_len(choices: &[String], choice: &str) -> usize {
    choices.iter().position(|c| c == choice).unwrap_or(0) % 64
}
