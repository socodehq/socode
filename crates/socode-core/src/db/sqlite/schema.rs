//! The object tree of a SQLite file, from `sqlite_schema` and the pragmas.

use super::{error, SqliteConnection};
use crate::db::conn::DbError;
use crate::db::edit::quote_ident;
use crate::db::introspect::{
    CatalogEntry, ColumnInfo, ConstraintInfo, IndexInfo, TableDetails, TableInfo, TableKind,
    TriggerInfo,
};
use crate::db::lexer::{lex_for, Kind};
use crate::db::source::DbKind;
use rusqlite::Connection;

/// Rows are counted for the tree while the file is no larger than this;
/// `count(*)` reads the whole table.
const COUNTED_BYTES: i64 = 64 * 1024 * 1024;

/// A column as `table_xinfo` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Column {
    pub name: String,
    pub type_name: String,
    pub not_null: bool,
    pub default: Option<String>,
    /// Its place in the primary key, from 1; 0 is not in it.
    pub key: i64,
    pub generated: bool,
}

pub(super) struct ForeignKeyInfo {
    pub table: String,
    pub columns: Vec<String>,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

/// Every row of `sql`, bound to `params`, through `map`.
pub(super) fn all<T>(
    conn: &Connection,
    sql: &str,
    params: &[&str],
    map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, DbError> {
    let mut statement = conn.prepare(sql).map_err(|e| error(&e))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(params), map)
        .and_then(Iterator::collect);
    rows.map_err(|e| error(&e))
}

pub(super) fn columns(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<Column>, DbError> {
    all(
        conn,
        "select name, type, \"notnull\", dflt_value, pk, hidden \
         from pragma_table_xinfo(?1, ?2) where hidden <> 1 order by cid",
        &[table, schema],
        |r| {
            let hidden: i64 = r.get(5)?;
            let type_name: String = r.get(1)?;
            // A generated column's type is given with these words after it.
            let declared = match type_name.to_uppercase().rfind("GENERATED ALWAYS") {
                Some(at) if hidden > 1 => type_name[..at].trim_end().to_owned(),
                _ => type_name,
            };
            Ok(Column {
                name: r.get(0)?,
                type_name: declared,
                not_null: r.get(2)?,
                default: r.get(3)?,
                key: r.get(4)?,
                generated: hidden > 1,
            })
        },
    )
}

/// The table's primary key columns, in the key's order.
pub(super) fn key_columns(columns: &[Column]) -> Vec<&Column> {
    let mut key: Vec<&Column> = columns.iter().filter(|c| c.key > 0).collect();
    key.sort_by_key(|c| c.key);
    key
}

pub(super) fn foreign_keys(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<ForeignKeyInfo>, DbError> {
    let rows = all(
        conn,
        "select id, \"table\", \"from\", \"to\", on_update, on_delete \
         from pragma_foreign_key_list(?1, ?2) order by id desc, seq",
        &[table, schema],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        },
    )?;
    let mut out: Vec<(i64, ForeignKeyInfo)> = Vec::new();
    for (id, table, from, to, on_update, on_delete) in rows {
        if out.last().is_none_or(|(last, _)| *last != id) {
            out.push((
                id,
                ForeignKeyInfo {
                    table,
                    columns: Vec::new(),
                    ref_columns: Vec::new(),
                    on_update,
                    on_delete,
                },
            ));
        }
        let Some((_, key)) = out.last_mut() else {
            continue;
        };
        key.columns.push(from);
        key.ref_columns.extend(to);
    }
    for (_, key) in &mut out {
        // The key may be written in another case than the table it names, and
        // without columns it refers to that table's primary key.
        if let Some(name) = stored_name(conn, schema, &key.table)? {
            key.table = name;
        }
        if key.ref_columns.is_empty() {
            let columns = columns(conn, schema, &key.table)?;
            key.ref_columns = (key_columns(&columns).iter())
                .map(|c| c.name.clone())
                .collect();
        }
    }
    Ok(out.into_iter().map(|(_, key)| key).collect())
}

/// The foreign keys of the schema's other tables that refer to `table`.
pub(super) fn references(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<(String, ForeignKeyInfo)>, DbError> {
    let from = all(
        conn,
        &format!(
            "select distinct m.name from {}.sqlite_schema m, \
             pragma_foreign_key_list(m.name, ?2) f \
             where m.type = 'table' and lower(f.\"table\") = lower(?1) order by m.name",
            quote_ident(schema)
        ),
        &[table, schema],
        |r| r.get::<_, String>(0),
    )?;
    let mut out = Vec::new();
    for name in from {
        for key in foreign_keys(conn, schema, &name)? {
            if key.table.eq_ignore_ascii_case(table) {
                out.push((name.clone(), key));
            }
        }
    }
    Ok(out)
}

/// `name` as the schema has it, which compares names without case.
fn stored_name(conn: &Connection, schema: &str, name: &str) -> Result<Option<String>, DbError> {
    let found = all(
        conn,
        &format!(
            "select name from {}.sqlite_schema \
             where type in ('table', 'view') and lower(name) = lower(?1)",
            quote_ident(schema)
        ),
        &[name],
        |r| r.get(0),
    )?;
    Ok(found.into_iter().next())
}

/// The statement that made the object, as it was typed.
pub(super) fn source_of(
    conn: &Connection,
    schema: &str,
    name: &str,
) -> Result<Option<String>, DbError> {
    let found = all(
        conn,
        &format!(
            "select sql from {}.sqlite_schema where type in ('table', 'view') and name = ?1",
            quote_ident(schema)
        ),
        &[name],
        |r| r.get::<_, Option<String>>(0),
    )?;
    Ok(found.into_iter().next().flatten())
}

/// The expressions of the `CHECK (…)` constraints in a `CREATE TABLE`.
pub(super) fn checks(sql: &str) -> Vec<&str> {
    let tokens = lex_for(DbKind::Sqlite, sql).tokens;
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if tokens[i].upper != "CHECK" || tokens[i + 1].text != "(" {
            i += 1;
            continue;
        }
        let mut depth = 0;
        let close = tokens[i + 1..].iter().position(|t| {
            if t.kind == Kind::Punct {
                match t.text.as_str() {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
            }
            depth == 0
        });
        let Some(close) = close.map(|n| i + 1 + n) else {
            break;
        };
        out.push(sql[tokens[i + 1].to..tokens[close].from].trim());
        i = close + 1;
    }
    out
}

/// `(a, b) REFERENCES t(x, y) ON DELETE CASCADE`.
fn definition(key: &ForeignKeyInfo) -> String {
    let list = |names: &[String]| {
        (names.iter().map(|n| quote(n)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = format!(
        "FOREIGN KEY ({}) REFERENCES {}({})",
        list(&key.columns),
        quote(&key.table),
        list(&key.ref_columns)
    );
    for (when, action) in [("UPDATE", &key.on_update), ("DELETE", &key.on_delete)] {
        if action != "NO ACTION" {
            out.push_str(&format!(" ON {when} {action}"));
        }
    }
    out
}

fn quote(name: &str) -> String {
    crate::db::introspect::quote(name)
}

fn tables(conn: &Connection, schema: &str) -> Result<Vec<TableInfo>, DbError> {
    let listed = all(
        conn,
        "select name, type, wr, strict from pragma_table_list \
         where schema = ?1 and type <> 'shadow' and name not like 'sqlite\\_%' escape '\\' \
         order by name",
        &[schema],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, bool>(3)?,
            ))
        },
    )?;
    let estimates: std::collections::HashMap<String, u64> = all(
        conn,
        // `stat` starts with the number of rows.
        &format!(
            "select tbl, max(cast(stat as integer)) from {}.sqlite_stat1 group by tbl",
            quote_ident(schema)
        ),
        &[],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64)),
    )
    // Only a file that was analyzed has it.
    .unwrap_or_default()
    .into_iter()
    .collect();
    let bytes: i64 = conn
        .query_row(
            "select c.page_count * s.page_size \
             from pragma_page_count(?1) c, pragma_page_size(?1) s",
            [schema],
            |r| r.get(0),
        )
        .unwrap_or(i64::MAX);
    Ok((listed.into_iter())
        .map(|(name, kind, without_rowid, strict)| {
            let view = kind == "view";
            let counted = || {
                let count = format!(
                    "select count(*) from {}.{}",
                    quote_ident(schema),
                    quote_ident(&name)
                );
                conn.query_row(&count, [], |r| r.get::<_, i64>(0))
                    .ok()
                    .map(|n| n.max(0) as u64)
            };
            let estimated_rows = if view || kind == "virtual" {
                None
            } else if bytes <= COUNTED_BYTES {
                counted()
            } else {
                estimates.get(&name).copied()
            };
            let notes: Vec<&str> = [
                (kind == "virtual").then_some("virtual"),
                strict.then_some("strict"),
                without_rowid.then_some("without rowid"),
            ]
            .into_iter()
            .flatten()
            .collect();
            TableInfo {
                kind: if view {
                    TableKind::View
                } else {
                    TableKind::Table
                },
                estimated_rows,
                comment: (!notes.is_empty()).then(|| notes.join(", ")),
                name,
            }
        })
        .collect())
}

fn details(conn: &Connection, schema: &str, table: &str) -> Result<TableDetails, DbError> {
    let mut constraints = Vec::new();
    let columns = columns(conn, schema, table)?;
    let list = |names: &[String]| {
        (names.iter().map(|n| quote(n)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let key: Vec<String> = (key_columns(&columns).iter())
        .map(|c| c.name.clone())
        .collect();
    if !key.is_empty() {
        constraints.push(ConstraintInfo {
            name: "primary key".into(),
            kind: 'p',
            definition: format!("PRIMARY KEY ({})", list(&key)),
        });
    }
    let found = all(
        conn,
        &format!(
            "select i.name, i.\"unique\", i.origin, m.sql \
             from pragma_index_list(?1, ?2) i \
             left join {}.sqlite_schema m on m.type = 'index' and m.name = i.name \
             order by i.origin = 'pk' desc, i.name",
            quote_ident(schema)
        ),
        &[table, schema],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        },
    )?;
    let mut indexes = Vec::new();
    for (name, unique, origin, sql) in found {
        let definition = match sql {
            Some(sql) => sql,
            None => {
                // An index a constraint made has no statement of its own.
                let names = all(
                    conn,
                    "select name from pragma_index_info(?1, ?2) order by seqno",
                    &[&name, schema],
                    |r| r.get::<_, Option<String>>(0),
                )?;
                let names: Vec<String> = names.into_iter().flatten().collect();
                if origin == "u" {
                    constraints.push(ConstraintInfo {
                        name: name.clone(),
                        kind: 'u',
                        definition: format!("UNIQUE ({})", list(&names)),
                    });
                }
                format!("({})", list(&names))
            }
        };
        indexes.push(IndexInfo {
            primary: origin == "pk",
            name,
            definition,
            unique,
        });
    }
    for key in foreign_keys(conn, schema, table)? {
        constraints.push(ConstraintInfo {
            name: key.columns.join(", "),
            kind: 'f',
            definition: definition(&key),
        });
    }
    let sql = source_of(conn, schema, table)?.unwrap_or_default();
    for (i, check) in checks(&sql).into_iter().enumerate() {
        constraints.push(ConstraintInfo {
            name: format!("check {}", i + 1),
            kind: 'c',
            definition: format!("CHECK ({check})"),
        });
    }
    let triggers = all(
        conn,
        &format!(
            "select name, sql from {}.sqlite_schema \
             where type = 'trigger' and lower(tbl_name) = lower(?1) order by name",
            quote_ident(schema)
        ),
        &[table],
        |r| {
            Ok(TriggerInfo {
                name: r.get(0)?,
                definition: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            })
        },
    )?;
    Ok(TableDetails {
        indexes,
        constraints,
        referenced_by: (references(conn, schema, table)?.into_iter())
            .map(|(from, key)| (from, definition(&key)))
            .collect(),
        triggers,
    })
}

fn schemas(conn: &Connection, system: bool) -> Result<Vec<String>, DbError> {
    let names = all(
        conn,
        "select name from pragma_database_list order by seq",
        &[],
        |r| r.get::<_, String>(0),
    )?;
    Ok((names.into_iter())
        .filter(|name| {
            name != "temp"
                || system
                || conn
                    .query_row("select count(*) from temp.sqlite_schema", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .is_ok_and(|n| n > 0)
        })
        .collect())
}

impl SqliteConnection {
    /// `main` and the attached files; `temp` when something is in it.
    pub async fn schemas(&self, system: bool) -> Result<Vec<String>, DbError> {
        self.with(move |conn| schemas(conn, system)).await
    }

    pub async fn tables(&self, schema: &str) -> Result<Vec<TableInfo>, DbError> {
        let schema = schema.to_owned();
        self.with(move |conn| tables(conn, &schema)).await
    }

    pub async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, DbError> {
        let (schema, table) = (schema.to_owned(), table.to_owned());
        self.with(move |conn| {
            Ok((columns(conn, &schema, &table)?.into_iter())
                .map(|c| ColumnInfo {
                    nullable: !c.not_null && c.key == 0,
                    primary_key: c.key > 0,
                    default: if c.generated {
                        Some("generated".into())
                    } else {
                        c.default
                    },
                    name: c.name,
                    type_name: c.type_name,
                })
                .collect())
        })
        .await
    }

    /// Indexes, constraints, the keys that refer to the table, and triggers.
    pub async fn table_details(&self, schema: &str, table: &str) -> Result<TableDetails, DbError> {
        let (schema, table) = (schema.to_owned(), table.to_owned());
        self.with(move |conn| details(conn, &schema, &table)).await
    }

    /// The statements that made the table or view, its indexes and triggers.
    pub async fn ddl(&self, schema: &str, table: &str) -> Result<String, DbError> {
        let (schema, table) = (schema.to_owned(), table.to_owned());
        self.with(move |conn| {
            let statements = all(
                conn,
                &format!(
                    "select sql from {}.sqlite_schema \
                     where sql is not null and lower(tbl_name) = lower(?1) \
                     order by case type when 'table' then 0 when 'view' then 0 \
                              when 'index' then 1 else 2 end, name",
                    quote_ident(&schema)
                ),
                &[&table],
                |r| r.get::<_, String>(0),
            )?;
            if statements.is_empty() {
                return Err(DbError::plain(format!("{schema}.{table} not found")));
            }
            Ok(statements.join(";\n\n") + ";\n")
        })
        .await
    }

    /// Every column of every table and view, for completion.
    pub async fn catalog(&self) -> Result<Vec<CatalogEntry>, DbError> {
        self.with(|conn| {
            let mut out = Vec::new();
            for schema in schemas(conn, false)? {
                let relations = all(
                    conn,
                    "select name, type from pragma_table_list where schema = ?1 \
                     and type <> 'shadow' and name not like 'sqlite\\_%' escape '\\' order by name",
                    &[&schema],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )?;
                for (table, kind) in relations {
                    // A view of a table that is gone still has its name.
                    for column in columns(conn, &schema, &table).unwrap_or_default() {
                        out.push(CatalogEntry {
                            schema: schema.clone(),
                            table: table.clone(),
                            kind: if kind == "view" {
                                TableKind::View
                            } else {
                                TableKind::Table
                            },
                            column: column.name,
                            type_name: column.type_name,
                        });
                    }
                }
            }
            Ok(out)
        })
        .await
    }
}
