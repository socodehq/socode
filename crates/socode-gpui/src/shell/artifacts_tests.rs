//! An artifact the chat published opens as one tab of its side panel, from
//! wherever it is opened.
use super::*;
use crate::shell::session_changes::tests::{bounds, click, tipped, toggle_menu};
use crate::shell::session_menu::tests::{finish_turn, on, publish_row};
use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use tempfile::TempDir;

const PLAN: &str = "https://claude.ai/artifact/plan-1";
const NOTES: &str = "https://claude.ai/artifact/notes-2";

/// A folder with `files` in it.
fn folder(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

fn file(dir: &TempDir, name: &str) -> String {
    dir.path().join(name).to_string_lossy().into_owned()
}

/// Publishes each file at its address, in one turn.
fn publish(window: WindowHandle<Shell>, chat: i64, made: &[(&str, &str)], cx: &mut TestAppContext) {
    let rows = (made.iter()).map(|(path, url)| publish_row(path, url));
    window
        .update(cx, |shell, _, cx| {
            finish_turn(shell, chat, rows.collect(), cx)
        })
        .unwrap();
    cx.run_until_parked();
}

/// The artifact tabs of the chat's panel: their titles and icons.
fn tabs(window: WindowHandle<Shell>, chat: i64, cx: &mut TestAppContext) -> Vec<(i64, String)> {
    window
        .update(cx, |shell, _, cx| {
            assert!(shell.workspace.browser_panes.is_empty());
            let panel = shell.workspace.session_panels.get(&chat);
            let tabs = panel.map_or_else(Vec::new, |panel| panel.tabs.clone());
            (tabs.into_iter())
                .filter_map(|id| {
                    let face = shell.tab_face(id, cx)?;
                    (face.mark == PaneMark::View("sparkles")).then_some((id, face.title))
                })
                .collect()
        })
        .unwrap()
}

fn titles(window: WindowHandle<Shell>, chat: i64, cx: &mut TestAppContext) -> Vec<String> {
    (tabs(window, chat, cx).into_iter())
        .map(|(_, title)| title)
        .collect()
}

fn close_all(window: WindowHandle<Shell>, chat: i64, cx: &mut TestAppContext) {
    for (id, _) in tabs(window, chat, cx) {
        window
            .update(cx, |shell, w, cx| shell.close_panel_pane(id, w, cx))
            .unwrap();
    }
    cx.run_until_parked();
}

fn follow(url: &'static str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| browser_links::open_reply_link(url, false, window, cx));
    cx.run_until_parked();
}

#[gpui::test]
fn every_way_in_opens_the_same_tab(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let dir = folder(&[("plan.html", "<title>A week away</title><p>Day one")]);
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);

    toggle_menu(cx, window, chat);
    assert!(tipped(cx, "session-menu-output-0".into()));
    click(cx, "session-menu-output-0".into());
    assert_eq!(titles(window, chat, cx), ["A week away"]);
    assert!(bounds(cx, "artifact-header".into()).is_some());
    window
        .update(cx, |shell, _, cx| {
            let pane = shell.panel_tab().unwrap();
            assert!(shell.reviews[&pane].read(cx).shows_native_page(cx));
            let saved = shell.workspace.reviews[&pane].tabs[0].clone();
            assert_eq!(saved.label(), "A week away");
        })
        .unwrap();
    let first = tabs(window, chat, cx);
    follow(PLAN, cx);
    assert_eq!(tabs(window, chat, cx), first);

    for way in ["artifacts", PLAN] {
        close_all(window, chat, cx);
        window
            .update(cx, |shell, w, cx| shell.run_side_row(chat, way, w, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(titles(window, chat, cx), ["A week away"], "{way}");
    }
    close_all(window, chat, cx);
    follow("https://claude.ai/artifact/plan-1?from=chat", cx);
    assert_eq!(titles(window, chat, cx), ["A week away"]);
}

#[gpui::test]
fn a_link_the_chat_did_not_publish_stays_a_link(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let dir = folder(&[("plan.html", "<p>Day one")]);
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    window
        .update(cx, |shell, _, cx| {
            shell.workspace.preferences.browser_links_asked = true;
            shell.apply_preferences(cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(NOTES, cx);
    assert_eq!(cx.opened_url().as_deref(), Some(NOTES));
    assert!(tabs(window, chat, cx).is_empty());

    // Without the side panel the published one is a link too.
    window
        .update(cx, |shell, _, cx| {
            shell.workspace.preferences.session_side_panel = false;
            shell.apply_preferences(cx);
        })
        .unwrap();
    follow(PLAN, cx);
    assert_eq!(cx.opened_url().as_deref(), Some(PLAN));
    assert!(tabs(window, chat, cx).is_empty());
}

#[gpui::test]
fn published_again_the_open_tab_shows_the_new_version(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let dir = folder(&[
        ("plan.html", "<title>Draft</title>"),
        ("final.md", "# Final\n\nDay one"),
    ]);
    let plan = file(&dir, "plan.html");
    publish(window, chat, &[(&plan, PLAN)], cx);
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let cx = &mut cx;
    follow(PLAN, cx);
    let open = tabs(window, chat, cx);
    assert_eq!(open[0].1, "Draft");

    std::fs::write(&plan, "<title>Second draft</title>").unwrap();
    // Not before it is published.
    window.update(cx, |_, _, cx| cx.notify()).unwrap();
    cx.run_until_parked();
    assert_eq!(tabs(window, chat, cx), open);
    publish(window, chat, &[(&plan, PLAN)], cx);
    assert_eq!(
        tabs(window, chat, cx),
        [(open[0].0, "Second draft".to_owned())]
    );

    publish(window, chat, &[(&file(&dir, "final.md"), PLAN)], cx);
    assert_eq!(tabs(window, chat, cx), [(open[0].0, "final".to_owned())]);
    window
        .update(cx, |shell, _, cx| {
            // SOCode draws Markdown itself.
            assert!(!shell.reviews[&open[0].0].read(cx).shows_native_page(cx));
            assert_eq!(shell.artifacts(chat, cx).len(), 1);
        })
        .unwrap();
}

#[gpui::test]
fn without_its_file_the_tab_says_so_and_offers_claude(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let dir = folder(&[
        ("board.html", "<script>window.claude.mcp</script>"),
        ("sheet.json", "{}"),
    ]);
    let board = "https://claude.ai/artifact/board-3";
    let gone = file(&dir, "gone.html");
    let made = [
        (&*gone, PLAN),
        (&file(&dir, "board.html"), board),
        (&file(&dir, "sheet.json"), NOTES),
    ];
    publish(window, chat, &made, cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for (url, notice, page) in [
        (PLAN, "artifact-notice", false),
        (NOTES, "artifact-notice", false),
        (board, "artifact-needs-claude", true),
    ] {
        follow(url, cx);
        assert!(bounds(cx, notice.into()).is_some(), "{url}");
        let native = window
            .update(cx, |shell, _, cx| {
                let pane = shell.panel_tab().unwrap();
                shell.reviews[&pane].read(cx).shows_native_page(cx)
            })
            .unwrap();
        assert_eq!(native, page, "{url}");
        click(cx, "artifact-notice-open".into());
        assert_eq!(cx.opened_url().as_deref(), Some(url));
    }
    assert_eq!(tabs(window, chat, cx).len(), 3);

    // Back again, Reload shows it.
    follow(PLAN, cx);
    assert!(bounds(cx, "artifact-source".into()).is_none());
    std::fs::write(&gone, "<title>Found</title>").unwrap();
    click(cx, "artifact-reload".into());
    assert!(bounds(cx, "artifact-notice".into()).is_none());
    assert_eq!(titles(window, chat, cx)[0], "Found");
}

#[gpui::test]
fn the_header_has_the_pages_actions_and_no_address(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let dir = folder(&[("notes.md", "# Notes\n\nSome text")]);
    let notes = file(&dir, "notes.md");
    publish(window, chat, &[(&notes, NOTES)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(NOTES, cx);
    for button in ["reload", "source", "copy-link", "open"] {
        assert!(tipped(cx, format!("artifact-{button}")), "{button}");
    }
    click(cx, "artifact-copy-link".into());
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(NOTES));
    click(cx, "artifact-open".into());
    assert_eq!(cx.opened_url().as_deref(), Some(NOTES));

    click(cx, "artifact-source".into());
    window
        .update(cx, |shell, _, _| {
            let front = shell.panel_tab().unwrap();
            let tab = &shell.workspace.reviews[&front].tabs[0];
            assert!(matches!(tab, ReviewTab::File { path, .. } if *path == notes));
            assert_eq!(shell.workspace.session_panels[&chat].tabs.len(), 2);
        })
        .unwrap();
}

#[gpui::test]
fn several_artifacts_are_chosen_from_a_menu_newest_first(cx: &mut TestAppContext) {
    cx.update(crate::popover::bind);
    let (window, chat) = on(cx);
    let dir = folder(&[
        ("plan.html", "<title>A week away</title>"),
        ("notes.md", "# Notes"),
    ]);
    let made = [
        (&*file(&dir, "plan.html"), PLAN),
        (&*file(&dir, "notes.md"), NOTES),
    ];
    publish(window, chat, &made, cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("side-panel-toggle-{chat}"));
    click(cx, "side-panel-row-artifacts".into());
    let listed = |items: &[MenuAction]| -> Vec<(String, String)> {
        (items.iter())
            .map(|item| (item.id.to_string(), item.label.to_string()))
            .collect()
    };
    let all = [
        (NOTES.to_owned(), "notes".to_owned()),
        (PLAN.to_owned(), "A week away".to_owned()),
    ];
    window
        .update(cx, |shell, _, cx| {
            assert!(shell.menu_open(&MenuTarget::Artifacts(chat)));
            assert!(shell.side_artifacts.get().is_some());
            assert_eq!(listed(&shell.artifact_items(chat, cx)), all);
            // The `+` menu has them beside its row.
            let add = shell.panel_add_menu(chat, cx).1;
            let row = add.into_iter().find_map(|item| match item {
                MenuItem::Action(action) if action.id == "artifacts" => Some(action),
                _ => None,
            });
            assert_eq!(listed(&row.unwrap().submenu), all);
        })
        .unwrap();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(titles(window, chat, cx).len(), 1);
}
