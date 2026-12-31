//! claude.ai's own page of an artifact, in the shared profile of SOCode's
//! browser, for one without a saved copy (docs/native/artifacts.md).
use super::{ArtifactView, Body, bar, library::library, notice_button};
use crate::{
    browser::{self, BrowserPage, PageChanged, PageRequest, layers},
    right_panel::spinner,
    settings::widgets::primary_button,
    shell::browser_links::{self, Opens},
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Global, PromptLevel, Subscription, Task, Window,
    div, prelude::*, px,
};
use socode_core::artifacts::{id, is_address, shows_artifact};
use std::any::Any;

const HOST: &str = "claude.ai";
const SIGN_IN: &str = "https://claude.ai/login";
/// The cookie of a signed-in session. SOCode only looks for its name.
const SESSION: &str = "sessionKey";
const CONNECT: &str = "Connect claude.ai to read this artifact in SOCode.";
const ELSEWHERE: &str = "claude.ai opened another page instead of this artifact.";
/// A function of the artifact's id.
const SCRIPT: &str = include_str!("live.js");

/// Whether the shared profile is signed in to claude.ai.
#[derive(Default)]
pub(crate) struct Claude {
    /// `None` until somebody looked.
    connected: Option<bool>,
}

struct Current(Entity<Claude>);
impl Global for Current {}

pub(crate) fn claude(cx: &mut App) -> Entity<Claude> {
    if !cx.has_global::<Current>() {
        let claude = cx.new(|_| Claude::default());
        cx.set_global(Current(claude));
    }
    cx.global::<Current>().0.clone()
}

impl Claude {
    pub(crate) fn connected(&self) -> Option<bool> {
        self.connected
    }

    fn set(&mut self, connected: bool, cx: &mut Context<Self>) {
        self.connected = Some(connected);
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let names = cookies(false, cx);
        cx.spawn(async move |this, cx| {
            let connected = names.await.iter().any(|name| name == SESSION);
            this.update(cx, |this, cx| this.set(connected, cx))
        })
        .detach();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        let gone = cookies(true, cx);
        cx.spawn(async move |this, cx| {
            gone.await;
            this.update(cx, |this, cx| this.set(false, cx))
        })
        .detach();
    }
}

/// Settings' Disconnect, once the user confirms.
pub(crate) fn ask_disconnect(window: &mut Window, cx: &mut App) {
    let answer = window.prompt(
        PromptLevel::Warning,
        "Disconnect claude.ai?",
        Some("SOCode's browser signs out of claude.ai. Saved copies and your other sign-ins stay."),
        &["Disconnect", "Cancel"],
        cx,
    );
    cx.spawn(async move |cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| claude(cx).update(cx, |claude, cx| claude.disconnect(cx)));
        }
    })
    .detach();
}

/// The names of claude.ai's cookies in the shared profile, which `delete`
/// removes.
#[cfg(all(target_os = "macos", not(test)))]
fn cookies(delete: bool, cx: &mut App) -> Task<Vec<String>> {
    let data = library(cx).read(cx).data_dir();
    // Nothing to start Chromium for before the first page.
    let Some(profiles) =
        (data.map(|dir| dir.join("Browser"))).filter(|dir| dir.join("Profiles/default").is_dir())
    else {
        return Task::ready(Vec::new());
    };
    let engine = browser::Engine::global(cx);
    engine.update(cx, |engine, cx| engine.ensure(profiles, cx));
    cx.spawn(async move |cx| {
        let idle = |cx: &App| engine.read(cx).state == browser::EngineState::Idle;
        while cx.update(|cx| idle(cx)) {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(50))
                .await;
        }
        let (sender, names) = async_channel::bounded(1);
        cx.update(|_| {
            socode_cef::cookie_names(&browser::Profile::Default, HOST, delete, move |names| {
                let _ = sender.try_send(names);
            })
        });
        names.recv().await.unwrap_or_default()
    })
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct Cookies(pub Vec<String>);
#[cfg(test)]
impl Global for Cookies {}

#[cfg(test)]
fn cookies(delete: bool, cx: &mut App) -> Task<Vec<String>> {
    let names = &mut cx.default_global::<Cookies>().0;
    if delete {
        names.clear();
    }
    Task::ready(names.clone())
}

#[cfg(not(any(target_os = "macos", test)))]
fn cookies(_: bool, _: &mut App) -> Task<Vec<String>> {
    Task::ready(Vec::new())
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    SigningIn,
    /// Loading out of sight: it may end up at the sign-in.
    Opening,
    Shown,
    /// claude.ai went to another page than the artifact.
    Elsewhere,
}

pub(super) struct Live {
    pub page: Entity<BrowserPage>,
    stage: Stage,
    /// The page has loaded, somewhere past the sign-in.
    arrived: bool,
    /// Without it an opening page gets no animation frames.
    drawing: Option<Box<dyn Any>>,
    /// Waits for the script to have the artifact in place.
    placing: Option<Task<()>>,
    _events: [Subscription; 2],
}

impl Live {
    pub(super) fn drawn(&self) -> bool {
        matches!(self.stage, Stage::SigningIn | Stage::Shown)
    }
}

fn host(url: &str) -> Option<String> {
    Some(url::Url::parse(url).ok()?.host_str()?.to_owned())
}

impl ArtifactView {
    #[cfg(test)]
    pub(crate) fn live_page(&self) -> Option<Entity<BrowserPage>> {
        self.live.as_ref().map(|live| live.page.clone())
    }

    fn wants_page(&self) -> bool {
        cfg!(target_os = "macos")
            && is_address(&self.url)
            && (self.prefers_live || matches!(self.body, Body::Notice(_)))
    }

    /// After the artifact's own content was looked for.
    pub(super) fn look_for_session(&mut self, cx: &mut Context<Self>) {
        if !self.wants_page() {
            self.live = None;
        } else if self.live.is_none() {
            claude(cx).update(cx, |claude, cx| claude.check(cx));
        }
    }

    fn open_page(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let data = library(cx).read(cx).data_dir();
        browser::passwords::init(data.as_ref().map(|dir| dir.join("Browser Passwords")), cx);
        browser::extensions::init(data.clone(), cx);
        let profiles = data.unwrap_or_else(std::env::temp_dir).join("Browser");
        let url = match stage {
            Stage::SigningIn => SIGN_IN.to_owned(),
            _ => self.url.clone(),
        };
        let page = cx.new(|cx| {
            let mut page = BrowserPage::new(url, String::new(), 100, profiles, cx);
            // Without the browser's toolbar.
            page.nav_in_sidebar = true;
            if stage == Stage::Opening {
                let id = serde_json::Value::from(id(&self.url));
                page.set_script(format!("{SCRIPT}({id});"));
            }
            page
        });
        let _events = [
            cx.subscribe(&page, Self::page_changed),
            cx.subscribe(&page, |this, _, request: &PageRequest, cx| {
                this.page_asks(request, cx)
            }),
        ];
        let drawing = (stage == Stage::Opening).then(|| page.read(cx).keep_drawn(cx));
        self.live = Some(Live {
            page,
            stage,
            arrived: false,
            drawing,
            placing: None,
            _events,
        });
        cx.notify();
    }

    fn page_asks(&mut self, request: &PageRequest, cx: &mut Context<Self>) {
        let (url, mut popup) = match request {
            PageRequest::Leave { url, .. } if url.starts_with(SIGN_IN) => {
                return claude(cx).update(cx, |claude, cx| claude.set(false, cx));
            }
            PageRequest::Leave {
                url,
                user_gesture: true,
            } => (url, None),
            PageRequest::Leave { url, .. } => return self.follow_a_click(url.clone(), cx),
            PageRequest::Open { url, popup, .. } => (url, *popup),
            _ => return,
        };
        let signs_in = (self.live.as_ref()).is_some_and(|live| live.stage == Stage::SigningIn);
        if !signs_in
            && !matches!(url.as_str(), "" | "about:blank")
            && let Some(id) = popup.take()
        {
            drop(socode_cef::take_popup(id));
        }
        self.follow(url, popup, cx);
    }

    fn follow(&self, url: &str, popup: Option<u64>, cx: &mut Context<Self>) {
        let Some(window) = self.window else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| match popup {
            // A sign-in with another account answers its opener.
            Some(id) => browser_links::queue(url, Opens::Popup(id), window, cx),
            None => browser_links::open_reply_link(url, false, window, cx),
        });
    }

    /// Chromium reports no gesture for a link in a frame that opens in the
    /// whole page, but the page knows of the click.
    fn follow_a_click(&self, url: String, cx: &mut Context<Self>) {
        let Some(cdp) = (self.live.as_ref()).and_then(|live| live.page.read(cx).cdp()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let clicked = layers::evaluate(&cdp, "navigator.userActivation.isActive".into()).await;
            if clicked == Ok(true.into()) {
                let _ = this.update(cx, |this, cx| this.follow(&url, None, cx));
            }
        })
        .detach();
    }

    fn page_changed(&mut self, page: Entity<BrowserPage>, _: &PageChanged, cx: &mut Context<Self>) {
        cx.notify();
        let Some(live) = &mut self.live else {
            return;
        };
        let page = page.read(cx);
        let signs_in = page.url.starts_with(SIGN_IN);
        if signs_in && live.stage != Stage::SigningIn {
            return claude(cx).update(cx, |claude, cx| claude.set(false, cx));
        }
        live.arrived = !signs_in && !page.loading() && host(&page.url).as_deref() == Some(HOST);
        if live.stage == Stage::Shown && !shows_artifact(&self.url, &page.url) {
            live.stage = Stage::Elsewhere;
        }
        if live.arrived && live.stage != Stage::Shown {
            claude(cx).update(cx, |claude, cx| claude.check(cx));
        }
    }

    /// Follows whether claude.ai is connected.
    pub(super) fn follow_session(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let connected = claude(cx).read(cx).connected;
        let wanted = self.wants_page();
        match (&mut self.live, connected) {
            (None, Some(true)) if wanted => self.open_page(Stage::Opening, cx),
            (Some(live), Some(true)) if live.arrived => match live.stage {
                Stage::SigningIn => self.open_page(Stage::Opening, cx),
                Stage::Shown => {}
                _ if shows_artifact(&self.url, &live.page.read(cx).url) => self.place(cx),
                _ => {
                    live.stage = Stage::Elsewhere;
                    live.drawing = None;
                }
            },
            (Some(live), Some(false)) if live.stage != Stage::SigningIn => {
                self.live = None;
                // Back to the copy, where there is one.
                self.prefers_live = false;
            }
            _ => {}
        }
    }

    /// Shows the page once its script is done with it.
    fn place(&mut self, cx: &mut Context<Self>) {
        let Some(live) = (self.live.as_mut()).filter(|live| live.placing.is_none()) else {
            return;
        };
        let cdp = live.page.read(cx).cdp();
        live.placing = Some(cx.spawn(async move |this, cx| {
            if let Some(cdp) = cdp {
                let _ = layers::evaluate(&cdp, "globalThis.socodePlaced".into()).await;
            }
            let _ = this.update(cx, |this, cx| {
                let Some(live) = &mut this.live else {
                    return;
                };
                live.placing = None;
                let page = live.page.read(cx);
                if live.arrived && shows_artifact(&this.url, &page.url) {
                    page.lock();
                    live.stage = Stage::Shown;
                    live.drawing = None;
                    cx.notify();
                }
            });
        }));
    }

    /// Opens the artifact again; false without a page of claude.ai's.
    pub(super) fn reload_live(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(live) = &self.live else {
            return false;
        };
        if live.stage == Stage::SigningIn {
            live.page.update(cx, |page, _| page.reload_page());
        } else {
            self.open_page(Stage::Opening, cx);
        }
        true
    }

    pub(super) fn toggle_live(&mut self, cx: &mut Context<Self>) {
        self.prefers_live = !self.prefers_live;
        self.look_for_session(cx);
        cx.notify();
    }

    /// The page's address while it asks for a sign-in, as it has no toolbar.
    pub(super) fn sign_in_bar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let live = (self.live.as_ref()).filter(|live| live.stage == Stage::SigningIn)?;
        let at = host(&live.page.read(cx).url).unwrap_or_default();
        let cancel = notice_button("artifact-cancel-sign-in", "Cancel").on_click(cx.listener(
            |this, _, _, cx| {
                this.live = None;
                cx.notify();
            },
        ));
        let text = format!("Signing in at {at}").into();
        Some(bar("artifact-sign-in", "lock", text).child(cancel))
    }

    /// claude.ai's page or the way to it; `None` for an artifact drawn from
    /// SOCode's copy.
    pub(super) fn page_body(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.wants_page() {
            return None;
        }
        let waits = match &self.live {
            Some(live) if live.stage == Stage::Opening => {
                if browser::engine_started() && !live.page.read(cx).has_view() {
                    let page = live.page.clone();
                    cx.defer_in(window, move |this, window, cx| {
                        let loads = page.update(cx, |page, cx| page.load_in_background(window, cx));
                        if let (Err(_), Some(live)) = (loads, &mut this.live) {
                            // The page says what is wrong.
                            live.stage = Stage::Shown;
                            live.drawing = None;
                            cx.notify();
                        }
                    });
                }
                true
            }
            Some(live) if live.stage == Stage::Elsewhere => {
                return Some(self.notice(ELSEWHERE, None, cx));
            }
            Some(live) => return Some(live.page.clone().into_any_element()),
            None => claude(cx).read(cx).connected.is_none(),
        };
        if waits {
            let spinner = spinner("artifact-loading", "loader", 16.);
            return Some(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(spinner)
                    .into_any_element(),
            );
        }
        let connect = primary_button("artifact-connect", "Connect claude.ai", false)
            .debug_selector(|| "artifact-connect".into())
            .text_size(px(13.))
            .child("Connect claude.ai")
            .on_click(cx.listener(|this, _, _, cx| this.open_page(Stage::SigningIn, cx)));
        Some(self.notice(CONNECT, Some(connect.into_any_element()), cx))
    }
}
