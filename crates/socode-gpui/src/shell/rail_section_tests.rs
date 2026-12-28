//! The sidebar's sections moving to the tool panel and back, one at a time.
use super::panel_places::tests::{drag_hold, drag_release, setup_window};
use super::panel_places::{PanelSide, RailSection, TOOL_FILES, TOOL_GRAPH, ToolHost};
use super::project_rail::ProjectRailRow;
use super::*;
use crate::right_panel::RightTab;
use crate::workspace::Workspace;
use gpui::{TestAppContext, VisualTestContext, WindowHandle, point};

const CHATS: &str = "/work/chats";
const EXTRA: &str = "/work/extra-project-";

/// A window with Chats, a pinned project, a group and enough projects to
/// scroll.
fn sections_window(cx: &mut TestAppContext) -> (WindowHandle<Shell>, VisualTestContext) {
    let (win, mut visual, _) = setup_window(cx);
    change(&win, &mut visual, |shell, _, cx| {
        shell.workspace.set_chats(CHATS.into());
        for i in 0..40 {
            shell.workspace.add_project(&format!("{EXTRA}{i}"));
        }
        shell.workspace.project = "/work/monocode".into();
        shell
            .workspace
            .project_rail_pinned
            .insert(format!("{EXTRA}0"));
        shell.create_project_rail_group(Some(&format!("{EXTRA}1")), cx);
    });
    (win, visual)
}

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

fn move_to(
    win: &WindowHandle<Shell>,
    visual: &mut VisualTestContext,
    section: RailSection,
    host: ToolHost,
) {
    change(win, visual, |shell, window, cx| {
        shell.move_tool_to_host(section.key(), host, None, &[], window, cx)
    });
}

fn center(visual: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center()
}

/// Whether the heading is drawn within the panel's column.
fn in_panel(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    let at = center(visual, selector);
    visual
        .debug_bounds("right-panel-frame")
        .is_some_and(|panel| panel.contains(&at))
}

#[gpui::test]
fn a_heading_drags_only_its_section_to_the_closed_and_open_panel_and_back(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    assert!(visual.debug_bounds("right-panel-frame").is_none());

    // Chats onto the strip at the closed panel's end.
    let main = visual.debug_bounds("main-pane-frame").unwrap();
    let strip = point(main.right() - px(40.), px(300.));
    let from = center(visual, "rail-heading-chats");
    drag_hold(visual, from, strip);
    assert!(visual.debug_bounds("layout-drop-strip-right").is_some());
    drag_release(visual, strip);
    change(&win, visual, |shell, _, cx| {
        assert_eq!(shell.section_host(RailSection::Chats), ToolHost::Panel);
        for stays in [
            RailSection::Pinned,
            RailSection::Groups,
            RailSection::Projects,
        ] {
            assert_eq!(shell.section_host(stays), ToolHost::Sidebar);
        }
        assert_eq!(shell.sidebar_side(), PanelSide::Left);
        assert_eq!(shell.panel_selected_tab(cx), Some(RailSection::Chats.tab()));
    });
    assert!(in_panel(visual, "rail-heading-chats"));
    assert!(!in_panel(visual, "rail-heading-projects"));
    assert!(visual.debug_bounds("sidebar-tool-tabs").is_none());
    assert!(visual.debug_bounds("right-panel-section-chats").is_some());

    // Groups onto the open panel's header, before Explorer.
    let tab = visual.debug_bounds("right-panel-explorer").unwrap();
    let before = point(tab.left() + px(2.), tab.center().y);
    let from = center(visual, "rail-heading-groups");
    drag_hold(visual, from, before);
    assert!(visual.debug_bounds("layout-drop-line").is_some());
    drag_release(visual, before);
    change(&win, visual, |shell, _, cx| {
        assert_eq!(
            shell.panel_header_keys(cx)[..2],
            [RailSection::Groups.key(), TOOL_FILES]
        );
        assert_eq!(
            shell.drawn_section(ToolHost::Panel, cx),
            Some(RailSection::Groups)
        );
    });

    // Dropped where it already is, a section changes nothing.
    let sidebar = point(px(100.), px(500.));
    let from = center(visual, "rail-heading-projects");
    drag_hold(visual, from, sidebar);
    assert!(visual.debug_bounds("layout-drop-highlight").is_none());
    drag_release(visual, sidebar);

    // Back by its tab, and by its heading in the panel.
    for (section, handle) in [
        (RailSection::Chats, "right-panel-section-chats"),
        (RailSection::Groups, "rail-heading-groups"),
    ] {
        let from = center(visual, handle);
        drag_hold(visual, from, sidebar);
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        drag_release(visual, sidebar);
        change(&win, visual, |shell, _, _| {
            assert_eq!(shell.section_host(section), ToolHost::Sidebar);
        });
    }
    change(&win, visual, |shell, _, _| {
        let headings: Vec<_> = (shell.project_rail_list.rows.iter())
            .filter_map(|row| match row {
                ProjectRailRow::Heading(label) => Some(*label),
                _ => None,
            })
            .collect();
        assert_eq!(headings, ["Chats", "Pinned", "Groups", "Projects"]);
    });
}

#[gpui::test]
fn the_sections_stay_in_reach_in_chats_and_without_git(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    move_to(&win, visual, RailSection::Chats, ToolHost::Panel);
    change(&win, visual, |shell, window, cx| {
        shell.open_tool(RightTab::Graph, false, window, cx)
    });

    // Picking Chats itself in the panel keeps the panel there.
    let tab = center(visual, "right-panel-section-chats");
    visual.simulate_click(tab, Default::default());
    draw(visual);
    change(&win, visual, |shell, window, cx| {
        assert_eq!(
            shell.drawn_section(ToolHost::Panel, cx),
            Some(RailSection::Chats)
        );
        shell.open_tool(RightTab::Graph, false, window, cx);
        shell.select_project(CHATS.into(), window, cx);
    });
    for selector in ["right-panel-frame", "right-panel-section-chats"] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(visual.debug_bounds("right-panel-history").is_none());
    assert!(in_panel(visual, "rail-heading-chats"));
    change(&win, visual, |shell, _, cx| {
        assert!(shell.workspace.in_chats());
        assert_eq!(
            shell.drawn_section(ToolHost::Panel, cx),
            Some(RailSection::Chats)
        );
        // The tool is only out of sight.
        let places = &shell.workspace.panel_places;
        assert_eq!(places.selected(ToolHost::Panel), Some(TOOL_GRAPH));
    });

    // The toggle works there, by click and by key.
    let toggle = center(visual, "toggle-right-panel");
    visual.simulate_click(toggle, Default::default());
    draw(visual);
    assert!(visual.debug_bounds("right-panel-frame").is_none());
    visual.dispatch_action(ToggleRightPanel);
    draw(visual);
    assert!(visual.debug_bounds("right-panel-frame").is_some());

    // As icons, only the section's is there.
    change(&win, visual, |shell, _, cx| {
        shell.workspace.preferences.tool_window_bar = true;
        assert_eq!(shell.visible_bar_tool_keys(cx), [RailSection::Chats.key()]);
    });
    assert!(visual.debug_bounds("tool-window-bar").is_some());
    assert!(visual.debug_bounds("tool-bar-terminal").is_none());
    assert!(in_panel(visual, "rail-heading-chats"));
    change(&win, visual, |shell, window, cx| {
        shell.workspace.preferences.tool_window_bar = false;
        shell.select_project("/work/monocode".into(), window, cx);
    });
    change(&win, visual, |shell, _, cx| {
        assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Graph));
        // A folder without Git.
        shell.git.update(cx, |g, cx| g.set_project("~".into(), cx));
    });
    assert!(in_panel(visual, "rail-heading-chats"));

    // Back in the sidebar, there is nothing to show without tools.
    move_to(&win, visual, RailSection::Chats, ToolHost::Sidebar);
    change(&win, visual, |shell, _, cx| {
        // The move read the project's Git again.
        shell.git.update(cx, |g, cx| g.set_project("~".into(), cx));
        assert!(!shell.panel_has_tools(cx));
    });
    assert!(visual.debug_bounds("right-panel-frame").is_none());
    assert!(visual.debug_bounds("rail-heading-chats").is_some());
}

#[gpui::test]
fn a_mono_shows_the_sections_in_the_sidebar_until_it_is_left(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    move_to(&win, visual, RailSection::Projects, ToolHost::Panel);
    assert!(in_panel(visual, "rail-heading-projects"));
    win.update(visual, |shell, window, cx| {
        (shell.mono_manager()).update(cx, |m, cx| m.create(Vec::new(), window, cx));
    })
    .unwrap();
    draw(visual);
    draw(visual);
    assert!(!in_panel(visual, "rail-heading-projects"));
    win.update(visual, |shell, _, cx| {
        assert!(shell.mono_active(cx));
        assert_eq!(shell.section_host(RailSection::Projects), ToolHost::Panel);
        shell.mono_manager().update(cx, |m, cx| m.close(cx));
        cx.notify();
    })
    .unwrap();
    draw(visual);
    draw(visual);
    assert!(in_panel(visual, "rail-heading-projects"));
}

#[gpui::test]
fn rows_in_the_panel_reorder_open_and_keep_their_scroll_position(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    move_to(&win, visual, RailSection::Projects, ToolHost::Panel);

    let order = |shell: &Shell| -> Vec<String> {
        (shell.workspace.projects.iter())
            .filter(|p| {
                shell
                    .workspace
                    .project_peers(&format!("{EXTRA}5"))
                    .contains(p)
            })
            .cloned()
            .collect()
    };
    let (rows, before) = change(&win, visual, |shell, _, _| {
        let before = order(shell);
        let at = |path: &String| shell.workspace.projects.iter().position(|p| p == path);
        ([at(&before[0]).unwrap(), at(&before[1]).unwrap()], before)
    });
    let row = |visual: &mut VisualTestContext, ix: usize| {
        let selector: &'static str = format!("rail-project-button-{ix}").leak();
        let bounds = visual.debug_bounds(selector).unwrap();
        point(bounds.left() + px(40.), bounds.center().y)
    };
    let (first, second) = (row(visual, rows[0]), row(visual, rows[1]));
    visual.simulate_mouse_down(first, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(second, MouseButton::Left, Default::default());
    visual.simulate_mouse_up(second, MouseButton::Left, Default::default());
    draw(visual);
    change(&win, visual, |shell, _, _| {
        let after = order(shell);
        assert_eq!((&after[0], &after[1]), (&before[1], &before[0]));
        assert_eq!(shell.section_host(RailSection::Projects), ToolHost::Panel);
    });

    // Scrolled, put behind another tab and back: at the same place.
    let x = center(visual, "panel-section").x;
    let top = change(&win, visual, |shell, _, cx| {
        shell.scroll_project_rail(x, px(200.), cx);
        shell.project_rail_viewport(x).unwrap()
    });
    let marker = change(&win, visual, |shell, _, _| shell.panel_scroll_top());
    assert!(marker.item_ix > 0);
    change(&win, visual, |shell, window, cx| {
        shell.open_tool(RightTab::Files, false, window, cx)
    });
    assert!(visual.debug_bounds("panel-section").is_none());
    change(&win, visual, |shell, window, cx| {
        shell.open_tool(RailSection::Projects.tab(), false, window, cx)
    });
    change(&win, visual, |shell, _, _| {
        let after = shell.panel_scroll_top();
        assert_eq!(after.item_ix, marker.item_ix);
        assert_eq!(after.offset_in_item, marker.offset_in_item);
        assert_eq!(shell.project_rail_viewport(x), Some(top));

        // The active project is found where it is.
        shell.workspace.project = format!("{EXTRA}39");
        shell.reveal_active_project_rail();
        assert!(shell.panel_scroll_top().item_ix > marker.item_ix);
    });
}

#[gpui::test]
fn all_sections_move_and_one_without_rows_comes_back_to_its_place(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    change(&win, visual, |shell, window, cx| {
        shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], window, cx);
        for section in RailSection::ALL {
            shell.move_tool_to_host(section.key(), ToolHost::Panel, None, &[], window, cx);
        }
        shell.move_tool_to_host(
            RailSection::Pinned.key(),
            ToolHost::Panel,
            None,
            &[],
            window,
            cx,
        );
        shell.select_sidebar_list(window, cx);
    });
    // The list keeps its tab, with nothing of the sections under it.
    assert!(visual.debug_bounds("sidebar-tab-projects").is_some());
    change(&win, visual, |shell, _, cx| {
        let list = &shell.project_rail_list;
        assert_eq!(
            shell.drawn_section(ToolHost::Panel, cx),
            Some(RailSection::Pinned)
        );
        assert!(matches!(
            list.rows[..],
            [
                ProjectRailRow::Heading("Pinned"),
                ProjectRailRow::Project { .. },
                ProjectRailRow::Gap
            ] | [
                ProjectRailRow::Monos,
                ProjectRailRow::Heading("Pinned"),
                ProjectRailRow::Project { .. },
                ProjectRailRow::Gap
            ]
        ));
    });

    let pin = format!("{EXTRA}0");
    change(&win, visual, |shell, _, cx| {
        shell.toggle_project_rail_pin(&pin, cx)
    });
    assert!(visual.debug_bounds("right-panel-section-pinned").is_none());
    change(&win, visual, |shell, _, cx| {
        assert_ne!(
            shell.panel_selected_tab(cx),
            Some(RailSection::Pinned.tab())
        );
        assert!(shell.workspace.right_panel_open);
        shell.toggle_project_rail_pin(&pin, cx);
    });
    assert!(visual.debug_bounds("right-panel-section-pinned").is_some());
}

#[gpui::test]
fn the_menus_move_a_section_reset_returns_it_and_its_place_is_saved(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    let heading = center(visual, "rail-heading-pinned");
    visual.simulate_mouse_down(heading, MouseButton::Right, Default::default());
    visual.simulate_mouse_up(heading, MouseButton::Right, Default::default());
    draw(visual);
    let target = MenuTarget::RailSection(RailSection::Pinned);
    change(&win, visual, |shell, window, cx| {
        assert!(shell.menu_open(&target));
        shell.close_menu(cx);
        shell.run_menu(target.clone(), "move-to-panel", None, window, cx);
        assert_eq!(shell.section_host(RailSection::Pinned), ToolHost::Panel);
        let saved = shell.workspace.saved_json();
        let restored = Workspace::restore(Some(&saved), &[], "/work/monocode");
        assert_eq!(restored.panel_places, shell.workspace.panel_places);
        let key = Some(RailSection::Pinned.key().to_owned());
        let host = ToolHost::Panel;
        shell.run_menu(
            MenuTarget::PanelTab { host, key },
            "move-to-sidebar",
            None,
            window,
            cx,
        );
        assert_eq!(shell.section_host(RailSection::Pinned), ToolHost::Sidebar);
        shell.run_menu(target, "move-to-panel", None, window, cx);
        shell.reset_panel_layout(window, cx);
        for section in RailSection::ALL {
            assert_eq!(shell.section_host(section), ToolHost::Sidebar);
        }
    });
    assert!(visual.debug_bounds("rail-heading-pinned").is_some());
}

#[gpui::test]
fn putting_away_a_focused_sidebar_tool_gives_the_keyboard_to_the_chat(cx: &mut TestAppContext) {
    let (win, mut visual) = sections_window(cx);
    let visual = &mut visual;
    change(&win, visual, |shell, window, cx| {
        shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], window, cx)
    });
    for close in [false, true] {
        change(&win, visual, |shell, window, cx| {
            shell.open_tool(RightTab::Files, true, window, cx)
        });
        change(&win, visual, |shell, window, cx| {
            let panel = shell.right_panel.clone().unwrap();
            let focus = panel.read(cx).tool_focus(RightTab::Files, cx);
            assert!(focus.contains_focused(window, cx));
            if close {
                shell.toggle_primary_sidebar(window, cx);
            } else {
                shell.select_sidebar_list(window, cx);
            }
            assert!(!focus.contains_focused(window, cx));
        });
    }
}
