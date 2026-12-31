//! An artifact without a saved copy, read on claude.ai after one sign-in. The
//! page is fake: its events are sent by hand, and no Chromium runs.
use super::*;
use crate::shell::session_menu::Output;
use crate::{
    artifact::{ArtifactView, live},
    browser::{BrowserPage, Profile},
};
use socode_cef::BrowserEvent;

const REPORT: &str = "https://claude.ai/artifact/login-report-9";
const LOGIN: &str = "https://claude.ai/login";

fn sign_in(cx: &mut VisualTestContext) {
    let cookies = vec!["theme".into(), "sessionKey".into()];
    cx.update(|_, cx| cx.set_global(live::Cookies(cookies)));
}

fn sign_out(cx: &mut VisualTestContext) {
    cx.update(|_, cx| cx.set_global(live::Cookies(vec!["theme".into()])));
}

fn view(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Entity<ArtifactView> {
    window
        .update(cx, |shell, _, cx| {
            let pane = shell.panel_tab().or(shell.workspace.active).unwrap();
            shell.reviews[&pane].read(cx).artifact().unwrap()
        })
        .unwrap()
}

fn page(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Option<Entity<BrowserPage>> {
    let view = view(window, cx);
    cx.update(|_, cx| view.read(cx).live_page())
}

fn at(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    let page = page(window, cx)?;
    cx.update(|_, cx| Some(page.read(cx).url.clone()))
}

/// The page goes to `url` and finishes loading there.
fn land(window: WindowHandle<Shell>, url: &str, cx: &mut VisualTestContext) {
    let page = page(window, cx).unwrap();
    let loading = |loading| BrowserEvent::Loading {
        loading,
        can_go_back: false,
        can_go_forward: false,
    };
    for event in [
        loading(true),
        BrowserEvent::Address(url.into()),
        loading(false),
    ] {
        cx.update(|_, cx| page.update(cx, |page, cx| page.on_event(event, cx)));
    }
    cx.run_until_parked();
}

fn page_drawn(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> bool {
    let view = view(window, cx);
    cx.update(|_, cx| view.read(cx).shows_page())
}

/// The artifact at `url`, shown on claude.ai's page.
fn show(
    window: WindowHandle<Shell>,
    url: &'static str,
    cx: &mut VisualTestContext,
) -> Entity<BrowserPage> {
    sign_in(cx);
    follow(url, cx);
    land(window, url, cx);
    assert!(page_drawn(window, cx));
    page(window, cx).unwrap()
}

fn send(page: &Entity<BrowserPage>, event: BrowserEvent, cx: &mut VisualTestContext) {
    cx.update(|_, cx| page.update(cx, |page, cx| page.on_event(event, cx)));
    cx.run_until_parked();
}

/// What Chromium says when it kept a page from going to `url`.
fn leaves(url: &str, user_gesture: bool) -> BrowserEvent {
    BrowserEvent::LeaveRequested {
        url: url.into(),
        user_gesture,
    }
}

/// Web links open without the first one's question.
fn links_were_asked_about(window: WindowHandle<Shell>, cx: &mut VisualTestContext) {
    window
        .update(cx, |shell, _, cx| {
            shell.workspace.preferences.browser_links_asked = true;
            shell.apply_preferences(cx);
        })
        .unwrap();
}

#[gpui::test]
fn one_sign_in_goes_on_to_the_artifact(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(REPORT, cx);
    assert!(page(window, cx).is_none());
    click(cx, "artifact-connect".into());
    assert_eq!(at(window, cx).as_deref(), Some(LOGIN));
    let profile = page(window, cx).map(|page| cx.update(|_, cx| page.read(cx).profile()));
    assert_eq!(profile, Some(Profile::Default));
    assert!(drawn("artifact-sign-in", cx) && !drawn("artifact-notice", cx));

    // Elsewhere for the sign-in, and back without one.
    for step in [
        "https://accounts.example.com/pick",
        LOGIN,
        "https://claude.ai/",
    ] {
        land(window, step, cx);
        assert_eq!(at(window, cx).as_deref(), Some(step));
        assert!(drawn("artifact-sign-in", cx));
    }

    sign_in(cx);
    land(window, "https://claude.ai/new", cx);
    assert_eq!(at(window, cx).as_deref(), Some(REPORT));
    assert!(!drawn("artifact-sign-in", cx) && !page_drawn(window, cx));
    land(window, REPORT, cx);
    assert!(page_drawn(window, cx));
    assert_eq!(at(window, cx).as_deref(), Some(REPORT));
}

#[gpui::test]
fn a_sign_in_can_be_left(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(REPORT, cx);
    click(cx, "artifact-connect".into());
    click(cx, "artifact-cancel-sign-in".into());
    assert!(page(window, cx).is_none() && drawn("artifact-connect", cx));
}

#[gpui::test]
fn who_is_signed_in_already_needs_no_step(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    // As a sign-in in the browser or an import from another one leaves it.
    sign_in(cx);
    follow(REPORT, cx);
    assert_eq!(at(window, cx).as_deref(), Some(REPORT));
    assert!(!drawn("artifact-notice", cx) && !page_drawn(window, cx));
    land(window, REPORT, cx);
    assert!(page_drawn(window, cx) && !drawn("artifact-sign-in", cx));
}

#[gpui::test]
fn an_expired_session_asks_to_connect_and_shows_no_login(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    // The cookie is still there, but claude.ai does not take it.
    sign_in(cx);
    follow(REPORT, cx);
    land(window, &format!("{LOGIN}?from=artifact"), cx);
    assert!(page(window, cx).is_none() && drawn("artifact-connect", cx));

    // Or claude.ai took it away and stays at the address.
    follow("https://claude.ai/artifact/other-10", cx);
    sign_out(cx);
    land(window, "https://claude.ai/artifact/other-10", cx);
    assert!(page(window, cx).is_none() && drawn("artifact-connect", cx));

    // Or it ends while the page shows.
    sign_in(cx);
    follow("https://claude.ai/artifact/third-11", cx);
    land(window, "https://claude.ai/artifact/third-11", cx);
    assert!(page_drawn(window, cx));
    land(window, LOGIN, cx);
    assert!(page(window, cx).is_none() && drawn("artifact-connect", cx));
}

#[gpui::test]
fn a_saved_copy_needs_no_sign_in_and_may_show_the_live_page(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.md", "# Plan")], cx);
    publish(window, chat, &[(&file(&dir, "plan.md"), PLAN)], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    sign_in(cx);
    follow(PLAN, cx);
    assert!(page(window, cx).is_none() && !drawn("artifact-notice", cx));
    let connected =
        |cx: &mut VisualTestContext| cx.update(|_, cx| live::claude(cx).read(cx).connected());
    // Nobody even looked.
    assert_eq!(connected(cx), None);

    follow(REPORT, cx);
    assert_eq!(connected(cx), Some(true));
    follow(PLAN, cx);
    let toggle = |cx: &mut VisualTestContext| {
        click(cx, "artifact-share".into());
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
    };
    toggle(cx);
    assert_eq!(at(window, cx).as_deref(), Some(PLAN));
    toggle(cx);
    assert!(page(window, cx).is_none() && !drawn("artifact-notice", cx));

    // The session ends: back to the copy.
    toggle(cx);
    land(window, LOGIN, cx);
    assert!(page(window, cx).is_none() && !drawn("artifact-notice", cx));
}

#[gpui::test]
fn disconnect_asks_first_and_leaves_the_page(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    sign_in(cx);
    follow(REPORT, cx);
    land(window, REPORT, cx);
    for (answer, stays) in [("Cancel", true), ("Disconnect", false)] {
        cx.update(live::ask_disconnect);
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        assert_eq!(page(window, cx).is_some(), stays);
        assert_eq!(drawn("artifact-connect", cx), !stays);
        let kept = cx.update(|_, cx| !cx.global::<live::Cookies>().0.is_empty());
        assert_eq!(kept, stays);
    }
}

#[gpui::test]
fn a_window_the_sign_in_opens_is_a_browser_tab(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    follow(REPORT, cx);
    click(cx, "artifact-connect".into());
    let login = page(window, cx).unwrap();
    let url = "https://accounts.example.com/pick";
    let opened = BrowserEvent::PopupOpened {
        id: 1,
        url: url.into(),
        foreground: true,
    };
    send(&login, opened, cx);
    let panes: Vec<String> = window
        .update(cx, |shell, _, _| {
            let panes = shell.workspace.browser_panes.values();
            panes.map(|pane| pane.url.clone()).collect()
        })
        .unwrap();
    assert_eq!(panes, [url]);
}

#[gpui::test]
fn a_window_the_artifact_opens_is_a_link(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    links_were_asked_about(window, cx);
    let report = show(window, REPORT, cx);
    let url = "https://example.com/x";
    let opened = BrowserEvent::PopupOpened {
        id: 1,
        url: url.into(),
        foreground: true,
    };
    send(&report, opened, cx);
    assert_eq!(cx.opened_url().as_deref(), Some(url));
    let panes = window.update(cx, |shell, _, _| shell.workspace.browser_panes.len());
    assert_eq!(panes.unwrap(), 0);
}

#[gpui::test]
fn a_link_in_the_artifact_opens_beside_it(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    links_were_asked_about(window, cx);
    let report = show(window, REPORT, cx);
    let other = "https://claude.ai/artifact/other-10";
    let web = "https://example.com/x";
    let shown = |cx: &mut VisualTestContext| match front(window, cx) {
        ReviewTab::Artifact { url, .. } => url,
        _ => String::new(),
    };

    // A script, not the user.
    for url in [web, other] {
        send(&report, leaves(url, false), cx);
        assert_eq!((cx.opened_url(), shown(cx).as_str()), (None, REPORT));
    }
    send(&report, leaves(web, true), cx);
    assert_eq!(cx.opened_url().as_deref(), Some(web));
    assert!(shown(cx) == REPORT && page_drawn(window, cx));

    send(&report, leaves(other, true), cx);
    assert_eq!(shown(cx), other);
    assert_eq!(cx.opened_url().as_deref(), Some(web));
    assert_eq!(cx.update(|_, cx| report.read(cx).url.clone()), REPORT);
}

#[gpui::test]
fn a_shown_artifact_that_needs_a_sign_in_asks_to_connect(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for (url, user_gesture) in [
        (REPORT, false),
        ("https://claude.ai/artifact/other-10", true),
    ] {
        let shown = show(window, url, cx);
        send(&shown, leaves(&format!("{LOGIN}?from=x"), user_gesture), cx);
        assert!(page(window, cx).is_none() && drawn("artifact-connect", cx));
    }
}

#[gpui::test]
fn another_page_of_claude_ai_is_not_shown(cx: &mut TestAppContext) {
    const NEW: &str = "https://claude.ai/new";
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    sign_in(cx);
    follow(REPORT, cx);
    // While it opens, then once it is shown.
    for _ in 0..2 {
        land(window, NEW, cx);
        assert!(!page_drawn(window, cx) && drawn("artifact-notice", cx));
        assert!(!drawn("artifact-connect", cx));

        click(cx, "artifact-reload".into());
        assert_eq!(at(window, cx).as_deref(), Some(REPORT));
        assert!(!page_drawn(window, cx) && !drawn("artifact-notice", cx));
        land(window, REPORT, cx);
        assert!(page_drawn(window, cx));
    }
}

#[gpui::test]
fn an_artifacts_address_may_have_a_title_and_a_sub_path(cx: &mut TestAppContext) {
    let (window, _, _dir) = shell(&[], cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    sign_in(cx);
    follow("https://claude.ai/artifact/a1B2c3D4e5F6g7H8i9J0k1", cx);
    for path in [
        "artifact/trip-notes-a1B2c3D4e5F6g7H8i9J0k1",
        "artifact/a1B2c3D4e5F6g7H8i9J0k1/edit",
    ] {
        land(window, &format!("https://claude.ai/{path}"), cx);
        assert!(page_drawn(window, cx), "{path}");
    }
}

#[gpui::test]
fn a_running_turn_lists_what_it_made_first(cx: &mut TestAppContext) {
    let (window, chat, dir) = shell(&[("plan.html", "<p>Day one")], cx);
    let notes = file(&dir, "notes.md");
    let docs = |name: &str, url: &str| {
        let make = serde_json::json!({"batch": [], "container": {"kind": "project",
            "create": {"name": name, "doc": {"markdown": "# Trip"}}}});
        let answer = serde_json::json!({"frame": {"artifactUrl": url}});
        tool_row(
            "mcp__claude_ai_Claude_Docs__batch",
            make,
            &answer.to_string(),
        )
    };
    let rows = vec![
        publish_row(&file(&dir, "plan.html"), PLAN),
        tool_row("Write", serde_json::json!({"file_path": notes}), ""),
        docs("Trip notes", NOTES),
    ];
    window
        .update(cx, |shell, _, cx| {
            shell.sessions[&chat].update(cx, |chat, _| chat.busy = true);
            finish_turn(shell, chat, rows, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let listed = window
        .update(cx, |shell, _, cx| {
            // A closed panel stays closed.
            assert!(!shell.session_menu_open(chat) && !shell.side_shown(chat));
            (shell.menu_outputs(chat, cx).into_iter())
                .map(|output| match output {
                    Output::File { path, .. } => project_name(&path),
                    Output::Artifact { title, .. } | Output::Visual { title, .. } => title,
                })
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(listed, ["Trip notes", "plan", "notes.md"]);

    toggle_menu(cx, window, chat);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, "session-menu-output-0".into());
    assert!(matches!(front(window, cx), ReviewTab::Artifact { url, .. } if url == NOTES));
    let busy = window.update(cx, |shell, _, cx| shell.sessions[&chat].read(cx).busy);
    assert!(busy.unwrap());
}
