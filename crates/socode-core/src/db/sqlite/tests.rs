use super::*;
use crate::db::conn::Connection;
use crate::db::edit::{EditTarget, Editor, RowEdit};
use crate::db::runtime::runtime;

struct File {
    _dir: tempfile::TempDir,
    source: DataSource,
}

/// A database file `sql` made.
fn file(sql: &str) -> File {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(sql).unwrap();
    let mut source = DataSource::new_of(DbKind::Sqlite, "shop");
    source.database = path.to_string_lossy().into_owned();
    source.read_only = false;
    File { _dir: dir, source }
}

async fn open(file: &File) -> SqliteConnection {
    SqliteConnection::connect(&file.source).await.unwrap()
}

const SHOP: &str = "
    create table customers (id integer primary key, name text not null, vip boolean);
    create table orders (
        id integer primary key,
        customer_id integer not null references customers(id) on delete cascade,
        status text default 'new' check (status in ('new', 'sent', 'it''s late')),
        total real,
        doubled real generated always as (total * 2) stored,
        note
    );
    create index orders_status on orders (status) where total > 0;
    create view open_orders as select id, status from orders where status = 'new';
    create trigger touch after update on orders begin select 1; end;
    create table log (line text);
    insert into customers values (1, 'Ada', 1), (2, 'Bob', 0);
    insert into orders (id, customer_id, status, total, note)
        values (1, 1, 'new', 2.0, null), (2, 1, 'sent', 3.5, x'00ff'), (3, 2, 'new', null, 'hi');
    insert into log values ('a'), ('b');
";

fn row(cells: &[Option<&str>]) -> Vec<Option<String>> {
    cells.iter().map(|c| c.map(str::to_owned)).collect()
}

async fn load(conn: &SqliteConnection, sql: &str) -> (QueryResult, EditTarget) {
    let result = conn.execute(sql, 100).await.unwrap();
    let target = conn.edit_target(sql).await.unwrap();
    (result, target)
}

async fn refused(conn: &SqliteConnection, sql: &str) -> &'static str {
    conn.execute(sql, 100).await.unwrap();
    conn.edit_target(sql).await.unwrap_err()
}

#[test]
fn a_path_is_read_in_the_forms_people_paste() {
    let mut source = DataSource::new_of(DbKind::Sqlite, "x");
    for (text, path) in [
        ("/tmp/a.db", "/tmp/a.db"),
        (" /tmp/a b.db ", "/tmp/a b.db"),
        ("sqlite:///tmp/a.db", "/tmp/a.db"),
        ("file:/tmp/a.db?mode=ro", "/tmp/a.db"),
    ] {
        source.database = text.into();
        assert_eq!(file_path(&source), PathBuf::from(path), "{text}");
    }
    source.database = "~/a.db".into();
    assert!(file_path(&source).is_absolute());
}

#[test]
fn opening_never_makes_a_file_and_says_what_is_wrong() {
    runtime().block_on(async {
        let mut f = file(SHOP);
        let path = file_path(&f.source);
        let mut fails = async |database: String| {
            f.source.database = database;
            SqliteConnection::connect(&f.source).await.err().unwrap()
        };
        let missing = path.with_file_name("missing.db");
        let error = fails(missing.to_string_lossy().into()).await;
        assert!(error.message.contains("There is no file at"), "{error:?}");
        assert!(!missing.exists());
        let error = fails(path.parent().unwrap().to_string_lossy().into()).await;
        assert!(error.message.contains("is a folder"), "{error:?}");
        assert_eq!(fails(String::new()).await.message, "Choose a SQLite file");
        let text = path.with_file_name("notes.txt");
        std::fs::write(&text, "not a database at all, only some text ".repeat(40)).unwrap();
        let error = fails(text.to_string_lossy().into()).await;
        assert!(error.hint.unwrap().contains("not a SQLite database"));
    });
}

#[test]
fn values_read_as_sql_writes_them() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        let result = conn
            .execute("select 1, 2.0, 'x', null, x'00ff', 1e300, 9e999;", 10)
            .await
            .unwrap();
        assert_eq!(
            result.rows[0],
            row(&[
                Some("1"),
                Some("2.0"),
                Some("x"),
                None,
                Some("x'00ff'"),
                Some("1e300"),
                Some("9e999")
            ])
        );
        let result = conn.execute("select * from orders", 2).await.unwrap();
        assert!(result.has_more);
        assert_eq!(result.rows.len(), 2);
        let result = conn
            .execute("update orders set note = 1 where id < 3", 10)
            .await
            .unwrap();
        assert_eq!(result.affected, Some(2));
        let result = conn.execute("create table t2 (a)", 10).await.unwrap();
        assert_eq!(result.affected, None);
        let result = conn.execute("-- nothing here", 10).await.unwrap();
        assert!(result.columns.is_empty());
        let error = conn.execute("select * frm orders", 10).await.unwrap_err();
        assert!(error.position.is_some(), "{error:?}");
        let error = conn.execute("select 1; select 2", 10).await.unwrap_err();
        assert!(error.message.contains("one statement"), "{error:?}");
        let version = conn.version().await.unwrap();
        assert!(version.starts_with("SQLite 3."), "{version}");
    });
}

#[test]
fn a_read_only_source_changes_nothing() {
    runtime().block_on(async {
        let mut f = file(SHOP);
        f.source.read_only = true;
        let conn = open(&f).await;
        let copy = file_path(&f.source).with_file_name("copy.db");
        for sql in [
            "delete from orders",
            "with x as (select 1) insert into log select * from x",
            "create table t (a)",
            "create temp table t (a)",
            "vacuum",
            &format!("vacuum into '{}'", copy.display()),
        ] {
            let error = conn.execute(sql, 10).await.unwrap_err();
            assert!(error.message.contains("read-only"), "{sql}: {error:?}");
        }
        assert!(!copy.exists());
        // Turning the pragma off does not open the file for writing.
        let _ = conn.execute("pragma query_only = off", 10).await;
        assert!(conn.execute("pragma user_version = 7", 10).await.is_err());
        assert!(conn.execute("delete from orders", 10).await.is_err());
        let count = conn
            .execute("select count(*) from orders", 10)
            .await
            .unwrap();
        assert_eq!(count.rows[0][0].as_deref(), Some("3"));
    });
}

#[test]
fn a_long_statement_is_cancelled_or_timed_out() {
    const FOREVER: &str = "with recursive n(i) as (select 1 union all select i + 1 from n) \
                           select count(*) from n";
    runtime().block_on(async {
        let mut f = file(SHOP);
        let conn = Arc::new(open(&f).await);
        let running = conn.clone();
        let task = tokio::spawn(async move { running.execute(FOREVER, 10).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        conn.cancel();
        let error = task.await.unwrap().unwrap_err();
        assert!(error.cancelled, "{error:?}");
        assert!(conn.execute("select 1", 1).await.is_ok(), "usable again");

        f.source.statement_timeout_ms = Some(50);
        let conn = open(&f).await;
        let error = conn.execute(FOREVER, 10).await.unwrap_err();
        assert!(
            !error.cancelled && error.message.contains("50 ms"),
            "{error:?}"
        );
        assert!(conn.execute("select 1", 1).await.is_ok());
    });
}

#[test]
fn the_tree_shows_tables_keys_indexes_and_triggers() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        assert_eq!(conn.schemas(false).await.unwrap(), ["main"]);
        let names: Vec<String> = (conn.tables("main").await.unwrap().into_iter())
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["customers", "log", "open_orders", "orders"]);
        let columns = conn.columns("main", "orders").await.unwrap();
        assert!(columns[0].primary_key);
        assert!(
            columns.iter().any(|c| c.name == "doubled"),
            "generated ones show"
        );
        let details = conn.table_details("main", "orders").await.unwrap();
        assert!(details.indexes.iter().any(|i| i.name == "orders_status"));
        assert!(details.triggers.iter().any(|t| t.name == "touch"));
        assert!(details.constraints.iter().any(|c| c.kind == 'c'));
        let foreign = details.constraints.iter().find(|c| c.kind == 'f').unwrap();
        assert!(foreign.definition.contains("customers"), "{foreign:?}");
        let customers = conn.table_details("main", "customers").await.unwrap();
        assert!(customers
            .referenced_by
            .iter()
            .any(|(t, _)| t.contains("orders")));
        let ddl = conn.ddl("main", "orders").await.unwrap();
        assert!(ddl.contains("CREATE TABLE") || ddl.contains("create table"));
        assert!(
            ddl.contains("CREATE TRIGGER") && ddl.contains("CREATE INDEX"),
            "{ddl}"
        );
        assert!(conn.ddl("main", "nope").await.is_err());
        let catalog = conn.catalog().await.unwrap();
        assert!(catalog
            .iter()
            .any(|e| e.table == "open_orders" && e.column == "status"));
    });
}

#[test]
fn cells_are_edited_and_an_undo_puts_them_back() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        let sql = "select * from orders order by id";
        let (result, target) = load(&conn, sql).await;
        assert_eq!(target.name(), "\"main\".\"orders\"");
        assert_eq!(target.key, [0]);
        assert_eq!(
            target.editor(2),
            Editor::Enum(vec!["new".into(), "sent".into(), "it's late".into()])
        );
        assert!(!target.writable(4), "generated");
        assert_eq!(target.foreign_key(1).unwrap().table, "customers");
        let edit = RowEdit {
            row: 0,
            original: result.rows[0].clone(),
            changes: vec![(2, Some("it's late".into())), (3, Some("4".into()))],
        };
        let applied = conn
            .write_statements(&[target.update_sql(&edit)])
            .await
            .unwrap();
        let after = target.patch(&result.rows[0], applied.rows[0].1.clone());
        // The total is a real again, and the generated column followed it.
        assert_eq!(
            after,
            row(&[
                Some("1"),
                Some("1"),
                Some("it's late"),
                Some("4.0"),
                Some("8.0"),
                None
            ])
        );
        // The row no longer holds what the edit was made on.
        let stale = conn.write_statements(&[target.update_sql(&edit)]).await;
        assert_eq!(stale.unwrap_err().matched, Some(0));
        conn.write_statements(&[target.undo_update_sql(&edit, &after)])
            .await
            .unwrap();
        assert_eq!(conn.execute(sql, 10).await.unwrap().rows, result.rows);
    });
}

#[test]
fn a_failing_statement_leaves_nothing_written() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        let (result, target) = load(&conn, "select * from orders order by id").await;
        let change = |at: usize, cell: &str| {
            target.update_sql(&RowEdit {
                row: at,
                original: result.rows[at].clone(),
                changes: vec![(2, Some(cell.into()))],
            })
        };
        let error = conn
            .write_statements(&[change(0, "sent"), change(1, "nonsense")])
            .await
            .unwrap_err();
        assert_eq!(error.at, Some(1));
        assert!(error.message.contains("CHECK"), "{error:?}");
        assert_eq!(error.outcome(), "Nothing was saved.");
        let sql = "select * from orders order by id";
        assert_eq!(conn.execute(sql, 10).await.unwrap().rows, result.rows);

        // Inside the user's transaction only the edit is taken back.
        conn.execute("begin", 0).await.unwrap();
        conn.execute("delete from log", 0).await.unwrap();
        assert!(conn
            .write_statements(&[change(1, "nonsense")])
            .await
            .is_err());
        let applied = conn.write_statements(&[change(0, "sent")]).await.unwrap();
        assert!(applied.in_transaction);
        conn.execute("rollback", 0).await.unwrap();
        assert_eq!(conn.execute(sql, 10).await.unwrap().rows, result.rows);
        let log = conn.execute("select count(*) from log", 1).await.unwrap();
        assert_eq!(log.rows[0][0].as_deref(), Some("2"));
    });
}

#[test]
fn rows_are_added_and_deleted_and_a_deleted_blob_comes_back() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        let (result, target) = load(&conn, "select * from orders order by id").await;
        target.can_add().unwrap();
        let insert = target.insert_sql(&[(1, Some("2".into())), (5, Some("007".into()))]);
        let applied = conn.write_statements(&[insert]).await.unwrap();
        let added = &applied.rows[0].1;
        assert_eq!(added[0].as_deref(), Some("4"), "SQLite gave the key");
        assert_eq!(added[2].as_deref(), Some("new"), "and the default");
        assert_eq!(added[5].as_deref(), Some("007"));
        conn.write_statements(&[target.undo_insert_sql(added)])
            .await
            .unwrap();

        let applied = conn
            .write_statements(&[target.delete_sql(&result.rows[1])])
            .await
            .unwrap();
        let (columns, cells) = &applied.rows[0];
        let back = target.undo_delete_sql(columns, cells, applied.literals.first());
        conn.write_statements(&[back]).await.unwrap();
        let again = conn
            .execute("select typeof(note), * from orders where id = 2", 1)
            .await
            .unwrap();
        assert_eq!(again.rows[0][0].as_deref(), Some("blob"));
        assert_eq!(again.rows[0][1..], result.rows[1]);
    });
}

#[test]
fn a_foreign_key_leads_to_its_row_and_deletes_are_warned_of() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        let (result, orders) = load(&conn, "select * from orders order by id").await;
        let key = orders.foreign_key(1).unwrap().clone();
        let sql = orders.referenced_sql(&key, &result.rows[0]).unwrap();
        let found = conn.execute(&sql, 10).await.unwrap();
        assert_eq!(found.rows[0][1].as_deref(), Some("Ada"));
        let (_, customers) = load(&conn, "select * from customers").await;
        let warnings = customers.spread_warnings(true, &[]);
        assert!(warnings[0].contains("orders"), "{warnings:?}");
        let sql = crate::db::edit::row_sql(DbKind::Sqlite, "main", "customers", "id", "2");
        let found = conn.execute(&sql, 10).await.unwrap();
        assert_eq!(found.rows[0][1].as_deref(), Some("Bob"));
    });
}

#[test]
fn only_rows_that_can_be_told_apart_are_edited() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        for (sql, why) in [
            ("select * from log", "select rowid as well"),
            ("select status from orders", "No primary key in the result"),
            ("select 1", "No column is from a table"),
            ("select id, id as again from orders", "more than once"),
            (
                "select o.id, c.id from orders o join customers c on c.id = o.customer_id",
                "more than one table",
            ),
            (
                "select id, status from orders union select id, name from customers",
                "UNION",
            ),
            ("pragma table_info(orders)", "Only the rows of a SELECT"),
        ] {
            let refused = refused(&conn, sql).await;
            assert!(refused.contains(why), "{sql}: {refused}");
        }
        // The rowid is a key the table did not declare.
        let (result, target) = load(&conn, "select rowid, * from log").await;
        let edit = RowEdit {
            row: 1,
            original: result.rows[1].clone(),
            changes: vec![(1, Some("5".into()))],
        };
        conn.write_statements(&[target.update_sql(&edit)])
            .await
            .unwrap();
        let now = conn
            .execute("select line, typeof(line) from log where rowid = 2", 1)
            .await
            .unwrap();
        assert_eq!(now.rows[0], row(&[Some("5"), Some("text")]));
    });
}

#[test]
fn values_the_grid_does_not_show_exactly_are_locked() {
    runtime().block_on(async {
        let f = file(
            "create table t (id integer primary key, any_value, big blob, name text);
             insert into t values (1, '12', zeroblob(9000), 'a');",
        );
        let conn = open(&f).await;
        let sql = "select * from t";
        let (result, target) = load(&conn, sql).await;
        // Text that reads as a number, in a column that keeps either.
        assert_eq!(target.locked, [1, 2]);
        assert_eq!(result.rows[0][2].as_deref(), Some("BLOB (9000 bytes)"));
        assert!(target.can_clone().is_err());
        assert!(target.refusal(1).is_some());
        let applied = conn
            .write_statements(&[target.delete_sql(&result.rows[0])])
            .await
            .unwrap();
        let (columns, cells) = &applied.rows[0];
        let back = target.undo_delete_sql(columns, cells, applied.literals.first());
        conn.write_statements(&[back]).await.unwrap();
        let again = conn
            .execute("select typeof(any_value), length(big) from t", 1)
            .await
            .unwrap();
        assert_eq!(again.rows[0], row(&[Some("text"), Some("9000")]));
    });
}

#[test]
fn a_plan_is_a_tree_without_costs() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        let sql = "select * from orders o join customers c on c.id = o.customer_id \
                   where o.id in (select id from open_orders);";
        let plan = conn.explain_plan(sql, false).await.unwrap();
        assert!(!plan.costs && !plan.analyzed);
        assert!(plan.root.children.len() >= 2, "{plan:#?}");
        assert!(plan.root.children.iter().any(|n| n.operation == "SEARCH"));
        let plan = conn.explain_plan("select * from log", true).await.unwrap();
        assert_eq!(plan.root.actual.as_ref().unwrap().rows, 2.);
        let error = conn
            .explain_plan("delete from log", true)
            .await
            .unwrap_err();
        assert!(error.message.contains("would change data"));
        assert!(conn.explain_plan("delete from log", false).await.is_ok());
        let error = conn
            .explain_plan("select nope from log", false)
            .await
            .unwrap_err();
        assert_eq!(error.position, Some(7), "{error:?}");
        let count = conn.execute("select count(*) from log", 1).await.unwrap();
        assert_eq!(count.rows[0][0].as_deref(), Some("2"));
    });
}

#[test]
fn an_export_as_inserts_makes_the_same_rows_again() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = open(&f).await;
        conn.execute("insert into log values ('it''s'), (null), ('7')", 0)
            .await
            .unwrap();
        let out = file_path(&f.source).with_file_name("out.sql");
        let options = ExportOptions {
            table: "copy".into(),
            language: DbKind::Sqlite,
            ..ExportOptions::default()
        };
        let sql = "select id, status, total, note from orders order by id";
        let count = conn
            .export(sql, &out, ExportFormat::SqlInserts, options)
            .await
            .unwrap();
        assert_eq!(count, 3);
        let copy = rusqlite::Connection::open_in_memory().unwrap();
        copy.execute_batch("create table copy (id, status, total, note)")
            .unwrap();
        copy.execute_batch(&std::fs::read_to_string(&out).unwrap())
            .unwrap();
        let types: String = copy
            .query_row(
                "select group_concat(typeof(total) || typeof(note), ' ') from copy",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(types, "realnull realblob nulltext");
    });
}

#[test]
fn the_shared_connection_opens_and_describes_a_file() {
    runtime().block_on(async {
        let f = file(SHOP);
        let conn = Connection::connect(&f.source, None).await.unwrap();
        assert!(matches!(conn, Connection::Sqlite(_)));
        let sql = "select * from customers";
        conn.execute(sql, 10).await.unwrap();
        let (_, target) = conn.describe_result(sql, true).await;
        assert_eq!(target.unwrap().table, "customers");
    });
}
