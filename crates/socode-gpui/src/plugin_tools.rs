//! Agent tools of plugins (`contributes.agentTools`,
//! docs/native/plugins/contribution-points.md §14). The `socode_plugins` MCP
//! server lists them from disk and calls them through the development door
//! (`tool.call`); this runs one in the plugin's worker and answers with its
//! MCP tool result. `plugin dev tool` and the `plugin_tool` authoring tool
//! take the same path.

use std::sync::mpsc::Sender;
use std::time::Duration;

use gpui::App;
use serde_json::{Value, json};
use socode_core::plugin_dev::failure;
use socode_core::plugins::socode_plugins::capabilities::Kind;

use crate::plugin_workers;

/// How long a tool may run (protocol.md §5, `tool.call`).
const TIMEOUT: Duration = Duration::from_secs(socode_core::plugin_mcp::TOOL_TIMEOUT_SECS);

/// Runs the tool `input.tool` of the active plugin `key` with `input.input`
/// (and `input.session`, when given), and sends `{ok, key, tool, result}` or
/// an error line on `reply`.
pub(crate) fn call(key: String, input: &Value, reply: Sender<Value>, cx: &mut App) {
    let tool = input["tool"].as_str().unwrap_or_default().to_owned();
    if let Err(why) = check(&key, &tool, cx) {
        let _ = reply.send(why);
        return;
    }
    let tool_input = if input["input"].is_object() {
        input["input"].clone()
    } else {
        json!({})
    };
    let mut params = json!({ "tool": tool, "input": tool_input });
    if let Some(session) = input["session"].as_str() {
        params["session"] = json!(session);
    }
    plugin_workers::ensure(key.clone(), cx, move |worker, cx| {
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                let _ = reply.send(failure("start_failed", error));
                return;
            }
        };
        if !worker.handlers.serves("agentTools", &tool) {
            let _ = reply.send(failure(
                "not_registered",
                format!("{key} declares the tool \"{tool}\" but its code does not handle it"),
            ));
            return;
        }
        cx.background_executor()
            .spawn(async move {
                let answer = match worker.request("tool.call", params, TIMEOUT) {
                    Ok(result) => json!({ "ok": true, "key": key, "tool": tool, "result": result }),
                    Err(error) => failure("tool_failed", error.message),
                };
                let _ = reply.send(answer);
            })
            .detach();
    });
}

/// Why `key` may not run `tool`: not active, no such tool, or no
/// `agent:tools`.
fn check(key: &str, tool: &str, cx: &App) -> Result<(), Value> {
    let Some(plugins) = cx.try_global::<crate::plugins::Plugins>() else {
        return Err(failure("unavailable", "Plugins are not loaded yet."));
    };
    let Some((_, manifest)) = plugins.active().find(|(k, _)| *k == key) else {
        return Err(failure(
            "not_active",
            format!("{key} is not approved and on"),
        ));
    };
    if !manifest
        .contributes
        .agent_tools
        .iter()
        .any(|t| t.name == tool)
    {
        return Err(failure(
            "not_found",
            format!("{key} has no agent tool \"{tool}\""),
        ));
    }
    if !manifest.has(Kind::AgentTools) {
        return Err(failure(
            "not_permitted",
            format!("{key} does not hold agent:tools"),
        ));
    }
    Ok(())
}
