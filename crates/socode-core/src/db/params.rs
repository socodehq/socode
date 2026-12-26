//! Query parameters of console statements, asked for before the statement
//! runs: `$1` and `:name` in PostgreSQL; `?`, `?1`, `:name`, `@name` and
//! `$name` in SQLite; `{{name}}` in MongoDB, where `$name` is an operator.
//! Each value is inserted as the console's own text (SQL, or JavaScript), so
//! a string is typed with its quotes; an empty value is `NULL` (`null`). A
//! name used twice shares one value.

use super::lexer::{lex_for, Kind};
use super::source::DbKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    /// What the dialog shows and the key of its value: `$1`, `:name`.
    pub name: String,
    pub from: usize,
    pub to: usize,
}

/// The parameters of `text`, in order of appearance.
pub fn find(text: &str) -> Vec<Param> {
    find_for(DbKind::Postgres, text)
}

/// [`find`] in a console of `kind`; Redis has none.
pub fn find_for(kind: DbKind, text: &str) -> Vec<Param> {
    match kind {
        DbKind::MongoDb => return super::mongo::script::params(text),
        DbKind::Redis => return Vec::new(),
        DbKind::Postgres | DbKind::Sqlite => {}
    }
    // A bare `?` is SQLite's next number: one more than the highest so far.
    let mut highest = 0u32;
    (lex_for(kind, text).tokens.into_iter())
        .filter(|t| t.kind == Kind::Param && (t.text.len() > 1 || t.text == "?"))
        .map(|t| {
            let number = t.text.strip_prefix('?').map(|n| n.parse::<u32>());
            let name = match number {
                Some(n) => {
                    let n = n.unwrap_or(highest.saturating_add(1));
                    highest = highest.max(n);
                    format!("?{n}")
                }
                None => t.text,
            };
            Param {
                name,
                from: t.from,
                to: t.to,
            }
        })
        .collect()
}

/// The distinct names across `statements`, in order.
pub fn names(statements: &[String]) -> Vec<String> {
    names_for(DbKind::Postgres, statements)
}

/// [`names`] in a console of `kind`.
pub fn names_for(kind: DbKind, statements: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for statement in statements {
        for p in find_for(kind, statement) {
            if !out.contains(&p.name) {
                out.push(p.name);
            }
        }
    }
    out
}

/// `text` with every parameter replaced by its value.
pub fn bind(text: &str, values: &dyn Fn(&str) -> String) -> String {
    bind_for(DbKind::Postgres, text, values)
}

/// [`bind`] in a console of `kind`.
pub fn bind_for(kind: DbKind, text: &str, values: &dyn Fn(&str) -> String) -> String {
    let null = if kind == DbKind::MongoDb {
        "null"
    } else {
        "NULL"
    };
    let mut out = String::new();
    let mut at = 0;
    for p in find_for(kind, text) {
        out.push_str(&text[at..p.from]);
        let value = values(&p.name);
        let value = value.trim();
        out.push_str(if value.is_empty() { null } else { value });
        at = p.to;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_numbered_and_named_parameters_outside_strings_and_casts() {
        let found =
            find("select * from t where a = $1 and b = :name and c = ':no' and d::int = $2 -- $3");
        assert_eq!(
            found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["$1", ":name", "$2"]
        );
    }

    #[test]
    fn names_are_distinct_and_span_statements() {
        let statements = vec!["select :a, :b".to_owned(), "select :a, $1".to_owned()];
        assert_eq!(names(&statements), [":a", ":b", "$1"]);
    }

    #[test]
    fn bind_inserts_values_as_sql_and_empty_means_null() {
        let sql = "select * from t where id = :id and name = :name and x = :id";
        let out = bind(sql, &|name| match name {
            ":id" => "42".into(),
            ":name" => "  ".into(),
            _ => String::new(),
        });
        assert_eq!(
            out,
            "select * from t where id = 42 and name = NULL and x = 42"
        );
        let out = bind("select $1", &|_| "'it''s'".into());
        assert_eq!(out, "select 'it''s'");
    }

    #[test]
    fn a_lone_dollar_or_colon_is_not_a_parameter() {
        assert!(find("select '$', a[1:2], 1 $ 2").is_empty());
    }

    #[test]
    fn sqlite_numbers_its_question_marks() {
        let sql = "select ?, :a, ?5, ?, @b, $c, '?' from t -- ?";
        let names: Vec<String> = (find_for(DbKind::Sqlite, sql).into_iter())
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["?1", ":a", "?5", "?6", "@b", "$c"]);
        let bound = bind_for(DbKind::Sqlite, "select ? + ?", &|n| n[1..].to_owned());
        assert_eq!(bound, "select 1 + 2");
    }

    #[test]
    fn a_mongodb_script_marks_its_parameters_with_braces() {
        let script = "db.t.find({ a: {{min}}, b: { $gt: {{ max }} }, c: '{{no}}' }) // {{no}}";
        let texts = [script.to_owned()];
        assert_eq!(names_for(DbKind::MongoDb, &texts), ["{{min}}", "{{max}}"]);
        let bound = bind_for(DbKind::MongoDb, script, &|name| match name {
            "{{min}}" => "ISODate('2024-01-01')".into(),
            _ => String::new(),
        });
        assert!(
            bound.starts_with("db.t.find({ a: ISODate('2024-01-01'), b: { $gt: null }"),
            "{bound}"
        );
    }
}
