//! The left column, in the layout where it was missed: the sidebar closed to
//! its icon rail on the window's right, the tool window bar on and Chats off.
use super::panel_places::tests::{drag_hold, drag_release, setup_window};
use super::panel_places::{
    EDGE_STRIP_WIDTH, PanelSide, RailSection, TOOL_FILES, TOOL_GRAPH, ToolHost,
};
use super::*;
use crate::right_panel::RightTab;
use crate::workspace::Workspace;
use gpui::{TestAppContext, VisualTestContext, WindowHandle, point};

fn draw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.refresh().unwrap();
}

fn change<R>(
    win: &WindowHandle<Shell>,
    visual: &mut VisualTestContext,
    run: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
) -> R {
    let result = win
        .update(visual, |shell, window, cx| {
            let result = run(shell, window, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
            result
        })
        .unwrap();
    draw(visual);
    result
}

fn rail_window(
    cx: &mut TestAppContext,
    side: PanelSide,
    open: bool,
) -> (WindowHandle<Shell>, VisualTestContext, i64) {
    let (win, mut visual, session) = setup_window(cx);
    change(&win, &mut visual, |shell, _, cx| {
        shell.workspace.project_rail_open = open;
        shell.workspace.preferences.tool_window_bar = true;
        shell.set_sidebar_side(side, cx);
        shell.layout_changed(cx);
    });
    (win, visual, session)
}

fn bounds(visual: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
}

fn drag(visual: &mut VisualTestContext, from: &'static str, to: Point<Pixels>) {
    let from = bounds(visual, from).center();
    drag_hold(visual, from, to);
    drag_release(visual, to);
}

#[gpui::test]
fn explorer_alone_becomes_a_column_at_the_left_and_goes_back(cx: &mut TestAppContext) {
    let (win, mut visual, _) = rail_window(cx, PanelSide::Right, false);
    let visual = &mut visual;
    for handle in ["tool-bar-files", "rail-workspace-files"] {
        assert!(visual.debug_bounds("left-column-frame").is_none());
        let from = bounds(visual, handle).center();
        let left = point(px(30.), px(400.));
        drag_hold(visual, from, left);
        let strip = bounds(visual, "layout-drop-strip-left");
        assert_eq!(strip.left(), px(0.));
        assert_eq!(strip.size.width, px(EDGE_STRIP_WIDTH));
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        drag_release(visual, left);

        let column = bounds(visual, "left-column-frame");
        assert_eq!(column.left(), px(0.));
        assert_eq!(bounds(visual, "main-pane-frame").left(), column.right());
        assert!(visual.debug_bounds("left-column-explorer").is_some());
        assert!(visual.debug_bounds("left-column-pane").is_some());
        // Clear of the navigation, which floats over the window's top left.
        let toggle = bounds(visual, "toggle-sidebar");
        assert!(bounds(visual, "left-column-tabs").top() >= toggle.bottom());
        // One bar, still at the right, without Explorer; no panel opened.
        assert!(visual.debug_bounds("tool-bar-files").is_none());
        assert!(bounds(visual, "tool-window-bar").left() > column.right());
        assert!(visual.debug_bounds("right-panel-frame").is_none());
        change(&win, visual, |shell, _, cx| {
            assert_eq!(shell.column_items_here(cx), [TOOL_FILES]);
            assert_eq!(shell.tool_host(RightTab::Graph), ToolHost::Panel);
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
            assert!(!shell.workspace.project_rail_open);
            let saved = shell.workspace.saved_json();
            let restored = Workspace::restore(Some(&saved), &[], "/work/monocode");
            assert_eq!(restored.panel_places, shell.workspace.panel_places);
        });

        // It is in one place: its button left the rail too.
        assert!(visual.debug_bounds("rail-workspace-files").is_none());
        assert!(visual.debug_bounds("rail-workspace-changes").is_some());

        // Back onto the icon bar by its tab.
        let bar = bounds(visual, "tool-window-bar").center();
        drag(visual, "left-column-explorer", bar);
        assert!(visual.debug_bounds("left-column-frame").is_none());
        assert!(visual.debug_bounds("rail-workspace-files").is_some());
        change(&win, visual, |shell, window, cx| {
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Panel);
            shell.reset_panel_layout(window, cx);
            shell.set_right_panel_open(false, window, cx);
            shell.set_sidebar_side(PanelSide::Right, cx);
        });
    }
}

#[gpui::test]
fn the_sessions_button_moves_only_the_session_list(cx: &mut TestAppContext) {
    let (win, mut visual, session) = rail_window(cx, PanelSide::Right, false);
    let visual = &mut visual;
    let left = point(px(30.), px(400.));
    drag(visual, "rail-workspace-sessions", left);
    change(&win, visual, |shell, _, cx| {
        assert_eq!(shell.sidebar_side(), PanelSide::Right, "the sidebar stays");
        assert_eq!(shell.column_items_here(cx), [RailSection::Sessions.key()]);
        for section in RailSection::LISTED {
            assert_eq!(shell.section_host(section), ToolHost::Sidebar);
        }
    });
    let column = bounds(visual, "left-column-frame");
    let list = bounds(visual, "sessions-section");
    assert!(column.contains(&list.center()));
    assert!(bounds(visual, "sidebar-sessions").size.height > px(100.));
    assert!(visual.debug_bounds("rail-workspace-sessions").is_none());

    // It lists the sessions of the project in front.
    change(&win, visual, |shell, window, cx| {
        shell.open(session, window, cx)
    });
    change(&win, visual, |shell, _, cx| {
        assert!(shell.sidebar_session_ids(cx).contains(&session))
    });
    assert!(visual.debug_bounds("sessions-section").is_some());

    // Explorer joins it as a tab at the insertion line; no second column.
    let tabs = bounds(visual, "left-column-tabs");
    let from = bounds(visual, "tool-bar-files").center();
    let start = point(tabs.left() + px(8.), tabs.center().y);
    drag_hold(visual, from, start);
    assert!(visual.debug_bounds("layout-drop-line").is_some());
    drag_release(visual, start);
    change(&win, visual, |shell, _, cx| {
        assert_eq!(
            shell.column_items_here(cx),
            [TOOL_FILES, RailSection::Sessions.key()]
        );
        assert_eq!(
            shell.selected_item(ToolHost::Column, cx),
            Some(RightTab::Files)
        );
    });
    assert_eq!(bounds(visual, "left-column-frame"), column);
    let button = bounds(visual, "section:sessions").center();
    visual.simulate_click(button, Default::default());
    draw(visual);
    assert!(visual.debug_bounds("sessions-section").is_some());

    // To the tool panel, and home: the rail stays closed.
    let bar = bounds(visual, "tool-window-bar").center();
    drag(visual, "section:sessions", bar);
    let panel = bounds(visual, "right-panel-frame");
    assert!(panel.contains(&bounds(visual, "sessions-section").center()));
    assert!(visual.debug_bounds("rail-workspace-sessions").is_none());
    let rail = bounds(visual, "project-rail-compact-room").center();
    drag(visual, "tool-bar-section:sessions", rail);
    change(&win, visual, |shell, _, _| {
        assert_eq!(shell.section_host(RailSection::Sessions), ToolHost::Sidebar);
        assert!(!shell.workspace.project_rail_open);
        assert_eq!(shell.sidebar_side(), PanelSide::Right);
    });
    assert!(visual.debug_bounds("sessions-section").is_none());
    assert!(visual.debug_bounds("rail-workspace-sessions").is_some());
}

#[gpui::test]
fn the_open_sidebar_lists_no_sessions_while_their_list_is_elsewhere(cx: &mut TestAppContext) {
    use super::project_rail::ProjectRailRow;
    let (win, mut visual, session) = rail_window(cx, PanelSide::Left, true);
    let visual = &mut visual;
    change(&win, visual, |shell, window, cx| {
        shell.open(session, window, cx);
        let project = shell.workspace.project.clone();
        shell.workspace.project_rail_expanded.insert(project);
    });
    for host in [ToolHost::Sidebar, ToolHost::Panel, ToolHost::Column] {
        change(&win, visual, |shell, window, cx| {
            if host != ToolHost::Sidebar {
                let key = RailSection::Sessions.key();
                shell.move_tool_to_host(key, host, None, &[], window, cx);
            }
        });
        change(&win, visual, |shell, _, cx| {
            let rows = &shell.project_rail_list.rows;
            let listed = (rows.iter())
                .any(|row| matches!(row, ProjectRailRow::Session { id, .. } if *id == session));
            assert_eq!(listed, host == ToolHost::Sidebar, "{host:?}");
            // A rename's field opens in the list that is drawn.
            let in_rail = shell.list_rename_host(cx) == session_groups::RenameHost::Rail;
            assert_eq!(in_rail, listed);
        });
        assert_eq!(
            visual.debug_bounds("sessions-section").is_some(),
            host != ToolHost::Sidebar
        );
    }
}

#[gpui::test]
fn the_column_stands_beside_a_left_sidebar_and_holds_sections(cx: &mut TestAppContext) {
    let (win, mut visual, _) = rail_window(cx, PanelSide::Left, true);
    let visual = &mut visual;
    change(&win, visual, |shell, _, _| {
        shell.workspace.set_chats("/work/chats".into());
        shell.workspace.project = "/work/monocode".into();
    });
    let main = bounds(visual, "main-pane-frame").left();
    drag(
        visual,
        "rail-heading-projects",
        point(main + px(30.), px(500.)),
    );
    let column = bounds(visual, "left-column-frame");
    assert_eq!(column.left(), main);
    assert!(column.contains(&bounds(visual, "rail-heading-projects").center()));
    assert!(!column.contains(&bounds(visual, "rail-heading-chats").center()));

    // Chats in the panel at the same time: each side draws its own rows.
    let bar = bounds(visual, "tool-window-bar").center();
    drag(visual, "rail-heading-chats", bar);
    let panel = bounds(visual, "right-panel-frame");
    assert!(panel.contains(&bounds(visual, "rail-heading-chats").center()));
    assert!(column.contains(&bounds(visual, "rail-heading-projects").center()));

    // In Chats and without tools the column keeps its section, not the tool.
    change(&win, visual, |shell, window, cx| {
        shell.move_tool_to_host(TOOL_GRAPH, ToolHost::Column, None, &[], window, cx);
        assert_eq!(
            shell.selected_item(ToolHost::Column, cx),
            Some(RightTab::Graph)
        );
        shell.workspace.project = "/work/chats".into();
    });
    change(&win, visual, |shell, _, cx| {
        assert_eq!(
            shell.drawn_section(ToolHost::Column, cx),
            Some(RailSection::Projects)
        );
        shell.workspace.project = "/work/monocode".into();
    });
    assert!(visual.debug_bounds("left-column-history").is_some());

    // The menu, and a drop on the sidebar: a tab in it, as before.
    change(&win, visual, |shell, window, cx| {
        let target = MenuTarget::RailSection(RailSection::Projects);
        shell.run_menu(target, "move-to-sidebar", None, window, cx);
    });
    let sidebar = bounds(visual, "project-rail-scroll").center();
    drag(visual, "left-column-history", sidebar);
    assert!(visual.debug_bounds("left-column-frame").is_none());
    assert!(visual.debug_bounds("sidebar-tab-history").is_some());
}

#[gpui::test]
fn the_column_resizes_and_leaves_with_a_mono_mode_or_reset(cx: &mut TestAppContext) {
    let (win, mut visual, _) = rail_window(cx, PanelSide::Right, false);
    let visual = &mut visual;
    change(&win, visual, |shell, window, cx| {
        shell.move_tool_to_host(TOOL_FILES, ToolHost::Column, None, &[], window, cx)
    });
    let before = bounds(visual, "left-column-frame");
    let from = bounds(visual, "left-column-resize").center();
    let to = from + point(px(60.), px(0.));
    visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
    visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
    draw(visual);
    let after = bounds(visual, "left-column-frame");
    assert_eq!(after.size.width, before.size.width + px(60.));

    change(&win, visual, |shell, window, cx| {
        shell.set_mode(crate::modes::AppMode::Browser, window, cx)
    });
    assert!(visual.debug_bounds("left-column-frame").is_none());
    change(&win, visual, |shell, window, cx| {
        shell.set_mode(crate::modes::AppMode::Dev, window, cx)
    });
    assert_eq!(bounds(visual, "left-column-frame"), after);
    change(&win, visual, |shell, window, cx| {
        shell.reset_panel_layout(window, cx)
    });
    assert!(visual.debug_bounds("left-column-frame").is_none());
    assert!(visual.debug_bounds("tool-bar-files").is_some());
}
