// Settings → Appearance → Tool window bar: each side that holds tools or the
// terminal's icon has its own 36px icon bar at its panel's outer edge, inside
// the sidebar on either side.
use super::panel_places::{PanelSide, tab_from_key};
use super::{MenuTarget, Shell};
use crate::{
    popover::{Anchor, MenuAction, MenuItem},
    right_panel::RightTab,
    theme::*,
};
use gpui::{
    AnyElement, App, Context, MouseButton, MouseDownEvent, Role, SharedString, Window, div,
    prelude::*, px,
};

pub(super) const WIDTH: f32 = 36.;

fn button(
    id: SharedString,
    label: &'static str,
    path: &'static str,
    active: bool,
    dot: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(Role::Button)
        .aria_label(label)
        .aria_toggled(if active {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tooltip(tip(label))
        .cursor_pointer()
        .size(px(28.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_color(content(if active { 1. } else { 0.5 }))
        .when(active, |d| d.bg(content(0.1)))
        .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
        .child(
            div()
                .relative()
                .size(px(16.))
                .child(icon(path, 16.))
                .when(dot, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-2.))
                            .right(px(-2.))
                            .size(px(6.))
                            .rounded_full()
                            .bg(accent_color()),
                    )
                }),
        )
}

impl Shell {
    pub(super) fn tool_bar_shown(&self, cx: &App) -> bool {
        self.workspace.preferences.tool_window_bar
            && !self.settings_fill_window()
            && !self.workspace.in_chats()
            && !self.mono_active(cx)
            && self.git.read(cx).available()
            && (!self.workspace.classic_layout || self.project_rail_tree_on())
    }

    pub(super) fn tool_bar_side_shown(&self, side: PanelSide, cx: &App) -> bool {
        if !self.tool_bar_shown(cx) {
            return false;
        }
        let hidden = &self.workspace.preferences.tool_bar_hidden;
        let has_tool = self
            .tools_on_side(side, cx)
            .iter()
            .any(|(key, ..)| !hidden.iter().any(|h| h == key));
        let has_terminal = self.workspace.panel_places.terminal_bar_side() == side
            && !hidden.iter().any(|h| h == "terminal");
        has_tool || has_terminal
    }

    pub(super) fn tool_bar_side_width(&self, side: PanelSide, cx: &App) -> f32 {
        if self.tool_bar_side_shown(side, cx) {
            WIDTH
        } else {
            0.
        }
    }

    /// Opens the tool's pane on whichever side holds it, or closes that panel
    /// when it already shows it.
    fn toggle_tool(&mut self, tab: RightTab, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tool_panel(tab, true, window, cx);
    }

    /// Every tool placed on `side`, in order, with its key, label, icon and
    /// `RightTab`.
    pub(super) fn tools_on_side(
        &self,
        side: PanelSide,
        cx: &App,
    ) -> Vec<(&'static str, &'static str, &'static str, RightTab)> {
        let extras = self.active_extra_keys(cx);
        let extra_tabs = crate::code_shell::panel_tabs::tabs(cx);
        self.workspace
            .panel_places
            .tools_on(side, &extras)
            .into_iter()
            .filter_map(|key| {
                let tab = tab_from_key(key, &extras)?;
                let (k, label, path) = match tab {
                    RightTab::Files => ("files", "Explorer", "file-script"),
                    RightTab::Graph => ("graph", "History", "clock"),
                    RightTab::Worktrees => ("worktrees", "Worktrees", "layers-01"),
                    RightTab::Changes => ("changes", "Changes", "git-branch"),
                    RightTab::Extra(extra) => {
                        let info = extra_tabs.iter().find(|e| e.id == extra.0)?;
                        (info.id, info.title, info.icon)
                    }
                };
                Some((k, label, path, tab))
            })
            .collect()
    }

    /// Every tool the bars can show, across both sides, plus the terminal.
    fn tools(&self, cx: &App) -> Vec<(&'static str, &'static str, &'static str, Option<RightTab>)> {
        let mut tools: Vec<_> = self
            .tools_on_side(PanelSide::Left, cx)
            .into_iter()
            .chain(self.tools_on_side(PanelSide::Right, cx))
            .map(|(k, label, path, tab)| (k, label, path, Some(tab)))
            .collect();
        tools.push(("terminal", "Terminal", "terminal", None));
        tools
    }

    pub(super) fn tool_bar_menu(&self, cx: &App) -> Vec<MenuItem> {
        let hidden = &self.workspace.preferences.tool_bar_hidden;
        let mut items: Vec<MenuItem> = (self.tools(cx).into_iter())
            .map(|(key, label, path, _)| {
                MenuAction::new(key, label)
                    .icon(path)
                    .checked(!hidden.iter().any(|h| h == key))
                    .into()
            })
            .collect();
        // Scratches joins the panel, and with it the bar, only when asked.
        if crate::scratches::tab_shown(cx) == Some(false) {
            let at = items.len().saturating_sub(2);
            items.insert(
                at,
                MenuAction::new(crate::scratches::TAB, "Scratches")
                    .icon("pencil-edit")
                    .checked(false)
                    .into(),
            );
        }
        items.push(MenuItem::Separator);
        items.push(
            MenuAction::new("reset-panel-layout", "Reset Panel Layout")
                .icon("undo")
                .into(),
        );
        items
    }

    pub(super) fn tool_bar_item_menu(&self, key: &str, cx: &App) -> Vec<MenuItem> {
        let side = self.workspace.panel_places.side_of(key);
        let (label, glyph) = match side.other() {
            PanelSide::Left => ("Move to Left Panel", "panel-left"),
            PanelSide::Right => ("Move to Right Panel", "panel-right"),
        };
        let mut items = vec![
            MenuAction::new("move-tool", label).icon(glyph).into(),
            MenuItem::Separator,
        ];
        items.extend(self.tool_bar_menu(cx));
        items
    }

    pub(super) fn tool_bar_terminal_menu(&self, cx: &App) -> Vec<MenuItem> {
        let side = self.workspace.panel_places.terminal_bar_side();
        let (label, glyph) = match side.other() {
            PanelSide::Left => ("Move to the Left", "panel-left"),
            PanelSide::Right => ("Move to the Right", "panel-right"),
        };
        let mut items = vec![
            MenuAction::new("move-terminal-icon", label)
                .icon(glyph)
                .into(),
            MenuItem::Separator,
        ];
        items.extend(self.tool_bar_menu(cx));
        items
    }

    pub(super) fn run_tool_bar_menu(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key == "reset-panel-layout" {
            self.reset_panel_layout(window, cx);
            return;
        }
        let hidden = &mut self.workspace.preferences.tool_bar_hidden;
        if key == crate::scratches::TAB && crate::scratches::tab_shown(cx) == Some(false) {
            hidden.retain(|h| h != key);
            cx.defer(|cx| crate::scratches::set_tab_shown(true, cx));
        } else if let Some(ix) = hidden.iter().position(|h| h == key) {
            hidden.remove(ix);
        } else {
            hidden.push(key.to_owned());
        }
        self.persist(cx);
        self.invalidate_chrome(cx);
        cx.notify();
    }

    pub(super) fn tool_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.tool_bar_for(PanelSide::Right, cx)
    }

    pub(super) fn tool_bar_for(
        &mut self,
        side: PanelSide,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.tool_bar_side_shown(side, cx) {
            return None;
        }
        let changes = self.git.read(cx).has_changes();
        let hidden = self.workspace.preferences.tool_bar_hidden.clone();
        let mut tools = Vec::new();
        for (key, label, path, tab) in self.tools_on_side(side, cx) {
            if hidden.iter().any(|h| h == key) {
                continue;
            }
            let id = SharedString::from(format!("tool-bar-{key}"));
            let active = self.tool_is_open(tab, cx);
            let key_owned = key.to_owned();
            let drag_item = super::panel_places::DraggedLayoutItem::tool(key, label, path);
            tools.push(
                button(id, label, path, active, tab == RightTab::Changes && changes)
                    .relative()
                    .child(self.layout_drag.bar_icon_slot(side, key).probe())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_drag(drag_item, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            this.open_menu(
                                MenuTarget::ToolBarItem(key_owned.clone()),
                                Anchor::Point(event.position),
                                window,
                                cx,
                            )
                        }),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_tool(tab, window, cx)),
                    ),
            );
        }
        let terminal = (self.workspace.panel_places.terminal_bar_side() == side
            && !hidden.iter().any(|h| h == "terminal"))
        .then(|| {
            button(
                SharedString::from("tool-bar-terminal"),
                "Terminal",
                "terminal",
                self.dock_open(),
                false,
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_drag(
                super::panel_places::DraggedLayoutItem::terminal_icon(),
                |dragged, _, _, cx| cx.new(|_| dragged.clone()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.open_menu(
                        MenuTarget::ToolBarTerminal,
                        Anchor::Point(event.position),
                        window,
                        cx,
                    )
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)))
        });
        let boxy = self.workspace.boxy_layout();
        let bar_id = match side {
            PanelSide::Left => "tool-window-bar-left",
            PanelSide::Right => "tool-window-bar",
        };
        Some(
            div()
                .id(bar_id)
                .debug_selector(move || bar_id.into())
                .role(Role::Toolbar)
                .aria_label("Tool windows")
                .w(px(WIDTH))
                .h_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .py_1p5()
                .map(|d| {
                    if boxy {
                        // The title bar's corner floats over its top.
                        d.pt(px(TITLE_BAR_HEIGHT + 6.))
                            .bg(pane_fill())
                            .map(|d| match side {
                                PanelSide::Left => d.border_r_1(),
                                PanelSide::Right => d.border_l_1(),
                            })
                            .border_color(crate::right_panel::stroke())
                    } else {
                        d.bg(inset_chrome_wash())
                    }
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        // The press must not move the focus the menu takes.
                        window.prevent_default();
                        cx.stop_propagation();
                        this.open_menu(
                            MenuTarget::ToolBar,
                            Anchor::Point(event.position),
                            window,
                            cx,
                        )
                    }),
                )
                .children(tools)
                .child(div().flex_1())
                .children(terminal)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::window;

    #[gpui::test]
    fn the_bar_replaces_the_corner_tabs_and_toggles_tools_and_the_terminal(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for boxy in [false, true] {
            window
                .update(visual, |shell, _, cx| {
                    shell.workspace.new_layout_boxy = boxy;
                    shell.workspace.preferences.tool_window_bar = true;
                    shell.layout_changed(cx);
                })
                .unwrap();
            visual.run_until_parked();
            let click = |visual: &mut gpui::VisualTestContext, selector: &'static str| {
                visual.refresh().unwrap();
                let bounds = visual.debug_bounds(selector).unwrap();
                visual.simulate_click(bounds.center(), Default::default());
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
            click(visual, "tool-bar-graph");
            assert_eq!(state(visual), (true, Some(RightTab::Graph)));
            for gone in [
                "project-diff-stat",
                "toggle-right-panel",
                "right-panel-explorer",
            ] {
                assert!(visual.debug_bounds(gone).is_none(), "{gone}");
            }
            let search = visual.debug_bounds("titlebar-file-search").unwrap();
            let bar = visual.debug_bounds("tool-bar-files").unwrap();
            assert!((search.center().x - bar.center().x).abs() <= px(1.));
            window
                .update(visual, |shell, w, cx| {
                    let items = shell.tool_bar_menu(cx).len();
                    shell.run_tool_bar_menu("graph", w, cx);
                    assert_eq!(shell.tool_bar_menu(cx).len(), items);
                })
                .unwrap();
            visual.run_until_parked();
            visual.refresh().unwrap();
            assert!(visual.debug_bounds("tool-bar-graph").is_none());
            window
                .update(visual, |shell, w, cx| {
                    shell.run_tool_bar_menu("graph", w, cx)
                })
                .unwrap();
            visual.run_until_parked();
            click(visual, "tool-bar-changes");
            assert_eq!(state(visual), (true, Some(RightTab::Changes)));
            click(visual, "tool-bar-changes");
            assert!(!state(visual).0, "a second click closes the panel");
            click(visual, "tool-bar-terminal");
            assert!(
                window
                    .update(visual, |shell, _, _| shell.dock_open())
                    .unwrap()
            );
            click(visual, "tool-bar-terminal");
            assert!(
                !window
                    .update(visual, |shell, _, _| shell.dock_open())
                    .unwrap()
            );
        }
    }
}
