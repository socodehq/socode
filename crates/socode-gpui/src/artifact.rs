//! An artifact an agent published on claude.ai, or a document a Mono wrote,
//! drawn from SOCode's own copy (docs/native/artifacts.md).
use crate::{
    browser::webkit::IsolatedPage,
    file_editor::OpenPath,
    input,
    popover::{Anchor, AnchorSlot, Menu, MenuAction, MenuEvent, menu_popover},
    right_panel::{spinner, stroke},
    runtime::{Database, locked},
    shell::OpenArtifacts,
    theme::{content, icon, icon_button, icon_button_menu, is_light},
    transcript::TranscriptView,
};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Role, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use library::{Library, Source, library};
use socode_core::artifacts::{is_address, is_html, is_markdown, title};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub(crate) mod library;
pub(crate) mod library_view;
pub(crate) mod live;
mod share;

pub(crate) const ICON: &str = "sparkles";

/// The script hosts claude.ai lets an artifact load from.
const SCRIPT_HOSTS: &str = "https://cdnjs.cloudflare.com https://cdn.jsdelivr.net \
     https://cdn.tailwindcss.com https://code.jquery.com https://unpkg.com https://cdn.plot.ly";

/// `page` in the skeleton the publisher gives a fragment, in a frame with no
/// origin. A page with a skeleton of its own is read as one all the same. The
/// base keeps `#` links inside the frame.
fn framed(page: &str, light: bool) -> String {
    let theme = if light { "light" } else { "dark" };
    let page = format!(
        "<!doctype html><html data-theme=\"{theme}\"><head><meta charset=\"utf-8\">\
         <base href=\"about:srcdoc\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         script-src 'unsafe-inline' 'unsafe-eval' blob: {SCRIPT_HOSTS}; \
         style-src 'unsafe-inline' https://fonts.googleapis.com {SCRIPT_HOSTS}; \
         font-src data: https://fonts.gstatic.com {SCRIPT_HOSTS}; \
         img-src data: blob:; media-src data: blob:; worker-src blob:; form-action 'none'\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <style>:root{{color-scheme:{theme}}}</style></head><body>{page}"
    );
    let page = page.replace('&', "&amp;").replace('"', "&quot;");
    format!(
        "<!doctype html><style>:root{{color-scheme:{theme}}}html,body,iframe{{display:block;\
         margin:0;border:0;width:100%;height:100%;overflow:hidden}}</style>\
         <iframe sandbox=\"allow-scripts allow-popups\" referrerpolicy=\"no-referrer\" \
         srcdoc=\"{page}\"></iframe>"
    )
}

pub(crate) enum Read {
    Html(String),
    Markdown(String),
    Missing,
    Other(PathBuf),
}

fn read(source: Source, store: &Database) -> Read {
    let text = |html, text| {
        if html {
            Read::Html(text)
        } else {
            Read::Markdown(text)
        }
    };
    match source {
        Source::Text { html, text: body } => text(html, body),
        Source::Stored { html, id } => (locked(store).and_then(|store| store.mono_document(&id)))
            .ok()
            .flatten()
            .map_or(Read::Missing, |document| text(html, document.body)),
        Source::Files(files) => (files.into_iter())
            .find_map(|file| {
                let name = file.to_string_lossy();
                let html = is_html(&name);
                if !html && !is_markdown(&name) {
                    return file.is_file().then(|| Read::Other(file.clone()));
                }
                let bytes = std::fs::read(&file).ok()?;
                Some(text(html, String::from_utf8_lossy(&bytes).into_owned()))
            })
            .unwrap_or(Read::Missing),
    }
}

/// A menu open in one of the artifact views.
struct OpenMenu {
    menu: Entity<Menu>,
    anchor: Anchor,
    _picked: Subscription,
}

impl OpenMenu {
    fn new<V: HasMenu>(
        label: &'static str,
        items: Vec<MenuAction>,
        anchor: Anchor,
        picked: impl Fn(&mut V, &str, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let items = items.into_iter().map(Into::into).collect();
        let menu = cx.new(|cx| Menu::new(label, items, window, cx).width(260.));
        let events = cx.subscribe_in(&menu, window, move |this, _, event, window, cx| {
            *this.menu() = None;
            if let MenuEvent::Picked(id, _) = event {
                picked(this, id, window, cx);
            }
            cx.notify();
        });
        Self {
            menu,
            anchor,
            _picked: events,
        }
    }

    fn popover(&self, cx: &gpui::App) -> impl IntoElement {
        let menu = menu_popover(&self.menu, self.anchor.clone(), cx);
        match &self.anchor {
            Anchor::Slot(button) => menu.ignore(button.clone()),
            _ => menu,
        }
    }
}

trait HasMenu: Sized + 'static {
    fn menu(&mut self) -> &mut Option<OpenMenu>;
}

/// A line that goes after a few seconds.
#[derive(Default)]
struct Note(Option<(SharedString, Task<()>)>);

impl Note {
    fn new<V: 'static>(text: String, note: fn(&mut V) -> &mut Self, cx: &mut Context<V>) -> Self {
        let gone = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |this, cx| {
                note(this).0 = None;
                cx.notify();
            });
        });
        Self(Some((text.into(), gone)))
    }

    fn bar(&self) -> Option<gpui::Div> {
        let (text, _) = self.0.as_ref()?;
        Some(bar("artifact-note", "check-circle", text.clone()))
    }
}

/// A slim line under a header. Nothing can float over a native page for long.
fn bar(selector: &'static str, mark: &'static str, text: SharedString) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(stroke())
        .text_size(px(12.))
        .text_color(content(0.6))
        .child(icon(mark, 14.).flex_shrink_0())
        .child(div().flex_1().min_w_0().truncate().child(text))
}

enum Body {
    Loading,
    Html {
        text: String,
        /// `text` framed for a light theme or a dark one.
        framed: Option<(bool, Arc<str>)>,
    },
    Markdown(Entity<TranscriptView>),
    Notice(&'static str),
}

const MISSING: &str = "This artifact is not saved here.";
const OTHER: &str = "This kind of artifact only opens on claude.ai.";
const LIVE: &str = "live-version";
const NEEDS_CLAUDE: &str = "Parts of this artifact only work on claude.ai.";

/// The page has another title than its tab.
pub(crate) struct Titled(pub String);

pub(crate) struct ArtifactView {
    url: String,
    /// The file it was published from.
    path: String,
    title: String,
    library: Entity<Library>,
    /// The version picked, else the newest one.
    version: Option<u32>,
    source: Source,
    body: Body,
    page: IsolatedPage,
    /// claude.ai's page, where there is no copy or the user prefers it.
    live: Option<live::Live>,
    prefers_live: bool,
    menu: Option<OpenMenu>,
    versions_at: AnchorSlot,
    share_at: AnchorSlot,
    note: Note,
    focus: FocusHandle,
    load: Task<()>,
    /// Follows a click in the page, which GPUI does not see.
    _watch: Task<()>,
    _library: Subscription,
    _claude: Subscription,
    window: Option<gpui::AnyWindowHandle>,
    keyboard_out: Option<Subscription>,
}
impl EventEmitter<Titled> for ArtifactView {}
impl HasMenu for ArtifactView {
    fn menu(&mut self) -> &mut Option<OpenMenu> {
        &mut self.menu
    }
}
impl Focusable for ArtifactView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ArtifactView {
    pub(crate) fn new(url: String, path: String, title: String, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.page.release(cx)).detach();
        let library = library(cx);
        let claude = live::claude(cx);
        let mut this = Self {
            url,
            path,
            title,
            version: None,
            source: Source::Files(Vec::new()),
            body: Body::Loading,
            page: IsolatedPage::default(),
            live: None,
            prefers_live: false,
            menu: None,
            versions_at: AnchorSlot::default(),
            share_at: AnchorSlot::default(),
            note: Note::default(),
            focus: cx.focus_handle(),
            load: Task::ready(()),
            _watch: Task::ready(()),
            _library: cx.observe(&library, |this, _, cx| {
                // Published again, perhaps from another file.
                if this.find_source(cx) {
                    this.reload(cx);
                }
                cx.notify();
            }),
            _claude: cx.observe(&claude, |this, _, cx| this.follow_session(cx)),
            library,
            window: None,
            keyboard_out: None,
        };
        this.find_source(cx);
        this.reload(cx);
        this
    }

    /// Whether the content is somewhere else now.
    fn find_source(&mut self, cx: &mut Context<Self>) -> bool {
        let library = self.library.clone();
        if let Some(artifact) = library.read(cx).find(&self.url) {
            self.path = artifact.path.clone();
            // Without a file the title is the one the library has.
            if self.path.is_empty() && self.title != artifact.title {
                self.title = artifact.title.clone();
                cx.emit(Titled(self.title.clone()));
            }
        }
        let source = library
            .read(cx)
            .source(&self.url, self.version, &self.path, cx);
        let moved = source != self.source;
        self.source = source;
        moved
    }

    pub(crate) fn shows_page(&self) -> bool {
        matches!(self.body, Body::Html { .. }) || self.live.as_ref().is_some_and(live::Live::drawn)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let read = self.library.read(cx).read(self.source.clone(), cx);
        self.load = cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| this.loaded(read, cx));
        });
    }

    fn loaded(&mut self, read: Read, cx: &mut Context<Self>) {
        let page = match &read {
            Read::Html(text) => Some(text.as_str()),
            _ => None,
        };
        // A page that did not change keeps its place.
        if let (Body::Html { text, .. }, Some(page)) = (&self.body, page)
            && text == page
        {
            return;
        }
        if !matches!(read, Read::Missing) && is_address(&self.url) && !self.path.is_empty() {
            let title = title(&self.path, page);
            if title != self.title {
                self.title = title.clone();
                cx.emit(Titled(title));
            }
        }
        self.body = match read {
            Read::Html(_) if !cfg!(target_os = "macos") => Body::Notice(OTHER),
            Read::Html(text) => {
                self.watch_page(cx);
                Body::Html { text, framed: None }
            }
            Read::Markdown(text) => {
                let base = (Path::new(&self.path).parent()).map(|p| p.to_string_lossy().into());
                Body::Markdown(cx.new(|cx| {
                    let mut view = TranscriptView::document(text, cx);
                    view.file_link_base = base;
                    view
                }))
            }
            Read::Missing => Body::Notice(MISSING),
            Read::Other(_) => Body::Notice(OTHER),
        };
        self.look_for_session(cx);
        cx.notify();
    }

    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.note = Note::new(text, |this: &mut Self| &mut this.note, cx);
        cx.notify();
    }

    fn show_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            return cx.notify();
        }
        let Some(artifact) = self.library.read(cx).find(&self.url) else {
            return;
        };
        let newest = artifact.versions[0].number;
        let shown = self.version.unwrap_or(newest);
        let items = (artifact.versions.iter())
            .map(|version| {
                let number = version.number;
                let gone = version.file.is_none() && number != newest;
                MenuAction::new(number.to_string(), format!("Version {number}"))
                    .checked(number == shown)
                    .disabled(gone)
                    .value(if gone {
                        "Not saved".to_owned()
                    } else {
                        crate::notes::relative_time(version.at as i64)
                    })
            })
            .collect();
        let picked = move |this: &mut Self, id: &str, _: &mut Window, cx: &mut Context<Self>| {
            this.version = id.parse().ok().filter(|number| *number != newest);
            if this.find_source(cx) {
                this.reload(cx);
            }
        };
        let anchor = Anchor::Slot(self.versions_at.clone());
        self.menu = Some(OpenMenu::new("Versions", items, anchor, picked, window, cx));
        cx.notify();
    }

    fn share(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == LIVE {
            return self.toggle_live(cx);
        }
        let private = (self.library.read(cx).find(&self.url)).is_some_and(|a| a.private);
        let shared = share::Shared {
            url: self.url.clone(),
            title: self.title.clone(),
            private,
            source: self.source.clone(),
        };
        let at = self.share_at.get().unwrap_or_default();
        share::run(id, shared, at, Self::say, window, cx);
    }

    fn show_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            return cx.notify();
        }
        let mut items = share::items(&self.url, !matches!(self.body, Body::Notice(MISSING)));
        let connected = live::claude(cx).read(cx).connected() == Some(true);
        if connected && is_address(&self.url) && !matches!(self.body, Body::Notice(_)) {
            items.push(
                MenuAction::new(LIVE, "Live Version")
                    .icon("globe")
                    .checked(self.prefers_live),
            );
        }
        let anchor = Anchor::Slot(self.share_at.clone());
        self.menu = Some(OpenMenu::new(
            "Share",
            items,
            anchor,
            Self::share,
            window,
            cx,
        ));
        cx.notify();
    }

    fn watch_page(&mut self, cx: &mut Context<Self>) {
        self._watch = cx.spawn(async move |this, cx| {
            let mut had = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Ok((has, focus, window)) = this.read_with(cx, |this, _| {
                    (this.page.has_keyboard(), this.focus.clone(), this.window)
                }) else {
                    return;
                };
                if has
                    && !had
                    && let Some(window) = window
                {
                    let _ = window.update(cx, |_, window, cx| window.focus(&focus, cx));
                }
                had = has;
            }
        });
    }

    /// When the text of a document is from, for one that is not a file.
    fn as_of(&self, cx: &gpui::App) -> Option<SharedString> {
        let artifact = self.library.read(cx).find(&self.url)?;
        let newest = &artifact.versions[0];
        if !artifact.path.is_empty() || newest.file.is_none() {
            return None;
        }
        let at = chrono::DateTime::from_timestamp_millis(newest.at as i64)?;
        let at = at.with_timezone(&chrono::Local).format("%b %-d, %Y");
        Some(format!("As it was on {at}. It may have changed on claude.ai since.").into())
    }

    fn open_on_claude(&self) -> gpui::Stateful<gpui::Div> {
        let url = self.url.clone();
        notice_button("artifact-notice-open", "Open on claude.ai")
            .on_click(move |_, _, cx| cx.open_url(&url))
    }

    /// What is instead of the artifact, with the ways to it.
    fn notice(
        &self,
        text: &'static str,
        first: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = notice_button("artifact-notice-copy", "Copy Link")
            .on_click(cx.listener(|this, _, window, cx| this.share("share-copy-link", window, cx)));
        div()
            .debug_selector(|| "artifact-notice".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .text_size(px(13.))
            .text_color(content(0.6))
            .child(text)
            .when(is_address(&self.url), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap_2()
                        .children(first)
                        .child(self.open_on_claude())
                        .child(copy),
                )
            })
            .into_any_element()
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let files = match &self.source {
            Source::Files(files) if !matches!(self.body, Body::Notice(MISSING)) => files.clone(),
            _ => Vec::new(),
        };
        let versions = (self.library.read(cx).find(&self.url))
            .filter(|artifact| artifact.versions.len() > 1)
            .map(|artifact| self.version.unwrap_or(artifact.versions[0].number));
        let open = |slot: &AnchorSlot| {
            (self.menu.as_ref()).is_some_and(
                |menu| matches!(&menu.anchor, Anchor::Slot(at) if at.get() == slot.get()),
            )
        };
        div()
            .debug_selector(|| "artifact-header".into())
            .h(px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(stroke())
            .child(
                icon_button("artifact-library", "All Artifacts", "arrow-left")
                    .debug_selector(|| "artifact-library".into())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenArtifacts), cx)),
            )
            .child(
                div()
                    .debug_selector(|| "artifact-title".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px_1()
                    .text_size(px(13.))
                    .text_color(content(0.7))
                    .child(self.title.clone()),
            )
            .children(versions.map(|number| {
                menu_button("artifact-versions", format!("Version {number}"))
                    .child(self.versions_at.probe())
                    .on_click(cx.listener(|this, _, window, cx| this.show_versions(window, cx)))
            }))
            .child(
                icon_button("artifact-reload", "Reload", "refresh")
                    .debug_selector(|| "artifact-reload".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(live) = &this.live {
                            return live.page.update(cx, |page, _| page.reload_page());
                        }
                        this.body = Body::Loading;
                        this.reload(cx);
                        cx.notify();
                    })),
            )
            .when(!files.is_empty(), |d| {
                d.child(
                    icon_button("artifact-source", "View Source", "code")
                        .debug_selector(|| "artifact-source".into())
                        .on_click(move |_, window, cx| open_source(&files, window, cx)),
                )
            })
            .child(
                icon_button_menu("artifact-share", "Share", "share", open(&self.share_at))
                    .debug_selector(|| "artifact-share".into())
                    .relative()
                    .child(self.share_at.probe())
                    .on_click(cx.listener(|this, _, window, cx| this.show_share(window, cx))),
            )
            .children(self.menu.as_ref().map(|menu| menu.popover(cx)))
            .into_any_element()
    }
}

/// The file the agent wrote while it is there, else SOCode's copy.
fn open_source(files: &[PathBuf], window: &mut Window, cx: &mut gpui::App) {
    if let Some(file) = files.iter().rfind(|file| file.is_file()) {
        let path = file.to_string_lossy().into_owned();
        window.dispatch_action(Box::new(OpenPath(path)), cx);
    }
}

fn notice_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(label)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(content(0.08))
        .hover(|s| s.bg(content(0.12)))
        .text_color(content(0.9))
        .child(label)
}

/// A button that names what its menu chose.
fn menu_button(id: &'static str, label: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .relative()
        .flex_shrink_0()
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(content(0.08)))
        .text_size(px(12.))
        .text_color(content(0.7))
        .child(label)
        .child(icon("chevron-down", 12.))
}

impl Render for ArtifactView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = window.window_handle();
        if self.window.replace(handle) != Some(handle) {
            self.keyboard_out = Some(cx.on_focus_out(&self.focus, window, |this, _, window, _| {
                // A window going to the back keeps its page's keyboard.
                if window.is_window_active() {
                    this.page.release_keyboard();
                }
            }));
        }
        let light = is_light();
        let live = self.page_body(window, cx);
        let as_of = (live.is_none()).then(|| self.as_of(cx)).flatten();
        let mut notice = None;
        let body = match &mut self.body {
            _ if live.is_some() => live.unwrap_or_else(|| div().into_any_element()),
            Body::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(spinner("artifact-loading", "loader", 16.))
                .into_any_element(),
            Body::Html { text, framed } => {
                if text.contains("window.claude") {
                    notice = Some(NEEDS_CLAUDE);
                }
                if framed.as_ref().is_none_or(|(was, _)| *was != light) {
                    *framed = Some((light, self::framed(text, light).into()));
                }
                let (_, page) = framed.as_ref().unwrap();
                self.page.element(page.clone(), light)
            }
            Body::Markdown(view) => view.clone().into_any_element(),
            Body::Notice(text) => {
                let text = *text;
                self.notice(text, None, cx)
            }
        };
        div()
            .id("artifact")
            .debug_selector(|| "artifact".into())
            .track_focus(&self.focus)
            .role(Role::Region)
            .aria_label(self.title.clone())
            .on_action(cx.listener(|this, _: &input::Copy, _, _| {
                this.page.edit(socode_cef::EditCommand::Copy)
            }))
            .on_action(cx.listener(|this, _: &input::SelectAll, _, _| {
                this.page.edit(socode_cef::EditCommand::SelectAll)
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(cx))
            .children(self.note.bar())
            .children(self.sign_in_bar(cx))
            .children((as_of).map(|text| bar("artifact-as-of", "clock", text)))
            .children(notice.map(|notice| {
                bar("artifact-needs-claude", "alert-circle", notice.into())
                    .child(self.open_on_claude())
            }))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
#[path = "artifact_tests.rs"]
mod tests;
