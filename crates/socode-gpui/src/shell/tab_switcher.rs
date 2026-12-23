//! The recent tabs list (docs/native/tab-groups.md): ctrl-tab opens it over
//! the focused group, each further press moves the highlight, and letting
//! the modifier go shows the highlighted tab.
use super::*;
use gpui::Modifiers;

const WIDTH: f32 = 340.;
const ROW_HEIGHT: f32 = 32.;

pub(super) struct TabSwitcher {
    /// The focused group's tabs, most recently shown first.
    tabs: Vec<i64>,
    selected: usize,
    scroll: ScrollHandle,
}

/// A shortcut's modifier is down. Shift alone only reverses the direction.
fn held(modifiers: &Modifiers) -> bool {
    modifiers.control || modifiers.alt || modifiers.platform
}

impl Shell {
    /// Tab: Cycle Next / Previous.
    pub(super) fn switch_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(switcher) = &mut self.tab_switcher {
            let count = switcher.tabs.len() as isize;
            switcher.selected = (switcher.selected as isize + step).rem_euclid(count) as usize;
            switcher.scroll.scroll_to_item(switcher.selected);
            cx.notify();
            return;
        }
        // Letting the modifier go closes the list. Where the window would
        // not see that (a native view has the keyboard, or no key is held),
        // nothing would: step through the strip instead.
        let closes = !self.native_shortcut && held(&window.modifiers());
        let tabs = match self.workspace.active {
            Some(active) if closes && self.focused_group_tabs(cx).is_some() => {
                self.workspace.group_recent_tabs(active)
            }
            _ => {
                self.cycle(step, window, cx);
                return;
            }
        };
        self.close_menu(cx);
        let selected = step.rem_euclid(tabs.len() as isize) as usize;
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(selected);
        self.tab_switcher = Some(TabSwitcher {
            tabs,
            selected,
            scroll,
        });
        cx.notify();
    }

    pub(super) fn tab_switcher_modifiers(
        &mut self,
        modifiers: &Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !held(modifiers) {
            self.finish_tab_switcher(window, cx);
        }
    }

    /// Escape keeps the current tab. The modifier is still down, so the key
    /// is not the bound `escape`.
    pub(super) fn tab_switcher_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_switcher.is_some() && event.keystroke.key == "escape" {
            self.cancel_tab_switcher(cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn cancel_tab_switcher(&mut self, cx: &mut Context<Self>) {
        if self.tab_switcher.take().is_some() {
            cx.notify();
        }
    }

    fn finish_tab_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(switcher) = self.tab_switcher.take() else {
            return;
        };
        cx.notify();
        let id = switcher.tabs[switcher.selected];
        // The tab may have closed while the list was open.
        if self.workspace.active != Some(id) && self.workspace.tab_of(id).is_some() {
            self.open(id, window, cx);
        }
    }

    /// Tabs closed while the list is open leave it; the highlight stays on
    /// its tab, or takes the next one's place.
    pub(super) fn sync_tab_switcher(&mut self, cx: &mut Context<Self>) {
        let Some(mut switcher) = self.tab_switcher.take() else {
            return;
        };
        let highlighted = switcher.tabs[switcher.selected];
        (switcher.tabs)
            .retain(|id| self.workspace.tab_of(*id).is_some() && self.tab_face(*id, cx).is_some());
        if switcher.tabs.len() < 2 {
            return;
        }
        switcher.selected = (switcher.tabs.iter())
            .position(|id| *id == highlighted)
            .unwrap_or(switcher.selected.min(switcher.tabs.len() - 1));
        self.tab_switcher = Some(switcher);
    }

    /// The list, centred over the window. Rows take no clicks: macOS turns
    /// a click with ctrl held into a right click.
    pub(super) fn tab_switcher_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let switcher = self.tab_switcher.as_ref()?;
        let rows = (switcher.tabs.iter().enumerate())
            .filter_map(|(ix, &id)| {
                let face = self.tab_face(id, cx)?;
                let (tile, mark) = self.pane_tile(&face.mark, false);
                let selected = ix == switcher.selected;
                Some(
                    div()
                        .id(("tab-switcher-row", ix))
                        .debug_selector(move || format!("tab-switcher-row-{id}"))
                        .role(Role::ListBoxOption)
                        .aria_label(face.title.clone())
                        .aria_selected(selected)
                        .flex_shrink_0()
                        .h(px(ROW_HEIGHT))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap(px(TAB_TILE_GAP))
                        .rounded(px(8.))
                        .when(selected, |d| d.bg(content(0.1)))
                        .child(crate::tab_tile::mark_tile(&TAB_TILE, tile, mark))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(20.))
                                .text_size(px(TITLE_TAB_TEXT_SIZE))
                                .text_color(content(if selected { 1. } else { 0.55 }))
                                .child(crate::tab_label::tab_label(face.title)),
                        ),
                )
            })
            .collect::<Vec<_>>();
        let weak = cx.weak_entity();
        Some(
            popover("tab-switcher", Anchor::Center)
                .modal_surface(self.workspace.boxy_layout())
                .width(WIDTH)
                .padding(6.)
                .priority(80)
                .on_dismiss(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.cancel_tab_switcher(cx));
                })
                .child(
                    div()
                        .id("tab-switcher-list")
                        .role(Role::ListBox)
                        .aria_label("Recent tabs")
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .overflow_y_scroll()
                        .track_scroll(&switcher.scroll)
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::window;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};

    fn ctrl(shift: bool) -> Modifiers {
        Modifiers {
            control: true,
            shift,
            ..Default::default()
        }
    }

    /// `[b, c, d]` in one group, shown in that order: `d` is on screen.
    fn focused(cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64, i64, i64) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
            crate::popover::bind(cx);
        });
        let (window, _, b) = window(cx);
        let (c, d) = window
            .update(cx, |shell, w, cx| {
                shell.workspace.preferences.close_session_tab = "keep".into();
                shell.open(b, w, cx);
                let mut ids = Vec::new();
                for _ in 0..2 {
                    let summary = locked(&shell.store)
                        .unwrap()
                        .create("codex", &shell.workspace.project)
                        .unwrap();
                    let id = summary.id;
                    shell.add(summary, cx);
                    shell.open_in_workspace(id, OpenIn::default(), w, cx);
                    ids.push(id);
                }
                shell.focus_active(w, cx);
                (ids[0], ids[1])
            })
            .unwrap();
        cx.run_until_parked();
        (window, b, c, d)
    }

    /// The list's highlighted tab, and the tab on screen.
    fn state(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> (Option<i64>, i64) {
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                let highlighted = (shell.tab_switcher.as_ref()).map(|s| s.tabs[s.selected]);
                (highlighted, shell.workspace.active.unwrap())
            })
            .unwrap()
    }

    #[gpui::test]
    fn ctrl_tab_lists_recent_tabs_and_letting_go_shows_the_highlighted_one(
        cx: &mut TestAppContext,
    ) {
        let (window, b, c, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_modifiers_change(ctrl(false));
        cx.simulate_keystrokes("ctrl-tab");
        // The tab shown before this one is highlighted; nothing moved yet.
        assert_eq!(state(window, cx), (Some(c), d));
        window
            .update(cx, |shell, _, _| {
                assert_eq!(shell.tab_switcher.as_ref().unwrap().tabs, [d, c, b]);
            })
            .unwrap();
        for id in [b, c, d] {
            let row: &'static str = Box::leak(format!("tab-switcher-row-{id}").into_boxed_str());
            assert!(cx.debug_bounds(row).is_some(), "a row per tab");
        }
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(state(window, cx), (Some(b), d));
        // Shift goes back, and is not the modifier that holds the list.
        cx.simulate_modifiers_change(ctrl(true));
        cx.simulate_keystrokes("ctrl-shift-tab");
        assert_eq!(state(window, cx), (Some(c), d));
        cx.simulate_keystrokes("ctrl-shift-tab ctrl-shift-tab");
        assert_eq!(state(window, cx), (Some(b), d));
        cx.simulate_modifiers_change(ctrl(false));
        assert_eq!(state(window, cx), (Some(b), d));
        cx.simulate_modifiers_change(Modifiers::default());
        assert_eq!(state(window, cx), (None, b));
    }

    #[gpui::test]
    fn a_ctrl_tab_tap_flips_between_the_last_two_tabs(cx: &mut TestAppContext) {
        let (window, _, c, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        for expected in [c, d, c] {
            cx.simulate_modifiers_change(ctrl(false));
            cx.simulate_keystrokes("ctrl-tab");
            cx.simulate_modifiers_change(Modifiers::default());
            assert_eq!(state(window, cx), (None, expected));
        }
    }

    #[gpui::test]
    fn ctrl_shift_tab_starts_from_the_least_recent_tab(cx: &mut TestAppContext) {
        let (window, b, _, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_modifiers_change(ctrl(true));
        cx.simulate_keystrokes("ctrl-shift-tab");
        assert_eq!(state(window, cx), (Some(b), d));
        cx.simulate_modifiers_change(Modifiers::default());
        assert_eq!(state(window, cx), (None, b));
    }

    #[gpui::test]
    fn escape_closes_the_list_and_keeps_the_tab(cx: &mut TestAppContext) {
        let (window, _, c, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_modifiers_change(ctrl(false));
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(state(window, cx), (Some(c), d));
        cx.simulate_keystrokes("ctrl-escape");
        assert_eq!(state(window, cx), (None, d));
        cx.simulate_modifiers_change(Modifiers::default());
        assert_eq!(state(window, cx), (None, d));
    }

    #[gpui::test]
    fn a_tab_closed_under_the_list_leaves_it(cx: &mut TestAppContext) {
        let (window, b, c, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let close = |id: i64, cx: &mut VisualTestContext| {
            window
                .update(cx, |shell, w, cx| shell.close_group_tab(id, w, cx))
                .unwrap();
        };
        let tabs = |cx: &mut VisualTestContext| {
            window
                .update(cx, |shell, _, _| {
                    (shell.tab_switcher.as_ref()).map(|s| s.tabs.clone())
                })
                .unwrap()
        };
        cx.simulate_modifiers_change(ctrl(false));
        cx.simulate_keystrokes("ctrl-tab ctrl-tab");
        assert_eq!(state(window, cx), (Some(b), d));
        // Another tab closes: the highlight stays on its tab.
        close(c, cx);
        assert_eq!(state(window, cx), (Some(b), d));
        assert_eq!(tabs(cx), Some(vec![d, b]));
        // The highlighted one closes and leaves one tab: nothing to list.
        close(b, cx);
        assert_eq!(state(window, cx), (None, d));
        cx.simulate_modifiers_change(Modifiers::default());
        assert_eq!(state(window, cx), (None, d));
    }

    #[gpui::test]
    fn the_highlight_moves_on_when_its_tab_closes(cx: &mut TestAppContext) {
        let (window, b, c, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_modifiers_change(ctrl(false));
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(state(window, cx), (Some(c), d));
        window
            .update(cx, |shell, w, cx| shell.close_group_tab(c, w, cx))
            .unwrap();
        assert_eq!(state(window, cx), (Some(b), d));
        cx.simulate_modifiers_change(Modifiers::default());
        assert_eq!(state(window, cx), (None, b));
    }

    #[gpui::test]
    fn leaving_the_window_closes_the_list(cx: &mut TestAppContext) {
        let (window, _, c, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_modifiers_change(ctrl(false));
        cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(state(window, cx), (Some(c), d));
        window
            .update(cx, |shell, _, cx| {
                shell.window_activation_changed(false, cx)
            })
            .unwrap();
        assert_eq!(state(window, cx), (None, d));
    }

    #[gpui::test]
    fn a_shortcut_from_a_native_view_steps_through_the_strip(cx: &mut TestAppContext) {
        let (window, b, _, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        // The pointer told the window ctrl is down, but the page has the keys.
        cx.simulate_modifiers_change(ctrl(false));
        window
            .update(cx, |shell, w, cx| {
                shell.native_shortcut = true;
                shell.switch_tab(1, w, cx);
                shell.native_shortcut = false;
            })
            .unwrap();
        assert_eq!(state(window, cx), (None, b));
        let _ = d;
    }

    #[gpui::test]
    fn a_lone_tab_has_no_list(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
        });
        let (window, _, b) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open(b, w, cx);
                shell.focus_active(w, cx);
                assert_eq!(shell.workspace.group_tabs(b), [b]);
            })
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_modifiers_change(ctrl(false));
        cx.simulate_keystrokes("ctrl-tab");
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| assert!(shell.tab_switcher.is_none()))
            .unwrap();
    }

    #[gpui::test]
    fn without_a_held_modifier_the_keys_step_through_the_strip(cx: &mut TestAppContext) {
        let (window, b, _, d) = focused(cx);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_keystrokes("ctrl-tab");
        // The strip is [b, c, d]: next after `d` wraps to `b`.
        assert_eq!(state(window, cx), (None, b));
        cx.simulate_keystrokes("ctrl-shift-tab");
        assert_eq!(state(window, cx), (None, d));
    }
}
