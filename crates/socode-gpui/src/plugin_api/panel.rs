//! `panel.post` (docs/native/plugins/host-api.md §3): a worker's message to
//! its own HTML panels (`contributes.panels[].entry`). `view` is a view id
//! the worker learned from `panel.message` (`info.view`), or a panel's
//! contribution id for every open page of it. Pages are drawn by
//! `plugin_views::web`.

use gpui::App;
use serde_json::{Value, json};
use socode_core::plugins::socode_plugins::protocol::ErrorCode;

use super::Request;
use crate::plugin_editors::MAX_PANEL_MESSAGE;

pub(super) fn call(request: Request, cx: &mut App) {
    match request.method.as_str() {
        "panel.post" => post(request, cx),
        _ => request.unknown(),
    }
}

fn post(request: Request, cx: &mut App) {
    let target = match request.str_param("view") {
        Ok(target) => target,
        Err(error) => return request.answer(Err(error)),
    };
    let message = request
        .params
        .get("message")
        .cloned()
        .unwrap_or(Value::Null);
    let size = serde_json::to_vec(&message).map_or(usize::MAX, |bytes| bytes.len());
    if size > MAX_PANEL_MESSAGE {
        return request.fail(ErrorCode::TooLarge, "The message is larger than 64 KiB.");
    }
    let delivered = crate::plugin_views::web::post(&request.key, &target, &message, cx);
    if delivered == 0 {
        return request.fail(
            ErrorCode::NotFound,
            format!("No HTML panel of this plugin is open as \"{target}\"."),
        );
    }
    request.ok(json!({}));
}
