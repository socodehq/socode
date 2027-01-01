//! Postman's and Insomnia's collections and environments, as the Postman
//! files a project keeps. Those go into the project's folder, and from there
//! into its repository, so a token or password written into a request or an
//! environment is left empty; one kept in a variable stays a variable.
use super::{json_file, Found};
use crate::api::collection::Collection;
use crate::api::env::{EnvVar, Environment};
use crate::api::model::{ApiRequest, Auth, Body, FormPart, KeyValue, RawLanguage};
use regex::{Captures, Regex};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiCollection {
    pub name: String,
    pub requests: usize,
    /// The file, in Postman's format.
    pub json: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiEnvironment {
    pub name: String,
    /// The place of the collection it was made for; `None` for all of them.
    pub collection: Option<usize>,
    /// The file, in Postman's format.
    pub json: String,
}

/// Whether what `name` holds is a secret.
fn secret(name: &str) -> bool {
    let name: String = (name.chars())
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "apikey",
        "accesskey",
        "privatekey",
        "credential",
        "authorization",
        "cookie",
        "jwt",
        "bearer",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// Empties `value` unless it only names a variable.
fn blank(value: &mut Value) {
    let spelled_out = match &*value {
        Value::String(text) => !text.is_empty() && !text.contains("{{"),
        Value::Number(_) => true,
        _ => false,
    };
    if spelled_out {
        *value = Value::String(String::new());
    }
}

/// Takes the secrets out of a collection: its requests' sign-ins, and the
/// headers, parameters, fields and variables named like one.
fn without_secrets(value: &mut Value) {
    match value {
        Value::Array(list) => list.iter_mut().for_each(without_secrets),
        Value::Object(map) => {
            if let Some(Value::Object(auth)) = map.get_mut("auth") {
                for (scheme, fields) in auth.iter_mut().filter(|(name, _)| *name != "type") {
                    blank_auth(scheme, fields);
                }
            }
            if map.get("key").and_then(Value::as_str).is_some_and(secret) {
                if let Some(value) = map.get_mut("value") {
                    blank(value);
                }
            }
            // Saved answers can hold anything a server said.
            if let Some(Value::Array(answers)) = map.get_mut("response") {
                answers.clear();
            }
            if let Some(Value::Object(url)) = map.get_mut("url") {
                blank_address(url);
            }
            // A body sent as it is written: JSON, or a form.
            for name in ["raw", "variables"] {
                if let Some(Value::String(raw)) = map.get_mut(name) {
                    *raw = text_without_secrets(raw);
                }
            }
            map.iter_mut()
                .filter(|(name, _)| *name != "auth")
                .for_each(|(_, value)| without_secrets(value));
        }
        // Signed tokens say what they are, wherever they are written.
        Value::String(text) if text.contains("eyJ") => {
            *text = SIGNED.replace_all(text, "").into_owned();
        }
        _ => {}
    }
}

static SIGNED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]*)*").unwrap()
});

/// A text with the values of fields named like a secret emptied: `"name":
/// "value"` and `name=value`. It need not be whole JSON, since a variable
/// may stand in it without quotes.
fn text_without_secrets(text: &str) -> String {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)("([^"\\]*)"\s*:\s*)("(?:[^"\\]|\\.)*"|\d[\d.]*)"#).unwrap()
    });
    static PAIR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?m)(^|[&?])([\w.-]+)=([^&\s"]+)"#).unwrap());
    let kept = |whole: &str, name: &str, value: &str| {
        // `max_tokens: 1024` is no secret.
        let amount = name.ends_with("okens") && value.bytes().all(|b| b.is_ascii_digit());
        (!secret(name) || amount || value.contains("{{")).then(|| whole.to_owned())
    };
    let text = QUOTED.replace_all(text, |found: &Captures| {
        kept(&found[0], &found[2], &found[3]).unwrap_or_else(|| format!("{}\"\"", &found[1]))
    });
    PAIR.replace_all(&text, |found: &Captures| {
        kept(&found[0], &found[2], &found[3])
            .unwrap_or_else(|| format!("{}{}=", &found[1], &found[2]))
    })
    .into_owned()
}

/// The values of a sign-in that are not its user, its place or its name.
fn blank_auth(scheme: &str, fields: &mut Value) {
    let held = |name: &str| secret(name) || (scheme == "apikey" && name == "value");
    match fields {
        Value::Array(list) => {
            for field in list {
                if field["key"].as_str().is_some_and(held) {
                    blank(&mut field["value"]);
                }
            }
        }
        // Version 2.0 has them by name.
        Value::Object(map) => (map.iter_mut())
            .filter(|(name, _)| held(name))
            .for_each(|(_, value)| blank(value)),
        _ => {}
    }
}

/// The address is written twice, whole and in parts: its secrets go from
/// both. The parts are emptied with everything else.
fn blank_address(url: &mut Map<String, Value>) {
    let Some(raw) = url.get("raw").and_then(Value::as_str) else {
        return;
    };
    let Some((path, query)) = raw.split_once('?') else {
        return;
    };
    let query: Vec<String> = (query.split('&'))
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) if secret(name) && !value.contains("{{") => format!("{name}="),
            _ => pair.to_owned(),
        })
        .collect();
    let raw = format!("{path}?{}", query.join("&"));
    url.insert("raw".into(), Value::String(raw));
}

fn finished(mut collection: Collection) -> Option<Arc<ApiCollection>> {
    let requests = collection.request_count();
    if requests == 0 {
        return None;
    }
    let mut whole: Value = serde_json::from_str(&collection.to_json()).ok()?;
    without_secrets(&mut whole);
    collection = Collection::parse(&whole.to_string()).ok()?;
    Some(Arc::new(ApiCollection {
        name: collection.name(),
        requests,
        json: collection.to_json(),
    }))
}

fn environment(
    name: &str,
    values: Vec<EnvVar>,
    collection: Option<usize>,
) -> Option<Arc<ApiEnvironment>> {
    if values.is_empty() {
        return None;
    }
    let values: Vec<EnvVar> = (values.into_iter())
        .map(|mut value| {
            value.secret |= secret(&value.key);
            if value.secret && !value.value.contains("{{") {
                value.value.clear();
            }
            value
        })
        .collect();
    let mut environment = Environment::new(name);
    environment.set_values(&values);
    Some(Arc::new(ApiEnvironment {
        name: name.to_owned(),
        collection,
        json: environment.to_json(),
    }))
}

/// A file Postman or Insomnia exported: a collection, an environment, or a
/// whole dump of either app.
pub fn read_file(path: &Path) -> Result<Found, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let odd = || "This is not a file Postman or Insomnia exported as JSON.".to_owned();
    let doc: Value = serde_json::from_str(&text).map_err(|_| odd())?;
    let found = if doc["_type"] == "export" {
        let mut docs = HashMap::new();
        for resource in doc["resources"].as_array().into_iter().flatten() {
            if let (Some(id), Some(_)) = (resource["_id"].as_str(), resource["_type"].as_str()) {
                docs.insert(id.to_owned(), resource.clone());
            }
        }
        insomnia_docs(docs.into_values().collect())
    } else {
        postman_doc(&doc)
    };
    if found.is_empty() {
        return Err(odd());
    }
    Ok(found)
}

/// A collection, an environment, a dump of both, or a collection wrapped the
/// way Postman's own service answers it.
fn postman_doc(doc: &Value) -> Found {
    let mut found = Found::default();
    let list = |key: &str| doc[key].as_array().into_iter().flatten();
    let alone = [&doc["collection"], doc];
    for one in list("collections").chain(alone) {
        found.collections.extend(postman_collection(one));
    }
    for one in list("environments").chain([&doc["environment"], doc]) {
        let Some(values) = one["values"].as_array() else {
            continue;
        };
        let values = values
            .iter()
            .filter_map(|value| {
                Some(EnvVar {
                    key: value["key"].as_str()?.to_owned(),
                    value: plain(&value["value"]),
                    enabled: value["enabled"] != false,
                    secret: value["type"] == "secret",
                })
            })
            .collect();
        let name = one["name"].as_str().unwrap_or("Environment");
        found.environments.extend(environment(name, values, None));
    }
    found
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn postman_collection(doc: &Value) -> Option<Arc<ApiCollection>> {
    if doc["info"].is_object() {
        return finished(Collection::parse(&doc.to_string()).ok()?);
    }
    // Version 1, which Postman's own dumps are in: flat lists, and the order
    // they are shown in by id.
    let requests: HashMap<&str, &Value> = (doc["requests"].as_array()?.iter())
        .filter_map(|request| Some((request["id"].as_str()?, request)))
        .collect();
    let folders: HashMap<&str, &Value> = (doc["folders"].as_array().into_iter().flatten())
        .filter_map(|folder| Some((folder["id"].as_str()?, folder)))
        .collect();
    let mut collection = Collection::new(doc["name"].as_str().unwrap_or("Collection"));
    let variables: Vec<KeyValue> = (doc["variables"].as_array().into_iter().flatten())
        .filter_map(|v| Some(KeyValue::new(v["key"].as_str()?, plain(&v["value"]))))
        .collect();
    if !variables.is_empty() {
        collection.set_variables(&variables);
    }
    v1_items(&mut collection, &[], doc, &folders, &requests, 0);
    finished(collection)
}

fn v1_items(
    collection: &mut Collection,
    parent: &[usize],
    holder: &Value,
    folders: &HashMap<&str, &Value>,
    requests: &HashMap<&str, &Value>,
    depth: usize,
) {
    let ids = |key: &str| {
        (holder[key].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
    };
    // A folder that holds itself would be a damaged dump.
    if depth < 16 {
        for folder in (ids("folders_order").iter()).filter_map(|id| folders.get(id)) {
            let name = folder["name"].as_str().unwrap_or("Folder");
            if let Some(path) = collection.add_folder(parent, name) {
                v1_items(collection, &path, folder, folders, requests, depth + 1);
            }
        }
    }
    for request in (ids("order").iter()).filter_map(|id| requests.get(id)) {
        let request = v1_request(request);
        if let Some(path) = collection.add_request(parent, &request.name) {
            collection.set_request(&path, &request);
        }
    }
}

fn v1_request(from: &Value) -> ApiRequest {
    let pairs = |list: &Value| {
        (list.as_array().into_iter().flatten())
            .filter_map(|pair| {
                Some(KeyValue {
                    key: pair["key"].as_str()?.to_owned(),
                    value: plain(&pair["value"]),
                    disabled: pair["enabled"] == false || pair["disabled"] == true,
                })
            })
            .collect::<Vec<_>>()
    };
    let mut headers = pairs(&from["headerData"]);
    if headers.is_empty() {
        headers = (from["headers"].as_str().unwrap_or("").lines())
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| KeyValue::new(key.trim(), value.trim()))
            .collect();
    }
    let (url, query) = address(from["url"].as_str().unwrap_or(""));
    ApiRequest {
        name: from["name"].as_str().unwrap_or("Request").to_owned(),
        method: from["method"].as_str().unwrap_or("GET").to_owned(),
        body: match from["dataMode"].as_str().unwrap_or("") {
            "raw" => raw(plain(&from["rawModeData"]), &headers),
            "urlencoded" => Body::UrlEncoded(pairs(&from["data"])),
            "params" => Body::FormData(form(pairs(&from["data"]))),
            _ => Body::None,
        },
        url,
        query,
        headers,
        description: from["description"].as_str().unwrap_or("").to_owned(),
        ..ApiRequest::default()
    }
}

fn address(url: &str) -> (String, Vec<KeyValue>) {
    let Some((path, query)) = url.split_once('?') else {
        return (url.to_owned(), Vec::new());
    };
    let query = (query.split('&').filter(|pair| !pair.is_empty()))
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            KeyValue::new(key, value)
        })
        .collect();
    (path.to_owned(), query)
}

fn raw(text: String, headers: &[KeyValue]) -> Body {
    if text.is_empty() {
        return Body::None;
    }
    let says = |word: &str| {
        (headers.iter())
            .any(|h| h.key.eq_ignore_ascii_case("content-type") && h.value.contains(word))
    };
    let language = if says("json") || text.trim_start().starts_with(['{', '[']) {
        RawLanguage::Json
    } else if says("xml") {
        RawLanguage::Xml
    } else if says("html") {
        RawLanguage::Html
    } else {
        RawLanguage::Text
    };
    Body::Raw { text, language }
}

/// What Postman left on this computer: its own backups. The collections
/// themselves are in its cloud.
pub(super) fn postman(place: &Path) -> Found {
    let mut backups: Vec<_> = (std::fs::read_dir(place).into_iter().flatten().flatten())
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("backup-") && name.ends_with(".json")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    backups.sort_by(|a, b| b.cmp(a));
    (backups.iter())
        .filter_map(|(_, path)| json_file(path))
        .map(|dump| postman_doc(&dump))
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

/// Insomnia keeps each kind of document in a file of JSON lines; the last
/// line of an id counts.
pub(super) fn insomnia(place: &Path) -> Found {
    let mut docs: HashMap<String, Value> = HashMap::new();
    for kind in ["Workspace", "RequestGroup", "Request", "Environment"] {
        let Ok(text) = std::fs::read_to_string(place.join(format!("insomnia.{kind}.db"))) else {
            continue;
        };
        for line in text.lines() {
            let Ok(doc) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(id) = doc["_id"].as_str().map(str::to_owned) else {
                continue;
            };
            if doc["$$deleted"] == true {
                docs.remove(&id);
            } else {
                docs.insert(id, doc);
            }
        }
    }
    insomnia_docs(docs.into_values().collect())
}

/// A collection for each workspace with requests, and its environments.
/// Documents say what they are in the prefix of their id.
fn insomnia_docs(mut docs: Vec<Value>) -> Found {
    let order = |doc: &Value| {
        let key = doc["metaSortKey"].as_f64().unwrap_or(0.);
        (key, doc["created"].as_f64().unwrap_or(0.))
    };
    docs.sort_by(|a, b| {
        let (a_key, b_key) = (order(a), order(b));
        (a_key
            .partial_cmp(&b_key)
            .unwrap_or(std::cmp::Ordering::Equal))
        .then_with(|| a["_id"].as_str().cmp(&b["_id"].as_str()))
    });
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    for doc in &docs {
        if let Some(parent) = doc["parentId"].as_str() {
            children.entry(parent).or_default().push(doc);
        }
    }
    let is =
        |doc: &Value, prefix: &str| (doc["_id"].as_str()).is_some_and(|id| id.starts_with(prefix));
    let mut found = Found::default();
    for workspace in docs.iter().filter(|doc| is(doc, "wrk_")) {
        let Some(id) = workspace["_id"].as_str() else {
            continue;
        };
        let name = workspace["name"].as_str().unwrap_or("Collection");
        let mut collection = Collection::new(name);
        insomnia_items(&mut collection, &[], id, &children, 0);
        let Some(collection) = finished(collection) else {
            continue;
        };
        let at = found.collections.len();
        found.collections.push(collection);
        // The base environment, and what the others change of it.
        for base in children
            .get(id)
            .into_iter()
            .flatten()
            .filter(|d| is(d, "env_"))
        {
            let mut shared = BTreeMap::new();
            flatten("", &base["data"], &mut shared);
            let over: Vec<&&Value> = (base["_id"].as_str())
                .and_then(|id| children.get(id))
                .into_iter()
                .flatten()
                .filter(|doc| is(doc, "env_"))
                .collect();
            if over.is_empty() {
                found
                    .environments
                    .extend(environment(name, variables(&shared, false), Some(at)));
            }
            for other in over {
                let mut values = shared.clone();
                flatten("", &other["data"], &mut values);
                let title = other["name"].as_str().unwrap_or("Environment");
                found.environments.extend(environment(
                    &format!("{name} {title}"),
                    variables(&values, other["isPrivate"] == true),
                    Some(at),
                ));
            }
        }
    }
    found
}

/// `{"api": {"url": …}}` as `api.url`, the name requests use.
fn flatten(prefix: &str, data: &Value, into: &mut BTreeMap<String, String>) {
    for (key, value) in data.as_object().into_iter().flatten() {
        let name = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Value::Object(_) => flatten(&name, value, into),
            value => {
                into.insert(name, template(&plain(value)));
            }
        }
    }
}

fn variables(values: &BTreeMap<String, String>, private: bool) -> Vec<EnvVar> {
    (values.iter())
        .map(|(key, value)| EnvVar {
            key: key.clone(),
            value: value.clone(),
            enabled: true,
            secret: private,
        })
        .collect()
}

/// `{{ _.url }}` as `{{url}}`. Insomnia's own tags (`{% … %}`) stay as
/// written: nothing here runs them.
fn template(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + end].trim();
        let name = name.strip_prefix("_.").unwrap_or(name);
        out.push_str(&rest[..start]);
        out.push_str(&format!("{{{{{name}}}}}"));
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    out
}

fn insomnia_items(
    collection: &mut Collection,
    parent: &[usize],
    holder: &str,
    children: &HashMap<&str, Vec<&Value>>,
    depth: usize,
) {
    for doc in children.get(holder).into_iter().flatten() {
        let (Some(id), name) = (doc["_id"].as_str(), doc["name"].as_str().unwrap_or("")) else {
            continue;
        };
        if id.starts_with("fld_") && depth < 16 {
            if let Some(path) = collection.add_folder(parent, name) {
                insomnia_items(collection, &path, id, children, depth + 1);
            }
        } else if id.starts_with("req_") && doc["url"].is_string() {
            let request = insomnia_request(doc);
            if let Some(path) = collection.add_request(parent, &request.name) {
                collection.set_request(&path, &request);
            }
        }
    }
}

fn insomnia_request(from: &Value) -> ApiRequest {
    let text = |value: &Value| template(value.as_str().unwrap_or(""));
    let pairs = |list: &Value| {
        (list.as_array().into_iter().flatten())
            .map(|pair| KeyValue {
                key: text(&pair["name"]),
                value: text(&pair["value"]),
                disabled: pair["disabled"] == true,
            })
            .filter(|pair| !pair.key.is_empty())
            .collect::<Vec<_>>()
    };
    let headers = pairs(&from["headers"]);
    let (url, mut query) = address(&text(&from["url"]));
    query.extend(pairs(&from["parameters"]));
    let body = &from["body"];
    let auth = &from["authentication"];
    let name = text(&from["name"]);
    ApiRequest {
        name: if name.is_empty() { url.clone() } else { name },
        method: from["method"].as_str().unwrap_or("GET").to_owned(),
        body: match body["mimeType"].as_str().unwrap_or("") {
            "application/x-www-form-urlencoded" => Body::UrlEncoded(pairs(&body["params"])),
            "multipart/form-data" => Body::FormData(form(pairs(&body["params"]))),
            _ => raw(text(&body["text"]), &headers),
        },
        auth: if auth["disabled"] == true {
            Auth::Inherit
        } else {
            match auth["type"].as_str().unwrap_or("") {
                "none" => Auth::None,
                "basic" => Auth::Basic {
                    username: text(&auth["username"]),
                    password: text(&auth["password"]),
                },
                "bearer" => Auth::Bearer {
                    token: text(&auth["token"]),
                },
                "apikey" => Auth::ApiKey {
                    key: text(&auth["key"]),
                    value: text(&auth["value"]),
                    in_header: auth["addTo"] != "queryParams",
                },
                _ => Auth::Inherit,
            }
        },
        url,
        query,
        headers,
        description: from["description"].as_str().unwrap_or("").to_owned(),
        ..ApiRequest::default()
    }
}

fn form(pairs: Vec<KeyValue>) -> Vec<FormPart> {
    (pairs.into_iter())
        .map(|pair| FormPart {
            key: pair.key,
            value: pair.value,
            disabled: pair.disabled,
            ..FormPart::default()
        })
        .collect()
}
