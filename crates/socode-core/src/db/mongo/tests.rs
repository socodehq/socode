//! `SOCODE_TEST_MONGO=host:port` runs these against a server (a throwaway
//! `mongod` is enough); without it the server tests skip.

use super::*;
use crate::db::conn::Connection;
use crate::db::runtime::runtime;
use crate::db::source::DbKind;

pub(crate) fn test_source(database: &str) -> Option<DataSource> {
    let spec = std::env::var("SOCODE_TEST_MONGO").ok()?;
    let (host, port) = spec.rsplit_once(':')?;
    let mut source = DataSource::new_of(DbKind::MongoDb, "test");
    source.host = host.to_owned();
    source.port = port.parse().ok()?;
    source.database = database.to_owned();
    source.read_only = false;
    Some(source)
}

fn cells(result: &QueryResult, column: &str) -> Vec<Option<String>> {
    let at = result
        .columns
        .iter()
        .position(|c| c.name == column)
        .unwrap_or_else(|| panic!("no column {column} in {:?}", result.columns));
    result.rows.iter().map(|r| r[at].clone()).collect()
}

fn one(result: &QueryResult, column: &str) -> String {
    cells(result, column)[0].clone().unwrap_or_default()
}

#[test]
fn options_come_from_the_fields_or_the_connection_string() {
    runtime().block_on(async {
        let mut source = DataSource::new_of(DbKind::MongoDb, "x");
        source.host = "db.example.com".into();
        source.user = "app".into();
        source.auth_source = "admin".into();
        source.tls = true;
        let options = client_options(&source, Some("secret")).await.unwrap();
        assert_eq!(options.hosts[0].to_string(), "db.example.com:27017");
        assert_eq!(options.direct_connection, Some(true));
        let credential = options.credential.unwrap();
        assert_eq!(credential.username.as_deref(), Some("app"));
        assert_eq!(credential.password.as_deref(), Some("secret"));
        assert_eq!(credential.source.as_deref(), Some("admin"));
        assert!(matches!(options.tls, Some(Tls::Enabled(_))));

        source.uri = "mongodb://a:1,b:2/shop?replicaSet=rs0".into();
        source.tls = false;
        let options = client_options(&source, None).await.unwrap();
        assert_eq!(options.hosts.len(), 2);
        assert_eq!(options.repl_set_name.as_deref(), Some("rs0"));
        assert_eq!(options.default_database.as_deref(), Some("shop"));
        assert_eq!(options.direct_connection, None);

        source.uri = "postgres://nope".into();
        assert!(client_options(&source, None).await.is_err());
        // IPv6 hosts are bracketed.
        source.uri.clear();
        source.host = "::1".into();
        let options = client_options(&source, None).await.unwrap();
        assert!(
            matches!(&options.hosts[0], ServerAddress::Tcp { host, port: Some(27017) } if host == "::1"),
            "{:?}",
            options.hosts
        );
    });
}

#[test]
fn the_default_database_comes_from_the_field_then_the_connection_string() {
    let mut source = DataSource::new_of(DbKind::MongoDb, "x");
    assert_eq!(default_database(&source), "test");
    source.uri = "mongodb+srv://u@cluster0.example.net/shop?retryWrites=true".into();
    assert_eq!(default_database(&source), "shop");
    source.uri = "mongodb://h:1/?replicaSet=rs".into();
    assert_eq!(default_database(&source), "test");
    source.database = "app".into();
    assert_eq!(default_database(&source), "app");
}

#[test]
fn console_statements_run_end_to_end_on_a_server() {
    let db = format!("mc_probe_{}", std::process::id());
    let Some(source) = test_source(&db) else {
        return;
    };
    runtime().block_on(async {
        let conn = Connection::connect(&source, None).await.unwrap();
        assert_eq!(conn.kind(), DbKind::MongoDb);
        assert!(conn.version().await.unwrap().starts_with("MongoDB "));
        let run = |s: &'static str| conn.execute(s, 100);

        let r = run("db.users.insertMany([{ _id: 1, name: 'ada', age: 36, tags: ['x'] }, { _id: 2, name: 'bob', age: 25 }, { _id: 3, name: 'cy', age: 41, address: { city: 'Rome' } }])").await.unwrap();
        assert_eq!(r.affected, Some(3));
        assert_eq!(one(&r, "insertedCount"), "3");

        let r = run("db.users.find({ age: { $gt: 30 } }).sort({ age: -1 })").await.unwrap();
        assert_eq!(cells(&r, "name"), [Some("cy".into()), Some("ada".into())]);
        assert_eq!(r.columns[0].name, "_id");
        assert!(!r.has_more);

        // The row limit, and whether more exist.
        let r = conn.execute("db.users.find().sort({ _id: 1 })", 2).await.unwrap();
        assert_eq!(r.rows.len(), 2);
        assert!(r.has_more);
        let r = conn.execute("db.users.find().limit(2)", 2).await.unwrap();
        assert!(!r.has_more, "the statement's own limit is not 'more'");

        let r = run("db.users.findOne({ _id: 3 }, { address: 1 })").await.unwrap();
        assert_eq!(one(&r, "address"), r#"{"city":"Rome"}"#);

        let r = run("db.users.countDocuments({ age: { $lt: 40 } })").await.unwrap();
        assert_eq!(one(&r, "count"), "2");
        let r = run("db.users.find({}).count()").await.unwrap();
        assert_eq!(one(&r, "count"), "3");
        let r = run("db.users.distinct('name', { age: { $gte: 30 } })").await.unwrap();
        assert_eq!(cells(&r, "name").len(), 2);

        let r = run("db.users.aggregate([{ $group: { _id: null, total: { $sum: '$age' } } }])").await.unwrap();
        assert_eq!(one(&r, "total"), "102");

        let r = run("db.users.updateOne({ _id: 2 }, { $set: { age: 26 } })").await.unwrap();
        assert_eq!((one(&r, "matchedCount"), one(&r, "modifiedCount")), ("1".into(), "1".into()));
        let r = run("db.users.updateOne({ _id: 9 }, { $set: { name: 'new' } }, { upsert: true })").await.unwrap();
        assert_eq!(one(&r, "insertedId"), "9");
        let e = run("db.users.updateOne({ _id: 2 }, { age: 1 })").await.unwrap_err();
        assert!(e.message.contains("operators"), "{e:?}");
        let r = run("db.users.findOneAndUpdate({ _id: 2 }, { $inc: { age: 1 } }, { returnDocument: 'after' })").await.unwrap();
        assert_eq!(one(&r, "age"), "27");

        let e = run("db.users.insertOne({ _id: 1 })").await.unwrap_err();
        assert!(e.code.as_deref().unwrap().starts_with("11000"), "{e:?}");

        let r = run("db.users.createIndex({ name: 1 }, { unique: true })").await.unwrap();
        assert_eq!(one(&r, "name"), "name_1");
        let r = run("db.users.getIndexes()").await.unwrap();
        assert_eq!(r.rows.len(), 2);

        let r = run("db.users.bulkWrite([{ insertOne: { document: { _id: 20, name: 'z' } } }, { deleteMany: { filter: { _id: { $gte: 9 } } } }])").await.unwrap();
        assert_eq!((one(&r, "insertedCount"), one(&r, "deletedCount")), ("1".into(), "2".into()));

        let r = run("db.users.deleteOne({ _id: 3 })").await.unwrap();
        assert_eq!(one(&r, "deletedCount"), "1");

        // Shell state: variables and `use`.
        run("const wanted = 1").await.unwrap();
        let r = run("db.users.find({ _id: wanted })").await.unwrap();
        assert_eq!(cells(&r, "name"), [Some("ada".into())]);
        let r = run("use other_db").await.unwrap();
        assert_eq!(one(&r, "result"), "switched to db other_db");
        assert_eq!(run("db.getName()").await.unwrap().rows[0][0].as_deref(), Some("other_db"));
        conn.execute(&format!("use {db}"), 1).await.unwrap();

        let r = run("show collections").await.unwrap();
        assert!(cells(&r, "name").contains(&Some("users".into())));
        let r = run("show dbs").await.unwrap();
        assert!(!r.rows.is_empty());
        let r = run("db.runCommand({ ping: 1 })").await.unwrap();
        assert_eq!(one(&r, "ok"), "1");
        let r = run("print('hello', 1 + 1)").await.unwrap();
        assert_eq!(one(&r, "output"), "hello 2");

        // The tree.
        assert!(conn.schemas(false).await.unwrap().contains(&db));
        run("db.createView('adults', 'users', [{ $match: { age: { $gte: 30 } } }])").await.unwrap();
        let tables = conn.tables(&db).await.unwrap();
        let users = tables.iter().find(|t| t.name == "users").unwrap();
        assert_eq!(users.kind, TableKind::Table);
        assert_eq!(users.estimated_rows, Some(2));
        let adults = tables.iter().find(|t| t.name == "adults").unwrap();
        assert_eq!(adults.kind, TableKind::View);
        assert_eq!(adults.comment.as_deref(), Some("view on users"));
        let fields = conn.columns(&db, "users").await.unwrap();
        assert_eq!(fields[0].name, "_id");
        assert!(fields[0].primary_key);
        assert!(fields.iter().any(|f| f.name == "tags" && f.type_name == "array<string>"));
        let details = conn.table_details(&db, "users").await.unwrap();
        assert!(details.indexes.iter().any(|i| i.name == "name_1" && i.unique));
        assert!(details.indexes[0].primary);
        assert!(conn.table_details(&db, "adults").await.unwrap().indexes.is_empty());

        // The script recreates the collection with its validator and indexes.
        run("db.createCollection('checked', { validator: { $jsonSchema: { required: ['a'] } } })").await.unwrap();
        run("db.checked.createIndex({ a: -1, b: 1 }, { name: 'ab', sparse: true })").await.unwrap();
        let validator = conn.table_details(&db, "checked").await.unwrap().constraints;
        assert!(validator[0].definition.contains("$jsonSchema"));
        let script = conn.ddl(&db, "checked", TableKind::Table).await.unwrap();
        assert!(script.contains("createCollection(\"checked\""), "{script}");
        assert!(script.contains("createIndex({\"a\":-1,\"b\":1}"), "{script}");
        run("db.checked.drop()").await.unwrap();
        for statement in super::script::split(&script) {
            conn.execute(&statement.text, 10).await.unwrap();
        }
        let again = conn.table_details(&db, "checked").await.unwrap();
        assert!(again.indexes.iter().any(|i| i.name == "ab"));
        assert_eq!(again.constraints.len(), 1);
        let view = conn.ddl(&db, "adults", TableKind::View).await.unwrap();
        assert!(view.contains("createView(\"adults\", \"users\""), "{view}");

        let catalog = conn.catalog().await.unwrap();
        assert!(catalog.iter().any(|e| e.schema == db && e.table == "users" && e.column == "name"));

        // Explain does not run the write.
        let plan = conn.explain("db.users.find({ name: 'ada' })", false).await.unwrap();
        assert!(plan.contains("queryPlanner"), "{plan}");
        let stats = conn.explain("db.users.deleteMany({})", true).await.unwrap();
        assert!(stats.contains("executionStats"));
        assert_eq!(one(&run("db.users.countDocuments()").await.unwrap(), "count"), "2", "the delete was only explained");
        let r = run("db.users.find().explain()").await.unwrap();
        assert!(r.columns.iter().any(|c| c.name == "queryPlanner"));

        // Export streams past the limit; JSON keeps the documents' types.
        run("db.many.insertMany(Array.from({ length: 1500 }, (_, i) => ({ i, at: new Date(0) })))").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("many.csv");
        let n = conn
            .export("db.many.find({}, { _id: 0 }).sort({ i: 1 })", &csv, crate::db::ExportFormat::Csv, Default::default())
            .await
            .unwrap();
        assert_eq!(n, 1500);
        let text = std::fs::read_to_string(&csv).unwrap();
        assert!(text.starts_with("i,at\n0,1970-01-01T00:00:00Z\n"), "{}", &text[..40]);
        let json = dir.path().join("many.json");
        conn.export("db.many.find().limit(2)", &json, crate::db::ExportFormat::Json, Default::default())
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 2);
        assert!(parsed[0]["_id"]["$oid"].is_string(), "{parsed}");
        let e = conn
            .export("db.many.deleteMany({})", &json, crate::db::ExportFormat::Json, Default::default())
            .await
            .unwrap_err();
        assert!(e.message.contains("writes"));

        // Cancelling a slow statement.
        let conn = std::sync::Arc::new(conn);
        let running = {
            let conn = conn.clone();
            runtime().spawn(async move {
                conn.execute("db.many.find({ $where: 'sleep(100) || true' })", 10).await
            })
        };
        tokio::time::sleep(Duration::from_millis(400)).await;
        conn.cancel();
        let e = running.await.unwrap().unwrap_err();
        assert!(e.cancelled, "{e:?}");
        assert_eq!(one(&conn.execute("db.users.countDocuments()", 1).await.unwrap(), "count"), "2");

        conn.execute("db.dropDatabase()", 1).await.unwrap();
    });
}

#[test]
fn a_read_only_source_refuses_writes_before_the_server_sees_them() {
    let db = format!("mc_probe_ro_{}", std::process::id());
    let Some(mut source) = test_source(&db) else {
        return;
    };
    source.read_only = true;
    runtime().block_on(async {
        let conn = Connection::connect(&source, None).await.unwrap();
        for statement in [
            "db.t.insertOne({ a: 1 })",
            "db.t.deleteMany({})",
            "db.t.aggregate([{ $match: {} }, { $out: 'copy' }])",
            "db.runCommand({ drop: 't' })",
            "db.t.drop()",
        ] {
            let e = conn.execute(statement, 1).await.unwrap_err();
            assert!(e.message.contains("read-only"), "{statement}: {e:?}");
        }
        assert!(conn.execute("db.t.find()", 1).await.is_ok());
        assert!(conn.execute("db.runCommand({ ping: 1 })", 1).await.is_ok());
    });
}

#[test]
fn a_wrong_host_fails_with_a_clear_message() {
    // Waits out the server selection timeout, so only with the server tests.
    if test_source("x").is_none() {
        return;
    }
    let mut source = DataSource::new_of(DbKind::MongoDb, "x");
    source.host = "127.0.0.1".into();
    source.port = 1;
    runtime().block_on(async {
        let started = Instant::now();
        let error = match Connection::connect(&source, None).await {
            Err(e) => e,
            Ok(_) => panic!("connected to port 1"),
        };
        assert!(
            error.message.starts_with("Could not reach the server"),
            "{error:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(20));
    });
}

use crate::db::edit::{EditTarget, RowEdit, WriteError};

fn text(cell: &str) -> Option<String> {
    Some(cell.to_owned())
}

/// A result, the target its rows are written back to, and their order.
async fn load(conn: &Connection, sql: &str) -> (QueryResult, EditTarget) {
    let result = conn.execute(sql, 100).await.unwrap();
    let (_, target) = conn.describe_result(sql, true).await;
    (result, target.unwrap())
}

fn at(target: &EditTarget, name: &str) -> usize {
    (target.columns.iter())
        .position(|c| c.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("no {name} in {:?}", target.columns))
}

fn edit(result: &QueryResult, row: usize, changes: Vec<(usize, Option<String>)>) -> RowEdit {
    RowEdit {
        row,
        original: result.rows[row].clone(),
        changes,
    }
}

const PEOPLE: &str = "db.people.insertMany([
    { _id: 1, name: 'ada', age: NumberLong('36'), price: NumberDecimal('1.50'), at: ISODate('2024-01-02T03:04:05Z'), address: { city: 'Rome', zip: NumberInt(5) }, team_id: ObjectId('65a000000000000000000001') },
    { _id: 2, name: 'bob', age: NumberLong('25'), tags: ['x'], score: 2.5 },
    { _id: 3, name: 'cy' }])";

/// The types of a document's fields, as the server names them.
async fn types(conn: &Connection, id: i32) -> String {
    let sql = format!(
        "db.people.aggregate([{{ $match: {{ _id: {id} }} }}, {{ $project: {{ _id: 0, t: {{ $reduce: \
         {{ input: {{ $objectToArray: '$$ROOT' }}, initialValue: '', in: {{ $concat: ['$$value', '$$this.k', ':', \
         {{ $type: '$$this.v' }}, ' '] }} }} }} }} }}])"
    );
    one(&conn.execute(&sql, 1).await.unwrap(), "t")
}

#[test]
fn documents_are_edited_in_place_with_their_types() {
    let db = format!("mc_edit_{}", std::process::id());
    let Some(source) = test_source(&db) else {
        return;
    };
    runtime().block_on(async {
        let conn = Connection::connect(&source, None).await.unwrap();
        conn.execute(PEOPLE, 1).await.unwrap();
        conn.execute(
            "db.teams.insertOne({ _id: ObjectId('65a000000000000000000001'), name: 'core' })",
            1,
        )
        .await
        .unwrap();
        let all = "db.people.find().sort({ _id: 1 })";
        let (before, target) = load(&conn, all).await;
        let before_types = types(&conn, 1).await;
        let (name, age, price) = (
            at(&target, "name"),
            at(&target, "age"),
            at(&target, "price"),
        );
        let (address, score) = (at(&target, "address"), at(&target, "score"));

        // Values keep the type the field has; a field is added and removed.
        let first = edit(
            &before,
            0,
            vec![
                (age, text("37")),
                (price, text("2.75")),
                (address, text(r#"{"city":"Oslo","zip":7}"#)),
                (score, text("9")),
            ],
        );
        let second = edit(&before, 1, vec![(score, None), (name, None)]);
        let statements = [
            target.update_sql(&first),
            target.update_sql_with(&second, &[score]),
        ];
        let applied = conn.write_statements(&statements).await.unwrap();
        let after: Vec<_> = applied
            .rows
            .iter()
            .zip([0, 1])
            .map(|((columns, cells), row)| {
                target.patch(&before.rows[row], target.returned(columns, cells.clone()))
            })
            .collect();
        assert_eq!(after[0][age].as_deref(), Some("37"));
        assert_eq!(
            types(&conn, 1).await,
            format!("{before_types}score:double ")
        );
        assert_eq!(
            types(&conn, 2).await,
            "_id:int name:null age:long tags:array "
        );
        let shown = conn.execute(all, 100).await.unwrap();
        assert_eq!(one(&shown, "address"), r#"{"city":"Oslo","zip":7}"#);

        // The loaded values are gone, so the same edits match nothing.
        let error = conn.write_statements(&statements).await.unwrap_err();
        assert_eq!((error.at, error.matched), (Some(0), Some(0)));

        // Undo: the exact values, and no field where there was none.
        let undo = [
            target.undo_update_sql(&second, &after[1]),
            target.undo_update_sql(&first, &after[0]),
        ];
        conn.write_statements(&undo).await.unwrap();
        assert_eq!(conn.execute(all, 100).await.unwrap().rows, before.rows);
        assert_eq!(types(&conn, 1).await, before_types);

        // A row added, deleted and put back.
        let insert = target.insert_sql(&[(name, text("dee")), (age, text("5"))]);
        let applied = conn.write_statements(&[insert]).await.unwrap();
        let (columns, cells) = applied.rows[0].clone();
        let added = target.returned(&columns, cells);
        let id = added[at(&target, "_id")].clone().unwrap();
        assert!(id.starts_with("ObjectId") || id.len() == 24, "{id}");
        conn.write_statements(&[target.undo_insert_sql(&added)])
            .await
            .unwrap();
        let applied = conn
            .write_statements(&[target.delete_sql(&before.rows[0])])
            .await
            .unwrap();
        let (columns, cells) = &applied.rows[0];
        let back = target.undo_delete_sql(columns, cells, None);
        conn.write_statements(&[back]).await.unwrap();
        assert_eq!(conn.execute(all, 100).await.unwrap().rows, before.rows);
        assert_eq!(types(&conn, 1).await, before_types);

        // A field named after a collection leads to its document.
        let link = target.foreign_key(at(&target, "team_id")).unwrap().clone();
        assert_eq!(link.table, "teams");
        let sql = target.referenced_sql(&link, &before.rows[0]).unwrap();
        assert_eq!(one(&conn.execute(&sql, 1).await.unwrap(), "name"), "core");
        let sql = crate::db::edit::row_sql(
            DbKind::MongoDb,
            &db,
            "teams",
            "_id",
            "65a000000000000000000001",
        );
        assert_eq!(one(&conn.execute(&sql, 1).await.unwrap(), "name"), "core");

        conn.execute("db.dropDatabase()", 1).await.unwrap();
    });
}

#[test]
fn a_failed_edit_takes_back_the_ones_before_it() {
    let db = format!("mc_undo_{}", std::process::id());
    let Some(source) = test_source(&db) else {
        return;
    };
    runtime().block_on(async {
        let conn = Connection::connect(&source, None).await.unwrap();
        conn.execute(PEOPLE, 1).await.unwrap();
        conn.execute("db.people.createIndex({ name: 1 }, { unique: true })", 1)
            .await
            .unwrap();
        let all = "db.people.find().sort({ _id: 1 })";
        let (before, target) = load(&conn, all).await;
        let name = at(&target, "name");
        let written = conn
            .write_statements(&[
                target.update_sql(&edit(&before, 0, vec![(name, text("eve"))])),
                target.delete_sql(&before.rows[1]),
                target.insert_sql(&[(name, text("fay"))]),
                target.update_sql(&edit(&before, 2, vec![(name, text("fay"))])),
            ])
            .await;
        let error: WriteError = written.unwrap_err();
        assert_eq!(error.at, Some(3));
        assert!(!error.partly_written, "{error:?}");
        assert!(error.message.contains("duplicate key"), "{error:?}");
        assert_eq!(conn.execute(all, 100).await.unwrap().rows, before.rows);

        // A value of the wrong type is refused before anything is written.
        let age = at(&target, "age");
        let error = conn
            .write_statements(&[
                target.update_sql(&edit(&before, 0, vec![(name, text("eve"))])),
                target.update_sql(&edit(&before, 1, vec![(age, text("old"))])),
            ])
            .await
            .unwrap_err();
        assert_eq!(error.at, Some(1));
        assert_eq!(conn.execute(all, 100).await.unwrap().rows, before.rows);
        conn.execute("db.dropDatabase()", 1).await.unwrap();
    });
}

#[test]
fn results_that_are_not_documents_as_stored_are_not_edited() {
    let db = format!("mc_refuse_{}", std::process::id());
    let Some(source) = test_source(&db) else {
        return;
    };
    runtime().block_on(async {
        let conn = Connection::connect(&source, None).await.unwrap();
        conn.execute(PEOPLE, 1).await.unwrap();
        conn.execute(
            "db.createView('named', 'people', [{ $match: { name: 'ada' } }])",
            1,
        )
        .await
        .unwrap();
        for sql in [
            "db.people.find({}, { _id: 0, name: 1 })",
            "db.people.aggregate([{ $group: { _id: '$name' } }])",
            "db.named.find()",
            "db.people.countDocuments()",
        ] {
            conn.execute(sql, 10).await.unwrap();
            let (_, target) = conn.describe_result(sql, true).await;
            assert!(target.is_err(), "{sql}: {target:?}");
        }
        for sql in [
            "db.people.find({}, { name: 1 })",
            "db.people.findOne({ _id: 1 })",
            "db.people.aggregate([{ $match: { _id: 1 } }, { $limit: 1 }])",
        ] {
            conn.execute(sql, 10).await.unwrap();
            let (_, target) = conn.describe_result(sql, true).await;
            assert_eq!(target.unwrap().table, "people", "{sql}");
        }
        conn.execute("db.dropDatabase()", 1).await.unwrap();
    });
}

#[test]
fn a_plan_tree_parameters_and_inserts_work_on_a_server() {
    let db = format!("mc_plan_{}", std::process::id());
    let Some(source) = test_source(&db) else {
        return;
    };
    runtime().block_on(async {
        let conn = Connection::connect(&source, None).await.unwrap();
        conn.execute(PEOPLE, 1).await.unwrap();
        let sql = "db.people.find({ age: { $gt: 1 } }).sort({ name: 1 })";
        let plan = conn.explain_plan(sql, true).await.unwrap();
        assert!(plan.analyzed, "{plan:#?}");
        let mut steps = vec![&plan.root];
        let mut names = Vec::new();
        while let Some(step) = steps.pop() {
            names.push(step.operation.clone());
            steps.extend(&step.children);
        }
        assert!(names.iter().any(|n| n == "SORT"), "{names:?}");
        assert!(names.iter().any(|n| n == "COLLSCAN"), "{names:?}");
        let joined = "db.people.aggregate([{ $lookup: { from: 'teams', localField: 'team_id', \
                      foreignField: '_id', as: 'team' } }, { $group: { _id: '$team' } }])";
        assert!(conn.explain_plan(joined, true).await.is_ok());

        let bound = crate::db::params::bind_for(
            DbKind::MongoDb,
            "db.people.find({ name: {{who}} })",
            &|_| "\"ada\"".into(),
        );
        assert_eq!(conn.execute(&bound, 10).await.unwrap().rows.len(), 1);

        // Exported inserts make the same documents again.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("people.js");
        let options = crate::db::ExportOptions {
            table: "db.again".into(),
            language: DbKind::MongoDb,
            ..Default::default()
        };
        conn.export(
            "db.people.find()",
            &path,
            crate::db::ExportFormat::SqlInserts,
            options,
        )
        .await
        .unwrap();
        for statement in super::script::split(&std::fs::read_to_string(&path).unwrap()) {
            conn.execute(&statement.text, 1).await.unwrap();
        }
        let same =
            "db.again.aggregate([{ $lookup: { from: 'people', let: { d: '$$ROOT' }, pipeline: \
                    [{ $match: { $expr: { $eq: ['$$ROOT', '$$d'] } } }], as: 'same' } }, \
                    { $match: { same: { $size: 1 } } }])";
        assert_eq!(conn.execute(same, 10).await.unwrap().rows.len(), 3);
        conn.execute("db.dropDatabase()", 1).await.unwrap();
    });
}
