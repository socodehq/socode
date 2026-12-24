//! `db.*` host methods (docs/native/plugins/host-api.md §3): the user's
//! Database-view connections, through the agents' `socode_db` bridge
//! (`socode_core::db_bridge::plugin_call`) and under its rules. A plugin
//! sees the sources shared with agents in the focused project; queries run
//! read-only, one statement each; `db.execute` runs only on sources set to
//! "Read & write", and the user approves each call in SOCode (the question
//! names the plugin) unless the source never asks. A source nothing is
//! connected to is connected to only once the user allows it.
//!
//! Cells are the server's text (`null` for NULL). A MongoDB result has the
//! documents' top-level fields as columns, nested documents and arrays as
//! relaxed Extended JSON text, as the Database view's grid shows them.
//! Every call runs on a thread of its own: it may wait on the user.

use gpui::App;
use serde_json::{Map, Value, json};
use socode_core::plugins::socode_plugins::protocol::{ErrorCode, WireError};

use super::Request;

pub(super) fn call(request: Request, cx: &mut App) {
    let tool = match request.method.as_str() {
        "db.sources" => "db_list_sources",
        "db.query" => "db_query",
        "db.execute" => "db_execute",
        _ => return request.unknown(),
    };
    let arguments = match arguments(tool, &request.params) {
        Ok(arguments) => arguments,
        Err(error) => return request.answer(Err(error)),
    };
    let Some(project) = crate::plugin_workers::project_for(&request.key) else {
        return request.fail(
            ErrorCode::Unavailable,
            "No project is open: databases are shared per project",
        );
    };
    let plugin = crate::plugin_workers::plugin_name(&request.key, cx);
    // A thread that cannot start drops the request, which answers
    // `unavailable`.
    let _ = std::thread::Builder::new()
        .name("plugin-db".into())
        .spawn(move || {
            let result = socode_core::db_bridge::plugin_call(&plugin, &project, tool, &arguments)
                .map_err(|message| bridge_error(&message))
                .and_then(|answer| shape(tool, answer));
            request.answer(result);
        });
}

/// The bridge's arguments for a call's params: `{ source, statement,
/// database? }` (`db.sources` takes none).
fn arguments(tool: &str, params: &Value) -> Result<Value, WireError> {
    if tool == "db_list_sources" {
        return Ok(json!({}));
    }
    let text = |name: &str| -> Result<String, WireError> {
        params
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                WireError::new(
                    ErrorCode::InvalidParams,
                    format!("\"{name}\" must be a non-empty string"),
                )
            })
    };
    let mut arguments = Map::new();
    arguments.insert("source".into(), text("source")?.into());
    arguments.insert("statement".into(), text("statement")?.into());
    match params.get("database") {
        None | Some(Value::Null) => {}
        Some(Value::String(database)) if !database.trim().is_empty() => {
            arguments.insert("database".into(), database.trim().into());
        }
        Some(_) => {
            return Err(WireError::new(
                ErrorCode::InvalidParams,
                "\"database\" must be a non-empty string",
            ));
        }
    }
    Ok(Value::Object(arguments))
}

/// `PostgreSQL` → `postgres`, `MongoDB` → `mongodb`, as `DbSource.kind`.
fn kind_id(label: &str) -> String {
    match label {
        "PostgreSQL" => "postgres".to_owned(),
        "MongoDB" => "mongodb".to_owned(),
        other => other.to_lowercase(),
    }
}

/// The bridge's answer as the method's result (sdk `DbSourcesResult`,
/// `DbQueryResult`, `DbExecuteResult`).
fn shape(tool: &str, answer: Value) -> Result<Value, WireError> {
    let unexpected = || {
        WireError::new(
            ErrorCode::ActionFailed,
            "The database answered in an unexpected form",
        )
    };
    match tool {
        "db_list_sources" => {
            let sources: Vec<Value> = answer["sources"]
                .as_array()
                .ok_or_else(unexpected)?
                .iter()
                .map(|source| {
                    json!({
                        "name": source["name"].as_str().unwrap_or_default(),
                        "kind": kind_id(source["kind"].as_str().unwrap_or_default()),
                        "access": if source["access"] == "write" { "write" } else { "read" },
                    })
                })
                .collect();
            Ok(json!({ "sources": sources }))
        }
        "db_query" => {
            let columns = answer.get("columns").filter(|c| c.is_array());
            let rows = answer.get("rows").filter(|r| r.is_array());
            let (Some(columns), Some(rows)) = (columns, rows) else {
                return Err(unexpected());
            };
            let truncated = answer["truncated"].as_bool().unwrap_or(false)
                || answer["has_more"].as_bool().unwrap_or(false);
            Ok(json!({ "columns": columns, "rows": rows, "truncated": truncated }))
        }
        _ => {
            let affected = answer["affected"].as_u64();
            let returned = answer["rows"].as_array().map_or(0, Vec::len);
            let mut result = json!({ "message": execute_message(affected, returned) });
            if let Some(affected) = affected {
                result["affected"] = affected.into();
            }
            Ok(result)
        }
    }
}

fn execute_message(affected: Option<u64>, returned: usize) -> String {
    let mut message = match affected {
        Some(1) => "The statement ran and changed 1 row or document.".to_owned(),
        Some(n) => format!("The statement ran and changed {n} rows or documents."),
        None => "The statement ran.".to_owned(),
    };
    if returned > 0 {
        message.push_str(&format!(" It returned {returned} rows, left out here."));
    }
    message
}

/// A bridge failure (text written for agents) as a wire error.
fn bridge_error(message: &str) -> WireError {
    let code = if message.contains("is read-only for agents")
        || message.contains("did not allow")
        || message.contains("declined")
    {
        ErrorCode::NotPermitted
    } else if message.contains("did not answer within") || message.contains("took too long") {
        ErrorCode::Timeout
    } else if message.starts_with("Unknown source") {
        ErrorCode::NotFound
    } else if message.contains("`statement`")
        || message.starts_with("Send exactly one statement")
        || message.contains("`use` is not supported")
    {
        ErrorCode::InvalidParams
    } else if message.contains("could not ask the user")
        || message.contains("unavailable")
        || message.starts_with("Could not connect")
    {
        ErrorCode::Unavailable
    } else {
        ErrorCode::ActionFailed
    };
    let message = message
        .replace("db_list_sources", "db.sources")
        .replace("db_execute", "db.execute")
        .replace("db_query", "db.query")
        .replace("db_explain", "db.query");
    WireError::new(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_need_a_source_and_a_statement() {
        assert_eq!(
            arguments("db_list_sources", &json!({"x": 1})).unwrap(),
            json!({})
        );
        let ok = arguments(
            "db_query",
            &json!({"source": " app ", "statement": "select 1", "database": "other"}),
        )
        .unwrap();
        assert_eq!(
            ok,
            json!({"source": "app", "statement": "select 1", "database": "other"})
        );
        let no_db = arguments("db_query", &json!({"source": "app", "statement": "x"})).unwrap();
        assert!(no_db.get("database").is_none());
        for bad in [
            json!({"statement": "select 1"}),
            json!({"source": "app"}),
            json!({"source": "", "statement": "select 1"}),
            json!({"source": "app", "statement": 3}),
            json!({"source": "app", "statement": "x", "database": 2}),
        ] {
            let error = arguments("db_execute", &bad).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidParams);
        }
    }

    #[test]
    fn answers_map_to_the_sdk_shapes() {
        let sources = shape(
            "db_list_sources",
            json!({"sources": [
                {"name": "app", "kind": "PostgreSQL", "access": "write", "id": "x"},
                {"name": "logs", "kind": "MongoDB", "access": "read"},
            ]}),
        )
        .unwrap();
        assert_eq!(
            sources,
            json!({"sources": [
                {"name": "app", "kind": "postgres", "access": "write"},
                {"name": "logs", "kind": "mongodb", "access": "read"},
            ]})
        );
        let query = shape(
            "db_query",
            json!({"columns": ["a"], "rows": [["1"], [null]], "has_more": true, "row_count": 2}),
        )
        .unwrap();
        assert_eq!(
            query,
            json!({"columns": ["a"], "rows": [["1"], [null]], "truncated": true})
        );
        assert!(shape("db_query", json!("text")).is_err());
        let executed = shape(
            "db_execute",
            json!({"columns": [], "rows": [], "affected": 3, "has_more": false}),
        )
        .unwrap();
        assert_eq!(executed["affected"], 3);
        assert!(executed["message"].as_str().unwrap().contains("3 rows"));
        let unknown = shape("db_execute", json!({"rows": [["1"]]})).unwrap();
        assert!(unknown.get("affected").is_none());
        assert!(
            unknown["message"]
                .as_str()
                .unwrap()
                .contains("returned 1 rows")
        );
    }

    #[test]
    fn bridge_failures_get_codes() {
        let code = |message: &str| bridge_error(message).code;
        assert_eq!(
            code("\"app\" is read-only for agents, so db_execute is refused."),
            ErrorCode::NotPermitted
        );
        assert_eq!(
            code("The user declined this statement on \"app\"; nothing ran."),
            ErrorCode::NotPermitted
        );
        assert_eq!(
            code("The user did not answer within 5 minutes; nothing ran on \"app\"."),
            ErrorCode::Timeout
        );
        assert_eq!(
            code("Unknown source \"x\". Available: app"),
            ErrorCode::NotFound
        );
        assert_eq!(
            code("Send exactly one statement per call (2 were sent)."),
            ErrorCode::InvalidParams
        );
        assert_eq!(code("syntax error at or near"), ErrorCode::ActionFailed);
        assert!(
            bridge_error("so db_execute is refused")
                .message
                .contains("db.execute")
        );
    }
}
