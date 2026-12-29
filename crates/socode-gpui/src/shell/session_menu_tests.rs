//! The side menu lists only what belongs to its own session.
use super::*;
use crate::shell::tests::window;
use gpui::{TestAppContext, WindowHandle, px, size};
use socode_core::orchestration::{Summary, SummaryTask};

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

fn new_page(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> i64 {
    shell.new_browser_pane(Some("about:blank".into()), window, cx);
    shell.focused_browser_pane().unwrap()
}

#[test]
fn outputs_are_documents_by_extension() {
    for (path, kind) in [
        ("/work/notes.md", Some("Markdown")),
        ("/work/Guide.MDX", Some("Markdown")),
        ("/work/index.html", Some("Page")),
        ("/work/shot.JPEG", Some("Image")),
        ("/work/report.pdf", Some("PDF")),
        ("/work/log.txt", Some("Text")),
        ("/work/rows.tsv", Some("Data")),
        ("/work/main.rs", None),
        ("/work/Makefile", None),
    ] {
        assert_eq!(output_kind(path), kind, "{path}");
    }
}

#[gpui::test]
fn the_menu_lists_only_this_sessions_open_pages(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let first = new_page(shell, w, cx);
            let second = new_page(shell, w, cx);
            shell.create_browser_pane(chat, "about:blank".into());
            assert_eq!(shell.menu_pages(chat), [second, first]);
            let other = add_session(shell, w, cx);
            let elsewhere = new_page(shell, w, cx);
            assert_eq!(shell.menu_pages(other), [elsewhere]);
        })
        .unwrap();
}

#[gpui::test]
fn sub_sessions_are_the_ones_started_here_and_not_archived(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let child = add_session(shell, w, cx);
            let archived = add_session(shell, w, cx);
            let worker = add_session(shell, w, cx);
            let unrelated = add_session(shell, w, cx);
            shell.started_by.insert(child, chat);
            shell.started_by.insert(archived, chat);
            shell.started_by.insert(worker, chat);
            shell.started_by.insert(unrelated, child);
            shell.orchestration_summaries.insert(
                chat,
                Summary {
                    tasks: vec![SummaryTask {
                        session: Some(worker),
                        ..Default::default()
                    }],
                    live: false,
                },
            );
            shell.show_archived(archived, w, cx);
            assert_eq!(shell.menu_sub_sessions(chat, cx), [worker, child]);
        })
        .unwrap();
}

#[gpui::test]
fn each_session_opens_its_own_menu(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let other = add_session(shell, w, cx);
            assert!(shell.session_menu_button(chat, cx).is_some());
            shell.toggle_session_menu(chat, cx);
            assert!(shell.session_menu_open(chat));
            assert!(!shell.session_menu_open(other));
            shell.toggle_session_menu(chat, cx);
            assert!(!shell.session_menu_open(chat));
        })
        .unwrap();
}

#[gpui::test]
fn without_the_setting_there_is_no_menu(cx: &mut TestAppContext) {
    let (window, _, chat) = window(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.open(chat, w, cx);
            shell.toggle_session_menu(chat, cx);
            assert!(!shell.session_menu_open(chat));
            assert!(shell.session_menu_button(chat, cx).is_none());
        })
        .unwrap();
}

#[gpui::test]
fn choosing_a_page_moves_it_into_the_chats_panel(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let page = shell.create_browser_pane(chat, "about:blank".into());
            let how = OpenIn {
                group: Some(chat),
                preview: false,
            };
            shell.place_or_open(page, how, cx);
            assert_eq!(shell.workspace.panel_of(page), None);
            assert_eq!(shell.menu_pages(chat), [page]);
            shell.open_menu_page(chat, page, w, cx);
            assert_eq!(shell.workspace.panel_of(page), Some(chat));
            assert_eq!(shell.workspace.active, Some(chat));
            assert_eq!(shell.menu_shown_tab(chat), Some(page));
        })
        .unwrap();
}

#[gpui::test]
fn the_menu_has_a_column_in_a_wide_pane_and_lies_over_a_narrow_one(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    let at = |cx: &mut gpui::VisualTestContext, name: String| {
        cx.debug_bounds(Box::leak(name.into_boxed_str()))
    };
    assert!(at(cx, format!("session-menu-{chat}")).is_none());
    let toggle = at(cx, format!("session-menu-toggle-{chat}")).unwrap();
    cx.simulate_click(toggle.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    let pane = at(cx, format!("pane-{chat}")).unwrap();
    let menu = at(cx, format!("session-menu-{chat}")).unwrap();
    assert_eq!(menu.size.width, px(MENU_WIDTH));
    assert_eq!(menu.right(), pane.right());
    assert!(at(cx, format!("session-menu-environment-{chat}")).is_some());
    assert!(at(cx, format!("session-menu-new-page-{chat}")).is_some());
    assert!(at(cx, format!("session-menu-new-subsession-{chat}")).is_some());
    assert!(at(cx, format!("session-menu-outputs-{chat}")).is_none());
    window
        .update(cx, |shell, _, _| assert!(shell.menu_docked(chat)))
        .unwrap();

    // A page beside the chat: the three still fit side by side.
    let page = window.update(cx, new_page).unwrap();
    cx.run_until_parked();
    let panel = at(cx, format!("session-panel-{chat}")).unwrap();
    let menu = at(cx, format!("session-menu-{chat}")).unwrap();
    assert_eq!(panel.right(), menu.left());
    assert!(at(cx, format!("session-menu-page-{page}")).is_some());

    cx.simulate_resize(size(px(900.), px(700.)));
    cx.run_until_parked();
    cx.refresh().unwrap();
    let pane = at(cx, format!("pane-{chat}")).unwrap();
    let panel = at(cx, format!("session-panel-{chat}")).unwrap();
    let menu = at(cx, format!("session-menu-{chat}")).unwrap();
    window
        .update(cx, |shell, _, _| assert!(!shell.menu_docked(chat)))
        .unwrap();
    assert_eq!(menu.right(), pane.right());
    assert_eq!(panel.right(), pane.right());
    // Lying over the panel, it gets out of the way of what a row opens.
    window
        .update(cx, |shell, w, cx| {
            shell.open_menu_page(chat, page, w, cx);
            assert!(!shell.session_menu_open(chat));
        })
        .unwrap();
}

#[gpui::test]
fn a_new_sub_session_opens_in_the_panel_and_is_listed(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| shell.new_sub_session(chat, w, cx))
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |shell, _, cx| {
            let children = shell.menu_sub_sessions(chat, cx);
            let [child] = children[..] else {
                panic!("one sub-session, not {children:?}");
            };
            assert_eq!(shell.started_by.get(&child), Some(&chat));
            assert_eq!(shell.workspace.panel_of(child), Some(chat));
            assert_eq!(shell.workspace.active, Some(chat));
            assert_eq!(shell.panel_tab(), Some(child));
        })
        .unwrap();
}
