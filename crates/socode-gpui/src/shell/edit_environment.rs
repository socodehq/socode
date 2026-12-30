//! "Edit environment": a project's name and mark, its folder, what agents
//! keep for it and the variables it starts programs with. All of it is a
//! draft: nothing is applied before Save.
use super::session_agent_rows::{agent_home, notes_text};
use super::session_menu::home_relative;
use super::*;
use crate::{
    input::{self, Input},
    modal,
    popover::{AnchorSlot, menu_popover},
    project_settings::{AppearanceControls, Event as AppearanceEvent},
    terminal_setup::{boxed, hint, label},
};
use gpui::{EventEmitter, KeyDownEvent, PromptLevel, Render};
use socode_core::{
    claude_memory::Memory,
    instruction_files,
    project_appearance::ProjectAppearance,
    terminal_setup::{
        TerminalSetup, Variable, refused_name, variables, with_variables, writable_value,
    },
};
use std::path::{Path, PathBuf};

/// What Save applies: only what was changed. Not `Debug`: the setup holds
/// values that may be secrets.
pub(crate) struct Changes {
    appearance: Option<ProjectAppearance>,
    worktree: Option<bool>,
    setup: Option<TerminalSetup>,
}

/// Where the dialog was being left for.
#[derive(Clone)]
pub(crate) enum Next {
    Close,
    File(String),
}

pub(crate) enum Event {
    Save(Box<Changes>),
    Leave(Next),
}

const FILES: &str = "edit-environment-instructions";
const MEMORY: &str = "edit-environment-memory";

struct Row {
    id: usize,
    name: Entity<Input>,
    value: Entity<Input>,
    /// The line of the saved text it came from.
    line: Option<usize>,
    /// Its name and value as saved.
    saved: Option<(String, String)>,
    shown: bool,
    _events: [Subscription; 2],
}

impl Row {
    fn new(id: usize, variable: Option<Variable>, cx: &mut Context<EditEnvironment>) -> Self {
        let line = variable.as_ref().and_then(|variable| variable.line);
        let saved = variable.map(|variable| (variable.name, variable.value));
        let (name, value) = saved.clone().unwrap_or_default();
        let mut field = |title: &'static str, placeholder: &'static str, text: String, secret| {
            let field = cx.new(|cx| {
                let mut field = Input::field(title, placeholder, content(0.35), cx);
                field.set_text(text, cx);
                field.set_secret(secret);
                field
            });
            let events = cx.subscribe(&field, |_, _, _: &input::Changed, cx| cx.notify());
            (field, events)
        };
        let (name, name_events) = field("Variable name", "NAME", name, false);
        let (value, value_events) = field("Variable value", "Value", value, true);
        Self {
            id,
            name,
            value,
            line,
            saved,
            shown: false,
            _events: [name_events, value_events],
        }
    }

    fn typed(&self, cx: &App) -> (String, String) {
        (
            self.name.read(cx).content.to_string(),
            self.value.read(cx).content.to_string(),
        )
    }

    /// Added and never typed in: not a variable.
    fn blank(&self, cx: &App) -> bool {
        self.line.is_none()
            && self.name.read(cx).content.is_empty()
            && self.value.read(cx).content.is_empty()
    }
}

/// Files to open, dropped under the card `under`.
struct OpenMenu {
    under: &'static str,
    menu: Entity<Menu>,
    anchor: AnchorSlot,
    _events: Subscription,
}

pub(crate) struct EditEnvironment {
    project: String,
    controls: Entity<AppearanceControls>,
    appearance: ProjectAppearance,
    saved_appearance: ProjectAppearance,
    /// `None` for a folder without Git, which has no worktrees.
    worktree: Option<bool>,
    saved_worktree: Option<bool>,
    setup: TerminalSetup,
    agents: bool,
    rows: Vec<Row>,
    next_row: usize,
    files: Vec<PathBuf>,
    /// The agent's memory, where the activity panel shows it.
    memory: Option<Memory>,
    menu: Option<OpenMenu>,
    variables_open: bool,
    /// A question about unsaved edits is up.
    asking: bool,
    focus: FocusHandle,
    bounds: AnchorSlot,
    _events: Subscription,
}

impl EventEmitter<Event> for EditEnvironment {}

impl Focusable for EditEnvironment {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.controls.read(cx).focus(cx)
    }
}

impl EditEnvironment {
    fn new(
        project: String,
        mut appearance: ProjectAppearance,
        worktree: Option<bool>,
        setup: Option<TerminalSetup>,
        memory: Option<Memory>,
        [claude, codex]: [Option<PathBuf>; 2],
        cx: &mut Context<Self>,
    ) -> Self {
        appearance.normalize();
        // Handing variables to agents is asked for, not assumed.
        let setup = setup.unwrap_or_else(|| TerminalSetup {
            agents: false,
            ..Default::default()
        });
        let controls = cx.new(|cx| {
            AppearanceControls::new(project.clone(), appearance.clone(), cx)
                .seeded(project_name(&project))
        });
        let events = cx.subscribe(&controls, |this, _, event: &AppearanceEvent, cx| {
            match event {
                AppearanceEvent::Changed(appearance) => {
                    this.appearance = appearance.clone();
                    cx.notify();
                }
                // Enter in the name field.
                AppearanceEvent::Close => this.save(Next::Close, cx),
            }
        });
        let rows: Vec<Row> = (variables(&setup.environment).into_iter().enumerate())
            .map(|(id, variable)| Row::new(id, Some(variable), cx))
            .collect();
        let folder = PathBuf::from(&project);
        let look = cx.background_executor().spawn(async move {
            instruction_files::list(&folder, claude.as_deref(), codex.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let files = look.await;
            let _ = this.update(cx, |this, cx| {
                this.files = files;
                cx.notify();
            });
        })
        .detach();
        Self {
            project,
            controls,
            saved_appearance: appearance.clone(),
            appearance,
            worktree,
            saved_worktree: worktree,
            agents: setup.agents,
            setup,
            next_row: rows.len(),
            rows,
            files: Vec::new(),
            memory,
            menu: None,
            variables_open: false,
            asking: false,
            focus: cx.focus_handle(),
            bounds: AnchorSlot::default(),
            _events: events,
        }
    }

    pub(super) fn measured_height(&self) -> Option<f32> {
        self.bounds.get().map(|bounds| bounds.size.height.as_f32())
    }

    fn variables(&self, cx: &App) -> Vec<Variable> {
        (self.rows.iter())
            .filter(|row| !row.blank(cx))
            .map(|row| {
                let (name, value) = row.typed(cx);
                Variable {
                    name,
                    value,
                    line: row.line,
                }
            })
            .collect()
    }

    /// Why each row cannot be saved, if it cannot. A row left as saved is not
    /// judged again.
    fn problems(&self, cx: &App) -> Vec<Option<&'static str>> {
        let typed: Vec<_> = self.rows.iter().map(|row| row.typed(cx)).collect();
        (self.rows.iter().zip(&typed).enumerate())
            .map(|(at, (row, pair))| {
                if row.blank(cx) || row.saved.as_ref() == Some(pair) {
                    return None;
                }
                let (name, value) = pair;
                let twice = || {
                    (typed.iter().enumerate())
                        .any(|(other, (taken, _))| other != at && taken == name)
                };
                refused_name(name)
                    .or_else(|| twice().then_some("This name is listed twice"))
                    .or_else(|| (!writable_value(value)).then_some("Values cannot span lines"))
            })
            .collect()
    }

    fn changes(&self, cx: &App) -> Changes {
        let mut appearance = self.appearance.clone();
        // The field shows the folder's name when none is set: that is no name.
        if self.saved_appearance.name.is_empty()
            && appearance.name == self.saved_appearance.label(&self.project)
        {
            appearance.name.clear();
        }
        let setup = TerminalSetup {
            environment: with_variables(&self.setup.environment, &self.variables(cx)),
            agents: self.agents,
            ..self.setup.clone()
        };
        Changes {
            appearance: (appearance != self.saved_appearance).then_some(appearance),
            worktree: self
                .worktree
                .filter(|_| self.worktree != self.saved_worktree),
            setup: (setup != self.setup).then_some(setup),
        }
    }

    fn save(&mut self, next: Next, cx: &mut Context<Self>) {
        if self.problems(cx).iter().any(Option::is_some) {
            cx.notify();
            return;
        }
        cx.emit(Event::Save(Box::new(self.changes(cx))));
        cx.emit(Event::Leave(next));
    }

    /// Leaves for `next` without saving, asking first when there are edits.
    pub(super) fn leave(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking {
            return;
        }
        let changes = self.changes(cx);
        if changes.appearance.is_none() && changes.worktree.is_none() && changes.setup.is_none() {
            cx.emit(Event::Leave(next));
            return;
        }
        self.asking = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            "Save changes to this environment?",
            Some("Your edits will be lost if you discard them."),
            &["Save", "Discard", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = false;
                match answer {
                    Ok(0) => this.save(next, cx),
                    Ok(1) => cx.emit(Event::Leave(next)),
                    _ => {}
                }
            });
        })
        .detach();
    }

    /// Escape or a press outside: an open menu goes first.
    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        } else {
            self.leave(Next::Close, window, cx);
        }
    }

    pub(super) fn popup_region(&self, cx: &App) -> AnchorSlot {
        (self.menu.as_ref())
            .map(|open| open.menu.read(cx).surface_region())
            .unwrap_or_default()
    }

    fn toggle_files(
        &mut self,
        under: &'static str,
        files: &[PathBuf],
        anchor: AnchorSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if self.menu.take().is_some_and(|open| open.under == under) {
            return;
        }
        let items = (files.iter())
            .map(|path| {
                let path = path.display().to_string();
                MenuAction::new(path.clone(), home_relative(&path)).into()
            })
            .collect();
        let menu = cx.new(|cx| {
            Menu::new("Files", items, window, cx)
                .width(388.)
                .style(MenuStyle::Explorer)
        });
        let events = cx.subscribe_in(&menu, window, |this, _, event: &MenuEvent, window, cx| {
            this.menu = None;
            if let MenuEvent::Picked(path, _) = event {
                this.leave(Next::File(path.to_string()), window, cx);
            }
            cx.notify();
        });
        self.menu = Some(OpenMenu {
            under,
            menu,
            anchor,
            _events: events,
        });
    }

    fn folder_card(&self, cx: &mut Context<Self>) -> gpui::Div {
        let worktree = self.worktree.map(|on| {
            checkbox("edit-environment-worktree", "Worktree", on)
                .tooltip(tip_with(
                    "New chats in this project start in a new worktree",
                    "Chats that already exist stay where they are",
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.worktree = Some(!on);
                    cx.notify();
                }))
        });
        let anchor = AnchorSlot::default();
        card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(icon("folder", 16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.))
                                    .child(project_name(&self.project)),
                            )
                            .child(hint(home_relative(&self.project)).truncate()),
                    )
                    .children(worktree),
            )
            .when(!self.files.is_empty(), |d| {
                d.child(
                    div()
                        .id(FILES)
                        .debug_selector(|| FILES.into())
                        .role(Role::Button)
                        .aria_label("Instruction files")
                        .relative()
                        .child(anchor.probe())
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(content(0.05)))
                        .child(hint(count(self.files.len(), "instruction file")))
                        .child(icon("chevron-down", 12.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let files = this.files.clone();
                            this.toggle_files(FILES, &files, anchor.clone(), window, cx)
                        })),
                )
            })
    }

    fn row(
        &self,
        at: usize,
        row: &Row,
        problem: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (id, shown) = (row.id, row.shown);
        let reveal = if shown { "Hide value" } else { "Show value" };
        div()
            .id(("edit-environment-row", id))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        boxed(&row.name, false)
                            .debug_selector(move || format!("edit-environment-name-{at}"))
                            .w(px(130.))
                            .flex_shrink_0(),
                    )
                    .child(
                        boxed(&row.value, false)
                            .debug_selector(move || format!("edit-environment-value-{at}"))
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        icon_button("edit-environment-reveal", reveal, "eye")
                            .debug_selector(move || format!("edit-environment-reveal-{at}"))
                            .when(shown, |d| d.bg(content(0.1)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(row) = this.rows.iter_mut().find(|row| row.id == id) {
                                    row.shown = !shown;
                                    row.value.update(cx, |input, cx| {
                                        input.set_secret(shown);
                                        cx.notify();
                                    });
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        icon_button("edit-environment-remove", "Remove variable", "trash")
                            .debug_selector(move || format!("edit-environment-remove-{at}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.rows.retain(|row| row.id != id);
                                window.focus(&this.focus, cx);
                                cx.notify();
                            })),
                    ),
            )
            .when_some(problem, |d, reason| {
                d.child(
                    div()
                        .debug_selector(move || format!("edit-environment-problem-{at}"))
                        .text_size(px(11.))
                        .line_height(px(16.5))
                        .text_color(error_text())
                        .child(reason),
                )
            })
    }

    fn variables_card(
        &self,
        problems: &[Option<&'static str>],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        // A row that cannot be saved stays in sight.
        let open = self.variables_open || problems.iter().any(Option::is_some);
        let line = match self.variables(cx).len() {
            0 => "None for this project".to_owned(),
            n => count(n, "variable"),
        };
        let chevron = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let rows: Vec<_> = (self.rows.iter().zip(problems).enumerate())
            .map(|(at, (row, problem))| self.row(at, row, *problem, cx))
            .collect();
        card()
            .child(
                heading(
                    "edit-environment-variables",
                    "Environment variables",
                    line,
                    chevron,
                )
                .aria_expanded(open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.variables_open = !this.variables_open;
                    cx.notify();
                })),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .px_3()
                        .pb_3()
                        .children(rows)
                        .child(
                            div().flex().child(
                                modal::ghost_button("edit-environment-add", "Add variable")
                                    .debug_selector(|| "edit-environment-add".into())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let row = Row::new(this.next_row, None, cx);
                                        this.next_row += 1;
                                        window.focus(&row.name.focus_handle(cx), cx);
                                        this.rows.push(row);
                                        cx.notify();
                                    })),
                            ),
                        )
                        .child(
                            checkbox(
                                "edit-environment-agents",
                                "Also pass to agents",
                                self.agents,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.agents = !this.agents;
                                cx.notify();
                            })),
                        )
                        .child(hint(
                            "This project's terminals, runs and code tools get these, and so do \
                             plugins you allowed. Agents get them only when checked, a running \
                             chat with its next message. What is already open keeps what it \
                             started with.",
                        ))
                        .child(hint(
                            "Kept on this Mac as plain text, never in the repository.",
                        )),
                )
            })
    }
}

fn count(n: usize, noun: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{plural}")
}

fn card() -> gpui::Div {
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(content(0.1))
}

/// A card's title over its dimmed line, with the chevron saying it opens.
fn heading(
    id: &'static str,
    title: &'static str,
    line: String,
    chevron: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(title)
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_lg()
        .cursor_pointer()
        .hover(|s| s.bg(content(0.05)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.)).child(title))
                .child(hint(line)),
        )
        .child(icon(chevron, 14.))
}

fn checkbox(id: &'static str, text: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::CheckBox)
        .aria_label(text)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(content(if on { 0.85 } else { 0.55 }))
        .child(
            div()
                .size(px(14.))
                .flex_shrink_0()
                .rounded(px(4.))
                .border_1()
                .border_color(content(if on { 0.9 } else { 0.35 }))
                .flex()
                .items_center()
                .justify_center()
                .when(on, |d| {
                    d.bg(content(0.9))
                        .child(icon("check", 10.).text_color(background_base()))
                }),
        )
        .child(text)
}

impl Render for EditEnvironment {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problems = self.problems(cx);
        let invalid = problems.iter().any(Option::is_some);
        let folder = self.folder_card(cx);
        let memory = self.memory.as_ref().map(|memory| {
            let anchor = AnchorSlot::default();
            let index = memory.index.as_ref().map(|path| path.display().to_string());
            let chevron = if index.is_some() {
                "chevron-right"
            } else {
                "chevron-down"
            };
            let notes = notes_text(memory.notes.len());
            card().child(
                heading(MEMORY, "Agent memory", notes, chevron)
                    .relative()
                    .child(anchor.probe())
                    .on_click(cx.listener(move |this, _, window, cx| match &index {
                        Some(path) => this.leave(Next::File(path.clone()), window, cx),
                        None => {
                            let notes = (this.memory.as_ref())
                                .map(|memory| memory.notes.clone())
                                .unwrap_or_default();
                            this.toggle_files(MEMORY, &notes, anchor.clone(), window, cx)
                        }
                    })),
            )
        });
        let menu = (self.menu.as_ref()).map(|open| {
            menu_popover(&open.menu, Anchor::Slot(open.anchor.clone()), cx).priority(70)
        });
        let variables = self.variables_card(&problems, cx);
        div()
            .id("edit-environment-dialog")
            .debug_selector(|| "edit-environment-dialog".into())
            .role(Role::Dialog)
            .aria_label("Edit environment")
            .track_focus(&self.focus)
            .relative()
            .min_h_0()
            .max_h(px(window.viewport_size().height.as_f32() - 34.))
            .flex()
            .flex_col()
            .text_color(content(1.))
            .child(self.bounds.layout_probe())
            .children(menu)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .pt_3()
                    .child(modal::title("Edit environment").flex_1().min_w_0())
                    .child(
                        icon_button("close-edit-environment", "Close", "close")
                            .debug_selector(|| "edit-environment-close".into())
                            .size(px(28.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.leave(Next::Close, window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("edit-environment-body")
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .child(label("Name"))
                    .child(self.controls.clone())
                    .child(folder)
                    .children(memory)
                    .child(variables),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .pb_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        modal::ghost_button("cancel-edit-environment", "Cancel")
                            .debug_selector(|| "edit-environment-cancel".into())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.leave(Next::Close, window, cx)
                            })),
                    )
                    .child(
                        modal::disabled(
                            modal::primary_button("save-edit-environment", "Save"),
                            invalid,
                        )
                        .debug_selector(|| "edit-environment-save".into())
                        .on_click(cx.listener(|this, _, _, cx| this.save(Next::Close, cx))),
                    ),
            )
    }
}

impl Shell {
    /// The dialog for the project of the chat `host`.
    pub(super) fn open_edit_environment(
        &mut self,
        host: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.session_summaries.contains_key(&host) {
            return;
        }
        self.close_menu(cx);
        self.close_preview(cx);
        let project = self.session_metadata(host, cx).summary.cwd.clone();
        let appearance = self.appearance(&project);
        let repository =
            (Path::new(&project).ancestors()).any(|folder| folder.join(".git").exists());
        let worktree = repository.then(|| self.workspace.starts_in_worktree(&project));
        let setup = self.project_terminal_setup(&project).cloned();
        let memory = self.agent_memory_found(host).cloned();
        let homes = self.instruction_homes(host, cx);
        let view = cx.new(|cx| {
            EditEnvironment::new(
                project.clone(),
                appearance,
                worktree,
                setup,
                memory,
                homes,
                cx,
            )
        });
        let events =
            cx.subscribe_in(
                &view,
                window,
                move |this, _, event: &Event, window, cx| match event {
                    Event::Save(changes) => this.apply_environment(&project, changes, cx),
                    Event::Leave(next) => {
                        this.close_project_dialog(window, cx);
                        if let Next::File(path) = next
                            && this.session_summaries.contains_key(&host)
                        {
                            this.open_menu_file(host, path.clone(), window, cx);
                        }
                    }
                },
            );
        window.focus(&view.focus_handle(cx), cx);
        self.show_edit_environment_dialog(view, events, cx);
    }

    /// The Claude and Codex config folders the chat's instructions come from:
    /// its account's for its own provider, the default one's for the other.
    fn instruction_homes(&self, host: i64, cx: &App) -> [Option<PathBuf>; 2] {
        let provider = Kind::from_id(&self.session_metadata(host, cx).summary.provider);
        let chat = self.sessions.get(&host).map(|view| view.read(cx));
        [Kind::Claude, Kind::Codex].map(|kind| {
            let account = chat
                .filter(|_| kind == provider)
                .map(|chat| chat.settings.account.clone());
            agent_home(kind, &account.unwrap_or_default(), cx)
        })
    }

    fn apply_environment(&mut self, project: &str, changes: &Changes, cx: &mut Context<Self>) {
        if let Some(appearance) = &changes.appearance {
            self.save_project_appearance(project.to_owned(), appearance.clone(), cx);
        }
        if let Some(on) = changes.worktree {
            self.workspace.set_starts_in_worktree(project, on);
            self.persist(cx);
            cx.notify();
        }
        if let Some(setup) = &changes.setup {
            self.set_project_terminal_setup(project, Some(setup.clone()), cx);
        }
    }
}

#[cfg(test)]
#[path = "edit_environment_tests.rs"]
mod tests;
