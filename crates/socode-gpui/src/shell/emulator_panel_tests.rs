//! The emulator in a chat's side panel, with a fake iPhone.
use super::*;
use crate::shell::emulator_agent::EmulatorHubHandle;
use crate::shell::session_changes::tests::{bounds, click};
use crate::shell::tests::window;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, point, size};
use socode_emulator::contract::{DeviceId, InputEvent};
use socode_emulator::hub::{EmulatorHub, HubConfig};
use socode_emulator::hub_api::fake::{FAKE_IPHONE_UDID, FakeBackend};
use socode_emulator::hub_api::{AttachOrigin, AttachRequest, EmulatorHubApi};
use std::sync::Arc;

pub(in crate::shell) fn worktree() -> PathBuf {
    "/work/monocode".into()
}

/// A wide window with the side panel on and a live fake iPhone in the
/// worktree, which no tab shows yet; the chat of that worktree is in front.
pub(in crate::shell) fn emulator_on(
    cx: &mut TestAppContext,
) -> (WindowHandle<Shell>, i64, Arc<EmulatorHub>, Arc<FakeBackend>) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let backend = Arc::new(FakeBackend::ios());
    let hub = Arc::new(EmulatorHub::new(
        vec![backend.clone()],
        HubConfig {
            control: Some(emulator_bridge::control_factory()),
            worktree_exists: Some(Arc::new(|_| true)),
            ..HubConfig::default()
        },
    ));
    cx.update(|cx| cx.set_global(EmulatorHubHandle(hub.clone())));
    let (window, _, chat) = window(cx);
    cx.simulate_window_resize(window.into(), size(px(1800.), px(900.)));
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.session_side_panel = true;
            shell.workspace.preferences.mobile_emulator_enabled = true;
            shell.workspace.preferences.close_session_tab = "keep".into();
            shell.apply_preferences(cx);
            shell.open(chat, w, cx);
        })
        .unwrap();
    hub.attach(AttachRequest {
        worktree: worktree(),
        device: Some(FAKE_IPHONE_UDID.into()),
        platform: None,
        origin: AttachOrigin::Agent,
        session: Some(chat),
        show: false,
    })
    .unwrap();
    cx.run_until_parked();
    (window, chat, hub, backend)
}

fn composer_focused(shell: &Shell, chat: i64, window: &Window, cx: &App) -> bool {
    let input = shell.sessions[&chat].read(cx).input.clone();
    input.focus_handle(cx).contains_focused(window, cx)
}

fn add_chat(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) -> i64 {
    let project = shell.workspace.project.clone();
    let summary = locked(&shell.store)
        .unwrap()
        .create("codex", &project)
        .unwrap();
    let id = summary.id;
    shell.add(summary, cx);
    shell.open(id, window, cx);
    id
}

fn only_pane(shell: &Shell) -> i64 {
    let panes: Vec<i64> = shell.workspace.emulator_panes.keys().copied().collect();
    assert_eq!(panes.len(), 1, "one emulator for the worktree");
    panes[0]
}

#[gpui::test]
fn an_agents_attach_shows_the_device_in_its_chats_panel_once(cx: &mut TestAppContext) {
    let (window, chat, _, _) = emulator_on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let pane = window
        .update(cx, |shell, w, cx| {
            shell.ensure_emulator_pane(&worktree(), Some(chat), false, w, cx);
            let pane = only_pane(shell);
            assert_eq!(shell.workspace.panel_of(pane), Some(chat));
            assert_eq!(shell.workspace.group_tabs(chat), [chat]);
            assert!(composer_focused(shell, chat, w, cx));
            pane
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("emulator-pane-{pane}")).is_some());
    window
        .update(cx, |shell, w, cx| {
            // Another chat of the worktree shares the device where it is.
            let other = add_chat(shell, w, cx);
            shell.ensure_emulator_pane(&worktree(), Some(other), true, w, cx);
            assert_eq!(only_pane(shell), pane);
            assert_eq!(shell.workspace.panel_of(pane), Some(chat));
            assert_eq!(shell.workspace.active, Some(other));
            // Hidden by the user, it comes back only when the agent shows it.
            shell.open(chat, w, cx);
            shell
                .workspace
                .session_panels
                .get_mut(&chat)
                .unwrap()
                .hidden = true;
            shell.ensure_emulator_pane(&worktree(), Some(chat), false, w, cx);
            assert!(!shell.agent_page_shown(pane));
            shell.ensure_emulator_pane(&worktree(), Some(chat), true, w, cx);
            assert!(shell.agent_page_shown(pane));
            assert_eq!(shell.panel_tab(), None);
            assert!(composer_focused(shell, chat, w, cx));
        })
        .unwrap();
}

#[gpui::test]
fn the_panels_screen_takes_touches_and_the_keyboard(cx: &mut TestAppContext) {
    let (window, chat, hub, backend) = emulator_on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(cx, |shell, w, cx| {
            shell.new_emulator_pane(w, cx);
            assert_eq!(shell.panel_tab(), Some(only_pane(shell)));
            shell.uncover_chat(chat, cx);
            shell.focus_panel(w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    let view = bounds(cx, "emulator-view".into()).unwrap();
    let panel = bounds(cx, format!("session-panel-{chat}")).unwrap();
    assert!(panel.contains(&view.origin) && view.size.width <= panel.size.width);
    let device = DeviceId::new(FAKE_IPHONE_UDID);
    let sent = |backend: &FakeBackend| backend.input_events(&device);
    let before = sent(&backend).len();
    hub.target(&worktree(), None, true).unwrap(); // The agent drives it.
    cx.simulate_click(view.center(), Modifiers::default());
    cx.run_until_parked();
    let touches: Vec<(f64, f64)> = (sent(&backend)[before..].iter())
        .filter_map(|event| match event {
            InputEvent::Touch { fingers } => Some((fingers[0].x, fingers[0].y)),
            _ => None,
        })
        .collect();
    assert!(touches.len() >= 2, "down and up");
    // The middle of the panel's screen is the middle of the device's.
    for (x, y) in &touches {
        assert!((x - 0.5).abs() < 0.05 && (y - 0.5).abs() < 0.1, "{x} {y}");
    }
    assert!(hub.session_for(&worktree()).unwrap().user_control.is_some());
    window
        .update(cx, |shell, w, cx| {
            let pane = only_pane(shell);
            assert_eq!(shell.panel_tab(), Some(pane));
            let screen = shell.emulator_view(pane, cx).unwrap().focus_handle(cx);
            assert!(screen.contains_focused(w, cx));
        })
        .unwrap();
    let before = sent(&backend).len();
    cx.simulate_keystrokes("a");
    cx.run_until_parked();
    assert!(sent(&backend).len() > before, "the device gets the keys");
    // A press in the chat takes the keyboard back.
    let chat_side = bounds(cx, format!("pane-{chat}")).unwrap().origin + point(px(150.), px(300.));
    cx.simulate_click(chat_side, Modifiers::default());
    window
        .update(cx, |shell, _, _| assert_eq!(shell.panel_tab(), None))
        .unwrap();
}

#[gpui::test]
fn it_moves_to_a_tab_and_back_closes_and_is_restored(cx: &mut TestAppContext) {
    let (window, chat, _, _) = emulator_on(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let (pane, view) = window
        .update(cx, |shell, w, cx| {
            shell.new_emulator_pane(w, cx);
            let pane = only_pane(shell);
            let saved = shell.workspace.saved_json();
            let known: Vec<_> = (shell.session_summaries.values())
                .map(|s| (s.id, s.cwd.clone()))
                .collect();
            let back = Workspace::restore(Some(&saved), &known, "/work/monocode");
            assert_eq!(back.panel_of(pane), Some(chat));
            assert!(back.emulator_panes.contains_key(&pane));
            (pane, shell.emulator_view(pane, cx).unwrap())
        })
        .unwrap();
    cx.run_until_parked();
    click(cx, format!("session-panel-move-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            assert_eq!(shell.workspace.active, Some(pane));
            assert_eq!(shell.workspace.group_tabs(chat), [chat, pane]);
            // Asked for again from the chat: it is where it is.
            shell.open(chat, w, cx);
            shell.new_emulator_pane(w, cx);
            assert_eq!(shell.workspace.active, Some(pane));
            assert_eq!(only_pane(shell), pane);
            assert_eq!(shell.emulator_view(pane, cx).unwrap(), view);
            // In a window of its own, and back beside the chat in front.
            shell.open(chat, w, cx);
            shell.move_emulator_to_window(pane, false, w, cx);
            assert!(!shell.workspace.is_open(pane));
            shell.move_emulator_to_pane(pane, w, cx);
            assert_eq!(shell.workspace.panel_of(pane), Some(chat));
            assert_eq!(shell.panel_tab(), Some(pane));
            shell.move_emulator_to_window(pane, false, w, cx);
            assert_eq!(shell.workspace.panel_of(pane), None);
            assert!(composer_focused(shell, chat, w, cx));
            shell.move_emulator_to_pane(pane, w, cx);
            shell.close_pane(pane, w, cx);
            assert!(shell.workspace.emulator_panes.is_empty());
            assert!(shell.emulator_views.is_empty());
            assert!(composer_focused(shell, chat, w, cx));
        })
        .unwrap();
}

#[gpui::test]
fn the_setting_and_a_deleted_chat_give_it_back_to_the_group(cx: &mut TestAppContext) {
    let (window, chat, _, _) = emulator_on(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.new_emulator_pane(w, cx);
            let pane = only_pane(shell);
            shell.workspace.preferences.session_side_panel = false;
            shell.apply_preferences(cx);
            assert_eq!(shell.workspace.group_tabs(chat), [chat, pane]);
            shell.close_pane(pane, w, cx);
            // Without the setting it opens in a group.
            shell.new_emulator_pane(w, cx);
            let pane = only_pane(shell);
            assert!(shell.workspace.tab_of(pane).is_some());
            shell.close_pane(pane, w, cx);

            shell.workspace.preferences.session_side_panel = true;
            shell.apply_preferences(cx);
            let heir = add_chat(shell, w, cx);
            shell.open(chat, w, cx);
            shell.new_emulator_pane(w, cx);
            let pane = only_pane(shell);
            assert_eq!(shell.workspace.emulator_panes[&pane].owner, chat);
            shell.delete_session(chat, w, cx);
            assert!(shell.workspace.tab_of(pane).is_some());
            assert_eq!(shell.workspace.emulator_panes[&pane].owner, heir);
            shell.close_all_emulators(w, cx);
            assert!(shell.workspace.emulator_panes.is_empty());
        })
        .unwrap();
}
