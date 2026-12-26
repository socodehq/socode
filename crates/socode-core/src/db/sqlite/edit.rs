//! Writing a SQLite result back: which table its columns come from, and the
//! literals that store a cell the way it was read.

use super::schema::{self, Column};
use super::{cell, error, starts_with, Seen, SqliteConnection};
use crate::db::conn::DbError;
use crate::db::edit::{
    Applied, ColumnMeta, Dialect, EditTarget, ForeignKey, Spread, TableMeta, WriteError,
};
use crate::db::lexer::{lex_for, Kind};
use crate::db::source::DbKind;
use rusqlite::types::ValueRef;
use rusqlite::Connection;

/// The key of a table that declares none.
pub(crate) const ROWID: &str = "rowid";

/// What a column makes of a value stored in it, from its declared type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Affinity {
    Text,
    /// INTEGER, REAL and NUMERIC: text that is a number becomes one.
    Number,
    /// Values stay as they are given.
    Blob,
}

/// https://sqlite.org/datatype3.html#determination_of_column_affinity, with
/// `ANY` as a STRICT table has it.
fn affinity(type_name: &str) -> Affinity {
    let name = type_name.to_uppercase();
    let has = |part: &str| name.contains(part);
    if has("INT") {
        Affinity::Number
    } else if has("CHAR") || has("CLOB") || has("TEXT") {
        Affinity::Text
    } else if name.trim().is_empty() || has("BLOB") || name == "ANY" {
        Affinity::Blob
    } else {
        Affinity::Number
    }
}

/// Whether `text` is a number written the way SQL (and [`cell`]) does;
/// `007` is a code someone typed.
pub(crate) fn looks_numeric(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let code = body.starts_with('0') && body[1..].starts_with(|c: char| c.is_ascii_digit());
    !code
        && body.starts_with(|c: char| c.is_ascii_digit())
        && body.ends_with(|c: char| c.is_ascii_digit())
        && (body.bytes()).all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-'))
        && text.parse::<f64>().is_ok()
}

/// `x'00ff'`.
pub(super) fn blob_literal(text: &str) -> bool {
    (text.strip_prefix("x'"))
        .and_then(|rest| rest.strip_suffix('\''))
        .is_some_and(|hex| hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A cell as a literal for a column declared `type_name`. Text columns take
/// text; elsewhere a number and a blob literal are what they look like, as
/// the grid shows them.
pub(crate) fn literal(cell: Option<&str>, type_name: &str) -> String {
    let Some(text) = cell else {
        return "NULL".into();
    };
    let bare = affinity(type_name) != Affinity::Text && (looks_numeric(text) || blob_literal(text));
    if bare {
        text.to_owned()
    } else {
        quoted(text)
    }
}

/// A stored value as the literal that stores it again.
pub(super) fn exact(value: ValueRef<'_>) -> String {
    match value {
        // The text may not be UTF-8, or end early in a literal at a NUL.
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => quoted(text),
            _ => format!("CAST({} AS TEXT)", super::blob(bytes)),
        },
        ValueRef::Null => "NULL".into(),
        other => cell(other, true, &mut Seen::default()).unwrap_or_else(|| "NULL".into()),
    }
}

/// Whether what a column's cells were would be lost by writing their text
/// back into a column of this affinity.
fn is_lossy(seen: Seen, affinity: Affinity) -> bool {
    seen.partial
        || match affinity {
            Affinity::Text => seen.blob,
            Affinity::Number => seen.text_like_number || seen.text_like_blob,
            Affinity::Blob => seen.text_like_number || seen.text_like_blob,
        }
}

/// The labels of a column that a check holds to a list: `mood IN ('a', 'b')`.
fn labels(checks: &[&str], column: &str) -> Vec<String> {
    checks
        .iter()
        .find_map(|check| {
            let tokens = lex_for(DbKind::Sqlite, check).tokens;
            let [name, is_in, open, list @ .., close] = tokens.as_slice() else {
                return None;
            };
            let names = name.text.trim_matches(['"', '`', '[', ']']);
            if !names.eq_ignore_ascii_case(column)
                || is_in.upper != "IN"
                || open.text != "("
                || close.text != ")"
            {
                return None;
            }
            (list.iter().enumerate())
                .filter(|(i, t)| i % 2 == 0 || t.text != ",")
                .map(|(i, t)| {
                    let text = t.text.strip_prefix('\'')?.strip_suffix('\'')?;
                    (i % 2 == 0 && t.kind == Kind::String).then(|| text.replace("''", "'"))
                })
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or_default()
}

/// The type names the grid and its editors know, by what a column holds.
fn base_type(type_name: &str) -> &'static str {
    let name = type_name.to_uppercase();
    match affinity(type_name) {
        _ if name.starts_with("JSON") => "json",
        Affinity::Text => "text",
        Affinity::Number => "numeric",
        Affinity::Blob if name.contains("BLOB") => "bytea",
        Affinity::Blob => "",
    }
}

fn column_meta(column: &Column, checks: &[&str], serial: bool) -> ColumnMeta {
    let mut labels = labels(checks, &column.name);
    if labels.is_empty() && column.type_name.to_uppercase().starts_with("BOOL") {
        labels = vec!["0".into(), "1".into()];
    }
    ColumnMeta {
        name: column.name.clone(),
        type_name: column.type_name.clone(),
        base_type: base_type(&column.type_name).into(),
        array: false,
        nullable: !column.not_null && column.key == 0,
        default: column.default.clone().filter(|_| !column.generated),
        generated: column.generated,
        identity: serial.then_some(false),
        labels,
    }
}

fn action(text: &str) -> Option<&'static str> {
    match text {
        "CASCADE" => Some("cascade"),
        "SET NULL" => Some("set null"),
        "SET DEFAULT" => Some("set default"),
        _ => None,
    }
}

fn table_meta(
    conn: &Connection,
    schema: &str,
    table: &str,
    columns: &[Column],
) -> Result<TableMeta, DbError> {
    let sql = schema::source_of(conn, schema, table)?.unwrap_or_default();
    let checks = schema::checks(&sql);
    let key = schema::key_columns(columns);
    // An `INTEGER PRIMARY KEY` is the rowid under another name: SQLite fills
    // it. In a WITHOUT ROWID table it does not.
    let without_rowid: bool = conn
        .query_row(
            "select wr from pragma_table_list where schema = ?1 and name = ?2",
            [schema, table],
            |r| r.get(0),
        )
        .unwrap_or(false);
    let serial = |c: &Column| {
        key.len() == 1 && c.key > 0 && !without_rowid && c.type_name.eq_ignore_ascii_case("integer")
    };
    let mut meta = TableMeta {
        columns: (columns.iter())
            .map(|c| column_meta(c, &checks, serial(c)))
            .collect(),
        ..TableMeta::default()
    };
    for key in schema::foreign_keys(conn, schema, table)? {
        if key.columns.len() == key.ref_columns.len() {
            meta.foreign_keys.push(ForeignKey {
                name: key.columns.join(", "),
                columns: key.columns,
                schema: schema.to_owned(),
                table: key.table,
                ref_columns: key.ref_columns,
            });
        }
    }
    let enforced = conn
        .query_row("pragma foreign_keys", [], |r| r.get::<_, bool>(0))
        .unwrap_or(false);
    if enforced {
        for (from, key) in schema::references(conn, schema, table)? {
            let (on_delete, on_update) = (action(&key.on_delete), action(&key.on_update));
            if on_delete.is_some() || on_update.is_some() {
                meta.spreads.push(Spread {
                    schema: schema.to_owned(),
                    table: from,
                    columns: key.ref_columns,
                    on_delete,
                    on_update,
                });
            }
        }
    }
    Ok(meta)
}

/// Where the rows of `sql` can be written back to; `seen` is what its
/// columns held.
fn target(conn: &Connection, sql: &str, seen: &[Seen]) -> Result<EditTarget, &'static str> {
    const UNREAD: &str = "The result's table could not be read";
    // SQLite gives a compound query the first part's columns for every row.
    let compound =
        |t: &crate::db::lexer::Token| matches!(t.upper.as_str(), "UNION" | "INTERSECT" | "EXCEPT");
    if lex_for(DbKind::Sqlite, sql).tokens.iter().any(compound) {
        return Err("The rows of a UNION, INTERSECT or EXCEPT cannot be edited");
    }
    if !starts_with(sql, &["SELECT", "WITH", "VALUES"]) {
        return Err("Only the rows of a SELECT can be edited");
    }
    let statement = conn.prepare(sql).map_err(|_| UNREAD)?;
    let origins: Vec<Option<(String, String, String)>> = (statement.columns_with_metadata().iter())
        .map(|c| {
            Some((
                c.database_name()?.to_owned(),
                c.table_name()?.to_owned(),
                c.origin_name()?.to_owned(),
            ))
        })
        .collect();
    drop(statement);
    let (schema, table, _) = (origins.iter().flatten().next())
        .cloned()
        .ok_or("No column is from a table")?;
    let mut names: Vec<&str> = Vec::new();
    for (s, t, name) in origins.iter().flatten() {
        if (s, t) != (&schema, &table) {
            return Err("Columns come from more than one table");
        }
        if names.contains(&name.as_str()) {
            return Err("A table column appears more than once");
        }
        names.push(name);
    }
    let mut columns = schema::columns(conn, &schema, &table).map_err(|_| UNREAD)?;
    let position = |name: &str| {
        (origins.iter()).position(|o| o.as_ref().is_some_and(|(_, _, column)| column == name))
    };
    let declared = schema::key_columns(&columns);
    let key: Vec<usize> = if declared.is_empty() {
        // Without a key the rowid tells rows apart, when the result has it
        // and no column took its name.
        let at = position(ROWID).ok_or("The table has no primary key: select rowid as well")?;
        if columns.iter().any(|c| c.name.eq_ignore_ascii_case(ROWID)) {
            return Err("The table has no primary key");
        }
        vec![at]
    } else {
        (declared.iter().map(|c| position(&c.name)))
            .collect::<Option<Vec<_>>>()
            .ok_or("No primary key in the result")?
    };
    let mut meta = table_meta(conn, &schema, &table, &columns).unwrap_or_default();
    if schema::key_columns(&columns).is_empty() {
        columns.push(Column {
            name: ROWID.into(),
            type_name: "INTEGER".into(),
            not_null: true,
            default: None,
            key: 0,
            generated: false,
        });
        meta.columns
            .extend(columns.last().map(|c| column_meta(c, &[], true)));
    }
    let locked: Vec<usize> = (origins.iter().enumerate())
        .filter_map(|(ix, origin)| {
            let (_, _, name) = origin.as_ref()?;
            let column = columns.iter().find(|c| &c.name == name)?;
            let seen = seen.get(ix).copied().unwrap_or_default();
            is_lossy(seen, affinity(&column.type_name)).then_some(ix)
        })
        .collect();
    if key.iter().any(|ix| locked.contains(ix)) {
        return Err("The primary key holds values the grid does not show exactly");
    }
    Ok(EditTarget {
        schema,
        table,
        columns: (origins.into_iter())
            .map(|origin| origin.map(|(_, _, name)| name))
            .collect(),
        key,
        meta,
        dialect: Dialect::Sqlite,
        locked,
    })
}

type Row = (Vec<String>, Vec<Option<String>>, Vec<String>);

/// Runs one write and gives back the row it returned, and how many it changed.
fn write(conn: &Connection, sql: &str) -> rusqlite::Result<(usize, Option<Row>)> {
    let mut statement = conn.prepare(sql)?;
    let columns: Vec<String> = (statement.column_names().into_iter())
        .map(str::to_owned)
        .collect();
    let width = columns.len();
    let mut rows = statement.query([])?;
    let (mut count, mut first) = (0, None);
    while let Some(row) = rows.next()? {
        count += 1;
        if count == 1 {
            let (mut cells, mut literals) = (Vec::new(), Vec::new());
            for i in 0..width {
                let value = row.get_ref(i)?;
                cells.push(cell(value, false, &mut Seen::default()));
                literals.push(exact(value));
            }
            first = Some((cells, literals));
        }
    }
    Ok((
        count,
        first.map(|(cells, literals)| (columns, cells, literals)),
    ))
}

fn write_all(conn: &Connection, statements: &[String]) -> Result<Applied, WriteError> {
    let failed = |at: Option<usize>, e: &rusqlite::Error| {
        let e = error(e);
        WriteError {
            at,
            message: e.message,
            detail: e.detail,
            hint: e.hint,
            ..WriteError::default()
        }
    };
    let in_transaction = !conn.is_autocommit();
    let begin = if in_transaction {
        "SAVEPOINT socode_edit"
    } else {
        "BEGIN IMMEDIATE"
    };
    conn.execute_batch(begin).map_err(|e| failed(None, &e))?;
    let mut applied = Applied {
        in_transaction,
        ..Applied::default()
    };
    let mut failure = None;
    for (at, sql) in statements.iter().enumerate() {
        match write(conn, sql) {
            Ok((1, Some((columns, cells, literals)))) => {
                applied.rows.push((columns, cells));
                applied.literals.push(literals);
            }
            Ok((count, _)) => {
                failure = Some(WriteError {
                    at: Some(at),
                    matched: Some(count.min(2)),
                    ..WriteError::default()
                });
            }
            Err(e) => failure = Some(failed(Some(at), &e)),
        }
        if failure.is_some() {
            break;
        }
    }
    if failure.is_none() {
        let end = if in_transaction {
            "RELEASE socode_edit"
        } else {
            "COMMIT"
        };
        match conn.execute_batch(end) {
            Ok(()) => return Ok(applied),
            // A deferred foreign key is checked here, and the transaction
            // stays open when it does not hold.
            Err(e) => failure = Some(failed(None, &e)),
        }
    }
    let undo = if in_transaction {
        "ROLLBACK TO socode_edit; RELEASE socode_edit"
    } else {
        "ROLLBACK"
    };
    // Some errors have rolled it back already, and then this one fails.
    let _ = conn.execute_batch(undo);
    Err(failure.unwrap_or_default())
}

impl SqliteConnection {
    /// The table the rows of `statement`, which ran last, are written back to.
    pub async fn edit_target(&self, statement: &str) -> Result<EditTarget, &'static str> {
        let seen = (self.shown.lock().ok())
            .and_then(|mut shown| shown.take())
            .filter(|shown| shown.statement == statement)
            .ok_or("Run the statement again to edit its rows")?;
        self.with(move |conn| Ok(target(conn, &seen.statement, &seen.columns)))
            .await
            .unwrap_or(Err("The result's table could not be read"))
    }

    /// Runs `statements` all or nothing: under a savepoint inside the user's
    /// open transaction, otherwise in a transaction of its own.
    pub async fn write_statements(&self, statements: &[String]) -> Result<Applied, WriteError> {
        let statements = statements.to_vec();
        self.run(move |conn| Ok(write_all(conn, &statements)))
            .await
            .unwrap_or_else(|e| {
                Err(WriteError {
                    message: e.message,
                    ..WriteError::default()
                })
            })
    }
}
