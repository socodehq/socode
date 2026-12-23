use super::*;
use crate::settings::{Section, SettingsEvent};
use crate::shell::tests::window;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, point, size};

const M: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

/// A window with the active composer focused and Settings set to open as a
/// dialog, with the other session's id and the active one's.
fn setup(cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64, i64) {
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        crate::input::bind(cx);
        super::super::bind_keys(cx);
        crate::popover::bind(cx);
    });
    let (window, other, active) = window(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.settings_placement = "dialog".into();
            // Focus listeners only hear an active window.
            w.activate_window();
            shell.focus_active(w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    (window, other, active)
}

fn open(window: WindowHandle<Shell>, section: Section, cx: &mut VisualTestContext) {
    window
        .update(cx, |shell, w, cx| shell.open_settings(section, w, cx))
        .unwrap();
    cx.run_until_parked();
    cx.refresh().unwrap();
}

fn is_open(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> bool {
    window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.settings.is_some(), shell.settings_dialog.is_some());
            shell.settings.is_some()
        })
        .unwrap()
}

fn composer_focused(window: WindowHandle<Shell>, id: i64, cx: &mut VisualTestContext) -> bool {
    window
        .update(cx, |shell, w, cx| {
            let input = &shell.sessions[&id].read(cx).input;
            input.focus_handle(cx).is_focused(w)
        })
        .unwrap()
}

fn dialog_focused(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> bool {
    window
        .update(cx, |shell, w, cx| {
            let dialog = shell.settings_dialog.as_ref().unwrap();
            dialog.focus.contains_focused(w, cx)
        })
        .unwrap()
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is shown"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[test]
fn the_card_shrinks_with_the_window_and_stops_growing() {
    assert_eq!(card_size(820., 520.), (756., 456.));
    assert_eq!(card_size(2560., 1440.), (MAX_WIDTH, MAX_HEIGHT));
    assert_eq!(card_size(40., 40.), (0., 0.));
}

#[gpui::test]
fn settings_fill_the_window_when_chosen(cx: &mut TestAppContext) {
    let (window, _, active) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(cx, |shell, _, _| {
            shell.workspace.preferences.settings_placement = "window".into()
        })
        .unwrap();
    open(window, Section::General, cx);
    window
        .update(cx, |shell, _, _| {
            assert!(shell.settings_fill_window() && shell.settings_dialog.is_none())
        })
        .unwrap();
    assert!(cx.debug_bounds("settings-nav-back").is_some());
    assert!(cx.debug_bounds("settings-dialog").is_none());
    let pane: &'static str = Box::leak(format!("pane-{active}").into_boxed_str());
    assert!(cx.debug_bounds(pane).is_none(), "the workspace is replaced");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!is_open(window, cx));
    assert!(composer_focused(window, active, cx));
}

#[gpui::test]
fn the_dialog_leaves_the_workspace_drawn_in_both_layouts(cx: &mut TestAppContext) {
    let (window, _, active) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let pane: &'static str = Box::leak(format!("pane-{active}").into_boxed_str());
    for classic in [true, false] {
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.classic_layout = classic;
                shell.layout_changed(cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        let before = cx.debug_bounds(pane).expect("the session is drawn");
        open(window, Section::General, cx);
        assert_eq!(cx.debug_bounds(pane), Some(before), "and stays put");
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.workspace.active, Some(active));
                assert!(!shell.notice_session_visible(active, cx), "it is covered");
            })
            .unwrap();
        // One nav, in the dialog, without Back to app.
        let dialog = cx.debug_bounds("settings-dialog").unwrap();
        let nav = cx.debug_bounds("settings-nav").unwrap();
        let page = cx.debug_bounds("settings-view").unwrap();
        assert!(dialog.contains(&nav.origin) && dialog.contains(&page.origin));
        assert!(nav.right() <= page.left());
        assert!(cx.debug_bounds("settings-nav-back").is_none());
        click("settings-dialog-close", cx);
        assert!(!is_open(window, cx));
    }
}

#[gpui::test]
fn escape_the_close_button_and_the_scrim_close_it_and_focus_returns(cx: &mut TestAppContext) {
    let (window, _, active) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for how in ["escape", "button", "scrim"] {
        cx.simulate_keystrokes(&format!("{M}-,"));
        cx.run_until_parked();
        cx.refresh().unwrap();
        assert!(is_open(window, cx));
        assert!(dialog_focused(window, cx), "the keyboard moves in");
        // A press on the card is not one beside it.
        let card = cx.debug_bounds("settings-dialog").unwrap();
        cx.simulate_click(card.origin + point(px(60.), px(20.)), Modifiers::none());
        assert!(is_open(window, cx));
        match how {
            "escape" => cx.simulate_keystrokes("escape"),
            "button" => click("settings-dialog-close", cx),
            _ => cx.simulate_click(point(px(6.), px(200.)), Modifiers::none()),
        }
        cx.run_until_parked();
        assert!(!is_open(window, cx), "{how}");
        assert!(composer_focused(window, active, cx), "{how}");
    }
}

#[gpui::test]
fn escape_belongs_to_the_search_and_the_recorder_first(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    open(window, Section::Keybindings, cx);
    cx.simulate_keystrokes(&format!("{M}-f"));
    cx.simulate_input("theme");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-result-0").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(is_open(window, cx), "Escape closes the results");
    click("shortcut-App: Settings", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(is_open(window, cx), "Escape ends the recording");
    // An inner dialog draws and closes over it.
    open(window, Section::Mcp, cx);
    click("settings-add-mcp", cx);
    assert!(cx.debug_bounds("settings-management-dialog").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-management-dialog").is_none());
    assert!(is_open(window, cx), "Escape closes the inner dialog");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!is_open(window, cx));
}

#[gpui::test]
fn workspace_shortcuts_stop_at_the_dialog(cx: &mut TestAppContext) {
    let (window, _, active) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    open(window, Section::General, cx);
    let state = |cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, _| {
                let mut state = serde_json::to_value(&shell.workspace).unwrap();
                state["window"].take();
                (
                    state,
                    shell.navigation_revision,
                    shell.sessions.len(),
                    shell.everywhere.is_some() || shell.palette.is_some(),
                )
            })
            .unwrap()
    };
    let before = state(cx);
    for keys in [
        "t",
        "n",
        "w",
        "shift-w",
        "1",
        "b",
        "shift-b",
        "j",
        "`",
        "d",
        "k",
        "p",
        "[",
        "shift-]",
        "alt-n",
        "shift-left",
        "y",
    ] {
        cx.simulate_keystrokes(&format!("{M}-{keys}"));
        cx.run_until_parked();
        assert_eq!(state(cx), before, "{M}-{keys}");
        assert!(is_open(window, cx), "{M}-{keys}");
    }
    for keys in ["ctrl-tab", "ctrl-1", "ctrl-2", "f2"] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        assert_eq!(state(cx), before, "{keys}");
    }
    // The menu bar's way in, and one that takes an argument.
    cx.dispatch_action(crate::shell::WhatsNew);
    cx.dispatch_action(crate::shell::modes::SwitchMode(1));
    cx.dispatch_action(ActivateTab(0));
    cx.run_until_parked();
    assert_eq!(state(cx), before);
    for _ in 0..2 {
        cx.simulate_modifiers_change(Modifiers::shift());
        cx.simulate_modifiers_change(Modifiers::none());
    }
    cx.run_until_parked();
    assert_eq!(state(cx), before, "a double Shift");
    // Nothing takes the keyboard to the chat behind, and Tab goes round.
    window
        .update(cx, |shell, w, cx| {
            shell.pending_composer_focus = Some(active);
            shell.focus_active(w, cx);
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    for keys in ["tab", "tab", "tab", "shift-tab", "shift-tab"] {
        assert!(dialog_focused(window, cx), "before {keys}");
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }
    assert!(dialog_focused(window, cx));
    // The same keys reach the workspace once it closes.
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes(&format!("{M}-b"));
    cx.run_until_parked();
    assert_ne!(state(cx).0, before.0);
}

#[gpui::test]
fn it_opens_on_a_section_and_its_shortcut_keeps_it_open(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let section = |cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, cx| {
                shell.settings.as_ref().unwrap().read(cx).section
            })
            .unwrap()
    };
    open(window, Section::Browser, cx);
    assert_eq!(section(cx), Section::Browser);
    click("settings-nav-integrations", cx);
    assert_eq!(section(cx), Section::Integrations);
    // As in the full window: the shortcut goes to General.
    cx.simulate_keystrokes(&format!("{M}-,"));
    cx.run_until_parked();
    assert_eq!(section(cx), Section::General);
    assert!(is_open(window, cx));
    // The choice made in the dialog applies the next time.
    click("settings-settings-placement-window", cx);
    assert!(is_open(window, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    open(window, Section::General, cx);
    window
        .update(cx, |shell, _, _| assert!(shell.settings_fill_window()))
        .unwrap();
}

#[gpui::test]
fn what_navigates_the_workspace_closes_it(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for event in [
        SettingsEvent::ManageInboxProvider("github".into()),
        SettingsEvent::OpenSprint,
        SettingsEvent::Onboard,
    ] {
        open(window, Section::Integrations, cx);
        window
            .update(cx, |shell, _, cx| {
                let settings = shell.settings.clone().unwrap();
                settings.update(cx, |_, cx| cx.emit(event));
            })
            .unwrap();
        cx.run_until_parked();
        assert!(!is_open(window, cx));
    }
    window
        .update(cx, |shell, _, _| assert!(shell.onboarding.is_some()))
        .unwrap();
}

#[gpui::test]
fn native_pages_and_views_give_way_to_it(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let hidden = |cx: &mut VisualTestContext| {
        window
            .update(cx, |_, w, _| crate::modal::native_views_hidden(w))
            .unwrap()
    };
    open(window, Section::General, cx);
    crate::browser::take_covers();
    cx.refresh().unwrap();
    let whole = window.update(cx, |_, w, _| w.viewport_size()).unwrap();
    assert!(
        crate::browser::take_covers()
            .iter()
            .any(|cover| cover.size == whole),
        "every browser page is covered, beside the card too"
    );
    assert!(hidden(cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(!hidden(cx));
}

#[gpui::test]
fn a_dialog_opened_from_it_takes_the_clicks(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(px(900.), px(600.)));
    open(window, Section::Worktrees, cx);
    window
        .update(cx, |shell, _, cx| {
            let settings = shell.settings.clone().unwrap();
            settings.update(cx, |_, cx| {
                cx.emit(SettingsEvent::CreateWorktree("/work/monocode".into()))
            });
        })
        .unwrap();
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("worktree-dialog").is_some());
    click("worktree-dialog-cancel", cx);
    assert!(cx.debug_bounds("worktree-dialog").is_none());
    assert!(is_open(window, cx), "Settings stay behind it");
    assert!(dialog_focused(window, cx));
}

/// Nothing of the workspace takes the dialog's keyboard or presses.
fn assert_covers_the_workspace(window: WindowHandle<Shell>, cx: &mut VisualTestContext) {
    assert!(dialog_focused(window, cx));
    // Both presses land in the card: the nav's edge and the page's middle.
    for selector in ["settings-nav-browser", "settings-nav-general"] {
        click(selector, cx);
    }
    click("settings-settings-placement-window", cx);
    window
        .update(cx, |shell, _, _| {
            let preferences = &mut shell.workspace.preferences;
            assert_eq!(preferences.settings_placement, "window", "the press landed");
            preferences.settings_placement = "dialog".into();
        })
        .unwrap();
    assert!(is_open(window, cx) && dialog_focused(window, cx));
}

#[gpui::test]
fn mono_settings_close_for_it(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    let manager = window
        .update(cx, |shell, w, cx| {
            let manager = shell.mono_manager();
            manager.update(cx, |m, cx| {
                m.create(Vec::new(), w, cx);
                let id = m.active.clone().unwrap();
                m.open_settings(&id, w, cx);
            });
            manager
        })
        .unwrap();
    cx.run_until_parked();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    open(window, Section::General, cx);
    assert!(!manager.read_with(cx, |m, _| m.settings_open()));
    assert_covers_the_workspace(window, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!is_open(window, cx), "Escape closes Settings at once");
}

#[gpui::test]
fn open_menus_close_for_it_and_focus_returns_to_before_them(cx: &mut TestAppContext) {
    let (window, _, active) = setup(cx);
    window
        .update(cx, |shell, w, cx| shell.set_right_panel_open(true, w, cx))
        .unwrap();
    cx.run_until_parked();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for menu in ["model", "explorer", "footer branch", "modal branch"] {
        let is_shown = |cx: &mut VisualTestContext| {
            window
                .update(cx, |shell, _, cx| {
                    let panel = shell.right_panel.as_ref().unwrap().read(cx);
                    match menu {
                        "model" => shell.sessions[&active].read(cx).menu_open(),
                        "explorer" => panel.explorer.read(cx).menu_open(),
                        _ => panel.changes.read(cx).branch_picker_open(),
                    }
                })
                .unwrap()
        };
        window
            .update(cx, |shell, w, cx| {
                shell.focus_active(w, cx);
                let panel = shell.right_panel.clone().unwrap();
                let (explorer, changes) =
                    panel.read_with(cx, |p, _| (p.explorer.clone(), p.changes.clone()));
                use crate::changes::BranchPlace;
                match menu {
                    "model" => {
                        let view = shell.sessions[&active].clone();
                        view.update(cx, |view, cx| view.toggle_model_menu(w, cx))
                    }
                    "explorer" => explorer.update(cx, |e, cx| e.open_root_menu(w, cx)),
                    "footer branch" => changes.update(cx, |c, cx| {
                        c.toggle_branch_picker(BranchPlace::Footer, w, cx)
                    }),
                    _ => changes.update(cx, |c, cx| {
                        c.toggle_branch_picker(BranchPlace::Modal, w, cx)
                    }),
                }
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        assert!(is_shown(cx), "{menu} opened");
        open(window, Section::General, cx);
        assert!(!is_shown(cx), "{menu} closed");
        assert_covers_the_workspace(window, cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!is_open(window, cx), "{menu}");
        if menu == "model" {
            assert!(composer_focused(window, active, cx));
        }
    }
}

#[gpui::test]
fn opening_it_closes_the_palette_and_returns_to_before_it(cx: &mut TestAppContext) {
    let (window, _, active) = setup(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for from in ["palette", "everywhere", "history", "archive"] {
        window
            .update(cx, |shell, w, cx| match from {
                "palette" => shell.open_palette(w, cx),
                "everywhere" => shell.open_everywhere(None, None, w, cx),
                "history" => shell.open_browser_history(w, cx),
                _ => shell.open_archive(None, None, w, cx),
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        assert!(
            !composer_focused(window, active, cx),
            "{from} has the keyboard"
        );
        cx.simulate_keystrokes(&format!("{M}-,"));
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |shell, _, _| {
                assert!(
                    shell.palette.is_none() && shell.everywhere.is_none(),
                    "{from}"
                );
                assert!(
                    shell.browser_history.is_none() && shell.archive.is_none(),
                    "{from}"
                );
            })
            .unwrap();
        assert!(is_open(window, cx) && dialog_focused(window, cx), "{from}");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!is_open(window, cx), "{from}: one Escape closes it");
        assert!(composer_focused(window, active, cx), "{from}");
    }
}

#[gpui::test]
fn a_dialog_being_typed_in_stays_open(cx: &mut TestAppContext) {
    let (window, session, _) = setup(cx);
    window
        .update(cx, |shell, w, cx| {
            let project = shell.workspace.project.clone();
            let groups = shell.groups.entry(project).or_default();
            let folder = groups.create_folder(&[session], "folder".into()).unwrap();
            shell.open_folder_dialog(folder, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.simulate_input("1234");
    open(window, Section::General, cx);
    window
        .update(cx, |shell, _, _| assert!(shell.folder_dialog.is_some()))
        .unwrap();
    // It is in front, and Escape reaches it first.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    window
        .update(cx, |shell, _, _| assert!(shell.folder_dialog.is_none()))
        .unwrap();
    assert!(is_open(window, cx) && dialog_focused(window, cx));
}

#[gpui::test]
fn browser_mode_does_not_take_the_keyboard_from_it(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.set_mode(crate::modes::AppMode::Browser, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let page = window
        .update(cx, |shell, w, cx| {
            let pane = shell.workspace.browse.active.unwrap();
            let page = shell.browser_page(pane, cx).unwrap();
            let handle = page.focus_handle(cx);
            w.focus(&handle, cx);
            handle
        })
        .unwrap();
    cx.run_until_parked();
    open(window, Section::Browser, cx);
    assert!(dialog_focused(window, cx));
    window
        .update(cx, |shell, w, cx| {
            assert!(shell.browser_mode(), "it stays drawn behind");
            shell.focus_browse_page(w, cx);
            assert!(!page.contains_focused(w, cx));
            // The user on screen goes, as Settings' Browser page removes it.
            let tint = shell.workspace.browse.users()[0].tint;
            let user = shell.browse_add_user("Work", tint, cx).unwrap();
            shell.browse_switch_user(user, w, cx).unwrap();
            shell.browse_remove_user(user, w, cx).unwrap();
        })
        .unwrap();
    cx.run_until_parked();
    assert!(is_open(window, cx) && dialog_focused(window, cx));
    let tabs = |cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, _| {
                (
                    shell.workspace.browser_panes.len(),
                    shell.command_bar.is_some(),
                )
            })
            .unwrap()
    };
    let before = tabs(cx);
    for keys in ["w", "t", "l"] {
        cx.simulate_keystrokes(&format!("{M}-{keys}"));
        cx.run_until_parked();
        assert_eq!(tabs(cx), before, "{M}-{keys}");
    }
}

#[gpui::test]
fn closing_it_returns_the_keyboard_to_a_web_page(cx: &mut TestAppContext) {
    let (window, _, _) = setup(cx);
    window
        .update(cx, |shell, w, cx| {
            shell.set_mode(crate::modes::AppMode::Browser, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let page = window
        .update(cx, |shell, w, cx| {
            let pane = shell.workspace.browse.active.unwrap();
            let page = shell.browser_page(pane, cx).unwrap();
            page.update(cx, |page, cx| {
                page.open_address("https://page.test/".into(), cx)
            });
            let handle = page.focus_handle(cx);
            w.focus(&handle, cx);
            handle
        })
        .unwrap();
    cx.run_until_parked();
    open(window, Section::General, cx);
    assert!(dialog_focused(window, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    window
        .update(cx, |_, w, _| assert!(page.is_focused(w)))
        .unwrap();
}
