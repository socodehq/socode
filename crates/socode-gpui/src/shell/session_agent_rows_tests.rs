//! The Memory and Remote Control rows. The Claude home is always a temporary
//! folder, and no chat here has a provider session, so nothing is launched.
use super::*;
use crate::{conversation::Conversation, review::ReviewTab, shell::tests::window};
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, size};
use socode_core::{
    git::Worktree,
    provider::{RemoteEvent, RemoteSession},
};
use std::{collections::BTreeMap, fs, path::Path, time::SystemTime};
use tempfile::TempDir;

const LINK: &str = "https://claude.ai/code/session_1";

/// A Claude home with `files` in the memory folder of the default chat's
/// project; none, and there is no folder.
fn claude_home_with(files: &[&str]) -> (TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let memory = home.path().join("projects/-work-monocode/memory");
    if !files.is_empty() {
        fs::create_dir_all(&memory).unwrap();
    }
    for file in files {
        fs::write(memory.join(file), "A made-up note.\n").unwrap();
    }
    CLAUDE_HOME.set(Some(home.path().to_owned()));
    (home, memory)
}

fn contents(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            let bytes = fs::read(&path).unwrap();
            (path, (bytes, modified))
        })
        .collect()
}

/// A wide window with the setting on: the window and the Claude chat in front.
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

/// As `on`, with the chat's side menu open.
fn with_menu(cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64) {
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, w, cx| shell.toggle_session_menu(chat, w, cx))
        .unwrap();
    cx.run_until_parked();
    (window, chat)
}

fn bounds(cx: &mut VisualTestContext, name: String) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(Box::leak(name.into_boxed_str()))
}

fn click(cx: &mut VisualTestContext, name: String) {
    let at = bounds(cx, name.clone()).unwrap_or_else(|| panic!("{name} is drawn"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

fn labels(items: Vec<MenuItem>) -> Vec<String> {
    (items.into_iter())
        .filter_map(|item| match item {
            MenuItem::Action(action) => Some(action.label.to_string()),
            _ => None,
        })
        .collect()
}

/// Asserts that the file `path` is the shown tab of the chat's own panel.
fn assert_opened(shell: &Shell, chat: i64, path: &Path) {
    let pane = shell.focused_pane().unwrap();
    assert_eq!(shell.workspace.panel_of(pane), Some(chat));
    let tabs = &shell.workspace.reviews[&pane].tabs;
    let opened = path.display().to_string();
    assert!(
        matches!(&tabs[..], [ReviewTab::File { path, .. }] if *path == opened),
        "{tabs:?}"
    );
}

fn conversation(
    window: WindowHandle<Shell>,
    chat: i64,
    cx: &mut VisualTestContext,
) -> Entity<Conversation> {
    window
        .update(cx, |shell, _, _| shell.sessions[&chat].clone())
        .unwrap()
}

fn tell(view: &Entity<Conversation>, event: RemoteEvent, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| view.remote_control_event(event, cx));
    cx.run_until_parked();
}

fn opened(owner: i64) -> RemoteEvent {
    RemoteEvent::Opened {
        owner,
        session: RemoteSession {
            url: LINK.into(),
            id: "cse_1".into(),
        },
    }
}

fn state(view: &Entity<Conversation>, cx: &mut VisualTestContext) -> RemoteControlState {
    view.read_with(cx, |view, _| view.remote_control_state().unwrap())
}

#[gpui::test]
fn only_a_claude_chat_has_the_rows(cx: &mut TestAppContext) {
    let (_home, _) = claude_home_with(&["MEMORY.md", "build.md"]);
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-memory-{chat}")).is_some());
    assert!(bounds(cx, format!("session-menu-remote-{chat}")).is_some());

    let other = window
        .update(cx, |shell, w, cx| {
            let summary = locked(&shell.store)
                .unwrap()
                .create("codex", &shell.workspace.project)
                .unwrap();
            let id = summary.id;
            shell.add(summary, cx);
            shell.open(id, w, cx);
            shell.toggle_session_menu(id, w, cx);
            id
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-menu-environment-{other}")).is_some());
    assert!(bounds(cx, format!("session-menu-memory-{other}")).is_none());
    assert!(bounds(cx, format!("session-menu-remote-{other}")).is_none());
    window
        .update(cx, |shell, _, _| {
            assert!(!shell.agent_memory.contains_key(&other))
        })
        .unwrap();
}

#[test]
fn the_tooltips_count_notes_and_say_why_remote_control_failed() {
    assert_eq!(
        [0, 1, 3].map(notes_text),
        ["Index only", "1 note", "3 notes"]
    );

    let purpose = "Continue this chat from your phone or browser";
    let tip = |state, error| remote_tip(state, "Remote Control is on", error);
    let on = ("Remote Control is on".to_owned(), purpose.to_owned());
    assert_eq!(tip(RemoteControlState::On, None), on);
    assert_eq!(
        tip(RemoteControlState::Failed, Some("It needs a sign-in")),
        (
            "Remote Control could not start".to_owned(),
            "It needs a sign-in".to_owned()
        )
    );
}

#[test]
fn the_main_checkouts_memory_comes_first() {
    let tree = |path: &str, main| Worktree {
        path: path.into(),
        main,
        ..Default::default()
    };
    let snapshot = Snapshot {
        worktrees: vec![
            tree("/work/trees/sample", false),
            tree("/work/widgets", true),
        ],
        ..Default::default()
    };
    assert_eq!(
        memory_roots(Some(&snapshot), "/work/trees/sample"),
        ["/work/widgets", "/work/trees/sample"]
    );
    assert_eq!(memory_roots(None, "/work/widgets"), ["/work/widgets"]);
}

#[gpui::test]
fn a_worktree_chat_looks_in_its_main_checkouts_folder(cx: &mut TestAppContext) {
    let (home, _) = claude_home_with(&[]);
    let memory = home.path().join("projects/-work-widgets/memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("MEMORY.md"), "A made-up note.\n").unwrap();
    let (window, chat) = on(cx);
    window
        .update(cx, |shell, _, cx| {
            let (_, roots) = shell.agent_memory_inputs(chat, cx).unwrap();
            assert_eq!(roots, ["/work/monocode"]);

            let worktree = "/work/trees/agent-rows";
            let snapshot = Snapshot {
                worktrees: vec![Worktree {
                    path: "/work/widgets".into(),
                    main: true,
                    ..Default::default()
                }],
                ..Default::default()
            };
            crate::git_cache::remember(worktree, &snapshot);
            shell.session_worktrees.insert(chat, Some(worktree.into()));
            let (home, roots) = shell.agent_memory_inputs(chat, cx).unwrap();
            assert_eq!(roots, ["/work/widgets", "/work/monocode"]);
            let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
            let found = claude_memory::find(&home, &roots).unwrap();
            assert_eq!(found.index, Some(memory.join("MEMORY.md")));
        })
        .unwrap();
}

#[gpui::test]
fn without_a_memory_folder_there_is_no_row(cx: &mut TestAppContext) {
    let (_home, _) = claude_home_with(&[]);
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-environment-{chat}")).is_some());
    assert!(bounds(cx, format!("session-menu-memory-{chat}")).is_none());
}

#[gpui::test]
fn the_index_opens_in_the_chats_panel_and_nothing_is_written(cx: &mut TestAppContext) {
    let (_home, memory) = claude_home_with(&["MEMORY.md", "build.md"]);
    let before = contents(&memory);
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-memory-{chat}"));
    window
        .update(cx, |shell, _, cx| {
            assert_opened(shell, chat, &memory.join("MEMORY.md"));
            assert!(shell.session_menu_open(chat, cx));
        })
        .unwrap();
    assert_eq!(contents(&memory), before);
}

#[gpui::test]
fn notes_without_an_index_are_listed_by_name(cx: &mut TestAppContext) {
    let (_home, memory) = claude_home_with(&["style.md", "build.md"]);
    let before = contents(&memory);
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-memory-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            let target = MenuTarget::SessionMemory(chat);
            assert!(shell.menu_open(&target));
            assert_eq!(
                labels(shell.session_memory_menu(chat).1),
                ["build.md", "style.md"]
            );
            shell.close_menu(cx);
            shell.run_menu(target.clone(), "../settings.json", None, w, cx);
            assert!(shell.workspace.review_owners.is_empty());
            shell.run_menu(target, "style.md", None, w, cx);
            assert_opened(shell, chat, &memory.join("style.md"));
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(contents(&memory), before);
}

#[gpui::test]
fn the_switch_follows_the_command_and_the_provider(cx: &mut TestAppContext) {
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let view = conversation(window, chat, cx);
    let target = MenuTarget::SessionRemote(chat);
    let menu_open = |cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, _| shell.menu_open(&target))
            .unwrap()
    };

    view.update(cx, |view, cx| view.switch_remote_control(true, cx));
    cx.run_until_parked();
    assert_eq!(state(&view, cx), RemoteControlState::Waiting);
    click(cx, format!("session-menu-remote-{chat}"));
    assert!(!menu_open(cx), "there is no link yet");

    tell(&view, opened(chat), cx);
    assert_eq!(state(&view, cx), RemoteControlState::On);
    click(cx, format!("session-menu-remote-{chat}"));
    assert!(menu_open(cx));
    window
        .update(cx, |shell, w, cx| {
            assert_eq!(
                labels(shell.session_remote_menu(chat, cx).1),
                ["Open in browser", "Copy link"]
            );
            shell.close_menu(cx);
            shell.run_menu(target.clone(), "copy", None, w, cx);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(LINK));
        })
        .unwrap();
    cx.run_until_parked();

    tell(&view, RemoteEvent::Off { owner: chat }, cx);
    assert_eq!(state(&view, cx), RemoteControlState::Waiting);

    let failed = RemoteEvent::Failed {
        owner: chat,
        error: "It needs a sign-in".into(),
    };
    tell(&view, failed, cx);
    assert_eq!(state(&view, cx), RemoteControlState::Failed);
    view.read_with(cx, |view, _| {
        assert!(!view.remote_control_on());
        assert_eq!(view.remote_control_error(), Some("It needs a sign-in"));
        assert_eq!(view.remote_control_link(), None);
        assert_eq!(
            view.remote_control_label(),
            "Remote Control could not start: It needs a sign-in"
        );
    });
    // Drawn as off, it asks for on.
    click(cx, format!("session-menu-remote-switch-{chat}"));
    assert_eq!(state(&view, cx), RemoteControlState::Waiting);
}

#[gpui::test]
fn remote_control_never_turns_on_by_itself(cx: &mut TestAppContext) {
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let view = conversation(window, chat, cx);
    let off = |cx: &mut VisualTestContext| {
        assert_eq!(state(&view, cx), RemoteControlState::Off);
        assert!(!view.read_with(cx, |view, _| view.remote_control_on()));
    };
    off(cx);
    for _ in 0..2 {
        window
            .update(cx, |shell, w, cx| shell.toggle_session_menu(chat, w, cx))
            .unwrap();
        cx.run_until_parked();
        off(cx);
    }
    window
        .update(cx, |shell, _, cx| {
            let saved = shell.workspace.saved_json();
            let known: Vec<_> = (shell.session_summaries.values())
                .map(|s| (s.id, s.cwd.clone()))
                .collect();
            shell.workspace = Workspace::restore(Some(&saved), &known, "/work/monocode");
            assert!(shell.workspace.session_panels[&chat].menu);
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    off(cx);
}

#[gpui::test]
fn the_switch_leaves_the_side_menu_open(cx: &mut TestAppContext) {
    let (window, chat) = with_menu(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let view = conversation(window, chat, cx);
    let stays = |docked: bool, cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.session_menu_open(chat, cx));
                assert_eq!(shell.menu_docked(chat, cx), docked);
                assert!(!shell.menu_open(&MenuTarget::SessionRemote(chat)));
            })
            .unwrap();
    };
    let switch = format!("session-menu-remote-switch-{chat}");

    click(cx, switch.clone());
    assert_eq!(state(&view, cx), RemoteControlState::Waiting);
    stays(true, cx);
    // With a link, the row around the switch has a menu of its own.
    tell(&view, opened(chat), cx);
    click(cx, switch.clone());
    assert_eq!(state(&view, cx), RemoteControlState::Off);
    stays(true, cx);

    window
        .update(cx, |shell, w, cx| {
            shell.new_browser_pane(Some("about:blank".into()), w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    cx.simulate_resize(size(px(900.), px(700.)));
    cx.run_until_parked();
    cx.refresh().unwrap();
    click(cx, switch.clone());
    assert_eq!(state(&view, cx), RemoteControlState::Waiting);
    stays(false, cx);
    tell(&view, opened(chat), cx);
    click(cx, switch);
    assert_eq!(state(&view, cx), RemoteControlState::Off);
    stays(false, cx);
}
