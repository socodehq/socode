//! What a page asks the user: HTTP authentication (`CefRequestHandler`)
//! and JavaScript's `alert`, `confirm`, `prompt` and `beforeunload`
//! (`CefJSDialogHandler`). The host shows its own dialogs and answers
//! through the request; one dropped unanswered declines.
//!
//! Alloy's own JavaScript dialogs are Chrome's tab-modal Views dialogs, which
//! need a Views host the native-parent page lacks, and would sit in a window
//! of their own above the app. Our handler replaces them on every platform.

use std::sync::{Arc, Mutex};

use cef::*;

use crate::view::{BrowserEvent, PageState};

/// A CEF callback that may be answered from any thread, as CEF allows for
/// these continuation callbacks.
pub(crate) struct AnyThread<T>(pub(crate) T);
// SAFETY: CEF's continuation callbacks are reference counted atomically and
// may be executed on any thread.
unsafe impl<T> Send for AnyThread<T> {}

/// What an authentication challenge says. The credentials never pass
/// through here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthChallenge {
    pub host: String,
    pub port: u16,
    /// May be empty.
    pub realm: String,
    /// The challenge is a proxy's, not the site's.
    pub proxy: bool,
}

/// A page waits for a user name and password. Answer once; dropping the
/// last clone unanswered cancels the request.
#[derive(Clone)]
pub struct AuthRequest {
    pub challenge: AuthChallenge,
    reply: Arc<AuthReply>,
}

struct AuthReply(Mutex<Option<AnyThread<AuthCallback>>>);

impl AuthReply {
    fn take(&self) -> Option<AuthCallback> {
        self.0.lock().ok()?.take().map(|c| c.0)
    }
}

impl Drop for AuthReply {
    fn drop(&mut self) {
        if let Some(callback) = self.take() {
            if !crate::runtime::is_started() {
                // CEF shut down: no call may follow, not even a release.
                std::mem::forget(callback);
                return;
            }
            callback.cancel();
        }
    }
}

impl AuthRequest {
    pub fn sign_in(&self, user: &str, password: &str) {
        if let Some(callback) = self.reply.take() {
            callback.cont(Some(&user.into()), Some(&password.into()));
        }
    }

    pub fn cancel(&self) {
        if let Some(callback) = self.reply.take() {
            callback.cancel();
        }
    }
}

impl std::fmt::Debug for AuthRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthRequest")
            .field("challenge", &self.challenge)
            .finish_non_exhaustive()
    }
}

impl PartialEq for AuthRequest {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.reply, &other.reply)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Alert,
    Confirm,
    /// `window.prompt`, with its default text.
    Prompt(String),
    /// Leaving or reloading a page whose `beforeunload` objects.
    BeforeUnload {
        reload: bool,
    },
}

/// A JavaScript dialog the page waits on. Answer once; dropping the last
/// clone unanswered declines it (Cancel; leave the page alone).
#[derive(Clone)]
pub struct JsDialog {
    pub kind: DialogKind,
    /// The page's origin, for the dialog's title. May be empty.
    pub origin: String,
    pub message: String,
    reply: Arc<DialogReply>,
}

struct DialogReply(Mutex<Option<AnyThread<JsdialogCallback>>>);

impl DialogReply {
    fn take(&self) -> Option<JsdialogCallback> {
        self.0.lock().ok()?.take().map(|c| c.0)
    }
}

impl Drop for DialogReply {
    fn drop(&mut self) {
        if let Some(callback) = self.take() {
            if !crate::runtime::is_started() {
                std::mem::forget(callback);
                return;
            }
            callback.cont(0, None);
        }
    }
}

impl JsDialog {
    /// OK (or Leave), with the prompt's text.
    pub fn accept(&self, text: Option<&str>) {
        if let Some(callback) = self.reply.take() {
            callback.cont(1, text.map(CefString::from).as_ref());
        }
    }

    pub fn decline(&self) {
        if let Some(callback) = self.reply.take() {
            callback.cont(0, None);
        }
    }
}

impl JsDialog {
    /// A dialog no page waits on, for the host's tests: answering it does
    /// nothing.
    pub fn detached(kind: DialogKind, origin: &str, message: &str) -> Self {
        JsDialog {
            kind,
            origin: origin.to_owned(),
            message: message.to_owned(),
            reply: Arc::new(DialogReply(Mutex::new(None))),
        }
    }
}

impl std::fmt::Debug for JsDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsDialog")
            .field("kind", &self.kind)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl PartialEq for JsDialog {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.reply, &other.reply)
    }
}

fn string(value: Option<&CefString>) -> String {
    value.map(|s| s.to_string()).unwrap_or_default()
}

// The page's request handler. Other request callbacks join this one: a
// client has a single request handler.
wrap_request_handler! {
    pub(crate) struct PageRequestHandler {
        state: PageState,
    }

    impl RequestHandler {
        // A click to another site in a page that peeks stops here; the
        // host shows it in Peek (BrowserView::set_peek_host). So does a
        // click on a link to the app itself, which the host follows, and
        // whatever would take a locked page away (BrowserView::lock).
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            user_gesture: ::std::os::raw::c_int,
            is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let (Some(browser), Some(frame), Some(request)) = (browser, frame, request) else {
                return 0;
            };
            if frame.is_main() == 0 {
                return 0;
            }
            let clicked = user_gesture != 0 && is_redirect == 0;
            let url = CefString::from(&request.url()).to_string();
            if clicked && is_app_link(&url) && sealed_origin(browser.identifier()).is_none() {
                self.state.send(BrowserEvent::AppLink(url));
                return 1;
            }
            if is_locked(browser.identifier())
                && leaves(&CefString::from(&frame.url()).to_string(), &url)
            {
                self.state.send(BrowserEvent::LeaveRequested {
                    url,
                    user_gesture: user_gesture != 0,
                });
                return 1;
            }
            if !clicked {
                return 0;
            }
            let Some(home) = peek_host(browser.identifier()) else {
                return 0;
            };
            let method = CefString::from(&request.method()).to_string();
            if !method.eq_ignore_ascii_case("GET") || !peeks(&home, &url) {
                return 0;
            }
            self.state.send(BrowserEvent::PeekRequested(url));
            1
        }

        // A middle or ⌘-click on a link opens a new page (crate::popup).
        fn on_open_urlfrom_tab(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            crate::popup::open_url_from_tab(
                &self.state,
                browser,
                target_url,
                target_disposition,
                user_gesture != 0,
            )
        }

        // Called on CEF's IO thread; the event channel is thread safe.
        fn auth_credentials(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            is_proxy: ::std::os::raw::c_int,
            host: Option<&CefString>,
            port: ::std::os::raw::c_int,
            realm: Option<&CefString>,
            _scheme: Option<&CefString>,
            callback: Option<&mut AuthCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else { return 0 };
            let request = AuthRequest {
                challenge: AuthChallenge {
                    host: string(host),
                    port: u16::try_from(port).unwrap_or_default(),
                    realm: string(realm),
                    proxy: is_proxy != 0,
                },
                reply: Arc::new(AuthReply(Mutex::new(Some(AnyThread(callback.clone()))))),
            };
            self.state.send(BrowserEvent::Auth(request));
            1
        }

        // A certificate the network stack would not trust (crate::certs).
        fn on_certificate_error(
            &self,
            _browser: Option<&mut Browser>,
            cert_error: Errorcode,
            request_url: Option<&CefString>,
            ssl_info: Option<&mut Sslinfo>,
            callback: Option<&mut cef::Callback>,
        ) -> ::std::os::raw::c_int {
            crate::certs::certificate_error(
                &self.state,
                cert_error.get_raw(),
                &string(request_url),
                ssl_info,
                callback,
            )
        }

        // A sealed page (a plugin editor) may load only its own origin and
        // in-memory data; everything else is cancelled before it leaves.
        fn resource_request_handler(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            let origin = sealed_origin(browser?.identifier())?;
            Some(SealedRequests::new(origin))
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: ::std::os::raw::c_int,
            _error_string: Option<&CefString>,
        ) {
            self.state.send(BrowserEvent::RenderProcessGone);
        }
    }
}

wrap_jsdialog_handler! {
    pub(crate) struct PageDialogHandler {
        state: PageState,
    }

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            _suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else { return 0 };
            let kind = if dialog_type == JsdialogType::CONFIRM {
                DialogKind::Confirm
            } else if dialog_type == JsdialogType::PROMPT {
                DialogKind::Prompt(string(default_prompt_text))
            } else {
                DialogKind::Alert
            };
            self.state.send(BrowserEvent::Dialog(JsDialog {
                kind,
                origin: string(origin_url),
                message: string(message_text),
                reply: Arc::new(DialogReply(Mutex::new(Some(AnyThread(callback.clone()))))),
            }));
            1
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            message_text: Option<&CefString>,
            is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else { return 0 };
            self.state.send(BrowserEvent::Dialog(JsDialog {
                kind: DialogKind::BeforeUnload {
                    reload: is_reload != 0,
                },
                origin: String::new(),
                message: string(message_text),
                reply: Arc::new(DialogReply(Mutex::new(Some(AnyThread(callback.clone()))))),
            }));
            1
        }

        fn on_reset_dialog_state(&self, _browser: Option<&mut Browser>) {
            // A navigation voided the page's pending dialogs.
            self.state.send(BrowserEvent::DialogsReset);
        }
    }
}

wrap_resource_request_handler! {
    struct SealedRequests {
        origin: String,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut cef::Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CANCEL;
            };
            let url = CefString::from(&request.url()).to_string();
            if sealed_allows(&self.origin, &url) {
                ReturnValue::CONTINUE
            } else {
                ReturnValue::CANCEL
            }
        }
    }
}

/// What cancels every request of a page or profile sealed to `origin`.
pub(crate) fn sealed_requests(origin: String) -> ResourceRequestHandler {
    SealedRequests::new(origin)
}

/// Pages that may load only their own origin, by browser id.
static SEALED: std::sync::LazyLock<Mutex<std::collections::HashMap<i32, String>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn set_sealed(browser: i32, origin: Option<String>) {
    if let Ok(mut sealed) = SEALED.lock() {
        match origin {
            Some(origin) => sealed.insert(browser, origin),
            None => sealed.remove(&browser),
        };
    }
}

pub(crate) fn sealed_origin(browser: i32) -> Option<String> {
    SEALED.lock().ok()?.get(&browser).cloned()
}

/// Whether a sealed page to `origin` (`scheme://host/`) may load `url`:
/// that origin, `data:` and `blob:` (its own in-memory resources), and
/// `about:blank`.
pub(crate) fn sealed_allows(origin: &str, url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with(&origin.to_ascii_lowercase())
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
        || lower == "about:blank"
}

/// The site each peeking page keeps to, by browser id.
static PEEK_HOSTS: std::sync::LazyLock<Mutex<std::collections::HashMap<i32, String>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn set_peek_host(browser: i32, host: Option<String>) {
    if let Ok(mut hosts) = PEEK_HOSTS.lock() {
        match host {
            Some(host) => hosts.insert(browser, host),
            None => hosts.remove(&browser),
        };
    }
}

fn peek_host(browser: i32) -> Option<String> {
    PEEK_HOSTS.lock().ok()?.get(&browser).cloned()
}

/// The pages that stay at their address, by browser id.
static LOCKED: std::sync::LazyLock<Mutex<std::collections::HashSet<i32>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn set_locked(browser: i32, locked: bool) {
    if let Ok(mut pages) = LOCKED.lock() {
        if locked {
            pages.insert(browser);
        } else {
            pages.remove(&browser);
        }
    }
}

fn is_locked(browser: i32) -> bool {
    LOCKED.lock().is_ok_and(|pages| pages.contains(&browser))
}

/// Whether going from `at` to `url` changes more than the query or the
/// fragment.
fn leaves(at: &str, url: &str) -> bool {
    let address = |url: &str| url.split(['?', '#']).next().map(str::to_owned);
    address(at) != address(url)
}

/// Whether `url` is a link to the app, as macOS hands it those of other
/// browsers. The scheme of plugin editors, `socode-plugin`, is not one.
fn is_app_link(url: &str) -> bool {
    url.split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("socode"))
}

/// Whether `url` is a web page on another site than `home`; `www.` and the
/// scheme do not count.
pub(crate) fn peeks(home: &str, url: &str) -> bool {
    fn host(url: &str) -> Option<String> {
        let (scheme, rest) = url.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = authority
            .split(':')
            .next()
            .unwrap_or(authority)
            .to_ascii_lowercase();
        Some(host.strip_prefix("www.").unwrap_or(&host).to_string())
    }
    let home = home.trim().to_ascii_lowercase();
    let home = home.strip_prefix("www.").unwrap_or(&home);
    host(url).is_some_and(|host| !host.is_empty() && host != home)
}

#[cfg(test)]
mod sealed_tests {
    #[test]
    fn app_links_are_told_from_plugin_editors_and_pages() {
        assert!(super::is_app_link("socode://prompt?text=hello"));
        assert!(super::is_app_link("SOCODE://plugins/a/b"));
        assert!(!super::is_app_link("socode-plugin://a.b/index.html"));
        assert!(!super::is_app_link("https://socode.dev/?u=socode://prompt"));
        assert!(!super::is_app_link("about:blank"));
    }

    #[test]
    fn sealed_pages_reach_only_their_origin() {
        let origin = "socode-plugin://local.excalidraw/";
        assert!(super::sealed_allows(
            origin,
            "socode-plugin://local.excalidraw/editor/index.html"
        ));
        assert!(super::sealed_allows(origin, "data:image/png;base64,AAA"));
        assert!(super::sealed_allows(
            origin,
            "blob:socode-plugin://local.excalidraw/1-2"
        ));
        assert!(!super::sealed_allows(origin, "https://excalidraw.com/"));
        assert!(!super::sealed_allows(
            origin,
            "socode-plugin://local.other/x.js"
        ));
        assert!(!super::sealed_allows(
            origin,
            "socode-plugin://local.excalidraw.evil/x"
        ));
        assert!(!super::sealed_allows(origin, "mcext://abc/x"));
    }
}

#[cfg(test)]
mod locked_tests {
    #[test]
    fn a_locked_page_leaves_by_another_path_or_site() {
        let at = "https://a.example/page/1?tab=2#top";
        for stays in ["https://a.example/page/1", "https://a.example/page/1?b#c"] {
            assert!(!super::leaves(at, stays), "{stays}");
        }
        for away in [
            "https://a.example/page/2",
            "https://a.example/",
            "https://b.example/page/1",
            "https://a.example/login?to=/page/1",
            "mailto:a@b.c",
        ] {
            assert!(super::leaves(at, away), "{away}");
        }
    }
}

#[cfg(test)]
mod peek_tests {
    #[test]
    fn only_other_web_sites_peek() {
        assert!(super::peeks("github.com", "https://example.com/a"));
        assert!(!super::peeks("github.com", "https://www.github.com/x"));
        assert!(!super::peeks("www.github.com", "http://github.com:443/"));
        assert!(!super::peeks("github.com", "mailto:a@b.c"));
        assert!(super::peeks("github.com", "https://gist.github.com/"));
    }
}
