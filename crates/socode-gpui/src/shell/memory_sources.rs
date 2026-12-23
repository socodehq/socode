//! What the footer's Memory panel (`crate::memory_panel`) reads from the
//! shell for a sample, and what it asks the shell to do.
//!
//! Gathering is cheap and runs on the UI thread every few seconds: it walks
//! the open projects, chats, terminals, pages, code services and emulators
//! the shell already holds, and reads nothing from the kernel. The panel's
//! sampler does the process work off the UI thread.
use super::*;
use crate::code_shell::processes::{self, ProcessKind};
use crate::memory_panel::MemoryEvent;
use crate::memory_panel::model::{
    CodeInput, CodeKind, EmulatorInput, Inputs, ItemId, PageInput, ProjectInput, SessionInput,
    TerminalInput,
};

impl Shell {
    /// The open project a folder belongs to: itself, or the open project
    /// that contains it (a worktree or a subfolder).
    fn memory_project(&self, folder: &str) -> Option<String> {
        if folder.is_empty() {
            return None;
        }
        let projects = &self.workspace.projects;
        if projects.iter().any(|p| p == folder) {
            return Some(folder.to_owned());
        }
        projects
            .iter()
            .filter(|p| {
                folder
                    .strip_prefix(p.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|p| p.len())
            .cloned()
    }

    fn session_project(&self, id: i64) -> Option<String> {
        let cwd = &self.session_summaries.get(&id)?.cwd;
        self.memory_project(cwd)
    }

    pub(super) fn memory_inputs(&self, cx: &App) -> Inputs {
        let projects = self
            .workspace
            .projects
            .iter()
            .map(|path| ProjectInput {
                path: path.clone(),
                name: self.project_label(path),
                appearance: self.appearance(path),
                // The rail seeds a mascot with the folder's name.
                mark: if self.appearance(path).logo.is_some() {
                    path.clone()
                } else {
                    crate::workspace::project_name(path)
                },
                active: *path == self.workspace.project,
                asleep: self.project_asleep(path),
                sleep_blocker: self.sleep_blocker(path, cx),
            })
            .collect();

        let mut sessions: Vec<SessionInput> = self
            .session_summaries
            .values()
            .map(|summary| {
                let live = self.sessions.get(&summary.id).map(|v| v.read(cx));
                let summary = live.map_or(summary, |v| &v.summary);
                SessionInput {
                    id: summary.id,
                    project: self.memory_project(&summary.cwd),
                    title: summary.title.clone(),
                    provider: summary.provider.clone(),
                    busy: live.is_some_and(|v| v.busy),
                    updated_at_ms: summary.updated_at,
                }
            })
            .collect();
        if let Some(monos) = &self.monos {
            for (id, title, provider, cwd, busy) in monos.read(cx).memory_sessions(cx) {
                if sessions.iter().any(|s| s.id == id) {
                    continue;
                }
                sessions.push(SessionInput {
                    id,
                    project: self.memory_project(&cwd),
                    title,
                    provider,
                    busy,
                    updated_at_ms: 0,
                });
            }
        }

        let mut terminals = Vec::new();
        for (project, list) in &self.terminals {
            for terminal in list {
                let t = terminal.read(cx);
                let Some(pid) = t.shell_pid() else { continue };
                terminals.push(TerminalInput {
                    id: ItemId::DockTerminal(terminal.entity_id().as_u64()),
                    project: self.memory_project(project),
                    title: t.title.clone(),
                    pid,
                    job: t.foreground.clone(),
                });
            }
        }
        for (pane, terminal) in &self.terminal_pane_views {
            let t = terminal.read(cx);
            let Some(pid) = t.shell_pid() else { continue };
            let project = (self.workspace.terminal_panes.get(pane))
                .and_then(|p| self.session_project(p.owner))
                .or_else(|| self.memory_project(&t.cwd));
            terminals.push(TerminalInput {
                id: ItemId::PaneTerminal(*pane),
                project,
                title: t.title.clone(),
                pid,
                job: t.foreground.clone(),
            });
        }

        let pages = self
            .browser_pages
            .iter()
            .map(|(pane, (page, _))| {
                let page = page.read(cx);
                let saved = self.workspace.browser_panes.get(pane);
                let project = saved
                    .and_then(|p| p.project.as_deref().and_then(|p| self.memory_project(p)))
                    .or_else(|| saved.and_then(|p| self.session_project(p.owner)));
                let host = url_host(&page.url);
                PageInput {
                    id: ItemId::Page(*pane),
                    project,
                    title: if page.title.trim().is_empty() {
                        host.clone()
                    } else {
                        page.title.clone()
                    },
                    host,
                    client_id: page.renderer_client_id(),
                }
            })
            .collect();

        let runs = socode_core::code::run::registry().list();
        let code = processes::listed()
            .into_iter()
            .map(|listed| {
                let folder = match listed.kind {
                    ProcessKind::LanguageServer => listed
                        .label
                        .split_once(" in ")
                        .map(|(_, root)| root.to_owned()),
                    _ => runs
                        .iter()
                        .find(|run| run.pid == Some(listed.pid))
                        .map(|run| run.checkout.to_string_lossy().into_owned()),
                };
                CodeInput {
                    pid: listed.pid,
                    identity: listed.identity,
                    label: listed.label,
                    kind: match listed.kind {
                        ProcessKind::LanguageServer => CodeKind::LanguageServer,
                        ProcessKind::Run => CodeKind::Run,
                        ProcessKind::DebugAdapter => CodeKind::Debugger,
                    },
                    project: folder.and_then(|f| self.memory_project(&f)),
                }
            })
            .collect();

        let emulators = self
            .emulator_views
            .iter()
            .filter_map(|(pane, slot)| {
                let view = slot.view.read(cx);
                let (device, name, ios) = view.memory_device()?;
                let project = (self.workspace.emulator_panes.get(pane))
                    .and_then(|p| self.session_project(p.owner))
                    .or_else(|| self.memory_project(&view.worktree().to_string_lossy()));
                Some(EmulatorInput {
                    id: ItemId::Emulator(*pane),
                    project,
                    name,
                    device,
                    ios,
                })
            })
            .collect();

        Inputs {
            own_pid: std::process::id(),
            projects,
            sessions,
            terminals,
            pages,
            code,
            emulators,
        }
    }

    /// Carries out what the Memory panel asked for.
    pub(super) fn on_memory_event(
        &mut self,
        event: MemoryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            MemoryEvent::StopAnswer(id) => {
                if let Some(session) = self.sessions.get(&id) {
                    session.update(cx, |session, cx| session.stop_if_busy(cx));
                } else if let Some(m) = self.monos.clone() {
                    m.update(cx, |m, cx| m.stop_session(id, cx));
                }
            }
            MemoryEvent::EndTerminal(ItemId::DockTerminal(entity)) => {
                let found = self.terminals.iter().find_map(|(project, list)| {
                    let ix = list.iter().position(|t| t.entity_id().as_u64() == entity)?;
                    Some((project.clone(), ix))
                });
                if let Some((project, ix)) = found {
                    self.remove_terminal(&project, ix, window, cx);
                }
            }
            MemoryEvent::EndTerminal(ItemId::PaneTerminal(pane)) => {
                self.close_pane(pane, window, cx);
            }
            MemoryEvent::EndTerminal(_) => {}
            MemoryEvent::SleepPage(pane) => {
                if let Some((page, _)) = self.browser_pages.get(&pane) {
                    page.update(cx, |page, cx| {
                        page.discard(cx);
                    });
                }
            }
            MemoryEvent::ShutDown(pane) => {
                if let Some(slot) = self.emulator_views.get(&pane) {
                    slot.view
                        .update(cx, |view, cx| view.shut_down_from_memory(cx));
                }
            }
            MemoryEvent::Sleep(paths) => self.request_sleep_projects(paths, window, cx),
            MemoryEvent::SleepOthers => self.sleep_other_projects(window, cx),
            MemoryEvent::Wake(path) => {
                self.wake_project(&path, cx);
                cx.notify();
            }
            MemoryEvent::Reveal(id) => self.reveal_memory_item(id, window, cx),
            MemoryEvent::OpenPerformance => {
                self.open_settings(crate::settings::Section::Performance, window, cx)
            }
            MemoryEvent::RemoveWorktree { repo, path } => self.open_delete_worktree_dialog(
                repo.to_string_lossy().into_owned(),
                path.to_string_lossy().into_owned(),
                window,
                cx,
            ),
        }
        cx.notify();
    }

    fn reveal_memory_item(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            ItemId::Session(id)
            | ItemId::PaneTerminal(id)
            | ItemId::Page(id)
            | ItemId::Emulator(id) => self.activate_session(id, window, cx),
            ItemId::DockTerminal(entity) => {
                let found = self.terminals.iter().find_map(|(project, list)| {
                    let ix = list.iter().position(|t| t.entity_id().as_u64() == entity)?;
                    Some((project.clone(), ix))
                });
                if let Some((project, ix)) = found {
                    self.focus_dock_terminal(&project, ix, window, cx);
                }
            }
            ItemId::Code(_) | ItemId::Leftover(_) | ItemId::App(_) => {}
        }
    }
}

/// "https://localhost:5173/docs" → "localhost:5173".
fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::super::tests::window;
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    #[test]
    fn a_page_is_named_by_its_host() {
        assert_eq!(
            url_host("https://localhost:5173/docs?x=1"),
            "localhost:5173"
        );
        assert_eq!(url_host("about:blank"), "about:blank");
        assert_eq!(url_host("file:///Users/me/a.html"), "");
    }

    #[gpui::test]
    fn the_footer_holds_the_memory_item_and_the_panel_reads_the_shell(cx: &mut TestAppContext) {
        let (window, another, monocode) = window(cx);
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("footer-memory").is_some());
        window
            .update(&mut visual, |shell, _, cx| {
                let inputs = shell.memory_inputs(cx);
                assert_eq!(inputs.own_pid, std::process::id());
                let active: Vec<_> = inputs.projects.iter().filter(|p| p.active).collect();
                assert_eq!(active.len(), 1);
                assert_eq!(active[0].path, "/work/monocode");
                let project_of = |id| {
                    inputs
                        .sessions
                        .iter()
                        .find(|s| s.id == id)
                        .and_then(|s| s.project.clone())
                };
                assert_eq!(project_of(monocode).as_deref(), Some("/work/monocode"));
                assert_eq!(
                    project_of(another).as_deref(),
                    Some("/work/another-project")
                );
                // A worktree folder belongs to the project that holds it.
                assert_eq!(
                    shell
                        .memory_project("/work/monocode/.worktrees/feat")
                        .as_deref(),
                    Some("/work/monocode")
                );
                assert_eq!(shell.memory_project("/work/monocode-other"), None);
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_panel_opens_from_the_footer_and_its_requests_reach_the_shell(cx: &mut TestAppContext) {
        let (window, _, _) = window(cx);
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let bounds = visual
            .debug_bounds("footer-memory")
            .expect("the item is drawn");
        visual.simulate_click(bounds.center(), gpui::Modifiers::none());
        visual.run_until_parked();
        window
            .update(&mut visual, |shell, _, cx| {
                assert!(shell.memory.read(cx).is_open());
            })
            .unwrap();
        window
            .update(&mut visual, |shell, window, cx| {
                shell.on_memory_event(MemoryEvent::OpenPerformance, window, cx);
                assert!(shell.settings.is_some(), "Performance settings open");
            })
            .unwrap();
    }
}
