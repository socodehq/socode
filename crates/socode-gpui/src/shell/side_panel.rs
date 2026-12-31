//! One place at a pane's right edge for two things, one at a time: the chat's
//! activity panel, or its side panel with the files, pages and devices opened
//! there, the project's tools, and with nothing open a list of what it can
//! open.
use super::empty_workspace::bound_shortcut;
use super::session_changes::line_counts;
use super::*;
use crate::{
    right_panel::{RightTab, format_integer},
    theme::{icon_button_menu, tip},
};
use gpui::KeyDownEvent;

const LIST_WIDTH: f32 = 280.;
const LIST_INSET: f32 = 16.;
const ROW_HEIGHT: f32 = 36.;
const ROW_FONT: f32 = 13.;
const KEYS_FONT: f32 = 12.;
/// The narrowest a row's detail gets before the shortcut goes.
const DETAIL_MIN: f32 = 40.;
/// The room between a row's name or detail and its shortcut.
const KEYS_GAP: f32 = 32.;

enum Detail {
    None,
    Lines(i64, i64),
    Text(String),
}

/// Something the side panel can open.
struct SideRow {
    key: &'static str,
    label: &'static str,
    icon: &'static str,
    detail: Detail,
    keys: Option<String>,
}

impl SideRow {
    fn detail_text(&self) -> Option<String> {
        match &self.detail {
            Detail::None => None,
            Detail::Lines(added, deleted) => Some(format!(
                "+{} -{}",
                format_integer(*added),
                format_integer(*deleted)
            )),
            Detail::Text(text) => Some(text.clone()),
        }
    }

    /// Whether a list `width` wide has room for the shortcut beside the name
    /// and what is left of the detail.
    fn keys_fit(&self, width: f32, window: &Window) -> bool {
        let detail = match self.detail {
            Detail::None => 0.,
            _ => DETAIL_MIN,
        };
        width >= self.name_width(window) + detail + self.keys_width(window)
    }

    /// The width that shows the whole row.
    fn full_width(&self, window: &Window) -> f32 {
        let detail = (self.detail_text()).map_or(0., |text| text_width(&text, ROW_FONT, window));
        let keys = self.keys_width(window);
        let gap = if keys > 0. { KEYS_GAP } else { 0. };
        (self.name_width(window) + detail + gap + keys).ceil()
    }

    /// The name with the padding, the icon and the gaps around it.
    fn name_width(&self, window: &Window) -> f32 {
        16. + 16. + 10. + 8. + text_width(self.label, ROW_FONT, window)
    }

    fn keys_width(&self, window: &Window) -> f32 {
        (self.keys.as_ref()).map_or(0., |keys| text_width(keys, KEYS_FONT, window) + 8.)
    }
}

fn text_width(text: &str, size: f32, window: &Window) -> f32 {
    let run = gpui::TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: content(1.),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text.to_owned());
    let system = window.text_system();
    (system.shape_line(text, px(size), &[run], None).width()).as_f32()
}

// ---- What is in the place ----

impl Shell {
    /// Whether panes hold the panels: with the setting on, wherever a pane is
    /// on screen and a Mono is not in front.
    pub(super) fn side_on(&self) -> bool {
        self.session_panel_on()
            && !self.settings_fill_window()
            && !self.project_asleep(&self.workspace.project)
            && self.workspace.active_tab().is_some()
            && (self.workspace.active).is_none_or(|id| !self.workspace.mono_panes.contains_key(&id))
    }

    pub(super) fn is_chat(&self, host: i64) -> bool {
        host > 0 && self.session_summaries.contains_key(&host)
    }

    /// Whether the side panel, open for the tools, shows what it can open.
    pub(super) fn side_at_start(&self) -> bool {
        self.workspace.side_tools.is_empty() || self.workspace.in_chats()
    }

    /// Whether `tab` is on screen as the open tool, wherever tools are.
    pub(super) fn tool_in_front(&self, tab: RightTab, cx: &App) -> bool {
        self.workspace.right_panel_open
            && !(self.side_on() && self.side_at_start())
            && (self.right_panel.as_ref()).is_some_and(|panel| panel.read(cx).tab() == tab)
    }

    pub(super) fn side_shown(&self, host: i64) -> bool {
        self.workspace.tools_host() == Some(host) || self.shown_panel(host).is_some()
    }

    pub(super) fn tools_focused(&self, window: &Window, cx: &App) -> bool {
        self.side_focus.contains_focused(window, cx)
            || (self.right_panel.as_ref())
                .is_some_and(|panel| panel.focus_handle(cx).contains_focused(window, cx))
    }

    pub(super) fn focus_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.side_at_start() {
            self.side_row = None;
            window.focus(&self.side_focus, cx);
        } else if let Some(panel) = self.right_panel.clone() {
            panel.update(cx, |panel, cx| panel.focus_pane(window, cx));
        }
    }

    fn side_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_right_panel(cx);
        self.invalidate_chrome(cx);
        self.persist(cx);
        cx.notify();
    }

    /// The tools or the start view in `host`'s side panel.
    fn open_tools(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.side_host = Some(host);
        self.workspace.right_panel_open = true;
        self.panel_focus = false;
        self.menu_slides.remove(&host);
        self.side_changed(cx);
        self.focus_tools(window, cx);
    }

    /// The tool selected last, in the side panel it is in already or in the
    /// focused pane's.
    pub(super) fn open_selected_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_right_panel(window, cx);
        let host = (self.workspace.tools_host())
            .or_else(|| self.workspace.visible_of(self.workspace.active?));
        let (Some(host), Some(panel)) = (host, &self.right_panel) else {
            return;
        };
        if self.workspace.in_chats() {
            return;
        }
        let tab = panel.read(cx).tab();
        if !self.workspace.side_tools.contains(&tab) {
            self.workspace.side_tools.push(tab);
        }
        self.open_tools(host, window, cx);
    }

    pub(super) fn show_tool(&mut self, tab: RightTab, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_right_panel(window, cx);
        if let Some(panel) = self.right_panel.clone() {
            panel.update(cx, |panel, cx| panel.select(tab, cx));
            self.set_right_panel_open(true, window, cx);
        }
    }

    /// Closes a tool's tab. The one beside it is shown, else the chat's own
    /// tab; the last tab closes the panel.
    pub(super) fn close_tool(
        &mut self,
        tab: RightTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let front = self.tool_in_front(tab, cx);
        let tools = &mut self.workspace.side_tools;
        let Some(at) = tools.iter().position(|open| *open == tab) else {
            return;
        };
        tools.remove(at);
        let next = tools.get(at).or(tools.last()).copied();
        if let (true, Some(host)) = (front, self.workspace.tools_host()) {
            if let Some(next) = next {
                return self.show_tool(next, window, cx);
            }
            let focused = self.tools_focused(window, cx);
            self.workspace.right_panel_open = false;
            if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
                panel.hidden = false;
            }
            if focused {
                self.panel_focus = self.shown_panel(host).is_some();
                self.focus_host(host, window, cx);
            }
        }
        self.side_changed(cx);
    }

    fn focus_host(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_chat(host) {
            self.focus_panel(window, cx);
        } else {
            self.focus_active(window, cx);
        }
    }

    /// Closes `host`'s side panel, whatever it shows; its tabs stay.
    pub(super) fn close_side(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        let tools = self.workspace.tools_host() == Some(host);
        if tools {
            self.workspace.right_panel_open = false;
            self.workspace.side_host = Some(host);
        }
        if tools || self.workspace.side_host == Some(host) {
            self.workspace.side_tool_last = tools;
        }
        if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
            panel.hidden = !panel.tabs.is_empty();
        }
        if self.workspace.active == Some(host) {
            self.panel_focus = false;
            self.focus_host(host, window, cx);
        }
        self.side_changed(cx);
    }

    /// Opens `host`'s side panel on what it showed last.
    fn open_side(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.active != Some(host) {
            self.focus_pane(host, window, cx);
        }
        let ws = &self.workspace;
        let tool = ws.side_host == Some(host) && ws.side_tool_last && !self.side_at_start();
        let tabs = (ws.session_panels.get(&host)).is_some_and(|panel| !panel.tabs.is_empty());
        if !tabs || tool {
            return self.open_tools(host, window, cx);
        }
        self.menu_slides.remove(&host);
        if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
            panel.hidden = false;
        }
        if self.workspace.active == Some(host) && self.panel_covers(host) {
            self.focus_panel(window, cx);
        }
        self.side_changed(cx);
    }

    pub(super) fn toggle_side(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.side_shown(host) {
            self.close_side(host, window, cx);
        } else {
            self.open_side(host, window, cx);
        }
    }
}

// ---- What it can open ----

impl Shell {
    /// The rows of the start view and of the `+` menu.
    fn side_rows(&self, host: i64, cx: &App) -> Vec<SideRow> {
        let tools = if self.workspace.in_chats() || !self.git.read(cx).available() {
            Vec::new()
        } else {
            self.tools(cx)
        };
        let hidden = &self.workspace.preferences.tool_bar_hidden;
        let row = |key, label, icon| SideRow {
            key,
            label,
            icon,
            detail: Detail::None,
            keys: None,
        };
        let tool = |key: &str| {
            let (key, label, icon, _) = *(tools.iter()).find(|tool| tool.0 == key)?;
            (!hidden.iter().any(|h| h == key)).then(|| row(key, label, icon))
        };
        let changes = tool("changes").map(|row| SideRow {
            detail: match &self.git.read(cx).stats {
                Some(stats) if stats.files > 0 => Detail::Lines(stats.additions, stats.deletions),
                _ => Detail::None,
            },
            ..row
        });
        let browser = SideRow {
            keys: bound_shortcut(&NewBrowser, cx),
            ..row("browser", "Browser", "globe")
        };
        // Where terminals open as tabs, the key opens a tab, not the dock.
        let terminal = tool("terminal").map(|row| SideRow {
            keys: (!self.terminal_in_title())
                .then(|| bound_shortcut(&ToggleTerminal, cx))
                .flatten(),
            ..row
        });
        let newest =
            (self.artifacts(host, cx).into_iter().next()).or_else(|| self.newest_output(host, cx));
        let artifacts = newest.map(|newest| SideRow {
            detail: Detail::Text(newest.title()),
            ..row("artifacts", "Artifacts", crate::artifact::ICON)
        });
        let emulator = self.emulator_available(cx).then(|| SideRow {
            detail: match self.host_emulator(host, cx) {
                Some(pane) => Detail::Text(self.emulator_name(pane, cx)),
                None => Detail::None,
            },
            keys: bound_shortcut(&NewMobileEmulator, cx),
            ..row("emulator", "Emulator", "smart-phone")
        });
        let extras = (tools.iter())
            .filter(|tool| matches!(tool.3, Some(RightTab::Extra(_))))
            .filter_map(|extra| tool(extra.0));
        [changes, Some(browser), tool("files"), terminal]
            .into_iter()
            .chain([tool("graph"), tool("worktrees"), artifacts, emulator])
            .flatten()
            .chain(extras)
            .collect()
    }

    fn host_emulator(&self, host: i64, cx: &App) -> Option<i64> {
        if self.is_chat(host) {
            self.session_emulator(host, cx)
        } else {
            self.scope_emulator_pane(cx)
        }
    }

    pub(super) fn run_side_row(
        &mut self,
        host: i64,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.active != Some(host) {
            self.focus_pane(host, window, cx);
        }
        match key {
            "browser" if self.is_chat(host) => self.open_menu_url(host, String::new(), window, cx),
            "browser" => self.new_browser_pane(None, window, cx),
            "terminal" if self.dock_open() => self.focus_terminal(window, cx),
            "terminal" => self.toggle_terminal(window, cx),
            "artifacts" => {
                let mut artifacts = self.artifacts(host, cx).into_iter();
                let newest = artifacts.next().or_else(|| self.newest_output(host, cx));
                if artifacts.next().is_some() {
                    let anchor = Anchor::Slot(self.side_artifacts.clone());
                    self.open_menu(MenuTarget::Artifacts(host), anchor, window, cx);
                } else if let Some(newest) = newest {
                    self.open_output(host, newest, window, cx);
                }
            }
            url if crate::artifact::is_address(url) => {
                self.open_artifact(host, url, window, cx);
            }
            "emulator" => self.new_emulator_pane(window, cx),
            _ => {
                let tool = self.tools(cx).into_iter().find(|tool| tool.0 == key);
                if let Some(tab) = tool.and_then(|tool| tool.3) {
                    self.show_tool(tab, window, cx);
                }
            }
        }
    }

    pub(super) fn panel_add_menu(
        &self,
        host: i64,
        cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let items = (self.side_rows(host, cx).into_iter())
            .map(|row| {
                let mut item = MenuAction::new(row.key, row.label).icon(row.icon);
                if let Some(detail) = row.detail_text() {
                    item = item.value(detail);
                }
                if let Some(keys) = row.keys {
                    item = item.shortcut(keys);
                }
                let artifacts = self.artifact_items(host, cx);
                if row.key == "artifacts" && artifacts.len() > 1 {
                    item = item.submenu(artifacts);
                }
                item.into()
            })
            .collect();
        ("New tab".into(), items, 260., MenuStyle::Explorer)
    }
}

// ---- Drawing ----

impl Shell {
    /// The toggles at the right end of `host`'s strip: the activity panel, only
    /// for a chat, and the side panel.
    pub(super) fn side_buttons(
        &self,
        host: i64,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Stateful<gpui::Div>> {
        let mono = self.workspace.mono_panes.contains_key(&host);
        let chat = self.is_chat(host);
        if !self.session_panel_on() || mono || !(chat || self.git.read(cx).available()) {
            return Vec::new();
        }
        let toggle = |id: &'static str, label: &'static str, keys: Option<String>, glyph, open| {
            let hint = match keys {
                Some(keys) => format!("{label} ({keys})"),
                None => label.to_owned(),
            };
            icon_button_menu(id, label, glyph, true)
                .tooltip(tip(hint))
                .debug_selector(move || format!("{id}-{host}"))
                .aria_toggled(if open {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(open, |d| d.bg(content(0.1)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let activity = chat.then(|| {
            toggle(
                "session-menu-toggle",
                "Activity Panel",
                None,
                "list-bullet",
                self.session_menu_open(host),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.toggle_session_menu(host, window, cx)),
            )
        });
        let side = toggle(
            "side-panel-toggle",
            "Side Panel",
            bound_shortcut(&ToggleRightPanel, cx),
            "sidebar",
            self.side_shown(host),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.toggle_side(host, window, cx)));
        activity.into_iter().chain([side]).collect()
    }

    /// The window's corner beside the strips, where they are not the title bar:
    /// with panes holding the panels, only the search button is left for it.
    pub(super) fn side_corner(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w(px(self.side_corner_room()))
            .h(px(TITLE_BAR_HEIGHT))
            .flex_shrink_0()
            .when(!self.strips_titlebar, |d| {
                d.flex()
                    .items_center()
                    .pl_1p5()
                    .child(self.file_search_button(cx))
            })
            .into_any_element()
    }

    pub(super) fn side_corner_room(&self) -> f32 {
        let search = if self.strips_titlebar { 0. } else { 42. };
        search + self.window_controls
    }

    /// The open tool, or what the panel can open.
    pub(super) fn tools_surface(
        &mut self,
        host: i64,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.side_at_start() {
            return self.start_view(host, width, window, cx);
        }
        let panel = self.right_panel.clone();
        div()
            .size_full()
            .min_h_0()
            .children(panel.map(|panel| panel.cached(StyleRefinement::default().size_full())))
            .into_any_element()
    }

    pub(super) fn open_tools_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The press must not move the focus the menu takes.
        window.prevent_default();
        cx.stop_propagation();
        let at = Anchor::Point(event.position);
        self.open_menu(MenuTarget::ToolBar, at, window, cx);
    }

    fn start_view(
        &mut self,
        host: i64,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.side_rows(host, cx);
        // As wide as its rows, so that it looks centred with few shortcuts.
        let list = (rows.iter().map(|row| row.full_width(window)))
            .fold(0., f32::max)
            .min(LIST_WIDTH)
            .min(width - 2. * LIST_INSET);
        let keyed = (self.side_row).filter(|_| self.side_focus.is_focused(window));
        let rows: Vec<AnyElement> = (rows.into_iter().enumerate())
            .map(|(ix, row)| self.start_row(host, ix, row, list, keyed == Some(ix), window, cx))
            .collect();
        div()
            .id("side-panel-start")
            .debug_selector(|| "side-panel-start".into())
            .track_focus(&self.side_focus)
            .role(Role::List)
            .aria_label("Open in the side panel")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.start_key(host, event, window, cx)
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::open_tools_menu))
            .child(
                div()
                    .debug_selector(|| "side-panel-start-list".into())
                    .m_auto()
                    .py_4()
                    .w(px(list))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .into_any_element()
    }

    fn start_key(
        &mut self,
        host: i64,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let rows = self.side_rows(host, cx);
        let last = rows.len() - 1;
        let at = self.side_row.map(|at| at.min(last));
        match event.keystroke.key.as_str() {
            "down" => self.side_row = Some(at.map_or(0, |at| if at == last { 0 } else { at + 1 })),
            "up" => self.side_row = Some(at.filter(|at| *at > 0).map_or(last, |at| at - 1)),
            "enter" | "space" => {
                if let Some(at) = at {
                    self.run_side_row(host, rows[at].key, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn start_row(
        &self,
        host: i64,
        ix: usize,
        row: SideRow,
        width: f32,
        keyed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let keys_fit = row.keys_fit(width, window);
        let SideRow {
            key,
            label,
            icon: glyph,
            detail,
            keys,
        } = row;
        div()
            .id(("side-panel-row", ix))
            .debug_selector(move || format!("side-panel-row-{key}"))
            .group("side-panel-row")
            .when(key == "artifacts", |d| {
                d.relative().child(self.side_artifacts.probe())
            })
            .role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .h(px(ROW_HEIGHT))
            .flex_shrink_0()
            .px_2()
            .rounded_md()
            .flex()
            .items_center()
            .text_size(px(ROW_FONT))
            .text_color(content(0.85))
            .when(keyed, |d| d.bg(content(0.05)))
            .hover(|s| s.bg(content(0.05)))
            .child(icon(glyph, 16.).flex_shrink_0().text_color(content(0.6)))
            .child(
                div()
                    .debug_selector(move || format!("side-panel-row-name-{key}"))
                    .flex_shrink_0()
                    .pl(px(10.))
                    .pr_2()
                    .child(label),
            )
            .child(
                div()
                    .debug_selector(move || format!("side-panel-row-detail-{key}"))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .map(|d| match detail {
                        Detail::None => d,
                        Detail::Lines(added, deleted) => d.child(line_counts(added, deleted)),
                        Detail::Text(text) => d
                            .truncate()
                            .text_size(px(KEYS_FONT))
                            .text_color(content(0.45))
                            .child(text),
                    }),
            )
            .children(keys.filter(|_| keys_fit).map(|keys| {
                div()
                    .debug_selector(move || format!("side-panel-row-keys-{key}"))
                    .flex_shrink_0()
                    .pl_2()
                    .text_size(px(KEYS_FONT))
                    .text_color(content(0.4))
                    .child(keys)
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered && this.side_row.take().is_some() {
                    cx.notify();
                }
            }))
            .on_click(
                cx.listener(move |this, _, window, cx| this.run_side_row(host, key, window, cx)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "side_panel_tests.rs"]
mod tests;
