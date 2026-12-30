//! The Edit environment dialog. The projects are temporary folders, and the
//! user's own agent folders are never read.
use super::super::session_agent_rows::CLAUDE_HOME;
use super::*;
use crate::{review::ReviewTab, shell::tests::window};
use gpui::{EntityInputHandler, Modifiers, TestAppContext, VisualTestContext, WindowHandle, size};
use socode_core::{project_appearance::COLORS, terminal_setup::Venv};
use std::{fs, time::SystemTime};
use tempfile::TempDir;

struct Fixture {
    window: WindowHandle<Shell>,
    chat: i64,
    project: String,
    folder: TempDir,
}

/// A chat of a Git project with one instruction file, `setup` saved for it.
fn fixture(cx: &mut TestAppContext, setup: Option<TerminalSetup>) -> Fixture {
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update(crate::input::bind);
    cx.update(crate::popover::bind);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("widgets");
    fs::create_dir_all(path.join(".git")).unwrap();
    fs::write(path.join("CLAUDE.md"), "Made-up instructions.\n").unwrap();
    let project = path.to_string_lossy().into_owned();
    let (window, _, _) = window(cx);
    cx.simulate_window_resize(window.into(), size(px(1800.), px(1200.)));
    let chat = window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.session_side_panel = true;
            shell.workspace.preferences.close_session_tab = "keep".into();
            shell.apply_preferences(cx);
            shell.workspace.add_project(&project);
            shell.set_project_terminal_setup(&project, setup, cx);
            let summary = locked(&shell.store)
                .unwrap()
                .create("claude", &project)
                .unwrap();
            let id = summary.id;
            shell.add(summary, cx);
            shell.open(id, w, cx);
            id
        })
        .unwrap();
    cx.run_until_parked();
    Fixture {
        window,
        chat,
        project,
        folder,
    }
}

fn shown(f: &Fixture, cx: &mut VisualTestContext) -> Option<Entity<EditEnvironment>> {
    f.window
        .update(cx, |shell, _, _| shell.edit_environment_dialog())
        .unwrap()
}

fn open(f: &Fixture, cx: &mut VisualTestContext) -> Entity<EditEnvironment> {
    f.window
        .update(cx, |shell, w, cx| {
            shell.open_edit_environment(f.chat, w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    shown(f, cx).expect("the dialog is open")
}

fn bounds(cx: &mut VisualTestContext, name: &str) -> Option<Bounds<Pixels>> {
    // The dialog is centred by the height its last frame had.
    cx.update(|window, _| window.refresh());
    cx.debug_bounds(Box::leak(name.to_owned().into_boxed_str()))
}

fn click(cx: &mut VisualTestContext, name: &str) {
    let at = bounds(cx, name).unwrap_or_else(|| panic!("{name} is drawn"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

type Stored = (Option<ProjectAppearance>, bool, Option<TerminalSetup>);

fn stored(f: &Fixture, cx: &mut VisualTestContext) -> Stored {
    f.window
        .update(cx, |shell, _, _| {
            (
                shell.workspace.project_appearance.get(&f.project).cloned(),
                shell.workspace.starts_in_worktree(&f.project),
                shell.project_terminal_setup(&f.project).cloned(),
            )
        })
        .unwrap()
}

fn type_into(
    cx: &mut VisualTestContext,
    dialog: &Entity<EditEnvironment>,
    field: impl Fn(&EditEnvironment) -> Entity<Input>,
    text: &str,
) {
    dialog.update(cx, |dialog, cx| {
        field(dialog).update(cx, |input, cx| input.set_text(text.to_owned(), cx))
    });
    cx.run_until_parked();
}

/// The file shown in the chat's own panel.
fn opened_file(f: &Fixture, cx: &mut VisualTestContext) -> String {
    f.window
        .update(cx, |shell, _, _| {
            let pane = shell.focused_pane().unwrap();
            assert_eq!(shell.workspace.panel_of(pane), Some(f.chat));
            match &shell.workspace.reviews[&pane].tabs[..] {
                [ReviewTab::File { path, .. }] => path.clone(),
                tabs => panic!("{tabs:?}"),
            }
        })
        .unwrap()
}

/// Chooses the row `at` of the open popup with the keyboard.
fn pick(cx: &mut VisualTestContext, dialog: &Entity<EditEnvironment>, at: usize) {
    dialog.read_with(cx, |dialog, _| assert!(dialog.menu.is_some()));
    for _ in 0..at {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

/// Every way of leaving without Save.
const LEAVING: [fn(&mut VisualTestContext); 5] = [
    |cx| click(cx, "edit-environment-cancel"),
    |cx| click(cx, "edit-environment-close"),
    |cx| {
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    },
    |cx| {
        cx.dispatch_action(DismissMenu);
        cx.run_until_parked();
    },
    |cx| {
        cx.simulate_click(gpui::point(px(5.), px(5.)), Modifiers::default());
        cx.run_until_parked();
    },
];

#[gpui::test]
fn save_applies_the_name_the_worktree_box_and_the_variables(cx: &mut TestAppContext) {
    let f = fixture(cx, None);
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let before = stored(&f, cx);
    let dialog = open(&f, cx);
    // A project without a setup does not hand variables to agents unasked.
    dialog.read_with(cx, |dialog, _| assert!(!dialog.agents));
    // The name field has the keyboard, its text selected.
    cx.simulate_input("Sample widgets");
    click(cx, "edit-environment-worktree");
    click(cx, "edit-environment-variables");
    click(cx, "edit-environment-add");
    cx.simulate_input("MODE");
    click(cx, "edit-environment-value-0");
    cx.simulate_input("dev");
    // A draft until Save.
    assert_eq!(stored(&f, cx), before);

    click(cx, "edit-environment-save");
    assert!(shown(&f, cx).is_none());
    let (appearance, worktree, setup) = stored(&f, cx);
    assert_eq!(appearance.unwrap().name, "Sample widgets");
    assert!(worktree);
    let expected = TerminalSetup {
        environment: "MODE=dev".into(),
        agents: false,
        ..Default::default()
    };
    assert_eq!(setup, Some(expected.clone()));

    open(&f, cx);
    click(cx, "edit-environment-variables");
    click(cx, "edit-environment-agents");
    click(cx, "edit-environment-save");
    let expected = TerminalSetup {
        agents: true,
        ..expected
    };
    assert_eq!(stored(&f, cx).2, Some(expected));
}

#[gpui::test]
fn leaving_an_untouched_dialog_changes_nothing_and_asks_nothing(cx: &mut TestAppContext) {
    let f = fixture(cx, None);
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let before = stored(&f, cx);
    for leave in LEAVING {
        open(&f, cx);
        leave(cx);
        assert!(!cx.has_pending_prompt());
        assert!(shown(&f, cx).is_none());
    }
    assert_eq!(stored(&f, cx), before);
}

#[gpui::test]
fn unsaved_edits_are_asked_about(cx: &mut TestAppContext) {
    let f = fixture(cx, None);
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let before = stored(&f, cx);
    for leave in LEAVING {
        open(&f, cx);
        click(cx, "edit-environment-worktree");
        leave(cx);
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            "Save changes to this environment?"
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(shown(&f, cx).is_some());
        leave(cx);
        cx.simulate_prompt_answer("Discard");
        cx.run_until_parked();
        assert!(shown(&f, cx).is_none());
    }
    assert_eq!(stored(&f, cx), before);

    open(&f, cx);
    click(cx, "edit-environment-worktree");
    click(cx, "edit-environment-cancel");
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    assert!(shown(&f, cx).is_none());
    assert!(stored(&f, cx).1);
}

#[gpui::test]
fn an_unchanged_name_is_not_stored_as_the_projects_name(cx: &mut TestAppContext) {
    let f = fixture(cx, None);
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let before = stored(&f, cx);
    open(&f, cx);
    click(cx, "edit-environment-save");
    assert_eq!(stored(&f, cx), before);

    open(&f, cx);
    // The folder's name, typed over itself.
    cx.simulate_input("widgets");
    click(cx, "edit-environment-save");
    assert!(!cx.has_pending_prompt());
    assert_eq!(stored(&f, cx), before);

    open(&f, cx);
    click(cx, "project-color-1");
    click(cx, "edit-environment-save");
    let appearance = stored(&f, cx).0.unwrap();
    assert_eq!(appearance.name, "");
    assert_eq!(appearance.color, Some(COLORS[1]));
}

#[gpui::test]
fn what_the_dialog_does_not_edit_survives_a_save(cx: &mut TestAppContext) {
    let setup = TerminalSetup {
        environment: "# made up\nMODE=dev\n\nexport NAME='sample value'".into(),
        env_file: ".env.sample".into(),
        venv: Venv::Path(".venv-sample".into()),
        commands: "make setup".into(),
        agents: true,
    };
    let f = fixture(cx, Some(setup.clone()));
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let dialog = open(&f, cx);
    dialog.read_with(cx, |dialog, _| assert!(dialog.agents));
    type_into(cx, &dialog, |dialog| dialog.rows[0].value.clone(), "prod");
    click(cx, "edit-environment-save");
    let expected = TerminalSetup {
        environment: "# made up\nMODE=prod\n\nexport NAME='sample value'".into(),
        ..setup
    };
    assert_eq!(stored(&f, cx).2, Some(expected));
}

#[gpui::test]
fn values_are_masked_until_their_row_is_revealed(cx: &mut TestAppContext) {
    let setup = TerminalSetup {
        environment: "MODE=dev\nKEY=made-up".into(),
        ..Default::default()
    };
    let f = fixture(cx, Some(setup));
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let dialog = open(&f, cx);
    click(cx, "edit-environment-variables");
    // What the field gives the screen and the input method.
    let drawn = |cx: &mut VisualTestContext| {
        f.window
            .update(cx, |_, w, cx| {
                [0, 1].map(|at| {
                    let value = dialog.read(cx).rows[at].value.clone();
                    value.update(cx, |input, cx| {
                        let end = input.content.encode_utf16().count();
                        input.text_for_range(0..end, &mut None, w, cx).unwrap()
                    })
                })
            })
            .unwrap()
    };
    assert_eq!(drawn(cx), ["***", "*******"]);
    click(cx, "edit-environment-reveal-1");
    assert_eq!(drawn(cx), ["***", "made-up"]);
    click(cx, "edit-environment-reveal-1");
    assert_eq!(drawn(cx), ["***", "*******"]);
}

#[gpui::test]
fn a_row_that_cannot_be_saved_blocks_save_and_says_why(cx: &mut TestAppContext) {
    // An older setup may hold a name that is refused now.
    let setup = TerminalSetup {
        environment: "PATH=/made/up\nMODE=dev".into(),
        ..Default::default()
    };
    let f = fixture(cx, Some(setup.clone()));
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let dialog = open(&f, cx);
    click(cx, "edit-environment-variables");
    dialog.read_with(cx, |dialog, cx| {
        assert_eq!(dialog.problems(cx), [None, None])
    });
    click(cx, "edit-environment-add");
    let name = |dialog: &EditEnvironment| dialog.rows[2].name.clone();
    let value = |dialog: &EditEnvironment| dialog.rows[2].value.clone();
    for (typed, held, reason) in [
        ("HOME", "x", refused_name("HOME").unwrap()),
        ("NOT A NAME", "x", refused_name("NOT A NAME").unwrap()),
        ("MODE", "x", "This name is listed twice"),
        ("OTHER", "a\nb", "Values cannot span lines"),
    ] {
        type_into(cx, &dialog, name, typed);
        type_into(cx, &dialog, value, held);
        dialog.read_with(cx, |dialog, cx| {
            assert_eq!(dialog.problems(cx), [None, None, Some(reason)])
        });
        assert!(bounds(cx, "edit-environment-problem-2").is_some());
        click(cx, "edit-environment-save");
        assert!(shown(&f, cx).is_some());
        assert_eq!(stored(&f, cx).2.as_ref(), Some(&setup));
    }
    click(cx, "edit-environment-remove-2");
    type_into(cx, &dialog, |dialog| dialog.rows[1].value.clone(), "prod");
    click(cx, "edit-environment-save");
    assert!(shown(&f, cx).is_none());
    assert_eq!(
        stored(&f, cx).2.unwrap().environment,
        "PATH=/made/up\nMODE=prod"
    );
}

#[gpui::test]
fn an_instruction_file_opens_in_the_panel_and_is_left_as_it_was(cx: &mut TestAppContext) {
    let f = fixture(cx, None);
    let file = f.folder.path().join("widgets").join("CLAUDE.md");
    let state = |file: &Path| -> (Vec<u8>, SystemTime) {
        let modified = fs::metadata(file).unwrap().modified().unwrap();
        (fs::read(file).unwrap(), modified)
    };
    let before = state(&file);
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let dialog = open(&f, cx);
    let at = dialog.read_with(cx, |dialog, _| {
        assert_eq!(dialog.files.last(), Some(&file));
        dialog.files.len() - 1
    });
    // Unsaved edits are asked about first.
    click(cx, "edit-environment-worktree");
    let card = |cx: &mut VisualTestContext| bounds(cx, "edit-environment-variables");
    let below = card(cx);
    // A popup over the cards; Escape shuts it, not the dialog.
    click(cx, FILES);
    assert_eq!(card(cx), below);
    cx.dispatch_action(DismissMenu);
    cx.run_until_parked();
    dialog.read_with(cx, |dialog, _| assert!(dialog.menu.is_none()));
    assert!(shown(&f, cx).is_some() && !cx.has_pending_prompt());
    click(cx, FILES);
    pick(cx, &dialog, at);
    cx.simulate_prompt_answer("Discard");
    cx.run_until_parked();
    assert!(shown(&f, cx).is_none());
    assert!(!stored(&f, cx).1);
    assert_eq!(opened_file(&f, cx), file.display().to_string());
    assert_eq!(state(&file), before);
}

#[gpui::test]
fn a_folder_without_git_has_no_worktree_box(cx: &mut TestAppContext) {
    let f = fixture(cx, None);
    fs::remove_dir(f.folder.path().join("widgets").join(".git")).unwrap();
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    let dialog = open(&f, cx);
    dialog.read_with(cx, |dialog, _| assert_eq!(dialog.worktree, None));
    assert!(bounds(cx, "edit-environment-worktree").is_none());
}

#[gpui::test]
fn the_gear_opens_it_and_the_memory_card_opens_the_index_or_lists_the_notes(
    cx: &mut TestAppContext,
) {
    let f = fixture(cx, None);
    let home = tempfile::tempdir().unwrap();
    let kept: String = (f.project.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let memory = home.path().join("projects").join(kept).join("memory");
    fs::create_dir_all(&memory).unwrap();
    for name in ["MEMORY.md", "build.md"] {
        fs::write(memory.join(name), "A made-up note.\n").unwrap();
    }
    CLAUDE_HOME.set(Some(home.path().to_owned()));
    let cx = &mut VisualTestContext::from_window(f.window.into(), cx);
    f.window
        .update(cx, |shell, w, cx| shell.toggle_session_menu(f.chat, w, cx))
        .unwrap();
    cx.run_until_parked();
    click(cx, &format!("session-menu-edit-environment-{}", f.chat));
    let dialog = shown(&f, cx).expect("the gear opens the dialog");
    dialog.read_with(cx, |dialog, _| {
        assert_eq!(dialog.memory.as_ref().unwrap().notes.len(), 1)
    });
    click(cx, "edit-environment-memory");
    assert!(shown(&f, cx).is_none());
    assert_eq!(
        opened_file(&f, cx),
        memory.join("MEMORY.md").display().to_string()
    );

    // Without an index the notes are listed under the card.
    f.window
        .update(cx, |shell, _, _| {
            let found = shell.agent_memory.get_mut(&f.chat).unwrap();
            found.found.as_mut().unwrap().index = None;
        })
        .unwrap();
    let dialog = open(&f, cx);
    click(cx, MEMORY);
    pick(cx, &dialog, 0);
    assert!(shown(&f, cx).is_none());
    assert_eq!(
        opened_file(&f, cx),
        memory.join("build.md").display().to_string()
    );
}
