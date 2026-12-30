//! The panel beside a chat (Settings, Chat, "Open in a side panel"): files,
//! diffs and pages opened from the chat, as tabs of the chat's own instead of
//! its group's. The chat stays the active pane; `panel_focus` says that the
//! keyboard is in its panel.
use super::group_strip::{STRIP_TAB_MIN_WIDTH, lit_plate};
use super::session_menu::MENU_WIDTH;
use super::sidebar_peek::PEEK_INSET;
use super::*;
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
    shown: i64,
}

fn panel_width(ratio: f32, pane: f32) -> f32 {
    (ratio * pane).round().min(pane - CHAT_MIN).max(PANEL_MIN)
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

    fn shown_panel(&self, host: i64) -> Option<&SessionPanel> {
        (self.workspace.session_panels.get(&host))
            .filter(|panel| self.session_panel_on() && !panel.hidden && !panel.tabs.is_empty())
    }

    fn hidden_panel(&self, host: i64) -> bool {
        self.session_panel_on()
            && (self.workspace.session_panels.get(&host))
                .is_some_and(|panel| panel.hidden && !panel.tabs.is_empty())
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

    /// Whether `host`'s side menu has a column of its own. In a pane without
    /// room for it beside the chat and its panel, it lies over them.
    pub(super) fn menu_docked(&self, host: i64, cx: &App) -> bool {
        if !self.session_menu_open(host, cx) {
            return false;
        }
        if let Some(menu) = self.menu_slides.get(&host) {
            return menu.docked;
        }
        let beside = if self.shown_panel(host).is_some() {
            CHAT_MIN + PANEL_MIN
        } else {
            CHAT_MIN
        };
        self.panel_pane_width(host) - MENU_WIDTH >= beside
    }

    /// The width the side menu's column takes, mid-slide included.
    fn menu_column(&self, host: i64, cx: &App) -> f32 {
        match self.menu_slides.get(&host) {
            Some(menu) if menu.docked => menu.width,
            None if self.menu_docked(host, cx) => MENU_WIDTH,
            _ => 0.,
        }
    }

    /// The width the chat and its panel share.
    fn panel_room(&self, host: i64, cx: &App) -> f32 {
        self.panel_pane_width(host) - self.menu_column(host, cx)
    }

    fn panel_fits_beside(&self, host: i64, cx: &App) -> bool {
        self.panel_room(host, cx) >= CHAT_MIN + PANEL_MIN
    }

    /// Whether `host`'s panel is drawn instead of the chat.
    pub(super) fn panel_covers(&self, host: i64, cx: &App) -> bool {
        self.shown_panel(host)
            .is_some_and(|panel| panel.expanded || !self.panel_fits_beside(host, cx))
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
    pub(super) fn uncover_chat(&mut self, host: i64, cx: &App) {
        self.panel_focus = false;
        let fits = self.panel_fits_beside(host, cx);
        if self.panel_covers(host, cx)
            && let Some(panel) = self.workspace.session_panels.get_mut(&host)
        {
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
    pub(super) fn add_agent_panel_tab(&mut self, host: i64, id: i64, cx: &App) -> bool {
        let first = (self.workspace.session_panels.get(&host)).is_none_or(|p| p.tabs.is_empty());
        if first && self.workspace.active == Some(host) {
            self.panel_focus = false;
        }
        let show = first && self.panel_fits_beside(host, cx);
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
        let fits = self.panel_fits_beside(host, cx);
        let typing = self.panel_tab().is_some_and(|tab| tab != pane);
        if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
            panel.visible = pane;
            if panel.hidden {
                panel.expanded = false;
                panel.hidden = !fits;
            }
        }
        // The panel's tab that had the keyboard gives way to this one.
        if typing && self.panel_tab() == Some(pane) {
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

    /// Without the setting no panel is drawn, so none keeps its tabs.
    pub(super) fn apply_session_panel(&mut self, cx: &mut Context<Self>) {
        if self.session_panel_on() {
            return;
        }
        self.panel_focus = false;
        let mut hosts: Vec<i64> = self.workspace.session_panels.keys().copied().collect();
        hosts.sort_unstable();
        for host in hosts {
            self.release_panel(host, cx);
        }
    }

    fn set_panel_hidden(
        &mut self,
        host: i64,
        hidden: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.workspace.session_panels.get_mut(&host) else {
            return;
        };
        panel.hidden = hidden;
        if self.workspace.active == Some(host) && (hidden || self.panel_covers(host, cx)) {
            self.panel_focus = false;
            self.focus_panel(window, cx);
        }
        self.persist(cx);
        cx.notify();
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

    pub(super) fn panel_add_menu(&self) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        (
            "New tab".into(),
            vec![
                MenuAction::new("browser", "New Browser Page")
                    .icon("globe")
                    .into(),
                MenuAction::new("file", "Open File\u{2026}")
                    .icon("search")
                    .into(),
            ],
            200.,
            MenuStyle::Explorer,
        )
    }

    pub(super) fn run_panel_add_menu(
        &mut self,
        host: i64,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            "browser" => {
                let pane = self.create_browser_pane(host, String::new());
                self.workspace.add_to_panel(host, pane, true);
                self.open_panel_tab(pane, window, cx);
            }
            "file" => {
                // The file goes to the panel of the chat in front.
                self.focus_pane(host, window, cx);
                self.open_everywhere(Some(crate::everywhere::Tab::Files), None, window, cx);
            }
            _ => {}
        }
    }
}

// ---- Its width ----

impl Shell {
    pub(super) fn panel_extent(&self, host: i64, cx: &App) -> Option<(f32, f32, f32, f32)> {
        let pane = self.panel_room(host, cx);
        let panel = self.shown_panel(host)?;
        let max = pane - CHAT_MIN;
        (max >= PANEL_MIN).then(|| (panel_width(panel.ratio, pane), PANEL_MIN, max, 1.))
    }

    pub(super) fn set_panel_width(&mut self, host: i64, width: f32, cx: &App) {
        let pane = self.panel_room(host, cx);
        if let Some(panel) = self.workspace.session_panels.get_mut(&host) {
            panel.ratio = width / pane;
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
    /// A pane's body: `session_surface`, and for a chat its panel beside or
    /// over it and its side menu at the right edge.
    pub(super) fn session_body(
        &mut self,
        id: i64,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A menu sliding shut is still drawn.
        let slide = (self.menu_slides.get(&id)).map(|menu| (menu.docked, menu.width));
        if slide.is_none() && !self.session_menu_open(id, cx) {
            return self.chat_and_panel(id, split, window, cx);
        }
        let (docked, width) = slide.unwrap_or_else(|| (self.menu_docked(id, cx), MENU_WIDTH));
        let body = self.chat_and_panel(id, split || docked, window, cx);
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

    fn chat_and_panel(
        &mut self,
        id: i64,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(panel) = self.shown_panel(id).cloned() else {
            return self.session_surface(id, split, window, cx);
        };
        // A press in a native page reaches GPUI only as the focus it gets.
        if self.workspace.active == Some(id)
            && let Some((page, _)) = self.browser_pages.get(&panel.visible)
            && page.focus_handle(cx).contains_focused(window, cx)
        {
            self.panel_focus = true;
        }
        let covers = self.panel_covers(id, cx);
        let width = panel_width(panel.ratio, self.panel_room(id, cx));
        let chat = (!covers).then(|| self.session_surface(id, true, window, cx));
        let strip = self.panel_strip(id, &panel, cx);
        let content = self.session_surface(panel.visible, true, window, cx);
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
                                this.enter_panel(id, window, cx)
                            }))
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
                if event.click_count() == 2
                    && let Some(panel) = this.workspace.session_panels.get_mut(&host)
                {
                    panel.ratio = SessionPanel::DEFAULT_RATIO;
                    this.persist(cx);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn panel_strip(
        &mut self,
        host: i64,
        panel: &SessionPanel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.panel_scrolls.entry(host).or_default();
        if row.shown != panel.visible {
            let ix = panel.tabs.iter().position(|id| *id == panel.visible);
            row.scroll.scroll_to_item(ix.unwrap_or(0));
            row.shown = panel.visible;
        }
        let scroll = row.scroll.clone();
        let tabs: Vec<AnyElement> = (panel.tabs.iter())
            .map(|id| self.panel_strip_tab(*id, panel, cx))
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
        let visible = panel.visible;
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
            .child(
                icon_button("session-panel-move", "Move to Tab", "app-window")
                    .debug_selector(move || format!("session-panel-move-{host}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.move_panel_tab_to_group(visible, window, cx)
                    })),
            )
            .when(self.panel_fits_beside(host, cx), |d| {
                d.child(
                    icon_button("session-panel-expand", expand, glyph)
                        .debug_selector(move || format!("session-panel-expand-{host}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_panel_expanded(host, window, cx)
                        })),
                )
            })
            .child(
                icon_button("session-panel-hide", "Hide Panel", "panel-right")
                    .debug_selector(move || format!("session-panel-hide-{host}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_panel_hidden(host, true, window, cx)
                    })),
            )
            .into_any_element()
    }

    fn panel_strip_tab(&self, id: i64, panel: &SessionPanel, cx: &mut Context<Self>) -> AnyElement {
        let active = id == panel.visible;
        let lit = active && self.panel_tab() == Some(id);
        let preview = panel.preview == Some(id);
        let (title, mark, dirty) = match self.tab_face(id, cx) {
            Some(face) => (face.title, face.mark, face.dirty),
            None => (String::new(), PaneMark::View("file"), false),
        };
        let (tile, mark) = self.pane_tile(&mark, true);
        let top = (self.strip_height() - 20.) / 2.;
        div()
            .id(("session-panel-tab", id as usize))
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
                    .debug_selector(move || format!("session-panel-tab-close-{id}"))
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
                        this.close_group_tab(id, window, cx);
                    })),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_group_tab(id, window, cx);
                }),
            )
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.keep_preview(id, cx);
                        this.persist(cx);
                        cx.notify();
                        return;
                    }
                    this.open_panel_tab(id, window, cx);
                }),
            )
            .into_any_element()
    }

    /// The group strip's button for a chat whose panel is hidden.
    pub(super) fn show_panel_button(
        &self,
        visible: i64,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        self.hidden_panel(visible).then(|| {
            icon_button("session-panel-show", "Show Panel", "panel-right")
                .debug_selector(move || format!("session-panel-show-{visible}"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_panel_hidden(visible, false, window, cx)
                }))
        })
    }
}

#[cfg(test)]
#[path = "session_panel_tests.rs"]
mod tests;
