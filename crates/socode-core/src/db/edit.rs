//! Editing a result in place: the table (or MongoDB collection) its rows
//! come from, and the statements that write changed cells back. The view
//! works with these statements as text, so what it previews is what runs;
//! [`Dialect`] says in which language they are written.

use super::conn::{DbError, PgConnection, QueryResult};
use super::export::ColumnKind;
use super::introspect::literal;
use super::mongo::edit::Documents;
use super::source::DbKind;
use super::sqlite;
use std::sync::Arc;
use tokio_postgres::types::Type;

const UNREAD: &str = "The result's table could not be read";

/// How the statements of a target are written.
#[derive(Debug, Clone, Default)]
pub enum Dialect {
    #[default]
    Postgres,
    Sqlite,
    /// Shell calls. The documents the result was made of give each cell its
    /// BSON type back.
    Mongo(Arc<Documents>),
}

impl PartialEq for Dialect {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Mongo(a), Self::Mongo(b)) => Arc::ptr_eq(a, b),
            (Self::Postgres, Self::Postgres) | (Self::Sqlite, Self::Sqlite) => true,
            _ => false,
        }
    }
}

impl Eq for Dialect {}

/// The table a result's rows can be written back to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditTarget {
    pub schema: String,
    pub table: String,
    /// For each result column, the table column it shows.
    pub columns: Vec<Option<String>>,
    /// The result columns that hold the primary key.
    pub key: Vec<usize>,
    /// What the catalog says of the table's columns and foreign keys; empty
    /// when it could not be read.
    pub meta: TableMeta,
    pub dialect: Dialect,
    /// The result columns whose text does not say what is stored (a long
    /// blob, say): they are neither written nor compared.
    pub locked: Vec<usize>,
}

/// A table as the catalog describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableShape {
    pub oid: u32,
    pub schema: String,
    pub table: String,
    /// Column number and name.
    pub columns: Vec<(i16, String)>,
    /// Column numbers of the primary key.
    pub key: Vec<i16>,
}

/// One row's changes: its index in the result, its loaded values, and the
/// new value of each changed result column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowEdit {
    pub row: usize,
    pub original: Vec<Option<String>>,
    pub changes: Vec<(usize, Option<String>)>,
}

/// What a successful write returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// Each edited row's index and its values after the write.
    pub rows: Vec<(usize, Vec<Option<String>>)>,
    /// The edits went into the user's own open transaction.
    pub in_transaction: bool,
}

/// What a cell's editor offers for a column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Editor {
    /// `true`, `false` and, when nullable, NULL.
    Bool,
    /// An enum type's labels.
    Enum(Vec<String>),
    /// Text over several lines.
    Json,
    Text,
}

/// A table column as the catalog describes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ColumnMeta {
    pub name: String,
    pub type_name: String,
    /// The type's own name after domains and arrays (`int4`, `jsonb`).
    pub base_type: String,
    pub array: bool,
    pub nullable: bool,
    pub default: Option<String>,
    /// `GENERATED ALWAYS AS (...) STORED`: never written.
    pub generated: bool,
    /// `Some(true)` for `GENERATED ALWAYS AS IDENTITY`, `Some(false)` for
    /// `BY DEFAULT`.
    pub identity: Option<bool>,
    /// An enum type's labels, in order.
    pub labels: Vec<String>,
}

impl ColumnMeta {
    pub fn editor(&self) -> Editor {
        if self.array {
            Editor::Text
        } else if self.base_type == "bool" {
            Editor::Bool
        } else if !self.labels.is_empty() {
            Editor::Enum(self.labels.clone())
        } else if matches!(self.base_type.as_str(), "json" | "jsonb") {
            Editor::Json
        } else {
            Editor::Text
        }
    }

    /// A column where an empty value is the empty string, not NULL.
    pub fn is_text(&self) -> bool {
        !self.array
            && matches!(
                self.base_type.as_str(),
                "text" | "varchar" | "bpchar" | "citext" | "name"
            )
    }

    /// What the column's values are in JSON.
    pub fn kind(&self) -> ColumnKind {
        if self.array {
            return ColumnKind::Text;
        }
        match self.base_type.as_str() {
            "" => ColumnKind::Unknown,
            "bool" => ColumnKind::Bool,
            "json" | "jsonb" => ColumnKind::Json,
            "int2" | "int4" | "int8" | "float4" | "float8" | "numeric" | "oid" => {
                ColumnKind::Number
            }
            _ => ColumnKind::Text,
        }
    }

    /// The server fills the column when a row leaves it out.
    pub fn has_default(&self) -> bool {
        self.default.is_some() || self.identity.is_some()
    }
}

/// A foreign key the table holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    pub schema: String,
    pub table: String,
    pub ref_columns: Vec<String>,
}

/// A foreign key in another table through which the database carries a
/// delete or a key edit on to that table's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spread {
    pub schema: String,
    pub table: String,
    /// The columns of this table the key refers to.
    pub columns: Vec<String>,
    /// `cascade`, `set null` or `set default`.
    pub on_delete: Option<&'static str>,
    pub on_update: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableMeta {
    pub columns: Vec<ColumnMeta>,
    pub foreign_keys: Vec<ForeignKey>,
    pub spreads: Vec<Spread>,
}

/// What statements that ran gave back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Applied {
    /// Per statement, in order: the returned row and its column names.
    pub rows: Vec<(Vec<String>, Vec<Option<String>>)>,
    /// They ran inside the user's own open transaction, which is still open.
    pub in_transaction: bool,
    /// SQLite: the values of `rows` as literals that write them back exactly,
    /// which the shown text does not always do.
    pub literals: Vec<Vec<String>>,
}

/// Why nothing was written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WriteError {
    /// The statement that failed.
    pub at: Option<usize>,
    /// It ran, but on this many rows (none, or 2 for more than one).
    pub matched: Option<usize>,
    pub message: String,
    /// What the server adds to the message, such as the key another table
    /// still refers to.
    pub detail: Option<String>,
    pub hint: Option<String>,
    /// Some of the changes before the failure are still written: a MongoDB
    /// server without transactions refused to take them back.
    pub partly_written: bool,
}

impl WriteError {
    /// What the failure leaves in the database, as a sentence.
    pub fn outcome(&self) -> &'static str {
        if self.partly_written {
            "Some of the other changes were saved and could not be taken back: refresh to see them."
        } else {
            "Nothing was saved."
        }
    }

    /// The failure in one line, for the row `what` names ("Row 3 (id = 7)").
    pub fn text(&self, what: &str) -> String {
        let failure = match self.matched {
            Some(0) => format!(
                "{what} matched no row: it may have changed since it was loaded, \
                 or may not be the one the result shows"
            ),
            Some(_) => format!("{what} matched more than one row"),
            None => format!("{what}: {}", self.message),
        };
        format!("{failure}. {}", self.outcome())
    }

    /// Why the statement failed, in words.
    pub fn reason(&self) -> String {
        match self.matched {
            Some(0) => "It matched no row: it may have changed since it was loaded, \
                        or may not be the one the result shows."
                .to_owned(),
            Some(_) => "It matched more than one row.".to_owned(),
            None => self.message.clone(),
        }
    }
}

fn action(code: Option<&str>) -> Option<&'static str> {
    match code {
        Some("c") => Some("cascade"),
        Some("n") => Some("set null"),
        Some("d") => Some("set default"),
        _ => None,
    }
}

/// Splits what `string_agg(..., chr(31))` joined.
fn names(joined: Option<&String>) -> Vec<String> {
    joined
        .filter(|text| !text.is_empty())
        .map(|text| text.split('\u{1f}').map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Each result column's origin is its (table oid, column number), 0 when it
/// is not a table column. The table of the first column that has one.
pub fn first_table(origins: &[(u32, i16)]) -> Option<u32> {
    origins
        .iter()
        .find(|(table, column)| *table != 0 && *column > 0)
        .map(|(table, _)| *table)
}

/// Where a result with these origins writes to, given the catalog of its
/// [`first_table`], or why it cannot be edited.
pub fn edit_target(origins: &[(u32, i16)], shape: &TableShape) -> Result<EditTarget, &'static str> {
    if origins
        .iter()
        .any(|(table, column)| *table != 0 && *column > 0 && *table != shape.oid)
    {
        return Err("Columns come from more than one table");
    }
    let from_table = |(table, column): &&(u32, i16)| *table != 0 && *column > 0;
    let mut seen: Vec<_> = origins.iter().filter(from_table).collect();
    seen.sort();
    if seen.windows(2).any(|w| w[0] == w[1]) {
        return Err("A table column appears more than once");
    }
    if shape.key.is_empty() {
        return Err("The table has no primary key");
    }
    let key = shape
        .key
        .iter()
        .map(|k| origins.iter().position(|o| *o == (shape.oid, *k)))
        .collect::<Option<Vec<_>>>()
        .ok_or("No primary key in the result")?;
    let columns = origins
        .iter()
        .map(|(table, column)| {
            shape
                .columns
                .iter()
                .find(|(n, _)| *table == shape.oid && n == column)
                .map(|(_, name)| name.clone())
        })
        .collect();
    Ok(EditTarget {
        schema: shape.schema.clone(),
        table: shape.table.clone(),
        columns,
        key,
        ..EditTarget::default()
    })
}

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A cell as an untyped literal, or NULL.
pub fn value(cell: Option<&str>) -> String {
    cell.map_or_else(|| "NULL".to_owned(), literal)
}

fn select_from(schema: &str, table: &str, filter: &str) -> String {
    format!(
        "SELECT * FROM {}.{} WHERE {filter}",
        quote_ident(schema),
        quote_ident(table)
    )
}

/// The statement that reads the rows of a table whose `column` holds `cell`,
/// for a server of `kind`.
pub fn row_sql(kind: DbKind, schema: &str, table: &str, column: &str, cell: &str) -> String {
    let filter = match kind {
        DbKind::MongoDb => return super::mongo::edit::find_by(schema, table, column, cell),
        DbKind::Sqlite => {
            // The column's type is not known here: `5` may be stored as a
            // number or as text.
            let text = sqlite::literal(Some(cell), "TEXT");
            let bare = sqlite::literal(Some(cell), "");
            if text == bare {
                format!("{} = {text}", quote_ident(column))
            } else {
                format!("{} IN ({bare}, {text})", quote_ident(column))
            }
        }
        DbKind::Postgres | DbKind::Redis => {
            format!("{} = {}", quote_ident(column), value(Some(cell)))
        }
    };
    select_from(schema, table, &filter)
}

impl EditTarget {
    fn column(&self, ix: usize) -> String {
        quote_ident(self.columns[ix].as_deref().unwrap_or_default())
    }

    /// `cell` as a literal for the table column `name`.
    fn literal(&self, name: &str, cell: Option<&str>) -> String {
        match self.dialect {
            Dialect::Sqlite => {
                let column = self.meta.columns.iter().find(|c| c.name == name);
                sqlite::literal(cell, column.map_or("TEXT", |c| &c.type_name))
            }
            _ => value(cell),
        }
    }

    /// `cell` as a literal for result column `ix`.
    fn value(&self, ix: usize, cell: Option<&str>) -> String {
        self.literal(self.columns[ix].as_deref().unwrap_or_default(), cell)
    }

    /// `"id" = 7`, or for a SQLite key that may hold NULL, `"id" IS NULL`.
    fn key_is(&self, ix: usize, cell: Option<&str>) -> String {
        if cell.is_none() && self.dialect == Dialect::Sqlite {
            return format!("{} IS NULL", self.column(ix));
        }
        format!("{} = {}", self.column(ix), self.value(ix, cell))
    }

    /// The UPDATE that writes `edit` and returns the row's table columns.
    /// It matches only while each changed column still holds its loaded
    /// value, which also catches a key from another row of a self-join.
    pub fn update_sql(&self, edit: &RowEdit) -> String {
        self.update_sql_with(edit, &[])
    }

    /// [`Self::update_sql`], with the changed columns in `defaults` set to
    /// `DEFAULT` instead of their value.
    pub fn update_sql_with(&self, edit: &RowEdit, defaults: &[usize]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.update(self, edit, defaults);
        }
        let set: Vec<String> = edit
            .changes
            .iter()
            .map(|(ix, cell)| {
                let new = if !defaults.contains(ix) {
                    self.value(*ix, cell.as_deref())
                } else if self.dialect == Dialect::Sqlite {
                    // SQLite's UPDATE has no DEFAULT: write what it stands for.
                    let default = self.column_meta(*ix).and_then(|c| c.default.as_deref());
                    default.map_or_else(|| "NULL".to_owned(), |d| format!("({d})"))
                } else {
                    "DEFAULT".to_owned()
                };
                format!("{} = {new}", self.column(*ix))
            })
            .collect();
        let key = (self.key.iter()).map(|&ix| self.key_is(ix, edit.original[ix].as_deref()));
        let unchanged = (edit.changes.iter()).map(|(ix, _)| self.holds(*ix, &edit.original));
        let filter: Vec<String> = key.chain(unchanged).collect();
        format!(
            "UPDATE {} SET {} WHERE {} RETURNING {}",
            self.name(),
            set.join(", "),
            filter.join(" AND "),
            self.returning()
        )
    }

    /// The condition that column `ix` still holds what `row` loaded for it.
    fn holds(&self, ix: usize, row: &[Option<String>]) -> String {
        let column = self.column(ix);
        if self.dialect == Dialect::Sqlite {
            return self.key_is(ix, row.get(ix).and_then(|cell| cell.as_deref()));
        }
        // The loaded value is what the type's output function wrote, as
        // format() does; a cast to text differs for some types (it drops
        // char(n)'s padding and adds inet's /32). A boolean is loaded as
        // the cast writes it.
        match row.get(ix).and_then(|cell| cell.as_deref()) {
            Some(loaded) => format!(
                "{} IN (format('%s', {column}), {column}::text)",
                value(Some(loaded))
            ),
            None => format!("{column} IS NOT DISTINCT FROM NULL"),
        }
    }

    /// `"schema"."table"`.
    pub fn name(&self) -> String {
        if let Dialect::Mongo(_) = self.dialect {
            return format!("{}.{}", self.schema, self.table);
        }
        format!("{}.{}", quote_ident(&self.schema), quote_ident(&self.table))
    }

    /// The result's table columns, as a write gives the row back.
    fn returning(&self) -> String {
        let columns: Vec<String> = (self.columns.iter().flatten())
            .map(|c| quote_ident(c))
            .collect();
        columns.join(", ")
    }

    /// `key = value AND ...` for the primary key as `row` holds it.
    fn key_filter(&self, row: &[Option<String>]) -> String {
        let key: Vec<String> = (self.key.iter())
            .map(|&ix| self.key_is(ix, row.get(ix).and_then(|c| c.as_deref())))
            .collect();
        key.join(" AND ")
    }

    /// A row a write gave back, in the order [`Self::patch`] takes: MongoDB
    /// returns the document, whose fields may be any and in any order.
    pub fn returned(&self, columns: &[String], cells: Vec<Option<String>>) -> Vec<Option<String>> {
        if !matches!(self.dialect, Dialect::Mongo(_)) {
            return cells;
        }
        (self.columns.iter().flatten())
            .map(|name| {
                let at = columns.iter().position(|c| c == name)?;
                cells.get(at).cloned().flatten()
            })
            .collect()
    }

    /// `row` with the values an UPDATE returned in its table columns.
    pub fn patch(
        &self,
        row: &[Option<String>],
        returned: Vec<Option<String>>,
    ) -> Vec<Option<String>> {
        let mut row = row.to_vec();
        let table_columns = self.columns.iter().enumerate().filter(|(_, c)| c.is_some());
        for ((ix, _), cell) in table_columns.zip(returned) {
            row[ix] = cell;
        }
        row
    }

    /// "Row 3 (id = 7)", to say which row failed.
    fn describe(&self, edit: &RowEdit) -> String {
        self.describe_row(edit.row, &edit.original)
    }

    /// "Row 3 (id = 7)" for row `row` holding `values`.
    pub fn describe_row(&self, row: usize, values: &[Option<String>]) -> String {
        let key: Vec<String> = self
            .key
            .iter()
            .map(|&ix| {
                let name = self.columns[ix].as_deref().unwrap_or_default();
                let cell = values.get(ix).and_then(|c| c.as_deref());
                format!("{name} = {}", cell.unwrap_or("NULL"))
            })
            .collect();
        format!("Row {} ({})", row + 1, key.join(", "))
    }
}

/// Rows added and removed, the other statements of a submit, what undoes
/// them, and what the table's details allow.
impl EditTarget {
    /// The catalog's description of result column `ix`.
    pub fn column_meta(&self, ix: usize) -> Option<&ColumnMeta> {
        let name = self.columns.get(ix)?.as_deref()?;
        self.meta.columns.iter().find(|c| c.name == name)
    }

    /// The editor a cell of result column `ix` gets.
    pub fn editor(&self, ix: usize) -> Editor {
        self.column_meta(ix)
            .map_or(Editor::Text, ColumnMeta::editor)
    }

    /// Whether result column `ix` is one a write may set.
    pub fn writable(&self, ix: usize) -> bool {
        matches!(self.columns.get(ix), Some(Some(_)))
            && !self.column_meta(ix).is_some_and(|c| c.generated)
            && !self.locked.contains(&ix)
    }

    /// Why a cell of result column `ix` cannot be changed in a row that is
    /// already stored; a new row may still hold a value there.
    pub fn refusal(&self, ix: usize) -> Option<&'static str> {
        if !matches!(self.columns.get(ix), Some(Some(_))) {
            return Some("Column is not from the table");
        }
        if self.column_meta(ix).is_some_and(|c| c.generated) {
            return Some("The column is generated");
        }
        if self.locked.contains(&ix) {
            return Some("The column holds values the grid does not show exactly");
        }
        if matches!(self.dialect, Dialect::Mongo(_)) && self.key.contains(&ix) {
            return Some("A document's _id cannot change");
        }
        None
    }

    /// What "set to its default" is called: a document has fields that are
    /// left out instead of columns with a default.
    pub fn default_label(&self) -> &'static str {
        match self.dialect {
            Dialect::Mongo(_) => "Remove field",
            _ => "Set DEFAULT",
        }
    }

    /// The INSERT of a row holding `values` (result column and value; a
    /// column left out takes its default) that returns the new row.
    pub fn insert_sql(&self, values: &[(usize, Option<String>)]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.insert(self, values);
        }
        if values.is_empty() {
            return format!(
                "INSERT INTO {} DEFAULT VALUES RETURNING {}",
                self.name(),
                self.returning()
            );
        }
        let columns: Vec<String> = values.iter().map(|(ix, _)| self.column(*ix)).collect();
        let cells: Vec<String> = (values.iter())
            .map(|(ix, cell)| self.value(*ix, cell.as_deref()))
            .collect();
        format!(
            "INSERT INTO {} ({}) VALUES ({}) RETURNING {}",
            self.name(),
            columns.join(", "),
            cells.join(", "),
            self.returning()
        )
    }

    /// The DELETE of the row loaded as `original`, which returns the whole
    /// row so it can be put back. Like an update, it matches only while the
    /// row's shown columns hold what was loaded: a row someone changed is
    /// not deleted unseen, and neither is the row whose key a self-join
    /// shows beside another row's values.
    pub fn delete_sql(&self, original: &[Option<String>]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.delete(self, original);
        }
        let shown = (0..self.columns.len())
            .filter(|ix| {
                self.columns[*ix].is_some() && !self.key.contains(ix) && !self.locked.contains(ix)
            })
            .map(|ix| self.holds(ix, original));
        let filter: Vec<String> = std::iter::once(self.key_filter(original))
            .chain(shown)
            .collect();
        format!(
            "DELETE FROM {} WHERE {} RETURNING {}",
            self.name(),
            filter.join(" AND "),
            // `*` leaves SQLite's rowid out, and it is what finds the row.
            if self.keyed_by_rowid() {
                "rowid, *"
            } else {
                "*"
            }
        )
    }

    /// A SQLite table without a primary key, whose rows are found by rowid.
    fn keyed_by_rowid(&self) -> bool {
        self.dialect == Dialect::Sqlite
            && (self.key.first())
                .and_then(|ix| self.columns.get(*ix)?.as_deref())
                .is_some_and(|name| name == sqlite::ROWID)
            && self
                .meta
                .columns
                .last()
                .is_some_and(|c| c.name == sqlite::ROWID)
    }

    /// Undoes [`Self::insert_sql`]: deletes the row that came back as `row`
    /// (in the result's columns).
    pub fn undo_insert_sql(&self, row: &[Option<String>]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.undo_insert(self, row);
        }
        format!(
            "DELETE FROM {} WHERE {} RETURNING {}",
            self.name(),
            self.key_filter(row),
            self.returning()
        )
    }

    /// Undoes an update: `edit`'s changed columns go back to what was
    /// loaded, on the row as it is `after` the write.
    pub fn undo_update_sql(&self, edit: &RowEdit, after: &[Option<String>]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.undo_update(self, edit, after);
        }
        self.update_sql(&RowEdit {
            row: edit.row,
            original: after.to_vec(),
            changes: (edit.changes.iter())
                .map(|(ix, _)| (*ix, edit.original.get(*ix).cloned().flatten()))
                .collect(),
        })
    }

    /// Undoes [`Self::delete_sql`]: inserts the whole row it returned, in
    /// the table's `columns`. Generated columns are left to the server, and
    /// an identity that is always generated takes the old value all the same.
    /// `literals` are [`Applied::literals`] of the row, when there are any.
    pub fn undo_delete_sql(
        &self,
        columns: &[String],
        row: &[Option<String>],
        literals: Option<&Vec<String>>,
    ) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.undo_delete(self, columns, row);
        }
        let meta = |name: &String| self.meta.columns.iter().find(|c| &c.name == name);
        let kept: Vec<(&String, String)> = (columns.iter().zip(row).enumerate())
            .filter(|(_, (name, _))| !meta(name).is_some_and(|c| c.generated))
            .map(|(i, (name, cell))| {
                let exact = literals.and_then(|l| l.get(i)).cloned();
                (
                    name,
                    exact.unwrap_or_else(|| self.literal(name, cell.as_deref())),
                )
            })
            .collect();
        let overriding = if kept
            .iter()
            .any(|(name, _)| meta(name).is_some_and(|c| c.identity == Some(true)))
        {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        };
        let names: Vec<String> = kept.iter().map(|(name, _)| quote_ident(name)).collect();
        let cells: Vec<&str> = kept.iter().map(|(_, cell)| cell.as_str()).collect();
        format!(
            "INSERT INTO {} ({}){overriding} VALUES ({}) RETURNING {}",
            self.name(),
            names.join(", "),
            cells.join(", "),
            self.returning()
        )
    }

    /// The result columns a copied statement writes.
    fn copied(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.columns.len()).filter(|ix| self.writable(*ix))
    }

    /// A shown row as an INSERT, for the clipboard.
    pub fn row_insert_sql(&self, row: &[Option<String>]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.row_insert(self, row);
        }
        let cell = |ix: usize| self.value(ix, row.get(ix).and_then(|c| c.as_deref()));
        format!(
            "INSERT INTO {} ({}) VALUES ({});",
            self.name(),
            (self.copied().map(|ix| self.column(ix)))
                .collect::<Vec<_>>()
                .join(", "),
            self.copied().map(cell).collect::<Vec<_>>().join(", ")
        )
    }

    /// A shown row as an UPDATE of its other columns by its primary key.
    pub fn row_update_sql(&self, row: &[Option<String>]) -> String {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.row_update(self, row);
        }
        let cell = |ix: usize| self.value(ix, row.get(ix).and_then(|c| c.as_deref()));
        let mut set: Vec<usize> = self.copied().filter(|ix| !self.key.contains(ix)).collect();
        if set.is_empty() {
            set = self.copied().collect();
        }
        format!(
            "UPDATE {} SET {} WHERE {};",
            self.name(),
            (set.iter()
                .map(|&ix| format!("{} = {}", self.column(ix), cell(ix))))
            .collect::<Vec<_>>()
            .join(", "),
            self.key_filter(row)
        )
    }

    /// The foreign key result column `ix` belongs to, when the result shows
    /// all of the key's columns.
    pub fn foreign_key(&self, ix: usize) -> Option<&ForeignKey> {
        let name = self.columns.get(ix)?.as_ref()?;
        let shown = |column: &String| self.columns.iter().flatten().any(|c| c == column);
        (self.meta.foreign_keys.iter())
            .find(|key| key.columns.contains(name) && key.columns.iter().all(shown))
    }

    /// The statement that reads the row `key` refers to from `row`; `None`
    /// when a key column is NULL or not in the result.
    pub fn referenced_sql(&self, key: &ForeignKey, row: &[Option<String>]) -> Option<String> {
        if let Dialect::Mongo(documents) = &self.dialect {
            return documents.referenced(self, key, row);
        }
        let mut filter = Vec::new();
        for (name, referenced) in key.columns.iter().zip(&key.ref_columns) {
            let ix = (self.columns.iter()).position(|c| c.as_ref() == Some(name))?;
            let cell = row.get(ix)?.as_deref()?;
            filter.push(format!(
                "{} = {}",
                quote_ident(referenced),
                self.value(ix, Some(cell))
            ));
        }
        if filter.is_empty() {
            return None;
        }
        Some(select_from(&key.schema, &key.table, &filter.join(" AND ")))
    }

    /// What the database will also do in other tables: one sentence per
    /// foreign key that spreads a delete (`deleting`) or an edit of one of
    /// the `edited` result columns.
    pub fn spread_warnings(&self, deleting: bool, edited: &[usize]) -> Vec<String> {
        let effect = |action: &str| match action {
            "cascade" => "deletes rows in",
            "set null" => "clears the reference in",
            _ => "resets the reference in",
        };
        let mut out = Vec::new();
        for spread in &self.meta.spreads {
            let other = format!("{}.{}", spread.schema, spread.table);
            if let (true, Some(action)) = (deleting, spread.on_delete) {
                out.push(format!(
                    "Deleting from {} also {} {other} (on delete {action}).",
                    self.table,
                    effect(action)
                ));
            }
            let Some(action) = spread.on_update else {
                continue;
            };
            let mut names: Vec<&str> = (edited.iter())
                .filter_map(|ix| self.columns.get(*ix)?.as_deref())
                .filter(|name| spread.columns.iter().any(|c| c == name))
                .collect();
            names.sort_unstable();
            names.dedup();
            for name in names {
                let what = if action == "cascade" {
                    "changes rows in"
                } else {
                    effect(action)
                };
                out.push(format!(
                    "Changing {name} in {} also {what} {other} (on update {action}).",
                    self.table
                ));
            }
        }
        out
    }

    /// The table columns the result does not show.
    fn hidden(&self) -> impl Iterator<Item = &ColumnMeta> {
        (self.meta.columns.iter())
            .filter(|column| !self.columns.iter().flatten().any(|c| c == &column.name))
    }

    /// Whether a row can be added: every column the result leaves out must
    /// be one the server can fill.
    pub fn can_add(&self) -> Result<(), &'static str> {
        let fills = |c: &ColumnMeta| c.nullable || c.has_default() || c.generated;
        if self.hidden().all(fills) {
            Ok(())
        } else {
            Err("A required column is not in the result")
        }
    }

    /// Whether a row can be cloned: the result must show every column that
    /// is written, or the copy would lose the rest.
    pub fn can_clone(&self) -> Result<(), &'static str> {
        if !self.locked.is_empty() {
            return Err("Some values are not shown exactly, so a copy would differ");
        }
        if let Dialect::Mongo(documents) = &self.dialect {
            return if documents.is_partial() {
                Err("The projection leaves fields out, so a copy would lack them")
            } else {
                Ok(())
            };
        }
        if self.hidden().all(|c| c.generated) {
            Ok(())
        } else {
            Err("Select every column to clone a row")
        }
    }

    /// The values a copy of `row` starts with: keys the server fills,
    /// identity, generated and computed columns are left out.
    pub fn clone_values(&self, row: &[Option<String>]) -> Vec<(usize, Option<String>)> {
        (0..self.columns.len())
            .filter(|ix| {
                let served = self.column_meta(*ix).is_some_and(|c| {
                    c.identity.is_some() || (self.key.contains(ix) && c.default.is_some())
                });
                self.writable(*ix) && !served
            })
            .map(|ix| (ix, row.get(ix).cloned().flatten()))
            .collect()
    }
}

impl PgConnection {
    /// Read from one prepare of `statement`, without running it again: the
    /// result columns that are booleans, and the table its rows can be
    /// written back to (looked up only when `writable`).
    pub async fn describe_result(
        &self,
        statement: &str,
        writable: bool,
    ) -> (Vec<usize>, Result<EditTarget, &'static str>) {
        let Ok(prepared) = self.client.prepare(statement).await else {
            return (Vec::new(), Err(UNREAD));
        };
        let columns = prepared.columns();
        let bools = (columns.iter().enumerate())
            .filter(|(_, c)| *c.type_() == Type::BOOL)
            .map(|(ix, _)| ix)
            .collect();
        if !writable {
            return (bools, Err("Read-only data source"));
        }
        let origins: Vec<(u32, i16)> = columns
            .iter()
            .map(|c| (c.table_oid().unwrap_or(0), c.column_id().unwrap_or(0)))
            .collect();
        (bools, self.table_target(&origins).await)
    }

    async fn table_target(&self, origins: &[(u32, i16)]) -> Result<EditTarget, &'static str> {
        let oid = first_table(origins).ok_or("No column is from a table")?;
        let rows = self
            .rows(&format!(
                "select n.nspname, c.relname, a.attnum::text, a.attname, \
                        coalesce(a.attnum = any(i.indkey), false)::text \
                 from pg_class c \
                 join pg_namespace n on n.oid = c.relnamespace \
                 join pg_attribute a on a.attrelid = c.oid and a.attnum > 0 and not a.attisdropped \
                 left join pg_index i on i.indrelid = c.oid and i.indisprimary \
                 where c.oid = {oid} and c.relkind in ('r', 'p')"
            ))
            .await
            .map_err(|_| UNREAD)?;
        let first = rows.first().ok_or("The result is not from a table")?;
        let text = |cell: &Option<String>| cell.clone().unwrap_or_default();
        let shape = TableShape {
            oid,
            schema: text(&first[0]),
            table: text(&first[1]),
            columns: rows
                .iter()
                .filter_map(|r| Some((r[2].as_deref()?.parse().ok()?, text(&r[3]))))
                .collect(),
            key: rows
                .iter()
                .filter(|r| r[4].as_deref() == Some("true"))
                .filter_map(|r| r[2].as_deref()?.parse().ok())
                .collect(),
        };
        let mut target = edit_target(origins, &shape)?;
        // Without the details the result is still editable; only what needs
        // them (lists of values, foreign keys, new rows' rules) is missing.
        target.meta = self.table_meta(oid).await.unwrap_or_default();
        Ok(target)
    }

    /// Writes `edits` all or nothing: inside the user's open transaction
    /// under a savepoint, otherwise in a transaction of its own. Each must
    /// change exactly one row.
    pub async fn write_edits(
        &self,
        target: &EditTarget,
        edits: &[RowEdit],
    ) -> Result<Written, String> {
        let statements: Vec<String> = edits.iter().map(|e| target.update_sql(e)).collect();
        match self.write_statements(&statements).await {
            Ok(applied) => Ok(Written {
                rows: (edits.iter().zip(applied.rows))
                    .map(|(edit, (_, returned))| (edit.row, target.patch(&edit.original, returned)))
                    .collect(),
                in_transaction: applied.in_transaction,
            }),
            Err(error) => Err(match error.at.and_then(|at| edits.get(at)) {
                Some(edit) => error.text(&target.describe(edit)),
                None => error.message,
            }),
        }
    }

    /// Runs `statements` all or nothing: inside the user's open transaction
    /// under a savepoint (and then not committed), otherwise in a
    /// transaction of its own. Each must change exactly one row and give it
    /// back with `RETURNING`.
    pub async fn write_statements(&self, statements: &[String]) -> Result<Applied, WriteError> {
        let plain = |error: DbError| WriteError {
            at: None,
            matched: None,
            message: error.message,
            detail: error.detail,
            hint: error.hint,
            ..WriteError::default()
        };
        let in_transaction = match self.execute("SAVEPOINT socode_edit", 0).await {
            Ok(_) => true,
            Err(error) if error.code.as_deref() == Some("25P01") => {
                self.execute("BEGIN", 0).await.map_err(plain)?;
                false
            }
            Err(error) => return Err(plain(error)),
        };
        let mut rows = Vec::new();
        let mut failure = None;
        for (at, statement) in statements.iter().enumerate() {
            match self.execute(statement, 2).await {
                Ok(result) if result.rows.len() == 1 => {
                    let columns = result.columns.into_iter().map(|c| c.name).collect();
                    rows.push((columns, result.rows.into_iter().next().unwrap_or_default()));
                }
                Ok(result) => {
                    failure = Some(WriteError {
                        at: Some(at),
                        matched: Some(result.rows.len()),
                        ..WriteError::default()
                    });
                }
                Err(DbError {
                    message,
                    detail,
                    hint,
                    ..
                }) => {
                    failure = Some(WriteError {
                        at: Some(at),
                        matched: None,
                        message,
                        detail,
                        hint,
                        ..WriteError::default()
                    });
                }
            }
            if failure.is_some() {
                break;
            }
        }
        let end = match (&failure, in_transaction) {
            (None, true) => "RELEASE SAVEPOINT socode_edit",
            (None, false) => "COMMIT",
            (Some(_), true) => "ROLLBACK TO SAVEPOINT socode_edit; RELEASE SAVEPOINT socode_edit",
            (Some(_), false) => "ROLLBACK",
        };
        let ended = self.execute(end, 0).await;
        if let Some(failure) = failure {
            return Err(failure);
        }
        ended.map_err(plain)?;
        Ok(Applied {
            rows,
            in_transaction,
            ..Applied::default()
        })
    }

    /// Runs a statement the user did not type. When it fails inside the
    /// user's open transaction, that transaction goes on as it was.
    pub async fn look_up(&self, statement: &str, max_rows: usize) -> Result<QueryResult, DbError> {
        let in_transaction = match self.execute("SAVEPOINT socode_look_up", 0).await {
            Ok(_) => true,
            Err(error) if error.code.as_deref() == Some("25P01") => false,
            Err(error) => return Err(error),
        };
        let result = self.execute(statement, max_rows).await;
        if in_transaction {
            let end = if result.is_ok() {
                "RELEASE SAVEPOINT socode_look_up"
            } else {
                "ROLLBACK TO SAVEPOINT socode_look_up; RELEASE SAVEPOINT socode_look_up"
            };
            let ended = self.execute(end, 0).await;
            if result.is_ok() {
                ended?;
            }
        }
        result
    }

    /// The table's columns, foreign keys and the keys in other tables that
    /// spread its deletes and key edits.
    pub async fn table_meta(&self, oid: u32) -> Result<TableMeta, DbError> {
        let text = |cell: &Option<String>| cell.clone().unwrap_or_default();
        let columns = self
            .rows(&format!(
                "select a.attname, format_type(a.atttypid, a.atttypmod), (not a.attnotnull)::text, \
                        pg_get_expr(ad.adbin, ad.adrelid), a.attgenerated::text, a.attidentity::text, \
                        bt.typname, (dt.typcategory = 'A')::text, \
                        (select string_agg(e.enumlabel, chr(31) order by e.enumsortorder) \
                           from pg_enum e where e.enumtypid = dt.oid) \
                 from pg_attribute a \
                 join pg_type t on t.oid = a.atttypid \
                 join pg_type dt on dt.oid = case when t.typtype = 'd' then t.typbasetype else t.oid end \
                 join pg_type bt on bt.oid = case when dt.typcategory = 'A' then dt.typelem else dt.oid end \
                 left join pg_attrdef ad on ad.adrelid = a.attrelid and ad.adnum = a.attnum \
                 where a.attrelid = {oid} and a.attnum > 0 and not a.attisdropped \
                 order by a.attnum"
            ))
            .await?
            .into_iter()
            .map(|r| {
                let generated = r[4].as_deref().is_some_and(|g| !g.is_empty());
                ColumnMeta {
                    name: text(&r[0]),
                    type_name: text(&r[1]),
                    nullable: r[2].as_deref() == Some("true"),
                    // A generated column's expression is not a default.
                    default: r[3].clone().filter(|_| !generated),
                    generated,
                    identity: match r[5].as_deref() {
                        Some("a") => Some(true),
                        Some("d") => Some(false),
                        _ => None,
                    },
                    base_type: text(&r[6]),
                    array: r[7].as_deref() == Some("true"),
                    labels: names(r[8].as_ref()),
                }
            })
            .collect();
        let key_names = |side: &str, relation: &str| {
            format!(
                "(select string_agg(a.attname, chr(31) order by k.ord) \
                    from unnest(con.{side}) with ordinality k(attnum, ord) \
                    join pg_attribute a on a.attrelid = con.{relation} and a.attnum = k.attnum)"
            )
        };
        // One round trip for both directions: the keys this table holds
        // (`out`) and the keys of other tables that act on its rows (`in`).
        let keys = self
            .rows(&format!(
                "select 'out', con.conname, n.nspname, c.relname, {own}, {referenced}, '', '' \
                 from pg_constraint con \
                 join pg_class c on c.oid = con.confrelid \
                 join pg_namespace n on n.oid = c.relnamespace \
                 where con.contype = 'f' and con.conrelid = {oid} \
                 union all \
                 select 'in', con.conname, n.nspname, c.relname, '', {referenced}, \
                        con.confdeltype::text, con.confupdtype::text \
                 from pg_constraint con \
                 join pg_class c on c.oid = con.conrelid \
                 join pg_namespace n on n.oid = c.relnamespace \
                 where con.contype = 'f' and con.confrelid = {oid} \
                   and (con.confdeltype in ('c', 'n', 'd') or con.confupdtype in ('c', 'n', 'd')) \
                 order by 1 desc, 3, 4, 2",
                own = key_names("conkey", "conrelid"),
                referenced = key_names("confkey", "confrelid"),
            ))
            .await?;
        let mut meta = TableMeta {
            columns,
            ..TableMeta::default()
        };
        for r in keys {
            if r[0].as_deref() == Some("out") {
                meta.foreign_keys.push(ForeignKey {
                    name: text(&r[1]),
                    schema: text(&r[2]),
                    table: text(&r[3]),
                    columns: names(r[4].as_ref()),
                    ref_columns: names(r[5].as_ref()),
                });
            } else {
                meta.spreads.push(Spread {
                    schema: text(&r[2]),
                    table: text(&r[3]),
                    columns: names(r[5].as_ref()),
                    on_delete: action(r[6].as_deref()),
                    on_update: action(r[7].as_deref()),
                });
            }
        }
        Ok(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::conn::tests::test_source;
    use crate::db::runtime::runtime;
    use crate::db::Connection;

    fn shape() -> TableShape {
        TableShape {
            oid: 10,
            schema: "app".into(),
            table: "Order \"Items\"".into(),
            columns: vec![
                (1, "order_id".into()),
                (2, "line".into()),
                (3, "note".into()),
            ],
            key: vec![1, 2],
        }
    }

    #[test]
    fn identifiers_and_values_are_quoted() {
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(value(None), "NULL");
        assert_eq!(value(Some("it's")), "'it''s'");
        assert_eq!(value(Some(r"C:\tmp")), r"E'C:\\tmp'");
    }

    #[test]
    fn a_result_maps_to_its_table_by_column_number() {
        // select line as l, now(), order_id, note from t
        let origins = [(10, 2), (0, 0), (10, 1), (10, 3)];
        assert_eq!(first_table(&origins), Some(10));
        let target = edit_target(&origins, &shape()).unwrap();
        assert_eq!(
            target.columns,
            [
                Some("line".into()),
                None,
                Some("order_id".into()),
                Some("note".into())
            ]
        );
        assert_eq!(target.key, [2, 0]);
    }

    #[test]
    fn a_result_needs_one_table_and_its_whole_key() {
        assert_eq!(first_table(&[(0, 0)]), None);
        assert_eq!(
            edit_target(&[(10, 1), (10, 2), (11, 1)], &shape()),
            Err("Columns come from more than one table")
        );
        assert_eq!(
            edit_target(&[(10, 1), (10, 3)], &shape()),
            Err("No primary key in the result")
        );
        assert_eq!(
            edit_target(&[(10, 1), (10, 2), (10, 3), (10, 3)], &shape()),
            Err("A table column appears more than once")
        );
        let keyless = TableShape {
            key: Vec::new(),
            ..shape()
        };
        assert_eq!(
            edit_target(&[(10, 1)], &keyless),
            Err("The table has no primary key")
        );
    }

    #[test]
    fn an_update_sets_the_changes_where_the_whole_key_matches() {
        let target = edit_target(&[(10, 1), (10, 2), (10, 3), (0, 0)], &shape()).unwrap();
        let edit = RowEdit {
            row: 4,
            original: vec![Some("7".into()), Some("o'k".into()), None, Some("x".into())],
            changes: vec![(2, Some(r"a\b".into())), (1, None)],
        };
        assert_eq!(
            target.update_sql(&edit),
            "UPDATE \"app\".\"Order \"\"Items\"\"\" SET \"note\" = E'a\\\\b', \"line\" = NULL \
             WHERE \"order_id\" = '7' AND \"line\" = 'o''k' \
             AND \"note\" IS NOT DISTINCT FROM NULL \
             AND 'o''k' IN (format('%s', \"line\"), \"line\"::text) \
             RETURNING \"order_id\", \"line\", \"note\""
        );
        assert_eq!(target.describe(&edit), "Row 5 (order_id = 7, line = o'k)");
        assert_eq!(
            target.patch(
                &edit.original,
                vec![Some("7".into()), None, Some("n".into())]
            ),
            [Some("7".into()), None, Some("n".into()), Some("x".into())]
        );
    }

    #[test]
    fn edits_are_written_all_or_nothing_on_a_server() {
        let Some(source) = test_source() else {
            return;
        };
        runtime().block_on(async {
            let Connection::Postgres(conn) = Connection::connect(&source, None).await.unwrap()
            else {
                unreachable!()
            };
            conn.execute(
                "drop schema if exists socode_edit_probe cascade; create schema socode_edit_probe; \
                 create table socode_edit_probe.t (a int, b text, note text, primary key (a, b)); \
                 insert into socode_edit_probe.t values (1, 'x', 'one'), (2, 'y', 'two'); \
                 create table socode_edit_probe.f (flag bool primary key, note text); \
                 insert into socode_edit_probe.f values (true, 'yes')",
                1,
            )
            .await
            .unwrap();
            let select =
                "select note as n, b, a, a + 1 as next from socode_edit_probe.t order by a";
            let (bools, target) = conn.describe_result(select, true).await;
            assert!(bools.is_empty());
            let target = target.unwrap();
            assert_eq!(
                target.columns,
                [
                    Some("note".into()),
                    Some("b".into()),
                    Some("a".into()),
                    None
                ]
            );
            assert_eq!(target.key, [2, 1]);
            assert_eq!(
                conn.describe_result("select note from socode_edit_probe.t", true)
                    .await,
                (Vec::new(), Err("No primary key in the result"))
            );
            let flags = "select note, flag, flag::text as t from socode_edit_probe.f";
            assert_eq!(
                conn.describe_result(flags, false).await,
                (vec![1], Err("Read-only data source"))
            );
            assert_eq!(
                conn.describe_result("select nonsense", true).await,
                (Vec::new(), Err(UNREAD))
            );
            let (_, flag_target) = conn.describe_result(flags, true).await;
            let written = conn
                .write_edits(
                    &flag_target.unwrap(),
                    &[RowEdit {
                        row: 0,
                        original: vec![Some("yes".into()), Some("true".into()), None],
                        changes: vec![(0, Some("still".into())), (1, Some("true".into()))],
                    }],
                )
                .await
                .unwrap();
            assert_eq!(
                written.rows[0].1[..2],
                [Some("still".into()), Some("t".into())],
                "a shown true matches a bool key and its text"
            );
            assert_eq!(
                conn.describe_result(
                    "select a, b, note, note as n2 from socode_edit_probe.t",
                    true
                )
                .await
                .1,
                Err("A table column appears more than once")
            );
            let row = |row: usize, a: &str, b: &str, note: &str, change: Option<&str>| RowEdit {
                row,
                original: vec![Some(note.into()), Some(b.into()), Some(a.into()), None],
                changes: vec![(0, change.map(str::to_owned))],
            };

            let written = conn
                .write_edits(
                    &target,
                    &[
                        row(0, "1", "x", "one", Some(r"it's \ new")),
                        row(1, "2", "y", "two", None),
                    ],
                )
                .await
                .unwrap();
            assert!(!written.in_transaction);
            assert_eq!(
                written.rows[0],
                (
                    0,
                    vec![
                        Some(r"it's \ new".into()),
                        Some("x".into()),
                        Some("1".into()),
                        None
                    ]
                )
            );
            assert_eq!(written.rows[1].1[0], None);

            let error = conn
                .write_edits(
                    &target,
                    &[
                        row(0, "1", "x", r"it's \ new", Some("kept?")),
                        row(1, "9", "z", "gone", Some("b")),
                    ],
                )
                .await
                .unwrap_err();
            assert_eq!(
                error,
                "Row 2 (a = 9, b = z) matched no row: it may have changed since it was loaded, \
                 or may not be the one the result shows. Nothing was saved."
            );
            let notes = conn
                .execute("select note from socode_edit_probe.t order by a", 5)
                .await
                .unwrap();
            assert_eq!(
                notes.rows,
                [[Some(r"it's \ new".into())], [None]],
                "the first row was rolled back"
            );

            let joined = "select x.a, x.b, y.note from socode_edit_probe.t x \
                          join socode_edit_probe.t y on y.a = x.a + 1";
            let (_, joined_target) = conn.describe_result(joined, true).await;
            let error = conn
                .write_edits(
                    &joined_target.unwrap(),
                    &[RowEdit {
                        row: 0,
                        original: vec![Some("1".into()), Some("x".into()), None],
                        changes: vec![(2, Some("wrong row".into()))],
                    }],
                )
                .await
                .unwrap_err();
            assert!(error.contains("matched no row"), "{error}");

            conn.execute("begin", 0).await.unwrap();
            let written = conn
                .write_edits(&target, &[row(0, "1", "x", r"it's \ new", Some("in tx"))])
                .await
                .unwrap();
            assert!(written.in_transaction);
            conn.execute("rollback", 0).await.unwrap();
            let notes = conn
                .execute("select note from socode_edit_probe.t where a = 1", 5)
                .await
                .unwrap();
            assert_eq!(
                notes.rows[0][0].as_deref(),
                Some(r"it's \ new"),
                "the user's rollback undoes it"
            );
            // Types whose cast to text is not what a query shows, and ones
            // without an equality operator.
            conn.execute(
                "create table socode_edit_probe.v (id int primary key, c char(5), i inet, \
                 j json, a text[], n json, b bytea, f float8, ts timestamptz); \
                 insert into socode_edit_probe.v values \
                 (1, 'ab', '10.0.0.1', '{\"k\": 1}', '{x,NULL}', null, '\\x01', 0.1, now())",
                0,
            )
            .await
            .unwrap();
            let select = "select * from socode_edit_probe.v";
            let (_, typed) = conn.describe_result(select, true).await;
            let original = conn.execute(select, 1).await.unwrap().rows.remove(0);
            assert_eq!(original[1].as_deref(), Some("ab   "));
            assert_eq!(original[2].as_deref(), Some("10.0.0.1"));
            let new = ["cd   ", "10.0.0.2", "[]", "{y}", "{}", "\\x02", "0.5"];
            let mut changes: Vec<(usize, Option<String>)> =
                (1..).zip(new.map(|v| Some(v.into()))).collect();
            changes.push((8, None));
            let edit = RowEdit {
                row: 0,
                original,
                changes,
            };
            let typed = typed.unwrap();
            let written = conn
                .write_edits(&typed, std::slice::from_ref(&edit))
                .await
                .unwrap();
            assert_eq!(written.rows[0].1[1..8], new.map(|v| Some(v.to_owned())));
            assert_eq!(written.rows[0].1[8], None);
            let error = conn.write_edits(&typed, &[edit]).await.unwrap_err();
            assert!(error.contains("matched no row"), "{error}");

            conn.execute("drop schema socode_edit_probe cascade", 0)
                .await
                .unwrap();
        });
    }

    fn column(name: &str, base_type: &str) -> ColumnMeta {
        ColumnMeta {
            name: name.into(),
            type_name: base_type.into(),
            base_type: base_type.into(),
            nullable: true,
            ..ColumnMeta::default()
        }
    }

    /// `shop.items (order_id, line, note, active, total)` with the key
    /// (order_id, line), shown as `note, line, order_id, <computed>, active`.
    fn items() -> EditTarget {
        let shape = TableShape {
            oid: 10,
            schema: "shop".into(),
            table: "items".into(),
            columns: vec![
                (1, "order_id".into()),
                (2, "line".into()),
                (3, "note".into()),
                (4, "active".into()),
                (5, "total".into()),
            ],
            key: vec![1, 2],
        };
        let mut target =
            edit_target(&[(10, 3), (10, 2), (10, 1), (0, 0), (10, 4)], &shape).unwrap();
        target.meta = TableMeta {
            columns: vec![
                ColumnMeta {
                    nullable: false,
                    identity: Some(true),
                    ..column("order_id", "int4")
                },
                ColumnMeta {
                    nullable: false,
                    ..column("line", "int4")
                },
                column("note", "text"),
                ColumnMeta {
                    nullable: false,
                    default: Some("true".into()),
                    ..column("active", "bool")
                },
                ColumnMeta {
                    generated: true,
                    ..column("total", "numeric")
                },
            ],
            foreign_keys: vec![ForeignKey {
                name: "items_order".into(),
                columns: vec!["order_id".into()],
                schema: "shop".into(),
                table: "Orders".into(),
                ref_columns: vec!["id".into()],
            }],
            spreads: vec![
                Spread {
                    schema: "shop".into(),
                    table: "parts".into(),
                    columns: vec!["order_id".into(), "line".into()],
                    on_delete: Some("cascade"),
                    on_update: Some("cascade"),
                },
                Spread {
                    schema: "audit".into(),
                    table: "log".into(),
                    columns: vec!["order_id".into()],
                    on_delete: Some("set null"),
                    on_update: None,
                },
            ],
        };
        target
    }

    fn cells(values: &[Option<&str>]) -> Vec<Option<String>> {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    #[test]
    fn rows_are_inserted_deleted_and_set_to_their_default() {
        let target = items();
        let returning = "\"note\", \"line\", \"order_id\", \"active\"";
        assert_eq!(
            target.insert_sql(&[(2, Some("7".into())), (0, Some("it's".into())), (4, None)]),
            format!(
                "INSERT INTO \"shop\".\"items\" (\"order_id\", \"note\", \"active\") \
                 VALUES ('7', 'it''s', NULL) RETURNING {returning}"
            )
        );
        assert_eq!(
            target.insert_sql(&[]),
            format!("INSERT INTO \"shop\".\"items\" DEFAULT VALUES RETURNING {returning}")
        );
        let loaded = cells(&[Some("n"), Some("2"), Some("7"), Some("x"), Some("true")]);
        assert_eq!(
            target.delete_sql(&loaded),
            "DELETE FROM \"shop\".\"items\" WHERE \"order_id\" = '7' AND \"line\" = '2' \
             AND 'n' IN (format('%s', \"note\"), \"note\"::text) \
             AND 'true' IN (format('%s', \"active\"), \"active\"::text) RETURNING *"
        );
        let edit = RowEdit {
            row: 0,
            original: loaded.clone(),
            changes: vec![(0, Some("new".into())), (4, None)],
        };
        assert_eq!(
            target.update_sql_with(&edit, &[4]),
            format!(
                "UPDATE \"shop\".\"items\" SET \"note\" = 'new', \"active\" = DEFAULT \
                 WHERE \"order_id\" = '7' AND \"line\" = '2' \
                 AND 'n' IN (format('%s', \"note\"), \"note\"::text) \
                 AND 'true' IN (format('%s', \"active\"), \"active\"::text) RETURNING {returning}"
            )
        );
        assert_eq!(
            target.describe_row(4, &loaded),
            "Row 5 (order_id = 7, line = 2)"
        );
    }

    #[test]
    fn every_kind_of_change_has_its_undo() {
        let target = items();
        let returning = "\"note\", \"line\", \"order_id\", \"active\"";
        let loaded = cells(&[Some("n"), Some("2"), Some("7"), Some("x"), Some("true")]);
        let edit = RowEdit {
            row: 0,
            original: loaded,
            changes: vec![(0, None), (1, Some("3".into()))],
        };
        // The row is found by the key it has now, while it still holds what
        // the write stored; the loaded values go back.
        let after = cells(&[None, Some("3"), Some("7"), Some("x"), Some("true")]);
        assert_eq!(
            target.undo_update_sql(&edit, &after),
            format!(
                "UPDATE \"shop\".\"items\" SET \"note\" = 'n', \"line\" = '2' \
                 WHERE \"order_id\" = '7' AND \"line\" = '3' \
                 AND \"note\" IS NOT DISTINCT FROM NULL \
                 AND '3' IN (format('%s', \"line\"), \"line\"::text) RETURNING {returning}"
            )
        );
        assert_eq!(
            target.undo_insert_sql(&after),
            format!(
                "DELETE FROM \"shop\".\"items\" WHERE \"order_id\" = '7' AND \"line\" = '3' \
                 RETURNING {returning}"
            )
        );
        // The whole row came back from the DELETE: the generated column is
        // left out and the identity keeps its old value.
        let table = ["order_id", "line", "note", "active", "total"].map(str::to_owned);
        assert_eq!(
            target.undo_delete_sql(
                &table,
                &cells(&[Some("7"), Some("3"), None, Some("t"), Some("9")]),
                None
            ),
            format!(
                "INSERT INTO \"shop\".\"items\" (\"order_id\", \"line\", \"note\", \"active\") \
                 OVERRIDING SYSTEM VALUE VALUES ('7', '3', NULL, 't') RETURNING {returning}"
            )
        );
    }

    #[test]
    fn a_columns_type_tells_what_it_is_in_json() {
        for (base_type, kind) in [
            ("text", ColumnKind::Text),
            ("uuid", ColumnKind::Text),
            ("int8", ColumnKind::Number),
            ("numeric", ColumnKind::Number),
            ("bool", ColumnKind::Bool),
            ("jsonb", ColumnKind::Json),
            ("", ColumnKind::Unknown),
        ] {
            assert_eq!(column("c", base_type).kind(), kind, "{base_type}");
        }
        let array = ColumnMeta {
            array: true,
            ..column("c", "int4")
        };
        assert_eq!(array.kind(), ColumnKind::Text, "{{}} is no JSON object");
    }

    #[test]
    fn rows_copy_as_statements_and_foreign_keys_lead_to_their_row() {
        let target = items();
        let shown = cells(&[Some("n"), Some("2"), Some("7"), Some("x"), Some("true")]);
        // The computed column is not the table's: it is left out.
        assert_eq!(
            target.row_insert_sql(&shown),
            "INSERT INTO \"shop\".\"items\" (\"note\", \"line\", \"order_id\", \"active\") \
             VALUES ('n', '2', '7', 'true');"
        );
        assert_eq!(
            target.row_update_sql(&shown),
            "UPDATE \"shop\".\"items\" SET \"note\" = 'n', \"active\" = 'true' \
             WHERE \"order_id\" = '7' AND \"line\" = '2';"
        );
        let key = target.foreign_key(2).expect("order_id is a foreign key");
        assert_eq!(target.foreign_key(0), None);
        assert_eq!(target.foreign_key(3), None, "a computed column has none");
        assert_eq!(
            target.referenced_sql(key, &shown).as_deref(),
            Some("SELECT * FROM \"shop\".\"Orders\" WHERE \"id\" = '7'")
        );
        let empty = cells(&[Some("n"), Some("2"), None, Some("x"), Some("true")]);
        assert_eq!(target.referenced_sql(key, &empty), None);
        assert_eq!(
            row_sql(DbKind::Postgres, "shop", "Orders", "Order \"No\"", "o'neil"),
            "SELECT * FROM \"shop\".\"Orders\" WHERE \"Order \"\"No\"\"\" = 'o''neil'"
        );
    }

    #[test]
    fn a_failed_look_up_leaves_the_users_transaction_as_it_was() {
        let Some(source) = test_source() else {
            return;
        };
        runtime().block_on(async {
            let Connection::Postgres(conn) = Connection::connect(&source, None).await.unwrap()
            else {
                unreachable!()
            };
            // Outside a transaction it is a plain statement.
            let one = conn.look_up("select 1", 5).await.unwrap();
            assert_eq!(one.rows, [[Some("1".to_owned())]]);
            assert!(conn.look_up("select 'x'::int", 5).await.is_err());

            conn.execute("begin", 0).await.unwrap();
            conn.execute("create table pg_temp.socode_look_up (id int)", 0)
                .await
                .unwrap();
            let refused = conn.look_up("select 'x'::int", 5).await.unwrap_err();
            assert_eq!(refused.code.as_deref(), Some("22P02"));
            let kept = "select count(*) from pg_temp.socode_look_up";
            assert_eq!(
                conn.look_up(kept, 5).await.unwrap().rows,
                [[Some("0".to_owned())]]
            );
            conn.execute("rollback", 0).await.unwrap();
        });
    }

    #[test]
    fn the_details_decide_editors_new_rows_and_warnings() {
        let target = items();
        assert_eq!(target.editor(4), Editor::Bool);
        assert_eq!(target.editor(0), Editor::Text);
        assert_eq!(target.editor(3), Editor::Text, "a computed column");
        assert!(target.writable(0) && !target.writable(3));
        assert!(target.column_meta(0).unwrap().is_text());
        let mood = ColumnMeta {
            labels: vec!["sad".into(), "ok".into()],
            ..column("mood", "mood")
        };
        assert_eq!(mood.editor(), Editor::Enum(vec!["sad".into(), "ok".into()]));
        assert_eq!(column("body", "jsonb").editor(), Editor::Json);
        let flags = ColumnMeta {
            array: true,
            ..column("flags", "bool")
        };
        assert_eq!(flags.editor(), Editor::Text);

        // `total` is hidden but generated: rows can be added and cloned.
        assert_eq!(target.can_add(), Ok(()));
        assert_eq!(target.can_clone(), Ok(()));
        // The identity key is left to the server; the rest is copied.
        let shown = cells(&[Some("n"), Some("2"), Some("7"), Some("x"), Some("true")]);
        assert_eq!(
            target.clone_values(&shown),
            [
                (0, Some("n".into())),
                (1, Some("2".into())),
                (4, Some("true".into()))
            ]
        );
        let mut partial = target.clone();
        partial.columns[4] = None;
        assert_eq!(partial.can_add(), Ok(()), "active has a default");
        assert_eq!(
            partial.can_clone(),
            Err("Select every column to clone a row")
        );
        partial.meta.columns[3].default = None;
        assert_eq!(
            partial.can_add(),
            Err("A required column is not in the result")
        );

        assert!(target.spread_warnings(false, &[0, 4]).is_empty());
        assert_eq!(
            target.spread_warnings(true, &[0, 1, 2]),
            [
                "Deleting from items also deletes rows in shop.parts (on delete cascade).",
                "Changing line in items also changes rows in shop.parts (on update cascade).",
                "Changing order_id in items also changes rows in shop.parts (on update cascade).",
                "Deleting from items also clears the reference in audit.log (on delete set null).",
            ]
        );
        let failed = |matched, message: &str| WriteError {
            at: Some(0),
            matched,
            message: message.into(),
            ..WriteError::default()
        };
        assert_eq!(
            failed(Some(2), "").reason(),
            "It matched more than one row."
        );
        assert_eq!(
            failed(None, "null value in column").reason(),
            "null value in column"
        );
    }

    #[test]
    fn rows_are_added_removed_and_put_back_on_a_server() {
        let Some(source) = test_source() else {
            return;
        };
        runtime().block_on(async {
            let Connection::Postgres(conn) = Connection::connect(&source, None).await.unwrap()
            else {
                unreachable!()
            };
            conn.execute(
                "drop schema if exists socode_edit_rows cascade; create schema socode_edit_rows; \
                 create type socode_edit_rows.mood as enum ('sad', 'ok', 'happy'); \
                 create table socode_edit_rows.parent ( \
                     id int generated always as identity primary key, \
                     name text not null, \
                     mood socode_edit_rows.mood, \
                     body json, \
                     flag boolean not null default false, \
                     tags text[], \
                     total int generated always as (id * 2) stored); \
                 create table socode_edit_rows.child ( \
                     a int, b int, \
                     parent_id int references socode_edit_rows.parent(id) \
                         on delete cascade on update set null, \
                     primary key (a, b)); \
                 insert into socode_edit_rows.parent (name, mood, body) values \
                     ('one', 'ok', '{\"k\": 1}'), ('two', null, null), ('three', 'sad', '[]'); \
                 insert into socode_edit_rows.child values (1, 1, 1), (1, 2, 1), (2, 1, 2)",
                0,
            )
            .await
            .unwrap();
            let select = "select * from socode_edit_rows.parent order by id";
            let (_, target) = conn.describe_result(select, true).await;
            let target = target.unwrap();

            // The details the editors, the new-row rules and the warnings read.
            let meta = &target.meta;
            let by = |name: &str| {
                meta.columns
                    .iter()
                    .find(|c| c.name == name)
                    .unwrap()
                    .clone()
            };
            assert_eq!(
                meta.columns
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>(),
                ["id", "name", "mood", "body", "flag", "tags", "total"]
            );
            assert_eq!(
                (by("id").identity, by("id").base_type.as_str()),
                (Some(true), "int4")
            );
            assert!(!by("id").nullable && by("id").has_default());
            assert_eq!(
                by("mood").editor(),
                Editor::Enum(vec!["sad".into(), "ok".into(), "happy".into()])
            );
            assert_eq!(by("body").editor(), Editor::Json);
            assert_eq!(by("flag").editor(), Editor::Bool);
            assert!(by("flag").default.is_some() && !by("flag").nullable);
            assert!(by("name").is_text() && !by("name").nullable);
            assert!(by("tags").array && by("tags").base_type == "text" && !by("tags").is_text());
            assert!(by("total").generated && by("total").default.is_none());
            assert!(!target.writable(6));
            assert!(meta.foreign_keys.is_empty());
            assert_eq!(
                meta.spreads,
                [Spread {
                    schema: "socode_edit_rows".into(),
                    table: "child".into(),
                    columns: vec!["id".into()],
                    on_delete: Some("cascade"),
                    on_update: Some("set null"),
                }]
            );
            let (_, child) = conn
                .describe_result("select * from socode_edit_rows.child", true)
                .await;
            let child = child.unwrap();
            let key = child.foreign_key(2).expect("parent_id refers to parent");
            assert_eq!(
                (
                    key.schema.as_str(),
                    key.table.as_str(),
                    key.ref_columns.clone()
                ),
                ("socode_edit_rows", "parent", vec!["id".to_owned()])
            );
            assert!(child.meta.spreads.is_empty());
            let read = conn
                .execute(
                    &child
                        .referenced_sql(key, &cells(&[Some("2"), Some("1"), Some("2")]))
                        .unwrap(),
                    5,
                )
                .await
                .unwrap();
            assert_eq!(read.rows[0][1].as_deref(), Some("two"));

            // A delete, an update and two inserts in one go.
            let base = conn.execute(select, 100).await.unwrap().rows;
            let edit = RowEdit {
                row: 0,
                original: base[0].clone(),
                changes: vec![
                    (1, Some("o'ne\nline".into())),
                    (2, Some("happy".into())),
                    (4, Some("true".into())),
                ],
            };
            let statements = vec![
                target.delete_sql(&base[2]),
                target.update_sql_with(&edit, &[]),
                target.insert_sql(&[(1, Some("four".into()))]),
                target.insert_sql(&[(1, Some("five".into())), (5, Some("{a,\"b c\"}".into()))]),
            ];
            let applied = conn.write_statements(&statements).await.unwrap();
            assert!(!applied.in_transaction);
            let after = conn.execute(select, 100).await.unwrap().rows;
            assert_eq!(
                after
                    .iter()
                    .map(|r| r[1].as_deref().unwrap())
                    .collect::<Vec<_>>(),
                ["o'ne\nline", "two", "four", "five"]
            );
            // An insert gives back the row the server stored, in the result's columns.
            assert_eq!(applied.rows[2].1, after[2]);
            assert_eq!(after[2][0].as_deref(), Some("4"));
            assert_eq!(after[3][5].as_deref(), Some("{a,\"b c\"}"));
            // The delete gives back the whole row, by the table's columns.
            assert_eq!(applied.rows[0].0[6], "total");
            assert_eq!(applied.rows[0].1, base[2]);

            // The undo, last statement first, puts the table back, the
            // identity included. (The cascade's rows do not come back.)
            let undo = vec![
                target.undo_insert_sql(&applied.rows[3].1),
                target.undo_insert_sql(&applied.rows[2].1),
                target.undo_update_sql(
                    &edit,
                    &target.patch(&edit.original, applied.rows[1].1.clone()),
                ),
                target.undo_delete_sql(&applied.rows[0].0, &applied.rows[0].1, None),
            ];
            conn.write_statements(&undo).await.unwrap();
            assert_eq!(conn.execute(select, 100).await.unwrap().rows, base);

            // A row of a self-join shows one row's key beside another row's
            // values: its delete matches neither.
            let joined = "select a.id, b.name from socode_edit_rows.parent a \
                          join socode_edit_rows.parent b on b.id = a.id + 1 order by a.id";
            let (_, pair) = conn.describe_result(joined, true).await;
            let pair = pair.unwrap();
            let shown = conn.execute(joined, 10).await.unwrap().rows;
            assert_eq!(shown[0], cells(&[Some("1"), Some("two")]));
            let missed = conn
                .write_statements(&[pair.delete_sql(&shown[0])])
                .await
                .unwrap_err();
            assert_eq!(missed.matched, Some(0));
            assert_eq!(conn.execute(select, 100).await.unwrap().rows, base);

            // A statement the server refuses takes the others with it.
            let refused = conn
                .write_statements(&[
                    target.insert_sql(&[(1, Some("kept?".into()))]),
                    target.insert_sql(&[(2, Some("ok".into()))]),
                ])
                .await
                .unwrap_err();
            assert_eq!((refused.at, refused.matched), (Some(1), None));
            assert!(
                refused.message.contains("null value"),
                "{}",
                refused.message
            );
            assert_eq!(conn.execute(select, 100).await.unwrap().rows, base);
            // A row that is gone matches nothing.
            conn.execute("delete from socode_edit_rows.parent where id = 2", 0)
                .await
                .unwrap();
            let gone = conn
                .write_statements(&[target.delete_sql(&base[1])])
                .await
                .unwrap_err();
            assert_eq!((gone.at, gone.matched), (Some(0), Some(0)));

            // Inside the user's transaction nothing is committed, and a
            // failed write leaves what the user did there.
            conn.execute("begin", 0).await.unwrap();
            conn.execute(
                "insert into socode_edit_rows.parent (name) values ('by hand')",
                0,
            )
            .await
            .unwrap();
            let refused = conn
                .write_statements(&[target.insert_sql(&[(2, Some("ok".into()))])])
                .await
                .unwrap_err();
            assert_eq!(refused.at, Some(0));
            let count = "select count(*) from socode_edit_rows.parent";
            assert_eq!(
                conn.execute(count, 5).await.unwrap().rows[0][0].as_deref(),
                Some("3")
            );
            let applied = conn
                .write_statements(&[target.insert_sql(&[(1, Some("submitted".into()))])])
                .await
                .unwrap();
            assert!(applied.in_transaction);
            conn.execute("rollback", 0).await.unwrap();
            assert_eq!(
                conn.execute(count, 5).await.unwrap().rows[0][0].as_deref(),
                Some("2")
            );

            conn.execute("drop schema socode_edit_rows cascade", 0)
                .await
                .unwrap();
        });
    }
}
