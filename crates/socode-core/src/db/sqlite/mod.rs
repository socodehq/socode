//! SQLite for the Database view: a file opened with the SQLite the app
//! already carries. Statements run on blocking threads, one at a time per
//! connection; values become cell text the way SQL writes them (`2.0` for a
//! real, `x'00ff'` for a blob), so text and storage class stay told apart.

mod edit;
mod schema;
#[cfg(test)]
mod tests;

pub(crate) use edit::{literal, looks_numeric, ROWID};

use super::conn::{DbError, QueryResult, ResultColumn};
use super::export::{ExportFormat, ExportOptions, RowWriter};
use super::lexer::lex_for;
use super::plan::{Actual, Plan, PlanNode};
use super::source::{DataSource, DbKind};
use rusqlite::types::ValueRef;
use rusqlite::{ErrorCode, OpenFlags};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A blob longer than this is shown as its size.
const BLOB_SHOWN: usize = 4096;
/// How long a statement waits for another program's lock on the file.
const BUSY: Duration = Duration::from_secs(5);

/// Where the source's file is: `~` is the home directory, and the forms a
/// connection string has (`sqlite:///x.db`, `file:x.db?mode=ro`) name theirs.
pub fn file_path(source: &DataSource) -> PathBuf {
    let text = source.database.trim();
    let mut path = text;
    for scheme in ["sqlite3:", "sqlite:", "file:"] {
        if let Some(rest) = path.strip_prefix(scheme) {
            let rest = rest.split('?').next().unwrap_or(rest);
            path = rest.strip_prefix("//").unwrap_or(rest);
            break;
        }
    }
    crate::scm::expand_home(std::path::Path::new(path))
}

/// What the cells of a column of the last result were, beyond their text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Seen {
    blob: bool,
    /// Not shown whole or not shown as stored: a long blob, text that is
    /// not UTF-8 or holds a NUL.
    partial: bool,
    /// Text that reads like a number, or like a blob literal.
    text_like_number: bool,
    text_like_blob: bool,
}

/// The last result, for telling which of its columns can be written back.
struct Shown {
    statement: String,
    columns: Vec<Seen>,
}

/// What the running statement is held to; the progress handler looks here.
#[derive(Default)]
struct Limits {
    cancelled: AtomicBool,
    /// In ms after `started`; 0 is none.
    deadline: AtomicU64,
}

pub struct SqliteConnection {
    conn: Arc<Mutex<rusqlite::Connection>>,
    interrupt: rusqlite::InterruptHandle,
    limits: Arc<Limits>,
    started: Instant,
    timeout_ms: Option<u32>,
    read_only: bool,
    shown: Mutex<Option<Shown>>,
}

fn error(e: &rusqlite::Error) -> DbError {
    match e {
        rusqlite::Error::SqliteFailure(code, message) => DbError {
            message: message.clone().unwrap_or_else(|| code.to_string()),
            code: Some(code.extended_code.to_string()),
            hint: hint(code.code),
            ..DbError::default()
        },
        rusqlite::Error::SqlInputError {
            error, msg, offset, ..
        } => DbError {
            message: msg.clone(),
            code: Some(error.extended_code.to_string()),
            position: usize::try_from(*offset).ok(),
            ..DbError::default()
        },
        rusqlite::Error::MultipleStatement => {
            DbError::plain("Only one statement runs at a time: end each with a semicolon")
        }
        other => DbError::plain(other.to_string()),
    }
}

fn hint(code: ErrorCode) -> Option<String> {
    let text = match code {
        ErrorCode::NotADatabase => {
            "The file is not a SQLite database, or it is encrypted, which SOCode does not open."
        }
        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => {
            "Another program is writing to the file. Try again when it is done."
        }
        _ => return None,
    };
    Some(text.to_owned())
}

/// A real as SQL writes it, with what makes it a real: `2.0`, `1e21`.
fn real(n: f64) -> String {
    if n.is_infinite() {
        if n > 0. { "9e999" } else { "-9e999" }.to_owned()
    } else {
        format!("{n:?}")
    }
}

fn blob(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2 + 3);
    out.push_str("x'");
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out.push('\'');
    out
}

/// A value as cell text; `None` is NULL. `whole` writes long blobs out.
fn cell(value: ValueRef<'_>, whole: bool, seen: &mut Seen) -> Option<String> {
    Some(match value {
        ValueRef::Null => return None,
        ValueRef::Integer(n) => n.to_string(),
        ValueRef::Real(n) => real(n),
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            seen.partial |= matches!(text, std::borrow::Cow::Owned(_)) || bytes.contains(&0);
            seen.text_like_number |= looks_numeric(&text);
            seen.text_like_blob |= edit::blob_literal(&text);
            text.into_owned()
        }
        ValueRef::Blob(bytes) => {
            seen.blob = true;
            if whole || bytes.len() <= BLOB_SHOWN {
                blob(bytes)
            } else {
                seen.partial = true;
                format!("BLOB ({} bytes)", bytes.len())
            }
        }
    })
}

/// Rows read from one statement.
struct Read {
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
    seen: Vec<Seen>,
    has_more: bool,
    affected: Option<u64>,
    first: Duration,
}

/// Runs one statement and keeps at most `max_rows` rows.
fn read(conn: &rusqlite::Connection, sql: &str, max_rows: usize) -> rusqlite::Result<Read> {
    let started = Instant::now();
    let mut statement = conn.prepare(sql)?;
    let columns: Vec<String> = (statement.column_names().into_iter())
        .map(str::to_owned)
        .collect();
    let width = columns.len();
    let reads = statement.readonly();
    let mut out = Read {
        columns,
        rows: Vec::new(),
        seen: vec![Seen::default(); width],
        has_more: false,
        affected: None,
        first: Duration::ZERO,
    };
    let mut rows = statement.query([])?;
    let mut first = None;
    while let Some(row) = rows.next()? {
        first.get_or_insert_with(|| started.elapsed());
        if out.rows.len() >= max_rows {
            out.has_more = true;
            break;
        }
        let mut cells = Vec::with_capacity(width);
        for (i, seen) in out.seen.iter_mut().enumerate() {
            cells.push(cell(row.get_ref(i)?, false, seen));
        }
        out.rows.push(cells);
    }
    drop(rows);
    out.first = first.unwrap_or_else(|| started.elapsed());
    out.affected = if reads {
        (width > 0).then_some(out.rows.len() as u64)
    } else {
        // `changes()` still holds the last write's count after a CREATE.
        let changes = lex_for(DbKind::Sqlite, sql)
            .tokens
            .iter()
            .any(|t| matches!(t.upper.as_str(), "INSERT" | "UPDATE" | "DELETE" | "REPLACE"))
            && !starts_with(sql, &["CREATE", "DROP", "ALTER"]);
        changes.then(|| conn.changes())
    };
    Ok(out)
}

/// Whether the first word of `sql` is one of `words`.
fn starts_with(sql: &str, words: &[&str]) -> bool {
    (lex_for(DbKind::Sqlite, sql).tokens.first()).is_some_and(|t| words.contains(&t.upper.as_str()))
}

impl SqliteConnection {
    pub async fn connect(source: &DataSource) -> Result<Self, DbError> {
        let path = file_path(source);
        let read_only = source.read_only;
        let timeout_ms = source.statement_timeout_ms;
        blocking(move || Self::open(&path, read_only, timeout_ms)).await
    }

    fn open(
        path: &std::path::Path,
        read_only: bool,
        timeout_ms: Option<u32>,
    ) -> Result<Self, DbError> {
        if path.as_os_str().is_empty() {
            return Err(DbError::plain("Choose a SQLite file"));
        }
        // SQLite would make an empty database out of a mistyped path.
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => {
                return Err(DbError::plain(format!(
                    "{} is a folder, not a SQLite file",
                    path.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(DbError::plain(format!(
                    "There is no file at {}",
                    path.display()
                )));
            }
            Err(e) => {
                return Err(DbError::plain(format!("{}: {e}", path.display())));
            }
        }
        let access = if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        let conn =
            rusqlite::Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)
                .map_err(|e| error(&e))?;
        conn.busy_timeout(BUSY).map_err(|e| error(&e))?;
        // The file is first read here: one that is no database shows now.
        conn.query_row("select count(*) from sqlite_schema", [], |_| Ok(()))
            .map_err(|e| error(&e))?;
        if read_only {
            conn.pragma_update(None, "query_only", true)
                .map_err(|e| error(&e))?;
        }
        let limits = Arc::new(Limits::default());
        let started = Instant::now();
        let held = limits.clone();
        conn.progress_handler(
            2000,
            Some(move || {
                let deadline = held.deadline.load(Ordering::Relaxed);
                held.cancelled.load(Ordering::Relaxed)
                    || (deadline > 0 && started.elapsed().as_millis() as u64 >= deadline)
            }),
        )
        .map_err(|e| error(&e))?;
        Ok(Self {
            interrupt: conn.get_interrupt_handle(),
            conn: Arc::new(Mutex::new(conn)),
            limits,
            started,
            timeout_ms,
            read_only,
            shown: Mutex::new(None),
        })
    }

    pub fn is_closed(&self) -> bool {
        false
    }

    /// Stops the running statement; it then fails with `cancelled` set.
    pub fn cancel(&self) {
        self.limits.cancelled.store(true, Ordering::Release);
        self.interrupt.interrupt();
    }

    /// Runs `work` with the connection, off the async threads.
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, DbError> {
        let conn = self.conn.clone();
        blocking(move || {
            let conn = conn
                .lock()
                .map_err(|_| DbError::plain("The connection failed; reconnect"))?;
            work(&conn)
        })
        .await
    }

    /// [`Self::with`] for what the user started: it can be cancelled, and
    /// ends at the source's statement timeout.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T, DbError> + Send + 'static,
    ) -> Result<T, DbError> {
        self.limits.cancelled.store(false, Ordering::Release);
        let deadline = self.timeout_ms.map_or(0, |ms| {
            (self.started.elapsed().as_millis() as u64 + u64::from(ms)).max(1)
        });
        self.limits.deadline.store(deadline, Ordering::Release);
        let done = self.with(work).await;
        self.limits.deadline.store(0, Ordering::Release);
        let interrupted = |e: &DbError| {
            (e.code.as_deref()).is_some_and(|c| c == rusqlite::ffi::SQLITE_INTERRUPT.to_string())
        };
        done.map_err(|e| {
            if !interrupted(&e) {
                e
            } else if self.limits.cancelled.swap(false, Ordering::AcqRel) {
                DbError {
                    message: "The statement was cancelled".into(),
                    cancelled: true,
                    ..e
                }
            } else {
                DbError {
                    message: format!(
                        "The statement ran longer than the {} ms the data source allows",
                        self.timeout_ms.unwrap_or_default()
                    ),
                    ..e
                }
            }
        })
    }

    /// Refuses what would change data when the source is read-only. The file
    /// is opened read-only as well; this gives the reason in words, and stops
    /// `VACUUM INTO`, which writes a file of its own.
    fn guard(conn: &rusqlite::Connection, sql: &str) -> Result<(), DbError> {
        let reads = conn.prepare(sql).map_err(|e| error(&e))?.readonly();
        if (reads || starts_with(sql, &["BEGIN", "PRAGMA"])) && !starts_with(sql, &["VACUUM"]) {
            return Ok(());
        }
        Err(DbError::plain(
            "This data source is read-only, and the statement would change data. \
             Turn off Read-only in the data source's settings to run it.",
        ))
    }

    /// Runs one statement and keeps at most `max_rows` rows.
    pub async fn execute(&self, statement: &str, max_rows: usize) -> Result<QueryResult, DbError> {
        let started = Instant::now();
        let sql = statement.to_owned();
        let read_only = self.read_only;
        let done = self
            .run(move |conn| {
                if lex_for(DbKind::Sqlite, &sql).tokens.is_empty() {
                    return Ok(None);
                }
                if read_only {
                    Self::guard(conn, &sql)?;
                }
                read(conn, &sql, max_rows).map(Some).map_err(|e| error(&e))
            })
            .await?;
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        let Some(done) = done else {
            return Ok(QueryResult {
                statement: statement.to_owned(),
                columns: Vec::new(),
                rows: Vec::new(),
                affected: None,
                has_more: false,
                execution_ms: elapsed,
                elapsed_ms: elapsed,
            });
        };
        if let Ok(mut shown) = self.shown.lock() {
            *shown = Some(Shown {
                statement: statement.to_owned(),
                columns: done.seen,
            });
        }
        Ok(QueryResult {
            statement: statement.to_owned(),
            columns: (done.columns.into_iter())
                .map(|name| ResultColumn { name })
                .collect(),
            rows: done.rows,
            affected: done.affected,
            has_more: done.has_more,
            execution_ms: done.first.as_secs_f64() * 1000.,
            elapsed_ms: elapsed,
        })
    }

    /// Runs `statement` and streams every row to `path`, blobs whole.
    pub async fn export(
        &self,
        statement: &str,
        path: &std::path::Path,
        format: ExportFormat,
        options: ExportOptions,
    ) -> Result<u64, DbError> {
        let (sql, path, read_only) = (statement.to_owned(), path.to_owned(), self.read_only);
        self.run(move |conn| {
            let io_error =
                |e: std::io::Error| DbError::plain(format!("Could not write the file: {e}"));
            if read_only {
                Self::guard(conn, &sql)?;
            }
            let mut statement = conn.prepare(&sql).map_err(|e| error(&e))?;
            let columns: Vec<String> = (statement.column_names().into_iter())
                .map(str::to_owned)
                .collect();
            let width = columns.len();
            let mut rows = statement.query([]).map_err(|e| error(&e))?;
            // The statement is known to run before the file is made.
            let mut row = rows.next().map_err(|e| error(&e))?;
            let file = std::io::BufWriter::new(std::fs::File::create(&path).map_err(io_error)?);
            let mut writer = RowWriter::new(file, format, columns, options).map_err(io_error)?;
            while let Some(current) = row {
                if format == ExportFormat::SqlInserts {
                    let mut values = Vec::with_capacity(width);
                    for i in 0..width {
                        values.push(edit::exact(current.get_ref(i).map_err(|e| error(&e))?));
                    }
                    writer.insert(&values).map_err(io_error)?;
                    row = rows.next().map_err(|e| error(&e))?;
                    continue;
                }
                let mut cells = Vec::with_capacity(width);
                for i in 0..width {
                    let value = current.get_ref(i).map_err(|e| error(&e))?;
                    cells.push(cell(value, true, &mut Seen::default()));
                }
                let cells: Vec<Option<&str>> = cells.iter().map(|c| c.as_deref()).collect();
                writer.row(&cells).map_err(io_error)?;
                row = rows.next().map_err(|e| error(&e))?;
            }
            writer.finish().map_err(io_error)
        })
        .await
    }

    /// SQLite's version, the file's size and its journal mode.
    pub async fn version(&self) -> Result<String, DbError> {
        self.with(|conn| {
            let size: i64 = conn
                .query_row(
                    "select c.page_count * s.page_size from pragma_page_count c, pragma_page_size s",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| error(&e))?;
            let journal: String = conn
                .query_row("pragma journal_mode", [], |r| r.get(0))
                .map_err(|e| error(&e))?;
            Ok(format!(
                "SQLite {} · {} · {journal} journal",
                rusqlite::version(),
                size_text(size)
            ))
        })
        .await
    }

    /// The plan of `statement` as a tree, from `EXPLAIN QUERY PLAN`. SQLite
    /// gives no costs. `analyze` also runs the statement, which must only
    /// read, and says how long it took and how many rows it gave.
    pub async fn explain_plan(&self, statement: &str, analyze: bool) -> Result<Plan, DbError> {
        let sql = statement.trim().trim_end_matches(';').to_owned();
        self.run(move |conn| {
            let mut explain =
                conn.prepare(&format!("explain query plan {sql}"))
                    .map_err(|mut e| {
                        if let rusqlite::Error::SqlInputError { offset, .. } = &mut e {
                            *offset -= "explain query plan ".len() as i32;
                        }
                        error(&e)
                    })?;
            let steps: Vec<(i64, i64, String)> = explain
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(3)?)))
                .and_then(Iterator::collect)
                .map_err(|e| error(&e))?;
            let mut next = 0;
            let mut root = PlanNode::named(&mut next, "Query plan".into());
            root.children = children(&steps, 0, &mut next);
            let mut plan = Plan {
                root,
                planning_ms: None,
                execution_ms: None,
                analyzed: false,
                costs: false,
                step_times: false,
                raw: None,
            };
            if analyze {
                let mut statement = conn.prepare(&sql).map_err(|e| error(&e))?;
                if !statement.readonly() {
                    return Err(DbError::plain(
                        "Analyze runs the statement, and this one would change data. \
                         Use Explain for its plan.",
                    ));
                }
                let started = Instant::now();
                let mut rows = statement.query([]).map_err(|e| error(&e))?;
                let mut count = 0u64;
                while rows.next().map_err(|e| error(&e))?.is_some() {
                    count += 1;
                }
                let ms = started.elapsed().as_secs_f64() * 1000.;
                plan.analyzed = true;
                plan.execution_ms = Some(ms);
                plan.root.actual = Some(Actual {
                    startup_ms: 0.,
                    total_ms: ms,
                    rows: count as f64,
                    loops: 1.,
                });
            }
            Ok(plan)
        })
        .await
    }
}

/// Runs `work` where it may block.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, DbError> + Send + 'static,
) -> Result<T, DbError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| DbError::plain(e.to_string()))?
}

fn size_text(bytes: i64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else if bytes >= 1e6 {
        format!("{:.1} MB", bytes / 1e6)
    } else {
        format!("{:.0} KB", bytes / 1e3)
    }
}

/// The steps under `parent`. `SEARCH t USING INDEX i (a=?)` names what it
/// does, what it reads and how.
fn children(steps: &[(i64, i64, String)], parent: i64, next: &mut usize) -> Vec<PlanNode> {
    (steps.iter())
        .filter(|(id, of, _)| *of == parent && *id != parent)
        .map(|(id, _, detail)| {
            let read = ["SCAN ", "SEARCH "]
                .iter()
                .find_map(|verb| Some((verb.trim_end(), detail.strip_prefix(verb)?)));
            let mut step = match read {
                Some((verb, rest)) => {
                    let (target, how) = match rest.split_once(" USING ") {
                        Some((target, how)) => (target, Some(how)),
                        None => (rest, None),
                    };
                    let mut step = PlanNode::named(next, verb.to_owned());
                    step.target = Some(target.to_owned());
                    if let Some(how) = how {
                        step.details.push(("Using".into(), how.to_owned()));
                    }
                    step
                }
                None => PlanNode::named(next, detail.clone()),
            };
            step.children = children(steps, *id, next);
            step
        })
        .collect()
}
