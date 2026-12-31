//! Keep the history index independent of the much larger interactive chat state.
use super::*;
use socode_core::store::{ProviderSession, SessionHistory};

pub(super) struct Metadata<'a> {
    pub summary: &'a Session,
    pub busy: bool,
    live: Option<&'a Conversation>,
    draft: bool,
}
impl Metadata<'_> {
    pub(super) fn display_title(&self) -> String {
        socode_core::session_title::display_title(&self.summary.title, &self.summary.provider)
            .replace('\n', " ")
    }
    pub(super) fn needs_approval(&self) -> bool {
        self.live.is_some_and(Conversation::needs_approval)
    }
    pub(super) fn responding(&self) -> bool {
        self.live.is_some_and(Conversation::responding)
    }
    pub(super) fn has_saved_draft(&self) -> bool {
        self.live.map_or(self.draft, Conversation::has_saved_draft)
    }
}

impl Shell {
    pub(super) fn session_metadata<'a>(&'a self, id: i64, cx: &'a App) -> Metadata<'a> {
        let live = self.sessions.get(&id).map(|view| view.read(cx));
        Metadata {
            summary: live.map_or_else(|| &self.session_summaries[&id], |v| &v.summary),
            busy: live.is_some_and(|v| v.busy),
            live,
            draft: self.draft_sessions.contains(&id),
        }
    }
    /// Opening and explicit previews materialize chats; enumerating or scrolling
    /// history only reads summaries. Restored background tabs stay metadata-only.
    pub(super) fn ensure_session(
        &mut self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Conversation>> {
        if let Some(view) = self.sessions.get(&id) {
            return Some(view.clone());
        }
        let summary = self.session_summaries.get(&id)?.clone();
        self.add_loaded(summary, cx);
        self.sessions.get(&id).cloned()
    }
    pub(super) fn trim_session_histories(&mut self, shown: &HashSet<i64>, cx: &mut Context<Self>) {
        const INACTIVE_COUNT: usize = 8;
        const INACTIVE_BYTES: usize = 32 * 1024 * 1024;
        let preview = self.session_preview.as_ref().map(|p| p.id);
        let mut inactive: Vec<_> = self
            .sessions
            .values()
            .filter_map(|view| {
                let chat = view.read(cx);
                let id = chat.summary.id;
                (!shown.contains(&id) && preview != Some(id) && !chat.busy && chat.history_loaded())
                    .then(|| {
                        (
                            id,
                            self.history_recency.get(&id).copied().unwrap_or(0),
                            chat.history_weight(cx),
                        )
                    })
            })
            .collect();
        inactive.sort_unstable_by_key(|&(id, recency, _)| (recency, id));
        let mut count = inactive.len();
        let mut bytes = inactive.iter().map(|(_, _, weight)| *weight).sum::<usize>();
        for (id, _, weight) in inactive {
            if count <= INACTIVE_COUNT && bytes <= INACTIVE_BYTES {
                break;
            }
            let view = self.sessions.get(&id).cloned();
            if view.is_some_and(|view| view.update(cx, |chat, cx| chat.unload_history(cx))) {
                count -= 1;
                bytes = bytes.saturating_sub(weight);
            }
        }
    }
}

/// Preserve remembered source controls when they refer to the selected model.
/// A deliberate native model override starts with fresh model-specific controls.
pub(super) fn new_session_settings(
    source: Option<socode_core::agent::Settings>,
    model: Option<String>,
) -> socode_core::agent::Settings {
    let mut settings = source.unwrap_or_default();
    if let Some(model) = model {
        if settings
            .model
            .as_ref()
            .is_some_and(|source| source != &model)
        {
            settings.effort = None;
            settings.fast = false;
            settings.thinking = None;
            settings.service_tier = None;
            settings.model_settings.clear();
        }
        settings.model = Some(model);
    }
    settings
}

/// The user's defaults for a new session: provider, model, access, effort and
/// account. Read on the UI thread, applied with the store in the background,
/// so every way of starting a session (new tab, split) begins the same way.
pub(super) struct NewSessionDefaults {
    kind: Kind,
    model: Option<String>,
    account: socode_core::accounts::Profile,
    access: socode_core::agent::AccessMode,
    effort: Option<String>,
    /// The provider's own session the first turn resumes
    /// (`shell/resume_session.rs`).
    resume: Option<ProviderSession>,
    new_worktree: bool,
}

impl NewSessionDefaults {
    pub(super) fn read(choice: super::new_chat_choice::NewChatChoice, cwd: &str, cx: &App) -> Self {
        let super::new_chat_choice::NewChatChoice { kind, model } = choice;
        Self {
            kind,
            model,
            account: crate::accounts::get(cx)
                .map(|center| center.read(cx).selected(kind, cwd))
                .unwrap_or_default(),
            access: crate::conversation::default_access(cx),
            effort: crate::conversation::preferred_effort(kind.id(), cx),
            resume: None,
            new_worktree: false,
        }
    }

    /// The first message makes a new worktree, as "New worktree" in the
    /// composer does, unless the session has a checkout already: one it is
    /// created in, or the one it resumes in.
    pub(super) fn in_new_worktree(mut self, on: bool) -> Self {
        self.new_worktree = on;
        self
    }

    /// The session starts bound to the provider's session `resume`, so its
    /// first turn resumes that one instead of opening a new one.
    pub(super) fn resuming(mut self, resume: Option<ProviderSession>) -> Self {
        self.resume = resume;
        self
    }

    /// What the provider kept of the session this one resumes, for its
    /// transcript; `None` for a new session and when its file cannot be read. It
    /// reads a file that can be large: off the UI thread, and before the
    /// store is taken.
    pub(super) fn resumed_history(&self) -> Option<SessionHistory> {
        socode_core::store::read_provider_session(self.resume.as_ref()?)
    }

    /// `create`, then the earlier turns of the session it resumes as its
    /// transcript, under the name the provider gave the session. What cannot
    /// be saved is left out of the summary too: without the rows the chat
    /// is empty, and it resumes all the same.
    pub(super) fn create_with_history(
        self,
        store: &mut socode_core::store::Store,
        cwd: &str,
        worktree_cwd: Option<String>,
        history: Option<SessionHistory>,
    ) -> Result<(Session, socode_core::agent::Settings), String> {
        let resumed = self.resume.clone().filter(|r| r.kind == Kind::Claude);
        let end = history.as_ref().map(|history| history.end);
        let (mut summary, settings) = self.create(store, cwd, worktree_cwd)?;
        if let Some(history) = history.filter(|history| !history.rows.is_empty())
            && store.write_rows(summary.id, 0, &history.rows).is_ok()
        {
            summary.has_messages = true;
            if let Some(title) = history.title
                && store.title(summary.id, &title).is_ok()
            {
                summary.title = title;
            }
            // Without this mark, what came after this moment is still found.
            if let (Some(session), Some(end)) = (resumed, end) {
                let _ = store.resumed_claude(summary.id, &session, end);
            }
        }
        Ok((summary, settings))
    }

    /// Create the session and save its starting settings.
    pub(super) fn create(
        self,
        store: &socode_core::store::Store,
        cwd: &str,
        worktree_cwd: Option<String>,
    ) -> Result<(Session, socode_core::agent::Settings), String> {
        let Self {
            kind,
            model,
            account,
            access,
            effort,
            resume,
            new_worktree,
        } = self;
        let new_worktree = new_worktree
            && resume.is_none()
            && worktree_cwd.is_none()
            && std::path::Path::new(cwd)
                .ancestors()
                .any(|dir| dir.join(".git").exists());
        let mut summary = store.create(kind.id(), cwd)?;
        if let Some(ProviderSession { id, .. }) = resume {
            store.provider_id(summary.id, &id)?;
            // Its own title, so the first message does not rename it.
            summary.title = format!("Resumed {}", id.chars().take(8).collect::<String>());
            store.title(summary.id, &summary.title)?;
            summary.provider_id = Some(id);
        }
        let mut settings = new_session_settings(
            store
                .desktop_preferences()
                .and_then(|preferences| preferences.session_defaults(kind.id(), cwd)),
            model,
        );
        settings.access = access;
        if let Some(effort) = effort {
            settings.model_settings.retain(|key, _| {
                !matches!(
                    key.as_str(),
                    "effort" | "reasoning" | "reasoningEffort" | "reasoning_effort"
                )
            });
            settings.effort = Some(effort);
        }
        settings.account = account;
        settings.worktree_cwd = worktree_cwd;
        if new_worktree {
            // Without a base the composer shows and uses the session's branch.
            settings.new_worktree = true;
        }
        if settings.model.is_some()
            || settings.effort.is_some()
            || !settings.model_settings.is_empty()
            || settings.worktree_cwd.is_some()
            || settings.new_worktree
            || settings.account.id != socode_core::accounts::DEFAULT
            || access != Default::default()
        {
            store.save_agent_settings(summary.id, &settings)?;
        }
        Ok((summary, settings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use socode_core::{agent::Settings, store::Store};

    #[gpui::test]
    fn whole_project_sidebar_keeps_seven_today_sessions_across_worktrees_lazy(
        cx: &mut TestAppContext,
    ) {
        let store = Store::open_monocode(std::path::Path::new(":memory:")).unwrap();
        let mut summaries = Vec::new();
        let mut main = HashSet::new();
        let mut feature = HashSet::new();
        for i in 0..7 {
            let mut summary = store.create("codex", "/work/project").unwrap();
            summary.has_messages = true;
            summary.updated_at = socode_core::time::now_ms();
            if i < 3 {
                main.insert(summary.id);
            } else {
                feature.insert(summary.id);
                store
                    .save_agent_settings(
                        summary.id,
                        &Settings {
                            worktree_cwd: Some("/work/feature".into()),
                            ..Default::default()
                        },
                    )
                    .unwrap();
            }
            summaries.push(summary);
        }
        let archived = store.create("codex", "/work/project").unwrap();
        let mut archived = archived;
        archived.has_messages = true;
        archived.archived = true;
        summaries.push(archived);
        let mut other = store
            .create("codex", "/work/unlisted-other-project")
            .unwrap();
        other.has_messages = true;
        summaries.push(other);
        let database = Arc::new(Mutex::new(store));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Shell::new(database, summaries, "/work/project".into(), None, cx))
            })
            .unwrap()
        });
        window
            .update(cx, |shell, _, cx| {
                let entities = shell.sessions.len();
                assert_eq!(shell.sidebar_session_ids(cx).len(), 7);
                shell.worktree_focus.insert(
                    "/work/project".into(),
                    crate::worktree_switcher::WorktreeFocus {
                        path: "/work/feature".into(),
                        branch: Some("feature".into()),
                    },
                );
                assert_eq!(
                    shell
                        .sidebar_session_ids(cx)
                        .into_iter()
                        .collect::<HashSet<_>>(),
                    feature
                );
                shell.worktree_focus.insert(
                    "/work/project".into(),
                    crate::worktree_switcher::WorktreeFocus {
                        path: "/work/project".into(),
                        branch: None,
                    },
                );
                assert_eq!(
                    shell
                        .sidebar_session_ids(cx)
                        .into_iter()
                        .collect::<HashSet<_>>(),
                    main
                );
                shell.worktree_focus.clear();
                assert_eq!(shell.sidebar_session_ids(cx).len(), 7);
                assert_eq!(
                    shell.sessions.len(),
                    entities,
                    "counting and narrowing history stays metadata-only"
                );
                assert!(
                    !shell
                        .workspace
                        .projects
                        .contains(&"/work/unlisted-other-project".into()),
                    "a session cwd must not invent a project rail entry"
                );
            })
            .unwrap();
    }

    fn defaults() -> NewSessionDefaults {
        NewSessionDefaults {
            kind: Kind::Claude,
            model: None,
            account: Default::default(),
            access: Default::default(),
            effort: None,
            resume: None,
            new_worktree: false,
        }
    }

    #[test]
    fn a_new_worktree_default_is_saved_only_for_a_new_chat_of_a_repository() {
        let temp = tempfile::tempdir().unwrap();
        let repository = temp.path().join("widgets");
        let plain = temp.path().join("plain");
        std::fs::create_dir_all(repository.join(".git")).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        let cwd = repository.to_str().unwrap();
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let saved = |id| store.agent_settings(id).unwrap();

        let (chat, settings) = (defaults().in_new_worktree(true))
            .create(&store, cwd, None)
            .unwrap();
        assert!(settings.new_worktree);
        assert_eq!(settings.worktree_cwd, None);
        assert!(saved(chat.id).unwrap().new_worktree);

        // Its checkout is chosen already.
        let (chat, settings) = (defaults().in_new_worktree(true))
            .create(&store, cwd, Some("/work/feature".into()))
            .unwrap();
        assert!(!settings.new_worktree);
        let kept = saved(chat.id).unwrap();
        assert!(!kept.new_worktree);
        assert_eq!(kept.worktree_cwd.as_deref(), Some("/work/feature"));

        let resumed = defaults()
            .resuming(Some(ProviderSession {
                kind: Kind::Claude,
                id: "sample-session".into(),
                file: "/work/none.jsonl".into(),
            }))
            .in_new_worktree(true);
        let (_, settings) = resumed.create(&store, cwd, None).unwrap();
        assert!(!settings.new_worktree);

        let (chat, settings) = (defaults().in_new_worktree(true))
            .create(&store, plain.to_str().unwrap(), None)
            .unwrap();
        assert!(!settings.new_worktree);
        assert!(saved(chat.id).is_none());

        let (chat, settings) = defaults().create(&store, cwd, None).unwrap();
        assert!(!settings.new_worktree);
        assert!(saved(chat.id).is_none(), "nothing to save, as before");
    }

    #[gpui::test]
    fn a_new_chat_starts_in_a_new_worktree_where_its_project_asks_for_one(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join(".git")).unwrap();
        let project = temp.path().to_string_lossy().into_owned();
        for on in [false, true] {
            window
                .update(cx, |shell, _, cx| {
                    shell.workspace.add_project(&project);
                    shell.workspace.project = project.clone();
                    shell.workspace.set_starts_in_worktree(&project, on);
                    shell.new_chat(cx);
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |shell, _, cx| {
                    let chat = shell.sessions[&shell.workspace.active.unwrap()].read(cx);
                    assert_eq!(chat.summary.cwd, project);
                    assert_eq!(chat.settings.new_worktree, on);
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn a_deleted_project_forgets_its_new_worktree_default(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                let project = "/work/another-project";
                shell.workspace.set_starts_in_worktree(project, true);
                shell.delete_project(project, window, cx);
                assert!(!shell.workspace.starts_in_worktree(project));
            })
            .unwrap();
    }

    #[test]
    fn remembered_controls_survive_the_mapped_native_model_default() {
        let remembered = Settings {
            model: Some("model-a".into()),
            effort: Some("high".into()),
            model_settings: [("reasoningEffort".into(), "high".into())].into(),
            ..Default::default()
        };
        let selected = new_session_settings(Some(remembered.clone()), Some("model-a".into()));
        assert_eq!(selected.effort.as_deref(), Some("high"));
        assert_eq!(
            selected
                .model_settings
                .get("reasoningEffort")
                .map(String::as_str),
            Some("high")
        );
        let changed = new_session_settings(Some(remembered), Some("model-b".into()));
        assert_eq!(changed.model.as_deref(), Some("model-b"));
        assert!(changed.effort.is_none());
        assert!(changed.model_settings.is_empty());
    }

    #[gpui::test]
    fn restoring_large_history_materializes_only_visible_chats(cx: &mut TestAppContext) {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let mut summaries = Vec::new();
        for i in 0..1200 {
            let cwd = if i < 1000 {
                "/work/history"
            } else {
                "/work/other"
            };
            let mut session = store.create("codex", cwd).unwrap();
            session.title = format!("Saved conversation {i}");
            session.has_messages = true;
            summaries.push(session);
        }
        let first = summaries[0].id;
        let oldest = summaries[999].id;
        let mut workspace = Workspace::default();
        workspace.open(oldest);
        workspace.open(first);
        let saved = serde_json::to_string(&workspace).unwrap();
        let database = Arc::new(Mutex::new(store));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    Shell::new(database, summaries, "/work/history".into(), Some(saved), cx)
                })
            })
            .unwrap()
        });
        window
            .update(cx, |shell, window, cx| {
                assert_eq!(shell.session_summaries.len(), 1200);
                assert_eq!(shell.sessions.len(), 1);
                assert_eq!(shell.session_marks.len(), 1);
                assert_eq!(shell.tab_marks.len(), 1);
                assert_eq!(shell.sidebar_session_ids(cx).len(), 1000);
                // Both saved tabs are of one scope: they fold into one, and
                // the hidden chat stays metadata-only.
                assert_eq!(shell.visible_tabs(cx).len(), 1);
                assert_eq!(shell.workspace.group_tabs(oldest), [first, oldest]);
                assert_eq!(
                    shell.tab_face(oldest, cx).unwrap().title,
                    "Saved conversation 999"
                );
                shell.query = "saved conversation 999".into();
                assert_eq!(shell.sidebar_session_ids(cx), [oldest]);
                assert_eq!(
                    shell.sessions.len(),
                    1,
                    "filtering old history must remain metadata-only"
                );
                shell.query.clear();
                shell.run_session_menu(oldest, "pin", window, cx);
                assert!(shell.session_metadata(oldest, cx).summary.pinned);
                assert_eq!(
                    shell.sessions.len(),
                    1,
                    "metadata actions must not construct chats"
                );
                shell.open(oldest, window, cx);
                assert_eq!(shell.workspace.active, Some(oldest));
                assert_eq!(shell.sessions.len(), 2);
            })
            .unwrap();
    }
    #[gpui::test]
    fn inactive_history_cache_has_a_count_bound_and_reopens_evicted_history(
        cx: &mut TestAppContext,
    ) {
        let (window, _, active) = super::super::tests::window(cx);
        let ids = window
            .update(cx, |shell, _, cx| {
                let mut summaries = Vec::new();
                {
                    let mut store = locked(&shell.store).unwrap();
                    for i in 0..12 {
                        let summary = store.create("codex", "/work/cache").unwrap();
                        store
                            .write_rows(
                                summary.id,
                                0,
                                &[socode_core::transcript::Row {
                                    role: "assistant".into(),
                                    text: format!("Saved answer {i}"),
                                    first: true,
                                    sent_at: None,
                                }],
                            )
                            .unwrap();
                        summaries.push(summary);
                    }
                }
                let ids = summaries.iter().map(|s| s.id).collect::<Vec<_>>();
                for summary in summaries {
                    let id = summary.id;
                    shell.add(summary, cx);
                    shell.history_clock += 1;
                    shell.history_recency.insert(id, shell.history_clock);
                    shell.sessions[&id].update(cx, |view, cx| view.load(cx));
                }
                ids
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                shell.update_chat_visibility(cx);
                assert_eq!(shell.workspace.active, Some(active));
                let retained = ids
                    .iter()
                    .filter(|&&id| shell.sessions[&id].read(cx).history_loaded())
                    .count();
                assert!(
                    retained <= 8,
                    "inactive cache must stay bounded: {retained}"
                );
                assert!(!shell.sessions[&ids[0]].read(cx).history_loaded());
                shell.open(ids[0], window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let chat = shell.sessions[&ids[0]].read(cx);
                assert!(chat.history_loaded());
                assert_eq!(
                    chat.transcript.read(cx).source_rows()[0].text,
                    "Saved answer 0"
                );
            })
            .unwrap();
    }
}
