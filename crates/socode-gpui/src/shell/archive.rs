//! The shell's side of the conversations window: a project's "All
//! conversations…" opens it on the active conversations, a
//! project's "Show archived…", the rail's "Archived projects…" and the
//! command palette's "Show Archive" on the archive, and its rows open,
//! archive, unarchive and delete through the same paths as the sidebar's.
//! Archived worktrees are listed there too. Its Claude Code shelf lists the
//! sessions the project's Claude Code keeps and resumes one
//! (`resume_session.rs`).
use super::*;
use crate::archive_view::{
    self, Archive, ArchiveView, ArchivedProject, ArchivedSession, Scope, Shelf,
};
use std::sync::atomic::AtomicBool;

pub(super) struct ArchiveOpen {
    view: Entity<ArchiveView>,
    /// The project the window was opened for.
    project: Option<String>,
    restore: Option<FocusHandle>,
    /// The Claude Code sessions being read for the shelf: given up when the
    /// window closes or opens for another project.
    claude: Option<gpui::Task<()>>,
    _events: Subscription,
}

/// Tells the reading of Claude Code's sessions to stop, once nothing waits
/// for it.
struct StopListing(Arc<AtomicBool>);
impl Drop for StopListing {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Shell {
    /// Every conversation, newest first, then the archived projects. The
    /// active ones are those the sidebar would list, whatever its filters.
    fn archive_snapshot(&self, cx: &App) -> Archive {
        let mut labels: HashMap<String, String> = HashMap::new();
        let mut sessions: Vec<ArchivedSession> = (self.order.iter())
            .map(|&id| self.session_metadata(id, cx).summary)
            .filter(|summary| {
                let id = summary.id;
                summary.archived
                    || (summary.has_messages
                        && !self.sidebar_hidden_sessions.contains(&id)
                        && !(self.monos.as_ref()).is_some_and(|m| m.read(cx).hidden_session(id))
                        && !self.orchestration_worker(id))
            })
            .map(|summary| ArchivedSession {
                id: summary.id,
                archived: summary.archived,
                title: summary.title.clone(),
                provider: summary.provider.clone(),
                project_label: labels
                    .entry(summary.cwd.clone())
                    .or_insert_with(|| self.project_label(&summary.cwd))
                    .clone(),
                project: summary.cwd.clone(),
                updated_at: summary.updated_at,
            })
            .collect();
        sessions.sort_by_key(|session| std::cmp::Reverse((session.updated_at, session.id)));
        let projects = (self.workspace.archived_projects.iter())
            .map(|path| ArchivedProject {
                path: path.clone(),
                label: self.project_label(path),
                sessions: self.project_sessions(path).len(),
            })
            .collect();
        // One deleted outside the app is no longer there to bring back.
        let worktrees = (self.workspace.archived_worktrees.iter())
            .filter(|w| std::path::Path::new(&w.path).is_dir())
            .map(|w| archive_view::ArchivedWorktree {
                path: w.path.clone(),
                name: w.name.clone(),
                project_label: self.project_label(&w.project),
            })
            .collect();
        Archive {
            sessions,
            projects,
            worktrees,
        }
    }

    /// Opens the archive on `project`'s conversations, or on `scope`.
    /// Without either it lists the selected project's.
    pub(super) fn open_archive(
        &mut self,
        project: Option<String>,
        scope: Option<Scope>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_conversations(project, scope, Shelf::Archived, window, cx);
    }

    /// Opens the window on `shelf`: `project`'s conversations, or `scope`.
    pub(super) fn open_conversations(
        &mut self,
        project: Option<String>,
        scope: Option<Scope>,
        shelf: Shelf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let restore = match self.archive.take() {
            Some(open) => open.restore,
            None => window.focused(cx),
        };
        self.close_menu(cx);
        self.close_preview(cx);
        let project = project
            .or_else(|| Some(self.workspace.project.clone()))
            .filter(|path| !path.is_empty())
            .map(|path| {
                let label = self.project_label(&path);
                (path, label)
            });
        let archive = self.archive_snapshot(cx);
        let path = project.as_ref().map(|(path, _)| path.clone());
        let view = cx.new(|cx| ArchiveView::new(project, scope, shelf, archive, cx));
        let events = cx.subscribe_in(
            &view,
            window,
            |this, _, event: &archive_view::Event, window, cx| match event {
                archive_view::Event::Open(id) => {
                    let id = *id;
                    this.close_archive(window, cx);
                    // Opening takes it out of the archive, as from search.
                    this.open_search_session(id, None, window, cx);
                }
                archive_view::Event::Archive(id) | archive_view::Event::Unarchive(id) => {
                    let archived = matches!(event, archive_view::Event::Unarchive(_));
                    if this.session_summaries.contains_key(id)
                        && this.session_metadata(*id, cx).summary.archived == archived
                    {
                        this.toggle_archive(*id, cx);
                    }
                }
                archive_view::Event::Delete(id) => this.delete_session(*id, window, cx),
                archive_view::Event::UnarchiveProject(path) => this.unarchive_project(path, cx),
                archive_view::Event::DeleteProject(path) => this.delete_project(path, window, cx),
                archive_view::Event::UnarchiveWorktree(path) => this.unarchive_worktree(path, cx),
                archive_view::Event::DeleteWorktree(path) => {
                    let archived = &this.workspace.archived_worktrees;
                    if let Some(project) = (archived.iter())
                        .find(|w| w.path == *path)
                        .map(|w| w.project.clone())
                    {
                        this.close_archive(window, cx);
                        this.open_delete_worktree_dialog(project, path.clone(), window, cx);
                    }
                }
                archive_view::Event::ListClaudeCode => this.list_claude_sessions(cx),
                archive_view::Event::Resume(id) => {
                    let project = this.archive.as_ref().and_then(|open| open.project.clone());
                    this.close_archive(window, cx);
                    if let Some(project) = project {
                        this.resume_listed(id.clone(), project, window, cx);
                    }
                }
                archive_view::Event::Dismiss => {
                    this.close_archive(window, cx);
                }
            },
        );
        window.focus(&view.focus_handle(cx), cx);
        self.archive = Some(ArchiveOpen {
            view,
            project: path,
            restore,
            claude: None,
            _events: events,
        });
        if shelf == Shelf::ClaudeCode {
            self.list_claude_sessions(cx);
        }
        cx.notify();
    }

    /// Reads, for the open window's Claude Code shelf, the sessions the
    /// Claude Code of its project's account keeps for the project's
    /// checkouts and that no session of the app continues: the 200 last
    /// written, off the UI thread, once for a window and until it closes.
    fn list_claude_sessions(&mut self, cx: &mut Context<Self>) {
        let Some((view, project)) = (self.archive.as_ref())
            .filter(|open| open.claude.is_none())
            .and_then(|open| Some((open.view.downgrade(), open.project.clone()?)))
        else {
            return;
        };
        // Those a session continues, and those whose chat is on its way.
        let known: HashSet<String> = (self.session_summaries.keys())
            .filter_map(|id| self.session_metadata(*id, cx).summary.provider_id.clone())
            .chain(self.resuming.iter().cloned())
            .collect();
        let account = crate::accounts::get(cx)
            .map(|center| center.read(cx).selected(Kind::Claude, &project))
            .unwrap_or_default();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = StopListing(stop.clone());
        let listed = cx.background_executor().spawn(async move {
            let Ok(home) = account.home(Kind::Claude) else {
                return Vec::new();
            };
            let checkouts = resume_session::checkouts(&project);
            let folders: Vec<&str> = (checkouts.iter())
                .map(|checkout| checkout.as_ref().map_or(&*project, |focus| &focus.path))
                .collect();
            socode_core::store::list_claude_sessions(&home, &folders, &known, 200, &stop)
        });
        let task = cx.spawn(async move |_, cx| {
            let _stopped = stopped;
            let sessions = listed.await;
            let _ = view.update(cx, |view, cx| view.set_claude_sessions(sessions, cx));
        });
        if let Some(open) = &mut self.archive {
            open.claude = Some(task);
        }
    }

    pub(super) fn close_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.archive.take() else {
            return false;
        };
        match open.restore {
            Some(restore) => window.focus(&restore, cx),
            None => self.focus_active(window, cx),
        }
        cx.notify();
        true
    }

    /// Keeps the open window's rows in step with the sessions and projects.
    pub(super) fn sync_archive(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &self.archive {
            let view = open.view.clone();
            let archive = self.archive_snapshot(cx);
            view.update(cx, |view, cx| view.set_archive(archive, cx));
        }
    }

    pub(super) fn archive_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.archive.as_ref()?;
        let viewport = window.viewport_size();
        let width = 760f32.min(viewport.width.as_f32() - 32.);
        let anchor = Anchor::Point(gpui::point(
            px((viewport.width.as_f32() - width) / 2.),
            px((viewport.height.as_f32() * 0.12).max(32.)),
        ));
        let weak = cx.weak_entity();
        Some(
            div()
                .absolute()
                .size_full()
                .child(crate::modal::scrim("archive-scrim"))
                .child(
                    popover("archive-modal", anchor)
                        .modal_surface(self.workspace.boxy_layout())
                        .width(width)
                        .gap(0.)
                        .priority(80)
                        .on_dismiss(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_archive(window, cx));
                        })
                        .child(open.view.clone()),
                )
                .into_any_element(),
        )
    }

    /// The archive window's view, while open (tests).
    #[cfg(test)]
    pub(super) fn archive_view(&self) -> Option<Entity<ArchiveView>> {
        self.archive.as_ref().map(|open| open.view.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_archive_lists_a_project_and_unarchives_in_place(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, a, b) = crate::shell::tests::window(cx);
        let other = "/work/another-project";
        window
            .update(cx, |shell, _, cx| {
                shell.toggle_archive(a, cx);
                shell.toggle_archive(b, cx);
            })
            .unwrap();
        cx.run_until_parked();
        // A project's menu opens it on that project, whichever is selected.
        let view = window
            .update(cx, |shell, w, cx| {
                assert_eq!(shell.workspace.project, "/work/monocode");
                shell.open_archive(Some(other.into()), None, w, cx);
                let view = shell.archive_view().unwrap();
                view.update(cx, |view, cx| {
                    assert_eq!(view.titles().len(), 1);
                    view.set_scope(Scope::All, cx);
                    assert_eq!(view.titles().len(), 2);
                    view.set_scope(Scope::Project, cx);
                    view.toggle_archive(0, cx);
                });
                view
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(!shell.session_metadata(a, cx).summary.archived);
                assert!(shell.session_metadata(b, cx).summary.archived);
                assert!(shell.archive.is_some(), "unarchiving keeps the window open");
                shell.sync_archive(cx);
                view.update(cx, |view, cx| {
                    assert!(view.titles().is_empty());
                    view.set_scope(Scope::All, cx);
                    assert_eq!(view.titles().len(), 1);
                    view.open(0, cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.archive.is_none(), "opening closes the window");
                assert_eq!(shell.workspace.active, Some(b));
                assert!(!shell.session_metadata(b, cx).summary.archived);
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_window_lists_active_conversations_and_archives_in_place(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, a, b) = crate::shell::tests::window(cx);
        let view = window
            .update(cx, |shell, w, cx| {
                for id in [a, b] {
                    shell.session_summaries.get_mut(&id).unwrap().has_messages = true;
                    if let Some(view) = shell.sessions.get(&id) {
                        view.update(cx, |session, _| session.summary.has_messages = true);
                    }
                }
                shell.open_conversations(None, Some(Scope::All), Shelf::Active, w, cx);
                let view = shell.archive_view().unwrap();
                view.update(cx, |view, cx| {
                    assert_eq!(view.titles().len(), 2);
                    view.toggle_archive(0, cx);
                });
                view
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let archived = [a, b]
                    .iter()
                    .filter(|id| shell.session_metadata(**id, cx).summary.archived)
                    .count();
                assert_eq!(archived, 1);
                assert!(shell.archive.is_some(), "archiving keeps the window open");
                shell.sync_archive(cx);
                view.update(cx, |view, cx| {
                    assert_eq!(view.titles().len(), 1);
                    view.set_shelf(Shelf::Archived, cx);
                    assert_eq!(view.titles().len(), 1);
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn archived_projects_come_back_or_go_from_the_archive(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, a, _) = crate::shell::tests::window(cx);
        let other = "/work/another-project";
        let view = window
            .update(cx, |shell, w, cx| {
                shell.archive_project(other, w, cx);
                shell.open_archive(None, Some(Scope::Projects), w, cx);
                let view = shell.archive_view().unwrap();
                view.update(cx, |view, cx| {
                    assert_eq!(view.titles().len(), 1);
                    view.toggle_archive(0, cx);
                });
                view
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.workspace.archived_projects.is_empty());
                assert!(shell.workspace.projects.iter().any(|p| p == other));
                shell.sync_archive(cx);
                assert!(view.read(cx).titles().is_empty());
                shell.archive_project(other, w, cx);
                shell.sync_archive(cx);
                view.update(cx, |view, cx| {
                    view.delete(0, cx);
                    view.delete(0, cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                assert!(shell.workspace.archived_projects.is_empty());
                assert!(!shell.session_summaries.contains_key(&a));
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_archive_draws_its_rows_and_unarchives_on_a_click(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, a, _) = crate::shell::tests::window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |shell, _, cx| shell.toggle_archive(a, cx))
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                shell.open_archive(Some("/work/another-project".into()), None, w, cx)
            })
            .unwrap();
        visual.run_until_parked();
        let row = visual.debug_bounds("archive-row-0").unwrap();
        assert_eq!(row.size.height, px(36.));
        let list = visual.debug_bounds("archive").unwrap();
        assert!(list.contains(&row.center()), "the row is inside the window");
        let button = visual.debug_bounds("archive-unarchive-0").unwrap();
        assert!(row.contains(&button.center()));
        visual.simulate_click(button.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert!(!shell.session_metadata(a, cx).summary.archived);
                assert!(shell.archive.is_some(), "the click did not open the row");
                assert!(shell.workspace.tab_of(a).is_none());
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("archive-row-0").is_none());
    }
}
