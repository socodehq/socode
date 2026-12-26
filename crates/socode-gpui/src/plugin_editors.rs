//! Plugin pages (`web` tier, docs/native/plugins/ui.md §10): serves an
//! active plugin's files at `socode-plugin://<key>/…`, puts a bridge first in
//! each page and carries the page's calls to their owner. Custom editors get
//! the document bridge (`plugin_editors/bridge.js`) and talk to the file
//! editor that owns the document; HTML panels get the message bridge
//! (`plugin_editors/panel_bridge.js`) and talk to the plugin's worker
//! (`plugin_views/web.rs`).
//!
//! Requests arrive on CEF's IO thread. Each open page has a session: a
//! random token in its page's address, the channel its calls go to, and the
//! events waiting for the page's long poll.

use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, RwLock},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use socode_cef::extensions::{ExtRequest, ExtensionRequests, Head, Responder};

pub(crate) const SCHEME: &str = socode_cef::extensions::PLUGIN_SCHEME;
const BRIDGE: &str = include_str!("plugin_editors/bridge.js");
const PANEL_BRIDGE: &str = include_str!("plugin_editors/panel_bridge.js");
/// A parked poll is answered empty after this, so the page polls again.
const POLL: Duration = Duration::from_secs(25);
/// Largest document a plugin editor takes.
pub(crate) const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
/// Largest request body the bridge takes: a whole document, as base64 when
/// it is bytes.
const MAX_BODY: usize = 96 * 1024 * 1024;
/// Largest message an HTML panel and its worker send each other.
pub(crate) const MAX_PANEL_MESSAGE: usize = 64 * 1024;
/// Largest request body of a panel page: one message and its envelope.
const MAX_PANEL_BODY: usize = MAX_PANEL_MESSAGE + 1024;
/// Events kept for a page that does not poll; older ones are dropped.
const MAX_QUEUED_EVENTS: usize = 1024;

/// The content security policy of everything a plugin's origin serves (a
/// worker follows its script's own policy, and an SVG opened as a page has
/// scripts too): its own origin only, WebAssembly allowed (Excalidraw's font
/// tools), no frames, no network. The profile's seal
/// (`socode_cef::Profile::for_plugin`) holds without it.
const CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; \
    connect-src 'self' data: blob:; worker-src 'self' blob:; media-src 'self' data: blob:; \
    frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// A response of a plugin's origin.
fn head(status: i32, mime: &str) -> Head {
    Head::new(status, mime).header("Content-Security-Policy", CSP)
}

/// The roots of active plugins with editors, by key.
static SERVED: LazyLock<RwLock<HashMap<String, PathBuf>>> = LazyLock::new(Default::default);

/// Replaces the plugins whose files are served.
pub(crate) fn publish(roots: HashMap<String, PathBuf>) {
    if let Ok(mut served) = SERVED.write() {
        *served = roots;
    }
}

/// A call from an editor page, answered with `responder`.
pub(crate) struct Call {
    pub op: Value,
    pub responder: Responder,
}

struct Session {
    key: String,
    /// The bridge's configuration, given to the page with the script.
    config: Value,
    calls: async_channel::Sender<Call>,
    events: VecDeque<Value>,
    poller: Option<(Responder, Instant)>,
    /// The bridge served to the page.
    script: &'static str,
    /// Largest request body the session takes.
    max_body: usize,
}

static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);

/// Opens a session for an editor page of plugin `key`; its calls arrive on
/// the receiver. The page's address carries the token.
pub(crate) fn open_session(key: &str, config: Value) -> (String, async_channel::Receiver<Call>) {
    open_with(key, config, BRIDGE, MAX_BODY)
}

/// Opens a session for an HTML panel of plugin `key`: its page gets the
/// message bridge, and its calls (`post`) arrive on the receiver.
pub(crate) fn open_panel_session(
    key: &str,
    config: Value,
) -> (String, async_channel::Receiver<Call>) {
    open_with(key, config, PANEL_BRIDGE, MAX_PANEL_BODY)
}

fn open_with(
    key: &str,
    config: Value,
    script: &'static str,
    max_body: usize,
) -> (String, async_channel::Receiver<Call>) {
    start();
    let token = socode_core::browser::extensions::random_token();
    let (tx, rx) = async_channel::unbounded();
    if let Ok(mut sessions) = SESSIONS.lock() {
        sessions.insert(
            token.clone(),
            Session {
                key: key.to_owned(),
                config,
                calls: tx,
                events: VecDeque::new(),
                poller: None,
                script,
                max_body,
            },
        );
    }
    (token, rx)
}

/// Ends a session: the page's poll stops and its calls are refused.
pub(crate) fn close_session(token: &str) {
    let session = SESSIONS.lock().ok().and_then(|mut s| s.remove(token));
    if let Some((poller, _)) = session.and_then(|s| s.poller) {
        poller.respond(Head::new(410, "text/plain"), Vec::new());
    }
}

/// Sends an event to the page.
pub(crate) fn push(token: &str, event: Value) {
    let poller = {
        let Ok(mut sessions) = SESSIONS.lock() else {
            return;
        };
        let Some(session) = sessions.get_mut(token) else {
            return;
        };
        session.events.push_back(event);
        while session.events.len() > MAX_QUEUED_EVENTS {
            session.events.pop_front();
        }
        session
            .poller
            .take()
            .map(|(poller, _)| (poller, session.events.drain(..).collect::<Vec<_>>()))
    };
    if let Some((poller, events)) = poller {
        poller.json(200, &Value::Array(events));
    }
}

/// The address of an editor or panel page.
pub(crate) fn page_url(key: &str, entry: &str, token: &str) -> String {
    format!("{SCHEME}://{key}/{entry}?socode-session={token}")
}

/// `scheme://key/`: what a sealed editor page may load.
pub(crate) fn origin(key: &str) -> String {
    format!("{SCHEME}://{key}/")
}

/// Installs the handler and the poll timer, once.
fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        socode_cef::extensions::set_plugin_handler(Arc::new(Handler));
        // Parked polls are answered empty now and then, so neither side
        // waits on a connection that died quietly.
        std::thread::Builder::new()
            .name("plugin-editor-polls".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    let expired: Vec<Responder> = SESSIONS.lock().map_or_else(
                        |_| Vec::new(),
                        |mut sessions| {
                            sessions
                                .values_mut()
                                .filter(|s| {
                                    s.poller
                                        .as_ref()
                                        .is_some_and(|(_, at)| at.elapsed() >= POLL)
                                })
                                .filter_map(|s| s.poller.take().map(|(r, _)| r))
                                .collect()
                        },
                    );
                    for poller in expired {
                        poller.json(200, &json!([]));
                    }
                }
            })
            .ok();
    });
}

struct Handler;

impl ExtensionRequests for Handler {
    fn handle(&self, request: ExtRequest, responder: Responder) {
        let Some((key, path, query)) = split_url(&request.url) else {
            return refuse(responder, 404);
        };
        match path.as_str() {
            "__socode/bridge.js" => bridge_script(&key, &query, responder),
            "__socode/api" => api(&key, &request, responder),
            "__socode/events" => poll(&key, &request, responder),
            _ => serve_file(&key, &path, &query, responder),
        }
    }
}

fn refuse(responder: Responder, status: i32) {
    responder.respond(Head::new(status, "text/plain"), Vec::new());
}

/// `socode-plugin://<key>/<path>?<query>` → (key, decoded path, query).
fn split_url(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix(&format!("{SCHEME}://"))?;
    let (key, rest) = rest.split_once('/').unwrap_or((rest, ""));
    let rest = rest.split('#').next().unwrap_or("");
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    Some((
        key.to_ascii_lowercase(),
        percent_decode(path),
        query.to_owned(),
    ))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(value) = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(value);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_value<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

/// The session `token`'s key, if the session is open.
fn session_key(token: &str) -> Option<String> {
    SESSIONS.lock().ok()?.get(token).map(|s| s.key.clone())
}

fn bridge_script(key: &str, query: &str, responder: Responder) {
    let Some(token) = query_value(query, "socode-session") else {
        return refuse(responder, 403);
    };
    let config = SESSIONS.lock().ok().and_then(|sessions| {
        let session = sessions.get(token).filter(|s| s.key == key)?;
        let mut config = session.config.clone();
        config["session"] = Value::from(token);
        Some((config, session.script))
    });
    let Some((config, script)) = config else {
        return refuse(responder, 403);
    };
    let body = format!("globalThis.__SOCODE_CFG = {config};\n{script}");
    responder.respond(
        head(200, "text/javascript").header("Cache-Control", "no-store"),
        body.into_bytes(),
    );
}

/// The page's session, checked against the origin it called from.
fn caller(key: &str, request: &ExtRequest) -> Option<String> {
    let token = request.header("x-socode-session")?.to_owned();
    (session_key(&token)? == key).then_some(token)
}

fn api(key: &str, request: &ExtRequest, responder: Responder) {
    let Some(token) = caller(key, request) else {
        return refuse(responder, 403);
    };
    let session = SESSIONS
        .lock()
        .ok()
        .and_then(|s| s.get(&token).map(|s| (s.calls.clone(), s.max_body)));
    let Some((calls, max_body)) = session else {
        return refuse(responder, 410);
    };
    if !request.method.eq_ignore_ascii_case("POST") || request.body.len() > max_body {
        return refuse(responder, 400);
    }
    let Ok(op) = serde_json::from_slice::<Value>(&request.body) else {
        return refuse(responder, 400);
    };
    if let Err(error) = calls.try_send(Call { op, responder }) {
        refuse(error.into_inner().responder, 410);
    }
}

fn poll(key: &str, request: &ExtRequest, responder: Responder) {
    let Some(token) = caller(key, request) else {
        return refuse(responder, 410);
    };
    let ready = {
        let Ok(mut sessions) = SESSIONS.lock() else {
            return refuse(responder, 410);
        };
        let Some(session) = sessions.get_mut(&token) else {
            return refuse(responder, 410);
        };
        if session.events.is_empty() {
            // One poll at a time: an older one is answered empty.
            let older = session.poller.replace((responder, Instant::now()));
            drop(sessions);
            if let Some((older, _)) = older {
                older.json(200, &json!([]));
            }
            return;
        }
        (responder, session.events.drain(..).collect::<Vec<_>>())
    };
    ready.0.json(200, &Value::Array(ready.1));
}

fn serve_file(key: &str, path: &str, query: &str, responder: Responder) {
    let root = SERVED.read().ok().and_then(|s| s.get(key).cloned());
    let Some(root) = root else {
        return refuse(responder, 404);
    };
    let Some(bytes) = read_inside(&root, path) else {
        return refuse(responder, 404);
    };
    let mime = mime(path);
    if mime != "text/html" {
        return responder.respond(head(200, mime).header("Cache-Control", "no-cache"), bytes);
    }
    // An editor or panel page: only with an open session of this plugin, and with
    // the bridge as its first script.
    let token = query_value(query, "socode-session")
        .filter(|t| session_key(t).as_deref() == Some(key))
        .map(str::to_owned);
    let Some(token) = token else {
        return refuse(responder, 403);
    };
    responder.respond(
        head(200, "text/html").header("Cache-Control", "no-store"),
        with_bridge(&bytes, &token),
    );
}

/// Puts `<script src="/__socode/bridge.js?…">` right after `<head>`.
fn with_bridge(html: &[u8], token: &str) -> Vec<u8> {
    let text = String::from_utf8_lossy(html);
    let tag = format!("<script src=\"/__socode/bridge.js?socode-session={token}\"></script>");
    let lower = text.to_ascii_lowercase();
    let at = ["<head", "<html"]
        .iter()
        .find_map(|tag| {
            let start = lower.find(tag)?;
            lower[start..].find('>').map(|end| start + end + 1)
        })
        .unwrap_or(0);
    format!("{}{tag}{}", &text[..at], &text[at..]).into_bytes()
}

/// A file under `root`; `None` when missing or outside it (no `..`, no
/// links out).
fn read_inside(root: &Path, path: &str) -> Option<Vec<u8>> {
    let relative = Path::new(path);
    if path.is_empty()
        || relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let real = root.join(relative).canonicalize().ok()?;
    if !real.starts_with(root.canonicalize().ok()?) || !real.is_file() {
        return None;
    }
    std::fs::read(real).ok()
}

fn mime(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Starts Chromium for a plugin page, if it is not running yet.
pub(crate) fn ensure_engine(engine: &gpui::Entity<crate::browser::Engine>, cx: &mut gpui::App) {
    if let Some(profiles) = crate::plugins::browser_profiles(cx) {
        engine.update(cx, |engine, cx| engine.ensure(profiles, cx));
    }
}

/// The user's language for a page, as `en-US`.
pub(crate) fn locale() -> String {
    std::env::var("LANG")
        .ok()
        .and_then(|lang| lang.split('.').next().map(|l| l.replace('_', "-")))
        .filter(|l| !l.is_empty() && l != "C" && l != "POSIX")
        .unwrap_or_else(|| "en-US".into())
}

/// Plugin pages keep their own storage, apart from the browser's and from
/// other plugins' (a plugin's editors and panels share one).
pub(crate) fn profile(key: &str) -> socode_cef::Profile {
    socode_cef::Profile::for_plugin(key)
}

/// The page's theme: dark or light, and the color tokens its CSS may use
/// (`--socode-*`, mirrored as `--orca-*` for editors written for Orca).
pub(crate) fn theme() -> Value {
    use crate::theme::{accent_color, content, is_light, shell_fill};
    let hex = |color: gpui::Hsla| {
        let rgba = color.to_rgb();
        format!(
            "#{:02x}{:02x}{:02x}",
            (rgba.r * 255.).round() as u8,
            (rgba.g * 255.).round() as u8,
            (rgba.b * 255.).round() as u8
        )
    };
    let mut background = shell_fill();
    background.a = 1.;
    let tokens = [
        ("background", hex(background)),
        ("foreground", hex(content(1.))),
        ("muted-foreground", hex(content(0.55))),
        ("popover", hex(background)),
        ("popover-foreground", hex(content(1.))),
        ("border", hex(content(0.15))),
        ("primary", hex(accent_color())),
        ("primary-foreground", hex(background)),
    ];
    let css = tokens
        .iter()
        .flat_map(|(name, value)| {
            [
                format!("--socode-{name}:{value};"),
                format!("--orca-{name}:{value};"),
            ]
        })
        .collect::<String>();
    json!({ "dark": !is_light(), "tokens": css })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_split_into_key_path_and_query() {
        let (key, path, query) = split_url(
            "socode-plugin://local.excalidraw/editor/index%20x.html?socode-session=abc#top",
        )
        .unwrap();
        assert_eq!(key, "local.excalidraw");
        assert_eq!(path, "editor/index x.html");
        assert_eq!(query_value(&query, "socode-session"), Some("abc"));
        assert!(split_url("mcext://x/y").is_none());
    }

    #[test]
    fn the_bridge_goes_first_in_the_head() {
        let page = with_bridge(
            b"<!doctype html><html lang=en><head><script type=module src=a.js></script>",
            "t",
        );
        let page = String::from_utf8(page).unwrap();
        let bridge = page.find("__socode/bridge.js?socode-session=t").unwrap();
        assert!(bridge < page.find("a.js").unwrap());
        assert!(bridge > page.find("<head>").unwrap());
    }

    #[test]
    fn everything_a_plugin_serves_carries_the_policy() {
        // Not only pages: a worker and an SVG document run scripts too.
        for mime in ["text/html", "text/javascript", "image/svg+xml"] {
            let head = head(200, mime);
            assert_eq!(head.mime, mime);
            assert_eq!(
                head.headers,
                [("Content-Security-Policy".to_owned(), CSP.to_owned())]
            );
        }
    }

    #[test]
    fn files_stay_inside_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("editor")).unwrap();
        std::fs::write(dir.path().join("editor/index.html"), "x").unwrap();
        assert!(read_inside(dir.path(), "editor/index.html").is_some());
        assert!(read_inside(dir.path(), "../etc/passwd").is_none());
        assert!(read_inside(dir.path(), "/etc/passwd").is_none());
        assert!(read_inside(dir.path(), "editor").is_none());
    }

    #[test]
    fn panel_sessions_get_the_message_bridge() {
        let (token, _calls) = open_panel_session("local.x", json!({"view": "v1"}));
        let (script, max_body) = {
            let sessions = SESSIONS.lock().unwrap();
            let session = sessions.get(&token).unwrap();
            (session.script, session.max_body)
        };
        assert_eq!(script, PANEL_BRIDGE);
        assert_eq!(max_body, MAX_PANEL_BODY);
        close_session(&token);
    }

    #[test]
    fn queued_events_are_bounded() {
        let (token, _calls) = open_panel_session("local.x", json!({}));
        for n in 0..MAX_QUEUED_EVENTS + 10 {
            push(&token, json!({"type": "message", "message": n}));
        }
        let first = {
            let sessions = SESSIONS.lock().unwrap();
            let session = sessions.get(&token).unwrap();
            assert_eq!(session.events.len(), MAX_QUEUED_EVENTS);
            session.events.front().cloned().unwrap()
        };
        assert_eq!(first["message"], json!(10));
        close_session(&token);
    }

    #[test]
    fn sessions_queue_events_until_polled() {
        let (token, _calls) = open_session("local.x", json!({}));
        assert_eq!(session_key(&token).as_deref(), Some("local.x"));
        push(&token, json!({"type": "theme"}));
        let queued = SESSIONS.lock().unwrap().get(&token).unwrap().events.len();
        assert_eq!(queued, 1);
        close_session(&token);
        assert!(session_key(&token).is_none());
    }
}
