//! What a statement would do, from its text alone: whether it writes, and
//! whether it is the kind of write that is easy to regret (no `WHERE`).

use super::lexer::{lex, lex_for, Kind, Token};
use super::source::DbKind;

/// Statements that only read.
const READ_VERBS: [&str; 9] = [
    "SELECT", "WITH", "VALUES", "TABLE", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "FETCH",
];
/// Words that make a reading statement write: data-modifying CTEs, `SELECT INTO`,
/// sequences, calls.
const WRITES: [&str; 8] = [
    "INSERT", "UPDATE", "DELETE", "MERGE", "INTO", "NEXTVAL", "SETVAL", "CALL",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Impact {
    /// Changes data or schema (anything but a plain read).
    pub writes: bool,
    /// An `UPDATE` or `DELETE` without `WHERE`, `TRUNCATE`, or `DROP`.
    pub sweeping: bool,
}

pub fn classify(statement: &str) -> Impact {
    let tokens = lex(statement).tokens;
    let words: Vec<&str> = tokens
        .iter()
        .filter(|t| t.kind == Kind::Word)
        .map(|t| t.upper.as_str())
        .collect();
    let Some(first) = tokens.iter().find(|t| t.text != "(") else {
        return Impact {
            writes: false,
            sweeping: false,
        };
    };
    let reads = first.kind == Kind::Word && READ_VERBS.contains(&first.upper.as_str());
    // EXPLAIN ANALYZE runs what follows, so look past it.
    let explains_a_write = first.upper == "EXPLAIN"
        && words
            .iter()
            .any(|w| matches!(*w, "INSERT" | "UPDATE" | "DELETE" | "MERGE"))
        && words.contains(&"ANALYZE");
    let writes = if reads {
        explains_a_write || (first.upper != "EXPLAIN" && words.iter().any(|w| WRITES.contains(w)))
    } else {
        // SET, BEGIN, COMMIT, ROLLBACK, SAVEPOINT change nothing in the data.
        !matches!(
            first.upper.as_str(),
            "SET"
                | "RESET"
                | "BEGIN"
                | "START"
                | "COMMIT"
                | "END"
                | "ROLLBACK"
                | "SAVEPOINT"
                | "RELEASE"
                | "DEALLOCATE"
                | "DISCARD"
                | "LISTEN"
                | "UNLISTEN"
                | "CLOSE"
                | "DECLARE"
        )
    };
    let has_where = words.contains(&"WHERE");
    let sweeping = writes
        && match first.upper.as_str() {
            "UPDATE" | "DELETE" => !has_where,
            "TRUNCATE" | "DROP" => true,
            _ => false,
        };
    Impact { writes, sweeping }
}

/// [`classify`] for SQLite, whose `PRAGMA`, `ATTACH` and `REPLACE` have no
/// PostgreSQL counterpart.
pub fn classify_sqlite(statement: &str) -> Impact {
    let tokens = lex_for(DbKind::Sqlite, statement).tokens;
    let words: Vec<&str> = (tokens.iter())
        .filter(|t| t.kind == Kind::Word)
        .map(|t| t.upper.as_str())
        .collect();
    let first = (tokens.iter().find(|t| t.text != "(")).map_or("", |t| t.upper.as_str());
    let writes = match first {
        "" | "SELECT" | "VALUES" | "EXPLAIN" | "BEGIN" | "COMMIT" | "END" | "ROLLBACK"
        | "SAVEPOINT" | "RELEASE" | "ATTACH" | "DETACH" => false,
        // `replace(` is a function, `REPLACE INTO` a statement.
        "WITH" => words
            .iter()
            .any(|w| matches!(*w, "INSERT" | "UPDATE" | "DELETE" | "INTO")),
        "PRAGMA" => pragma_writes(&tokens),
        _ => true,
    };
    let sweeping = match first {
        "UPDATE" | "DELETE" => !words.contains(&"WHERE"),
        "DROP" => true,
        "ALTER" => words.contains(&"DROP"),
        _ => false,
    };
    Impact { writes, sweeping }
}

/// Settings of the connection alone, and pragmas that only look; what a
/// pragma stores in the file (`user_version = 3`) is a write.
fn pragma_writes(tokens: &[Token]) -> bool {
    const HARMLESS: [&str; 24] = [
        "TABLE_INFO",
        "TABLE_XINFO",
        "TABLE_LIST",
        "INDEX_LIST",
        "INDEX_INFO",
        "INDEX_XINFO",
        "FOREIGN_KEY_LIST",
        "FOREIGN_KEY_CHECK",
        "INTEGRITY_CHECK",
        "QUICK_CHECK",
        "FOREIGN_KEYS",
        "BUSY_TIMEOUT",
        "CACHE_SIZE",
        "CASE_SENSITIVE_LIKE",
        "DEFER_FOREIGN_KEYS",
        "MMAP_SIZE",
        "QUERY_ONLY",
        "READ_UNCOMMITTED",
        "RECURSIVE_TRIGGERS",
        "REVERSE_UNORDERED_SELECTS",
        "SYNCHRONOUS",
        "TEMP_STORE",
        "THREADS",
        "TRUSTED_SCHEMA",
    ];
    // `PRAGMA schema.name`.
    let name = match tokens.get(2) {
        Some(dot) if dot.text == "." => tokens.get(3),
        _ => tokens.get(1),
    };
    let Some(name) = name.map(|t| t.upper.as_str()) else {
        return false;
    };
    let given = tokens.iter().any(|t| matches!(t.text.as_str(), "=" | "("));
    (given && !HARMLESS.contains(&name))
        || matches!(name, "INCREMENTAL_VACUUM" | "WAL_CHECKPOINT" | "OPTIMIZE")
}

/// The table a query reads (`from schema.name`), as written, for naming
/// where exported rows would be inserted.
pub fn table_of(statement: &str) -> Option<String> {
    table_of_for(DbKind::Postgres, statement)
}

/// [`table_of`] for a server of `kind`.
pub fn table_of_for(kind: DbKind, statement: &str) -> Option<String> {
    if kind == DbKind::MongoDb {
        // The collection as the call names it: `db.users`.
        let end = ([".find(", ".findOne(", ".aggregate(", ".distinct("].iter())
            .filter_map(|call| statement.find(call))
            .min()?;
        let name = statement[..end].trim();
        let plain = name.starts_with("db.") && !name.contains(['\n', ';', '=']);
        return plain.then(|| name.to_owned());
    }
    let tokens = lex_for(kind, statement).tokens;
    let from = tokens
        .iter()
        .position(|t| t.kind == Kind::Word && t.upper == "FROM")?;
    let mut name = String::new();
    let mut expect_part = true;
    for t in &tokens[from + 1..] {
        if expect_part && matches!(t.kind, Kind::Word | Kind::Quoted) {
            if name.is_empty() && t.kind == Kind::Word && t.upper == "SELECT" {
                return None;
            }
            name.push_str(&t.text);
            expect_part = false;
        } else if !expect_part && t.kind == Kind::Punct && t.text == "." {
            name.push('.');
            expect_part = true;
        } else {
            break;
        }
    }
    (!name.is_empty() && !name.ends_with('.')).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writes(sql: &str) -> bool {
        classify(sql).writes
    }

    #[test]
    fn plain_reads_do_not_write() {
        for sql in [
            "select 1",
            "  SELECT * from t where a = 1",
            "with x as (select 1) select * from x",
            "(select 1) union (select 2)",
            "show search_path",
            "explain select 1",
            "values (1), (2)",
            "table orders",
            "-- note\nselect 1",
        ] {
            assert!(!writes(sql), "{sql}");
        }
    }

    #[test]
    fn writes_are_recognised_even_when_they_hide_inside_a_query() {
        for sql in [
            "insert into t values (1)",
            "update t set a = 1",
            "delete from t",
            "create table t (a int)",
            "drop table t",
            "truncate t",
            "with d as (delete from t returning *) select * from d",
            "select * into backup from t",
            "select nextval('s')",
            "explain analyze delete from t",
            "call do_it()",
            "grant select on t to bob",
            "vacuum t",
        ] {
            assert!(writes(sql), "{sql}");
        }
    }

    #[test]
    fn session_and_transaction_commands_are_not_writes() {
        for sql in [
            "set search_path = a",
            "begin",
            "commit",
            "rollback",
            "reset all",
            "savepoint x",
        ] {
            assert!(!writes(sql), "{sql}");
        }
    }

    #[test]
    fn sweeping_means_no_where_or_a_drop() {
        assert!(classify("delete from t").sweeping);
        assert!(classify("update t set a = 1").sweeping);
        assert!(classify("truncate t").sweeping);
        assert!(classify("drop table t").sweeping);
        assert!(!classify("delete from t where id = 1").sweeping);
        assert!(!classify("update t set a = 1 where b = 2").sweeping);
        assert!(!classify("insert into t values (1)").sweeping);
        assert!(!classify("select * from t").sweeping);
    }

    #[test]
    fn table_of_finds_the_relation_a_query_reads() {
        assert_eq!(
            table_of("select * from orders where id = 1").as_deref(),
            Some("orders")
        );
        assert_eq!(
            table_of("SELECT a FROM public.orders o JOIN x").as_deref(),
            Some("public.orders")
        );
        assert_eq!(
            table_of("select 1 from \"My Schema\".\"Order Items\"").as_deref(),
            Some("\"My Schema\".\"Order Items\"")
        );
        assert_eq!(table_of("select 1"), None);
        assert_eq!(table_of("select * from (select 1) s"), None);
    }

    #[test]
    fn a_word_in_a_string_or_comment_does_not_count() {
        assert!(!writes(
            "select 'delete from t', \"update\" from x -- insert"
        ));
        assert!(!classify("select 1").sweeping);
        assert!(
            classify("delete from t -- where id = 1").sweeping,
            "a commented WHERE does not protect"
        );
    }

    #[test]
    fn sqlite_statements_are_judged_by_their_own_rules() {
        for sql in [
            "select replace(a, 'x', 'y') from t",
            "with x as (select 1) select * from x",
            "pragma table_info(t)",
            "pragma main.user_version",
            "pragma foreign_keys = off",
            "explain query plan delete from t",
            "attach 'other.db' as other",
            "begin immediate",
            "values (1)",
        ] {
            assert!(!classify_sqlite(sql).writes, "{sql}");
        }
        for sql in [
            "replace into t values (1)",
            "with x as (select 1) insert into t select * from x",
            "pragma user_version = 3",
            "pragma journal_mode(wal)",
            "vacuum",
            "reindex",
            "create table t (a)",
            "alter table t add column b",
        ] {
            let impact = classify_sqlite(sql);
            assert!(impact.writes && !impact.sweeping, "{sql}");
        }
        for sql in [
            "delete from t",
            "update t set a = 1",
            "drop table t",
            "alter table t drop column b",
        ] {
            assert!(classify_sqlite(sql).sweeping, "{sql}");
        }
        assert!(!classify_sqlite("delete from t where a = 1").sweeping);
        assert_eq!(
            table_of_for(DbKind::MongoDb, "db.getCollection('a b').find({})").as_deref(),
            Some("db.getCollection('a b')")
        );
        assert_eq!(table_of_for(DbKind::MongoDb, "[1, 2]"), None);
        assert_eq!(
            table_of_for(DbKind::Sqlite, "select * from [my table] where a = ?").as_deref(),
            Some("[my table]")
        );
    }
}
