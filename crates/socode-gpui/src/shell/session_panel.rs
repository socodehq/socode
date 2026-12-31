//! The panel beside a chat (Settings, Chat, "Open in a side panel"): files,
//! diffs and pages opened from the chat, as tabs of the chat's own instead of
//! its group's. The chat stays the active pane; `panel_focus` says that the
//! keyboard is in its panel.
use super::group_strip::{STRIP_TAB_MIN_WIDTH, lit_plate};
use super::session_menu::MENU_WIDTH;
use super::sidebar_peek::PEEK_INSET;
use super::*;
use crate::right_panel::{RightTab, WIDTH_DEFAULT};
use crate::theme::{icon_button, tip};
use crate::workspace::SessionPanel;

/// The chat and its panel never get narrower than this side by side. In a
/// pane without room for both, the panel covers the chat.
const CHAT_MIN: f32 = 360.;
const PANEL_MIN: f32 = 320.;

/// The divider being dragged: whose panel, where the drag began and how wide
/// the panel was then.
pub(super) struct PanelResize {
    host: i64,
    start: Pixels,
    width: f32,
}

/// A panel's tabs row, and the tab last scrolled into view.
#[derive(Default)]
pub(super) struct PanelScroll {
    scroll: ScrollHandle,
    shown: Option<PanelTab>,
}

/// A tab of the panel: something opened there, or one of the project's tools.
#[derive(Clone, Copy, PartialEq)]
enum PanelTab {
    Pane(i64),
    Tool(RightTab),
}

// ---- Which panel, and who has the keyboard ----

impl Shell {
    pub(super) fn session_panel_on(&self) -> bool {
        self.workspace.preferences.session_side_panel
    }

    /// The chat whose panel a file or page of `scope` opens in: the focused
    /// one, unless the open names a group.
    pub(super) fn panel_host(&self, scope: &str, how: OpenIn, cx: &App) -> Option<i64> {
        if !self.session_panel_on()
            || how.group.is_some()
            || self.workspace.mode != crate::modes::AppMode::Dev
        {
            return None;
        }
        let host = self.workspace.active?;
        (self.session_summaries.contains_key(&host)
            && self.workspace.visible_of(host) == Some(host)
            && self.pane_scope(host, cx).as_deref() == Some(scope))
        .then_some(host)
    }

    /// The chat whose panel gets what `session`'s agent opens.
    pub(super) fn agent_panel_host(&self, session: i64, cx: &App) -> Option<i64> {
        let mono = (self.monos.as_ref()).is_some_and(|m| m.read(cx).is_mono_session(session));
        (self.session_panel_on()
            && self.session_summaries.contains_key(&session)
            && self.workspace.window_of(session).is_none()
            && !self.is_browse_copilot(session)
            && !mono)
            .then_some(session)
    }

    /// `host`'s panel, while one of its own tabs is in front there.
    pub(super) fn shown_panel(&self, host: i64) -> Option<&SessionPanel> {
        (self.workspace.session_panels.get(&host))
            .filter(|panel| self.session_panel_on() && !panel.hidden && !panel.tabs.is_empty())
            .filter(|_| self.workspace.tools_host() != Some(host))
    }

    /// The tabs the panels of the title tab in front show.
    pub(super) fn panel_tabs_shown(&self) -> Vec<i64> {
        let leaves = (self.workspace.active_tab()).map(|tab| self.workspace.layout(tab).leaf_ids());
        (leaves.unwrap_or_default().into_iter())
            .filter_map(|leaf| self.shown_panel(leaf))
            .map(|panel| panel.visible)
            .collect()
    }

    /// The active chat's panel tab, while the keyboard is in the panel.
    pub(super) fn panel_tab(&self) -> Option<i64> {
        let host = self.workspace.active.filter(|_| self.panel_focus)?;
        self.shown_panel(host).map(|panel| panel.visible)
    }

    /// The pane the keyboard is in: the active one, or its panel's tab.
    pub(super) fn focused_pane(&self) -> Option<i64> {
        self.panel_tab().or(self.workspace.active)
    }

    fn panel_pane_width(&self, id: i64) -> f32 {
        let room = (self.pane_bounds.get()).map_or(800., |b| b.size.width.as_f32());
        let leaves = (self.workspace.tab_of(id)).map(|tab| self.workspace.layout(tab).leaves());
        let leaf = (leaves.unwrap_or_default().into_iter()).find(|leaf| leaf.id == id);
        room * leaf.map_or(1., |leaf| leaf.rect.w)
    }

    /// Whether `host`'s activity panel has a column of its own. In a pane
    /// without room for it beside the chat, it lies over the chat.
    pub(super) fn menu_docked(&self, host: i64) -> bool {
        match self.menu_slides.get(&host) {
            Some(menu) => menu.docked,
            None => self.panel_pane_width(host) - MENU_WIDTH >= CHAT_MIN,
        }
    }

    fn panel_fits_beside(&self, host: i64) -> bool {
        self.panel_pane_width(host) >= CHAT_MIN + PANEL_MIN
    }

    /// Whether `host`'s side panel is drawn instead of the pane.
    pub(super) fn panel_covers(&self, host: i64) -> bool {
        let expanded = (self.workspace.session_panels.get(&host)).is_some_and(|p| p.expanded);
        self.side_shown(host) && (expanded || !self.panel_fits_beside(host))
    }

    /// The keyboard to the panel's tab, or to the chat once it has none.
    pub(super) fn focus_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review_focused =
            (self.panel_tab()).is_some_and(|tab| self.workspace.review_owners.contains_key(&tab));
        self.focus_active(window, cx);
    }

    /// A press in `host`'s panel: the chat becomes the active pane and the
    /// panel gets the keyboard.
    fn enter_panel(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(host, window, cx);
        if self.workspace.active == Some(host) && !self.panel_focus {
            self.panel_focus = true;
            self.focus_panel(window, cx);
            cx.notify();
        }
    }

    /// A press in the chat beside its panel.
    fn leave_panel(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.active == Some(host) && std::mem::take(&mut self.panel_focus) {
            self.focus_panel(window, cx);
            cx.notify();
        }
    }

    /// `host`'s chat, on screen and without the keyboard in its panel.
    pub(super) fn uncover_chat(&mut self, host: i64) {
        self.panel_focus = false;
        if !self.panel_covers(host) {
            return;
        }
        let fits = self.panel_fits_beside(host);
        if !fits && self.workspace.tools_host() == Some(host) {
            self.workspace.right_panel_open = false;
        }
        if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
            panel.expanded = false;
            panel.hidden = !fits;
        }
    }
}

// ---- Opening, moving and closing its tabs ----

impl Shell {
    /// Shows `id` in the panel holding it, with its chat in front and the
    /// keyboard in it. False when no panel holds it.
    pub(super) fn open_panel_tab(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = self.workspace.panel_of(id) else {
            return false;
        };
        self.open(host, window, cx);
        self.workspace.show_in_panel(id);
        if self.workspace.active == Some(host) {
            self.panel_focus = true;
            self.focus_panel(window, cx);
        }
        self.persist(cx);
        cx.notify();
        true
    }

    /// A page or emulator `host`'s agent opened, in the background. The first
    /// tab shows the panel, unless it would cover the chat; the keyboard stays.
    pub(super) fn add_agent_panel_tab(&mut self, host: i64, id: i64) -> bool {
        let first = (self.workspace.session_panels.get(&host)).is_none_or(|p| p.tabs.is_empty())
            && self.workspace.tools_host() != Some(host);
        if first && self.workspace.active == Some(host) {
            self.panel_focus = false;
        }
        let show = first && self.panel_fits_beside(host);
        self.workspace.add_to_panel(host, id, show)
    }

    /// An agent shows a tab of a panel: there, the keyboard where it is. A
    /// panel that would cover the chat stays hidden.
    pub(super) fn show_agent_panel_tab(
        &mut self,
        pane: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = self.workspace.panel_of(pane) else {
            return false;
        };
        let fits = self.panel_fits_beside(host);
        let typing = self.panel_tab().is_some_and(|tab| tab != pane);
        let tool = self.workspace.tools_host() == Some(host);
        let tool_typing = tool && self.tools_focused(window, cx);
        if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
            panel.visible = pane;
            if tool {
                panel.hidden = false;
            } else if panel.hidden {
                panel.expanded = false;
                panel.hidden = !fits;
            }
        }
        if tool {
            self.workspace.right_panel_open = false;
        }
        // The panel's tab that had the keyboard gives way to this one.
        if tool_typing || (typing && self.panel_tab() == Some(pane)) {
            self.focus_panel(window, cx);
        }
        self.persist(cx);
        cx.notify();
        true
    }

    /// A panel tab's close, once anything it had to ask is answered.
    pub(super) fn close_panel_pane(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keyboard = self.panel_tab() == Some(id);
        self.remember_closed_tab(id, cx);
        self.workspace.remove_from_panel(id);
        self.history
            .prune(&self.workspace.open_sessions(), self.workspace.active);
        if keyboard {
            self.focus_panel(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }

    /// "Move to Tab": `id` becomes a tab of its chat's group.
    fn move_panel_tab_to_group(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.workspace.panel_of(id) else {
            return;
        };
        self.keep_preview(id, cx);
        self.workspace.remove_from_panel(id);
        let how = OpenIn {
            group: Some(host),
            preview: false,
        };
        self.place_or_open(id, how, cx);
        self.open(id, window, cx);
    }

    /// `host` goes away, or into a window of its own: its panel's tabs
    /// become tabs of its group.
    pub(super) fn release_panel(&mut self, host: i64, cx: &mut Context<Self>) {
        if let Some(panel) = self.workspace.session_panels.remove(&host) {
            self.return_to_main(panel.tabs, Some(host), cx);
        }
    }

    /// Without the setting no panel is drawn, so none keeps its tabs. A tool
    /// open when it is turned on moves into the side panel.
    pub(super) fn apply_session_panel(&mut self, cx: &mut Context<Self>) {
        if self.session_panel_on() {
            let ws = &mut self.workspace;
            if !self.side_was_on && ws.right_panel_open && ws.side_tools.is_empty() {
                ws.side_tools.push(ws.right_panel_tab);
            }
            self.side_was_on = true;
            return;
        }
        self.side_was_on = false;
        self.workspace.side_tools.clear();
        self.panel_focus = false;
        let mut hosts: Vec<i64> = self.workspace.session_panels.keys().copied().collect();
        hosts.sort_unstable();
        for host in hosts {
            self.release_panel(host, cx);
        }
    }

    fn toggle_panel_expanded(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.workspace.session_panels.get_mut(&host) else {
            return;
        };
        panel.expanded = !panel.expanded;
        if self.workspace.active == Some(host) {
            self.focus_panel(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }
}

// ---- Its width ----

impl Shell {
    /// Beside a chat the panel keeps its share of the pane, beside anything
    /// else the width the right panel has.
    fn panel_width(&self, host: i64) -> f32 {
        let pane = self.panel_pane_width(host);
        let width = if self.is_chat(host) {
            let panel = self.workspace.session_panels.get(&host);
            panel.map_or(SessionPanel::DEFAULT_RATIO, |panel| panel.ratio) * pane
        } else {
            self.workspace.right_panel_width
        };
        width.round().min(pane - CHAT_MIN).max(PANEL_MIN)
    }

    pub(super) fn panel_extent(&self, host: i64) -> Option<(f32, f32, f32, f32)> {
        let max = self.panel_pane_width(host) - CHAT_MIN;
        (max >= PANEL_MIN && self.side_shown(host))
            .then(|| (self.panel_width(host), PANEL_MIN, max, 1.))
    }

    pub(super) fn set_panel_width(&mut self, host: i64, width: f32) {
        if self.is_chat(host) {
            let pane = self.panel_pane_width(host);
            self.workspace.session_panels.entry(host).or_default().ratio = width / pane;
        } else {
            self.workspace.right_panel_width = width;
        }
    }

    pub(super) fn drag_panel(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(drag) = &self.panel_resize else {
            return false;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            let width = drag.width - (event.position.x - drag.start).as_f32();
            self.drag_resize(ResizeTarget::Panel(drag.host), width, cx);
        } else {
            self.release_resizes(cx);
        }
        true
    }
}

// ---- Drawing ----

impl Shell {
    /// A pane's body: `session_surface`, and at its right edge the side panel
    /// or the chat's activity panel.
    pub(super) fn session_body(
        &mut self,
        id: i64,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A menu sliding shut is still drawn.
        let slide = (self.menu_slides.get(&id)).map(|menu| (menu.docked, menu.width));
        if self.side_shown(id) || (slide.is_none() && !self.session_menu_open(id)) {
            return self.pane_and_side(id, split, window, cx);
        }
        let (docked, width) = slide.unwrap_or_else(|| (self.menu_docked(id), MENU_WIDTH));
        let body = self.session_surface(id, split || docked, window, cx);
        let menu = self.session_menu(id, docked, cx);
        let frame = div().size_full().min_h_0().relative().flex();
        let body = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(body);
        if docked {
            return frame
                .child(body)
                // The menu keeps its width while it slides; the column clips it.
                .child(
                    div()
                        .w(px(width))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(div().w(px(MENU_WIDTH)).h_full().child(menu)),
                )
                .into_any_element();
        }
        frame
            .overflow_hidden()
            .child(body)
            .child(
                div()
                    .debug_selector(move || format!("session-menu-card-{id}"))
                    .absolute()
                    .top(px(PEEK_INSET))
                    .bottom(px(PEEK_INSET))
                    // In from past the pane's right edge.
                    .right(px(
                        PEEK_INSET - (MENU_WIDTH + PEEK_INSET) * (1. - width / MENU_WIDTH)
                    ))
                    .w(px(MENU_WIDTH))
                    .max_w_full()
                    .p_px()
                    // A native page cannot be drawn over: it shows its picture.
                    .child(crate::browser::cover_element())
                    .child(
                        canvas(
                            |_, _, _| {},
                            |bounds, _, window, _| crate::popover::paint_surface(bounds, window),
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .child(menu),
            )
            .into_any_element()
    }

    fn pane_and_side(
        &mut self,
        id: i64,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.side_shown(id) {
            return self.session_surface(id, split, window, cx);
        }
        let visible = self.shown_panel(id).map(|panel| panel.visible);
        // A press in a native page reaches GPUI only as the focus it gets.
        let in_page = visible.is_some_and(|visible| {
            (self.browser_pages.get(&visible))
                .is_some_and(|(page, _)| page.focus_handle(cx).contains_focused(window, cx))
                || (self.reviews.get(&visible)).is_some_and(|review| {
                    let review = review.read(cx);
                    review.shows_native_page(cx) && review.holds_focus(window, cx)
                })
        });
        if self.workspace.active == Some(id) && in_page {
            self.panel_focus = true;
        }
        let covers = self.panel_covers(id);
        let width = self.panel_width(id);
        let chat = (!covers).then(|| self.session_surface(id, true, window, cx));
        let strip = self.panel_strip(id, cx);
        let content = match visible {
            Some(visible) => self.session_surface(visible, true, window, cx),
            None => {
                let drawn = if covers {
                    self.panel_pane_width(id)
                } else {
                    width
                };
                self.tools_surface(id, drawn, window, cx)
            }
        };
        div()
            .size_full()
            .min_h_0()
            .flex()
            .children(chat.map(|chat| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .capture_any_mouse_down(
                        cx.listener(move |this, _, window, cx| this.leave_panel(id, window, cx)),
                    )
                    .child(chat)
            }))
            .child(
                div()
                    .id(("session-panel", id as usize))
                    .debug_selector(move || format!("session-panel-{id}"))
                    .role(Role::Region)
                    .aria_label("Side panel")
                    .relative()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .map(|d| {
                        if covers {
                            d.flex_1()
                        } else {
                            d.w(px(width))
                                .flex_shrink_0()
                                .border_l_1()
                                .border_color(crate::right_panel::stroke())
                        }
                    })
                    .child(strip)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                                if visible.is_some() {
                                    this.enter_panel(id, window, cx);
                                } else if this.workspace.active != Some(id) {
                                    this.focus_pane(id, window, cx);
                                }
                            }))
                            // The pane would take the keyboard back from a tool.
                            .when(visible.is_none(), |d| {
                                d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            })
                            .child(content),
                    )
                    .when(!covers, |d| d.child(self.panel_divider(id, width, cx))),
            )
            .into_any_element()
    }

    fn panel_divider(&self, host: i64, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let dragging = (self.panel_resize.as_ref()).is_some_and(|drag| drag.host == host);
        div()
            .id(("session-panel-divider", host as usize))
            .debug_selector(move || format!("session-panel-divider-{host}"))
            .group("resize-handle")
            .role(Role::Splitter)
            .aria_label("Resize side panel")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-3.5))
            .w(px(6.))
            .cursor(CursorStyle::ResizeLeftRight)
            .occlude()
            .child(resize_border(true, dragging))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.panel_resize = Some(PanelResize {
                        host,
                        start: event.position.x,
                        width,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    match this.workspace.session_panels.get_mut(&host) {
                        Some(panel) => panel.ratio = SessionPanel::DEFAULT_RATIO,
                        None => this.workspace.right_panel_width = WIDTH_DEFAULT,
                    }
                    this.persist(cx);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn panel_strip(&mut self, host: i64, cx: &mut Context<Self>) -> AnyElement {
        let panel = (self.workspace.session_panels.get(&host).cloned()).unwrap_or_default();
        let tools = if self.side_at_start() {
            Vec::new()
        } else {
            self.tools(cx)
        };
        let mut tabs: Vec<(PanelTab, group_strip::TabFace)> = (panel.tabs.iter())
            .map(|id| {
                let face = self.tab_face(*id, cx);
                let face = face.unwrap_or(group_strip::TabFace {
                    title: String::new(),
                    mark: PaneMark::View("file"),
                    dirty: false,
                });
                (PanelTab::Pane(*id), face)
            })
            .collect();
        tabs.extend(self.workspace.side_tools.iter().filter_map(|open| {
            let (_, title, icon, _) = tools.iter().find(|tool| tool.3 == Some(*open))?;
            let face = group_strip::TabFace {
                title: (*title).to_owned(),
                mark: PaneMark::View(icon),
                dirty: false,
            };
            Some((PanelTab::Tool(*open), face))
        }));
        let visible = self.shown_panel(host).map(|panel| panel.visible);
        let shown = match visible {
            Some(visible) => Some(PanelTab::Pane(visible)),
            None => (self.right_panel.as_ref())
                .filter(|_| !self.side_at_start())
                .map(|tools| PanelTab::Tool(tools.read(cx).tab())),
        };
        let row = self.panel_scrolls.entry(host).or_default();
        if row.shown != shown {
            let ix = tabs.iter().position(|(tab, _)| Some(*tab) == shown);
            row.scroll.scroll_to_item(ix.unwrap_or(0));
            row.shown = shown;
        }
        let scroll = row.scroll.clone();
        let tabs: Vec<AnyElement> = (tabs.into_iter())
            .map(|(tab, face)| self.panel_strip_tab(tab, face, Some(tab) == shown, &panel, cx))
            .collect();
        let target = MenuTarget::PanelAdd(host);
        let anchor = AnchorSlot::default();
        let add = icon_button("session-panel-add", "New Tab", "plus")
            .debug_selector(move || format!("session-panel-add-{host}"))
            .relative()
            .when(self.menu_open(&target), |d| d.bg(content(0.07)))
            .child(anchor.probe())
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.menu_open(&target) {
                    this.close_menu(cx);
                } else {
                    this.open_menu(target.clone(), Anchor::Slot(anchor.clone()), window, cx);
                }
            }));
        let (expand, glyph) = if panel.expanded {
            ("Restore Panel", "minimize-2")
        } else {
            ("Expand Panel", "maximize-2")
        };
        div()
            .h(px(self.strip_height()))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(STRIP_TRAIL))
            .border_b_1()
            .border_color(crate::right_panel::stroke())
            .on_mouse_down(MouseButton::Right, cx.listener(Self::open_tools_menu))
            .child(
                div()
                    .id("session-panel-tabs")
                    .role(Role::TabList)
                    .aria_label("Side panel tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&scroll)
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .pl(px(STRIP_LEAD))
                    .children(tabs)
                    .child(add),
            )
            .children((visible.into_iter()).flat_map(|id| self.artifact_buttons(id, cx)))
            .children(visible.map(|visible| {
                icon_button("session-panel-move", "Move to Tab", "app-window")
                    .debug_selector(move || format!("session-panel-move-{host}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.move_panel_tab_to_group(visible, window, cx)
                    }))
            }))
            .when(self.is_chat(host) && self.panel_fits_beside(host), |d| {
                d.child(
                    icon_button("session-panel-expand", expand, glyph)
                        .debug_selector(move || format!("session-panel-expand-{host}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_panel_expanded(host, window, cx)
                        })),
                )
            })
            .into_any_element()
    }

    fn panel_strip_tab(
        &self,
        tab: PanelTab,
        face: group_strip::TabFace,
        active: bool,
        panel: &SessionPanel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_strip::TabFace { title, mark, dirty } = face;
        let (id, lit, preview) = match tab {
            PanelTab::Pane(id) => (
                id.to_string(),
                active && self.panel_tab() == Some(id),
                panel.preview == Some(id),
            ),
            PanelTab::Tool(tool) => (tool.key().to_owned(), false, false),
        };
        let id = SharedString::from(id);
        let close_id = id.clone();
        let (tile, mark) = self.pane_tile(&mark, true);
        let top = (self.strip_height() - 20.) / 2.;
        div()
            .id(SharedString::from(format!("session-panel-tab-{id}")))
            .debug_selector(move || format!("session-panel-tab-{id}"))
            .group("session-panel-tab")
            .role(Role::Tab)
            .aria_label(title.clone())
            .aria_selected(active)
            .cursor_pointer()
            .relative()
            .flex_1()
            .min_w(px(STRIP_TAB_MIN_WIDTH))
            .max_w(px(TITLE_TAB_MAX_WIDTH))
            .h_full()
            .flex()
            .items_center()
            .child(
                title_tab_plate(active, false)
                    .when(lit, |d| d.bg(lit_plate(false)))
                    .w_full()
                    .min_w_0()
                    .gap(px(TAB_TILE_GAP))
                    .pr_7()
                    .group_hover("session-panel-tab", move |s| {
                        s.bg(if lit {
                            lit_plate(true)
                        } else {
                            title_tab_fill(active, true)
                        })
                    })
                    .child(crate::tab_tile::mark_tile(&TAB_TILE, tile, mark))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(20.))
                            .text_size(px(TITLE_TAB_TEXT_SIZE))
                            .text_color(content(if active { 1. } else { 0.55 }))
                            .group_hover("session-panel-tab", |s| s.text_color(content(1.)))
                            .when(preview, |d| d.italic())
                            .child(crate::tab_label::tab_label(title.clone())),
                    ),
            )
            .child(
                div()
                    .id("session-panel-tab-close")
                    .debug_selector(move || format!("session-panel-tab-close-{close_id}"))
                    .group("session-panel-tab-close")
                    .role(Role::Button)
                    .aria_label(format!("Close {title}"))
                    .tooltip(tip("Close Tab"))
                    .absolute()
                    .right(px(4.))
                    .top(px(top))
                    .size(px(20.))
                    .rounded_sm()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(content(0.1)))
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(7.))
                                .left(px(7.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(content(0.7))
                                .group_hover("session-panel-tab", |s| s.opacity(0.)),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top_1()
                            .left_1()
                            .size(px(12.))
                            .opacity(if active && !dirty { 1. } else { 0. })
                            .group_hover("session-panel-tab", |s| s.opacity(1.))
                            .child(
                                icon("close", 12.).group_hover("session-panel-tab-close", |s| {
                                    s.text_color(content(1.))
                                }),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_side_tab(tab, window, cx);
                    })),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_side_tab(tab, window, cx);
                }),
            )
            .on_click(cx.listener(
                move |this, event: &gpui::ClickEvent, window, cx| match tab {
                    PanelTab::Tool(tool) => this.show_tool(tool, window, cx),
                    PanelTab::Pane(id) if event.click_count() == 2 => {
                        this.keep_preview(id, cx);
                        this.persist(cx);
                        cx.notify();
                    }
                    PanelTab::Pane(id) => {
                        this.open_panel_tab(id, window, cx);
                    }
                },
            ))
            .into_any_element()
    }

    fn close_side_tab(&mut self, tab: PanelTab, window: &mut Window, cx: &mut Context<Self>) {
        match tab {
            PanelTab::Pane(id) => self.close_group_tab(id, window, cx),
            PanelTab::Tool(tool) => self.close_tool(tool, window, cx),
        }
    }
}

#[cfg(test)]
#[path = "session_panel_tests.rs"]
mod tests;
