//! The side menu lists only what belongs to its own session.
use super::super::session_changes::tests::tipped;
use super::*;
use crate::shell::tests::window;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, size};
use socode_core::{git::Worktree, transcript::Row};
use std::time::Duration;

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

fn bounds(cx: &mut VisualTestContext, name: String) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(Box::leak(name.into_boxed_str()))
}

fn click(cx: &mut VisualTestContext, name: String) {
    let at = bounds(cx, name.clone()).unwrap_or_else(|| panic!("{name} is drawn"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

/// The ids and labels of what `target`'s menu offers.
fn offered(
    shell: &Shell,
    target: &MenuTarget,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Vec<(String, String)> {
    let (_, items, _, _) = shell.menu_items(target, &mut Vec::new(), window, cx);
    (items.into_iter())
        .filter_map(|item| match item {
            MenuItem::Action(action) => Some((action.id.to_string(), action.label.to_string())),
            _ => None,
        })
        .collect()
}

fn ids(offered: &[(String, String)]) -> Vec<&str> {
    offered.iter().map(|(id, _)| id.as_str()).collect()
}

fn repository_label(
    shell: &Shell,
    chat: i64,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Option<String> {
    (offered(shell, &MenuTarget::SessionFolder(chat), window, cx).into_iter())
        .find(|(id, _)| id == "repository")
        .map(|(_, label)| label)
}

fn copied(cx: &App) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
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

const PAGE: &str = "https://claude.ai/artifact/abc-123";

fn tool_row(name: &str, input: serde_json::Value, output: &str) -> Row {
    let mut call = ToolCall::new("call", name);
    call.input = input.to_string();
    call.output = output.into();
    call.state = ToolState::Completed;
    Row {
        role: "tool".into(),
        text: serde_json::to_string(&call).unwrap(),
        first: true,
        sent_at: None,
    }
}

fn publish_row(path: &str, url: &str) -> Row {
    tool_row(
        "Artifact",
        serde_json::json!({"file_path": path}),
        &format!("Published {path} at {url} (Version 1, private)"),
    )
}

/// Adds `rows` to the chat as a finished turn does.
fn finish_turn(shell: &mut Shell, chat: i64, mut rows: Vec<Row>, cx: &mut Context<Shell>) {
    let prompt = Row {
        role: "user".into(),
        text: "Make it".into(),
        first: true,
        sent_at: None,
    };
    rows.insert(0, prompt);
    shell.sessions[&chat].update(cx, |session, cx| {
        session.transcript.update(cx, |transcript, cx| {
            let at = transcript.source_rows().len();
            transcript.patch(at, rows, cx);
        });
        session.sync_review(cx);
    });
    cx.notify();
}

#[test]
fn only_a_finished_publish_call_is_an_artifact() {
    let input = r#"{"file_path": "/work/trip-plan.html"}"#;
    let output = format!("Published /work/trip-plan.html at {PAGE} (Version 1, private)");
    let artifact = |url: &str, title: &str, tooltip: &str| {
        Some((url.to_owned(), title.to_owned(), tooltip.to_owned()))
    };
    assert_eq!(
        published_artifact("Artifact", input, &output, true),
        artifact(PAGE, "trip-plan", PAGE)
    );
    let described = r#"{"file_path": "/work/trip-plan.html", "description": "A week away"}"#;
    assert_eq!(
        published_artifact("Artifact", described, &output, true),
        artifact(PAGE, "trip-plan", "A week away")
    );
    for end in ["", "\nShare it from the page.", "(Version 2)"] {
        let output = format!("Published /work/trip-plan.html at {PAGE}{end}");
        let found = published_artifact("Artifact", input, &output, true);
        assert_eq!(found.unwrap().0, PAGE, "{end:?}");
    }

    let elsewhere = "Published /work/trip-plan.html at https://example.com/artifact/abc-123";
    let other_page = "Published /work/trip-plan.html at https://claude.ai/settings";
    let help = format!("See {PAGE} for an example.");
    for (name, input, output, completed) in [
        ("Artifact", r#"{"action": "quickstart"}"#, &*output, true),
        ("Artifact", r#"{"action": "read"}"#, &*output, true),
        ("Artifact", input, &*output, false),
        ("Artifact", input, &*help, true),
        ("Artifact", input, elsewhere, true),
        ("Artifact", input, other_page, true),
        ("Write", input, &*output, true),
    ] {
        assert_eq!(
            published_artifact(name, input, output, completed),
            None,
            "{name} {input} {output}"
        );
    }
}

#[test]
fn a_detached_checkout_offers_its_commit() {
    let snapshot = Snapshot {
        current: Some("abc1234".into()),
        detached: true,
        worktrees: vec![Worktree {
            path: "/work/tree".into(),
            head: "abc1234def5678".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(
        branch_copy("abc1234", Some(&snapshot), "/work/tree"),
        (true, "abc1234def5678".into(), "Detached abc1234".into())
    );
    // Without the checkout's own entry, only the short hash is known.
    assert_eq!(
        branch_copy("abc1234", Some(&snapshot), "/work/other").1,
        "abc1234"
    );
    assert_eq!(
        branch_copy("topic", None, "/work/tree"),
        (false, "topic".into(), "topic".into())
    );
}

#[test]
fn a_tooltip_keeps_no_user_info_of_an_address() {
    for (text, clean) in [
        ("/work/monocode", "/work/monocode"),
        ("https://acme.dev/a@b", "https://acme.dev/a@b"),
        (
            "See https://someone:secret-token@acme.dev/page now",
            "See https://acme.dev/page now",
        ),
        (
            "ssh://git@acme.dev, https://t@acme.dev?x",
            "ssh://acme.dev, https://acme.dev?x",
        ),
        ("mail someone@acme.dev", "mail someone@acme.dev"),
    ] {
        assert_eq!(without_user_info(text), clean);
    }
}

#[gpui::test]
fn a_rows_tooltip_has_two_lines_and_a_buttons_has_one(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.session_details.entry(chat).or_default().branch = Some("topic".into());
            finish_turn(shell, chat, vec![publish_row("/work/plan.html", PAGE)], cx);
            shell.toggle_session_menu(chat, w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let two_lines = |cx: &mut VisualTestContext, name: String| {
        assert!(tipped(cx, name));
        cx.debug_bounds("theme-tip-detail").is_some()
    };
    for row in ["project", "folder", "branch"] {
        assert!(two_lines(cx, format!("session-menu-{row}-{chat}")), "{row}");
    }
    assert!(two_lines(cx, "session-menu-output-0".into()));
    assert!(!two_lines(cx, format!("session-menu-toggle-{chat}")));
}

#[gpui::test]
fn the_project_has_the_sidebars_icon(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let (ix, color) = window
        .update(cx, |shell, w, cx| {
            shell.toggle_session_menu(chat, w, cx);
            let project = &shell.workspace.project;
            let ix = (shell.workspace.projects.iter()).position(|path| path == project);
            let color = shell.appearance(project).color(&project_name(project));
            (ix.unwrap(), color)
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    cx.refresh().unwrap();
    for (row, side) in [
        (format!("rail-project-{ix}"), 12),
        (format!("session-menu-project-{chat}"), 16),
    ] {
        let mark = bounds(cx, format!("rail-mark-{color:06x}-{side}")).unwrap();
        assert!(bounds(cx, row).unwrap().contains(&mark.center()), "{side}");
    }
}

#[gpui::test]
fn each_session_opens_its_own_menu(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let other = add_session(shell, w, cx);
            assert!(shell.session_menu_button(chat, cx).is_some());
            shell.toggle_session_menu(chat, w, cx);
            assert!(shell.session_menu_open(chat, cx));
            assert!(!shell.session_menu_open(other, cx));
            shell.toggle_session_menu(chat, w, cx);
            assert!(!shell.session_menu_open(chat, cx));
        })
        .unwrap();
}

#[gpui::test]
fn without_the_setting_there_is_no_menu(cx: &mut TestAppContext) {
    let (window, _, chat) = window(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.open(chat, w, cx);
            shell.toggle_session_menu(chat, w, cx);
            assert!(!shell.session_menu_open(chat, cx));
            assert!(shell.session_menu_button(chat, cx).is_none());
        })
        .unwrap();
}

#[gpui::test]
fn the_menu_has_a_column_in_a_wide_pane_and_lies_over_a_narrow_one(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-{chat}")).is_none());
    click(cx, format!("session-menu-toggle-{chat}"));
    let pane = bounds(cx, format!("pane-{chat}")).unwrap();
    let menu = bounds(cx, format!("session-menu-{chat}")).unwrap();
    assert_eq!(menu.size.width, px(MENU_WIDTH));
    assert_eq!(menu.right(), pane.right());
    window
        .update(cx, |shell, _, cx| assert!(shell.menu_docked(chat, cx)))
        .unwrap();

    // A page beside the chat: the three still fit side by side.
    window.update(cx, new_page).unwrap();
    cx.run_until_parked();
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    let menu = bounds(cx, format!("session-menu-{chat}")).unwrap();
    assert_eq!(panel.right(), menu.left());

    cx.simulate_resize(size(px(900.), px(700.)));
    cx.run_until_parked();
    cx.refresh().unwrap();
    let pane = bounds(cx, format!("pane-{chat}")).unwrap();
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    let card = bounds(cx, format!("session-menu-card-{chat}")).unwrap();
    window
        .update(cx, |shell, _, cx| assert!(!shell.menu_docked(chat, cx)))
        .unwrap();
    assert_eq!(panel.right(), pane.right());
    assert_eq!(pane.right() - card.right(), px(6.));
    assert!(card.left() > pane.left() && card.top() > pane.top());
    assert!(card.bottom() < pane.bottom());
    // Lying over the panel, it gets out of the way of what a row opens.
    window
        .update(cx, |shell, w, cx| {
            shell.open_menu_url(chat, "about:blank".into(), w, cx);
            assert!(!shell.session_menu_open(chat, cx));
        })
        .unwrap();
}

#[gpui::test]
fn with_nothing_made_or_changed_only_the_environment_is_listed(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-toggle-{chat}"));
    assert!(bounds(cx, format!("session-menu-environment-{chat}")).is_some());
    for name in ["outputs", "changes", "browser", "subsessions"] {
        assert!(
            bounds(cx, format!("session-menu-{name}-{chat}")).is_none(),
            "{name}"
        );
    }
}

#[gpui::test]
fn the_folder_row_opens_its_menu(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-toggle-{chat}"));
    click(cx, format!("session-menu-folder-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            let target = MenuTarget::SessionFolder(chat);
            assert!(shell.menu_open(&target));
            assert_eq!(
                ids(&offered(shell, &target, w, cx)),
                ["reveal", "copy-path", "terminal", "external-editor"]
            );
        })
        .unwrap();
}

#[gpui::test]
fn a_rows_tooltip_hides_while_its_menu_is_open(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-toggle-{chat}"));
    let folder = || format!("session-menu-folder-{chat}");
    assert!(tipped(cx, folder()));
    click(cx, folder());
    assert!(!tipped(cx, folder()));
    window
        .update(cx, |shell, _, cx| shell.close_menu(cx))
        .unwrap();
    cx.run_until_parked();
    assert!(tipped(cx, folder()));
}

#[gpui::test]
fn the_folder_menu_links_to_the_remote_without_its_credentials(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let folder = tempfile::tempdir().unwrap();
    let git = folder.path().join(".git");
    std::fs::create_dir(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let remote = |url: &str| {
        let config = format!("[remote \"origin\"]\n\turl = {url}\n");
        std::fs::write(git.join("config"), config).unwrap();
    };
    window
        .update(cx, |shell, w, cx| {
            let path = folder.path().to_string_lossy().into_owned();
            shell.session_worktrees.insert(chat, Some(path));
            assert_eq!(repository_label(shell, chat, w, cx), None);

            remote("https://someone:secret-token@github.com/acme/widgets.git");
            assert_eq!(
                repository_label(shell, chat, w, cx).as_deref(),
                Some("Open Repository on GitHub")
            );
            assert_eq!(
                shell.session_repository(chat, cx).unwrap().base,
                "https://github.com/acme/widgets"
            );

            remote("git@gitlab.com:acme/widgets.git");
            assert_eq!(
                repository_label(shell, chat, w, cx).as_deref(),
                Some("Open Repository on GitLab")
            );
        })
        .unwrap();
}

#[gpui::test]
fn the_row_menus_act_on_the_chats_worktree(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    cx.update(crate::terminal::bind);
    let worktree = "/work/monocode-worktrees/feature".to_owned();
    window
        .update(cx, |shell, w, cx| {
            shell.sessions[&chat].update(cx, |session, _| {
                session.settings.worktree_cwd = Some(worktree.clone());
            });
            shell.session_worktrees.insert(chat, Some(worktree.clone()));
            shell.run_menu(MenuTarget::SessionFolder(chat), "copy-path", None, w, cx);
            assert_eq!(copied(cx), Some(worktree.clone()));

            shell.workspace.preferences.terminal_placement = "tab".into();
            shell.run_menu(MenuTarget::SessionBranch(chat), "terminal", None, w, cx);
            let panes: Vec<_> = shell.workspace.terminal_panes.values().collect();
            assert_eq!(panes.len(), 1);
            assert_eq!((panes[0].owner, &panes[0].cwd), (chat, &worktree));

            shell.workspace.preferences.terminal_placement = "dock".into();
            shell.run_menu(MenuTarget::SessionFolder(chat), "terminal", None, w, cx);
            let dock = &shell.workspace.docks[&shell.workspace.project];
            assert_eq!(dock.terminals.last(), Some(&worktree));
        })
        .unwrap();
}

#[gpui::test]
fn the_branch_menu_copies_the_full_name(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let name = "feature/a-branch-name-far-too-long-to-fit-in-the-side-menu";
    window
        .update(cx, |shell, w, cx| {
            shell.session_details.entry(chat).or_default().branch = Some(name.into());
            shell.toggle_session_menu(chat, w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    click(cx, format!("session-menu-branch-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            let target = MenuTarget::SessionBranch(chat);
            assert!(shell.menu_open(&target));
            assert_eq!(
                ids(&offered(shell, &target, w, cx)),
                ["copy-branch", "terminal"]
            );
            shell.run_menu(target, "copy-branch", None, w, cx);
            assert_eq!(copied(cx).as_deref(), Some(name));
            // In a column of its own, the menu stays.
            assert!(shell.session_menu_open(chat, cx));
        })
        .unwrap();
}

#[gpui::test]
fn an_overlaid_menu_stays_for_a_row_menu_and_closes_on_its_item(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            new_page(shell, w, cx);
            shell.toggle_session_menu(chat, w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    cx.simulate_resize(size(px(900.), px(700.)));
    cx.run_until_parked();
    cx.refresh().unwrap();
    click(cx, format!("session-menu-folder-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            let target = MenuTarget::SessionFolder(chat);
            assert!(!shell.menu_docked(chat, cx));
            assert!(shell.menu_open(&target) && shell.session_menu_open(chat, cx));
            shell.run_menu(target, "copy-path", None, w, cx);
            assert!(!shell.session_menu_open(chat, cx));
        })
        .unwrap();
}

#[gpui::test]
fn the_menu_slides_unless_motion_is_reduced(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.toggle_session_menu(chat, w, cx);
            assert!(shell.menu_slides.is_empty());
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| cx.set_reduce_motion(false));
    window
        .update(cx, |shell, w, cx| {
            shell.toggle_session_menu(chat, w, cx);
            assert!(!shell.session_menu_open(chat, cx));
            let menu = &shell.menu_slides[&chat];
            assert_eq!(menu.slide.to, 0.);
            menu.slide.freeze_elapsed(Duration::ZERO);
        })
        .unwrap();
    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-{chat}")).is_some());
}

fn set_right_panel(cx: &mut VisualTestContext, window: WindowHandle<Shell>, open: bool) {
    window
        .update(cx, |shell, w, cx| shell.set_right_panel_open(open, w, cx))
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn a_tool_of_the_bar_takes_the_menus_place_until_it_closes(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.tool_window_bar = true;
            shell.layout_changed(cx);
            let rows = vec![publish_row("/work/plan.html", PAGE)];
            finish_turn(shell, chat, rows, cx);
            shell.toggle_session_menu(chat, w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let menu = || format!("session-menu-{chat}");
    click(cx, format!("session-menu-outputs-header-{chat}"));
    let before = bounds(cx, menu()).unwrap();

    click(cx, "tool-bar-graph".into());
    assert!(bounds(cx, "right-panel".into()).is_some());
    assert!(bounds(cx, menu()).is_none());
    window
        .update(cx, |shell, _, cx| {
            assert!(!shell.session_menu_open(chat, cx));
            // Saved while the panel is open, the menu is still the chat's.
            let project = shell.workspace.project.clone();
            let saved = shell.workspace.saved_json();
            let back = Workspace::restore(Some(&saved), &[(chat, project.clone())], &project);
            assert!(back.right_panel_open && back.session_panels[&chat].menu);
        })
        .unwrap();

    click(cx, "tool-bar-graph".into());
    assert_eq!(bounds(cx, menu()), Some(before));
    assert!(bounds(cx, format!("session-menu-outputs-header-{chat}")).is_some());
    assert!(bounds(cx, "session-menu-output-0".into()).is_none());

    // One that was not open does not appear.
    click(cx, format!("session-menu-toggle-{chat}"));
    click(cx, "tool-bar-graph".into());
    click(cx, "tool-bar-graph".into());
    assert!(bounds(cx, menu()).is_none());
}

#[gpui::test]
fn the_list_icon_brings_the_menu_in_the_right_panels_place(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let menu = || format!("session-menu-{chat}");
    for was_open in [false, true] {
        if was_open {
            click(cx, format!("session-menu-toggle-{chat}"));
        }
        set_right_panel(cx, window, true);
        assert!(bounds(cx, menu()).is_none());
        click(cx, format!("session-menu-toggle-{chat}"));
        assert!(bounds(cx, menu()).is_some());
        assert!(bounds(cx, "right-panel".into()).is_none());
        click(cx, format!("session-menu-toggle-{chat}"));
        assert!(bounds(cx, menu()).is_none());
        assert!(bounds(cx, "right-panel".into()).is_none());
    }
}

#[gpui::test]
fn each_split_chat_gets_its_own_menu_back(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let other = window
        .update(cx, |shell, w, cx| {
            let summary = locked(&shell.store)
                .unwrap()
                .create("codex", &shell.workspace.project)
                .unwrap();
            let other = summary.id;
            shell.add(summary, cx);
            shell.workspace.split(other, SplitDir::Right);
            shell.toggle_session_menu(chat, w, cx);
            other
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        [chat, other].map(|id| bounds(cx, format!("session-menu-{id}")).is_some())
    };
    assert_eq!(shown(cx), [true, false]);
    set_right_panel(cx, window, true);
    assert_eq!(shown(cx), [false, false]);
    set_right_panel(cx, window, false);
    assert_eq!(shown(cx), [true, false]);

    click(cx, format!("session-menu-toggle-{other}"));
    set_right_panel(cx, window, true);
    assert_eq!(shown(cx), [false, false]);
    set_right_panel(cx, window, false);
    assert_eq!(shown(cx), [true, true]);
}

#[gpui::test]
fn the_menu_slides_out_as_the_right_panel_slides_in(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-toggle-{chat}"));
    let pane = |cx: &mut VisualTestContext| {
        let pane = bounds(cx, format!("pane-{chat}")).unwrap();
        pane.size.width.as_f32()
    };
    let with_menu = pane(cx) - MENU_WIDTH;
    set_right_panel(cx, window, true);
    let with_panel = pane(cx);
    set_right_panel(cx, window, false);
    let (least, most) = (with_menu.min(with_panel), with_menu.max(with_panel));

    cx.update(|_, cx| cx.set_reduce_motion(false));
    for open in [true, false] {
        for step in 0..12 {
            window
                .update(cx, |shell, w, cx| {
                    if step == 0 {
                        shell.set_right_panel_open(open, w, cx);
                    }
                    let elapsed = Duration::from_millis(step * 15);
                    let menu = &shell.menu_slides[&chat];
                    assert!(menu.docked);
                    assert_eq!(menu.slide.to, if open { 0. } else { MENU_WIDTH });
                    menu.slide.freeze_elapsed(elapsed);
                    (shell.right_slide.as_ref().unwrap()).freeze_elapsed(elapsed);
                    cx.notify();
                })
                .unwrap();
            cx.update(|w, cx| w.draw(cx).clear(cx));
            let menu = window
                .update(cx, |shell, _, _| shell.menu_slides[&chat].width)
                .unwrap();
            let chat = pane(cx) - menu;
            // What closes is a little quicker than what opens.
            assert!(
                (least - 16. ..=most + 16.).contains(&chat),
                "open {open}, step {step}: {chat} is not in {least}..{most}"
            );
        }
        // Reduced motion ends both slides.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        cx.refresh().unwrap();
        cx.run_until_parked();
        let menu = bounds(cx, format!("session-menu-{chat}"));
        assert_eq!(menu.is_some(), !open);
        cx.update(|_, cx| cx.set_reduce_motion(false));
    }
}

#[gpui::test]
fn an_artifact_published_again_is_listed_once(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let other = "https://claude.ai/artifact/def-456";
    window
        .update(cx, |shell, _, cx| {
            let rows = vec![
                publish_row("/work/draft.html", PAGE),
                publish_row("/work/budget.html", other),
                tool_row("WebFetch", serde_json::json!({"url": PAGE}), PAGE),
                publish_row("/work/final.html", PAGE),
            ];
            finish_turn(shell, chat, rows, cx);
            let listed: Vec<_> = (shell.menu_outputs(chat, cx).into_iter())
                .map(|output| match output {
                    Output::Artifact { url, title, .. } => (title, url),
                    _ => panic!("only artifacts were made"),
                })
                .collect();
            assert_eq!(
                listed,
                [
                    ("final".to_owned(), PAGE.to_owned()),
                    ("budget".to_owned(), other.to_owned())
                ]
            );
        })
        .unwrap();
}

#[gpui::test]
fn the_outputs_fold_under_their_header(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            let path = "/work/monocode/notes.md";
            let rows = vec![tool_row(
                "Write",
                serde_json::json!({"file_path": path}),
                "",
            )];
            finish_turn(shell, chat, rows, cx);
            shell.toggle_session_menu(chat, w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let row = || "session-menu-output-0".to_owned();
    let header = format!("session-menu-outputs-header-{chat}");
    assert!(bounds(cx, row()).is_some());

    click(cx, header.clone());
    assert!(bounds(cx, row()).is_none());
    assert!(bounds(cx, header.clone()).is_some());
    window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.session_panels[&chat].folded, ["outputs"]);
            let project = shell.workspace.project.clone();
            let saved = shell.workspace.saved_json();
            let back = Workspace::restore(Some(&saved), &[(chat, project.clone())], &project);
            assert_eq!(back.session_panels[&chat].folded, ["outputs"]);
        })
        .unwrap();

    click(cx, header);
    assert!(bounds(cx, row()).is_some());
}

#[gpui::test]
fn an_artifact_row_opens_its_page_in_the_panel(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            finish_turn(shell, chat, vec![publish_row("/work/plan.html", PAGE)], cx);
            shell.toggle_session_menu(chat, w, cx);
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    click(cx, "session-menu-output-0".into());
    window
        .update(cx, |shell, _, _| {
            let pages: Vec<_> = shell.workspace.browser_panes.iter().collect();
            assert_eq!(pages.len(), 1);
            assert_eq!(pages[0].1.url, PAGE);
            assert_eq!(shell.workspace.panel_of(*pages[0].0), Some(chat));
        })
        .unwrap();
}
