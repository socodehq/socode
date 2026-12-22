//! Editing a PostgreSQL result in place: the table its rows come from, and
//! the UPDATEs that write changed cells back.

use super::conn::{DbError, PgConnection};
use super::introspect::literal;
use tokio_postgres::types::Type;

const UNREAD: &str = "The result's table could not be read";

/// The table a result's rows can be written back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditTarget {
    pub schema: String,
    pub table: String,
    /// For each result column, the table column it shows.
    pub columns: Vec<Option<String>>,
    /// The result columns that hold the primary key.
    pub key: Vec<usize>,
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
    })
}

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A cell as an untyped literal, or NULL.
pub fn value(cell: Option<&str>) -> String {
    cell.map_or_else(|| "NULL".to_owned(), literal)
}

impl EditTarget {
    fn column(&self, ix: usize) -> String {
        quote_ident(self.columns[ix].as_deref().unwrap_or_default())
    }

    /// The UPDATE that writes `edit` and returns the row's table columns.
    /// It matches only while each changed column still holds its loaded
    /// value, which also catches a key from another row of a self-join.
    pub fn update_sql(&self, edit: &RowEdit) -> String {
        let set: Vec<String> = edit
            .changes
            .iter()
            .map(|(ix, cell)| format!("{} = {}", self.column(*ix), value(cell.as_deref())))
            .collect();
        let original = |ix: usize| value(edit.original[ix].as_deref());
        let key = self
            .key
            .iter()
            .map(|&ix| format!("{} = {}", self.column(ix), original(ix)));
        // The loaded value is what the type's output function wrote, as
        // format() does; a cast to text differs for some types (it drops
        // char(n)'s padding and adds inet's /32). A boolean is loaded as
        // the cast writes it.
        let unchanged = edit.changes.iter().map(|(ix, _)| {
            let column = self.column(*ix);
            match &edit.original[*ix] {
                Some(_) => format!(
                    "{} IN (format('%s', {column}), {column}::text)",
                    original(*ix)
                ),
                None => format!("{column} IS NOT DISTINCT FROM NULL"),
            }
        });
        let filter: Vec<String> = key.chain(unchanged).collect();
        let returning: Vec<String> = self
            .columns
            .iter()
            .flatten()
            .map(|c| quote_ident(c))
            .collect();
        format!(
            "UPDATE {}.{} SET {} WHERE {} RETURNING {}",
            quote_ident(&self.schema),
            quote_ident(&self.table),
            set.join(", "),
            filter.join(" AND "),
            returning.join(", ")
        )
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
        let key: Vec<String> = self
            .key
            .iter()
            .map(|&ix| {
                let name = self.columns[ix].as_deref().unwrap_or_default();
                format!(
                    "{name} = {}",
                    edit.original[ix].as_deref().unwrap_or("NULL")
                )
            })
            .collect();
        format!("Row {} ({})", edit.row + 1, key.join(", "))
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
        edit_target(origins, &shape)
    }

    /// Writes `edits` all or nothing: inside the user's open transaction
    /// under a savepoint, otherwise in a transaction of its own. Each must
    /// change exactly one row.
    pub async fn write_edits(
        &self,
        target: &EditTarget,
        edits: &[RowEdit],
    ) -> Result<Written, String> {
        let in_transaction = match self.execute("SAVEPOINT socode_edit", 0).await {
            Ok(_) => true,
            Err(error) if error.code.as_deref() == Some("25P01") => {
                self.execute("BEGIN", 0).await.map_err(|e| e.message)?;
                false
            }
            Err(error) => return Err(error.message),
        };
        let mut rows = Vec::new();
        let mut failure = None;
        for edit in edits {
            match self.execute(&target.update_sql(edit), 2).await {
                Ok(result) if result.rows.len() == 1 => {
                    let returned = result.rows.into_iter().next().unwrap_or_default();
                    rows.push((edit.row, target.patch(&edit.original, returned)));
                }
                Ok(result) => {
                    let matched = if result.rows.is_empty() {
                        "no row: it may have changed since it was loaded, \
                         or may not be the one the result shows"
                    } else {
                        "more than one row"
                    };
                    failure = Some(format!("{} matched {matched}", target.describe(edit)));
                }
                Err(DbError { message, .. }) => {
                    failure = Some(format!("{}: {message}", target.describe(edit)));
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
            return Err(format!("{failure}. Nothing was saved."));
        }
        ended.map_err(|e| e.message)?;
        Ok(Written {
            rows,
            in_transaction,
        })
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
}
