//! What opens from a chat goes to the chat's own panel, in tabs of its own.
use super::*;
use crate::review::ReviewTab;
use crate::shell::tests::window;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, point, size};

fn file(name: &str) -> ReviewTab {
    ReviewTab::File {
        cwd: "/work/monocode".into(),
        path: format!("/work/monocode/{name}"),
    }
}

/// A wide window with the setting on: the window and the chat in front.
fn on(cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _, chat) = window(cx);
    cx.simulate_window_resize(window.into(), size(px(1800.), px(900.)));
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.session_side_panel = true;
            shell.workspace.preferences.close_session_tab = "keep".into();
            shell.apply_preferences(cx);
            shell.open(chat, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    (window, chat)
}

fn add_session(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> i64 {
    let summary = locked(&shell.store)
        .unwrap()
        .create("codex", &shell.workspace.project)
        .unwrap();
    let id = summary.id;
    shell.add(summary, cx);
    shell.open(id, window, cx);
    id
}

/// Opens `name` from the chat in front, and gives the pane it is in.
fn open_file(
    shell: &mut Shell,
    name: &str,
    how: OpenIn,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> i64 {
    shell.open_review_tab(file(name), how, window, cx);
    shell.focused_pane().unwrap()
}

fn bounds(cx: &mut VisualTestContext, name: String) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(Box::leak(name.into_boxed_str()))
}

fn click(cx: &mut VisualTestContext, name: String) {
    let at = bounds(cx, name.clone()).unwrap_or_else(|| panic!("{name} is drawn"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

fn composer_focused(shell: &Shell, chat: i64, window: &Window, cx: &App) -> bool {
    let input = shell.sessions[&chat].read(cx).input.clone();
    input.focus_handle(cx).contains_focused(window, cx)
}

#[gpui::test]
fn without_the_setting_a_file_opens_in_a_group(cx: &mut TestAppContext) {
    let (window, _, chat) = window(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.open(chat, w, cx);
            shell.open_review_tab(file("a.rs"), OpenIn::default(), w, cx);
            shell.new_browser_pane(Some("about:blank".into()), w, cx);
            assert!(shell.workspace.session_panels.is_empty());
            for pane in shell.workspace.review_owners.keys() {
                assert!(shell.workspace.tab_of(*pane).is_some());
            }
        })
        .unwrap();
}

#[gpui::test]
fn a_file_and_a_page_open_in_the_chats_panel(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let (pane, page) = window
        .update(cx, |shell, w, cx| {
            let pane = open_file(shell, "a.rs", OpenIn::default(), w, cx);
            assert_eq!(shell.workspace.tab_of(pane), None);
            assert_eq!(shell.workspace.panel_of(pane), Some(chat));
            assert_eq!(shell.workspace.active, Some(chat));
            shell.new_browser_pane(Some("about:blank".into()), w, cx);
            let page = shell.focused_browser_pane().unwrap();
            assert_eq!(shell.workspace.session_panels[&chat].tabs, [pane, page]);
            // Opened again, the file is shown rather than doubled.
            assert_eq!(open_file(shell, "a.rs", OpenIn::default(), w, cx), pane);
            assert_eq!(shell.workspace.session_panels[&chat].tabs, [pane, page]);
            (pane, page)
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    let whole = bounds(cx, format!("pane-{chat}")).unwrap();
    assert!(panel.left() - whole.left() >= px(CHAT_MIN));
    assert!(panel.size.width >= px(PANEL_MIN));
    assert!(bounds(cx, "review-frame".into()).is_some());
    click(cx, format!("session-panel-tab-{page}"));
    assert!(bounds(cx, format!("browser-pane-{page}")).is_some());
    // Closing the page shows the file again, and the last tab the chat alone.
    click(cx, format!("session-panel-tab-close-{page}"));
    window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.session_panels[&chat].tabs, [pane]);
            assert_eq!(shell.panel_tab(), Some(pane));
            assert!(!shell.workspace.browser_panes.contains_key(&page));
        })
        .unwrap();
    click(cx, format!("session-panel-tab-close-{pane}"));
    assert!(bounds(cx, format!("session-panel-{chat}")).is_none());
    window
        .update(cx, |shell, w, cx| {
            assert!(!shell.workspace.session_panels.contains_key(&chat));
            assert!(composer_focused(shell, chat, w, cx));
        })
        .unwrap();
}

#[gpui::test]
fn the_panels_preview_is_replaced_until_it_is_kept(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let pane = open_file(shell, "a.rs", OpenIn::PREVIEW, w, cx);
            assert_eq!(shell.workspace.session_panels[&chat].preview, Some(pane));
            assert_eq!(open_file(shell, "b.rs", OpenIn::PREVIEW, w, cx), pane);
            shell.keep_preview(pane, cx);
            assert_eq!(shell.workspace.session_panels[&chat].preview, None);
            assert_ne!(open_file(shell, "c.rs", OpenIn::PREVIEW, w, cx), pane);
            assert_eq!(shell.workspace.session_panels[&chat].tabs.len(), 2);
        })
        .unwrap();
}

#[gpui::test]
fn each_chat_keeps_a_panel_of_its_own(cx: &mut TestAppContext) {
    let (window, first) = on(cx);
    let second = window
        .update(cx, |shell, w, cx| {
            open_file(shell, "a.rs", OpenIn::default(), w, cx);
            let second = add_session(shell, w, cx);
            assert_eq!(
                shell.workspace.tab_of(first),
                shell.workspace.tab_of(second)
            );
            open_file(shell, "b.rs", OpenIn::default(), w, cx);
            second
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-panel-{first}")).is_none());
    assert!(bounds(cx, format!("session-panel-{second}")).is_some());
    click(cx, format!("session-panel-expand-{second}"));
    let panel = bounds(cx, format!("session-panel-{second}")).unwrap();
    assert_eq!(
        panel.size.width,
        bounds(cx, format!("pane-{second}")).unwrap().size.width
    );
    window
        .update(cx, |shell, w, cx| shell.open(first, w, cx))
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-panel-{second}")).is_none());
    click(cx, format!("session-panel-hide-{first}"));
    assert!(bounds(cx, format!("session-panel-{first}")).is_none());
    window
        .update(cx, |shell, w, cx| {
            let panels = &shell.workspace.session_panels;
            assert!(panels[&first].hidden && !panels[&first].expanded);
            assert!(!panels[&second].hidden && panels[&second].expanded);
            assert!(composer_focused(shell, first, w, cx));
        })
        .unwrap();
    click(cx, format!("session-panel-show-{first}"));
    assert!(bounds(cx, format!("session-panel-{first}")).is_some());
    assert!(bounds(cx, format!("session-panel-show-{first}")).is_none());
    window
        .update(cx, |shell, w, cx| {
            // The file of the first chat's panel comes to the second's.
            let pane = shell.workspace.session_panels[&first].visible;
            shell.open(second, w, cx);
            assert_eq!(open_file(shell, "a.rs", OpenIn::default(), w, cx), pane);
            assert_eq!(shell.workspace.panel_of(pane), Some(second));
            assert_eq!(shell.workspace.review_owners[&pane], second);
            let saved = shell.workspace.saved_json();
            let known: Vec<_> = (shell.session_summaries.values())
                .map(|s| (s.id, s.cwd.clone()))
                .collect();
            let back = Workspace::restore(Some(&saved), &known, "/work/monocode");
            assert_eq!(back.session_panels, shell.workspace.session_panels);
        })
        .unwrap();
}

#[gpui::test]
fn a_named_group_and_move_to_tab_use_the_main_layout(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let pane = window
        .update(cx, |shell, w, cx| {
            let how = OpenIn {
                group: Some(chat),
                preview: false,
            };
            shell.open_review_tab(file("a.rs"), how, w, cx);
            assert!(shell.workspace.session_panels.is_empty());
            assert!(
                shell
                    .workspace
                    .tab_of(shell.workspace.active.unwrap())
                    .is_some()
            );
            shell.open(chat, w, cx);
            open_file(shell, "b.rs", OpenIn::default(), w, cx)
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    click(cx, format!("session-panel-move-{chat}"));
    window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.panel_of(pane), None);
            assert_eq!(shell.workspace.active, Some(pane));
            assert!(shell.workspace.group_tabs(chat).contains(&pane));
        })
        .unwrap();
}

#[gpui::test]
fn an_agents_page_waits_in_its_chats_panel_and_never_takes_the_keyboard(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let page = window
        .update(cx, |shell, w, cx| {
            assert!(composer_focused(shell, chat, w, cx));
            let page =
                shell.open_agent_browser_page_in(chat, None, "about:blank".into(), false, cx);
            assert_eq!(shell.workspace.panel_of(page), Some(chat));
            assert!(shell.workspace.session_panels[&chat].hidden);
            page
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-panel-{chat}")).is_none());
    window
        .update(cx, |shell, w, cx| {
            assert!(!shell.agent_page_shown(page));
            assert!(composer_focused(shell, chat, w, cx));
            shell.show_agent_browser_page(page, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("browser-pane-{page}")).is_some());
    window
        .update(cx, |shell, w, cx| {
            assert!(shell.agent_page_shown(page));
            assert_eq!(shell.workspace.active, Some(chat));
            assert_eq!(shell.panel_tab(), None);
            assert!(composer_focused(shell, chat, w, cx));
            // From a chat out of sight: nothing on screen changes.
            let other = add_session(shell, w, cx);
            let hidden =
                shell.open_agent_browser_page_in(chat, None, "about:blank".into(), false, cx);
            shell.show_agent_browser_page(hidden, w, cx);
            assert_eq!(shell.workspace.active, Some(other));
            assert!(!shell.agent_page_shown(hidden));
            assert!(composer_focused(shell, other, w, cx));
        })
        .unwrap();
}

#[gpui::test]
fn the_keyboard_follows_presses_between_the_chat_and_its_panel(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let pane = window
        .update(cx, |shell, w, cx| {
            open_file(shell, "a.rs", OpenIn::default(), w, cx)
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let chat_side = bounds(cx, format!("pane-{chat}")).unwrap().origin + point(px(150.), px(300.));
    cx.simulate_click(chat_side, Modifiers::default());
    window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.panel_tab(), None);
            assert!(!shell.review_focused);
        })
        .unwrap();
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    cx.simulate_click(panel.center(), Modifiers::default());
    window
        .update(cx, |shell, w, cx| {
            assert_eq!(shell.panel_tab(), Some(pane));
            assert!(!composer_focused(shell, chat, w, cx));
        })
        .unwrap();
    // The close key closes the panel's tab, not the chat.
    cx.update(|_, cx| crate::shell::bind_keys(cx));
    let key = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    };
    cx.simulate_keystrokes(key);
    cx.run_until_parked();
    window
        .update(cx, |shell, w, cx| {
            assert_eq!(shell.workspace.panel_of(pane), None);
            assert_eq!(shell.workspace.active, Some(chat));
            assert!(composer_focused(shell, chat, w, cx));
        })
        .unwrap();
}

#[gpui::test]
fn the_divider_sets_the_width_within_limits_and_a_narrow_pane_draws_the_panel_alone(
    cx: &mut TestAppContext,
) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            open_file(shell, "a.rs", OpenIn::default(), w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let whole = bounds(cx, format!("pane-{chat}")).unwrap();
    let drag = |cx: &mut VisualTestContext, to: Pixels| {
        let from = (bounds(cx, format!("session-panel-divider-{chat}")).unwrap()).center();
        let to = point(to, from.y);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
        (panel.left() - whole.left(), panel.size.width)
    };
    let (_, width) = drag(cx, whole.right() - px(400.));
    assert!((width - px(400.)).abs() <= px(4.), "{width:?}");
    window
        .update(cx, |shell, _, _| {
            let ratio = shell.workspace.session_panels[&chat].ratio;
            assert!((ratio - width / whole.size.width).abs() < 0.01);
        })
        .unwrap();
    assert_eq!(drag(cx, whole.right()).1, px(PANEL_MIN));
    assert_eq!(drag(cx, whole.left()).0, px(CHAT_MIN));

    cx.simulate_resize(size(px(700.), px(700.)));
    cx.run_until_parked();
    // The pane's new width is measured in the first frame after the resize.
    cx.refresh().unwrap();
    let whole = bounds(cx, format!("pane-{chat}")).unwrap();
    assert!(whole.size.width < px(CHAT_MIN + PANEL_MIN));
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    assert_eq!(panel.size.width, whole.size.width);
    assert!(bounds(cx, format!("session-panel-divider-{chat}")).is_none());
    // Writing to the chat brings it back.
    window
        .update(cx, |shell, _, cx| shell.add_to_chat(chat, "look", cx))
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-panel-{chat}")).is_none());
    window
        .update(cx, |shell, w, cx| {
            assert!(composer_focused(shell, chat, w, cx))
        })
        .unwrap();
}

#[gpui::test]
fn turning_the_setting_off_and_deleting_the_chat_give_the_tabs_back(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let pane = open_file(shell, "a.rs", OpenIn::default(), w, cx);
            shell.new_browser_pane(Some("about:blank".into()), w, cx);
            let page = shell.focused_browser_pane().unwrap();
            shell.workspace.preferences.session_side_panel = false;
            shell.apply_preferences(cx);
            assert!(shell.workspace.session_panels.is_empty());
            assert_eq!(shell.workspace.active, Some(chat));
            assert_eq!(shell.workspace.group_tabs(chat), [chat, pane, page]);
            assert!(shell.workspace.browser_panes.contains_key(&page));

            shell.workspace.preferences.session_side_panel = true;
            shell.apply_preferences(cx);
            let heir = add_session(shell, w, cx);
            shell.open(chat, w, cx);
            let pane = open_file(shell, "b.rs", OpenIn::default(), w, cx);
            shell.delete_session(chat, w, cx);
            assert!(!shell.workspace.session_panels.contains_key(&chat));
            assert!(shell.workspace.tab_of(pane).is_some());
            assert_eq!(shell.workspace.review_owners[&pane], heir);
        })
        .unwrap();
}
