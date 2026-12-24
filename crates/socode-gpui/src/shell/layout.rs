// Navigation and frame style are independent. The original layout adds a
// project rail beside the sessions sidebar. The new layout keeps one sidebar
// and offers either an inset rounded card or the existing full-height boxy frame.
use super::panel_places::{PanelSide, tab_from_key};
use super::{Shell, titlebar_drag_area};
use crate::{
    project_tabs::tab_button,
    right_panel::{RightPanel, RightTab},
    theme::*,
};
use gpui::{
    AnyElement, Context, CursorStyle, Entity, MouseButton, MouseDownEvent, Role, StyleRefinement,
    Window, div, prelude::*, px,
};

const CARD_RADIUS: f32 = 10.;

// GPUI overflow clips rectangles. Capture outside the bordered frame so the
// final mask includes its background, border and children at the outer radius.
// A mask inside the frame only covers its inset content rectangle.
fn card_corner_mask(begin: bool) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let r = px(CARD_RADIUS)
                .min(bounds.size.width / 2.)
                .min(bounds.size.height / 2.);
            #[cfg(target_os = "macos")]
            let corners = [
                bounds.origin,
                gpui::point(bounds.right() - r, bounds.top()),
                gpui::point(bounds.right() - r, bounds.bottom() - r),
                gpui::point(bounds.left(), bounds.bottom() - r),
            ];
            #[cfg(target_os = "macos")]
            for (corner, origin) in corners.into_iter().enumerate() {
                window.paint_quad(
                    gpui::fill(gpui::Bounds::new(origin, gpui::size(r, r)), gpui::black())
                        .border_color(gpui_apple::metal_renderer::corner_clip_marker(
                            begin,
                            corner as u8,
                        )),
                );
            }
            if !begin {
                // The areas outside the curve belong to the surrounding
                // chrome, just like the gutters and footer. Restoring the
                // window's unwashed glass here leaves dark square corners.
                #[cfg(target_os = "macos")]
                let outside = inset_chrome_wash();
                // Without the mask an opaque fill covers whatever the card
                // painted past its curve. Over Windows' glass the root's
                // translucent fill is already there, and a second one darkens
                // the corners.
                #[cfg(target_os = "windows")]
                let outside = if shell_fill().a < 1. {
                    inset_chrome_wash()
                } else {
                    shell_fill().blend(inset_chrome_wash())
                };
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let outside = shell_fill().blend(inset_chrome_wash());
                let vertices = [
                    (
                        bounds.origin,
                        gpui::point(bounds.left() + r, bounds.top()),
                        gpui::point(bounds.left(), bounds.top() + r),
                    ),
                    (
                        gpui::point(bounds.right(), bounds.top()),
                        gpui::point(bounds.right(), bounds.top() + r),
                        gpui::point(bounds.right() - r, bounds.top()),
                    ),
                    (
                        gpui::point(bounds.right(), bounds.bottom()),
                        gpui::point(bounds.right() - r, bounds.bottom()),
                        gpui::point(bounds.right(), bounds.bottom() - r),
                    ),
                    (
                        gpui::point(bounds.left(), bounds.bottom()),
                        gpui::point(bounds.left(), bounds.bottom() - r),
                        gpui::point(bounds.left() + r, bounds.bottom()),
                    ),
                ];
                for (corner, start, end) in vertices {
                    let mut path = gpui::PathBuilder::fill();
                    path.move_to(corner);
                    path.line_to(start);
                    path.arc_to(gpui::point(r, r), px(0.), false, false, end);
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, outside);
                    }
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl Shell {
    pub(super) fn classic_titlebar_spans_window(&self, _: &gpui::App) -> bool {
        cfg!(target_os = "macos")
            && self.workspace.classic_layout
            && !self.workspace.project_rail_open
            && !self.settings_fill_window()
    }
    /// Tests switch the layout fields directly, then apply them.
    #[cfg(test)]
    pub(super) fn layout_changed(&mut self, cx: &mut Context<Self>) {
        self.usage_footer.update(cx, |footer, cx| {
            footer.set_classic(self.workspace.boxy_layout(), cx)
        });
        self.invalidate_chrome(cx);
        self.drop_peek();
        self.sync_right_panel(cx);
        self.fit_sidebar(cx);
        self.persist(cx);
        cx.notify();
    }
    pub(super) fn layout_body(
        &mut self,
        sidebar_width: f32,
        right_shown: bool,
        right_width: f32,
        full: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let classic = self.workspace.boxy_layout();
        self.usage_footer
            .update(cx, |footer, cx| footer.set_classic(classic, cx));
        self.memory
            .update(cx, |panel, cx| panel.set_classic(classic, cx));
        // Browser mode: its sidebar and page instead of the workspace.
        if self.browser_mode() {
            return vec![self.browse_body(window, cx)];
        }
        // Sprint mode: the monday.com sprint board, with the mode bar.
        if self.workspace.mode == crate::modes::AppMode::Sprint && !self.settings_fill_window() {
            return vec![self.sprint_body(window, cx)];
        }
        // A plugin's mode: its view, with the mode bar (plugin_views::surfaces).
        if let crate::modes::AppMode::Plugin(id) = self.workspace.mode
            && !self.settings_fill_window()
        {
            let bar = self.mode_bar(false, cx);
            let width = self.workspace.sidebar_width;
            let catcher = self.mode_swipe_catcher(cx).into_any_element();
            let body = crate::plugin_views::surfaces::mode_body(id, bar, width, catcher, cx);
            // The rail resizes like the sidebar it stands in for.
            let handle = div()
                .id("plugin-mode-rail-resize")
                .absolute()
                .top_0()
                .left(px(width - 2.))
                .w(px(4.))
                .h_full()
                .cursor(CursorStyle::ResizeLeftRight)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.resize = Some((event.position.x, this.workspace.sidebar_width));
                        cx.stop_propagation();
                    }),
                );
            return vec![
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .flex()
                    .child(body)
                    .child(handle)
                    .into_any_element(),
            ];
        }
        if classic {
            return vec![self.classic_body(
                sidebar_width,
                right_shown,
                right_width,
                full,
                window,
                cx,
            )];
        }
        let card = self.workspace_content(right_shown, right_width, full, window, cx);
        let card = div()
            .id("rounded-main-pane")
            .debug_selector(|| "rounded-main-pane".into())
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .overflow_hidden()
            .child(card_corner_mask(true))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .overflow_hidden()
                    .bg(inset_pane_fill())
                    .rounded(px(CARD_RADIUS))
                    .border_1()
                    .border_color(content(0.08))
                    .child(card),
            )
            .child(card_corner_mask(false));
        let footer = self.footer_row(cx);
        // With the strips as the title bar, the card rises to just below
        // the window's top; the navigation and the corner float over the
        // room the sidebar header and the top strips leave.
        let strips = self.strips_titlebar;
        let title_row = (!strips).then(|| {
            div()
                .h(px(TITLE_BAR_HEIGHT))
                .flex_shrink_0()
                .bg(inset_chrome_wash())
                .child(self.titlebar(window, cx))
                .into_any_element()
        });
        let overlay = strips.then(|| {
            let navigation = self.navigation(cx);
            let corner = self.panel_toggle(window, cx);
            let room = super::client_controls_width(window) - super::corner_controls_width(window);
            [
                div()
                    .debug_selector(|| "strip-navigation".into())
                    .absolute()
                    .top_0()
                    .left_0()
                    .child(navigation)
                    .into_any_element(),
                div()
                    .debug_selector(|| "strip-corner".into())
                    .absolute()
                    .top_0()
                    .right(px(room))
                    .h(px(TITLE_BAR_HEIGHT))
                    .child(corner)
                    .into_any_element(),
            ]
        });
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .relative()
            .when(sidebar_width > 0., |d| {
                d.child(
                    // Keep the sidebar still beneath the moving card. Clip
                    // its covered part so text cannot bleed through the
                    // translucent workspace or receive covered clicks.
                    div()
                        .id("sidebar-frame")
                        .debug_selector(|| "sidebar-frame".into())
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(sidebar_width))
                        .h_full()
                        .overflow_hidden()
                        .bg(inset_chrome_wash())
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .w(px(self.workspace.sidebar_width))
                                .h_full()
                                .flex()
                                .flex_col()
                                .opacity(self.sidebar_fraction)
                                .when(strips, |d| {
                                    // The navigation's row heads the sidebar.
                                    d.child(
                                        titlebar_drag_area()
                                            .w_full()
                                            .h(px(TITLE_BAR_HEIGHT))
                                            .flex_shrink_0(),
                                    )
                                })
                                .child(div().flex_1().min_h_0().child(self.sidebar_contents())),
                        ),
                )
            })
            .child(div().w(px(sidebar_width)).h_full().flex_shrink_0())
            .child(
                div()
                    .id("main-pane-frame")
                    .debug_selector(|| "main-pane-frame".into())
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .pr_1p5()
                    .pl(px(6. * (1. - self.sidebar_fraction)))
                    .when(strips, |d| {
                        d.pt(px(super::group_strip::CARD_TOP_GAP)).child(
                            titlebar_drag_area()
                                .bg(inset_chrome_wash())
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(super::group_strip::CARD_TOP_GAP)),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(px(6.))
                            .bg(inset_chrome_wash()),
                    )
                    .when(self.sidebar_fraction < 1., |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(6. * (1. - self.sidebar_fraction)))
                                .bg(inset_chrome_wash()),
                        )
                    })
                    .child(card)
                    .child(footer),
            )
            .children(self.tool_bar(cx))
            .children(self.sidebar_resize(cx))
            .into_any_element();
        if let Some(overlay) = overlay {
            return vec![
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(body)
                    .children(overlay)
                    .into_any_element(),
            ];
        }
        title_row
            .into_iter()
            .chain([body.into_any_element()])
            .collect()
    }
    fn classic_body(
        &mut self,
        sidebar_width: f32,
        right_shown: bool,
        right_width: f32,
        full: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sidebar_width = if !self.session_sidebar_available(cx) {
            0.
        } else {
            sidebar_width
        };
        // Both tool panels run full height beside the workspace column, so
        // opening either pushes the tabs, body and footer together.
        let card = self.workspace_content(false, right_width, full, window, cx);
        let left_shown = self.panel_shown(PanelSide::Left, cx);
        let left_width = self.left_drawn;
        let left_full = self.panel_width(PanelSide::Left);
        let left_panel = self
            .right_panel
            .clone()
            .filter(|_| left_shown && !self.settings_fill_window())
            .map(|panel| self.panel_frame(PanelSide::Left, panel, left_width, left_full, cx));
        let panel = self
            .right_panel
            .clone()
            .filter(|_| right_shown && !self.settings_fill_window())
            .map(|panel| self.panel_frame(PanelSide::Right, panel, right_width, full, cx));
        let footer = (!self.classic_surface_open(cx)).then(|| self.footer_row(cx));
        // The strips along the top are the title bar: no row above them, and
        // the navigation floats over the sidebar's header as in the new layout.
        let strips = self.strips_titlebar;
        let spans_window = self.classic_titlebar_spans_window(cx) && !strips;
        let original = self.workspace.classic_layout;
        let compact_surface = cfg!(target_os = "macos")
            && original
            && !self.workspace.project_rail_open
            && !self.settings_fill_window()
            && self.classic_surface_open(cx);
        let tab_bar = if strips || spans_window {
            None
        } else {
            Some(self.titlebar(window, cx))
        };
        let show_navigation = !spans_window;
        let navigation = show_navigation.then(|| self.navigation_cluster(cx));
        let linux_controls_room = super::client_controls_width(window) - self.window_controls;
        let show_headers = !spans_window && !self.settings_fill_window();
        let left_header = (show_headers && left_shown && !self.tool_bar_shown(cx))
            .then(|| self.panel_header(PanelSide::Left, linux_controls_room, window, cx))
            .flatten();
        let right_header = (show_headers && right_shown && !self.tool_bar_shown(cx))
            .then(|| self.panel_header(PanelSide::Right, linux_controls_room, window, cx))
            .flatten();
        let right_corner = (show_headers
            && (!original || self.project_rail_tree_on() || self.mono_active(cx)))
        .then(|| self.right_corner_buttons_overlay(cx))
        .flatten();
        // A swipe toward Browser mode brings its colour in under the rail.
        let wash = (self.workspace.classic_layout)
            .then(|| {
                let rail = self.project_rail_drawn_width();
                self.browse_wash_over(self.browser_presence(), Some(rail))
            })
            .flatten();
        let on_right = self.sidebar_on_right();
        let left_bar = self.tool_bar_for(PanelSide::Left, cx);
        let right_bar = self.tool_bar_for(PanelSide::Right, cx);
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .relative()
            .children(wash)
            .when(self.workspace.classic_layout && !on_right, |d| {
                d.child(self.project_rail_frame(cx))
            })
            .when(sidebar_width > 0., |d| {
                d.child(
                    div()
                        .id("sidebar-frame")
                        .debug_selector(|| "sidebar-frame".into())
                        .relative()
                        .w(px(sidebar_width))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(if original {
                            content(0.07)
                        } else {
                            crate::right_panel::stroke()
                        })
                        .when(original, |d| d.bg(pane_fill()))
                        .child(
                            // Full width while it slides; the frame clips it.
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .w(px(self.workspace.sidebar_width))
                                .h_full()
                                .flex()
                                .flex_col()
                                .opacity(self.sidebar_fraction)
                                .when(
                                    !original || (strips && self.navigation_over_sidebar()),
                                    |d| {
                                        d.child(
                                            // The traffic lights head the sidebar, where
                                            // the window's top is; the toggle floats
                                            // above them (see below).
                                            titlebar_drag_area()
                                                .w_full()
                                                .h(px(TITLE_BAR_HEIGHT))
                                                .flex_shrink_0(),
                                        )
                                    },
                                )
                                .child(div().flex_1().min_h_0().child(self.sidebar_contents())),
                        ),
                )
            })
            .children(left_bar)
            .children(left_panel.map(|panel| div().h_full().bg(pane_fill()).child(panel)))
            .child(
                div()
                    .id("main-pane-frame")
                    .debug_selector(|| "main-pane-frame".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .when(!compact_surface, |d| d.bg(pane_fill()))
                    .when(compact_surface, |d| {
                        // Keep one continuous shell tint behind all traffic
                        // lights; the content wash starts below the title bar.
                        d.relative().child(
                            div()
                                .debug_selector(|| "classic-surface-background".into())
                                .absolute()
                                .top(px(TITLE_BAR_HEIGHT))
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .bg(pane_fill()),
                        )
                    })
                    .children(tab_bar)
                    .child(card)
                    .children(footer.map(|footer| {
                        footer
                            .h(px(28.))
                            .px_3()
                            .border_t_1()
                            .border_color(crate::right_panel::stroke())
                    })),
            )
            .children(self.sidebar_resize(cx))
            .children(panel.map(|panel| div().h_full().bg(pane_fill()).child(panel)))
            .children(right_bar)
            .when(self.workspace.classic_layout && on_right, |d| {
                d.child(self.project_rail_frame(cx))
            })
            .children(left_header)
            .children(right_header)
            .when(show_navigation, |d| {
                d.child(
                    // The traffic lights, toggle, arrows and left-end controls
                    // ride above the window's top left.
                    div().absolute().top_0().left_0().children(navigation),
                )
            })
            .when_some(right_corner, |d, corner| {
                d.child(
                    // Right-end corner buttons hold the window's top-right
                    // corner, above the right panel or right sidebar.
                    div()
                        .absolute()
                        .top_0()
                        .right(px(linux_controls_room))
                        .h(px(TITLE_BAR_HEIGHT))
                        .child(corner),
                )
            });
        if spans_window {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.titlebar(window, cx))
                .child(body)
                .into_any_element()
        } else {
            body.into_any_element()
        }
    }
    /// Classic: the corner's buttons, `pr-3` from the edge.
    pub(super) fn corner_room(&self, cx: &gpui::App) -> f32 {
        let controls = self.window_controls;
        if self.workspace.classic_layout && !self.mono_active(cx) && !self.project_rail_tree_on() {
            return controls;
        }
        if self.mono_active(cx) {
            return if self.corner_tabs_shown() {
                let minimum = if self.right_panel_width() >= 312. + controls {
                    312.
                } else {
                    252.
                };
                self.right_drawn.max(minimum + controls)
            } else {
                self.right_chrome_width(cx)
            };
        }
        let buttons = self.right_chrome_width(cx);
        if self.tool_bar_shown(cx) || !self.git.read(cx).available() {
            return buttons;
        }
        let tabs = if self.corner_tabs_shown() {
            self.panel_tabs_width(PanelSide::Right, cx) + 12.
        } else {
            0.
        };
        tabs + buttons
    }
    fn corner_tabs_shown(&self) -> bool {
        self.workspace.right_panel_open && !self.settings_fill_window()
    }
    /// Shared tab header for either open tool panel (`Left` or `Right`),
    /// positioned directly over that panel's column and leaving room for any
    /// overhanging navigation or corner buttons.
    pub(super) fn panel_header(
        &self,
        side: PanelSide,
        linux_controls_room: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cols = self.window_columns_with_room(linux_controls_room, cx);
        let col = cols.panel(side);
        if col.width <= 0. {
            return None;
        }
        if side == PanelSide::Right && self.mono_active(cx) {
            let controls = self.monos.clone()?.update(cx, |m, cx| {
                m.overview_controls(
                    self.right_panel_width() >= 312. + self.window_controls,
                    window,
                    cx,
                )
            });
            return Some(
                div()
                    .id("right-panel-header")
                    .debug_selector(|| "right-panel-header".into())
                    .absolute()
                    .top_0()
                    .left(px(col.left))
                    .w(px(col.width))
                    .h(px(TITLE_BAR_HEIGHT))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .pl_1p5()
                    .pr(px((cols.right_panel_overhang - 2.).max(0.)))
                    .child(controls)
                    .into_any_element(),
            );
        }
        let extras = self.active_extra_keys(cx);
        let hidden = self.hidden_tab_keys();
        let visible_keys = self
            .workspace
            .panel_places
            .visible_tabs(side, &extras, &hidden);
        let extra_tabs = crate::code_shell::panel_tabs::tabs(cx);
        let tabs: Vec<(&'static str, &'static str, &'static str, RightTab)> = visible_keys
            .into_iter()
            .filter_map(|key| {
                let tab = tab_from_key(key, &extras)?;
                let (id, label, path) = match tab {
                    RightTab::Files => ("right-panel-explorer", "Explorer", "file-script"),
                    RightTab::Graph => ("right-panel-history", "History", "clock"),
                    RightTab::Worktrees => ("right-panel-worktrees", "Worktrees", "layers-01"),
                    RightTab::Extra(extra) => {
                        let info = extra_tabs.iter().find(|e| e.id == extra.0)?;
                        (info.id, info.title, info.icon)
                    }
                    RightTab::Changes => return None,
                };
                Some((id, label, path, tab))
            })
            .collect();
        let current = self.panel_selected_tab(side, cx);
        let reveal = match side {
            PanelSide::Left => self.left_corner_reveal.as_ref(),
            PanelSide::Right => self.corner_reveal.as_ref(),
        };
        let progress = current.and_then(|cur| reveal.and_then(|r| r.progress(cur, window, cx)));
        let count = tabs.len();
        let tabs_w = self.panel_tabs_width(side, cx);
        let (header_id, list_id, bar_id, pl, pr) = match side {
            PanelSide::Left => (
                "left-panel-header",
                "left-panel-corner-tabs",
                "left-panel-bar",
                cols.left_panel_overhang + 6.,
                6.,
            ),
            PanelSide::Right => (
                "right-panel-header",
                "right-panel-corner-tabs",
                "right-panel-bar",
                6.,
                cols.right_panel_overhang,
            ),
        };
        Some(
            div()
                .id(header_id)
                .debug_selector(move || header_id.into())
                .absolute()
                .top_0()
                .left(px(col.left))
                .w(px(col.width))
                .h(px(TITLE_BAR_HEIGHT))
                .overflow_hidden()
                .flex()
                .items_center()
                .pl(px(pl))
                .pr(px(pr))
                .when(count > 0, |d| {
                    d.child(
                        div()
                            .id(list_id)
                            .debug_selector(move || list_id.into())
                            .role(Role::TabList)
                            .aria_label("Project")
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .when(side == PanelSide::Left, |d| d.mr(px(6.)))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event, window, cx| {
                                    this.open_panel_tab_menu(side, None, event, window, cx)
                                }),
                            )
                            .children(tabs.into_iter().map(|(id, label, path, tab)| {
                                let selected = current == Some(tab);
                                let unfolded = match progress {
                                    Some((_, p)) if selected => p,
                                    Some((closing, p)) if tab == closing => 1. - p,
                                    _ if selected => 1.,
                                    _ => 0.,
                                };
                                let tab_key = tab.key().to_owned();
                                let drag_item = super::panel_places::DraggedLayoutItem::tool(
                                    tab_key.clone(),
                                    label,
                                    path,
                                );
                                tab_button(
                                    id,
                                    crate::project_tabs::TabLabel::from(label).max_width(
                                        crate::right_panel::tab_label_width(tabs_w, count),
                                    ),
                                    path,
                                    selected,
                                    false,
                                    unfolded,
                                    window,
                                )
                                .relative()
                                .child(self.layout_drag.tab_slot(side, tab.key()).probe())
                                .on_drag(drag_item, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(panel) = this.right_panel.clone() {
                                            panel.update(cx, |p, cx| p.close_extra(tab, cx));
                                        }
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event, window, cx| {
                                        this.open_panel_tab_menu(
                                            side,
                                            Some(tab_key.clone()),
                                            event,
                                            window,
                                            cx,
                                        )
                                    }),
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.open_tool(tab, true, window, cx);
                                    },
                                ))
                            })),
                    )
                })
                .child(
                    titlebar_drag_area()
                        .flex_1()
                        .min_w_0()
                        .debug_selector(move || bar_id.into())
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event, window, cx| {
                                this.open_panel_tab_menu(side, None, event, window, cx)
                            }),
                        ),
                )
                .into_any_element(),
        )
    }
    /// Classic corner buttons row (retained for inset/fallback callers).
    pub(super) fn classic_corner(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.right_corner_buttons_overlay(cx)
            .unwrap_or_else(|| div().into_any_element())
    }
    fn sidebar_contents(&self) -> AnyElement {
        // Cached paint doesn't include inherited opacity in its key. Repaint
        // during the fade, even if the clip rounds to the same pixel on
        // successive frames.
        if self.sidebar_uncached() {
            self.sidebar_frame.clone().into_any_element()
        } else {
            self.sidebar_frame
                .clone()
                .cached(
                    StyleRefinement::default()
                        .w(px(self.workspace.sidebar_width))
                        .h_full(),
                )
                .into_any_element()
        }
    }
    fn sidebar_resize(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.session_sidebar_available(cx)
            && self.workspace.sidebar_visible
            && self.sidebar_slide.is_none())
        .then(|| {
            // The classic sidebar owns its right rule; the inset workspace
            // owns the rule just beyond the sidebar's edge.
            let border = self.project_rail_drawn_width()
                + self.workspace.sidebar_width
                + if self.workspace.boxy_layout() {
                    -0.5
                } else {
                    0.5
                };
            div()
                .id("sidebar-resize")
                .absolute()
                .left(px(border - 2.))
                .w(px(4.))
                .h_full()
                .cursor(CursorStyle::ResizeLeftRight)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.resize = Some((event.position.x, this.workspace.sidebar_width));
                        cx.stop_propagation();
                    }),
                )
                .into_any_element()
        })
    }
    /// The workspace body, its error banner and the right panel beside them.
    fn workspace_content(
        &mut self,
        right_shown: bool,
        right_width: f32,
        full: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if let Some(settings) = (self.settings.as_ref()).filter(|_| self.settings_fill_window()) {
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .overflow_hidden()
                .child(settings.clone());
        }
        let panel: Option<Entity<RightPanel>> = self
            .right_panel
            .clone()
            .filter(|_| right_shown && !self.settings_fill_window());
        div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .child(self.background_card.probe())
            .child(
                div().flex_1().min_w_0().h_full().flex().flex_col().child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        // Every project lands on a blank session, as in
                        // SOCode; this is empty only while one is created.
                        .child({
                            let body = self.workspace_body(window, cx);
                            self.with_dock(body, window, cx)
                        }),
                ),
            )
            .when_some(panel, |d, panel| {
                d.child(self.right_panel_frame(panel, right_width, full, cx))
            })
    }
    /// How tall the footer row along the window's bottom is, or 0 where the
    /// body draws none (see `layout_body` and `classic_body`).
    pub(super) fn footer_height(&self, cx: &gpui::App) -> f32 {
        let classic = self.workspace.boxy_layout();
        let own_body = !self.settings_fill_window()
            && matches!(
                self.workspace.mode,
                crate::modes::AppMode::Sprint | crate::modes::AppMode::Plugin(_)
            );
        if self.browser_mode() || own_body || (classic && self.classic_surface_open(cx)) {
            0.
        } else if classic {
            // `classic_body` sets its footer to 28.
            28.
        } else {
            30.
        }
    }
    /// The usage chips with the terminal controls at the far end.
    fn footer_row(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let height = if self.workspace.boxy_layout() {
            28.
        } else {
            30.
        };
        div()
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .when(!self.workspace.boxy_layout(), |d| {
                d.overflow_hidden().bg(inset_chrome_wash())
            })
            .flex()
            .items_center()
            // In a narrow window the usage is cut off, never under the buttons.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(height))
                    .overflow_hidden()
                    .child(
                        self.usage_footer
                            .clone()
                            .cached(StyleRefinement::default().w_full().h(px(height))),
                    ),
            )
            .map(|d| {
                let harness = self.harness_updates_button(cx);
                let keep_awake = self.keep_awake_button(cx);
                let memory = self.memory_item();
                let plugins =
                    (self.workspace.preferences.footer_plugins).then(|| self.plugins_button(cx));
                let databases = self.databases_button(cx);
                let branch = self.git_branch_button(cx);
                let chips = self.code_chips(cx);
                let terminal = self.terminal_footer(cx);
                let between = !chips.is_empty() && terminal.is_some();
                d.children(harness)
                    .child(keep_awake)
                    .child(memory)
                    .children(plugins)
                    .children(databases)
                    .children(branch)
                    .children(chips)
                    .when(between, |d| {
                        d.child(
                            super::terminal_dock::footer_separator()
                                .mr(px(super::terminal_dock::FOOTER_GAP + 3.))
                                .when(!self.workspace.boxy_layout(), |d| d.mb(px(2.))),
                        )
                    })
                    .children(terminal)
            })
    }
    /// The Memory item, between Keep awake and Plugins.
    fn memory_item(&self) -> AnyElement {
        div()
            .flex_shrink_0()
            .mr(px(super::terminal_dock::FOOTER_GAP))
            .child(self.memory.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::CORNER_CONTROL_GAP;
    use super::*;
    use crate::{monos::Monos, shell::tests::window};
    use gpui::{TestAppContext, WindowHandle};
    use std::time::{Duration, Instant};

    fn mixed_window(cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Monos>, String, i64) {
        let (window, _, session) = window(cx);
        let (manager, id) = window
            .update(cx, |shell, w, cx| {
                let manager = shell.mono_manager();
                manager.update(cx, |m, cx| {
                    m.create(Vec::new(), w, cx);
                    m.dismiss_settings(w, cx);
                });
                let id = manager.read(cx).active.clone().unwrap();
                (manager, id)
            })
            .unwrap();
        cx.run_until_parked();
        (window, manager, id, session)
    }

    #[gpui::test]
    fn settings_open_a_monos_own_settings(cx: &mut TestAppContext) {
        let (window, manager, id, _) = mixed_window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(crate::settings::Section::Monos, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let settings = shell.settings.clone().unwrap();
                settings.update(cx, |_, cx| {
                    cx.emit(crate::settings::SettingsEvent::ConfigureMono(id.clone()))
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.settings.is_none());
                assert_eq!(manager.read(cx).active.as_deref(), Some(id.as_str()));
                assert!(
                    manager.update(cx, |m, cx| m.dismiss_settings(w, cx)),
                    "the Mono's settings are open"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn project_tabs_abbreviate_then_become_icons_without_losing_header_controls(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.toggle_right_panel(w, cx);
                shell.git.update(cx, |git, cx| {
                    git.stats = Some(socode_core::scm::DiffStats {
                        files: 550,
                        additions: 246_137,
                        deletions: 11_081,
                    });
                    cx.notify();
                });
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        // Classic, the only layout, has the boxy frame's panel buttons.
        for boxy in [true] {
            let selectors = if boxy {
                ["right-panel-explorer", "right-panel-history"]
            } else {
                ["right-panel-tab-Explorer", "right-panel-tab-History"]
            };
            let label_selector = Box::leak(format!("{}-label", selectors[1]).into_boxed_str());
            let mut full_label_width = None;
            for width in [420., 320., 270., 260., 220., 420.] {
                window
                    .update(visual, |shell, _, cx| {
                        shell.workspace.new_layout_boxy = boxy;
                        shell.workspace.right_panel_width = width;
                        shell
                            .right_panel
                            .as_ref()
                            .unwrap()
                            .update(cx, |panel, cx| panel.select(RightTab::Graph, cx));
                        shell.invalidate_chrome(cx);
                        cx.notify();
                    })
                    .unwrap();
                visual.run_until_parked();
                visual.refresh().unwrap();
                let tabs = selectors.map(|selector| visual.debug_bounds(selector).unwrap());
                let stats = visual.debug_bounds("project-diff-stat").unwrap();
                let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
                let search = visual.debug_bounds("titlebar-file-search").unwrap();
                assert!(tabs[0].right() <= tabs[1].left());
                assert!(tabs[1].right() <= stats.left());
                assert!(stats.right() <= search.left());
                assert!(search.right() <= toggle.left());
                assert_eq!(search.left() - stats.right(), px(CORNER_CONTROL_GAP));
                assert_eq!(toggle.left() - search.right(), px(CORNER_CONTROL_GAP));
                assert_eq!(toggle.size.width, px(24.));
                if width == 420. {
                    let label = visual.debug_bounds(label_selector).unwrap();
                    if let Some(full_width) = full_label_width {
                        assert_eq!(label.size.width, full_width);
                    }
                    full_label_width = Some(label.size.width);
                } else if width == 320. {
                    let label = visual.debug_bounds(label_selector).unwrap();
                    assert!(label.size.width > px(0.));
                    assert!(label.size.width < full_label_width.unwrap());
                } else {
                    assert!(visual.debug_bounds(label_selector).is_none());
                    assert!(tabs.iter().all(|tab| tab.size.width == px(26.)));
                    // The icon keeps its action after the label disappears.
                    visual.simulate_click(tabs[0].center(), Default::default());
                    visual.run_until_parked();
                    window
                        .update(visual, |shell, _, cx| {
                            assert_eq!(
                                shell.right_panel.as_ref().unwrap().read(cx).tab(),
                                RightTab::Files
                            )
                        })
                        .unwrap();
                }
            }
        }
    }

    #[gpui::test]
    fn the_diff_stat_opens_changes_and_closes_it_on_the_next_click(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let click = |visual: &mut gpui::VisualTestContext| {
            visual.refresh().unwrap();
            let stat = visual.debug_bounds("project-diff-stat").unwrap();
            visual.simulate_click(stat.center(), Default::default());
            visual.run_until_parked();
        };
        let state = |visual: &mut gpui::VisualTestContext| {
            window
                .update(visual, |shell, _, cx| {
                    (
                        shell.workspace.right_panel_open,
                        shell.right_panel.as_ref().map(|p| p.read(cx).tab()),
                    )
                })
                .unwrap()
        };
        assert!(!state(visual).0);
        click(visual);
        assert_eq!(state(visual), (true, Some(RightTab::Changes)));
        click(visual);
        assert!(!state(visual).0, "the second click closes the pane");
        click(visual);
        assert_eq!(state(visual), (true, Some(RightTab::Changes)));
        // On another tab the click shows Changes instead of closing the pane.
        window
            .update(visual, |shell, _, cx| {
                shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .update(cx, |panel, cx| panel.select(RightTab::Files, cx));
                shell.invalidate_chrome(cx);
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        click(visual);
        assert_eq!(state(visual), (true, Some(RightTab::Changes)));
    }

    #[gpui::test]
    fn right_sidebar_width_and_visibility_follow_both_tab_types_and_layouts(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, manager, mono, session) = mixed_window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        // Classic is the only layout.
        for classic in [true] {
            window
                .update(visual, |shell, _, cx| {
                    shell.workspace.classic_layout = classic;
                    assert!(
                        !shell.workspace.right_panel_open,
                        "opening a Mono respects the session's closed sidebar"
                    );
                    cx.notify();
                })
                .unwrap();
            visual.run_until_parked();
            assert!(visual.debug_bounds("right-panel-frame").is_none());
            // A Mono is a tab in both layouts: the corner's toggle opens
            // its overview.
            let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
            visual.simulate_click(toggle.center(), Default::default());
            visual.run_until_parked();
            assert!(visual.debug_bounds("mono-overview-panel").is_some());
            let frame = visual.debug_bounds("right-panel-frame").unwrap();
            let bounds = visual.debug_bounds("right-panel-resize").unwrap();
            assert_eq!(bounds.size.width, px(6.));
            assert!((bounds.center().x - frame.left() - px(0.5)).abs() <= px(0.5));
            // Both halves of the transparent grab area must receive presses,
            // including the half outside the panel's clipped contents.
            for x in [bounds.left() + px(0.5), bounds.right() - px(0.5)] {
                let point = gpui::point(x, bounds.center().y);
                visual.simulate_mouse_down(point, MouseButton::Left, Default::default());
                window
                    .update(visual, |shell, _, _| assert!(shell.right_resize.is_some()))
                    .unwrap();
                visual.simulate_mouse_up(point, MouseButton::Left, Default::default());
                visual.run_until_parked();
            }
            let handle = visual.debug_bounds("right-panel-resize").unwrap().center();
            let end = handle - gpui::point(px(30.), px(0.));
            visual.simulate_mouse_down(handle, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
            visual.run_until_parked();
            let expanded = window
                .update(visual, |shell, _, _| shell.workspace.right_panel_width)
                .unwrap();
            let handle = visual.debug_bounds("right-panel-resize").unwrap().center();
            let end = handle + gpui::point(px(30.), px(0.));
            visual.simulate_mouse_down(handle, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            // The pointer is now over a Mono detail layer that occludes mouse
            // events. Shrinking and releasing must still reach the shell.
            window
                .update(visual, |shell, _, _| {
                    assert_eq!(shell.workspace.right_panel_width, expanded - 30.);
                })
                .unwrap();
            visual.simulate_mouse_up(
                end + gpui::point(px(20.), px(0.)),
                MouseButton::Left,
                Default::default(),
            );
            visual.run_until_parked();
            let mono_bounds = visual.debug_bounds("right-panel-frame").unwrap();
            let width = window
                .update(visual, |shell, w, cx| {
                    assert!(shell.right_resize.is_none());
                    let width = shell.workspace.right_panel_width;
                    assert_eq!(mono_bounds.size.width, px(width));
                    shell.open(session, w, cx);
                    width
                })
                .unwrap();
            visual.run_until_parked();
            // The tree's Classic layout keeps the panel's column for the
            // session's tools.
            let frame = visual.debug_bounds("right-panel-frame").unwrap();
            assert_eq!(frame.left(), mono_bounds.left());
            assert_eq!(frame.size.width, mono_bounds.size.width);
            assert_eq!(frame.bottom(), mono_bounds.bottom());
            assert!(visual.debug_bounds("mono-overview-panel").is_none());
            let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
            visual.simulate_click(toggle.center(), Default::default());
            visual.run_until_parked();
            window
                .update(visual, |_, w, cx| {
                    manager.update(cx, |m, cx| m.open(&mono, w, cx))
                })
                .unwrap();
            visual.run_until_parked();
            assert!(visual.debug_bounds("right-panel-frame").is_none());
            window
                .update(visual, |shell, _, _| {
                    assert_eq!(shell.workspace.right_panel_width, width);
                    let saved = crate::runtime::locked(&shell.store)
                        .unwrap()
                        .ui_state()
                        .unwrap()
                        .unwrap();
                    let saved: crate::workspace::Workspace = serde_json::from_str(&saved).unwrap();
                    assert_eq!(saved.right_panel_width, width);
                    assert!(!saved.right_panel_open);
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn switching_tabs_keeps_the_same_sidebar_spring_and_clipped_contents(cx: &mut TestAppContext) {
        let (window, manager, mono, session) = mixed_window(cx);
        cx.update(|cx| cx.set_reduce_motion(false));
        window
            .update(cx, |shell, w, cx| shell.toggle_right_panel(w, cx))
            .unwrap();
        for ms in [35, 70, 110] {
            window
                .update(cx, |shell, w, cx| {
                    let slide = shell.right_slide.as_ref().unwrap();
                    slide.elapsed(Duration::from_millis(ms));
                    let now = Instant::now();
                    let before = slide.at(now);
                    if shell.mono_active(cx) {
                        shell.open(session, w, cx);
                    } else {
                        manager.update(cx, |m, cx| m.open(&mono, w, cx));
                    }
                    assert_eq!(
                        shell.right_slide.as_ref().unwrap().at(now),
                        before,
                        "tab switches preserve the spring's position and velocity"
                    );
                    assert!(shell.workspace.right_panel_open);
                    cx.notify();
                })
                .unwrap();
            cx.update_window(window.into(), |_, w, cx| {
                w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
            })
            .unwrap();
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            let frame = visual.debug_bounds("right-panel-frame").unwrap();
            let content = visual.debug_bounds("right-panel-content").unwrap();
            let width = window
                .update(visual, |shell, _, _| shell.workspace.right_panel_width)
                .unwrap();
            assert!(frame.size.width > px(0.) && frame.size.width < px(width));
            assert_eq!(content.size.width, px(width - 1.));
        }
        window
            .update(cx, |shell, w, cx| {
                shell.toggle_right_panel(w, cx);
                assert!(!shell.workspace.right_panel_open);
                assert_eq!(shell.right_slide.as_ref().unwrap().to, 0.);
                shell
                    .right_slide
                    .as_ref()
                    .unwrap()
                    .elapsed(Duration::from_millis(45));
                shell.open(session, w, cx);
                shell.toggle_right_panel(w, cx);
                assert!(shell.workspace.right_panel_open);
                assert_eq!(
                    shell.right_slide.as_ref().unwrap().to,
                    shell.workspace.right_panel_width
                );
                manager.update(cx, |m, cx| m.open(&mono, w, cx));
                shell
                    .right_slide
                    .as_ref()
                    .unwrap()
                    .elapsed(Duration::from_secs(1));
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| assert!(shell.right_slide.is_none()))
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        assert_eq!(
            visual.debug_bounds("right-panel-frame").unwrap().size.width,
            px(window
                .update(visual, |shell, _, _| shell.workspace.right_panel_width)
                .unwrap())
        );
        assert!(visual.debug_bounds("mono-overview-panel").is_some());
    }

    #[gpui::test]
    fn corner_controls_show_tooltips_and_keep_clicking(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.refresh().unwrap();

        let hover = |visual: &mut gpui::VisualTestContext, position: gpui::Point<gpui::Pixels>| {
            visual.simulate_mouse_move(position, None, gpui::Modifiers::default());
            visual.executor().advance_clock(Duration::from_secs(2));
            visual.run_until_parked();
            visual.refresh().unwrap();
        };
        let expect_tip = |visual: &mut gpui::VisualTestContext, selector: &'static str| {
            let empty = visual.debug_bounds("main-pane-frame").unwrap().center();
            hover(visual, empty);
            assert!(
                visual.debug_bounds("theme-tip").is_none(),
                "tooltip should clear before hovering {selector}"
            );
            let bounds = visual.debug_bounds(selector).expect(selector);
            hover(visual, bounds.center());
            visual
                .debug_bounds("theme-tip")
                .unwrap_or_else(|| panic!("hovering {selector} should show a tooltip"))
        };

        // Panel closed without uncommitted changes.
        window
            .update(visual, |shell, _, cx| {
                assert!(!shell.workspace.right_panel_open);
                shell.git.update(cx, |git, cx| {
                    git.stats = Some(socode_core::scm::DiffStats {
                        files: 0,
                        additions: 0,
                        deletions: 0,
                    });
                    cx.notify();
                });
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        expect_tip(visual, "project-diff-stat");
        let plain_toggle_tip = expect_tip(visual, "toggle-right-panel");

        // Panel closed with uncommitted changes (the toggle carries the dot).
        window
            .update(visual, |shell, _, cx| {
                shell.git.update(cx, |git, cx| {
                    git.stats = Some(socode_core::scm::DiffStats {
                        files: 3,
                        additions: 50,
                        deletions: 0,
                    });
                    cx.notify();
                });
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        expect_tip(visual, "project-diff-stat");
        let dot_toggle_tip = expect_tip(visual, "toggle-right-panel");
        assert!(
            dot_toggle_tip.size.width > plain_toggle_tip.size.width,
            "the toggle tooltip with the changes dot should use the longer dot label"
        );

        // Classic corner with the panel open: both selected and unselected tabs
        // plus the diff stat, search button and panel toggle show tooltips.
        window
            .update(visual, |shell, w, cx| {
                shell.workspace.right_panel_width = 420.;
                shell.toggle_right_panel(w, cx);
                shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .update(cx, |panel, cx| panel.select(RightTab::Files, cx));
                shell.invalidate_chrome(cx);
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        for selector in [
            "right-panel-explorer",
            "right-panel-history",
            "right-panel-worktrees",
            "project-diff-stat",
            "titlebar-file-search",
        ] {
            expect_tip(visual, selector);
        }
        let open_toggle_tip = expect_tip(visual, "toggle-right-panel");
        assert_eq!(
            open_toggle_tip.size.width, plain_toggle_tip.size.width,
            "with the panel open the toggle hides the dot and uses the plain label"
        );

        // Clicking a tab after showing its tooltip still selects it.
        expect_tip(visual, "right-panel-history");
        let history = visual.debug_bounds("right-panel-history").unwrap();
        visual.simulate_click(history.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert_eq!(
                    shell.right_panel.as_ref().unwrap().read(cx).tab(),
                    RightTab::Graph
                );
            })
            .unwrap();

        // Clicking the toggle after showing its tooltip still closes the panel.
        expect_tip(visual, "toggle-right-panel");
        let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
        visual.simulate_click(toggle.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(!shell.workspace.right_panel_open);
            })
            .unwrap();
    }
}
