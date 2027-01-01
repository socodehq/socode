//! A session that began outside the app (a terminal, another editor), opened
//! by its id from the field above the composer's recent prompts
//! (`conversation/resume_form.rs`): a new chat bound to it, so its first turn
//! continues it (`claude --resume`, Codex's `thread/resume`, Antigravity's
//! `session/resume`). The transcript starts with the earlier turns, read from
//! the file the provider keeps the session in.
//!
//! An id does not say which provider it is of; its file does
//! (`socode_core::store::find_provider_session`). The chat starts in the
//! checkout of the project the session ran in, and a session of some other
//! folder is refused with that folder's name.
//!
//! The conversations window lists the project's Claude Code sessions to pick
//! one from (its Claude Code shelf, `archive.rs`) and resumes it the same way.
use super::*;
use crate::conversation::{ResumeForm, ResumeSession};
use crate::worktree_switcher::WorktreeFocus;
use gpui::WeakEntity;
use socode_core::store::{ProviderSession, SessionPlace, find_provider_session};

const DELETING: &str = "The session that continues this ID is being deleted.";

/// The providers whose sessions can be found by id.
const PROVIDERS: [Kind; 3] = [Kind::Claude, Kind::Codex, Kind::Antigravity];

/// A search for a session, given up when a newer one replaces it.
pub(super) struct ResumeLookup {
    id: String,
    form: WeakEntity<ResumeForm>,
    _search: gpui::Task<()>,
}

/// Looks for the session `id` in `project`'s checkouts, `asked` before the
/// others, and returns them with where it is; `None` is the main checkout.
/// It lists folders and runs Git: off the UI thread.
fn locate(
    accounts: &[(Kind, socode_core::accounts::Profile)],
    id: &str,
    project: &str,
    asked: &str,
) -> (Vec<Option<WorktreeFocus>>, SessionPlace) {
    let mut checkouts = checkouts(project);
    let folder = |checkout: &Option<WorktreeFocus>| {
        (checkout.as_ref()).map_or(project.to_owned(), |focus| focus.path.clone())
    };
    let asked = socode_core::files::path_key(asked);
    checkouts.sort_by_key(|checkout| socode_core::files::path_key(&folder(checkout)) != asked);
    let folders: Vec<String> = checkouts.iter().map(folder).collect();
    let folders: Vec<&str> = folders.iter().map(String::as_str).collect();
    let place = find_provider_session(id, accounts, &folders);
    (checkouts, place)
}

/// The checkouts of `project`, the main one (`None`) first. It runs Git: off
/// the UI thread.
pub(super) fn checkouts(project: &str) -> Vec<Option<WorktreeFocus>> {
    let mut checkouts = vec![None];
    let worktrees = socode_core::git::worktrees(std::path::Path::new(project));
    checkouts.extend(
        (worktrees.unwrap_or_default().into_iter())
            .filter(|worktree| !worktree.main && !worktree.missing)
            .map(|worktree| {
                Some(WorktreeFocus {
                    path: worktree.path,
                    branch: worktree.branch,
                })
            }),
    );
    checkouts
}

/// The session `id` with the one of `checkouts` it is resumed in, or why it
/// cannot be.
fn resumable(
    id: &str,
    checkouts: &[Option<WorktreeFocus>],
    place: SessionPlace,
) -> Result<(Option<WorktreeFocus>, ProviderSession), String> {
    match place {
        SessionPlace::Folder(ix, session) => Ok((checkouts[ix].clone(), session)),
        SessionPlace::Missing => Err("No Claude Code, Codex or Antigravity session \
             with this ID was found in the accounts this project uses."
            .to_owned()),
        SessionPlace::Elsewhere(kind, folder) => Err(format!(
            "This {} session belongs to another folder: {folder}. \
             Open that folder as a project and resume it there.",
            kind.label()
        )),
        SessionPlace::Archived => Err(format!(
            "Codex has archived this session. Run `codex unarchive {id}` first."
        )),
    }
}

impl Shell {
    pub(super) fn observe_resume_session(
        &mut self,
        view: &Entity<Conversation>,
        from: i64,
        cx: &mut Context<Self>,
    ) {
        self.observations
            .push(cx.subscribe(view, move |_, _, event: &ResumeSession, cx| {
                let (id, form) = (event.id.clone(), event.form.clone());
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.resume_session(from, id, form, window, cx)
                    });
                })
                .detach();
            }));
    }

    /// Opens the provider's session `id`, asked for in the composer of the
    /// chat `from`. A session of the app that already continues the id is
    /// opened instead of a second one: two chats on one provider session
    /// would write the same transcript.
    fn resume_session(
        &mut self,
        from: i64,
        id: String,
        form: WeakEntity<ResumeForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.continuing(&id, cx) {
            if self.deleting.contains(&existing) {
                self.refuse_resume(&form, DELETING.into(), cx);
                return;
            }
            self.close_resume_form(from, cx);
            self.open(existing, window, cx);
            return;
        }
        if !self.session_summaries.contains_key(&from) {
            return;
        }
        // Asked for twice before the first chat exists: that one opens.
        let searching = (self.resume_lookup.as_ref())
            .is_some_and(|lookup| lookup.id == id && lookup.form == form);
        if searching || self.resuming.contains(&id) {
            return;
        }
        let summary = self.session_metadata(from, cx).summary;
        let project = summary.cwd.clone();
        let own = Kind::from_id(&summary.provider);
        let asked = self.session_working_copy(from, cx).to_owned();
        // The chat's own provider first: most ids asked for there are its.
        let mut kinds = PROVIDERS;
        kinds.sort_by_key(|kind| *kind != own);
        let accounts = kinds.map(|kind| {
            let account = crate::accounts::get(cx)
                .map(|center| center.read(cx).selected(kind, &project))
                .unwrap_or_default();
            (kind, account)
        });
        let located = cx.background_executor().spawn({
            let (id, project) = (id.clone(), project.clone());
            async move { locate(&accounts, &id, &project, &asked) }
        });
        let lookup = (id.clone(), form.clone());
        let search = cx.spawn_in(window, async move |this, cx| {
            let (checkouts, place) = located.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Held to the end: it is this very task.
                let _lookup = this.resume_lookup.take();
                // Closing the menu gives the request up.
                if !this.resume_form_open(from, &form, cx) {
                    return;
                }
                match resumable(&id, &checkouts, place) {
                    // Another project was opened meanwhile: the chat would
                    // start there.
                    Ok(_) if this.workspace.project != project => {}
                    Ok((checkout, session)) => {
                        this.close_resume_form(from, cx);
                        this.start_resumed(checkout, session, window, cx);
                    }
                    Err(error) => this.refuse_resume(&form, error, cx),
                }
            });
        });
        let (id, form) = lookup;
        self.resume_lookup = Some(ResumeLookup {
            id,
            form,
            _search: search,
        });
    }

    /// Opens the Claude Code session `id` picked from the list of `project`'s
    /// sessions (`archive.rs`). Nothing waits for it, so it is not given up,
    /// and an error shows in the window.
    pub(super) fn resume_listed(
        &mut self,
        id: String,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.continuing(&id, cx) {
            if self.deleting.contains(&existing) {
                self.error = Some(DELETING.into());
                cx.notify();
            } else {
                self.open(existing, window, cx);
            }
            return;
        }
        if self.resuming.contains(&id) {
            return;
        }
        if self.workspace.project != project {
            self.select_project(project.clone(), window, cx);
        }
        if self.workspace.project != project {
            self.error = Some("The project could not be opened.".into());
            cx.notify();
            return;
        }
        self.resuming.insert(id.clone());
        let account = crate::accounts::get(cx)
            .map(|center| center.read(cx).selected(Kind::Claude, &project))
            .unwrap_or_default();
        let located = cx.background_executor().spawn({
            let (id, project) = (id.clone(), project.clone());
            async move { locate(&[(Kind::Claude, account)], &id, &project, &project) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (checkouts, place) = located.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.resuming.remove(&id);
                match resumable(&id, &checkouts, place) {
                    // Another project was opened meanwhile.
                    Ok(_) if this.workspace.project != project => {}
                    Ok((checkout, session)) => this.start_resumed(checkout, session, window, cx),
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// The session of the app that continues the provider's session `id`.
    fn continuing(&self, id: &str, cx: &App) -> Option<i64> {
        (self.session_summaries.keys().copied()).find(|session| {
            let metadata = self.session_metadata(*session, cx);
            metadata.summary.provider_id.as_deref() == Some(id)
        })
    }

    /// Whether the menu of the chat `from` still shows `form`.
    fn resume_form_open(&self, from: i64, form: &WeakEntity<ResumeForm>, cx: &App) -> bool {
        (self.sessions.get(&from))
            .and_then(|view| view.read(cx).resume_form(cx))
            .is_some_and(|open| open.entity_id() == form.entity_id())
    }

    /// Starts the chat that continues `session` in the current project's
    /// `checkout`; `None` is the main one.
    fn start_resumed(
        &mut self,
        checkout: Option<WorktreeFocus>,
        session: ProviderSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Asked for in the field and in the list at once: one chat is enough.
        if let Some(existing) = self.continuing(&session.id, cx) {
            self.open(existing, window, cx);
            return;
        }
        if !self.resuming.insert(session.id.clone()) {
            return;
        }
        // The chat shows in Dev mode, as an opened session does.
        if self.browser_mode() || self.workspace.mode == crate::modes::AppMode::Sprint {
            self.set_mode(crate::modes::AppMode::Dev, window, cx);
        }
        let in_worktree = checkout.is_some();
        if in_worktree {
            let project = self.workspace.project.clone();
            self.set_worktree_focus(&project, checkout);
        }
        self.create_session_resuming(
            // The id means nothing to another provider.
            self.explicit_choice(session.kind),
            false,
            NewSessionPlace::default(),
            in_worktree,
            Some(session),
            cx,
        );
    }

    fn close_resume_form(&mut self, from: i64, cx: &mut Context<Self>) {
        if let Some(view) = self.sessions.get(&from) {
            view.update(cx, |view, cx| view.close_history_menu(cx));
        }
    }

    /// Says in the form why nothing opened.
    fn refuse_resume(
        &mut self,
        form: &WeakEntity<ResumeForm>,
        error: String,
        cx: &mut Context<Self>,
    ) {
        let _ = form.update(cx, |form, cx| form.refuse(error, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};
    use std::path::{Path, PathBuf};

    const ID: &str = "123e4567-e89b-42d3-a456-426614174000";

    fn setup(cx: &mut TestAppContext) -> WindowHandle<Shell> {
        cx.update(|cx| {
            crate::shell::bind_keys(cx);
            crate::input::bind(cx);
            crate::popover::bind(cx);
        });
        crate::shell::tests::window(cx).0
    }

    /// Submits `text` in the field above the active chat's recent prompts.
    fn resume(window: WindowHandle<Shell>, text: &str, cx: &mut TestAppContext) {
        let form = window
            .update(cx, |shell, w, cx| {
                let chat = shell.sessions[&shell.workspace.active.unwrap()].clone();
                let form = chat.update(cx, |chat, cx| chat.open_resume_form(w, cx));
                let input = form.read(cx).input.clone();
                input.update(cx, |input, cx| input.set_text(text.into(), cx));
                form
            })
            .unwrap();
        // Typing is over, and with it the change that clears an old message.
        cx.run_until_parked();
        cx.update(|cx| form.update(cx, |form, cx| form.submit(cx)));
        drop(form);
        cx.run_until_parked();
    }

    /// What the open form of the active chat says; `None` once it closed.
    fn refusal(shell: &Shell, cx: &App) -> Option<String> {
        let chat = shell.sessions[&shell.workspace.active.unwrap()].read(cx);
        let form = chat.resume_form(cx)?;
        form.read(cx).error.as_ref().map(ToString::to_string)
    }

    /// An account of the app's own for `kind` in the current project, so
    /// that the provider's home is a folder of the test. Returns the home.
    fn home(window: WindowHandle<Shell>, kind: Kind, cx: &mut TestAppContext) -> PathBuf {
        window
            .update(cx, |shell, _, cx| {
                let project = shell.workspace.project.clone();
                crate::accounts::get(cx).unwrap().update(cx, |center, _| {
                    let account = center.book.add(kind, "Work").unwrap();
                    center.book.select(kind, &project, &account.id).unwrap();
                    center.selected(kind, &project).home(kind).unwrap()
                })
            })
            .unwrap()
    }

    /// Both homes: the user's own files are never looked at.
    fn homes(window: WindowHandle<Shell>, cx: &mut TestAppContext) -> (PathBuf, PathBuf) {
        (
            home(window, Kind::Claude, cx),
            home(window, Kind::Codex, cx),
        )
    }

    fn write(file: &Path, lines: &[serde_json::Value]) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
        std::fs::write(file, lines.join("\n")).unwrap();
    }

    /// Keeps the session `ID` as Claude Code run in `cwd` would.
    fn keep_claude(home: &Path, cwd: &str) {
        keep_claude_as(home, cwd, ID, "Helper rename");
    }

    fn keep_claude_as(home: &Path, cwd: &str, id: &str, title: &str) -> PathBuf {
        let name: String = (cwd.chars())
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let line = |kind: &str, content: serde_json::Value| {
            serde_json::json!({"type": kind, "isSidechain": false, "cwd": cwd,
                "timestamp": "2025-03-04T10:00:00.000Z",
                "message": {"role": kind, "content": content}})
        };
        let file = home.join("projects").join(name).join(format!("{id}.jsonl"));
        write(
            &file,
            &[
                serde_json::json!({"type": "ai-title", "aiTitle": title}),
                line("user", "Rename the helper".into()),
                line(
                    "assistant",
                    serde_json::json!([{"type": "text", "text": "Renamed it."}]),
                ),
            ],
        );
        file
    }

    /// Keeps the thread `id` as Codex run in `cwd` would.
    fn keep_codex(home: &Path, cwd: &str) {
        let message = |role: &str, text: &str| {
            serde_json::json!({"type": "response_item", "payload": {"type": "message",
                "role": role, "content": [{"type": "text", "text": text}]}})
        };
        write(
            &home.join(format!("sessions/2025/03/04/rollout-2025-{ID}.jsonl")),
            &[
                serde_json::json!({"type": "session_meta", "payload": {"id": ID, "cwd": cwd}}),
                message("user", "Rename the helper"),
                message("assistant", "Renamed it."),
            ],
        );
    }

    fn state(window: WindowHandle<Shell>, cx: &mut TestAppContext) -> (String, usize) {
        window
            .update(cx, |shell, _, _| {
                (
                    shell.workspace.project.clone(),
                    shell.session_summaries.len(),
                )
            })
            .unwrap()
    }

    fn rows(shell: &Shell, session: i64) -> Vec<(String, String)> {
        let saved = locked(&shell.store).unwrap().load(session).unwrap();
        (saved.rows.into_iter())
            .map(|row| (row.role, row.text))
            .collect()
    }

    fn turns() -> [(String, String); 2] {
        [
            ("user".to_owned(), "Rename the helper".to_owned()),
            ("assistant".to_owned(), "Renamed it.".to_owned()),
        ]
    }

    #[gpui::test]
    fn no_new_tab_menu_offers_resume(cx: &mut TestAppContext) {
        let window = setup(cx);
        window
            .update(cx, |shell, _, cx| {
                let (_, items, _, _) = shell.group_add_menu(cx);
                assert!(!items.iter().any(|item| matches!(
                    item,
                    MenuItem::Action(a) if a.id.as_ref() == "resume-session"
                )));
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_pasted_id_opens_a_chat_with_the_turns_claude_code_kept(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, before) = state(window, cx);
        keep_claude(&claude, &here);
        resume(window, &format!(" {ID} "), cx);
        let new = window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.session_summaries.len(), before + 1);
                let new = shell.workspace.active.unwrap();
                // What the turn reads its `--resume` id from.
                let summary = &shell.sessions[&new].read(cx).summary;
                assert_eq!(summary.provider_id.as_deref(), Some(ID));
                assert_eq!(summary.provider, "claude");
                assert_eq!(summary.title, "Helper rename");
                assert_eq!(summary.cwd, here);
                assert!(summary.has_messages);
                assert_eq!(rows(shell, new), turns());
                new
            })
            .unwrap();

        // The same id again opens that chat instead of starting a second.
        window
            .update(cx, |shell, w, cx| {
                let other = *(shell.session_summaries.keys())
                    .find(|id| **id != new)
                    .unwrap();
                shell.open(other, w, cx);
                assert_eq!(shell.workspace.active, Some(other));
            })
            .unwrap();
        resume(window, ID, cx);
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.session_summaries.len(), before + 1);
                assert_eq!(shell.workspace.active, Some(new));
                assert!(shell.resuming.is_empty());
                assert_eq!(refusal(shell, cx), None);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(claude);
    }

    /// Turns made in another app since show once the window is back in front,
    /// or the chat is opened again, and not while the chat answers.
    #[gpui::test]
    fn a_resumed_chat_shows_what_its_session_got_elsewhere(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, _) = state(window, cx);
        let file = keep_claude_as(&claude, &here, ID, "Helper rename");
        resume(window, ID, cx);
        let elsewhere = |text: &str| {
            use std::io::Write;
            let line = serde_json::json!({"type": "user", "cwd": here,
                "timestamp": "2025-03-04T11:00:00.000Z",
                "message": {"role": "user", "content": text}});
            let mut file = std::fs::File::options().append(true).open(&file).unwrap();
            write!(file, "\n{line}").unwrap();
        };
        let shown = |cx: &mut TestAppContext| {
            window
                .update(cx, |shell, _, cx| {
                    let id = shell.workspace.active.unwrap();
                    let chat = shell.sessions[&id].read(cx);
                    let view: Vec<_> = (chat.transcript.read(cx).source_rows().iter())
                        .map(|row| (row.role.clone(), row.text.clone()))
                        .collect();
                    assert_eq!(view, rows(shell, id), "the view shows what is saved");
                    view.into_iter().map(|row| row.1).collect::<Vec<_>>()
                })
                .unwrap()
        };
        assert_eq!(shown(cx), ["Rename the helper", "Renamed it."]);

        elsewhere("From the desktop app");
        let front = |cx: &mut TestAppContext| {
            window
                .update(cx, |shell, _, cx| shell.window_activation_changed(true, cx))
                .unwrap();
            cx.run_until_parked();
        };
        front(cx);
        assert_eq!(shown(cx).last().unwrap(), "From the desktop app");
        front(cx);
        assert_eq!(shown(cx).len(), 3, "once");

        elsewhere("During a turn");
        let busy = |busy: bool, cx: &mut TestAppContext| {
            window
                .update(cx, |shell, _, cx| {
                    let chat = shell.sessions[&shell.workspace.active.unwrap()].clone();
                    chat.update(cx, |chat, _| chat.busy = busy);
                })
                .unwrap();
        };
        busy(true, cx);
        front(cx);
        assert_eq!(shown(cx).len(), 3);
        busy(false, cx);
        resume(window, ID, cx);
        assert_eq!(shown(cx).last().unwrap(), "During a turn");

        // A chat whose rows were let go of gets them back, and the new ones.
        elsewhere("While it was put away");
        window
            .update(cx, |shell, w, cx| {
                let id = shell.workspace.active.unwrap();
                let chat = shell.sessions[&id].clone();
                chat.update(cx, |chat, cx| {
                    let view = chat.transcript.clone();
                    view.update(cx, |view, cx| view.visible(false, cx));
                    assert!(chat.unload_history(cx));
                });
                shell.open(id, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(shown(cx).last().unwrap(), "While it was put away");
        assert_eq!(shown(cx).len(), 5);

        // On screen it needs nothing from the user.
        let wait = |cx: &mut TestAppContext| {
            for _ in 0..3 {
                cx.executor()
                    .advance_clock(std::time::Duration::from_secs(2));
                cx.run_until_parked();
            }
        };
        wait(cx);
        elsewhere("While looking at it");
        wait(cx);
        assert_eq!(shown(cx).last().unwrap(), "While looking at it");
        busy(true, cx);
        elsewhere("While it answers");
        wait(cx);
        assert_eq!(shown(cx).len(), 6);
        busy(false, cx);
        wait(cx);
        assert_eq!(shown(cx).len(), 7);
        window
            .update(cx, |shell, _, cx| {
                let chat = shell.sessions[&shell.workspace.active.unwrap()].clone();
                chat.update(cx, |chat, cx| chat.follow_session(false, cx));
            })
            .unwrap();
        elsewhere("While it is hidden");
        wait(cx);
        assert_eq!(shown(cx).len(), 7, "a hidden chat is not followed");
        let _ = std::fs::remove_dir_all(claude);
    }

    #[gpui::test]
    fn the_id_of_a_codex_thread_starts_a_codex_chat(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (_, codex) = homes(window, cx);
        let (here, before) = state(window, cx);
        keep_codex(&codex, &here);
        resume(window, ID, cx);
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.session_summaries.len(), before + 1);
                let new = shell.workspace.active.unwrap();
                let summary = &shell.sessions[&new].read(cx).summary;
                assert_eq!(summary.provider, "codex");
                assert_eq!(summary.provider_id.as_deref(), Some(ID));
                assert_eq!(summary.title, "Resumed 123e4567");
                assert_eq!(rows(shell, new), turns());
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(codex);
    }

    #[gpui::test]
    fn an_id_that_cannot_be_resumed_starts_nothing_and_says_why(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (claude, codex) = homes(window, cx);
        let (_, before) = state(window, cx);
        let refused = |text: &str, says: &str, cx: &mut TestAppContext| {
            resume(window, text, cx);
            window
                .update(cx, |shell, _, cx| {
                    let error = refusal(shell, cx).expect("the form says why");
                    assert!(error.contains(says), "{text:?}: {error}");
                    assert_eq!(shell.session_summaries.len(), before);
                    assert!(shell.resuming.is_empty(), "the id can be asked for again");
                })
                .unwrap();
        };
        for text in ["", "   ", "not-a-session", "123e4567-e89b-42d3-a456"] {
            refused(text, "Enter a session ID", cx);
        }
        refused(ID, "No Claude Code, Codex or Antigravity session", cx);
        keep_codex(&codex, "/work/a codex-folder");
        refused(
            ID,
            "Codex session belongs to another folder: /work/a codex-folder",
            cx,
        );
        std::fs::remove_dir_all(codex).unwrap();
        keep_claude(&claude, "/work/some other-folder");
        refused(ID, "another folder: /work/some other-folder", cx);
        let _ = std::fs::remove_dir_all(claude);
    }

    #[gpui::test]
    fn closing_the_menu_gives_up_the_session_being_looked_for(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, before) = state(window, cx);
        keep_claude(&claude, &here);
        let ask = |shell: &mut Shell, w: &mut Window, cx: &mut Context<Shell>| {
            let from = shell.workspace.active.unwrap();
            let chat = shell.sessions[&from].clone();
            let form = chat.update(cx, |chat, cx| chat.open_resume_form(w, cx));
            shell.resume_session(from, ID.into(), form.downgrade(), w, cx);
            assert!(shell.resume_lookup.is_some());
            from
        };
        window
            .update(cx, |shell, w, cx| {
                let from = ask(shell, w, cx);
                shell.close_resume_form(from, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(state(window, cx).1, before, "no chat appears afterwards");

        // Asked for again before the search given up has ended, it opens.
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.resume_lookup.is_none() && shell.resuming.is_empty());
                let from = ask(shell, w, cx);
                shell.close_resume_form(from, cx);
                ask(shell, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(state(window, cx).1, before + 1);
        let _ = std::fs::remove_dir_all(claude);
    }

    const OTHER: &str = "00000000-0000-4000-8000-000000000001";

    #[gpui::test]
    fn the_conversations_window_lists_claude_code_sessions_and_resumes_one(
        cx: &mut TestAppContext,
    ) {
        use crate::archive_view::{Scope, Shelf};
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, _) = state(window, cx);
        let older = keep_claude_as(&claude, &here, ID, "Helper rename");
        let day = std::time::Duration::from_secs(86_400);
        (std::fs::File::options().write(true).open(older).unwrap())
            .set_modified(std::time::SystemTime::now() - day)
            .unwrap();
        keep_claude_as(&claude, &here, OTHER, "Billing export");
        let elsewhere = "00000000-0000-4000-8000-000000000002";
        keep_claude_as(&claude, "/work/elsewhere", elsewhere, "Elsewhere");
        let view = window
            .update(cx, |shell, w, cx| {
                shell.open_conversations(None, None, Shelf::Active, w, cx);
                let view = shell.archive_view().unwrap();
                view.update(cx, |view, cx| view.set_shelf(Shelf::ClaudeCode, cx));
                view
            })
            .unwrap();
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert_eq!(view.titles(), ["Billing export", "Helper rename"]);
            (view.search).update(cx, |field, cx| field.set_text("helper".into(), cx));
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert_eq!(view.titles(), ["Helper rename"]);
            view.open(0, cx);
        });
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.archive_view().is_none(), "resuming closes the window");
                let new = shell.workspace.active.unwrap();
                let summary = &shell.sessions[&new].read(cx).summary;
                assert_eq!(summary.provider_id.as_deref(), Some(ID));
                assert_eq!(summary.title, "Helper rename");
                assert_eq!(rows(shell, new), turns());
                // The app continues it now: it is no longer one to resume.
                shell.open_conversations(None, Some(Scope::Project), Shelf::ClaudeCode, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let view = shell.archive_view().unwrap();
                assert_eq!(view.read(cx).titles(), ["Billing export"]);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(claude);
    }

    #[gpui::test]
    fn sessions_picked_from_the_list_open_once_each_whatever_the_field_does(
        cx: &mut TestAppContext,
    ) {
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, before) = state(window, cx);
        keep_claude(&claude, &here);
        keep_claude_as(&claude, &here, OTHER, "Billing export");
        window
            .update(cx, |shell, w, cx| {
                // The field looks for one of them, and is still open.
                let from = shell.workspace.active.unwrap();
                let chat = shell.sessions[&from].clone();
                let form = chat.update(cx, |chat, cx| chat.open_resume_form(w, cx));
                shell.resume_session(from, ID.into(), form.downgrade(), w, cx);
                for id in [ID, OTHER, ID] {
                    shell.resume_listed(id.into(), here.clone(), w, cx);
                }
                // On their way: no longer sessions to pick.
                let shelf = crate::archive_view::Shelf::ClaudeCode;
                shell.open_conversations(None, None, shelf, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.archive_view().unwrap().read(cx).titles().is_empty());
                assert_eq!(shell.session_summaries.len(), before + 2);
                assert!(shell.resume_lookup.is_none() && shell.resuming.is_empty());
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(claude);
    }

    #[gpui::test]
    fn a_session_of_another_checkout_starts_its_chat_in_that_checkout(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, _) = state(window, cx);
        let checkout = format!("{here}-feature");
        keep_claude(&claude, &checkout);
        let account = window
            .update(cx, |_, _, cx| {
                let center = crate::accounts::get(cx).unwrap();
                center.read(cx).selected(Kind::Claude, &here)
            })
            .unwrap();
        let accounts = [(Kind::Claude, account)];
        let SessionPlace::Folder(0, session) = find_provider_session(ID, &accounts, &[&checkout])
        else {
            panic!("found");
        };
        window
            .update(cx, |shell, w, cx| {
                let focus = WorktreeFocus {
                    path: checkout.clone(),
                    branch: Some("feature".into()),
                };
                shell.start_resumed(Some(focus), session, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.working_copy(), checkout);
                let new = shell.workspace.active.unwrap();
                let view = shell.sessions[&new].read(cx);
                assert_eq!(view.summary.provider_id.as_deref(), Some(ID));
                assert_eq!(view.summary.cwd, here);
                // Where its turns run, and so where `--resume` looks.
                assert_eq!(view.settings.worktree_cwd.as_deref(), Some(&*checkout));
                assert_eq!(rows(shell, new).len(), 2);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(claude);
    }

    #[gpui::test]
    fn a_resumed_session_takes_the_place_of_a_blank_chat(cx: &mut TestAppContext) {
        let window = setup(cx);
        let (claude, _) = homes(window, cx);
        let (here, _) = state(window, cx);
        keep_claude(&claude, &here);
        let blank = window
            .update(cx, |shell, w, cx| {
                let blank = (locked(&shell.store).unwrap())
                    .create("codex", &here)
                    .unwrap();
                let id = blank.id;
                shell.add(blank, cx);
                shell.open(id, w, cx);
                assert!(shell.blank_chat(id, cx));
                id
            })
            .unwrap();
        cx.run_until_parked();
        resume(window, ID, cx);
        window
            .update(cx, |shell, _, _| {
                assert_ne!(shell.workspace.active, Some(blank));
                assert!(shell.workspace.tab_of(blank).is_none());
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(claude);
    }

    /// The field has the focus and Enter; the arrow keys go to the prompts.
    #[gpui::test]
    fn the_keyboard_reaches_the_field_and_the_prompts(cx: &mut TestAppContext) {
        let window = setup(cx);
        homes(window, cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let chat = window
            .update(visual, |shell, w, cx| {
                crate::prompt_history::remember("Second prompt", cx);
                crate::prompt_history::remember("First prompt", cx);
                let chat = shell.sessions[&shell.workspace.active.unwrap()].clone();
                chat.update(cx, |chat, cx| chat.open_resume_form(w, cx));
                chat
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("resume-session-field").is_some());
        assert!(visual.debug_bounds("resume-confirm").is_some());
        visual.simulate_input("nonsense");
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        assert!(visual.debug_bounds("resume-session-error").is_some());
        visual.simulate_keystrokes("down enter");
        visual.run_until_parked();
        visual.update(|_, cx| {
            assert!(chat.read(cx).resume_form(cx).is_none(), "the menu closed");
            assert_eq!(chat.read(cx).input.read(cx).content, "First prompt");
        });
    }
}
