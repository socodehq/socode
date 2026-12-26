//! Editing documents in the grid. The statements are shell calls, so the
//! preview shows what mongosh would run. A cell's text does not say its BSON
//! type (`5` may be an int, a long, a double or a string), so the documents
//! a result was made of stay with it, and every value is written with the
//! type it was read with.

use super::shell::{self, Evaluated, Plan};
use super::{error, js_string, run, value, MongoConnection};
use crate::db::conn::DbError;
use crate::db::edit::{
    Applied, ColumnMeta, Dialect, EditTarget, ForeignKey, RowEdit, TableMeta, WriteError,
};
use mongodb::bson::{doc, oid::ObjectId, spec::BinarySubtype, Bson, DateTime, Document};
use mongodb::ClientSession;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// How many versions of a document are kept for undoing edits of it.
const VERSIONS: usize = 50;

/// The documents behind a result, by the text of their `_id`: as they were
/// loaded, then as each write left them.
#[derive(Debug, Default)]
pub struct Documents {
    db: String,
    collection: String,
    /// The result leaves fields out (a projection).
    partial: bool,
    versions: Mutex<HashMap<String, Vec<Document>>>,
    /// A value of the type each field mostly has.
    samples: HashMap<String, Bson>,
}

/// The last result's documents, and why their rows cannot be edited.
pub(super) struct Shown {
    pub statement: String,
    pub db: String,
    pub collection: String,
    pub docs: Vec<Document>,
    pub projected: bool,
    pub refused: Option<&'static str>,
}

// ---- BSON as shell text ----

/// A name JavaScript takes as an object key without quotes.
fn key(name: &str) -> String {
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && (name.chars()).all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && name != "__proto__";
    if plain {
        name.to_owned()
    } else {
        js_string(name)
    }
}

/// Whether a JavaScript object literal keeps these fields and their order:
/// it moves names that are numbers to the front.
fn keeps_order(doc: &Document) -> bool {
    let number = |k: &String| (k.parse::<u32>().ok()).filter(|n| n.to_string() == *k);
    let mut last = None;
    let mut others = false;
    for k in doc.keys() {
        match number(k) {
            Some(n) if others || last.is_some_and(|l| l > n) => return false,
            Some(n) => last = Some(n),
            None => others = true,
        }
        if k == "__proto__" {
            return false;
        }
    }
    true
}

/// A value as the shell text that makes it again, type included.
pub(super) fn literal(value: &Bson) -> String {
    match value {
        Bson::Null | Bson::Undefined => "null".into(),
        Bson::String(s) => js_string(s),
        Bson::Boolean(b) => b.to_string(),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => format!("NumberLong(\"{n}\")"),
        Bson::Double(n) if n.is_finite() && n.fract() != 0. => {
            // As mongosh prints it; JavaScript reads the same double back.
            serde_json::Value::from(*n).to_string()
        }
        Bson::Double(_) => format!("Double({})", value::cell(value).unwrap_or_default()),
        Bson::Decimal128(d) => format!("NumberDecimal(\"{d}\")"),
        Bson::DateTime(at) => match at.try_to_rfc3339_string() {
            Ok(text) if text.starts_with(|c: char| c.is_ascii_digit()) => {
                format!("ISODate(\"{text}\")")
            }
            _ => format!("new Date({})", at.timestamp_millis()),
        },
        Bson::RegularExpression(re) => format!(
            "BSONRegExp({}, {})",
            js_string(&re.pattern),
            js_string(&re.options.to_string())
        ),
        Bson::JavaScriptCode(code) => format!("Code({})", js_string(code)),
        Bson::JavaScriptCodeWithScope(code) => format!(
            "Code({}, {})",
            js_string(&code.code),
            literal(&Bson::Document(code.scope.clone()))
        ),
        Bson::Symbol(s) => format!("BSONSymbol({})", js_string(s)),
        Bson::Array(items) => {
            let items: Vec<String> = items.iter().map(literal).collect();
            format!("[{}]", items.join(", "))
        }
        Bson::Document(doc) if !keeps_order(doc) => {
            let json = value.clone().into_canonical_extjson().to_string();
            format!("EJSON.parse({})", js_string(&json))
        }
        Bson::Document(doc) => object(doc.iter().map(|(k, v)| (k.as_str(), literal(v)))),
        // ObjectId, UUID, BinData, Timestamp, MinKey, MaxKey: the grid's
        // text is the shell's.
        other => value::cell(other).unwrap_or_else(|| "null".into()),
    }
}

fn object<'a>(fields: impl Iterator<Item = (&'a str, String)>) -> String {
    let fields: Vec<String> = fields.map(|(k, v)| format!("{}: {v}", key(k))).collect();
    if fields.is_empty() {
        "{}".into()
    } else {
        format!("{{ {} }}", fields.join(", "))
    }
}

/// `value` as what a filter compares a field with.
fn condition(value: Option<&Bson>) -> String {
    match value {
        // `null` also matches a document without the field.
        None => "null".into(),
        Some(v @ (Bson::Document(_) | Bson::Array(_) | Bson::RegularExpression(_))) => {
            format!("{{ $eq: {} }}", literal(v))
        }
        Some(v) => literal(v),
    }
}

// ---- text into BSON ----

/// `Name("…")` and `Name(…)` as the grid and the shell write them.
fn constructor(text: &str) -> Option<Bson> {
    let text = text.trim();
    let (name, rest) = text.split_once('(')?;
    let inner = rest.strip_suffix(')')?.trim();
    let bare = inner.trim_matches(['"', '\'']);
    Some(match name.trim() {
        "ObjectId" => Bson::ObjectId(ObjectId::parse_str(bare).ok()?),
        "UUID" => uuid(bare)?,
        "ISODate" | "new Date" | "Date" => Bson::DateTime(date(bare)?),
        "NumberLong" | "Long" => Bson::Int64(bare.parse().ok()?),
        "NumberInt" | "Int32" => Bson::Int32(bare.parse().ok()?),
        "NumberDecimal" | "Decimal128" => Bson::Decimal128(bare.parse().ok()?),
        "Double" => Bson::Double(bare.parse().ok()?),
        "MinKey" if inner.is_empty() => Bson::MinKey,
        "MaxKey" if inner.is_empty() => Bson::MaxKey,
        "BinData" => {
            use base64::Engine;
            let (subtype, data) = inner.split_once(',')?;
            Bson::Binary(mongodb::bson::Binary {
                subtype: BinarySubtype::from(subtype.trim().parse::<u8>().ok()?),
                bytes: base64::engine::general_purpose::STANDARD
                    .decode(data.trim().trim_matches(['"', '\'']))
                    .ok()?,
            })
        }
        "Timestamp" => {
            let numbers: Vec<u32> = (inner.split(|c: char| !c.is_ascii_digit()))
                .filter(|n| !n.is_empty())
                .map(|n| n.parse().ok())
                .collect::<Option<_>>()?;
            let [time, increment] = numbers[..] else {
                return None;
            };
            Bson::Timestamp(mongodb::bson::Timestamp { time, increment })
        }
        _ => return None,
    })
}

fn uuid(text: &str) -> Option<Bson> {
    let id = uuid::Uuid::parse_str(text).ok()?;
    Some(Bson::Binary(mongodb::bson::Binary {
        subtype: BinarySubtype::Uuid,
        bytes: id.as_bytes().to_vec(),
    }))
}

/// A date: ISO 8601, in UTC when it names no zone, or milliseconds.
fn date(text: &str) -> Option<DateTime> {
    use chrono::NaiveDateTime;
    let text = text.trim();
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(DateTime::from_millis(at.timestamp_millis()));
    }
    let naive = |text: &str| {
        (["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"].iter())
            .chain(&["%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"])
            .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
    };
    let at = naive(text).or_else(|| naive(&format!("{text} 00:00")));
    at.map(|at| at.and_utc().timestamp_millis())
        .or_else(|| text.parse().ok())
        .map(DateTime::from_millis)
}

/// JSON (relaxed or canonical Extended JSON), `None` when it is not.
fn from_json(text: &str) -> Option<Bson> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    shell::to_bson(&json).ok()
}

/// `new`, with each number of the type `old` has at the same place: JSON
/// text does not tell an int from a long or a decimal.
fn with_types_of(new: Bson, old: &Bson) -> Bson {
    let whole = match &new {
        Bson::Int32(n) => Some(i64::from(*n)),
        Bson::Int64(n) => Some(*n),
        _ => None,
    };
    match (new, old) {
        (Bson::Document(new), Bson::Document(old)) => Bson::Document(
            (new.into_iter())
                .map(|(k, v)| match old.get(&k) {
                    Some(old) => {
                        let v = with_types_of(v, old);
                        (k, v)
                    }
                    None => (k, v),
                })
                .collect(),
        ),
        (Bson::Array(new), Bson::Array(old)) => Bson::Array(
            (new.into_iter().enumerate())
                .map(|(i, v)| match old.get(i).or(old.last()) {
                    Some(old) => with_types_of(v, old),
                    None => v,
                })
                .collect(),
        ),
        (new, old) => match (whole, old) {
            (Some(n), Bson::Int64(_)) => Bson::Int64(n),
            (Some(n), Bson::Double(_)) if n.unsigned_abs() < 1 << 53 => Bson::Double(n as f64),
            _ => new,
        },
    }
}

/// What `text`, typed into a cell, is written as. `like` is the value the
/// cell held, or one of the field's usual type. Text that is no value of
/// that type becomes a call the shell refuses, so nothing is written as a
/// string behind the user's back.
fn typed(text: &str, like: Option<&Bson>) -> String {
    if let Some(like) = like {
        if !matches!(like, Bson::Null | Bson::Undefined)
            && value::cell(like).as_deref() == Some(text)
        {
            return literal(like);
        }
    }
    let made = |value: Option<Bson>, name: &str| {
        (value.or_else(|| constructor(text)))
            .map_or_else(|| format!("{name}({})", js_string(text)), |v| literal(&v))
    };
    let trimmed = text.trim();
    match like {
        Some(Bson::String(_)) => js_string(text),
        Some(Bson::Symbol(_)) => format!("BSONSymbol({})", js_string(text)),
        Some(Bson::Int32(_) | Bson::Int64(_)) => {
            let long = matches!(like, Some(Bson::Int64(_)));
            let whole = trimmed.parse::<i64>().ok().map(|n| match i32::try_from(n) {
                Ok(n) if !long => Bson::Int32(n),
                _ => Bson::Int64(n),
            });
            // An int field may well take 2.5.
            let any = whole.or_else(|| number(trimmed).map(Bson::Double));
            made(any, if long { "NumberLong" } else { "NumberInt" })
        }
        Some(Bson::Double(_)) => made(
            number(trimmed)
                .or(match trimmed {
                    "NaN" => Some(f64::NAN),
                    "Infinity" => Some(f64::INFINITY),
                    "-Infinity" => Some(f64::NEG_INFINITY),
                    _ => None,
                })
                .map(Bson::Double),
            "Double",
        ),
        Some(Bson::Decimal128(_)) => {
            made(trimmed.parse().ok().map(Bson::Decimal128), "NumberDecimal")
        }
        Some(Bson::Boolean(_)) => made(boolean(trimmed).map(Bson::Boolean), "JSON.parse"),
        Some(Bson::ObjectId(_)) => made(
            ObjectId::parse_str(trimmed).ok().map(Bson::ObjectId),
            "ObjectId",
        ),
        Some(Bson::DateTime(_)) => made(date(trimmed).map(Bson::DateTime), "ISODate"),
        Some(Bson::Binary(b)) if b.subtype == BinarySubtype::Uuid => made(uuid(trimmed), "UUID"),
        Some(like @ (Bson::Document(_) | Bson::Array(_))) => made(
            from_json(text).map(|new| with_types_of(new, like)),
            "JSON.parse",
        ),
        // Nothing says what the field holds: read it as the shell would.
        None | Some(Bson::Null | Bson::Undefined) => {
            let json = trimmed.starts_with(['{', '[']).then(|| from_json(text));
            let guess = (constructor(text))
                .or_else(|| json.flatten())
                .or_else(|| match trimmed {
                    "true" => Some(Bson::Boolean(true)),
                    "false" => Some(Bson::Boolean(false)),
                    _ => (plain_number(trimmed))
                        .then(|| from_json(trimmed))
                        .flatten(),
                });
            guess.map_or_else(|| js_string(text), |v| literal(&v))
        }
        Some(Bson::RegularExpression(re)) => {
            // `/pattern/options`, as the grid shows it.
            let parts = (text.strip_prefix('/')).and_then(|rest| rest.rsplit_once('/'));
            let (pattern, options) = parts.unwrap_or((text, ""));
            let options = if parts.is_some() {
                options.to_owned()
            } else {
                re.options.to_string()
            };
            format!(
                "BSONRegExp({}, {})",
                js_string(pattern),
                js_string(&options)
            )
        }
        Some(Bson::JavaScriptCode(_) | Bson::JavaScriptCodeWithScope(_)) => {
            format!("Code({})", js_string(text))
        }
        Some(_) => made(None, "JSON.parse"),
    }
}

fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A number no string would be mistaken for: `007` and `+1` stay text.
fn plain_number(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let leading = body.len() > 1 && body.starts_with('0') && !body.starts_with("0.");
    body.starts_with(|c: char| c.is_ascii_digit())
        && !leading
        && (body.bytes()).all(|b| b.is_ascii_digit() || b == b'.')
        && number(text).is_some()
}

fn boolean(text: &str) -> Option<bool> {
    match text.to_lowercase().as_str() {
        "true" | "t" | "1" => Some(true),
        "false" | "f" | "0" => Some(false),
        _ => None,
    }
}

/// The call that finds the documents whose `field` reads as `cell`,
/// whatever type it is stored as.
pub fn find_by(db: &str, collection: &str, field: &str, cell: &str) -> String {
    let mut forms = vec![js_string(cell)];
    let mut add = |form: String| {
        if !forms.contains(&form) {
            forms.push(form);
        }
    };
    add(typed(cell, None));
    if let Ok(id) = ObjectId::parse_str(cell.trim()) {
        add(literal(&Bson::ObjectId(id)));
    }
    if let Some(id) = uuid(cell.trim()) {
        add(literal(&id));
    }
    if cell.contains('-') {
        if let Some(at) = date(cell) {
            add(literal(&Bson::DateTime(at)));
        }
    }
    let wanted = match &forms[..] {
        [one] => one.clone(),
        many => format!("{{ $in: [{}] }}", many.join(", ")),
    };
    format!(
        "{}.find({})",
        target_text(db, collection),
        object([(field, wanted)].into_iter())
    )
}

fn target_text(db: &str, collection: &str) -> String {
    format!(
        "db.getSiblingDB({}).getCollection({})",
        js_string(db),
        js_string(collection)
    )
}

/// The document of these fields and cell texts, each read as the shell
/// would read it: nothing else says what they hold.
pub(crate) fn document<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    object(fields.map(|(name, cell)| (name, typed(cell, None))))
}

type Cells<'a> = &'a [Option<String>];

fn cell_of(row: Cells<'_>, ix: usize) -> Option<&str> {
    row.get(ix)?.as_deref()
}

/// The result's own columns, with their field names.
fn fields(target: &EditTarget) -> impl Iterator<Item = (usize, &str)> {
    (target.columns.iter().enumerate())
        .filter_map(|(ix, name)| Some((ix, name.as_deref()?)))
        .filter(|(ix, _)| !target.locked.contains(ix))
}

impl Documents {
    fn call(&self, method: &str, args: &[String]) -> String {
        format!(
            "{}.{method}({})",
            target_text(&self.db, &self.collection),
            args.join(", ")
        )
    }

    /// The document shown as `row`: the newest version of it whose fields
    /// read as the row's cells do.
    fn version(&self, target: &EditTarget, row: Cells<'_>) -> Option<Document> {
        let id = cell_of(row, *target.key.first()?)?;
        let versions = self.versions.lock().ok()?;
        (versions.get(id)?.iter().rev())
            .find(|doc| {
                fields(target).all(|(ix, name)| {
                    doc.get(name).and_then(value::cell).as_deref() == cell_of(row, ix)
                })
            })
            .cloned()
    }

    /// The `_id` shown as `row`'s, with its type.
    fn id(&self, target: &EditTarget, row: Cells<'_>) -> String {
        let text = (target.key.first()).and_then(|ix| cell_of(row, *ix));
        let known = text.and_then(|text| {
            let versions = self.versions.lock().ok()?;
            versions.get(text)?.last()?.get("_id").cloned()
        });
        match (known, text) {
            (Some(id), _) => condition(Some(&id)),
            (None, Some(text)) => typed(text, self.samples.get("_id")),
            (None, None) => "null".into(),
        }
    }

    /// The filter that finds `row` while the fields `ixs` still hold what
    /// it shows.
    fn filter(
        &self,
        target: &EditTarget,
        row: Cells<'_>,
        ixs: impl Iterator<Item = usize>,
    ) -> String {
        let doc = self.version(target, row);
        let mut parts = vec![("_id", self.id(target, row))];
        for ix in ixs {
            let Some(name) = target.columns.get(ix).and_then(|n| n.as_deref()) else {
                continue;
            };
            if name == "_id" || target.locked.contains(&ix) {
                continue;
            }
            let held = match (&doc, cell_of(row, ix)) {
                (Some(doc), _) => condition(doc.get(name)),
                (None, None) => "null".into(),
                (None, Some(text)) => {
                    let text = typed(text, self.samples.get(name));
                    if text.starts_with(['{', '[']) {
                        format!("{{ $eq: {text} }}")
                    } else {
                        text
                    }
                }
            };
            parts.push((name, held));
        }
        object(parts.into_iter())
    }

    fn change(
        &self,
        target: &EditTarget,
        row: Cells<'_>,
        set: Vec<(&str, String)>,
        unset: Vec<&str>,
        ixs: impl Iterator<Item = usize>,
    ) -> String {
        let mut parts = Vec::new();
        if !set.is_empty() {
            parts.push(("$set", object(set.into_iter())));
        }
        if !unset.is_empty() {
            let unset = unset.into_iter().map(|name| (name, "\"\"".to_owned()));
            parts.push(("$unset", object(unset)));
        }
        self.call(
            "findOneAndUpdate",
            &[
                self.filter(target, row, ixs),
                object(parts.into_iter()),
                "{ returnDocument: \"after\" }".into(),
            ],
        )
    }

    /// Writes `edit`, with the fields in `removed` taken out of the document.
    pub(crate) fn update(&self, target: &EditTarget, edit: &RowEdit, removed: &[usize]) -> String {
        let doc = self.version(target, &edit.original);
        let (mut set, mut unset) = (Vec::new(), Vec::new());
        for (ix, cell) in &edit.changes {
            let name = target.columns[*ix].as_deref().unwrap_or_default();
            if removed.contains(ix) {
                unset.push(name);
                continue;
            }
            let held = (doc.as_ref().and_then(|doc| doc.get(name)))
                .filter(|v| !matches!(v, Bson::Null | Bson::Undefined));
            let new = match cell {
                None => "null".into(),
                Some(text) => typed(text, held.or(self.samples.get(name))),
            };
            set.push((name, new));
        }
        let ixs = edit.changes.iter().map(|(ix, _)| *ix);
        self.change(target, &edit.original, set, unset, ixs)
    }

    /// Puts back what `edit` changed, on the document shown as `after`: the
    /// exact values, and no field where there was none.
    pub(crate) fn undo_update(
        &self,
        target: &EditTarget,
        edit: &RowEdit,
        after: Cells<'_>,
    ) -> String {
        let doc = self.version(target, &edit.original);
        let (mut set, mut unset) = (Vec::new(), Vec::new());
        for (ix, _) in &edit.changes {
            let name = target.columns[*ix].as_deref().unwrap_or_default();
            match (&doc, cell_of(&edit.original, *ix)) {
                (Some(doc), _) => match doc.get(name) {
                    Some(old) => set.push((name, literal(old))),
                    None => unset.push(name),
                },
                (None, None) => unset.push(name),
                (None, Some(text)) => set.push((name, typed(text, self.samples.get(name)))),
            }
        }
        let ixs = edit.changes.iter().map(|(ix, _)| *ix);
        self.change(target, after, set, unset, ixs)
    }

    pub(crate) fn insert(&self, target: &EditTarget, values: &[(usize, Option<String>)]) -> String {
        // `_id` first, as the server stores it.
        let mut values: Vec<_> = values.iter().collect();
        values.sort_by_key(|(ix, _)| (!target.key.contains(ix), *ix));
        let fields = values.into_iter().map(|(ix, cell)| {
            let name = target.columns[*ix].as_deref().unwrap_or_default();
            let new = match cell {
                None => "null".into(),
                Some(text) => typed(text, self.samples.get(name)),
            };
            (name, new)
        });
        self.call("insertOne", &[object(fields)])
    }

    /// Deletes the document while every field shown still holds its value.
    pub(crate) fn delete(&self, target: &EditTarget, row: Cells<'_>) -> String {
        self.call(
            "findOneAndDelete",
            &[self.filter(target, row, 0..target.columns.len())],
        )
    }

    pub(crate) fn undo_insert(&self, target: &EditTarget, row: Cells<'_>) -> String {
        self.call(
            "findOneAndDelete",
            &[self.filter(target, row, std::iter::empty())],
        )
    }

    /// Inserts the whole document a delete returned as `columns` and `cells`.
    pub(crate) fn undo_delete(
        &self,
        target: &EditTarget,
        columns: &[String],
        cells: Cells<'_>,
    ) -> String {
        let id = columns.iter().position(|c| c == "_id");
        let known = id.and_then(|at| cell_of(cells, at)).and_then(|id| {
            let versions = self.versions.lock().ok()?;
            versions.get(id)?.last().cloned()
        });
        match known {
            Some(doc) => self.call("insertOne", &[literal(&Bson::Document(doc))]),
            None => {
                let row = target.returned(columns, cells.to_vec());
                let ixs = (target.columns.iter().enumerate())
                    .filter(|(_, c)| c.is_some())
                    .map(|(ix, _)| ix);
                let values: Vec<_> = ixs.zip(row).filter(|(_, cell)| cell.is_some()).collect();
                self.insert(target, &values)
            }
        }
    }

    /// The shown fields of a row and their values; a field the document
    /// lacks is left out.
    fn shown<'t>(&self, target: &'t EditTarget, row: Cells<'_>) -> Vec<(&'t str, String)> {
        let doc = self.version(target, row);
        (fields(target))
            .filter_map(|(ix, name)| {
                let value = match &doc {
                    Some(doc) => literal(doc.get(name)?),
                    None => typed(cell_of(row, ix)?, self.samples.get(name)),
                };
                Some((name, value))
            })
            .collect()
    }

    /// A shown row as an `insertOne`, for the clipboard.
    pub(crate) fn row_insert(&self, target: &EditTarget, row: Cells<'_>) -> String {
        let fields = self.shown(target, row);
        self.call("insertOne", &[object(fields.into_iter())]) + ";"
    }

    /// A shown row as an `updateOne` by its `_id`.
    pub(crate) fn row_update(&self, target: &EditTarget, row: Cells<'_>) -> String {
        let set = (self.shown(target, row).into_iter()).filter(|(name, _)| *name != "_id");
        let args = [
            object([("_id", self.id(target, row))].into_iter()),
            object([("$set", object(set))].into_iter()),
        ];
        self.call("updateOne", &args) + ";"
    }

    /// The call that reads the document `row` refers to through `key`.
    pub(crate) fn referenced(
        &self,
        target: &EditTarget,
        key: &ForeignKey,
        row: Cells<'_>,
    ) -> Option<String> {
        let name = key.columns.first()?;
        let ix = (target.columns.iter()).position(|c| c.as_ref() == Some(name))?;
        let text = cell_of(row, ix)?;
        let held = self.version(target, row).and_then(|d| d.get(name).cloned());
        let (id, db) = match held {
            Some(Bson::Document(link)) => (
                condition(link.get("$id")),
                link.get_str("$db").unwrap_or(&key.schema).to_owned(),
            ),
            Some(value) => (condition(Some(&value)), key.schema.clone()),
            None => (typed(text, self.samples.get(name)), key.schema.clone()),
        };
        Some(format!(
            "{}.find({})",
            target_text(&db, &key.table),
            object([("_id", id)].into_iter())
        ))
    }

    /// Whether the result leaves out fields of its documents.
    pub(crate) fn is_partial(&self) -> bool {
        self.partial
    }

    /// Keeps a document a write returned.
    fn learn(&self, doc: &Document) {
        let Some(id) = doc.get("_id").and_then(value::cell) else {
            return;
        };
        if let Ok(mut versions) = self.versions.lock() {
            let versions = versions.entry(id).or_default();
            versions.push(doc.clone());
            if versions.len() > VERSIONS {
                versions.remove(0);
            }
        }
    }
}

// ---- what a result can be edited as ----

/// Why the documents of a `find` cannot be written back, from its command.
pub(super) fn find_refusal(command: &Document) -> (bool, Option<&'static str>) {
    if command.contains_key("returnKey") || command.contains_key("showRecordId") {
        return (
            true,
            Some("The result does not show the documents as stored"),
        );
    }
    let Ok(projection) = command.get_document("projection") else {
        return (false, None);
    };
    let plain = projection.iter().all(|(name, v)| {
        !name.contains('.')
            && matches!(
                v,
                Bson::Boolean(_) | Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_)
            )
    });
    let refused =
        (!plain).then_some("The projection changes the documents: some fields are not as stored");
    (!projection.is_empty(), refused)
}

/// Why the documents of a pipeline cannot be written back.
pub(super) fn pipeline_refusal(command: &Document) -> Option<&'static str> {
    const KEEP: [&str; 5] = ["$match", "$sort", "$limit", "$skip", "$sample"];
    let keeps = command.get_array("pipeline").is_ok_and(|stages| {
        (stages.iter()).all(|s| {
            s.as_document()
                .is_some_and(|s| s.keys().all(|k| KEEP.contains(&k.as_str())))
        })
    });
    (!keeps).then_some("The pipeline makes documents of its own")
}

fn base_type(value: &Bson) -> &'static str {
    match value {
        Bson::Boolean(_) => "bool",
        Bson::String(_) => "text",
        Bson::Document(_) | Bson::Array(_) => "json",
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => "numeric",
        // Shown as `ObjectId("…")` and the like.
        _ => "bson",
    }
}

/// The value whose type most of `values` share, and whether all do.
fn common<'a>(values: impl Iterator<Item = &'a Bson>) -> Option<(&'a Bson, bool)> {
    let mut kinds: Vec<(&'static str, &Bson, usize)> = Vec::new();
    for v in values.filter(|v| !matches!(v, Bson::Null | Bson::Undefined)) {
        let name = value::type_name(v);
        match kinds.iter_mut().find(|(n, _, _)| *n == name) {
            Some(kind) => kind.2 += 1,
            None => kinds.push((name, v, 1)),
        }
    }
    let uniform = (kinds.iter()).all(|(_, v, _)| base_type(v) == base_type(kinds[0].1));
    (kinds.into_iter())
        .max_by_key(|(_, _, n)| *n)
        .map(|(_, v, _)| (v, uniform))
}

/// The collection a field's name points to: `user_id`, `userId` (and, for an
/// ObjectId, `user`) go to `user` or `users`.
fn collection_for<'a>(field: &str, value: &Bson, collections: &'a [String]) -> Option<&'a String> {
    let plain = |s: &str| s.replace('_', "").to_lowercase();
    let stem = (field.strip_suffix("_id"))
        .or_else(|| field.strip_suffix("Id"))
        .or_else(|| field.strip_suffix("ID"));
    let stem = match (stem, value) {
        (Some(stem), _) => stem,
        (None, Bson::ObjectId(_)) => field,
        _ => return None,
    };
    let stem = plain(stem);
    if stem.is_empty() {
        return None;
    }
    let mut names = vec![stem.clone(), format!("{stem}s"), format!("{stem}es")];
    if let Some(root) = stem.strip_suffix('y') {
        names.push(format!("{root}ies"));
    }
    (names.iter()).find_map(|name| collections.iter().find(|c| plain(c) == *name))
}

/// What the collection's `$jsonSchema` says of `field`: required, its enum.
fn rule(schema: Option<&Document>, field: &str) -> (bool, Vec<String>) {
    let required = schema
        .and_then(|s| s.get_array("required").ok())
        .is_some_and(|names| names.iter().any(|n| n.as_str() == Some(field)));
    let labels = schema
        .and_then(|s| {
            let values = (s.get_document("properties").ok()?)
                .get_document(field)
                .ok()?
                .get_array("enum")
                .ok()?;
            (values.iter().filter(|v| !matches!(v, Bson::Null)))
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or_default();
    (required, labels)
}

impl MongoConnection {
    /// The collection the documents of `statement`, which ran last, are
    /// written back to.
    pub async fn edit_target(&self, statement: &str) -> Result<EditTarget, &'static str> {
        let shown = (self.shown.lock().ok())
            .and_then(|mut shown| shown.take())
            .filter(|shown| shown.statement == statement)
            .ok_or("Only the documents of a find can be edited")?;
        if let Some(reason) = shown.refused {
            return Err(reason);
        }
        if shown.collection.starts_with("system.") {
            return Err("The server keeps this collection for itself");
        }
        if shown.docs.iter().any(|d| !d.contains_key("_id")) {
            return Err("No _id in the result");
        }
        let info = (self.info(&shown.db, &shown.collection).await)
            .map_err(|_| "The collection could not be read")?;
        match info.as_ref().and_then(|i| i.get_str("type").ok()) {
            Some("view") => return Err("The rows of a view cannot be edited"),
            Some("timeseries") => return Err("A time series collection cannot be edited"),
            _ => {}
        }
        let mut versions: HashMap<String, Vec<Document>> = HashMap::new();
        for doc in &shown.docs {
            let id = doc.get("_id").and_then(value::cell).unwrap_or_default();
            let kept = versions.entry(id).or_default();
            if !kept.is_empty() {
                // `1` and `"1"`: the grid could not tell which row is meant.
                return Err("Two documents have an _id that reads the same");
            }
            kept.push(doc.clone());
        }
        let names = value::columns(&shown.docs);
        let names = if names.is_empty() {
            vec!["_id".to_owned()]
        } else {
            names
        };
        let of = |docs: &[Document], name: &str| {
            (common(docs.iter().filter_map(|d| d.get(name)))).map(|(v, u)| (v.clone(), u))
        };
        let mut types: Vec<Option<(Bson, bool)>> =
            names.iter().map(|n| of(&shown.docs, n)).collect();
        if types.iter().any(Option::is_none) {
            // A field with no value here may have some elsewhere.
            let more = self.sample(&shown.db, &shown.collection, 100).await;
            let more = more.unwrap_or_default();
            for (name, kind) in names.iter().zip(&mut types) {
                if kind.is_none() {
                    *kind = of(&more, name);
                }
            }
        }
        let schema = info.as_ref().and_then(|i| {
            (i.get_document("options")
                .ok()?
                .get_document("validator")
                .ok()?)
            .get_document("$jsonSchema")
            .ok()
        });
        let collections = self.collection_names(&shown.db).await.unwrap_or_default();
        let described = value::infer_fields(&shown.docs);
        let mut meta = TableMeta::default();
        for (name, kind) in names.iter().zip(&types) {
            let (required, labels) = rule(schema, name);
            meta.columns.push(ColumnMeta {
                name: name.clone(),
                type_name: (described.iter().find(|f| &f.name == name))
                    .map(|f| f.type_name.clone())
                    .unwrap_or_default(),
                base_type: match kind {
                    Some((v, true)) => base_type(v).into(),
                    _ => String::new(),
                },
                nullable: name != "_id" && !required,
                // The server makes an `_id` for a document without one.
                identity: (name == "_id").then_some(false),
                labels,
                ..ColumnMeta::default()
            });
            let Some((value, _)) = kind.as_ref().filter(|_| name != "_id") else {
                continue;
            };
            let linked = match value {
                Bson::Document(link) => link.get_str("$ref").ok().map(str::to_owned),
                other => collection_for(name, other, &collections).cloned(),
            };
            if let Some(table) = linked {
                meta.foreign_keys.push(ForeignKey {
                    name: name.clone(),
                    columns: vec![name.clone()],
                    schema: shown.db.clone(),
                    table,
                    ref_columns: vec!["_id".into()],
                });
            }
        }
        let documents = Arc::new(Documents {
            db: shown.db.clone(),
            collection: shown.collection.clone(),
            partial: shown.projected,
            versions: Mutex::new(versions),
            samples: (names.iter().cloned().zip(types))
                .filter_map(|(name, kind)| Some((name, kind?.0)))
                .collect(),
        });
        if let Ok(mut live) = self.documents.lock() {
            live.retain(|d| d.strong_count() > 0);
            live.push(Arc::downgrade(&documents));
        }
        // `$set` reads these names as paths and operators.
        let locked = (names.iter().enumerate())
            .filter(|(_, n)| n.contains('.') || n.starts_with('$') || *n == "__proto__")
            .map(|(ix, _)| ix)
            .collect();
        Ok(EditTarget {
            schema: shown.db,
            table: shown.collection,
            key: vec![names.iter().position(|n| n == "_id").unwrap_or(0)],
            columns: names.into_iter().map(Some).collect(),
            meta,
            dialect: Dialect::Mongo(documents),
            locked,
        })
    }

    fn learn(&self, plan: &Plan, doc: &Document) {
        let live = self.documents.lock().map(|l| l.clone()).unwrap_or_default();
        for documents in live.iter().filter_map(std::sync::Weak::upgrade) {
            if documents.db == plan.db && Some(&documents.collection) == plan.collection.as_ref() {
                documents.learn(doc);
            }
        }
    }

    /// Whether the server has transactions: a replica set or a sharded
    /// cluster does, a standalone server does not.
    async fn has_transactions(&self) -> bool {
        self.command("admin", doc! { "hello": 1 })
            .await
            .is_ok_and(|h| h.contains_key("setName") || h.get_str("msg") == Ok("isdbgrid"))
    }

    /// Runs `statements` all or nothing. Where the server has transactions
    /// they run in one; a standalone server has none, so there every
    /// document is checked first and what was written is taken back when a
    /// later statement fails all the same.
    pub async fn write_statements(&self, statements: &[String]) -> Result<Applied, WriteError> {
        let failed = |at: Option<usize>, e: DbError| WriteError {
            at,
            message: e.message,
            detail: e.detail,
            hint: e.hint,
            ..WriteError::default()
        };
        if self.read_only {
            return Err(failed(None, DbError::plain("Read-only data source")));
        }
        let shell = self.shell().map_err(|e| failed(None, e))?;
        let mut writes = Vec::new();
        for (at, statement) in statements.iter().enumerate() {
            let evaluated = shell.eval(statement, &self.current_db()).await;
            let write = match evaluated.map_err(|e| failed(Some(at), e))? {
                Evaluated::Plan(plan) => Write::of(plan).map_err(|e| failed(Some(at), e))?,
                _ => {
                    let e = DbError::plain("The statement is not a write");
                    return Err(failed(Some(at), e));
                }
            };
            writes.push(write);
        }
        let docs = if self.has_transactions().await {
            self.write_in_transaction(&writes).await?
        } else {
            self.write_in_order(&writes).await?
        };
        let mut applied = Applied::default();
        for (write, doc) in writes.iter().zip(docs) {
            self.learn(&write.plan, &doc);
            let columns = value::columns(std::slice::from_ref(&doc));
            let cells = value::row(&doc, &columns);
            applied.rows.push((columns, cells));
        }
        Ok(applied)
    }

    async fn write_in_transaction(&self, writes: &[Write]) -> Result<Vec<Document>, WriteError> {
        let failed = |e: mongodb::error::Error| {
            let e = error(&e);
            WriteError {
                message: e.message,
                ..WriteError::default()
            }
        };
        let mut session = self.client.start_session().await.map_err(failed)?;
        session.start_transaction().await.map_err(failed)?;
        let mut docs = Vec::new();
        for (at, write) in writes.iter().enumerate() {
            match self.apply(write, Some(&mut session)).await {
                Ok(doc) => docs.push(doc),
                Err(e) => {
                    let _ = session.abort_transaction().await;
                    return Err(WriteError { at: Some(at), ..e });
                }
            }
        }
        session.commit_transaction().await.map_err(failed)?;
        Ok(docs)
    }

    async fn write_in_order(&self, writes: &[Write]) -> Result<Vec<Document>, WriteError> {
        // What each document is now: a filter that finds nothing stops all
        // of it before the first write, and a failure later goes back here.
        let mut before = Vec::new();
        for (at, write) in writes.iter().enumerate() {
            before.push(
                self.current(write)
                    .await
                    .map_err(|e| WriteError { at: Some(at), ..e })?,
            );
        }
        let mut docs: Vec<Document> = Vec::new();
        for (at, write) in writes.iter().enumerate() {
            match self.apply(write, None).await {
                Ok(doc) => docs.push(doc),
                Err(e) => {
                    let mut partly_written = false;
                    for i in (0..docs.len()).rev() {
                        let back = self.take_back(&writes[i], before[i].as_ref(), &docs[i]);
                        partly_written |= back.await.is_err();
                    }
                    return Err(WriteError {
                        at: Some(at),
                        partly_written,
                        ..e
                    });
                }
            }
        }
        Ok(docs)
    }

    /// The document `write` will change, as it is; `None` for an insert.
    async fn current(&self, write: &Write) -> Result<Option<Document>, WriteError> {
        let Change::Modify { query, .. } = &write.change else {
            return Ok(None);
        };
        let command = doc! { "find": write.collection(), "filter": query.clone(), "limit": 1 };
        let found = self.cursor(&write.plan.db, command, 1).await;
        match found {
            Ok((docs, _)) if !docs.is_empty() => Ok(docs.into_iter().next()),
            Ok(_) => Err(WriteError {
                matched: Some(0),
                ..WriteError::default()
            }),
            Err(e) => Err(WriteError {
                message: e.message,
                ..WriteError::default()
            }),
        }
    }

    /// Runs one write and gives back its document: as stored after an insert
    /// or an update, as it was before a delete.
    async fn apply(
        &self,
        write: &Write,
        session: Option<&mut ClientSession>,
    ) -> Result<Document, WriteError> {
        let refused = |e: DbError| WriteError {
            message: e.message,
            detail: e.detail,
            ..WriteError::default()
        };
        let command = write.command();
        let db = self.db(&write.plan.db);
        let reply = match session {
            Some(session) => db.run_command(command).session(session).await,
            None => db.run_command(command).await,
        };
        let reply = reply.map_err(|e| refused(error(&e)))?;
        match &write.change {
            Change::Insert(doc) => {
                run::check_write(&reply).map_err(refused)?;
                Ok(doc.clone())
            }
            Change::Modify { .. } => {
                (reply.get_document("value").cloned()).map_err(|_| WriteError {
                    matched: Some(0),
                    ..WriteError::default()
                })
            }
        }
    }

    /// Undoes a write that went through, unless someone changed the
    /// document since.
    async fn take_back(
        &self,
        write: &Write,
        before: Option<&Document>,
        after: &Document,
    ) -> Result<(), WriteError> {
        let id = after.get("_id").cloned().unwrap_or(Bson::Null);
        let change = match (&write.change, before) {
            (Change::Insert(_), _) => Change::Modify {
                query: doc! { "_id": id },
                update: None,
            },
            (Change::Modify { update: None, .. }, _) => Change::Insert(after.clone()),
            (Change::Modify { .. }, Some(before)) => {
                let mut query = doc! { "_id": id };
                for (name, value) in after {
                    if name != "_id" && !name.contains('.') && !name.starts_with('$') {
                        query.insert(name.clone(), doc! { "$eq": value.clone() });
                    }
                }
                Change::Modify {
                    query,
                    update: Some(Bson::Document(before.clone())),
                }
            }
            (Change::Modify { .. }, None) => return Ok(()),
        };
        let back = Write {
            plan: write.plan.clone(),
            change,
        };
        self.apply(&back, None).await.map(|_| ())
    }
}

/// One of the writes an [`EditTarget`] makes, read back from its text.
struct Write {
    plan: Plan,
    change: Change,
}

enum Change {
    Insert(Document),
    /// Finds one document, and updates it or, without an update, deletes it.
    Modify {
        query: Document,
        update: Option<Bson>,
    },
}

impl Write {
    fn of(plan: Plan) -> Result<Self, DbError> {
        let change = match plan.method.as_str() {
            "insertOne" => {
                let doc = plan.doc_arg(0, "the document")?;
                Change::Insert(if doc.contains_key("_id") {
                    doc
                } else {
                    let mut with_id = doc! { "_id": ObjectId::new() };
                    with_id.extend(doc);
                    with_id
                })
            }
            "findOneAndUpdate" => Change::Modify {
                query: plan.doc_arg(0, "the filter")?,
                update: Some(plan.arg(1)?.unwrap_or(Bson::Null)),
            },
            "findOneAndDelete" => Change::Modify {
                query: plan.doc_arg(0, "the filter")?,
                update: None,
            },
            other => {
                return Err(DbError::plain(format!(
                    "{other}() does not write one document"
                )))
            }
        };
        Ok(Self { plan, change })
    }

    fn collection(&self) -> &str {
        self.plan.collection.as_deref().unwrap_or_default()
    }

    fn command(&self) -> Document {
        match &self.change {
            Change::Insert(doc) => {
                doc! { "insert": self.collection(), "documents": [doc.clone()], "ordered": true }
            }
            Change::Modify { query, update } => {
                let mut command =
                    doc! { "findAndModify": self.collection(), "query": query.clone() };
                match update {
                    Some(update) => command.extend(doc! { "update": update.clone(), "new": true }),
                    None => command.extend(doc! { "remove": true }),
                }
                command
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(docs: Vec<Document>) -> EditTarget {
        let names = value::columns(&docs);
        let samples = (names.iter())
            .filter_map(|n| {
                let (v, _) = common(docs.iter().filter_map(|d| d.get(n)))?;
                Some((n.clone(), v.clone()))
            })
            .collect();
        let documents = Documents {
            db: "shop".into(),
            collection: "orders".into(),
            samples,
            ..Documents::default()
        };
        docs.iter().for_each(|d| documents.learn(d));
        EditTarget {
            schema: "shop".into(),
            table: "orders".into(),
            key: vec![0],
            columns: names.into_iter().map(Some).collect(),
            dialect: Dialect::Mongo(Arc::new(documents)),
            ..EditTarget::default()
        }
    }

    fn row(target: &EditTarget, doc: &Document) -> Vec<Option<String>> {
        let names: Vec<String> = target.columns.iter().flatten().cloned().collect();
        value::row(doc, &names)
    }

    const AT: &str = "db.getSiblingDB(\"shop\").getCollection(\"orders\")";

    /// Every BSON type the shell can write comes back as it was.
    #[test]
    fn literals_make_the_same_value_again() {
        let shell = shell::Shell::new().unwrap();
        let values = doc! {
            "int": 5, "long": 5_i64, "big": i64::MAX, "double": 2.5, "whole": 2.0, "tiny": 1e-300,
            "huge": 1e300, "nan": f64::NAN, "inf": f64::NEG_INFINITY,
            "decimal": Bson::Decimal128("1.50".parse().unwrap()),
            "text": "it's \"q\" \\ \n \u{2028} é", "yes": true, "none": Bson::Null,
            "id": ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap(),
            "at": DateTime::from_millis(1_704_164_645_123), "old": DateTime::from_millis(-1),
            "uuid": uuid("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap(),
            "bin": constructor("BinData(0, \"AAEC\")").unwrap(),
            "stamp": Bson::Timestamp(mongodb::bson::Timestamp { time: 7, increment: 2 }),
            "re": Bson::RegularExpression(mongodb::bson::Regex { pattern: "a/b\\d".into(), options: "i".into() }),
            "code": Bson::JavaScriptCode("return 1".into()),
            "min": Bson::MinKey, "max": Bson::MaxKey,
            "nested": { "a-b": [1, 2_i64, { "c": 3.0 }], "$ref": "x", "$id": 1 },
            // JavaScript would put `2` before `z`.
            "numbered": { "z": 1, "2": 2, "1": 3_i64 },
            "ordered": { "1": 1, "2": 2, "z": 3 },
        };
        let statement = format!(
            "db.t.insertOne({})",
            literal(&Bson::Document(values.clone()))
        );
        let evaluated = crate::db::runtime::runtime().block_on(shell.eval(&statement, "shop"));
        let Evaluated::Plan(plan) = evaluated.unwrap() else {
            panic!("not a plan")
        };
        let back = plan.doc_arg(0, "the document").unwrap();
        for ((name, a), (other, b)) in values.iter().zip(&back) {
            assert_eq!(name, other);
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "{name}");
        }
        assert_eq!(values.len(), back.len());
    }

    #[test]
    fn an_update_writes_values_with_the_type_they_had() {
        let doc = doc! {
            "_id": 7, "n": 1_i64, "price": 2.0, "name": "a", "tags": [1_i64, 2.0],
            "at": DateTime::from_millis(0), "gone": Bson::Null,
        };
        let target = target(vec![doc.clone(), doc! { "_id": 8, "extra": true }]);
        let original = row(&target, &doc);
        let set = |ix: usize, text: Option<&str>| {
            target.update_sql(&RowEdit {
                row: 0,
                original: original.clone(),
                changes: vec![(ix, text.map(str::to_owned))],
            })
        };
        let written = |filter: &str, change: &str| {
            format!(
                "{AT}.findOneAndUpdate({{ _id: 7, {filter} }}, {change}, {{ returnDocument: \"after\" }})"
            )
        };
        assert_eq!(
            set(1, Some("2")),
            written("n: NumberLong(\"1\")", "{ $set: { n: NumberLong(\"2\") } }")
        );
        assert_eq!(
            set(2, Some("3")),
            written("price: Double(2)", "{ $set: { price: Double(3) } }")
        );
        assert_eq!(
            set(3, Some("5")),
            written("name: \"a\"", "{ $set: { name: \"5\" } }"),
            "a string stays one"
        );
        assert_eq!(
            set(4, Some("[3, 4, 5]")),
            written(
                "tags: { $eq: [NumberLong(\"1\"), Double(2)] }",
                "{ $set: { tags: [NumberLong(\"3\"), Double(4), Double(5)] } }"
            )
        );
        assert_eq!(
            set(5, Some("2024-01-02 03:04")),
            written(
                "at: ISODate(\"1970-01-01T00:00:00Z\")",
                "{ $set: { at: ISODate(\"2024-01-02T03:04:00Z\") } }"
            )
        );
        assert_eq!(
            set(6, None),
            written("gone: null", "{ $set: { gone: null } }")
        );
        // The field another document has: its type, on one without it.
        assert_eq!(
            set(7, Some("false")),
            written("extra: null", "{ $set: { extra: false } }")
        );
        let edit = RowEdit {
            row: 0,
            original: original.clone(),
            changes: vec![(3, None), (1, Some("9".into()))],
        };
        assert_eq!(
            target.update_sql_with(&edit, &[3]),
            written(
                "name: \"a\", n: NumberLong(\"1\")",
                "{ $set: { n: NumberLong(\"9\") }, $unset: { name: \"\" } }"
            )
        );
        assert_eq!(target.refusal(0), Some("A document's _id cannot change"));
        assert_eq!(target.refusal(1), None);
    }

    #[test]
    fn text_of_another_type_is_refused_by_the_shell_and_not_stored_as_a_string() {
        let shell = shell::Shell::new().unwrap();
        for like in [
            Bson::Int32(1),
            Bson::Int64(1),
            Bson::Double(1.),
            Bson::Decimal128("1".parse().unwrap()),
            Bson::Boolean(true),
            Bson::ObjectId(ObjectId::new()),
            Bson::DateTime(DateTime::now()),
            Bson::Document(doc! {}),
            uuid("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap(),
        ] {
            let statement = format!(
                "db.t.insertOne({{ a: {} }})",
                typed("nonsense", Some(&like))
            );
            let evaluated = crate::db::runtime::runtime().block_on(shell.eval(&statement, "shop"));
            assert!(evaluated.is_err(), "{statement}");
        }
        assert_eq!(typed("2.5", Some(&Bson::Int32(1))), "2.5");
        assert_eq!(
            typed("5000000000", Some(&Bson::Int32(1))),
            "NumberLong(\"5000000000\")"
        );
        assert_eq!(typed("NumberInt(3)", Some(&Bson::Double(1.))), "3");
        // Nothing to go by: as the shell reads it, and otherwise text.
        for (text, literal) in [
            ("12", "12"),
            ("007", "\"007\""),
            ("true", "true"),
            ("{\"a\":1}", "{ a: 1 }"),
            ("{oops", "\"{oops\""),
            (
                "ObjectId(\"65a1b2c3d4e5f60718293a4b\")",
                "ObjectId(\"65a1b2c3d4e5f60718293a4b\")",
            ),
            ("hello", "\"hello\""),
        ] {
            assert_eq!(typed(text, None), literal);
        }
    }

    #[test]
    fn rows_are_added_deleted_copied_and_put_back() {
        let doc =
            doc! { "_id": "a", "n": 1, "user_id": 4_i64, "link": { "$ref": "teams", "$id": 3 } };
        let mut target = target(vec![doc.clone()]);
        let shown = row(&target, &doc);
        assert_eq!(
            target.insert_sql(&[(1, Some("2".into())), (0, Some("b".into())), (2, None)]),
            format!("{AT}.insertOne({{ _id: \"b\", n: 2, user_id: null }})")
        );
        assert_eq!(target.insert_sql(&[]), format!("{AT}.insertOne({{}})"));
        let whole =
            "{ _id: \"a\", n: 1, user_id: NumberLong(\"4\"), link: { $ref: \"teams\", $id: 3 } }";
        assert_eq!(
            target.delete_sql(&shown),
            format!(
                "{AT}.findOneAndDelete({{ _id: \"a\", n: 1, user_id: NumberLong(\"4\"), \
                 link: {{ $eq: {{ $ref: \"teams\", $id: 3 }} }} }})"
            )
        );
        assert_eq!(
            target.undo_insert_sql(&shown),
            format!("{AT}.findOneAndDelete({{ _id: \"a\" }})")
        );
        let names: Vec<String> = target.columns.iter().flatten().cloned().collect();
        assert_eq!(
            target.undo_delete_sql(&names, &shown, None),
            format!("{AT}.insertOne({whole})")
        );
        assert_eq!(
            target.row_insert_sql(&shown),
            format!("{AT}.insertOne({whole});")
        );
        assert!(target.row_update_sql(&shown).starts_with(&format!(
            "{AT}.updateOne({{ _id: \"a\" }}, {{ $set: {{ n: 1, "
        )));
        let key = |column: &str, table: &str| ForeignKey {
            name: column.into(),
            columns: vec![column.into()],
            schema: "shop".into(),
            table: table.into(),
            ref_columns: vec!["_id".into()],
        };
        target.meta.foreign_keys = vec![key("user_id", "users"), key("link", "teams")];
        let to = |ix: usize| target.referenced_sql(target.foreign_key(ix).unwrap(), &shown);
        assert_eq!(
            to(2).unwrap(),
            "db.getSiblingDB(\"shop\").getCollection(\"users\").find({ _id: NumberLong(\"4\") })"
        );
        assert!(to(3).unwrap().ends_with("(\"teams\").find({ _id: 3 })"));
        // A write returns the document's own fields; the grid has others.
        assert_eq!(
            target.returned(&["n".into(), "new".into()], vec![Some("9".into()), None]),
            [None, Some("9".into()), None, None]
        );
    }

    #[test]
    fn an_undo_restores_what_was_there_and_nothing_where_nothing_was() {
        let before = doc! { "_id": 1, "a": 2.0 };
        let target = target(vec![before.clone(), doc! { "_id": 2, "b": "x" }]);
        let original = row(&target, &before);
        let edit = RowEdit {
            row: 0,
            original,
            changes: vec![(1, Some("5".into())), (2, Some("new".into()))],
        };
        let after = doc! { "_id": 1, "a": 5.0, "b": "new" };
        let Dialect::Mongo(documents) = &target.dialect else {
            unreachable!()
        };
        documents.learn(&after);
        assert_eq!(
            target.undo_update_sql(&edit, &row(&target, &after)),
            format!(
                "{AT}.findOneAndUpdate({{ _id: 1, a: Double(5), b: \"new\" }}, \
                 {{ $set: {{ a: Double(2) }}, $unset: {{ b: \"\" }} }}, \
                 {{ returnDocument: \"after\" }})"
            )
        );
    }

    #[test]
    fn only_documents_as_stored_can_be_edited() {
        let find =
            |projection: Document| find_refusal(&doc! { "find": "t", "projection": projection });
        assert_eq!(find_refusal(&doc! { "find": "t" }), (false, None));
        assert_eq!(find(doc! { "a": 1, "b": true }), (true, None));
        assert!(find(doc! { "a.b": 1 }).1.is_some());
        assert!(find(doc! { "a": { "$slice": 1 } }).1.is_some());
        assert!(find(doc! { "a": "$b" }).1.is_some());
        let pipeline = |stages: Vec<Document>| pipeline_refusal(&doc! { "pipeline": stages });
        assert!(pipeline(vec![doc! { "$match": {} }, doc! { "$sort": { "a": 1 } }]).is_none());
        assert!(pipeline(vec![doc! { "$group": { "_id": 1 } }]).is_some());
    }

    #[test]
    fn a_fields_name_leads_to_its_collection() {
        let names = ["users", "Category", "companies", "order_items"].map(str::to_owned);
        let to =
            |field: &str, value: Bson| collection_for(field, &value, &names).map(String::as_str);
        assert_eq!(to("user_id", Bson::Int32(1)), Some("users"));
        assert_eq!(to("userId", Bson::String("x".into())), Some("users"));
        assert_eq!(to("categoryId", Bson::Int32(1)), Some("Category"));
        assert_eq!(to("company_id", Bson::Int32(1)), Some("companies"));
        assert_eq!(to("orderItemId", Bson::Int32(1)), Some("order_items"));
        assert_eq!(to("user", Bson::ObjectId(ObjectId::new())), Some("users"));
        assert_eq!(to("user", Bson::String("ada".into())), None);
        assert_eq!(to("team_id", Bson::Int32(1)), None);
    }

    #[test]
    fn a_looked_up_value_matches_whatever_type_it_is_stored_as() {
        assert_eq!(
            find_by("shop", "users", "_id", "5"),
            "db.getSiblingDB(\"shop\").getCollection(\"users\").find({ _id: { $in: [\"5\", 5] } })"
        );
        assert!(
            find_by("s", "u", "_id", "65a1b2c3d4e5f60718293a4b").ends_with(
                "$in: [\"65a1b2c3d4e5f60718293a4b\", ObjectId(\"65a1b2c3d4e5f60718293a4b\")] } })"
            )
        );
        assert!(find_by("s", "u", "name", "ada").ends_with("find({ name: \"ada\" })"));
    }
}
