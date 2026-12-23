//! "Fork from here" under a response: a new chat that holds the conversation
//! up to that turn (`socode_core::store::Store::prepare_fork`) and goes its
//! own way from there, in the same working copy. The files stay as they are
//! now: only the conversation goes back.
use super::*;
use crate::response_actions::ForkTurn;

impl Shell {
    pub(super) fn observe_fork(
        &mut self,
        view: &Entity<Conversation>,
        source: i64,
        cx: &mut Context<Self>,
    ) {
        self.observations
            .push(cx.subscribe(view, move |this, _, event: &ForkTurn, cx| {
                this.fork_session(source, event.clone(), cx)
            }));
    }

    fn fork_session(&mut self, source: i64, at: ForkTurn, cx: &mut Context<Self>) {
        // A second click while the first one is copying.
        if !self.forking.insert((source, at.turn)) {
            return;
        }
        let navigation_revision = self.navigation_revision;
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            let mut fork = locked(&store)?.prepare_fork(source, at.turn, at.running)?;
            // Reads the provider's file: the store is free meanwhile.
            fork.locate();
            let mut store = locked(&store)?;
            let summary = store.create_fork(fork)?;
            let worktree =
                (store.agent_settings(summary.id)?).and_then(|settings| settings.worktree_cwd);
            Ok::<_, String>((summary, worktree))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.forking.remove(&(source, at.turn));
                match result {
                    Ok((summary, worktree)) => {
                        let id = summary.id;
                        this.session_worktrees.insert(id, worktree);
                        this.add(summary, cx);
                        this.order.retain(|session| *session != id);
                        this.order.insert(0, id);
                        if this.navigation_revision == navigation_revision {
                            this.activate_session(id, window, cx);
                        }
                        this.invalidate_chrome(cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_fork_opens_with_the_conversation_up_to_its_turn(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::shell::bind_keys(cx);
            crate::input::bind(cx);
            crate::popover::bind(cx);
        });
        let window = crate::shell::tests::window(cx).0;
        let source = window
            .update(cx, |shell, _, cx| {
                let project = shell.workspace.project.clone();
                let mut transcript = socode_core::transcript::Transcript::default();
                for (role, text) in [
                    ("user", "One"),
                    ("assistant", "First"),
                    ("user", "Two"),
                    ("assistant", "Second"),
                ] {
                    transcript.begin(role);
                    transcript.append(text);
                }
                let summary = {
                    let mut store = locked(&shell.store).unwrap();
                    let session = store.create("codex", &project).unwrap();
                    store.write_rows(session.id, 0, &transcript.rows).unwrap();
                    store.title(session.id, "Work").unwrap();
                    (store.sessions().unwrap().into_iter())
                        .find(|found| found.id == session.id)
                        .unwrap()
                };
                let id = summary.id;
                shell.add(summary, cx);
                id
            })
            .unwrap();
        window
            .update(cx, |shell, w, cx| shell.activate_session(source, w, cx))
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                shell.sessions[&source].update(cx, |_, cx| {
                    let at = ForkTurn {
                        turn: 1,
                        running: false,
                    };
                    // Clicked twice: one fork.
                    cx.emit(at.clone());
                    cx.emit(at);
                })
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let active = shell.workspace.active.unwrap();
                assert_ne!(active, source);
                let forks = (shell.session_summaries.values())
                    .filter(|summary| summary.title == "Work (fork)")
                    .count();
                assert_eq!(forks, 1);
                let shown = |id: i64| {
                    let chat = shell.sessions[&id].read(cx);
                    let transcript = chat.transcript.read(cx);
                    (transcript.source_rows().iter())
                        .map(|row| row.text.clone())
                        .collect::<Vec<_>>()
                };
                assert_eq!(shown(active), ["One", "First"]);
                assert_eq!(shown(source).len(), 4);
            })
            .unwrap();
    }
}
