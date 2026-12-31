//! What chats publish is kept in the library and opens as one tab, from
//! wherever it is opened.
use super::*;
use crate::artifact::library::library;
use crate::shell::session_changes::tests::{bounds, click, tipped, toggle_menu};
use crate::shell::session_menu::tests::{finish_turn, on_in, publish_row, tool_row};
use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use tempfile::TempDir;

#[cfg(target_os = "macos")]
#[path = "artifact_live_tests.rs"]
mod live;

const PLAN: &str = "https://claude.ai/artifact/plan-1";
const NOTES: &str = "https://claude.ai/artifact/notes-2";

/// A shell with its store on disk, beside `files`.
fn shell(files: &[(&str, &str)], cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64, TempDir) {
    cx.update(crate::input::bind);
    cx.update(crate::popover::bind);
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let (window, chat) = on_in(&dir.path().join("store.db"), cx);
    (window, chat, dir)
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

/// The titles of the artifact and library tabs of the chat's panel.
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

fn act(action: impl gpui::Action, cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
    cx.run_until_parked();
}

/// Chooses the item `down` rows below the first one of the open menu.
fn choose(down: usize, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(&format!("{}enter", "down ".repeat(down)));
    cx.run_until_parked();
}

fn drawn(name: &str, cx: &mut VisualTestContext) -> bool {
    bounds(cx, name.into()).is_some()
}

/// View Source is the last item of the Share menu of what is saved.
fn view_source(cx: &mut VisualTestContext) {
    click(cx, "artifact-share".into());
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
}

/// The artifact starts right under `strip`, and the strip has its buttons.
fn one_bar(strip: &str, cx: &mut VisualTestContext) {
    let strip = bounds(cx, strip.into()).unwrap();
    assert_eq!(bounds(cx, "artifact".into()).unwrap().top(), strip.bottom());
    for button in ["artifact-reload", "artifact-share"] {
        let at = bounds(cx, button.into()).unwrap();
        assert!(
            at.top() >= strip.top() && at.bottom() <= strip.bottom(),
            "{button}"
        );
    }
    assert!(!drawn("artifact-header", cx) && !drawn("artifact-title", cx));
}

/// The Share menu of the artifact in front copies its link.
fn copies_the_link(cx: &mut VisualTestContext) {
    click(cx, "artifact-share".into());
    choose(0, cx);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(PLAN));
    assert!(drawn("artifact-note", cx));
}

/// The titles the library's tab lists, from its rows.
fn listed(cx: &mut VisualTestContext) -> usize {
    (0..20)
        .take_while(|ix| drawn(&format!("library-row-{ix}"), cx))
        .count()
}

fn front(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> ReviewTab {
    window
        .update(cx, |shell, _, _| {
            let pane = shell.panel_tab().or(shell.workspace.active).unwrap();
            shell.workspace.reviews[&pane].tabs[0].clone()
        })
        .unwrap()
}

#[gpui::test]
fn every_way_in_opens_the_same_tab(cx: &mut TestAppContext) {
    let page = "<title>A week away</title><p>Day one";
    let (window, chat, dir) = shell(&[("plan.html", page)], cx);
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);

    toggle_menu(cx, window, chat);
    assert!(tipped(cx, "session-menu-output-0".into()));
    click(cx, "session-menu-output-0".into());
    assert_eq!(titles(window, chat, cx), ["A week away"]);
    assert!(drawn("artifact-share", cx));
    window
        .update(cx, |shell, _, cx| {
            let pane = shell.panel_tab().unwrap();
            assert!(shell.reviews[&pane].read(cx).shows_native_page(cx));
        })
        .unwrap();
    let first = tabs(window, chat, cx);
    follow(PLAN, cx);
    assert_eq!(tabs(window, chat, cx), first);

    close_all(window, chat, cx);
    follow("https://claude.ai/artifact/plan-1?from=chat", cx);
    assert_eq!(titles(window, chat, cx), ["A week away"]);

    close_all(window, chat, cx);
    window
        .update(cx, |shell, w, cx| {
            shell.run_side_row(chat, "artifacts", w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    click(cx, "library-row-0".into());
    assert_eq!(titles(window, chat, cx), ["Artifacts", "A week away"]);
    // And back.
    act(OpenArtifacts, cx);
    assert_eq!(titles(window, chat, cx), ["Artifacts", "A week away"]);
    assert!(matches!(front(window, cx), ReviewTab::Library { .. }));
}

/// Every way a click on a link reaches the app: a reply, a terminal and the
/// other views, what always opens in SOCode, and what never does.
const CLICKS: [fn(&str, &mut Window, &mut App); 4] = [
    |url, window, cx| browser_links::open_reply_link(url, false, window, cx),
    |url, window, cx| browser_links::open_link(url, false, window, cx),
    |url, window, cx| browser_links::open_in_app(url, window, cx),
    |url, _, cx| browser_links::open_outside(url, cx),
];

fn links_open_the_tab(panel: bool, cx: &mut TestAppContext) {
    let (window, chat, _dir) = shell(&[], cx);
    window
        .update(cx, |shell, _, cx| {
            let preferences = &mut shell.workspace.preferences;
            preferences.session_side_panel = panel;
            // Neither the question nor a rule comes before it.
            preferences.browser_links_asked = false;
            browser_links::add_route(
                &mut preferences.browser_link_routes,
                browser_links::link_match("domain", "claude.ai").unwrap(),
                browser_links::LinkTarget::Browser,
            );
            shell.apply_preferences(cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for (ix, click_link) in CLICKS.into_iter().enumerate() {
        let link = format!("https://claude.ai/artifact/unknown-{ix}");
        cx.update(|window, cx| click_link(&link, window, cx));
        cx.run_until_parked();
        let shown = front(window, cx);
        assert!(
            matches!(&shown, ReviewTab::Artifact { url, .. } if *url == link),
            "{link}: {shown:?}"
        );
        assert!(drawn("artifact-notice", cx) && !cx.has_pending_prompt());
        click(cx, "artifact-notice-copy".into());
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(copied, Some(link));
    }
    tabs(window, chat, cx);
    assert_eq!(cx.opened_url(), None);
    click(cx, "artifact-notice-open".into());
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://claude.ai/artifact/unknown-3")
    );
}

#[gpui::test]
fn a_link_to_any_artifact_opens_its_tab_and_never_a_browser(cx: &mut TestAppContext) {
    links_open_the_tab(true, cx);
}

#[gpui::test]
fn without_the_side_panel_a_link_to_any_artifact_opens_its_tab_too(cx: &mut TestAppContext) {
    links_open_the_tab(false, cx);
}

#[gpui::test]
fn without_the_side_panel_the_library_is_a_tab(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.html", "<p>Day one")], cx);
    window
        .update(cx, |shell, _, cx| {
            shell.workspace.preferences.session_side_panel = false;
            shell.apply_preferences(cx);
        })
        .unwrap();
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(PLAN, cx);
    assert!(matches!(front(window, cx), ReviewTab::Artifact { url, .. } if url == PLAN));
    act(OpenArtifacts, cx);
    assert!(matches!(front(window, cx), ReviewTab::Library { .. }));
    assert_eq!(listed(cx), 1);
    assert!(tabs(window, chat, cx).is_empty());
}

#[gpui::test]
fn a_document_is_listed_and_shows_only_text_a_call_holds(cx: &mut TestAppContext) {
    let (window, chat, _dir) = shell(&[], cx);
    let trip = "https://claude.ai/artifact/trip-3";
    let docs = |tool: &str, input: serde_json::Value| {
        let answer = serde_json::json!({"verdict": "ok", "frame": {"artifactUrl": trip}});
        let name = format!("mcp__claude_ai_Claude_Docs__{tool}");
        tool_row(&name, input, &format!("{answer}\n\nMore for the agent."))
    };
    let run = |row, cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, cx| finish_turn(shell, chat, vec![row], cx))
            .unwrap();
        cx.run_until_parked();
    };
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let made = serde_json::json!({"name": "Trip notes", "doc": {"markdown": "# Trip\n\nMonday."}});
    let make = serde_json::json!({"batch": [], "container": {"kind": "project", "create": made}});
    run(docs("batch", make), cx);
    act(OpenArtifacts, cx);
    assert_eq!(listed(cx), 1);
    click(cx, "library-row-0".into());
    assert_eq!(titles(window, chat, cx), ["Artifacts", "Trip notes"]);
    assert!(drawn("artifact-as-of", cx) && !drawn("artifact-notice", cx));

    // Changed since, the text is not the document any more.
    run(docs("update", serde_json::json!({"ref": {}})), cx);
    assert!(drawn("artifact-notice", cx) && !drawn("artifact-as-of", cx));
    assert_eq!(titles(window, chat, cx), ["Artifacts", "Trip notes"]);
    act(OpenArtifacts, cx);
    assert_eq!(listed(cx), 1);
}

#[gpui::test]
fn each_version_is_kept_and_the_open_tab_shows_the_new_one(cx: &mut TestAppContext) {
    let files = [
        ("plan.html", "<title>Draft</title>"),
        ("final.md", "# Final\n\nDay one"),
    ];
    let (window, chat, dir) = shell(&files, cx);
    let plan = file(&dir, "plan.html");
    publish(window, chat, &[(&plan, PLAN)], cx);
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let cx = &mut cx;
    follow(PLAN, cx);
    let open = tabs(window, chat, cx);
    assert_eq!(open[0].1, "Draft");
    assert!(!drawn("artifact-versions", cx));

    std::fs::write(&plan, "<title>Second draft</title>").unwrap();
    // Not before it is published.
    click(cx, "artifact-reload".into());
    assert_eq!(tabs(window, chat, cx), open);
    publish(window, chat, &[(&plan, PLAN)], cx);
    let id = open[0].0;
    assert_eq!(tabs(window, chat, cx), [(id, "Second draft".to_owned())]);

    publish(window, chat, &[(&file(&dir, "final.md"), PLAN)], cx);
    assert_eq!(tabs(window, chat, cx), [(id, "final".to_owned())]);
    window
        .update(cx, |shell, _, cx| {
            // SOCode draws Markdown itself.
            assert!(!shell.reviews[&id].read(cx).shows_native_page(cx));
            assert_eq!(shell.artifacts(chat, cx).len(), 1);
        })
        .unwrap();

    // An older one is still there; the next publish does not take it away.
    assert!(tipped(cx, "artifact-versions".into()));
    click(cx, "artifact-versions".into());
    choose(2, cx);
    assert_eq!(tabs(window, chat, cx)[0].1, "Draft");
    publish(window, chat, &[(&plan, PLAN)], cx);
    assert_eq!(tabs(window, chat, cx)[0].1, "Draft");
    click(cx, "artifact-versions".into());
    choose(0, cx);
    assert_eq!(tabs(window, chat, cx)[0].1, "Second draft");
}

#[gpui::test]
fn it_outlives_its_file_and_its_chat(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.md", "# Plan")], cx);
    let plan = file(&dir, "plan.md");
    publish(window, chat, &[(&plan, PLAN)], cx);
    std::fs::remove_file(&plan).unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(PLAN, cx);
    assert!(!drawn("artifact-notice", cx));
    // The source is SOCode's copy then.
    view_source(cx);
    let ReviewTab::File { path, .. } = front(window, cx) else {
        panic!("the source is a file")
    };
    assert!(path.contains("store.db.artifacts"), "{path}");
    let kept =
        |cx: &mut VisualTestContext| cx.update(|_, cx| library(cx).read(cx).entries(cx).remove(0));
    assert_eq!(kept(cx).kept.unwrap().1, chat);
    window
        .update(cx, |shell, _, cx| {
            locked(&shell.store).unwrap().delete(chat).unwrap();
            shell.session_summaries.remove(&chat);
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    assert!(kept(cx).saved);
}

#[gpui::test]
fn what_is_not_saved_says_so_and_offers_claude(cx: &mut TestAppContext) {
    let files = [
        ("board.html", "<script>window.claude.mcp</script>"),
        ("sheet.json", "{}"),
    ];
    let (window, chat, dir) = shell(&files, cx);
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
        assert!(drawn(notice, cx), "{url}");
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
    let saved = cx.update(|_, cx| library(cx).read(cx).entry(PLAN, cx).unwrap().saved);
    assert!(!saved);

    // Nothing to view the source of: the menu ends with claude.ai.
    follow(PLAN, cx);
    click(cx, "artifact-share".into());
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some(PLAN));

    // Back again, Reload shows it.
    std::fs::write(&gone, "<title>Found</title>").unwrap();
    click(cx, "artifact-reload".into());
    assert!(!drawn("artifact-notice", cx));
    assert_eq!(titles(window, chat, cx)[0], "Found");
}

#[gpui::test]
fn share_copies_opens_and_saves(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("notes.html", "<title>Q/A</title><p>Hi")], cx);
    let notes = file(&dir, "notes.html");
    publish(window, chat, &[(&notes, NOTES)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(NOTES, cx);
    for button in ["reload", "share"] {
        assert!(tipped(cx, format!("artifact-{button}")), "{button}");
    }
    assert!(!drawn("artifact-note", cx));
    click(cx, "artifact-share".into());
    choose(0, cx);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(NOTES));
    assert!(drawn("artifact-note", cx));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(7));
    cx.run_until_parked();
    assert!(!drawn("artifact-note", cx));

    click(cx, "artifact-share".into());
    choose(1, cx);
    assert_eq!(cx.opened_url().as_deref(), Some(NOTES));

    click(cx, "artifact-share".into());
    choose(2, cx);
    let to = dir.path().join("saved.html");
    cx.simulate_new_path_selection(|_| Some(to.clone()));
    cx.run_until_parked();
    let saved = std::fs::read_to_string(&to).unwrap();
    assert!(saved.starts_with("<!doctype html>") && saved.contains("<p>Hi"));
    assert!(drawn("artifact-note", cx));
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "<title>Q/A</title><p>Hi"
    );

    view_source(cx);
    assert!(matches!(front(window, cx), ReviewTab::File { path, .. } if path == notes));
}

#[gpui::test]
fn the_side_panel_strip_is_the_only_bar_of_an_artifact(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.html", "<p>Day one")], cx);
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    let strip_height = window
        .update(cx, |shell, _, _| shell.strip_height())
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(PLAN, cx);
    // Its buttons are in the row of the strip's own, before them.
    let own = bounds(cx, format!("session-panel-move-{chat}")).unwrap();
    for button in ["artifact-reload", "artifact-share"] {
        let at = bounds(cx, button.into()).unwrap();
        assert!(
            at.top() >= own.top() && at.bottom() <= own.bottom(),
            "{button}"
        );
        assert!(at.right() <= own.left(), "{button}");
    }
    assert!(!drawn("artifact-header", cx) && !drawn("artifact-title", cx));
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    let top = bounds(cx, "artifact".into()).unwrap().top();
    assert_eq!(top - panel.top(), px(strip_height));

    // With another tab in front they are gone.
    act(OpenArtifacts, cx);
    assert!(!drawn("artifact-reload", cx) && !drawn("artifact-share", cx));
}

#[gpui::test]
fn every_other_strip_has_the_buttons_of_its_artifact(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.html", "<p>Day one")], cx);
    window
        .update(cx, |shell, _, cx| {
            shell.workspace.preferences.session_side_panel = false;
            shell.apply_preferences(cx);
        })
        .unwrap();
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    follow(PLAN, visual);
    let pane = window
        .update(visual, |shell, _, _| shell.workspace.active.unwrap())
        .unwrap();

    // A tab among the chat's, then a split beside it.
    one_bar(&format!("group-strip-{pane}"), visual);
    copies_the_link(visual);
    window
        .update(visual, |shell, w, cx| {
            shell.split_tab_out(pane, chat, Edge::Right, w, cx)
        })
        .unwrap();
    visual.run_until_parked();
    one_bar(&format!("group-strip-{pane}"), visual);
    click(visual, "artifact-reload".into());

    // A window of its own.
    window
        .update(visual, |shell, w, cx| {
            shell.move_to_new_window(pane, None, w, cx)
        })
        .unwrap();
    visual.run_until_parked();
    let detached = window
        .update(visual, |shell, _, _| {
            let window = shell.workspace.window_of(pane).expect("a detached tab");
            shell.detached.open[&window].handle
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(detached.into(), cx);
    cx.run_until_parked();
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("x".into())));
    one_bar("detached-strip", cx);
    click(cx, "artifact-reload".into());
    copies_the_link(cx);
}

#[gpui::test]
fn the_library_lists_filters_and_searches(cx: &mut TestAppContext) {
    let files = [
        ("plan.html", "<title>Trip</title>"),
        ("notes.md", "# Notes"),
    ];
    let (window, chat, dir) = shell(&files, cx);
    let elsewhere = "https://claude.ai/artifact/else-4";
    let other = window
        .update(cx, |shell, _, _| {
            let other = |chat: &&Session| chat.cwd == "/work/another-project";
            shell.session_summaries.values().find(other).unwrap().id
        })
        .unwrap();
    {
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        click(cx, format!("side-panel-toggle-{chat}"));
        click(cx, "side-panel-row-artifacts".into());
        assert!(drawn("library-empty", cx));
    }
    publish(window, chat, &[(&file(&dir, "plan.html"), PLAN)], cx);
    publish(window, chat, &[(&file(&dir, "notes.md"), NOTES)], cx);
    publish(window, other, &[(&file(&dir, "notes.md"), elsewhere)], cx);
    window
        .update(cx, |shell, _, cx| {
            let monos = shell.monos.clone().unwrap();
            monos.update(cx, |monos, cx| {
                let document = |id: &str, kind: &str, title: &str| socode_core::mono::Document {
                    id: id.into(),
                    kind: kind.into(),
                    title: title.into(),
                    summary: String::new(),
                    body: "# Report".into(),
                    created_at: 1,
                    updated_at: 1,
                };
                monos.roster.monos.push(socode_core::mono::Mono {
                    name: "Ada".into(),
                    projects: vec!["/work/monocode".into()],
                    documents: vec![
                        document("report", "document", "Weekly report"),
                        document("chart", "visual", "Chart"),
                    ],
                    ..Default::default()
                });
                cx.emit(crate::monos::Changed);
            });
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let names = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.update(|_, cx| {
            (library(cx).read(cx).entries(cx).into_iter())
                .map(|entry| entry.title)
                .collect()
        })
    };
    assert_eq!(names(cx), ["notes", "notes", "Trip", "Weekly report"]);
    let count = window.update(cx, |shell, _, cx| shell.library_count(cx));
    assert_eq!(count.unwrap(), 3);

    // This project, this chat, every project.
    assert!(!drawn("library-empty", cx));
    assert_eq!(listed(cx), 3);
    let (row, all) = (
        bounds(cx, "library-row-0".into()),
        bounds(cx, "library".into()),
    );
    assert_eq!(row.unwrap().size.width, all.unwrap().size.width - px(8.));
    click(cx, "library-filter".into());
    choose(0, cx);
    assert_eq!(listed(cx), 2);
    click(cx, "library-filter".into());
    choose(2, cx);
    assert_eq!(listed(cx), 4);

    // This chat's come first, so the other project's newest is third.
    click(cx, "library-row-2".into());
    assert!(matches!(front(window, cx), ReviewTab::Artifact { url, .. } if url == elsewhere));
    act(OpenArtifacts, cx);

    cx.simulate_input("report");
    cx.run_until_parked();
    assert_eq!(listed(cx), 1);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let ReviewTab::Artifact { url, title, .. } = front(window, cx) else {
        panic!("the document is open")
    };
    assert_eq!(
        (url.as_str(), title.as_str()),
        ("mono:report", "Weekly report")
    );
    assert!(!drawn("artifact-notice", cx));
    act(OpenArtifacts, cx);
    cx.simulate_input(" of nothing");
    cx.run_until_parked();
    assert!(drawn("library-empty", cx));
}

#[gpui::test]
fn a_row_goes_to_its_chat_and_is_removed_after_asking(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.md", "# Plan")], cx);
    let plan = file(&dir, "plan.md");
    publish(window, chat, &[(&plan, PLAN)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    act(OpenArtifacts, cx);
    let menu = |cx: &mut VisualTestContext| {
        let at = bounds(cx, "library-row-0".into()).unwrap().center();
        cx.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
        cx.run_until_parked();
    };
    menu(cx);
    choose(1, cx);
    let shown = front(window, cx);
    assert!(
        matches!(&shown, ReviewTab::File { path, .. } if *path == plan),
        "{shown:?}"
    );
    act(OpenArtifacts, cx);
    menu(cx);
    choose(3, cx);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(PLAN));

    // Another chat in front, then back to the one that made it.
    let other = window
        .update(cx, |shell, w, cx| {
            let made = (locked(&shell.store).unwrap())
                .create("codex", &shell.workspace.project)
                .unwrap();
            let id = made.id;
            shell.add(made, cx);
            shell.open(id, w, cx);
            id
        })
        .unwrap();
    cx.run_until_parked();
    act(OpenArtifacts, cx);
    menu(cx);
    choose(2, cx);
    let active = |cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, _| shell.workspace.active)
            .unwrap()
    };
    assert_eq!(active(cx), Some(chat));
    assert_ne!(chat, other);

    // Without its chat there is no way to it, and Copy Link is third.
    window
        .update(cx, |shell, _, cx| {
            shell.session_summaries.remove(&chat);
            cx.notify();
        })
        .unwrap();
    act(OpenArtifacts, cx);
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("x".into())));
    menu(cx);
    choose(2, cx);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(PLAN));

    let copy = cx.update(|_, cx| {
        let library = library(cx);
        let kept = library.read(cx).find(PLAN).unwrap();
        kept.versions[0].file.clone().unwrap()
    });
    for (answer, left) in [("Cancel", 1), ("Remove", 0)] {
        menu(cx);
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        assert_eq!(listed(cx), left);
        assert_eq!(copy.exists(), left == 1);
    }
    // The agent's own file is not SOCode's to delete.
    assert!(std::path::Path::new(&plan).exists());
}
