// Settings → Appearance → Tool window bar: the right panel's tools and the
// terminal dock as icons on a bar at the window's right edge.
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
            && !self.session_panel_on()
            && !self.settings_fill_window()
            && !self.workspace.in_chats()
            && !self.mono_active(cx)
            && self.git.read(cx).available()
            && (!self.workspace.classic_layout || self.project_rail_tree_on())
    }
    pub(super) fn tool_bar_width(&self, cx: &App) -> f32 {
        if self.tool_bar_shown(cx) { WIDTH } else { 0. }
    }
    /// Opens the tool's pane, or closes the panel when it already shows it.
    fn toggle_tool(&mut self, tab: RightTab, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_right_panel(window, cx);
        let Some(panel) = self.right_panel.clone() else {
            return;
        };
        if self.tool_in_front(tab, cx) {
            self.set_right_panel_open(false, window, cx);
        } else {
            panel.update(cx, |panel, cx| panel.select(tab, cx));
            self.set_right_panel_open(true, window, cx);
            panel.update(cx, |panel, cx| panel.focus_pane(window, cx));
        }
        self.invalidate_chrome(cx);
        cx.notify();
    }
    /// Every tool the bar can show, in its order, by key: the built-in
    /// tabs, the ones features are showing, Changes and the terminal.
    pub(super) fn tools(
        &self,
        cx: &App,
    ) -> Vec<(&'static str, &'static str, &'static str, Option<RightTab>)> {
        let mut tools = vec![
            ("files", "Explorer", "file-script", Some(RightTab::Files)),
            ("graph", "History", "clock", Some(RightTab::Graph)),
            (
                "worktrees",
                "Worktrees",
                "layers-01",
                Some(RightTab::Worktrees),
            ),
        ];
        if let Some(panel) = &self.right_panel {
            let extras = panel.read(cx).extra_tabs();
            tools.extend(
                extras
                    .into_iter()
                    .map(|(id, label, path, tab)| (id, label, path, Some(tab))),
            );
        }
        tools.push(("changes", "Changes", "git-branch", Some(RightTab::Changes)));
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
            let at = items.len() - 2;
            items.insert(
                at,
                MenuAction::new(crate::scratches::TAB, "Scratches")
                    .icon("pencil-edit")
                    .checked(false)
                    .into(),
            );
        }
        items
    }
    pub(super) fn run_tool_bar_menu(&mut self, key: &str, cx: &mut Context<Self>) {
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
        let current = (self.right_panel.as_ref())
            .map_or(self.workspace.right_panel_tab, |p| p.read(cx).tab());
        let open = self.workspace.right_panel_open;
        let changes = self.git.read(cx).has_changes();
        let hidden = self.workspace.preferences.tool_bar_hidden.clone();
        let mut tools = Vec::new();
        let mut terminal = None;
        for (key, label, path, tab) in self.tools(cx) {
            if hidden.iter().any(|h| h == key) {
                continue;
            }
            let id = SharedString::from(format!("tool-bar-{key}"));
            match tab {
                Some(tab) => tools.push(
                    button(
                        id,
                        label,
                        path,
                        open && tab == current,
                        tab == RightTab::Changes && changes,
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_tool(tab, window, cx)),
                    ),
                ),
                None => {
                    terminal = Some(button(id, label, path, self.dock_open(), false).on_click(
                        cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)),
                    ))
                }
            }
        }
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
    use crate::shell::{STRIP_TRAIL, tests::window};

    #[gpui::test]
    fn the_strip_ends_at_the_bar(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, a, b) = window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        // The room after the strip's last button.
        let room = |visual: &mut gpui::VisualTestContext| {
            visual.run_until_parked();
            visual.refresh().unwrap();
            let (strip, more) = [a, b]
                .into_iter()
                .find_map(|tab| {
                    let name = |part: &str| &*Box::leak(format!("{part}-{tab}").into_boxed_str());
                    visual
                        .debug_bounds(name("group-strip"))
                        .zip(visual.debug_bounds(name("group-more")))
                })
                .expect("the strip is drawn");
            strip.right() - more.right()
        };
        for boxy in [false, true] {
            window
                .update(visual, |shell, _, cx| {
                    shell.workspace.new_layout_boxy = boxy;
                    shell.workspace.preferences.tool_window_bar = false;
                    shell.layout_changed(cx);
                })
                .unwrap();
            assert!(room(visual) > px(STRIP_TRAIL), "the corner's buttons");
            for open in [false, true] {
                window
                    .update(visual, |shell, window, cx| {
                        shell.workspace.preferences.tool_window_bar = true;
                        shell.set_right_panel_open(open, window, cx);
                        shell.layout_changed(cx);
                    })
                    .unwrap();
                assert_eq!(room(visual), px(STRIP_TRAIL), "boxy {boxy}, panel {open}");
            }
            window
                .update(visual, |shell, window, cx| {
                    shell.set_right_panel_open(false, window, cx)
                })
                .unwrap();
        }
    }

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
                .update(visual, |shell, _, cx| {
                    let items = shell.tool_bar_menu(cx).len();
                    shell.run_tool_bar_menu("graph", cx);
                    assert_eq!(shell.tool_bar_menu(cx).len(), items);
                })
                .unwrap();
            visual.run_until_parked();
            visual.refresh().unwrap();
            assert!(visual.debug_bounds("tool-bar-graph").is_none());
            window
                .update(visual, |shell, _, cx| shell.run_tool_bar_menu("graph", cx))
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
