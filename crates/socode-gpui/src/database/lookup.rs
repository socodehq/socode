//! "Go to row in table…": from a cell to the rows of any table whose key
//! holds the cell's value. The table is picked from a list; so is the column,
//! when the table's primary key is not exactly one.

use super::*;
use crate::pr_metadata::{BuildItems, SearchMenu};
use socode_core::db::{ColumnInfo, edit::row_sql};
use std::rc::Rc;

/// More rows than this are not drawn: typing finds the others.
const SHOWN: usize = 200;

/// What the open list offers.
enum Choices {
    /// (schema, table)
    Tables(Rc<Vec<(String, String)>>),
    Columns {
        schema: String,
        table: String,
        columns: Rc<Vec<ColumnInfo>>,
    },
}

/// The list of tables, then maybe of columns, opened from a cell.
pub(super) struct RowLookup {
    key: (String, u32),
    anchor: gpui::Point<gpui::Pixels>,
    /// The cell's value when the list was opened.
    value: String,
    choices: Choices,
    pub(super) menu: Entity<SearchMenu>,
    _events: Subscription,
}

/// The rows for the tables `query` finds, the closest names first. A row's
/// id is the table's place in `tables`.
pub(super) fn table_rows(tables: &[(String, String)], query: &str) -> Vec<MenuItem> {
    if tables.is_empty() {
        return vec![MenuItem::Note("The tables are not loaded yet".into())];
    }
    let query = query.to_lowercase();
    let mut found: Vec<(u8, usize)> = (tables.iter().enumerate())
        .filter_map(|(at, (schema, table))| {
            let table = table.to_lowercase();
            let rank = if table == query {
                0
            } else if table.starts_with(&query) {
                1
            } else if table.contains(&query) {
                2
            } else if format!("{}.{table}", schema.to_lowercase()).contains(&query) {
                3
            } else {
                return None;
            };
            Some((rank, at))
        })
        .collect();
    found.sort();
    let rows = (found.iter())
        .map(|&(_, at)| {
            let (schema, table) = &tables[at];
            MenuAction::new(format!("table:{at}"), table.clone()).value(schema.clone())
        })
        .collect();
    capped(rows, "No matching tables")
}

/// The rows for the columns `query` finds, the primary key's first. A row's
/// id is the column's place in `columns`.
pub(super) fn column_rows(columns: &[ColumnInfo], query: &str) -> Vec<MenuItem> {
    let query = query.to_lowercase();
    let mut found: Vec<(usize, &ColumnInfo)> = (columns.iter().enumerate())
        .filter(|(_, column)| column.name.to_lowercase().contains(&query))
        .collect();
    found.sort_by_key(|(_, column)| !column.primary_key);
    let rows = (found.into_iter())
        .map(|(at, column)| {
            MenuAction::new(format!("column:{at}"), column.name.clone())
                .value(column.type_name.clone())
        })
        .collect();
    capped(rows, "No matching columns")
}

fn capped(rows: Vec<MenuAction>, none: &'static str) -> Vec<MenuItem> {
    let more = rows.len().saturating_sub(SHOWN);
    let mut items: Vec<MenuItem> = rows.into_iter().take(SHOWN).map(Into::into).collect();
    if items.is_empty() {
        items.push(MenuItem::Note(none.into()));
    } else if more > 0 {
        let note = format!("{more} more: type to narrow the list");
        items.push(MenuItem::Note(note.into()));
    }
    items
}

impl DatabaseView {
    /// Opens the list of tables for the value of `(row, col)`.
    pub(super) fn open_row_lookup(
        &mut self,
        (ix, row, col): (usize, usize, usize),
        anchor: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(value) = self.cell_value(ix, row, col) else {
            return;
        };
        let console = &self.consoles[ix];
        let key = (console.source.clone(), console.id);
        // Loaded when the source connected; asked for again if that failed.
        if let Some(conn) = console.conn.clone().filter(|c| !c.is_closed()) {
            self.load_catalog(&key.0, conn, cx);
        }
        let choices = Choices::Tables(self.known_tables(&key.0));
        self.show_lookup(key, anchor, value, choices, window, cx);
    }

    fn known_tables(&mut self, source: &str) -> Rc<Vec<(String, String)>> {
        let catalog = self.catalog_for(source);
        let tables = catalog.read().map_or_else(
            |_| Vec::new(),
            |catalog| {
                (catalog.schemas.iter())
                    .flat_map(|(schema, tables)| {
                        tables.keys().map(|table| (schema.clone(), table.clone()))
                    })
                    .collect()
            },
        );
        Rc::new(tables)
    }

    fn show_lookup(
        &mut self,
        key: (String, u32),
        anchor: gpui::Point<gpui::Pixels>,
        value: String,
        choices: Choices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (label, placeholder) = match &choices {
            Choices::Tables(_) => ("Go to row in table", "Search tables…".to_owned()),
            Choices::Columns { table, .. } => (
                "Column that holds the value",
                format!("Column of {table} to match…"),
            ),
        };
        let build = choices.build();
        let menu = cx.new(|cx| {
            let mut menu = SearchMenu::new(label, &placeholder, 340., build, window, cx);
            menu.set_value_max_width(150., cx);
            menu
        });
        let events = cx.subscribe_in(&menu, window, |this, _, event: &MenuEvent, window, cx| {
            match event {
                MenuEvent::Picked(id, _) => this.pick_in_lookup(id, window, cx),
                MenuEvent::Dismissed => {
                    this.row_lookup = None;
                    this.focus_grid = true;
                }
            }
            cx.notify();
        });
        // The list's field has the focus, not the grid.
        self.focus_grid = false;
        self.row_lookup = Some(RowLookup {
            key,
            anchor,
            value,
            choices,
            menu,
            _events: events,
        });
        cx.notify();
    }

    /// The tables of `source` were read: an open list shows them.
    pub(super) fn catalog_loaded(&mut self, source: &str, cx: &mut Context<Self>) {
        let waiting = (self.row_lookup.as_ref())
            .is_some_and(|l| l.key.0 == source && matches!(l.choices, Choices::Tables(_)));
        if !waiting {
            return;
        }
        let choices = Choices::Tables(self.known_tables(source));
        if let Some(lookup) = &mut self.row_lookup {
            let build = choices.build();
            lookup.choices = choices;
            lookup.menu.update(cx, |menu, cx| menu.set_build(build, cx));
        }
    }

    /// A row of the open list: a table leads to its row, or to the list of
    /// its columns; a column leads to the rows.
    pub(super) fn pick_in_lookup(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lookup) = self.row_lookup.take() else {
            return;
        };
        self.focus_grid = true;
        let at = |prefix: &str| id.strip_prefix(prefix)?.parse::<usize>().ok();
        let Some(ix) = self.console_index(&lookup.key.0, lookup.key.1) else {
            return;
        };
        match &lookup.choices {
            Choices::Tables(tables) => {
                if let Some((schema, table)) = at("table:").and_then(|at| tables.get(at)) {
                    let (schema, table) = (schema.clone(), table.clone());
                    self.match_key(ix, lookup, schema, table, window, cx);
                }
            }
            Choices::Columns {
                schema,
                table,
                columns,
            } => {
                if let Some(column) = at("column:").and_then(|at| columns.get(at)) {
                    let sql = row_sql(
                        self.kind_of(&lookup.key.0),
                        schema,
                        table,
                        &column.name,
                        &lookup.value,
                    );
                    self.open_rows(ix, sql, "The row could not be read", cx);
                }
            }
        }
    }

    /// Reads the table's columns, then opens the row its primary key finds;
    /// asks for the column when the key is not one column.
    fn match_key(
        &mut self,
        ix: usize,
        lookup: RowLookup,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.idle_connection(ix, cx) else {
            return;
        };
        let RowLookup {
            key, anchor, value, ..
        } = lookup;
        let read = {
            let (schema, table) = (schema.clone(), table.clone());
            runtime().spawn(async move { conn.columns(&schema, &table).await })
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let out = read.await.ok();
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.console_index(&key.0, key.1) else {
                    return;
                };
                this.consoles[ix].running = false;
                cx.notify();
                let columns = match out {
                    Some(Ok(columns)) if !columns.is_empty() => columns,
                    Some(Err(error)) => {
                        this.notice = Some(error.message);
                        return;
                    }
                    _ => {
                        this.notice = Some(format!("The columns of {table} could not be read"));
                        return;
                    }
                };
                let mut primary = columns.iter().filter(|c| c.primary_key);
                if let (Some(column), None) = (primary.next(), primary.next()) {
                    let sql = row_sql(this.kind_of(&key.0), &schema, &table, &column.name, &value);
                    this.open_rows(ix, sql, "The row could not be read", cx);
                } else if this.active_index() == Some(ix) {
                    let choices = Choices::Columns {
                        schema,
                        table,
                        columns: Rc::new(columns),
                    };
                    this.show_lookup(key, anchor, value, choices, window, cx);
                }
            });
        });
        self.consoles[ix].running = true;
        self.consoles[ix].task = Some(task);
        cx.notify();
    }

    pub(super) fn row_lookup_popover(&self, cx: &gpui::App) -> Option<AnyElement> {
        let lookup = self.row_lookup.as_ref()?;
        let anchor = Anchor::Point(lookup.anchor);
        Some(lookup.menu.read(cx).popover(anchor, cx).into_any_element())
    }
}

impl Choices {
    fn build(&self) -> BuildItems {
        match self {
            Self::Tables(tables) => {
                let tables = tables.clone();
                Rc::new(move |query| table_rows(&tables, query))
            }
            Self::Columns { columns, .. } => {
                let columns = columns.clone();
                Rc::new(move |query| column_rows(&columns, query))
            }
        }
    }
}
