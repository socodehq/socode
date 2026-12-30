//! An artifact the chat's agent published on claude.ai, drawn from the local
//! file it was made from (docs/native/tab-groups.md).
use crate::{
    browser::webkit::IsolatedPage,
    file_editor::OpenPath,
    input,
    right_panel::{spinner, stroke},
    theme::{content, icon, icon_button, is_light},
    transcript::TranscriptView,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Role,
    Subscription, Task, Window, div, prelude::*, px,
};
use socode_core::tool::{ToolCall, ToolState};
use std::{path::Path, sync::Arc, time::Duration};

pub(crate) const ICON: &str = "sparkles";

/// The script hosts claude.ai lets an artifact load from.
const SCRIPT_HOSTS: &str = "https://cdnjs.cloudflare.com https://cdn.jsdelivr.net \
     https://cdn.tailwindcss.com https://code.jquery.com https://unpkg.com https://cdn.plot.ly";

/// What a finished `Artifact` call published. Its result is the only record
/// of the address.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Published {
    pub url: String,
    /// The file as the call named it.
    pub path: String,
    pub description: Option<String>,
}

pub(crate) fn published(call: &ToolCall) -> Option<Published> {
    if call.name != "Artifact" || call.state != ToolState::Completed {
        return None;
    }
    let input: serde_json::Value = serde_json::from_str(&call.input).ok()?;
    let path = input["file_path"].as_str()?;
    let (_, page) =
        (call.output.strip_prefix("Published ")?).split_once(" at https://claude.ai/")?;
    let page = page.split(|c: char| c.is_whitespace() || c == '(').next()?;
    let url = format!("https://claude.ai/{page}");
    is_address(&url).then(|| Published {
        url,
        path: path.to_owned(),
        description: (input["description"].as_str())
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned),
    })
}

pub(crate) fn is_address(url: &str) -> bool {
    url.starts_with("https://claude.ai/") && url.contains("/artifact/")
}

/// Whether two addresses are of one artifact, whatever follows its id.
pub(crate) fn same_address(a: &str, b: &str) -> bool {
    let id = |url: &str| {
        let end = url.find(['?', '#']).unwrap_or(url.len());
        url[..end].trim_end_matches('/').to_owned()
    };
    id(a) == id(b)
}

/// The page's own title, else the file's name.
pub(crate) fn title(path: &str, page: Option<&str>) -> String {
    page.and_then(html_title).unwrap_or_else(|| {
        Path::new(path)
            .file_stem()
            .map_or_else(|| path.to_owned(), |name| name.to_string_lossy().into())
    })
}

fn html_title(page: &str) -> Option<String> {
    let lower = page.to_ascii_lowercase();
    let start = lower.find("<title")?;
    // A drawing has titles of its own.
    if lower[..start].contains("<svg") {
        return None;
    }
    let start = start + lower[start..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let text = crate::app_update::appcast::decode_entities(&page[start..end]);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

pub(crate) fn is_html(path: &str) -> bool {
    has_extension(path, &["html", "htm"])
}

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    (Path::new(path).extension())
        .is_some_and(|e| extensions.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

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

enum Read {
    Html(String),
    Markdown(String),
    Missing,
    Other,
}

fn read(path: &str) -> Read {
    let html = is_html(path);
    if !Path::new(path).is_file() {
        return Read::Missing;
    }
    if !html && !has_extension(path, &["md", "markdown"]) {
        return Read::Other;
    }
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if html {
                Read::Html(text)
            } else {
                Read::Markdown(text)
            }
        }
        Err(_) => Read::Missing,
    }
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

const MISSING: &str = "The file this artifact was made from is gone.";
const OTHER: &str = "This kind of artifact only opens on claude.ai.";
const NEEDS_CLAUDE: &str = "Parts of this artifact only work on claude.ai.";

/// The page has another title than its tab.
pub(crate) struct Titled(pub String);

pub(crate) struct ArtifactView {
    url: String,
    path: String,
    title: String,
    body: Body,
    page: IsolatedPage,
    focus: FocusHandle,
    load: Task<()>,
    /// Follows a click in the page, which GPUI does not see.
    _watch: Task<()>,
    window: Option<gpui::AnyWindowHandle>,
    keyboard_out: Option<Subscription>,
}
impl EventEmitter<Titled> for ArtifactView {}
impl Focusable for ArtifactView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ArtifactView {
    pub(crate) fn new(url: String, path: String, title: String, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.page.release(cx)).detach();
        let mut this = Self {
            url,
            path,
            title,
            body: Body::Loading,
            page: IsolatedPage::default(),
            focus: cx.focus_handle(),
            load: Task::ready(()),
            _watch: Task::ready(()),
            window: None,
            keyboard_out: None,
        };
        this.reload(cx);
        this
    }

    /// The artifact was published again, perhaps from another file.
    pub(crate) fn show(&mut self, path: String, cx: &mut Context<Self>) {
        self.path = path;
        self.reload(cx);
    }

    pub(crate) fn shows_page(&self) -> bool {
        matches!(self.body, Body::Html { .. })
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let work = cx.background_executor().spawn(async move { read(&path) });
        self.load = cx.spawn(async move |this, cx| {
            let read = work.await;
            let _ = this.update(cx, |this, cx| this.loaded(read, cx));
        });
    }

    fn loaded(&mut self, read: Read, cx: &mut Context<Self>) {
        let page = match &read {
            Read::Html(text) => Some(text.as_str()),
            _ => None,
        };
        if !matches!(read, Read::Missing) {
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
            Read::Other => Body::Notice(OTHER),
        };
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

    fn open_on_claude(&self) -> gpui::Stateful<gpui::Div> {
        let url = self.url.clone();
        div()
            .id("artifact-notice-open")
            .debug_selector(|| "artifact-notice-open".into())
            .role(Role::Button)
            .aria_label("Open on claude.ai")
            .flex_shrink_0()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .bg(content(0.08))
            .hover(|s| s.bg(content(0.12)))
            .text_color(content(0.9))
            .child("Open on claude.ai")
            .on_click(move |_, _, cx| cx.open_url(&url))
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let url = self.url.clone();
        let link = self.url.clone();
        let path = self.path.clone();
        let source = !matches!(self.body, Body::Notice(MISSING));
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
            .child(
                icon_button("artifact-reload", "Reload", "refresh")
                    .debug_selector(|| "artifact-reload".into())
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
            .when(source, |d| {
                d.child(
                    icon_button("artifact-source", "View Source", "code")
                        .debug_selector(|| "artifact-source".into())
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Box::new(OpenPath(path.clone())), cx)
                        }),
                )
            })
            .child(
                icon_button("artifact-copy-link", "Copy Link", "copy")
                    .debug_selector(|| "artifact-copy-link".into())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
                    }),
            )
            .child(
                icon_button("artifact-open", "Open on claude.ai", "external-link")
                    .debug_selector(|| "artifact-open".into())
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .into_any_element()
    }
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
        let mut notice = None;
        let body = match &mut self.body {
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
            Body::Notice(text) => div()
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
                .child(*text)
                .child(self.open_on_claude())
                .into_any_element(),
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
            .children(notice.map(|notice| {
                div()
                    .debug_selector(|| "artifact-needs-claude".into())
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
                    .child(icon("alert-circle", 14.).flex_shrink_0())
                    .child(div().flex_1().min_w_0().truncate().child(notice))
                    .child(self.open_on_claude())
            }))
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
#[path = "artifact_tests.rs"]
mod tests;
