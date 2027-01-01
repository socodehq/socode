//! Tabs in windows of their own (docs/native/tab-groups.md, "Windows").
use super::app_views::AppView;
use super::detached_window::{DROP_OFFSET, DetachedBody, DetachedRoot};
use super::drag_ghost::GhostHint;
use super::*;
use crate::review::ReviewTab;
use crate::shell::tests::window;
use gpui::{EntityInputHandler, Modifiers, TestAppContext, VisualTestContext, WindowHandle, point};

type Main = WindowHandle<Shell>;

fn setup(cx: &mut TestAppContext) -> (Main, i64, i64) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, a, b) = window(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.close_session_tab = "keep".into();
            shell.open(b, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    (window, a, b)
}

/// Another session of the current project, open in the main window.
fn session(main: Main, cx: &mut TestAppContext) -> i64 {
    let id = main
        .update(cx, |shell, w, cx| {
            let summary = locked(&shell.store)
                .unwrap()
                .create("codex", &shell.workspace.project)
                .unwrap();
            let id = summary.id;
            shell.add(summary, cx);
            shell.open_in_workspace(id, OpenIn::default(), w, cx);
            id
        })
        .unwrap();
    cx.run_until_parked();
    id
}

fn terminal(main: Main, cx: &mut TestAppContext) -> i64 {
    let id = main
        .update(cx, |shell, w, cx| {
            shell.new_title_terminal(w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    assert!(id < 0);
    id
}

fn detach(main: Main, id: i64, cx: &mut TestAppContext) -> WindowHandle<DetachedRoot> {
    main.update(cx, |shell, w, cx| shell.move_to_new_window(id, None, w, cx))
        .unwrap();
    cx.run_until_parked();
    host(main, id, cx)
}

fn host(main: Main, id: i64, cx: &mut TestAppContext) -> WindowHandle<DetachedRoot> {
    main.update(cx, |shell, _, _| {
        let window = shell.workspace.window_of(id).expect("a detached tab");
        shell.detached.open[&window].handle
    })
    .unwrap()
}

/// The tabs of each detached window, and the main window's shown tab.
fn windows(main: Main, cx: &mut TestAppContext) -> (Vec<Vec<i64>>, Option<i64>) {
    main.update(cx, |shell, _, _| {
        let windows = &shell.workspace.windows;
        assert_eq!(windows.len(), shell.detached.open.len());
        let tabs = windows.iter().map(|w| w.tabs.clone()).collect();
        (tabs, shell.workspace.active)
    })
    .unwrap()
}

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn file(name: &str) -> crate::review::ReviewTab {
    crate::review::ReviewTab::File {
        cwd: "/work/monocode".into(),
        path: format!("/work/monocode/{name}"),
    }
}

// ---- Moving a tab out and back ----

#[gpui::test]
fn moving_a_chat_keeps_its_view_and_draft(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    let view = main
        .update(cx, |shell, _, cx| {
            let chat = shell.sessions[&c].clone();
            let input = chat.read(cx).input.clone();
            input.update(cx, |input, cx| input.set_text("draft".into(), cx));
            chat
        })
        .unwrap();
    let window = detach(main, c, cx);
    main.update(cx, |shell, _, cx| {
        assert_eq!(shell.workspace.tab_of(c), None);
        assert_eq!(shell.workspace.active, Some(b));
        assert_eq!(shell.sessions[&c], view);
        assert_eq!(view.read(cx).input.read(cx).content, "draft");
    })
    .unwrap();
    window
        .update(cx, |root, w, cx| {
            assert!(root.snapshot.body == Some(DetachedBody::Chat(view.clone())));
            assert!(
                view.read(cx).input.focus_handle(cx).is_focused(w),
                "the moved chat has the keyboard in its window"
            );
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(
        visual
            .debug_bounds(selector(format!("detached-tab-{c}")))
            .is_some()
    );
}

#[gpui::test]
fn moving_a_terminal_keeps_its_shell(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let pane = terminal(main, cx);
    let view = main
        .update(cx, |shell, _, _| shell.terminal_pane_views[&pane].clone())
        .unwrap();
    let window = detach(main, pane, cx);
    window
        .update(cx, |root, _, _| {
            assert!(root.snapshot.body == Some(DetachedBody::Terminal(view.clone())))
        })
        .unwrap();
    main.update(cx, |shell, w, cx| shell.move_to_main_window(pane, w, cx))
        .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, _, _| {
        assert_eq!(shell.terminal_pane_views[&pane], view);
        assert_eq!(shell.workspace.active, Some(pane));
        assert_eq!(shell.workspace.tab_of(pane), shell.workspace.tab_of(b));
    })
    .unwrap();
    assert!(windows(main, cx).0.is_empty());
    assert!(
        window.update(cx, |_, _, _| ()).is_err(),
        "its window is gone"
    );
}

#[gpui::test]
fn detaching_the_last_tab_stays_in_the_project(cx: &mut TestAppContext) {
    let (main, a, b) = setup(cx);
    detach(main, b, cx);
    main.update(cx, |shell, _, _| {
        assert_eq!(shell.workspace.project, "/work/monocode");
        assert_ne!(shell.workspace.active, Some(a), "another project's tab");
        assert_eq!(shell.workspace.window_of(b), Some(1));
    })
    .unwrap();
}

#[gpui::test]
fn shell_changes_do_not_redraw_a_detached_window(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    let window = detach(main, c, cx);
    let renders = |cx: &mut TestAppContext| window.update(cx, |root, _, _| root.renders).unwrap();
    let before = renders(cx);
    for _ in 0..10 {
        main.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.run_until_parked();
    }
    assert_eq!(renders(cx), before);
    main.update(cx, |shell, _, cx| {
        shell.sessions[&c].update(cx, |chat, cx| {
            chat.summary.title = "Renamed".into();
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(renders(cx) > before, "a new title redraws the strip");
    window
        .update(cx, |root, _, _| {
            assert_eq!(root.snapshot.tabs[0].face.title, "Renamed")
        })
        .unwrap();
}

#[gpui::test]
fn the_menu_offers_only_tabs_that_can_move(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    main.update(cx, |shell, w, cx| {
        let offers = |shell: &Shell, id: i64, cx: &App| {
            let (_, items, _, _) = shell.group_tab_menu(id, cx);
            (items.iter())
                .any(|item| matches!(item, MenuItem::Action(action) if action.id == "new-window"))
        };
        assert!(offers(shell, b, cx));
        shell.open_inbox(w, cx);
        let inbox = shell.workspace.active.unwrap();
        assert!(shell.workspace.view_panes.contains_key(&inbox));
        assert!(!offers(shell, inbox, cx));
        shell.open_database(w, cx);
        assert!(offers(shell, shell.workspace.active.unwrap(), cx));
        shell.open_api(w, cx);
        assert!(offers(shell, shell.workspace.active.unwrap(), cx));
    })
    .unwrap();
}

// ---- Opening what is already in a window ----

#[gpui::test]
fn opening_a_detached_chat_reveals_it_without_a_second_tab(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    let d = session(main, cx);
    let window = detach(main, c, cx);
    main.update(cx, |shell, w, cx| {
        let into = shell.workspace.window_of(c).unwrap();
        shell.leave_main_for_test(d, into, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    for how in 0..3 {
        main.update(cx, |shell, w, cx| {
            shell.workspace.show_detached_tab(d);
            match how {
                0 => shell.open(c, w, cx),
                1 => shell.open_in_workspace(c, OpenIn::default(), w, cx),
                _ => shell.activate_session(c, w, cx),
            }
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(windows(main, cx), (vec![vec![c, d]], Some(b)));
        main.update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.tab_of(c), None)
        })
        .unwrap();
        window
            .update(cx, |root, w, _| {
                assert_eq!(root.snapshot.visible, c);
                assert!(w.is_window_active(), "its window came forward");
            })
            .unwrap();
    }
}

#[gpui::test]
fn opening_a_detached_file_finds_its_window(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let pane = main
        .update(cx, |shell, w, cx| {
            shell.open_review(file("a.rs"), w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    detach(main, pane, cx);
    main.update(cx, |shell, w, cx| {
        let panes = shell.workspace.review_owners.len();
        shell.open_review(file("a.rs"), w, cx);
        assert_eq!(shell.workspace.review_owners.len(), panes);
        assert_eq!(shell.workspace.tab_of(pane), None);
        assert_eq!(shell.workspace.active, Some(b));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(windows(main, cx).0, [vec![pane]]);
}

#[gpui::test]
fn a_detached_chat_stays_loaded_across_project_switches(cx: &mut TestAppContext) {
    let (main, a, b) = setup(cx);
    main.update(cx, |shell, w, cx| shell.open(a, w, cx))
        .unwrap();
    cx.run_until_parked();
    let rows = |shell: &Shell, cx: &App| {
        let chat = shell.sessions[&a].read(cx);
        chat.transcript.read(cx).rows().len()
    };
    let loaded = main.update(cx, |shell, _, cx| rows(shell, cx)).unwrap();
    assert!(loaded > 0);
    detach(main, a, cx);
    main.update(cx, |shell, w, cx| {
        shell.select_project("/work/monocode".into(), w, cx);
        shell.open(b, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, _, cx| {
        assert_eq!(rows(shell, cx), loaded);
        assert_eq!(shell.detached_visible().collect::<Vec<_>>(), [a]);
    })
    .unwrap();
}

#[gpui::test]
fn only_the_shown_tab_of_a_window_counts_as_seen(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    let d = session(main, cx);
    detach(main, c, cx);
    main.update(cx, |shell, w, cx| {
        let into = shell.workspace.window_of(c).unwrap();
        shell.leave_main_for_test(d, into, w, cx);
        let into = shell.workspace.window_of(d).unwrap();
        // Behind the main window, as a covered or minimized one is too.
        shell.detached.active = None;
        assert!(!shell.notice_session_visible(d, cx));
        assert!(shell.notice_session_visible(b, cx));
        // The user is in it: now the main window may be the covered one.
        shell.detached.active = Some(into);
        assert!(shell.notice_session_visible(d, cx));
        assert!(!shell.notice_session_visible(c, cx));
        assert!(!shell.notice_session_visible(b, cx));
    })
    .unwrap();
}

#[gpui::test]
fn sleeping_a_project_brings_its_tabs_back(cx: &mut TestAppContext) {
    let (main, a, b) = setup(cx);
    detach(main, b, cx);
    main.update(cx, |shell, w, cx| {
        shell.select_project("/work/another-project".into(), w, cx);
        shell.open(a, w, cx);
        shell.sleep_projects(vec!["/work/monocode".into()], 0, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (detached, active) = windows(main, cx);
    assert!(detached.is_empty());
    assert_eq!(active, Some(a));
    main.update(cx, |shell, _, _| {
        assert!(shell.workspace.tab_of(b).is_some())
    })
    .unwrap();
}

// ---- Dragging between windows ----

/// Drags from `from` to `to`, both in the coordinates of `visual`'s window.
fn drag(visual: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    let near = point(from.x + px(12.), from.y);
    for at in [near, to] {
        visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
    }
    visual.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
}

fn centre(visual: &mut VisualTestContext, name: String) -> Point<Pixels> {
    visual
        .debug_bounds(selector(name.clone()))
        .unwrap_or_else(|| panic!("{name} is drawn"))
        .center()
}

/// Gives the main window room around it on the test display.
fn small_main(main: Main, cx: &mut TestAppContext) {
    cx.simulate_window_resize(main.into(), gpui::size(px(1000.), px(700.)));
    cx.run_until_parked();
}

fn frame_of<V: 'static + Render>(
    window: WindowHandle<V>,
    cx: &mut TestAppContext,
) -> crate::screens::Frame {
    window
        .update(cx, |_, window, _| crate::screens::Frame::of(window))
        .unwrap()
}

#[gpui::test]
fn dropping_outside_opens_a_window_there(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    small_main(main, cx);
    let frame = frame_of(main, cx);
    let visual = &mut VisualTestContext::from_window(main.into(), cx);
    let from = centre(visual, format!("group-tab-{c}"));
    let to = point(px(1060.), px(216.));
    drag(visual, from, to);
    assert_eq!(windows(main, visual), (vec![vec![c]], Some(b)));
    let screen = frame.to_screen(to);
    main.update(visual, |shell, _, _| {
        assert!(shell.strips.drag.is_none() && shell.pane_drag.is_none());
        let [x, y, width, height] = shell.workspace.windows[0].bounds;
        assert_eq!((width, height), (900., 640.));
        assert_eq!(y, screen.y.as_f32() - 16.);
        // Pushed left so that all of it is on the 1920 point display.
        assert_eq!(x, (screen.x.as_f32() - DROP_OFFSET.0).min(1920. - 900.));
    })
    .unwrap();
}

#[gpui::test]
fn dropping_a_view_tab_outside_changes_nothing(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let inbox = main
        .update(cx, |shell, w, cx| {
            shell.open_inbox(w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    small_main(main, cx);
    let visual = &mut VisualTestContext::from_window(main.into(), cx);
    let from = centre(visual, format!("group-tab-{inbox}"));
    drag(visual, from, point(px(1200.), px(300.)));
    assert_eq!(windows(main, visual), (vec![], Some(inbox)));
    main.update(visual, |shell, _, _| {
        assert!(shell.strips.drag.is_none() && shell.pane_drag.is_none())
    })
    .unwrap();
}

#[gpui::test]
fn dropping_on_another_strip_inserts_at_the_slot(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    let d = session(main, cx);
    small_main(main, cx);
    // Its strip starts left of the main window, clear of it.
    let window = main
        .update(cx, |shell, w, cx| {
            shell.move_to_new_window(c, Some(point(px(0.), px(100.))), w, cx)
        })
        .map(|_| {
            cx.run_until_parked();
            host(main, c, cx)
        })
        .unwrap();
    let (here, there) = (frame_of(main, cx), frame_of(window, cx));
    let slot = {
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        centre(visual, format!("detached-tab-{c}"))
    };
    let before = there.to_screen(point(slot.x - px(20.), slot.y));
    assert!(there.contains(before) && !here.contains(before));
    let visual = &mut VisualTestContext::from_window(main.into(), cx);
    let from = centre(visual, format!("group-tab-{d}"));
    drag(visual, from, here.to_window(before));
    assert_eq!(windows(main, visual), (vec![vec![d, c]], Some(b)));
}

#[gpui::test]
fn dropping_on_the_main_window_returns_the_tab(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    small_main(main, cx);
    main.update(cx, |shell, w, cx| {
        shell.move_to_new_window(c, Some(point(px(1010.), px(100.))), w, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let window = host(main, c, cx);
    let (here, there) = (frame_of(main, cx), frame_of(window, cx));
    let target = {
        let visual = &mut VisualTestContext::from_window(main.into(), cx);
        centre(visual, format!("group-tab-{b}"))
    };
    let to = there.to_window(here.to_screen(point(target.x - px(20.), target.y)));
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let from = centre(visual, format!("detached-tab-{c}"));
    drag(visual, from, to);
    assert_eq!(windows(main, visual), (vec![], Some(c)));
    main.update(visual, |shell, _, _| {
        assert_eq!(
            shell.workspace.group_tabs(b),
            [c, b],
            "at the slot under it"
        )
    })
    .unwrap();
}

#[gpui::test]
fn a_detached_tab_dropped_in_its_own_strip_reorders(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    let d = session(main, cx);
    let window = detach(main, c, cx);
    main.update(cx, |shell, w, cx| {
        let into = shell.workspace.window_of(c).unwrap();
        shell.leave_main_for_test(d, into, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let (first, second) = (
        centre(visual, format!("detached-tab-{c}")),
        centre(visual, format!("detached-tab-{d}")),
    );
    drag(visual, second, point(first.x - px(10.), first.y));
    assert_eq!(windows(main, visual).0, [vec![d, c]]);
    // Dropped on its own body, it stays.
    let first = centre(visual, format!("detached-tab-{d}"));
    drag(visual, first, point(first.x, px(300.)));
    assert_eq!(windows(main, visual).0, [vec![d, c]]);
}

#[gpui::test]
fn a_scaled_interface_drops_where_the_pointer_is(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    main.update(cx, |shell, _, cx| {
        shell.workspace.preferences.ui_scale = 125;
        cx.notify();
    })
    .unwrap();
    small_main(main, cx);
    let frame = frame_of(main, cx);
    let visual = &mut VisualTestContext::from_window(main.into(), cx);
    let from = centre(visual, format!("group-tab-{c}"));
    // 1000 points wide, 800 of its own units: 840 is 50 points past it.
    let to = point(px(840.), px(160.));
    // The platform reports the pointer in points.
    drag(visual, from.map(|v| v * 1.25), to.map(|v| v * 1.25));
    main.update(visual, |shell, _, _| {
        let screen = frame.to_screen(to);
        assert_eq!(screen.y, frame.to_screen(Point::default()).y + px(200.));
        assert_eq!(
            shell.workspace.windows[0].bounds[1],
            screen.y.as_f32() - 16.
        );
    })
    .unwrap();
    let window = host(main, c, visual);
    window
        .update(visual, |_, w, _| assert_eq!(w.content_zoom(), 1.25))
        .unwrap();
}

#[gpui::test]
fn escape_cancels_a_drag_outside(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    cx.update(bind_keys);
    let c = session(main, cx);
    small_main(main, cx);
    let visual = &mut VisualTestContext::from_window(main.into(), cx);
    let from = centre(visual, format!("group-tab-{c}"));
    let to = point(px(1200.), px(300.));
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    visual.simulate_keystrokes("escape");
    visual.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(windows(main, visual), (vec![], Some(c)));
}

/// The dragged tab's page: its title and what it says.
fn ghost(
    owner: &Entity<super::drag_ghost::DragGhost>,
    cx: &mut TestAppContext,
) -> Option<(String, GhostHint, Point<Pixels>)> {
    owner.read_with(cx, |ghost, _| ghost.shown_for_test())
}

#[gpui::test]
fn a_dragged_tabs_page_follows_the_pointer_and_says_what_a_drop_does(cx: &mut TestAppContext) {
    if !super::drag_ghost::GHOST_WINDOW {
        return;
    }
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    let inbox = main
        .update(cx, |shell, w, cx| {
            shell.open_inbox(w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    small_main(main, cx);
    let frame = frame_of(main, cx);
    let page = main
        .update(cx, |shell, _, _| shell.drag_ghost.clone())
        .unwrap();
    let count = cx.windows().len();
    let visual = &mut VisualTestContext::from_window(main.into(), cx);
    let (none, left) = (Modifiers::default(), MouseButton::Left);
    let from = centre(visual, format!("group-tab-{c}"));
    visual.simulate_mouse_down(from, left, none);
    visual.simulate_mouse_move(point(from.x + px(12.), from.y), left, none);
    visual.run_until_parked();
    assert!(ghost(&page, visual).is_none(), "sorting its strip");
    let inside = point(px(500.), px(400.));
    visual.simulate_mouse_move(inside, left, none);
    visual.run_until_parked();
    let (_, hint, at) = ghost(&page, visual).unwrap();
    assert_eq!((hint, at), (GhostHint::DragOut, frame.to_screen(inside)));
    let outside = point(px(1200.), px(300.));
    visual.simulate_mouse_move(outside, left, none);
    visual.run_until_parked();
    let (_, hint, at) = ghost(&page, visual).unwrap();
    assert_eq!((hint, at), (GhostHint::NewWindow, frame.to_screen(outside)));
    assert_eq!(visual.windows().len(), count + 1);
    visual.simulate_mouse_up(outside, left, none);
    visual.run_until_parked();
    assert!(ghost(&page, visual).is_none());
    assert_eq!(visual.windows().len(), count + 1, "the tab's own window");
    // A tab that cannot leave says so, and escape takes the page away.
    visual.update(|_, cx| bind_keys(cx));
    let from = centre(visual, format!("group-tab-{inbox}"));
    visual.simulate_mouse_down(from, left, none);
    visual.simulate_mouse_move(outside, left, none);
    visual.run_until_parked();
    assert_eq!(ghost(&page, visual).unwrap().1, GhostHint::Stays);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(ghost(&page, visual).is_none());
    assert_eq!(visual.windows().len(), count + 1);
}

#[gpui::test]
fn a_detached_tabs_page_names_the_window_under_it(cx: &mut TestAppContext) {
    if !super::drag_ghost::GHOST_WINDOW {
        return;
    }
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    small_main(main, cx);
    main.update(cx, |shell, w, cx| {
        shell.move_to_new_window(c, Some(point(px(1010.), px(100.))), w, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let window = host(main, c, cx);
    let (here, there) = (frame_of(main, cx), frame_of(window, cx));
    let page = window
        .update(cx, |root, _, _| root.drag_ghost.clone())
        .unwrap();
    let count = cx.windows().len();
    let over_main = there.to_window(here.to_screen(point(px(300.), px(400.))));
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let (none, left) = (Modifiers::default(), MouseButton::Left);
    let from = centre(visual, format!("detached-tab-{c}"));
    visual.simulate_mouse_down(from, left, none);
    visual.simulate_mouse_move(point(from.x + px(12.), from.y), left, none);
    visual.run_until_parked();
    assert!(ghost(&page, visual).is_none(), "on its strip");
    for (at, hint) in [
        (point(px(400.), px(400.)), GhostHint::DragOut),
        (over_main, GhostHint::MainWindow),
    ] {
        visual.simulate_mouse_move(at, left, none);
        visual.run_until_parked();
        assert_eq!(ghost(&page, visual).unwrap().1, hint);
    }
    // The window goes in the middle of the drag: its page goes too.
    main.update(visual, |shell, w, cx| shell.move_to_main_window(c, w, cx))
        .unwrap();
    drop(page);
    visual.run_until_parked();
    assert_eq!(visual.windows().len(), count - 1);
}

// ---- Closing, keys and restart ----

#[gpui::test]
fn closing_the_window_returns_its_tabs_without_moving_the_main_one(cx: &mut TestAppContext) {
    let (main, a, b) = setup(cx);
    let c = session(main, cx);
    let d = session(main, cx);
    let window = detach(main, c, cx);
    main.update(cx, |shell, w, cx| {
        let into = shell.workspace.window_of(c).unwrap();
        shell.leave_main_for_test(d, into, w, cx);
        shell.select_project("/work/another-project".into(), w, cx);
        shell.open(a, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(visual.simulate_close());
    window.update(visual, |_, w, _| w.remove_window()).unwrap();
    visual.run_until_parked();
    assert_eq!(windows(main, visual), (vec![], Some(a)));
    main.update(visual, |shell, _, _| {
        assert_eq!(shell.workspace.project, "/work/another-project");
        assert_eq!(shell.workspace.group_tabs(b), [b, c, d]);
        assert_eq!(shell.workspace.visible_of(b), Some(b));
    })
    .unwrap();
}

#[gpui::test]
fn closing_the_last_tab_closes_the_window(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    cx.update(bind_keys);
    let c = session(main, cx);
    let window = detach(main, c, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.simulate_keystrokes("cmd-w");
    visual.run_until_parked();
    assert_eq!(windows(main, visual), (vec![], Some(b)));
    assert!(window.update(visual, |_, _, _| ()).is_err());
    main.update(visual, |shell, w, cx| {
        assert!(!shell.workspace.is_open(c));
        assert!(!shell.session_summaries[&c].archived);
        shell.reopen_closed_tab(w, cx);
        assert_eq!(
            shell.workspace.active,
            Some(c),
            "reopens in the main window"
        );
    })
    .unwrap();
}

#[gpui::test]
fn closing_a_dirty_file_tab_asks_first(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.txt").to_string_lossy().into_owned();
    std::fs::write(&path, "one\n").unwrap();
    let pane = main
        .update(cx, |shell, w, cx| {
            let tab = crate::review::ReviewTab::File {
                cwd: folder.path().to_string_lossy().into_owned(),
                path,
            };
            shell.open_review(tab, w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    let window = detach(main, pane, cx);
    window
        .update(cx, |root, w, cx| {
            let Some(DetachedBody::Review(review)) = &root.snapshot.body else {
                panic!("a file's body");
            };
            let editor = review.read(cx).active_editor().expect("its editor");
            let input = editor.read(cx).input.clone();
            input.update(cx, |input, cx| {
                input.replace_text_in_range(None, "unsaved", w, cx)
            });
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |root, _, _| assert!(root.snapshot.tabs[0].face.dirty))
        .unwrap();
    main.update(cx, |shell, _, cx| {
        assert!(shell.unsaved_files(cx), "quitting asks")
    })
    .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let close = centre(visual, format!("detached-tab-close-{pane}"));
    visual.simulate_click(close, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(
        windows(main, visual).0,
        [vec![pane]],
        "it waits for an answer"
    );
    main.update(visual, |shell, _, cx| assert!(shell.unsaved_files(cx)))
        .unwrap();
}

#[gpui::test]
fn closing_a_running_terminal_tab_asks_first(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let pane = terminal(main, cx);
    let window = detach(main, pane, cx);
    main.update(cx, |shell, _, cx| {
        shell.terminal_pane_views[&pane]
            .update(cx, |terminal, _| terminal.foreground = Some("cargo".into()));
    })
    .unwrap();
    let close = |cx: &mut TestAppContext| {
        window
            .update(cx, |root, w, cx| root.run_menu(pane, "close", w, cx))
            .unwrap();
        cx.run_until_parked();
    };
    close(cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(windows(main, cx).0, [vec![pane]]);
    close(cx);
    cx.simulate_prompt_answer("Close");
    cx.run_until_parked();
    assert!(windows(main, cx).0.is_empty());
    main.update(cx, |shell, _, _| {
        assert!(
            !shell.terminal_pane_views.contains_key(&pane),
            "its shell stops"
        )
    })
    .unwrap();
}

#[gpui::test]
fn a_deleted_session_leaves_its_window(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    detach(main, c, cx);
    main.update(cx, |shell, w, cx| shell.delete_session(c, w, cx))
        .unwrap();
    cx.run_until_parked();
    assert!(windows(main, cx).0.is_empty());
    main.update(cx, |shell, _, _| {
        assert!(!shell.session_summaries.contains_key(&c))
    })
    .unwrap();
}

#[gpui::test]
fn tabs_step_and_activate_with_the_main_windows_keys(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    cx.update(bind_keys);
    let c = session(main, cx);
    let d = session(main, cx);
    let window = detach(main, c, cx);
    main.update(cx, |shell, w, cx| {
        let into = shell.workspace.window_of(c).unwrap();
        shell.leave_main_for_test(d, into, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    for (keys, shown) in [("ctrl-tab", c), ("cmd-2", d), ("cmd-1", c), ("cmd-9", d)] {
        visual.simulate_keystrokes(keys);
        visual.run_until_parked();
        window
            .update(visual, |root, _, _| {
                assert_eq!(root.snapshot.visible, shown, "{keys}")
            })
            .unwrap();
    }
}

#[gpui::test]
fn the_main_window_takes_its_detached_windows_with_it(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    let window = detach(main, c, cx);
    // Detached windows alone do not keep the app open; another window does.
    let other = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| cx.new(|_| gpui::EmptyView))
            .unwrap()
    });
    let saved = main
        .update(cx, |shell, _, _| shell.workspace.saved_json())
        .unwrap();
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(window.update(cx, |_, _, _| ()).is_err());
    assert!(other.update(cx, |_, _, _| ()).is_ok());
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved["windows"][0]["tabs"], serde_json::json!([c]));
}

#[gpui::test]
fn detached_windows_do_not_keep_the_app_open(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let c = session(main, cx);
    detach(main, c, cx);
    assert!(!cx.update(|cx| crate::should_quit_after_window_closed(cx)));
    let quits = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = quits.clone();
    cx.update(|cx| {
        cx.on_window_closed(move |cx, _| {
            let answer = crate::should_quit_after_window_closed(cx);
            seen.borrow_mut().push((cx.windows().len(), answer));
        })
        .detach();
    });
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(quits.borrow().first(), Some(&(1, true)));
}

#[gpui::test]
fn restart_reopens_detached_windows(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let c = session(main, cx);
    detach(main, c, cx);
    let (store, saved) = main
        .update(cx, |shell, _, cx| {
            shell.persist(cx);
            (shell.store.clone(), shell.workspace.saved_json())
        })
        .unwrap();
    cx.run_until_parked();
    let summaries = main
        .update(cx, |shell, _, _| {
            shell.session_summaries.values().cloned().collect()
        })
        .unwrap();
    let again = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| Shell::new(store, summaries, "/work/monocode".into(), Some(saved), cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    assert_eq!(windows(again, cx), (vec![vec![c]], Some(b)));
    let window = host(again, c, cx);
    window
        .update(cx, |root, _, _| {
            assert!(matches!(root.snapshot.body, Some(DetachedBody::Chat(_))))
        })
        .unwrap();
}

// ---- One place for each tab, and what a detached tab asks of the main window ----

#[gpui::test]
fn a_detached_chat_dragged_from_the_sidebar_moves_into_the_main_window(cx: &mut TestAppContext) {
    for on_strip in [false, true] {
        let (main, _, b) = setup(cx);
        let c = session(main, cx);
        detach(main, c, cx);
        main.update(cx, |shell, w, cx| {
            let at = Point::default();
            shell.pane_drag = Some(PaneDrag {
                source: DragSource::Session(c),
                start: at,
                position: at,
                active: true,
                over: (!on_strip).then_some((b, Edge::Right)),
                group: on_strip.then_some(GroupDrop::Strip { group: b, index: 1 }),
            });
            shell.finish_pane_drag(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(windows(main, cx), (vec![], Some(c)), "strip: {on_strip}");
        main.update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.tab_of(c), shell.workspace.tab_of(b))
        })
        .unwrap();
    }
}

#[gpui::test]
fn a_line_of_a_detached_file_opens_in_that_file(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let folder = tempfile::tempdir().unwrap();
    let cwd = folder.path().to_string_lossy().into_owned();
    let open = |name: &str, at: Option<(usize, usize)>, cx: &mut TestAppContext| {
        let path = folder.path().join(name).to_string_lossy().into_owned();
        main.update(cx, |shell, w, cx| {
            shell.open_file_at(cwd.clone(), path, at, w, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let text = "line\n".repeat(20);
    std::fs::write(folder.path().join("a.txt"), &text).unwrap();
    std::fs::write(folder.path().join("b.txt"), &text).unwrap();
    open("a.txt", None, cx);
    let a = windows(main, cx).1.unwrap();
    detach(main, a, cx);
    open("b.txt", None, cx);
    let b = windows(main, cx).1.unwrap();
    let caret = |pane: i64, cx: &mut TestAppContext| {
        main.update(cx, |shell, _, cx| {
            let editor = shell.reviews[&pane].read(cx).active_editor().unwrap();
            let input = editor.read(cx).input.clone();
            input.read(cx).caret_for_test()
        })
        .unwrap()
    };
    let before = caret(b, cx);
    open("a.txt", Some((12, 1)), cx);
    assert_eq!(caret(b, cx), before, "the main window's file stays");
    assert_eq!(caret(a, cx), 11 * "line\n".len());
}

/// Session `a`'s project detached, with the main window on `b`'s.
fn detached_elsewhere(cx: &mut TestAppContext) -> (Main, i64, i64) {
    let (main, a, b) = setup(cx);
    main.update(cx, |shell, w, cx| shell.open(a, w, cx))
        .unwrap();
    cx.run_until_parked();
    detach(main, a, cx);
    main.update(cx, |shell, w, cx| {
        shell.open(b, w, cx);
        assert_eq!(shell.workspace.project, "/work/monocode");
    })
    .unwrap();
    cx.run_until_parked();
    (main, a, b)
}

#[gpui::test]
fn a_detached_chats_agent_page_joins_its_own_project(cx: &mut TestAppContext) {
    let (main, a, b) = detached_elsewhere(cx);
    main.update(cx, |shell, _, cx| {
        let page = shell.open_agent_browser_page(a, "about:blank".into(), false, cx);
        assert!(shell.workspace.is_open(page));
        assert!(!shell.workspace.group_tabs(b).contains(&page));
        assert_ne!(shell.workspace.tab_of(page), shell.workspace.tab_of(b));
        assert_eq!(shell.workspace.active, Some(b), "in the background");
    })
    .unwrap();
}

#[gpui::test]
fn a_link_in_a_detached_chat_opens_in_its_project_in_front(cx: &mut TestAppContext) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let (main, a, _) = detached_elsewhere(cx);
    let window = host(main, a, cx);
    window
        .update(cx, |_, w, cx| {
            w.activate_window();
            super::browser_links::open_link("http://localhost:3000/", false, w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, w, _| {
        assert_eq!(shell.workspace.project, "/work/another-project");
        let page = shell.workspace.active.unwrap();
        let state = &shell.workspace.browser_panes[&page];
        assert_eq!(state.url, "http://localhost:3000/");
        assert!(w.is_window_active());
    })
    .unwrap();
}

#[gpui::test]
fn an_artifact_in_a_detached_window_opens_as_a_tab_in_front(cx: &mut TestAppContext) {
    let (main, a, _) = detached_elsewhere(cx);
    let window = host(main, a, cx);
    let shown = |link: &str, cx: &mut TestAppContext| {
        cx.run_until_parked();
        main.update(cx, |shell, w, _| {
            assert!(shell.workspace.browser_panes.is_empty());
            assert!(w.is_window_active());
            let artifact =
                |tab: &ReviewTab| matches!(tab, ReviewTab::Artifact { url, .. } if url == link);
            (shell.workspace.reviews.values()).any(|review| review.tabs.iter().any(artifact))
        })
        .unwrap()
    };
    let link = "https://claude.ai/artifact/plan-1";
    window
        .update(cx, |_, w, cx| {
            w.activate_window();
            super::browser_links::open_reply_link(link, false, w, cx)
        })
        .unwrap();
    assert!(shown(link, cx));
    // As from a row of a library that was moved there.
    let link = "https://claude.ai/artifact/plan-2";
    window
        .update(cx, |_, w, cx| {
            w.activate_window();
            w.dispatch_action(Box::new(OpenArtifact(link.into())), cx)
        })
        .unwrap();
    assert!(shown(link, cx));
}

#[gpui::test]
fn what_a_detached_file_asks_of_the_main_window_brings_it_forward(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let pane = main
        .update(cx, |shell, w, cx| {
            shell.open_review(file("a.rs"), w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    let window = detach(main, pane, cx);
    window.update(cx, |_, w, _| w.activate_window()).unwrap();
    main.update(cx, |shell, w, cx| {
        assert!(!w.is_window_active());
        shell.select_project("/work/another-project".into(), w, cx);
        shell.reviews[&pane].update(cx, |_, cx| {
            cx.emit(crate::review::ReviewEvent::ShowInExplorer(
                "/work/monocode/a.rs".into(),
            ))
        });
    })
    .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, w, _| {
        assert!(w.is_window_active());
        assert_eq!(shell.workspace.project, "/work/monocode");
    })
    .unwrap();
}

#[gpui::test]
fn a_page_hears_its_address_field_in_the_window_it_moved_to(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let pane = main
        .update(cx, |shell, w, cx| {
            shell.new_browser_pane(None, w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    let page = main
        .update(cx, |shell, _, cx| shell.browser_page(pane, cx).unwrap())
        .unwrap();
    let window = detach(main, pane, cx);
    window
        .update(cx, |root, w, cx| {
            w.activate_window();
            w.focus(&root.focus, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let address = page.read_with(cx, |page, cx| page.address_focus_for_test(cx));
    page.read_with(cx, |page, _| assert!(!page.address_has_keyboard_for_test()));
    window.update(cx, |_, w, cx| w.focus(&address, cx)).unwrap();
    cx.run_until_parked();
    page.read_with(cx, |page, _| assert!(page.address_has_keyboard_for_test()));
}

// ---- The Database and API views: one of each in the whole app ----

/// The Database and API views read their files from folders of the test's.
fn tool_dirs(main: Main, cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    main.update(cx, |shell, _, _| {
        shell.database_dir = dir.path().join("db");
        shell.api_state_dir = dir.path().join("api");
    })
    .unwrap();
    dir
}

fn tool(main: Main, view: AppView, cx: &mut TestAppContext) -> i64 {
    let pane = main
        .update(cx, |shell, w, cx| {
            shell.open_app(view, w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    pane
}

#[gpui::test]
fn the_database_and_api_move_with_their_view_and_keyboard(cx: &mut TestAppContext) {
    let (main, _, b) = setup(cx);
    let _dir = tool_dirs(main, cx);
    for view in [AppView::Database, AppView::Api] {
        let pane = tool(main, view, cx);
        let (before, focus) = main
            .update(cx, |shell, _, cx| {
                let focus = match view {
                    AppView::Database => shell.database.as_ref().unwrap().focus_handle(cx),
                    _ => shell.api.as_ref().unwrap().focus_handle(cx),
                };
                (shell.app_view_handle(view).unwrap().entity_id(), focus)
            })
            .unwrap();
        let window = detach(main, pane, cx);
        window
            .update(cx, |root, w, cx| {
                let shown = match &root.snapshot.body {
                    Some(DetachedBody::Database(view)) => view.entity_id(),
                    Some(DetachedBody::Api(view)) => view.entity_id(),
                    _ => panic!("the view's body"),
                };
                assert_eq!(shown, before);
                assert_eq!(root.snapshot.tabs[0].face.title, view.label());
                assert!(focus.contains_focused(w, cx));
            })
            .unwrap();
        main.update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.active, Some(b));
            assert_eq!(shell.workspace.tab_of(pane), None);
        })
        .unwrap();
    }
}

#[gpui::test]
fn a_database_tab_is_named_after_its_database_in_either_window(cx: &mut TestAppContext) {
    use socode_core::db::{DataSource, DataSourceStore};
    let (main, _, b) = setup(cx);
    let dir = tool_dirs(main, cx);
    let pane = tool(main, AppView::Database, cx);
    let title = |main: Main, cx: &mut TestAppContext| {
        main.update(cx, |shell, _, cx| shell.tab_face(pane, cx).unwrap().title)
            .unwrap()
    };
    let keep = |database: &str, cx: &mut TestAppContext| {
        let mut source = DataSource::new("prod");
        source.database = database.into();
        DataSourceStore::new(&dir.path().join("db"))
            .save(&[source])
            .unwrap();
        main.update(cx, |shell, _, cx| {
            let view = shell.database.clone().unwrap();
            view.update(cx, |view, cx| view.reload_sources(cx));
        })
        .unwrap();
        cx.run_until_parked();
    };
    assert_eq!(title(main, cx), "Database");
    keep("shop", cx);
    assert_eq!(title(main, cx), "shop");

    // After a restart, behind another tab.
    let (store, saved, summaries, db) = main
        .update(cx, |shell, w, cx| {
            shell.open(b, w, cx);
            shell.persist(cx);
            (
                shell.store.clone(),
                shell.workspace.saved_json(),
                shell.session_summaries.values().cloned().collect(),
                shell.database_dir.clone(),
            )
        })
        .unwrap();
    let again = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                let project = "/work/monocode".into();
                let mut shell = Shell::new(store, summaries, project, Some(saved), cx);
                shell.database_dir = db;
                shell
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    assert_eq!(title(again, cx), "shop");
    again
        .update(cx, |shell, w, _| {
            assert_eq!(shell.workspace.active, Some(b));
            w.remove_window();
        })
        .unwrap();

    let window = detach(main, pane, cx);
    keep("stock", cx);
    window
        .update(cx, |root, _, _| {
            assert_eq!(root.snapshot.tabs[0].face.title, "stock")
        })
        .unwrap();
}

#[gpui::test]
fn opening_a_detached_database_turns_it_to_the_project_in_front(cx: &mut TestAppContext) {
    let (main, a, b) = setup(cx);
    let _dir = tool_dirs(main, cx);
    main.update(cx, |shell, w, cx| shell.open(a, w, cx))
        .unwrap();
    let other = tool(main, AppView::Database, cx);
    main.update(cx, |shell, w, cx| shell.open(b, w, cx))
        .unwrap();
    let pane = tool(main, AppView::Database, cx);
    assert_ne!(pane, other, "each project had a tab of its own");
    detach(main, pane, cx);
    main.update(cx, |shell, w, cx| {
        assert!(!shell.workspace.view_panes.contains_key(&other));
        assert!(shell.workspace.tab_of(a).is_some());
        shell.open(a, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, _, _| {
        assert_ne!(
            shell.view_pane_scope(pane),
            Some(shell.tab_scope()),
            "switching projects leaves it alone"
        );
    })
    .unwrap();
    main.update(cx, |shell, w, cx| shell.open_database(w, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(windows(main, cx), (vec![vec![pane]], Some(a)));
    main.update(cx, |shell, _, _| {
        assert_eq!(shell.view_pane_scope(pane), Some(shell.tab_scope()));
    })
    .unwrap();
    host(main, pane, cx)
        .update(cx, |_, w, _| assert!(w.is_window_active()))
        .unwrap();
}

#[gpui::test]
fn a_database_moved_back_shows_in_its_own_project(cx: &mut TestAppContext) {
    let (main, a, b) = setup(cx);
    let _dir = tool_dirs(main, cx);
    let pane = tool(main, AppView::Database, cx);
    let window = detach(main, pane, cx);
    main.update(cx, |shell, w, cx| shell.open(a, w, cx))
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |root, w, cx| root.run_menu(pane, "main-window", w, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(windows(main, cx), (vec![], Some(pane)));
    main.update(cx, |shell, _, _| {
        assert_eq!(shell.workspace.project, "/work/monocode");
        assert_eq!(shell.view_pane_scope(pane), Some(shell.tab_scope()));
        assert!(shell.workspace.group_tabs(b).contains(&pane));
    })
    .unwrap();
}

#[gpui::test]
fn a_detached_database_closes_itself_and_its_dialog_opens_there(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let _dir = tool_dirs(main, cx);
    let pane = tool(main, AppView::Database, cx);
    let window = detach(main, pane, cx);
    main.update(cx, |shell, w, cx| shell.run_databases_menu("add", w, cx))
        .unwrap();
    cx.run_until_parked();
    let dialog = main
        .update(cx, |shell, _, cx| {
            let view = shell.database.clone().unwrap();
            view.read(cx).dialog_focus_for_test(cx).expect("the dialog")
        })
        .unwrap();
    window
        .update(cx, |_, w, cx| assert!(dialog.contains_focused(w, cx)))
        .unwrap();
    main.update(cx, |shell, _, cx| {
        let view = shell.database.clone().unwrap();
        view.update(cx, |_, cx| cx.emit(crate::database::Event::Close));
    })
    .unwrap();
    cx.run_until_parked();
    assert!(windows(main, cx).0.is_empty());
    main.update(cx, |shell, _, _| {
        assert_eq!(shell.workspace.tab_of(pane), None)
    })
    .unwrap();
}

#[gpui::test]
fn a_chat_asked_for_in_the_detached_api_shows_in_front(cx: &mut TestAppContext) {
    // The chat sends its prompt; no agent of this Mac's user must get it.
    for name in ["SOCODE_CODEX_BINARY", "SOCODE_CLAUDE_BINARY"] {
        // SAFETY: nextest gives every test its own process.
        unsafe { std::env::set_var(name, "/usr/bin/false") };
    }
    let (main, _, _) = setup(cx);
    let _dir = tool_dirs(main, cx);
    let project = tempfile::tempdir().unwrap();
    let pane = tool(main, AppView::Api, cx);
    detach(main, pane, cx);
    main.update(cx, |shell, w, cx| {
        assert!(!w.is_window_active());
        shell.api.clone().unwrap().update(cx, |_, cx| {
            cx.emit(crate::api::Event::AskAgent {
                project: project.path().to_string_lossy().into_owned(),
                title: "API: GET one".into(),
                prompt: "why".into(),
            })
        });
    })
    .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, w, _| {
        assert!(w.is_window_active());
        let chat = shell.workspace.active.unwrap();
        assert_eq!(shell.session_summaries[&chat].title, "API: GET one");
    })
    .unwrap();
}

#[gpui::test]
fn sleeping_a_project_brings_its_database_back(cx: &mut TestAppContext) {
    let (main, a, _) = setup(cx);
    let _dir = tool_dirs(main, cx);
    let pane = tool(main, AppView::Database, cx);
    detach(main, pane, cx);
    main.update(cx, |shell, w, cx| {
        shell.open(a, w, cx);
        shell.sleep_projects(vec!["/work/monocode".into()], 0, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(windows(main, cx), (vec![], Some(a)));
}

#[gpui::test]
fn restart_reopens_a_detached_database(cx: &mut TestAppContext) {
    let (main, _, _) = setup(cx);
    let _dir = tool_dirs(main, cx);
    let pane = tool(main, AppView::Database, cx);
    detach(main, pane, cx);
    let (store, saved, summaries, dir) = main
        .update(cx, |shell, _, cx| {
            shell.persist(cx);
            (
                shell.store.clone(),
                shell.workspace.saved_json(),
                shell.session_summaries.values().cloned().collect(),
                shell.database_dir.clone(),
            )
        })
        .unwrap();
    let again = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                let project = "/work/monocode".into();
                let mut shell = Shell::new(store, summaries, project, Some(saved), cx);
                shell.database_dir = dir;
                shell
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    host(again, pane, cx)
        .update(cx, |root, _, _| {
            assert!(matches!(
                root.snapshot.body,
                Some(DetachedBody::Database(_))
            ))
        })
        .unwrap();
}

#[gpui::test]
fn a_detached_file_turns_into_a_page_in_its_window(cx: &mut TestAppContext) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let (main, _, b) = setup(cx);
    let big = main
        .update(cx, |shell, w, cx| {
            shell.open_review(file("big.html"), w, cx);
            shell.workspace.active.unwrap()
        })
        .unwrap();
    cx.run_until_parked();
    let root = detach(main, big, cx);
    let editor = main
        .update(cx, |shell, _, cx| {
            shell.reviews[&big].read(cx).active_editor().unwrap()
        })
        .unwrap();
    root.update(cx, |_, w, cx| {
        browser_links::turn_into_page("/work/monocode/big.html", editor.entity_id(), w, cx)
    })
    .unwrap();
    cx.run_until_parked();
    main.update(cx, |shell, _, _| {
        let [window] = &shell.workspace.windows[..] else {
            panic!("the file's window stays");
        };
        let page = window.visible;
        assert_eq!(window.tabs, [page]);
        assert_eq!(
            shell.workspace.browser_panes[&page].url,
            "file:///work/monocode/big.html"
        );
        assert_eq!(shell.workspace.active, Some(b));
    })
    .unwrap();
    root.update(cx, |root, _, _| {
        assert!(matches!(root.snapshot.body, Some(DetachedBody::Browser(_))));
    })
    .unwrap();
}
