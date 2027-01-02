//! HTML panels (`contributes.panels[].entry`, ui.md §10): a panel whose
//! plugin gave it a page shows that page in a sealed Chromium view instead
//! of a tree from the worker. It is served like a custom editor
//! (`plugin_editors`: `socode-plugin://<key>/`, the same CSP, no network,
//! the plugin's own storage) with the message bridge
//! (`plugin_editors/panel_bridge.js`) in place of the document bridge.
//!
//! - The page's `socode.post(message)` becomes `panel.message { view,
//!   contribution, message }` to the plugin's worker (30 s); the answer's
//!   `result` resolves the page's promise. A `web` plugin has no worker, so
//!   its pages' posts are refused.
//! - The worker's `panel.post { view, message }` reaches the open panel
//!   with that view id, or else every open panel of that contribution id
//!   ([`post`]).
//! - Messages are JSON, at most 64 KiB each way, and untrusted both ways.
//!
//! A panel page needs no worker: opening one never starts it, and the view
//! is not opened in the worker (`view.open`) like a tree view is.

use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, App, Context, Entity, Subscription, Task, div, prelude::*, px};
use serde_json::{Value, json};
use socode_cef::extensions::Responder;
use socode_core::plugins::socode_plugins::protocol::{ErrorCode, WireError};

use super::PluginView;
use crate::plugin_editors::{self, Call, MAX_PANEL_MESSAGE};
use crate::theme::content;

/// How long a page's message waits for the worker's answer.
const MESSAGE_DEADLINE: Duration = Duration::from_secs(30);

/// The page of one open HTML panel.
pub(crate) struct WebPanel {
    key: String,
    title: String,
    url: String,
    /// The page's bridge session.
    pub(crate) token: String,
    page: crate::browser::EmbeddedPage,
    /// Whether the page was last told the app is dark.
    dark: bool,
    engine: Entity<crate::browser::Engine>,
    _engine_watch: Subscription,
    _calls: Task<()>,
}

impl Drop for WebPanel {
    fn drop(&mut self) {
        plugin_editors::close_session(&self.token);
    }
}

/// The HTML page and title of `key`'s panel `contribution`, when the plugin
/// is active and the panel has an `entry`.
pub(crate) fn panel_page(key: &str, contribution: &str, cx: &App) -> Option<(String, String)> {
    let plugins = cx.try_global::<crate::plugins::Plugins>()?;
    let (_, manifest) = plugins.active().find(|(k, _)| *k == key)?;
    let panel = (manifest.contributes.panels.iter()).find(|p| p.id == contribution)?;
    Some((panel.entry.clone()?, panel.title.clone()))
}

impl WebPanel {
    /// Opens the page of panel `contribution` (HTML file `entry`) as view
    /// `view`. Chromium starts if it is not running yet.
    pub(crate) fn open(
        key: &str,
        contribution: &str,
        entry: &str,
        title: &str,
        view: &str,
        cx: &mut Context<PluginView>,
    ) -> Self {
        let config = json!({
            "theme": plugin_editors::theme(),
            "locale": plugin_editors::locale(),
            "view": view,
            "contribution": contribution,
        });
        let (token, calls) = plugin_editors::open_panel_session(key, config);
        let target = Target {
            key: key.to_owned(),
            contribution: contribution.to_owned(),
            view: view.to_owned(),
            title: title.to_owned(),
        };
        let task = cx.spawn(async move |this, cx| {
            while let Ok(call) = calls.recv().await {
                let target = target.clone();
                if this
                    .update(cx, move |_, cx| on_call(target, call, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let engine = crate::browser::Engine::global(cx);
        plugin_editors::ensure_engine(&engine, cx);
        let engine_watch = cx.observe(&engine, |_, _, cx| cx.notify());
        Self {
            key: key.to_owned(),
            title: title.to_owned(),
            url: plugin_editors::page_url(key, entry, &token),
            token,
            page: crate::browser::EmbeddedPage::new(plugin_editors::profile(key), cx),
            dark: !crate::theme::is_light(),
            engine,
            _engine_watch: engine_watch,
            _calls: task,
        }
    }

    /// The page, or a line saying why it is not there yet.
    pub(crate) fn element(&mut self, cx: &App) -> AnyElement {
        // The page follows the app's dark or light.
        let dark = !crate::theme::is_light();
        if self.dark != dark {
            self.dark = dark;
            plugin_editors::push(
                &self.token,
                json!({ "type": "theme", "theme": plugin_editors::theme() }),
            );
        }
        if !crate::browser::engine_started() {
            let message = match &self.engine.read(cx).state {
                crate::browser::EngineState::Failed(error) => {
                    format!("{} could not open: {error}", self.title)
                }
                _ => format!("Opening {}…", self.title),
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .text_size(px(12.))
                .text_color(content(0.5))
                .child(message)
                .into_any_element();
        }
        let origin = plugin_editors::origin(&self.key);
        div()
            .size_full()
            .child(self.page.element(
                self.url.clone(),
                Rc::new(move |view| view.seal_to(Some(origin.clone()))),
                // Permission prompts, popups and downloads are refused by
                // default (unanswered) and by the seal.
                Rc::new(|_, _| {}),
            ))
            .into_any_element()
    }

    /// Gives the keyboard back to GPUI if the page has it (the panel was
    /// hidden).
    pub(crate) fn release_keyboard(&self) {
        self.page.release_keyboard();
    }
}

/// Which panel a page's call came from.
#[derive(Clone)]
struct Target {
    key: String,
    contribution: String,
    view: String,
    title: String,
}

/// One call of a panel page: `post` goes to the worker.
fn on_call(target: Target, call: Call, cx: &mut App) {
    let Call { op, responder } = call;
    if op["op"].as_str() != Some("post") {
        let name = op["op"].as_str().unwrap_or_default().to_owned();
        return reply(
            responder,
            Err(WireError::new(
                ErrorCode::UnknownMethod,
                format!("SOCode does not know \"{name}\""),
            )),
        );
    }
    let message = op.get("message").cloned().unwrap_or(Value::Null);
    if let Err(error) = within_limit(&message, "The message") {
        return reply(responder, Err(error));
    }
    if !has_worker(&target.key, cx) {
        return reply(
            responder,
            Err(WireError::new(
                ErrorCode::Unavailable,
                format!(
                    "{} has no program to answer messages: its plugin runs no worker (execution \"web\").",
                    target.title
                ),
            )),
        );
    }
    let Target {
        key,
        contribution,
        view,
        ..
    } = target;
    let params = json!({
        "view": view,
        "contribution": contribution,
        "message": message,
    });
    crate::plugin_workers::ensure(key, cx, move |worker, cx| {
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                return reply(
                    responder,
                    Err(WireError::new(ErrorCode::Unavailable, error)),
                );
            }
        };
        if !worker.handlers.serves("panels", &contribution) {
            return reply(
                responder,
                Err(WireError::new(
                    ErrorCode::UnknownMethod,
                    format!(
                        "The plugin does not answer messages from the \"{contribution}\" panel (socode.panels.onMessage)."
                    ),
                )),
            );
        }
        // The worker answers off the main thread; the page waits for it.
        cx.background_executor()
            .spawn(async move {
                let result = worker
                    .request("panel.message", params, MESSAGE_DEADLINE)
                    .and_then(|answer| {
                        let result = answer.get("result").cloned().unwrap_or(Value::Null);
                        within_limit(&result, "The plugin's answer").map(|()| result)
                    });
                reply(responder, result);
            })
            .detach();
    });
}

/// Answers a page's call as the bridge reads it.
fn reply(responder: Responder, result: Result<Value, WireError>) {
    let body = match result {
        Ok(value) => json!({ "ok": true, "value": value }),
        Err(error) => json!({
            "ok": false,
            "error": { "code": error.code, "message": error.message },
        }),
    };
    responder.json(200, &body);
}

/// Refuses a message over 64 KiB as JSON.
fn within_limit(message: &Value, what: &str) -> Result<(), WireError> {
    let size = serde_json::to_vec(message).map_or(usize::MAX, |bytes| bytes.len());
    if size > MAX_PANEL_MESSAGE {
        return Err(WireError::new(
            ErrorCode::TooLarge,
            format!("{what} is larger than 64 KiB."),
        ));
    }
    Ok(())
}

/// Whether `key` is active and runs a worker.
fn has_worker(key: &str, cx: &App) -> bool {
    cx.try_global::<crate::plugins::Plugins>().is_some_and(|p| {
        p.active()
            .any(|(k, m)| k == key && crate::plugins::runs_worker(m))
    })
}

/// Delivers `message` (`panel.post`) to `key`'s open HTML panels named by
/// `target`: the panel whose view id it is, or else every open panel of the
/// contribution with that id. Returns how many pages got it.
pub(crate) fn post(key: &str, target: &str, message: &Value, cx: &App) -> usize {
    let open: Vec<(String, String, String)> = super::views_of(key, cx)
        .iter()
        .filter_map(|view| {
            let view = view.read(cx);
            let web = view.web.as_ref()?;
            Some((
                view.id.clone(),
                view.contribution.clone(),
                web.token.clone(),
            ))
        })
        .collect();
    let tokens = recipients(&open, target);
    for token in &tokens {
        plugin_editors::push(token, json!({ "type": "message", "message": message }));
    }
    tokens.len()
}

/// The sessions of `open` (view id, contribution, token) that `target`
/// names: a view id first, else a contribution id.
fn recipients(open: &[(String, String, String)], target: &str) -> Vec<String> {
    let by_view: Vec<String> = (open.iter())
        .filter(|(view, _, _)| view == target)
        .map(|(_, _, token)| token.clone())
        .collect();
    if !by_view.is_empty() {
        return by_view;
    }
    (open.iter())
        .filter(|(_, contribution, _)| contribution == target)
        .map(|(_, _, token)| token.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> Vec<(String, String, String)> {
        [
            ("v1", "counter", "a"),
            ("v2", "counter", "b"),
            ("v3", "log", "c"),
        ]
        .iter()
        .map(|(v, c, t)| (v.to_string(), c.to_string(), t.to_string()))
        .collect()
    }

    #[test]
    fn a_view_id_names_one_panel_and_a_contribution_names_all() {
        assert_eq!(recipients(&open(), "v2"), vec!["b".to_owned()]);
        let mut all = recipients(&open(), "counter");
        all.sort();
        assert_eq!(all, vec!["a".to_owned(), "b".to_owned()]);
        assert!(recipients(&open(), "nothing").is_empty());
    }

    #[test]
    fn messages_over_64_kib_are_refused() {
        assert!(within_limit(&json!({"n": 1}), "The message").is_ok());
        let big = Value::String("x".repeat(MAX_PANEL_MESSAGE));
        let error = within_limit(&big, "The message").unwrap_err();
        assert_eq!(error.code, ErrorCode::TooLarge);
    }
}
