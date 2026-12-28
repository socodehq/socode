// Settings > Appearance > Tool window bar: a single 36px icon bar at the
// panel's outer edge (inside the sidebar when the sidebar sits on the right)
// showing the tools currently in the panel and the terminal icon at its foot.
use super::panel_places::{RailSection, ToolHost, app_from_key, app_icon, tab_from_key};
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
            && !self.mono_active(cx)
            && (self.tools_usable(cx) || self.panel_has_tools(cx))
            && (!self.workspace.classic_layout || self.project_rail_tree_on())
    }

    pub(super) fn tool_bar_width(&self, cx: &App) -> f32 {
        if self.tool_bar_shown(cx) { WIDTH } else { 0. }
    }

    /// Opens the tool's pane in the panel, or closes the panel when it already
    /// shows it.
    fn toggle_tool(&mut self, tab: RightTab, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tool_panel(tab, true, window, cx);
    }

    /// Every tool and sidebar section placed in the panel, in order, with its
    /// key, label, icon and `RightTab`. Tools moved to the sidebar have their
    /// tab there and no icon in the bar. Without tools (Chats, a folder without
    /// Git) only the sections are left.
    pub(super) fn tools_in_panel(
        &self,
        cx: &App,
    ) -> Vec<(&'static str, &'static str, &'static str, RightTab)> {
        self.host_items(ToolHost::Panel, cx)
    }

    /// The same for any host.
    pub(super) fn host_items(
        &self,
        host: ToolHost,
        cx: &App,
    ) -> Vec<(&'static str, &'static str, &'static str, RightTab)> {
        let extras = self.active_extra_keys(cx);
        let extra_tabs = crate::code_shell::panel_tabs::tabs(cx);
        let tools_usable = self.tools_usable(cx);
        self.workspace
            .panel_places
            .tools_in(host, &extras)
            .into_iter()
            .filter_map(|key| {
                let tab = tab_from_key(key, &extras)?;
                if let Some(section) = RailSection::from_tab(tab) {
                    return Some((section.key(), section.label(), section.icon(), tab));
                }
                if let Some(view) = app_from_key(key) {
                    return Some((tab.key(), view.label(), app_icon(view), tab));
                }
                if !tools_usable {
                    return None;
                }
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

    /// Whether an item's icon or tab has a dot: changed files, new Inbox items.
    pub(super) fn item_dot(&self, tab: RightTab, changes: bool, cx: &App) -> bool {
        match tab {
            RightTab::Changes => changes,
            tab => app_from_key(tab.key()).is_some_and(|view| self.app_unread(view, cx)),
        }
    }

    /// Visible tool keys currently drawn in the icon bar, in order. Shared by
    /// rendering, drop hit-testing (`icon_bar_insert_point`) and `move_tool`
    /// so insertion indices always match the visible icons.
    pub(super) fn visible_bar_tool_keys(&self, cx: &App) -> Vec<&'static str> {
        let hidden = &self.workspace.preferences.tool_bar_hidden;
        self.tools_in_panel(cx)
            .into_iter()
            .map(|(k, ..)| k)
            .filter(|k| !hidden.iter().any(|h| h == k))
            .collect()
    }

    /// Every tool the bar can show (tools currently in the panel) plus the
    /// terminal.
    fn tools(&self, cx: &App) -> Vec<(&'static str, &'static str, &'static str, Option<RightTab>)> {
        let mut tools: Vec<_> = self
            .tools_in_panel(cx)
            .into_iter()
            .map(|(k, label, path, tab)| (k, label, path, Some(tab)))
            .collect();
        if self.tools_usable(cx) {
            tools.push(("terminal", "Terminal", "terminal", None));
        }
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

    pub(super) fn tool_bar_item_menu(&self, cx: &App) -> Vec<MenuItem> {
        let mut items = super::move_items(ToolHost::Panel);
        items.push(MenuItem::Separator);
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
        if !self.tool_bar_shown(cx) {
            return None;
        }
        let changes = self.git.read(cx).has_changes();
        let hidden = self.workspace.preferences.tool_bar_hidden.clone();
        let mut tools = Vec::new();
        for (key, label, path, tab) in self.tools_in_panel(cx) {
            if hidden.iter().any(|h| h == key) {
                continue;
            }
            let id = SharedString::from(format!("tool-bar-{key}"));
            let active = self.tool_is_open(tab, cx);
            let key_owned = key.to_owned();
            let drag_item = super::panel_places::DraggedLayoutItem::panel_item(tab, label, path);
            tools.push(
                button(id, label, path, active, self.item_dot(tab, changes, cx))
                    .relative()
                    .child(self.layout_drag.bar_icon_slot(key).probe())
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
        let terminal =
            (self.tools_usable(cx) && !hidden.iter().any(|h| h == "terminal")).then(|| {
                button(
                    SharedString::from("tool-bar-terminal"),
                    "Terminal",
                    "terminal",
                    self.dock_open(),
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)))
            });
        let boxy = self.workspace.boxy_layout();
        Some(
            div()
                .id("tool-window-bar")
                .debug_selector(|| "tool-window-bar".into())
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
                            .border_l_1()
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
