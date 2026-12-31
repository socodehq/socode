//! The activity panel and the side panel share one place, one at a time, and
//! the project's tools open there instead of from the bar.
use super::*;
use crate::review::ReviewTab;
use crate::shell::session_changes::tests::{bounds, click, tipped};
use crate::shell::session_menu::tests::{finish_turn, publish_row};
use crate::shell::tests::window;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, size};
use socode_core::scm::DiffStats;

/// A wide window with the setting on: the window and the chat in front.
fn on(cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64) {
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        crate::popover::bind(cx);
    });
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

fn file(name: &str) -> ReviewTab {
    ReviewTab::File {
        cwd: "/work/monocode".into(),
        path: format!("/work/monocode/{name}"),
    }
}

/// `a.rs` as a tab of the chat's group, in front of it.
fn file_pane(window: WindowHandle<Shell>, chat: i64, cx: &mut VisualTestContext) -> i64 {
    let how = OpenIn {
        group: Some(chat),
        preview: false,
    };
    let pane = window
        .update(cx, |shell, w, cx| {
            shell.open_review_tab(file("a.rs"), how, w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    pane
}

/// Which of the two `chat` shows: the activity panel, the side panel.
fn shown(cx: &mut VisualTestContext, chat: i64) -> (bool, bool) {
    (
        bounds(cx, format!("session-menu-{chat}")).is_some(),
        bounds(cx, format!("session-panel-{chat}")).is_some(),
    )
}

fn activity(chat: i64) -> String {
    format!("session-menu-toggle-{chat}")
}

fn side(chat: i64) -> String {
    format!("side-panel-toggle-{chat}")
}

fn row(key: &str) -> String {
    format!("side-panel-row-{key}")
}

fn tab(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Option<RightTab> {
    window
        .update(cx, |shell, _, cx| {
            let tab = shell.right_panel.as_ref()?.read(cx).tab();
            shell.tool_in_front(tab, cx).then_some(tab)
        })
        .unwrap()
}

fn publish(shell: &mut Shell, chat: i64, name: &str, cx: &mut Context<Shell>) {
    let page = format!("https://claude.ai/artifact/{name}");
    let row = publish_row(&format!("/work/{name}.html"), &page);
    finish_turn(shell, chat, vec![row], cx);
}

#[gpui::test]
fn the_two_buttons_end_the_strip_and_one_panel_shows_at_a_time(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let at = |cx: &mut VisualTestContext, name| bounds(cx, name).unwrap();
    let (list, panel) = (at(cx, activity(chat)), at(cx, side(chat)));
    let more = at(cx, format!("group-more-{chat}"));
    assert!(more.right() <= list.left() && list.right() <= panel.left());
    assert_eq!(shown(cx, chat), (false, false));

    click(cx, activity(chat));
    assert_eq!(shown(cx, chat), (true, false));
    click(cx, side(chat));
    assert_eq!(shown(cx, chat), (false, true));
    // The buttons stay where they are.
    assert_eq!((at(cx, activity(chat)), at(cx, side(chat))), (list, panel));
    let pane = at(cx, format!("pane-{chat}"));
    let open = at(cx, format!("session-panel-{chat}"));
    assert_eq!(open.right(), pane.right());

    // Closed, it gives its place back to what was there.
    click(cx, side(chat));
    assert_eq!(shown(cx, chat), (true, false));
    click(cx, activity(chat));
    assert_eq!(shown(cx, chat), (false, false));
    click(cx, side(chat));
    click(cx, side(chat));
    assert_eq!(shown(cx, chat), (false, false));

    // The activity panel takes the side panel's place too.
    click(cx, side(chat));
    click(cx, activity(chat));
    assert_eq!(shown(cx, chat), (true, false));
    click(cx, activity(chat));
    assert_eq!(shown(cx, chat), (false, false));

    for button in [activity(chat), side(chat)] {
        assert!(tipped(cx, button));
        assert!(cx.debug_bounds("theme-tip-detail").is_none());
    }
}

#[gpui::test]
fn the_activity_panel_keeps_the_side_panels_tabs(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, activity(chat));
    window
        .update(cx, |shell, w, cx| {
            shell.open_menu_file(chat, "/work/monocode/a.rs".into(), w, cx);
            shell.open_menu_url(chat, "about:blank".into(), w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    // What its rows open takes its place.
    assert_eq!(shown(cx, chat), (false, true));
    let tabs = window
        .update(cx, |shell, _, _| {
            shell.workspace.session_panels[&chat].tabs.clone()
        })
        .unwrap();
    click(cx, activity(chat));
    assert_eq!(shown(cx, chat), (true, false));
    click(cx, side(chat));
    window
        .update(cx, |shell, w, cx| {
            let panel = &shell.workspace.session_panels[&chat];
            assert_eq!((&panel.tabs, panel.visible), (&tabs, tabs[1]));
            // Its last tab closes it, and the activity panel is back.
            for tab in tabs {
                shell.close_panel_pane(tab, w, cx);
            }
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(shown(cx, chat), (true, false));
}

#[gpui::test]
fn a_saved_workspace_with_both_open_shows_one(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.toggle_session_menu(chat, w, cx);
            shell.show_tool(RightTab::Graph, w, cx);
            let project = shell.workspace.project.clone();
            let saved = shell.workspace.saved_json();
            let back = Workspace::restore(Some(&saved), &[(chat, project.clone())], &project);
            assert!(back.right_panel_open && back.session_panels[&chat].menu);
            assert_eq!(back.side_tools, [RightTab::Graph]);
            shell.workspace = back;
            assert!(shell.side_shown(chat) && !shell.session_menu_open(chat));

            // Saved before the two shared a place: tabs, tools and the menu.
            shell.open_review_tab(file("a.rs"), OpenIn::default(), w, cx);
            shell.workspace.right_panel_open = true;
            assert!(shell.shown_panel(chat).is_none() && !shell.session_menu_open(chat));
        })
        .unwrap();
}

#[gpui::test]
fn the_tool_window_bar_is_away_while_the_setting_is_on(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for boxy in [false, true] {
        window
            .update(cx, |shell, w, cx| {
                shell.workspace.new_layout_boxy = boxy;
                shell.workspace.preferences.tool_window_bar = true;
                shell.workspace.right_panel_open = false;
                shell.layout_changed(cx);
                shell.show_tool(RightTab::Files, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        for gone in ["tool-window-bar", "right-panel-frame", "toggle-right-panel"] {
            assert!(bounds(cx, gone.into()).is_none(), "{gone}, boxy {boxy}");
        }
        // No room is left where the bar was, nor for the old corner.
        let pane = bounds(cx, format!("pane-{chat}")).unwrap();
        assert!(pane.right() >= px(1793.), "{pane:?}, boxy {boxy}");
        let last = bounds(cx, side(chat)).unwrap();
        assert_eq!(pane.right() - last.right(), px(STRIP_TRAIL));
        let search = bounds(cx, "titlebar-file-search".into()).unwrap();
        assert!(search.right() <= bounds(cx, activity(chat)).unwrap().left());
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.workspace.preferences.tool_window_bar);
                shell.workspace.preferences.session_side_panel = false;
                shell.apply_preferences(cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        assert!(bounds(cx, "tool-window-bar".into()).is_some());
        assert!(bounds(cx, side(chat)).is_none() && bounds(cx, activity(chat)).is_none());
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.preferences.session_side_panel = true;
                shell.apply_preferences(cx);
            })
            .unwrap();
    }
}

#[gpui::test]
fn every_tool_of_the_bar_opens_in_the_side_panel(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let tools = [
        ("changes", RightTab::Changes),
        ("files", RightTab::Files),
        ("graph", RightTab::Graph),
        ("worktrees", RightTab::Worktrees),
    ];
    for (key, tool) in tools {
        click(cx, side(chat));
        click(cx, row(key));
        assert_eq!(tab(window, cx), Some(tool));
        let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
        let view = bounds(cx, "right-panel".into()).unwrap();
        assert!(panel.contains(&view.center()));
        assert!(bounds(cx, "right-panel-frame".into()).is_none());
        // Its tab closes the panel, which starts with the list again.
        click(cx, format!("session-panel-tab-close-{key}"));
        assert_eq!(shown(cx, chat), (false, false));
    }
    click(cx, side(chat));
    click(cx, row("terminal"));
    window
        .update(cx, |shell, w, cx| {
            assert!(shell.dock_open());
            // Its row never closes the dock.
            shell.run_side_row(chat, "terminal", w, cx);
            assert!(shell.dock_open());
        })
        .unwrap();
}

#[gpui::test]
fn the_git_tool_window_opens_in_the_dock_and_its_diffs_in_the_side_panel(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, side(chat));
    click(cx, row("graph"));
    click(cx, "footer-git".into());
    assert!(bounds(cx, "git-tool-window".into()).is_some());
    assert_eq!(tab(window, cx), Some(RightTab::Graph));

    window
        .update(cx, |shell, _, cx| {
            let view = shell.git_tool_window.clone().unwrap();
            view.update(cx, |_, cx| {
                cx.emit(crate::git_tool_window::OpenCommitFile {
                    cwd: "/work/monocode".into(),
                    sha: "abcdef1234".into(),
                    short_sha: "abcdef1".into(),
                    subject: "Fix".into(),
                    path: "a.rs".into(),
                })
            });
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |shell, _, _| {
            let pane = shell.shown_panel(chat).unwrap().visible;
            assert!(shell.workspace.review_owners.contains_key(&pane));
        })
        .unwrap();

    click(cx, "footer-git".into());
    assert!(bounds(cx, "git-tool-window".into()).is_none());
    assert_eq!(shown(cx, chat), (false, true));
}

#[gpui::test]
fn a_tool_stays_a_tab_beside_what_it_opened(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, activity(chat));
    let pane = window
        .update(cx, |shell, w, cx| {
            shell.show_tool(RightTab::Files, w, cx);
            shell.open_review_tab(file("a.rs"), OpenIn::default(), w, cx);
            shell.focused_pane().unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(tab(window, cx), None);
    assert!(bounds(cx, "right-panel".into()).is_none());
    assert!(bounds(cx, "review-frame".into()).is_some());
    click(cx, "session-panel-tab-files".into());
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    assert!(bounds(cx, "review-frame".into()).is_none());

    // The side panel opens again on what it showed.
    click(cx, side(chat));
    assert_eq!(shown(cx, chat), (true, false));
    click(cx, side(chat));
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    click(cx, format!("session-panel-tab-{pane}"));
    click(cx, side(chat));
    click(cx, side(chat));
    assert_eq!(tab(window, cx), None);

    // The file's close shows the tool, and the tool's the activity panel.
    click(cx, format!("session-panel-tab-close-{pane}"));
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    click(cx, "session-panel-tab-close-files".into());
    assert_eq!(shown(cx, chat), (true, false));
}

#[gpui::test]
fn the_commands_of_the_tools_follow_the_same_rules(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.update(|_, cx| crate::shell::bind_keys(cx));
    click(cx, activity(chat));
    cx.dispatch_action(SearchFiles);
    cx.run_until_parked();
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    assert_eq!(shown(cx, chat), (false, true));
    cx.dispatch_action(ToggleRightPanel);
    cx.run_until_parked();
    assert_eq!(shown(cx, chat), (true, false));
    cx.dispatch_action(ToggleRightPanel);
    cx.run_until_parked();
    assert_eq!(shown(cx, chat), (false, true));
    window
        .update(cx, |shell, w, cx| {
            shell.show_in_explorer("/work/monocode/a.rs", w, cx);
            assert!(shell.tool_in_front(RightTab::Files, cx));
            shell.show_changes(w, cx);
            assert!(shell.tool_in_front(RightTab::Changes, cx));
            assert_eq!(
                shell.workspace.side_tools,
                [RightTab::Files, RightTab::Changes]
            );
        })
        .unwrap();
    // A diff opened from the list takes its place, and the keyboard.
    window
        .update(cx, |shell, _, cx| {
            let changes = shell.right_panel.as_ref().unwrap().read(cx).changes.clone();
            changes.update(cx, |_, cx| {
                cx.emit(crate::changes::ChangesEvent::OpenDiff {
                    cwd: "/work/monocode".into(),
                    path: Some("a.rs".into()),
                    staged: Some(false),
                })
            });
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |shell, w, cx| {
            assert!(shell.shown_panel(chat).is_some());
            assert!(shell.panel_tab().is_some());
            assert!(!shell.tools_focused(w, cx));
        })
        .unwrap();
}

#[gpui::test]
fn a_pane_without_a_chat_has_the_side_panel_alone(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(cx, |shell, _, cx| publish(shell, chat, "plan", cx))
        .unwrap();
    click(cx, activity(chat));
    let pane = file_pane(window, chat, cx);
    assert!(bounds(cx, activity(pane)).is_none());
    assert!(bounds(cx, format!("session-menu-{chat}")).is_none());
    click(cx, side(pane));
    assert!(bounds(cx, row("browser")).is_some());
    assert!(bounds(cx, row("artifacts")).is_some());
    click(cx, row("files"));
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    let panel = bounds(cx, format!("session-panel-{pane}")).unwrap();
    assert!(bounds(cx, "review-frame".into()).unwrap().right() <= panel.left());
    assert!(bounds(cx, format!("session-panel-expand-{pane}")).is_none());

    // A press in the Explorer keeps the keyboard there.
    let view = bounds(cx, "right-panel".into()).unwrap();
    cx.simulate_click(view.center(), Modifiers::default());
    cx.run_until_parked();
    window
        .update(cx, |shell, w, cx| {
            assert!(shell.tools_focused(w, cx));
            shell.set_panel_width(pane, 444.);
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    let panel = bounds(cx, format!("session-panel-{pane}")).unwrap();
    assert_eq!(panel.size.width, px(444.));

    // Another file opens beside the tool, which stays.
    window
        .update(cx, |shell, w, cx| {
            shell.open_review_tab(file("b.rs"), OpenIn::default(), w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    window
        .update(cx, |shell, w, cx| {
            let front = shell.workspace.active.unwrap();
            shell.toggle_side(front, w, cx);
            assert!(!shell.workspace.right_panel_open);
        })
        .unwrap();
}

#[gpui::test]
fn two_panes_never_show_the_tools_twice(cx: &mut TestAppContext) {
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
            shell.focus_pane(chat, w, cx);
            other
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    click(cx, activity(chat));
    click(cx, activity(other));
    click(cx, side(chat));
    click(cx, row("graph"));
    assert_eq!(shown(cx, chat), (false, true));
    assert_eq!(shown(cx, other), (true, false));
    // Working in the other chat leaves the tool where it is.
    window
        .update(cx, |shell, w, cx| shell.focus_pane(other, w, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(shown(cx, chat), (false, true));
    click(cx, side(other));
    assert_eq!(shown(cx, chat), (true, false));
    assert_eq!(shown(cx, other), (false, true));
}

fn keys_of(window: WindowHandle<Shell>, cx: &mut VisualTestContext, host: i64) -> Vec<String> {
    window
        .update(cx, |shell, _, cx| {
            (shell.side_rows(host, cx).into_iter())
                .map(|row| match (row.detail_text(), row.keys) {
                    (None, None) => row.key.to_owned(),
                    (detail, keys) => format!(
                        "{} [{}] ({})",
                        row.key,
                        detail.unwrap_or_default(),
                        keys.unwrap_or_default()
                    ),
                })
                .collect()
        })
        .unwrap()
}

#[gpui::test]
fn the_start_view_and_the_plus_menu_list_the_same_rows(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let start = [
        "changes",
        "browser",
        "files",
        "terminal",
        "graph",
        "worktrees",
        "artifacts",
    ];
    assert_eq!(keys_of(window, cx, chat), start);
    window
        .update(cx, |shell, _, cx| {
            publish(shell, chat, "draft", cx);
            publish(shell, chat, "plan", cx);
            shell.git.update(cx, |git, _| {
                git.stats = Some(DiffStats {
                    files: 2,
                    additions: 12,
                    deletions: 3,
                })
            });
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|_, cx| crate::shell::bind_keys(cx));
    let command = |key: &str| {
        if cfg!(target_os = "macos") {
            format!("\u{2325}\u{2318}{key}")
        } else {
            format!("Ctrl+Alt+{key}")
        }
    };
    let rows = keys_of(window, cx, chat);
    assert_eq!(rows[0], "changes [+12 -3] ()");
    assert_eq!(rows[1], format!("browser [] ({})", command("N")));
    assert_eq!(rows[6], "artifacts [2] ()");

    // A key the user gives an action is the one shown; the dock has one only
    // where the terminal key opens it.
    cx.update(|_, cx| cx.bind_keys([gpui::KeyBinding::new("ctrl-9", NewBrowser, None)]));
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.terminal_placement = "dock".into();
            let hidden = &mut shell.workspace.preferences.tool_bar_hidden;
            hidden.extend(["graph".to_owned(), "worktrees".into()]);
            let (_, menu, ..) =
                shell.menu_items(&MenuTarget::PanelAdd(chat), &mut Vec::new(), w, cx);
            let menu: Vec<String> = (menu.into_iter())
                .filter_map(|item| match item {
                    MenuItem::Action(action) => Some(action.id.to_string()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                menu,
                ["changes", "browser", "files", "terminal", "artifacts"]
            );
            // The choice of tools stays within reach without the bar.
            let choices = shell.tool_bar_menu(cx).len();
            assert!(choices >= 5);
        })
        .unwrap();
    let rows = keys_of(window, cx, chat);
    assert!(rows[1].contains('9'), "{}", rows[1]);
    assert!(rows[3].starts_with("terminal [] ("), "{}", rows[3]);
    click(cx, side(chat));
    click(cx, format!("session-panel-add-{chat}"));
    window
        .update(cx, |shell, _, _| {
            assert!(shell.menu_open(&MenuTarget::PanelAdd(chat)));
        })
        .unwrap();
}

#[gpui::test]
fn the_start_view_is_used_with_the_keyboard(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, side(chat));
    let at = |cx: &mut VisualTestContext| window.update(cx, |shell, _, _| shell.side_row).unwrap();
    cx.simulate_keystrokes("up");
    assert_eq!(at(cx), Some(6));
    cx.simulate_keystrokes("down down down");
    assert_eq!(at(cx), Some(2));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(tab(window, cx), Some(RightTab::Files));
    window
        .update(cx, |shell, w, cx| assert!(shell.tools_focused(w, cx)))
        .unwrap();
}

#[gpui::test]
fn a_narrow_list_cuts_the_detail_then_drops_the_shortcut(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.update(|_, cx| crate::shell::bind_keys(cx));
    click(cx, side(chat));
    let short = bounds(cx, "side-panel-start-list".into()).unwrap();
    assert!(short.size.width < px(LIST_WIDTH));
    assert!(bounds(cx, "side-panel-row-keys-browser".into()).is_some());
    window
        .update(cx, |shell, _, cx| {
            shell.git.update(cx, |git, _| {
                git.stats = Some(DiffStats {
                    files: 1,
                    additions: 123_456_789_012,
                    deletions: 123_456_789_012,
                })
            });
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    let list = bounds(cx, "side-panel-start-list".into()).unwrap();
    assert_eq!(list.size.width, px(LIST_WIDTH));
    let start = bounds(cx, "side-panel-start".into()).unwrap();
    assert!((list.center().x - start.center().x).abs() <= px(1.));
    assert!((list.center().y - start.center().y).abs() <= px(1.));
    let row_bounds = bounds(cx, row("changes")).unwrap();
    let named = bounds(cx, "side-panel-row-name-changes".into()).unwrap();
    let detail = bounds(cx, "side-panel-row-detail-changes".into()).unwrap();
    assert!(detail.left() >= named.right() && detail.right() <= row_bounds.right());
    assert!(bounds(cx, "side-panel-row-keys-browser".into()).is_some());

    window
        .update(cx, |shell, w, cx| {
            for (width, browser, emulator) in
                [(280., true, true), (150., true, false), (90., false, false)]
            {
                for row in shell.side_rows(chat, cx) {
                    let fits = match row.key {
                        "browser" => browser,
                        "emulator" => emulator,
                        _ => continue,
                    };
                    assert_eq!(row.keys_fit(width, w), fits, "{} at {width}", row.key);
                }
            }
        })
        .unwrap();
}

#[gpui::test]
fn an_agents_page_waits_behind_an_open_tool(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.show_tool(RightTab::Files, w, cx);
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |shell, w, cx| {
            let page =
                shell.open_agent_browser_page_in(chat, None, "about:blank".into(), false, cx);
            assert!(shell.tool_in_front(RightTab::Files, cx));
            assert!(!shell.agent_page_shown(page));
            assert!(shell.tools_focused(w, cx));
            shell.show_agent_browser_page(page, w, cx);
            assert!(shell.agent_page_shown(page));
            assert_eq!(shell.panel_tab(), None);
        })
        .unwrap();
}

#[gpui::test]
fn a_right_panel_open_when_the_setting_is_turned_on_moves_in(cx: &mut TestAppContext) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.session_side_panel = false;
            shell.apply_preferences(cx);
            shell.show_tool(RightTab::Graph, w, cx);
            assert!(shell.right_panel_shown(cx) && !shell.side_shown(chat));
            shell.workspace.preferences.session_side_panel = true;
            shell.apply_preferences(cx);
            assert!(!shell.right_panel_shown(cx) && shell.side_shown(chat));
        })
        .unwrap();
    cx.run_until_parked();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert_eq!(tab(window, cx), Some(RightTab::Graph));
}
