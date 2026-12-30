//! The side menu lists what is open, and only while it is.
use super::*;
use crate::shell::emulator_panes::panel_tests::{emulator_on, worktree};
use crate::shell::session_changes::tests::{bounds, click, tipped, toggle_menu};
use gpui::{TestAppContext, VisualTestContext};

fn section(chat: i64) -> String {
    format!("session-menu-open-{chat}")
}

#[test]
fn an_address_is_shown_without_what_may_be_secret() {
    for (address, shown) in [
        (
            "https://user:made-up@a.test/docs?token=made-up#key",
            "https://a.test/docs",
        ),
        ("https://a.test/#made-up", "https://a.test/"),
        ("about:blank", "about:blank"),
        ("data:text/html,made-up", "data:"),
    ] {
        assert_eq!(plain_address(address), shown);
    }
}

#[gpui::test]
fn open_pages_have_rows_that_show_them_wherever_they_are(cx: &mut TestAppContext) {
    let (window, chat, _, _) = emulator_on(cx);
    toggle_menu(cx, window, chat);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, section(chat)).is_none());
    let open = |cx: &mut VisualTestContext, n: usize| -> Vec<i64> {
        let pages = window
            .update(cx, |shell, _, cx| {
                (0..n)
                    .map(|i| {
                        let url = format!("https://a.test/{i}?key=made-up");
                        shell.open_agent_browser_page_in(chat, None, url, false, cx)
                    })
                    .collect()
            })
            .unwrap();
        cx.run_until_parked();
        pages
    };
    let first = open(cx, 2);
    for page in &first {
        assert!(tipped(cx, format!("session-menu-page-{page}")));
    }
    assert!(bounds(cx, format!("session-menu-pages-{chat}")).is_none());
    window
        .update(cx, |shell, _, cx| {
            let face = shell.page_face(first[0], cx);
            assert_eq!(face, ("a.test".into(), "https://a.test/0".into()));
            // The row follows the page.
            let page = shell.browser_page(first[0], cx).unwrap();
            page.update(cx, |page, _| page.title = "a.test/0?key=made-up".into());
            assert_eq!(shell.page_face(first[0], cx).0, "a.test/0");
            page.update(cx, |page, _| page.title = "Sample page".into());
            assert_eq!(shell.page_face(first[0], cx).0, "Sample page");
            shell
                .workspace
                .session_panels
                .get_mut(&chat)
                .unwrap()
                .hidden = true;
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    click(cx, format!("session-menu-page-{}", first[1]));
    window
        .update(cx, |shell, w, cx| {
            assert!(shell.agent_page_shown(first[1]));
            // One that is a tab of the group: there.
            shell.workspace.remove_from_panel(first[0]);
            shell.workspace.add_to_group(first[0], chat, None, false);
            shell.show_open_tab(chat, first[0], w, cx);
            assert_eq!(shell.workspace.active, Some(first[0]));
            assert_eq!(shell.workspace.panel_of(first[0]), None);
            shell.open(chat, w, cx);
        })
        .unwrap();

    let more = open(cx, 3);
    assert!(bounds(cx, format!("session-menu-page-{}", more[0])).is_some());
    assert!(bounds(cx, format!("session-menu-page-{}", more[1])).is_none());
    click(cx, format!("session-menu-pages-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            let target = MenuTarget::SessionPages(chat);
            assert!(shell.menu_open(&target));
            assert_eq!(shell.session_pages_menu(chat, cx).1.len(), 2);
            shell.run_menu(target, &more[2].to_string(), None, w, cx);
            assert!(shell.agent_page_shown(more[2]));
            for page in shell.session_pages(chat) {
                shell.close_pane(page, w, cx);
            }
            shell.close_menu(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, section(chat)).is_none());
}

#[gpui::test]
fn an_open_emulator_has_a_row_in_every_chat_of_its_worktree(cx: &mut TestAppContext) {
    let (window, chat, _, _) = emulator_on(cx);
    toggle_menu(cx, window, chat);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(cx, |shell, w, cx| {
            shell.ensure_emulator_pane(&worktree(), Some(chat), false, w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    assert!(tipped(cx, format!("session-menu-emulator-{chat}")));
    let (pane, other) = window
        .update(cx, |shell, w, cx| {
            let pane = shell.session_emulator(chat, cx).unwrap();
            let view = shell.emulator_view(pane, cx).unwrap().read(cx);
            assert_eq!(view.device_name().as_deref(), Some("iPhone 17 Pro"));
            assert_eq!(view.state_text(), copy::CONNECTED);
            shell
                .workspace
                .session_panels
                .get_mut(&chat)
                .unwrap()
                .hidden = true;
            let project = shell.workspace.project.clone();
            let summary = locked(&shell.store)
                .unwrap()
                .create("codex", &project)
                .unwrap();
            let other = summary.id;
            shell.add(summary, cx);
            shell.open(other, w, cx);
            (pane, other)
        })
        .unwrap();
    cx.run_until_parked();
    toggle_menu(cx, window, other);
    click(cx, format!("session-menu-emulator-{other}"));
    window
        .update(cx, |shell, w, cx| {
            assert_eq!(shell.workspace.active, Some(chat));
            assert!(shell.agent_page_shown(pane));
            shell.close_pane(pane, w, cx);
            assert_eq!(shell.session_emulator(chat, cx), None);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, section(chat)).is_none());
}
