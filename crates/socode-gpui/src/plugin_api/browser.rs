//! `browser.*` host methods (docs/native/plugins/host-api.md §3): the
//! focused project's browser tabs, driven by the agents' own browser tools
//! (`socode_core::browser::tools`), so a plugin gets their queueing,
//! timeouts, dialog and user-control checks, and password masking.
//!
//! Each plugin acts as a scope of its own: a fixed session id no agent
//! session has (counting down from [`FIRST_SESSION`]) with the focused
//! project. Like an agent it sees the browser tabs of that project, and the
//! tabs it opened itself; tabs it opens stay in the background. Without
//! `page`, a method acts on the tab the user sees in the project.
//!
//! Everything a page shows or returns is untrusted web content: it goes to
//! the plugin as data.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

use gpui::App;
use serde_json::{Value, json};
use socode_core::browser::{self, Call, Content, Host, PageId, PageInfo, Scope, ToolOutput};
use socode_core::plugins::socode_plugins::protocol::{ErrorCode, WireError};

use super::Request;

/// The first plugin's session id; later plugins count down from it. Real
/// sessions are small positive numbers, and the browser's dev hook uses
/// `i64::MAX - 1`.
const FIRST_SESSION: i64 = i64::MAX - 1_000;

/// The session id `key`'s browser calls run under, the same for the app's
/// run.
fn plugin_session(key: &str) -> i64 {
    static SESSIONS: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(Default::default);
    let mut sessions = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    let next = FIRST_SESSION - i64::try_from(sessions.len()).unwrap_or(0);
    *sessions.entry(key.to_owned()).or_insert(next)
}

/// What a call asks for, its params checked.
#[derive(Debug, Clone, PartialEq)]
enum Plan {
    Tabs,
    Read(Option<PageId>),
    Snapshot(Option<PageId>),
    Goto {
        page: Option<PageId>,
        url: String,
        new_tab: bool,
    },
    Click(Option<PageId>, Target),
    Fill(Option<PageId>, Target, String),
    Press(Option<PageId>, String),
    Eval(Option<PageId>, String),
}

/// The element an action is about.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// A snapshot's ref, `@e3`.
    Ref(String),
    /// A CSS selector: the first control at or under its first match.
    Selector(String),
}

pub(super) fn call(request: Request, _cx: &mut App) {
    let plan = match plan(&request.method, &request.params) {
        Ok(Some(plan)) => plan,
        Ok(None) => return request.unknown(),
        Err(error) => return request.answer(Err(error)),
    };
    let Some(project) = crate::plugin_workers::project_for(&request.key) else {
        return request.fail(
            ErrorCode::Unavailable,
            "No project is open: browser tabs belong to a project",
        );
    };
    let scope = Scope {
        session: plugin_session(&request.key),
        project,
    };
    // The browser's jobs run on the main thread with the app's host. A job
    // the app no longer takes drops the request, which answers
    // `unavailable`.
    browser::submit(Box::new(move |host| {
        Box::pin(async move {
            let result = serve(host, scope, plan).await;
            request.answer(result);
        })
    }));
}

// Params.

fn invalid(message: impl Into<String>) -> WireError {
    WireError::new(ErrorCode::InvalidParams, message)
}

/// `page`: a page id from `browser.tabs` (a string, or a number).
fn page_param(params: &Value) -> Result<Option<PageId>, WireError> {
    match params.get("page") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
            .map(Some)
            .ok_or_else(|| invalid("\"page\" must be a page id from browser.tabs")),
    }
}

fn text_param(params: &Value, name: &str, empty_ok: bool) -> Result<String, WireError> {
    params
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| empty_ok || !text.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("\"{name}\" must be a non-empty string")))
}

/// `ref` or `selector`, exactly one.
fn target_param(params: &Value) -> Result<Target, WireError> {
    let given = |name: &str| {
        params
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match (given("ref"), given("selector")) {
        (Some(r), None) => Ok(Target::Ref(normalize_ref(&r))),
        (None, Some(selector)) => Ok(Target::Selector(selector)),
        _ => Err(invalid(
            "give one of \"ref\" (from browser.snapshot) or \"selector\" (CSS)",
        )),
    }
}

/// `e3` is `@e3`.
fn normalize_ref(r: &str) -> String {
    if r.starts_with('@') {
        r.to_owned()
    } else {
        format!("@{r}")
    }
}

/// The plan for `method` with `params`; `None` for a method this namespace
/// does not serve.
fn plan(method: &str, params: &Value) -> Result<Option<Plan>, WireError> {
    let page = || page_param(params);
    Ok(Some(match method {
        "browser.tabs" => Plan::Tabs,
        "browser.read" => Plan::Read(page()?),
        "browser.snapshot" => Plan::Snapshot(page()?),
        "browser.goto" => {
            let new_tab = match params.get("newTab") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(new_tab)) => *new_tab,
                Some(_) => return Err(invalid("\"newTab\" must be a boolean")),
            };
            Plan::Goto {
                page: page()?,
                url: text_param(params, "url", false)?.trim().to_owned(),
                new_tab,
            }
        }
        "browser.click" => Plan::Click(page()?, target_param(params)?),
        "browser.fill" => Plan::Fill(
            page()?,
            target_param(params)?,
            text_param(params, "value", true)?,
        ),
        "browser.press" => Plan::Press(page()?, text_param(params, "key", false)?),
        "browser.eval" => Plan::Eval(page()?, text_param(params, "script", false)?),
        _ => return Ok(None),
    }))
}

// Serving.

async fn serve(host: Rc<dyn Host>, scope: Scope, plan: Plan) -> Result<Value, WireError> {
    let page = match &plan {
        Plan::Tabs => {
            let tabs: Vec<Value> = (host.pages(&scope).iter())
                .map(|page| tab_json(&page.info()))
                .collect();
            return Ok(json!({ "tabs": tabs }));
        }
        Plan::Goto {
            url, new_tab: true, ..
        } => {
            let text = tool(&host, &scope, "browser_tab_open", json!({ "url": url })).await?;
            let id = opened_page(&text).ok_or_else(|| {
                WireError::new(ErrorCode::ActionFailed, "the new tab did not come up")
            })?;
            return Ok(action_json(&*host, &scope, id, text));
        }
        Plan::Read(page)
        | Plan::Snapshot(page)
        | Plan::Goto { page, .. }
        | Plan::Click(page, _)
        | Plan::Fill(page, _, _)
        | Plan::Press(page, _)
        | Plan::Eval(page, _) => *page,
    };
    let id = match page {
        Some(id) => id,
        None => shown_page(&*host, &scope)?,
    };
    match plan {
        Plan::Read(_) => {
            let text = tool(&host, &scope, "browser_page_read", json!({ "page": id })).await?;
            let info = info(&*host, &scope, id);
            Ok(json!({
                "page": id.to_string(),
                "url": info.0,
                "title": info.1,
                "markdown": without_read_header(&text),
            }))
        }
        Plan::Snapshot(_) => {
            let text = tool(&host, &scope, "browser_snapshot", json!({ "page": id })).await?;
            let info = info(&*host, &scope, id);
            Ok(json!({
                "page": id.to_string(),
                "url": info.0,
                "title": info.1,
                "snapshot": without_snapshot_header(&text),
            }))
        }
        Plan::Goto { url, .. } => {
            let text = tool(
                &host,
                &scope,
                "browser_goto",
                json!({ "page": id, "url": url }),
            )
            .await?;
            Ok(action_json(&*host, &scope, id, text))
        }
        Plan::Click(_, target) => {
            let r = element(&host, &scope, id, target).await?;
            let text = tool(
                &host,
                &scope,
                "browser_click",
                json!({ "page": id, "ref": r }),
            )
            .await?;
            Ok(action_json(&*host, &scope, id, text))
        }
        Plan::Fill(_, target, value) => {
            let r = element(&host, &scope, id, target).await?;
            let arguments = json!({ "page": id, "ref": r, "value": value });
            let text = tool(&host, &scope, "browser_fill", arguments).await?;
            Ok(action_json(&*host, &scope, id, text))
        }
        Plan::Press(_, key) => {
            let text = tool(
                &host,
                &scope,
                "browser_press",
                json!({ "page": id, "key": key }),
            )
            .await?;
            Ok(action_json(&*host, &scope, id, text))
        }
        Plan::Eval(_, script) => {
            let arguments = json!({
                "page": id,
                "expression": eval_expression(&script),
                "await_promise": true,
            });
            let text = tool(&host, &scope, "browser_eval", arguments).await?;
            Ok(json!({ "page": id.to_string(), "value": eval_value(&text) }))
        }
        Plan::Tabs => unreachable!("answered above"),
    }
}

/// Runs one of the agents' browser tools for `scope` and answers its text,
/// or its failure as a wire error.
async fn tool(
    host: &Rc<dyn Host>,
    scope: &Scope,
    name: &str,
    arguments: Value,
) -> Result<String, WireError> {
    let slot: Arc<Mutex<Option<ToolOutput>>> = Arc::default();
    let answered = slot.clone();
    let call = Call {
        scope: scope.clone(),
        tool: name.to_owned(),
        arguments,
        reply: Box::new(move |output| {
            if let Ok(mut slot) = answered.lock() {
                *slot = Some(output);
            }
        }),
    };
    browser::tools::run(host.clone(), call).await;
    let output = (slot.lock().ok().and_then(|mut slot| slot.take()))
        .ok_or_else(|| WireError::new(ErrorCode::Unavailable, "the browser did not answer"))?;
    let text = text_of(&output);
    if output.is_error {
        Err(tool_error(&text))
    } else {
        Ok(text)
    }
}

/// The text items of a tool's answer (screenshots are not asked for).
fn text_of(output: &ToolOutput) -> String {
    (output.content.iter())
        .filter_map(|item| match item {
            Content::Text(text) => Some(text.as_str()),
            Content::Image { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A tool's failure (`browser_no_page: …`, or a plain message for wrong
/// arguments) as a wire error; its code goes in `data.browserCode`.
fn tool_error(text: &str) -> WireError {
    let code = text.split_once(": ").map(|(code, _)| code).filter(|code| {
        code.starts_with("browser_") && code.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    });
    let kind = match code {
        Some("browser_no_page" | "browser_no_ref" | "browser_page_gone") => ErrorCode::NotFound,
        Some("browser_timeout") => ErrorCode::Timeout,
        Some("browser_stale_ref" | "browser_user_control" | "browser_dialog_open") => {
            ErrorCode::Conflict
        }
        Some("browser_not_started") => ErrorCode::Unavailable,
        Some("browser_read_only") => ErrorCode::NotPermitted,
        Some(_) => ErrorCode::ActionFailed,
        // The expression threw: the page's doing, not the params'.
        None if text.starts_with("The expression threw") => ErrorCode::ActionFailed,
        None => ErrorCode::InvalidParams,
    };
    let mut error = WireError::new(kind, text);
    if let Some(code) = code {
        error.data = Some(json!({ "browserCode": code }));
    }
    error
}

/// The tab the user sees among `scope`'s pages.
fn shown_page(host: &dyn Host, scope: &Scope) -> Result<PageId, WireError> {
    (host.pages(scope).iter())
        .map(|page| page.info())
        .find(|info| info.shown)
        .map(|info| info.id)
        .ok_or_else(|| {
            WireError::new(
                ErrorCode::NotFound,
                "No browser tab of the project is in view; pass \"page\" (see browser.tabs)",
            )
        })
}

/// A page's URL and title now.
fn info(host: &dyn Host, scope: &Scope, id: PageId) -> (String, String) {
    host.page(scope, id)
        .map(|page| page.info())
        .map(|info| (info.url, info.title))
        .unwrap_or_default()
}

fn tab_json(info: &PageInfo) -> Value {
    json!({
        "page": info.id.to_string(),
        "url": info.url,
        "title": info.title,
        "active": info.shown,
    })
}

fn action_json(host: &dyn Host, scope: &Scope, id: PageId, text: String) -> Value {
    json!({ "page": id.to_string(), "url": info(host, scope, id).0, "text": text })
}

/// The ref an action takes: a given ref, or the first one a snapshot under
/// the selector lists.
async fn element(
    host: &Rc<dyn Host>,
    scope: &Scope,
    id: PageId,
    target: Target,
) -> Result<String, WireError> {
    match target {
        Target::Ref(r) => Ok(r),
        Target::Selector(selector) => {
            let arguments = json!({ "page": id, "selector": selector });
            let text = tool(host, scope, "browser_snapshot", arguments).await?;
            first_ref(&text).ok_or_else(|| {
                WireError::new(
                    ErrorCode::NotFound,
                    format!("Nothing to act on at or under {selector} on page {id}"),
                )
            })
        }
    }
}

// Reading the tools' answers.

/// The first `[@eN]` ref of a snapshot.
fn first_ref(snapshot: &str) -> Option<String> {
    let start = snapshot.find("[@e")? + 1;
    let rest = &snapshot[start..];
    let end = rest.find(']')?;
    let r = &rest[..end];
    (r.len() > 2 && r[2..].chars().all(|c| c.is_ascii_digit())).then(|| r.to_owned())
}

/// The page id in `browser_tab_open`'s "Opened page 12 in the background…".
fn opened_page(text: &str) -> Option<PageId> {
    let rest = text.strip_prefix("Opened page ")?;
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse().ok()
}

/// A snapshot without its `Page 12 "Title" https://…` line (the result
/// carries those apart).
fn without_snapshot_header(text: &str) -> String {
    match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("Page ") => rest.to_owned(),
        None if text.starts_with("Page ") => String::new(),
        _ => text.to_owned(),
    }
}

/// A page read without its `# Title` and `URL: …` lines.
fn without_read_header(text: &str) -> String {
    let mut lines = text.splitn(3, '\n');
    match (lines.next(), lines.next(), lines.next()) {
        (Some(title), Some(url), rest) if title.starts_with("# ") && url.starts_with("URL: ") => {
            rest.unwrap_or_default().trim_start_matches('\n').to_owned()
        }
        _ => text.to_owned(),
    }
}

/// `browser_eval` evaluates an expression: a script with a `return`
/// statement is a function body, run as an async function.
fn eval_expression(script: &str) -> String {
    let script = script.trim();
    if has_return(script) {
        format!("(async () => {{\n{script}\n}})()")
    } else {
        script.to_owned()
    }
}

/// Whether `script` has `return` where a statement starts.
fn has_return(script: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    script.match_indices("return").any(|(at, _)| {
        let head = &script[..at];
        let trimmed = head.trim_end();
        let new_line = head[trimmed.len()..].contains('\n');
        let after = script[at + "return".len()..].chars().next();
        (new_line || matches!(trimmed.chars().last(), None | Some(';' | '{' | '}')))
            && !after.is_some_and(is_word)
    })
}

/// `browser_eval`'s text as a value: its JSON, `null` for `undefined`, or
/// the text (a description of what has no JSON form).
fn eval_value(text: &str) -> Value {
    if text == "undefined" {
        return Value::Null;
    }
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_are_checked() {
        assert_eq!(plan("browser.tabs", &json!({})).unwrap(), Some(Plan::Tabs));
        assert_eq!(
            plan("browser.read", &json!({"page": "12"})).unwrap(),
            Some(Plan::Read(Some(12)))
        );
        assert_eq!(
            plan("browser.snapshot", &json!({"page": 7})).unwrap(),
            Some(Plan::Snapshot(Some(7)))
        );
        assert_eq!(
            plan(
                "browser.goto",
                &json!({"url": " https://a.test ", "newTab": true})
            )
            .unwrap(),
            Some(Plan::Goto {
                page: None,
                url: "https://a.test".into(),
                new_tab: true
            })
        );
        assert_eq!(
            plan("browser.click", &json!({"ref": "e3"})).unwrap(),
            Some(Plan::Click(None, Target::Ref("@e3".into())))
        );
        assert_eq!(
            plan("browser.fill", &json!({"selector": "#q", "value": ""})).unwrap(),
            Some(Plan::Fill(
                None,
                Target::Selector("#q".into()),
                String::new()
            ))
        );
        assert_eq!(plan("browser.screenshot", &json!({})).unwrap(), None);
        for (method, params) in [
            ("browser.read", json!({"page": "x"})),
            ("browser.read", json!({"page": true})),
            ("browser.goto", json!({})),
            (
                "browser.goto",
                json!({"url": "https://a.test", "newTab": "yes"}),
            ),
            ("browser.click", json!({})),
            ("browser.click", json!({"ref": "@e1", "selector": "a"})),
            ("browser.fill", json!({"ref": "@e1"})),
            ("browser.press", json!({"key": ""})),
            ("browser.eval", json!({})),
        ] {
            let error = plan(method, &params).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidParams, "{method} {params}");
        }
    }

    #[test]
    fn plugins_get_sessions_of_their_own() {
        let a = plugin_session("test.browser-a");
        let b = plugin_session("test.browser-b");
        assert_ne!(a, b);
        assert_eq!(a, plugin_session("test.browser-a"));
        assert!(a <= FIRST_SESSION && b <= FIRST_SESSION);
    }

    #[test]
    fn tool_answers_are_read() {
        assert_eq!(
            first_ref("Page 3 \"A\" https://a.test\n[Main]\n  [@e4] button \"Go\"\n  [@e5] link"),
            Some("@e4".into())
        );
        assert_eq!(first_ref("Page 3\n(nothing interactive here)"), None);
        assert_eq!(
            opened_page("Opened page 42 in the background. Loaded https://a.test"),
            Some(42)
        );
        assert_eq!(opened_page("Something else"), None);
        assert_eq!(
            without_snapshot_header("Page 3 \"A\" https://a.test\n  [@e1] link \"x\""),
            "  [@e1] link \"x\""
        );
        assert_eq!(
            without_read_header("# A\nURL: https://a.test\n\nHello\n\nWorld"),
            "Hello\n\nWorld"
        );
        assert_eq!(without_read_header("plain"), "plain");
        assert_eq!(eval_value("undefined"), Value::Null);
        assert_eq!(eval_value("{\n  \"a\": 1\n}"), json!({"a": 1}));
        assert_eq!(eval_value("HTMLDivElement"), json!("HTMLDivElement"));
        let tab = tab_json(&PageInfo {
            id: 9,
            url: "https://a.test/".into(),
            title: "A".into(),
            loading: false,
            shown: true,
            by_agent: false,
            isolated: false,
            discarded: false,
            kept_visible: false,
            place: None,
        });
        assert_eq!(
            tab,
            json!({"page": "9", "url": "https://a.test/", "title": "A", "active": true})
        );
    }

    #[test]
    fn scripts_with_return_run_as_function_bodies() {
        assert_eq!(eval_expression(" document.title "), "document.title");
        assert!(eval_expression("return document.title").starts_with("(async () => {"));
        assert!(eval_expression("const a = 1; return a").starts_with("(async () => {"));
        assert!(eval_expression("if (x) { return 1 }").starts_with("(async () => {"));
        assert!(eval_expression("const a = f()\nreturn a").starts_with("(async () => {"));
        assert_eq!(eval_expression("returnValue"), "returnValue");
        assert_eq!(eval_expression("a.return"), "a.return");
    }

    #[test]
    fn tool_failures_get_codes() {
        let error = tool_error("browser_no_page: there is no page 4 here.");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.data, Some(json!({"browserCode": "browser_no_page"})));
        assert_eq!(
            tool_error("browser_timeout: browser_goto did not finish").code,
            ErrorCode::Timeout
        );
        assert_eq!(
            tool_error("browser_user_control: the user took control").code,
            ErrorCode::Conflict
        );
        assert_eq!(
            tool_error("browser_cdp_error: Page.navigate: x").code,
            ErrorCode::ActionFailed
        );
        assert_eq!(
            tool_error("The expression threw: ReferenceError").code,
            ErrorCode::ActionFailed
        );
        assert_eq!(tool_error("url is required").code, ErrorCode::InvalidParams);
    }
}
