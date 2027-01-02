//! The Plugins screen (docs/native/plugins/marketplace.md §9): Discover, a
//! plugin's page, Installed and Updates, with the sheets that ask before a
//! plugin gets access. `state` holds what the catalog says and does the
//! work; this view draws it.

mod account;
mod discover;
pub(crate) mod installed;
pub(crate) mod links;
mod monitor;
mod page;
pub(crate) mod parts;
mod ratings;
mod settings;
mod sheet;
mod shelves;
pub(crate) mod state;
mod style;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, Render,
    Role, ScrollHandle, SharedString, Subscription, Task, Window, canvas, div, prelude::*, px,
};
use socode_core::plugin_scope;
use socode_core::plugins::socode_plugins::catalog::{Compatibility, Host, Risk, select, types};

use crate::inbox::document::InboxDocument;
use crate::input::{self, Input};
use crate::popover::{Anchor, AnchorSlot, Menu, MenuAction, MenuEvent, MenuItem, menu_popover};
use crate::theme::content;
pub(crate) use sheet::offer;
use state::Store;
use style::{Ink, Look, button, glyph};

/// Starts the store and gives the screen its find shortcut.
pub(crate) fn init(cx: &mut App) {
    let find = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    cx.bind_keys([gpui::KeyBinding::new(
        find,
        crate::file_editor::Find,
        Some("Plugins"),
    )]);
    state::init(cx);
}

/// Content stops growing here; the page keeps its margins.
const MAX_WIDTH: f32 = 1120.;
/// Below this the screen is one column.
const NARROW: f32 = 860.;
/// Cards drawn before "Show more".
const PAGE_SIZE: usize = 60;
const TOAST: Duration = Duration::from_millis(3200);
const TOAST_WITH_UNDO: Duration = Duration::from_secs(7);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Discover,
    Installed,
    Updates,
    /// What installed plugins use, behind Installed.
    Monitor,
    Plugin(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Overview,
    Adds,
    Access,
    Changelog,
    Ratings,
}

/// A dialog over the window. An update that asks for more access is not one
/// of these: it waits in [`Store::review`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Sheet {
    /// Install `version`, or the newest that runs here.
    Install {
        key: String,
        version: Option<String>,
    },
    /// Turn on a plugin that is here but was never approved as it is.
    TurnOn(String),
    /// What an installed plugin may do.
    Access(String),
    Versions(String),
    Logs(String),
    Uninstall(String),
    /// Stars and a review, after signing in.
    Rate(String),
    /// One review of a plugin, by its number.
    Report(String, i64),
    DeleteAccount,
}

/// What an open menu picks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MenuFor {
    Sort,
    More(String),
    /// "Update automatically" of one plugin.
    Policy(String),
    /// An `enum` setting: the plugin's key and the setting's.
    Setting(String, String),
}

struct OpenMenu {
    what: MenuFor,
    menu: Entity<Menu>,
    slot: AnchorSlot,
    _events: Subscription,
}

struct Toast {
    text: SharedString,
    /// The theme to go back to.
    undo: Option<String>,
    _hide: Task<()>,
}

/// A plugin page's texts, laid out once per catalog version.
struct Documents {
    key: String,
    serial: u64,
    readme: Entity<InboxDocument>,
    changelog: Entity<InboxDocument>,
}

pub(crate) struct PluginsView {
    focus: FocusHandle,
    sheet_focus: FocusHandle,
    scroll: ScrollHandle,
    width: Rc<Cell<f32>>,
    pub(super) place: Place,
    /// Where a plugin's page goes back to.
    from: Place,
    tab: Tab,
    query: Entity<Input>,
    category: Option<String>,
    /// Only this author's plugins (their login).
    author: Option<String>,
    sort: discover::Sort,
    shown: usize,
    /// The themes collection shows all of them.
    all_themes: bool,
    documents: Option<Documents>,
    menu: Option<OpenMenu>,
    slots: HashMap<String, AnchorSlot>,
    pub(super) sheet: Option<Sheet>,
    /// The installed plugin whose settings are open.
    expanded: Option<String>,
    fields: HashMap<String, Entity<Input>>,
    /// The rating being written.
    draft: Option<ratings::Draft>,
    /// Measures while the plugin monitor is open.
    monitor: Option<monitor::Monitor>,
    toast: Option<Toast>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for PluginsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PluginsView {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            let mut input = Input::field("Search plugins", "Search plugins", content(0.5), cx);
            input.set_font_size(15.);
            input
        });
        let mut subscriptions = vec![cx.subscribe(&query, |this, _, _: &input::Changed, cx| {
            this.shown = PAGE_SIZE;
            cx.notify();
        })];
        if cx.has_global::<Store>() {
            subscriptions.push(cx.observe_global::<Store>(|this, cx| {
                if cx.global::<Store>().done.is_some()
                    && let Some(done) = cx.global_mut::<Store>().done.take()
                {
                    this.toast(done.text, None, cx);
                    this.written(cx);
                }
                cx.notify();
            }));
        }
        if cx.has_global::<crate::plugins::Plugins>() {
            subscriptions.push(cx.observe_global::<crate::plugins::Plugins>(|_, cx| cx.notify()));
        }
        Self {
            focus: cx.focus_handle(),
            sheet_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            width: Rc::new(Cell::new(MAX_WIDTH)),
            place: Place::Discover,
            from: Place::Discover,
            tab: Tab::Overview,
            query,
            category: None,
            author: None,
            sort: discover::Sort::Installs,
            shown: PAGE_SIZE,
            all_themes: false,
            documents: None,
            menu: None,
            slots: HashMap::new(),
            sheet: None,
            expanded: None,
            fields: HashMap::new(),
            draft: None,
            monitor: None,
            toast: None,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn go(&mut self, place: Place, cx: &mut Context<Self>) {
        if let Place::Plugin(_) = place {
            if !matches!(self.place, Place::Plugin(_)) {
                self.from = self.place.clone();
            }
            self.tab = Tab::Overview;
        }
        if place != Place::Monitor {
            self.monitor = None;
        }
        self.place = place;
        self.menu = None;
        self.sheet = None;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    pub(crate) fn show_discover(&mut self, cx: &mut Context<Self>) {
        self.go(Place::Discover, cx);
    }

    pub(crate) fn show_updates(&mut self, cx: &mut Context<Self>) {
        self.go(Place::Updates, cx);
    }

    pub(crate) fn show_installed(&mut self, cx: &mut Context<Self>) {
        self.go(Place::Installed, cx);
    }

    /// A `socode://plugins/…` link: the plugin's page, its ratings, or its
    /// versions when the link names another one than the newest.
    pub(crate) fn follow(&mut self, link: links::Link, cx: &mut Context<Self>) {
        self.from = Place::Discover;
        self.place = Place::Discover;
        self.go(Place::Plugin(link.key.clone()), cx);
        let newest =
            (cx.try_global::<Store>()).and_then(|s| Some(s.summary(&link.key)?.version.clone()));
        if link.version.is_some() && newest.is_some() && link.version != newest {
            self.sheet = Some(Sheet::Versions(link.key));
        } else if link.rate {
            self.tab = Tab::Ratings;
        }
    }

    /// Opens an installed plugin's settings.
    pub(crate) fn show_settings(&mut self, key: &str, cx: &mut Context<Self>) {
        self.go(Place::Installed, cx);
        self.expanded = Some(key.to_owned());
    }

    fn open_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.sheet = Some(sheet);
        window.focus(&self.sheet_focus, cx);
        cx.notify();
    }

    fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sheet = None;
        self.draft = None;
        account::leave(cx);
        if cx.has_global::<Store>() && cx.global::<Store>().review.is_some() {
            cx.global_mut::<Store>().review = None;
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn toast(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let time = if undo.is_some() {
            TOAST_WITH_UNDO
        } else {
            TOAST
        };
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        });
        self.toast = Some(Toast {
            text: text.into(),
            undo,
            _hide: hide,
        });
        cx.notify();
    }

    /// The button "Install", "Update" or "Review update".
    fn install(
        &mut self,
        key: String,
        version: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let known = state::installed(&key, cx).is_some();
        let harmless = (cx.try_global::<Store>())
            .and_then(|s| s.summary(&key))
            .is_some_and(|s| s.risk == Risk::ColorsOnly);
        if known || harmless {
            // What an update asks for is checked on the package itself; it
            // comes back as a review when there is anything new.
            state::install(key, version, None, false, cx);
        } else {
            self.open_sheet(Sheet::Install { key, version }, window, cx);
        }
    }

    /// Applies the theme `id` (`plugin:<key>/<theme>`), with a way back.
    fn use_theme(&mut self, id: String, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let before = current_theme(cx);
        self.toast(format!("{title} is your theme now"), Some(before), cx);
        set_theme(id, window, cx);
    }

    fn slot(&mut self, id: &str) -> AnchorSlot {
        self.slots.entry(id.to_owned()).or_default().clone()
    }

    /// Opens `items` under the trigger that drew `slot`, or closes them.
    fn toggle_menu(
        &mut self,
        what: MenuFor,
        slot: AnchorSlot,
        label: &'static str,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu.as_ref().is_some_and(|m| m.what == what) {
            self.menu = None;
            return cx.notify();
        }
        let menu = cx.new(|cx| Menu::new(label, items, window, cx));
        let events = cx.subscribe_in(&menu, window, |this, _, event: &MenuEvent, window, cx| {
            let Some(open) = this.menu.take() else {
                return;
            };
            if let MenuEvent::Picked(id, _) = event {
                this.picked(open.what, id, window, cx);
            }
            cx.notify();
        });
        self.menu = Some(OpenMenu {
            what,
            menu,
            slot,
            _events: events,
        });
        cx.notify();
    }

    fn picked(&mut self, what: MenuFor, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            MenuFor::Sort => self.sort = discover::Sort::from_id(id),
            MenuFor::Policy(key) => {
                let auto = match id {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                };
                state::set_own_auto_update(key, auto, cx);
            }
            MenuFor::Setting(key, setting) => {
                crate::plugins::set_setting(key, setting, Some(serde_json::json!(id)), cx)
            }
            MenuFor::More(key) => self.more_action(key, id, window, cx),
        }
    }

    /// The `⋯` menu of a plugin, on its page and in the list.
    fn more_items(&self, key: &str, cx: &App) -> Vec<MenuItem> {
        let installed = state::installed(key, cx);
        let store = cx.try_global::<Store>();
        let entry = store.and_then(|s| s.entries.get(key));
        let listed = store.is_some_and(|s| s.summary(key).is_some());
        let mut items: Vec<MenuItem> = Vec::new();
        if let Some(plugin) = installed {
            if plugin.manifest().is_some() {
                items.push(MenuAction::new("access", "View access").icon("eye").into());
            }
            if plugin.manifest().is_some_and(crate::plugins::runs_worker) {
                items.push(
                    MenuAction::new("logs", "View logs")
                        .icon("file-script")
                        .into(),
                );
                items.push(
                    MenuAction::new("restart", "Restart")
                        .icon("refresh-cw")
                        .disabled(!plugin.active())
                        .into(),
                );
            }
            if let Some((project, name)) = installed::switchable(plugin) {
                let off = installed::off_in_project(key).is_some();
                let own = plugin_scope::projects_without(key).contains(&project);
                let label = format!("Turn {} in {name}", if off { "on" } else { "off" });
                items.push(
                    MenuAction::new("project", label)
                        .icon("folder")
                        // Off only because one it needs is.
                        .disabled(off && !own)
                        .into(),
                );
            }
            if !items.is_empty() && listed {
                items.push(MenuItem::Separator);
            }
        }
        if listed {
            if installed.is_none_or(|p| p.dev_folder().is_none()) {
                items.push(
                    MenuAction::new("versions", "Install another version…")
                        .icon("layers-01")
                        .into(),
                );
            }
            items.push(MenuAction::new("link", "Copy link").icon("copy-01").into());
            if entry.is_some_and(|e| state::source_url(e).is_some()) {
                items.push(
                    MenuAction::new("source", "Show source")
                        .icon("external-link")
                        .into(),
                );
            }
        }
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        if listed {
            items.push(
                MenuAction::new("report", "Report a problem…")
                    .icon("alert-circle")
                    .into(),
            );
        }
        if let Some(plugin) = installed {
            items.push(if plugin.dev_folder().is_some() {
                MenuAction::new("forget", "Remove development folder")
                    .icon("trash")
                    .into()
            } else {
                MenuAction::new("uninstall", "Uninstall…")
                    .icon("trash")
                    .danger()
                    .into()
            });
        }
        items
    }

    fn more_action(&mut self, key: String, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "access" => self.open_sheet(Sheet::Access(key), window, cx),
            "logs" => self.open_sheet(Sheet::Logs(key), window, cx),
            "versions" => self.open_sheet(Sheet::Versions(key), window, cx),
            "uninstall" => self.open_sheet(Sheet::Uninstall(key), window, cx),
            "project" => {
                if let Some((project, _)) = crate::plugins::project_here() {
                    let off = installed::off_in_project(&key).is_some();
                    crate::plugins::set_off_in(key, project, !off, cx);
                }
            }
            "restart" => {
                let name = crate::plugin_workers::plugin_name(&key, cx);
                let this = cx.weak_entity();
                crate::plugin_workers::restart(key, cx, move |result, cx| {
                    let text = match result {
                        Ok(_) => format!("{name} restarted"),
                        Err(error) => format!("{name} did not start: {error}"),
                    };
                    let _ = this.update(cx, |this, cx| this.toast(text, None, cx));
                });
            }
            "link" => {
                cx.write_to_clipboard(ClipboardItem::new_string(links::web_url(&key)));
                self.toast("Link copied", None, cx);
            }
            "source" => {
                let url = (cx.try_global::<Store>())
                    .and_then(|s| s.entries.get(&key))
                    .and_then(|e| state::source_url(e));
                if let Some(url) = url {
                    cx.open_url(&url);
                }
            }
            "report" => self.report(&key, cx),
            "forget" => {
                let folder = state::installed(&key, cx)
                    .and_then(|p| p.dev_folder())
                    .map(|f| f.to_owned());
                if let Some(folder) = folder {
                    crate::plugins::remove_dev_folder(folder, cx);
                }
            }
            _ => {}
        }
    }

    fn report(&mut self, key: &str, cx: &mut Context<Self>) {
        report(key, cx);
    }

    /// Content width inside the margins, and whether it is one column.
    fn measure(&self, max: f32) -> (f32, bool) {
        let width = self.width.get();
        let narrow = width < NARROW;
        let margin = if narrow { 20. } else { 36. };
        ((width.min(max) - 2. * margin).max(200.), narrow)
    }

    /// The bar over every page: Discover, Installed and Updates in the middle,
    /// and on a plugin's page the way back at its start.
    fn bar(&self, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let back =
            matches!(self.place, Place::Plugin(_) | Place::Monitor).then(|| self.back(ink, cx));
        div()
            .w_full()
            .h(px(52.))
            .px(px(16.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(ink.line)
            .child(div().flex_1().min_w_0().flex().children(back))
            .child(self.sections(ink, cx))
            .child(div().flex_1().min_w_0())
            .into_any_element()
    }

    fn sections(&self, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let updates = cx.try_global::<Store>().map_or(0, |s| s.updates.len());
        let here = match &self.place {
            Place::Plugin(_) => &self.from,
            place => place,
        };
        let here = match here {
            Place::Monitor => Place::Installed,
            place => place.clone(),
        };
        let ink = *ink;
        div()
            .id("plugins-sections")
            .role(Role::TabList)
            .aria_label("Plugins")
            .flex()
            .flex_shrink_0()
            .p(px(3.))
            .rounded(px(10.))
            .border_1()
            .border_color(ink.edge)
            .bg(ink.card)
            .children(
                [
                    ("discover", "Discover", Place::Discover),
                    ("installed", "Installed", Place::Installed),
                    ("updates", "Updates", Place::Updates),
                ]
                .map(|(id, label, place)| {
                    let on = here == place;
                    let count = if id == "updates" { updates } else { 0 };
                    div()
                        .id(id)
                        .debug_selector(move || format!("plugins-section-{id}"))
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(on)
                        .h(px(28.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .text_color(if on { ink.text } else { ink.muted })
                        .when(on, |d| d.bg(ink.raised))
                        .when(!on, |d| d.hover(move |s| s.text_color(ink.text)))
                        .child(label)
                        .when(count > 0, |d| d.child(badge(count, &ink)))
                        .on_click(cx.listener(move |this, _, _, cx| this.go(place.clone(), cx)))
                }),
            )
            .into_any_element()
    }

    /// Why the list may be old.
    fn connection_note(&self, ink: &Ink, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = cx.try_global::<Store>()?;
        store.offline.as_ref()?;
        let since = store.checked_at.map_or_else(
            || "Installing needs a connection.".to_owned(),
            |at| {
                format!(
                    "This is the list from {}. Installing needs a connection.",
                    parts::ago(at)
                )
            },
        );
        let checking = store.checking;
        Some(
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(20.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(9.))
                .bg(ink.raised)
                .border_b_1()
                .border_color(ink.line)
                .text_color(ink.muted)
                .child(glyph("globe", 15., ink.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(format!("SOCode could not reach the plugin store. {since}")),
                )
                .child(
                    button(
                        "plugins-retry",
                        "Try again",
                        Look::Plain,
                        false,
                        !checking,
                        ink,
                    )
                    .on_click(|_, _, cx| state::refresh(true, cx)),
                )
                .into_any_element(),
        )
    }

    fn toast_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        let undo = toast.undo.clone();
        Some(
            div()
                .absolute()
                .bottom(px(24.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("plugins-toast")
                        .role(Role::Status)
                        .aria_label(toast.text.clone())
                        .debug_selector(|| "plugins-toast".into())
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(11.))
                        .border_1()
                        .border_color(gpui::rgba(0xffffff29))
                        .bg(gpui::rgb(0x1d2635))
                        .text_color(gpui::rgb(0xeceff5))
                        .shadow_lg()
                        .child(toast.text.clone())
                        .when_some(undo, |d, theme| {
                            d.child(
                                div()
                                    .id("plugins-undo")
                                    .role(Role::Button)
                                    .aria_label("Undo")
                                    .cursor_pointer()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::rgb(0x7dbcf8))
                                    .child("Undo")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toast = None;
                                        set_theme(theme.clone(), window, cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

/// Opens the form that tells the reviewers about a plugin.
pub(crate) fn report(key: &str, cx: &mut App) {
    let summary = (cx.try_global::<Store>()).and_then(|s| s.summary(key));
    let version = state::installed(key, cx)
        .and_then(|p| p.manifest())
        .map(|m| m.version.clone())
        .or_else(|| summary.map(|s| s.version.clone()))
        .unwrap_or_default();
    let listed = summary.is_some();
    cx.open_url(&state::report_url(key, &version, listed));
}

/// A count in the accent colour.
fn badge(count: usize, ink: &Ink) -> impl IntoElement {
    div()
        .min_w(px(17.))
        .h(px(17.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(ink.accent)
        .text_size(px(11.))
        .line_height(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if ink.light {
            gpui::white()
        } else {
            gpui::rgb(0x06131f).into()
        })
        .child(count.to_string())
}

fn current_theme(cx: &App) -> String {
    cx.try_global::<crate::settings::Preferences>()
        .map(|p| p.workspace_theme.clone())
        .unwrap_or_default()
}

fn set_theme(id: String, window: &mut Window, cx: &mut Context<PluginsView>) {
    // The shell may be drawing this view: change it once that is over.
    window.defer(cx, move |window, cx| {
        crate::shell::browser_links::change_preferences(window, cx, move |p| {
            p.apply_workspace_theme(id)
        });
    });
}

/// The release "Install" takes, or `version`; with why there is none.
pub(super) fn offered<'a>(
    entry: &'a types::PluginEntry,
    version: Option<&str>,
    store: &'a Store,
) -> Compatibility<'a> {
    let host = Host::current();
    if let Some(release) = version.and_then(|v| entry.release(v)) {
        if let Some(reason) = store.stopped_release(&entry.key, &release.content_hash) {
            return Compatibility::Killed { reason };
        }
        if host.can_run(release) {
            return Compatibility::Ok(release);
        }
    }
    select(entry, &host, &store.kills)
}

impl Render for PluginsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = Ink::now();
        let body = match self.place.clone() {
            Place::Discover => self.discover(&ink, window, cx),
            Place::Installed => self.installed(&ink, window, cx),
            Place::Updates => self.updates(&ink, window, cx),
            Place::Monitor => self.monitor_page(&ink, cx),
            Place::Plugin(key) => self.plugin_page(&key, &ink, window, cx),
        };
        let measured = self.width.clone();
        let this = cx.weak_entity();
        let menu = self.menu.as_ref().map(|open| {
            menu_popover(&open.menu, Anchor::Slot(open.slot.clone()), cx)
                .align(crate::popover::Align::End)
        });
        div()
            .id("plugins")
            .debug_selector(|| "plugins".into())
            .key_context("Plugins")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &crate::file_editor::Find, window, cx| {
                    if this.place != Place::Discover {
                        this.go(Place::Discover, cx);
                    }
                    window.focus(&this.query.focus_handle(cx), cx);
                }),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(ink.page)
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(ink.text)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let width = f32::from(bounds.size.width);
                        if (measured.replace(width) - width).abs() > 0.5 {
                            let this = this.clone();
                            cx.defer(move |cx| {
                                let _ = this.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(self.bar(&ink, cx))
            .children(self.connection_note(&ink, cx))
            .child(
                div()
                    .id("plugins-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(body),
            )
            .children(self.toast_card(cx))
            .children(menu)
            .children(self.sheet_layer(&ink, window, cx))
    }
}

#[cfg(test)]
mod tests;
