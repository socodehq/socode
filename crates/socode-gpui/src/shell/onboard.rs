//! The shell's side of the onboarding (`crate::onboarding`): opening it on a
//! first launch or from the Onboard commands, drawing it over the whole
//! window, applying its look as it is picked, keeping it for later, and
//! applying what Review lists.
use super::*;
use crate::onboarding::migrate::{BrowserPick, MonocodePick, RECENT_DAYS, ToolPick};
use crate::onboarding::{Appearance, Change, Event, Mode, OnboardingView, Saved, Setting};
use socode_core::code::run::{GroupMember, ProjectRuns, RunGroup};
use socode_core::db::source::{DataSource, DataSourceStore};
use socode_core::store::MonocodeSource;
use std::collections::BTreeMap;

pub(super) struct OnboardingOpen {
    pub(super) view: Entity<OnboardingView>,
    _events: Subscription,
}

impl Shell {
    /// What the onboarding starts from: what is saved now.
    fn onboarding_saved(&self) -> Saved {
        Saved {
            prefs: self.workspace.preferences.clone(),
            projects: (self.workspace.projects.iter())
                .filter(|p| !self.workspace.is_chats(p))
                .cloned()
                .collect(),
            runs: self.workspace.project_runs.clone().into_iter().collect(),
            sources: DataSourceStore::new(&self.database_dir).load(),
        }
    }

    pub(crate) fn onboarding_view(&self) -> Option<Entity<OnboardingView>> {
        self.onboarding.as_ref().map(|open| open.view.clone())
    }

    /// Opens the onboarding over the window. A setup left for later goes on
    /// with its choices; a re-run starts from what is saved now.
    /// `Mode::Project` shows that project's setup alone.
    pub(crate) fn open_onboarding(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.onboarding.is_some() {
            return;
        }
        self.settings = None;
        self.settings_events = None;
        self.settings_overlay_watch = None;
        if self.settings_dialog.take().is_some() {
            // Cached views paint again: native ones come back into view.
            cx.refresh_windows();
        }
        self.close_menu(cx);
        self.close_preview(cx);
        let saved = self.onboarding_saved();
        if mode == Mode::Again
            && let Some(open) = self.onboarding_later.take()
        {
            let view = open.view.clone();
            self.onboarding = Some(open);
            view.update(cx, |view, cx| view.resume(saved, cx));
            self.invalidate_chrome(cx);
            cx.notify();
            return;
        }
        // Folders the app has known: archived projects, then the folders of
        // its sessions.
        let mut recent: Vec<String> = self.workspace.archived_projects.clone();
        for summary in self.session_summaries.values() {
            if !recent.contains(&summary.cwd)
                && !self.workspace.projects.contains(&summary.cwd)
                && !self.workspace.is_chats(&summary.cwd)
                && crate::chats::installed(cx).as_deref() != Some(summary.cwd.as_str())
            {
                recent.push(summary.cwd.clone());
            }
        }
        recent.truncate(24);
        let data_dir = locked(&self.store)
            .ok()
            .and_then(|store| store.data_dir().map(std::path::Path::to_path_buf));
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        // One left unfinished before a restart goes on too.
        let left = (data_dir.as_deref()).is_some_and(crate::onboarding::kept::exists);
        let mode = match mode {
            Mode::Again if left => Mode::First,
            mode => mode,
        };
        let setting = Setting {
            mode,
            saved,
            data_dir,
            home,
            recent,
            discover: !cfg!(test),
        };
        let view = cx.new(|cx| OnboardingView::new(setting, cx));
        let events = cx.subscribe(&view, |this, _, event: &Event, cx| match event {
            Event::Look(look) => this.apply_look(look, cx),
            Event::Finish(changes) => {
                let changes = changes.clone();
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.finish_onboarding(changes, window, cx)
                    });
                })
                .detach();
            }
            Event::Later(look) => {
                this.apply_look(look, cx);
                this.workspace.preferences.onboarded = true;
                this.onboarding_later = this.onboarding.take();
                this.close_onboarding(cx);
                this.persist(cx);
            }
            Event::Discard(look) => {
                this.apply_look(look, cx);
                this.close_onboarding(cx);
            }
        });
        view.update(cx, |view, cx| view.restore(cx));
        self.onboarding = Some(OnboardingOpen {
            view,
            _events: events,
        });
        self.invalidate_chrome(cx);
        cx.notify();
    }

    fn close_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding = None;
        self.invalidate_chrome(cx);
        self.update_chat_visibility(cx);
        cx.notify();
    }

    /// The look the onboarding picked, on the whole app at once.
    fn apply_look(&mut self, look: &Appearance, cx: &mut Context<Self>) {
        let mut prefs = self.workspace.preferences.clone();
        look.apply(&mut prefs);
        if prefs == self.workspace.preferences {
            return;
        }
        self.workspace.preferences = prefs;
        self.apply_preferences(cx);
        self.invalidate_chrome(cx);
        cx.refresh_windows();
        cx.notify();
    }

    /// The onboarding as a modal over the app: a scrim, and the card
    /// centred on the window. A press on the scrim does nothing; the flow
    /// closes through its own buttons.
    pub(super) fn onboarding_modal(&self, window: &Window) -> Option<AnyElement> {
        let open = self.onboarding.as_ref()?;
        Some(
            crate::modal::window_overlay(
                window,
                crate::modal::overlay("onboarding", open.view.clone(), |_, _| {}),
            )
            .into_any_element(),
        )
    }

    /// Applies what Review listed, and nothing else. A first launch then shows
    /// the chosen projects open in the sidebar, the first one selected with
    /// its files on the right.
    fn finish_onboarding(
        &mut self,
        changes: Vec<Change>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.onboarding.take() else {
            return;
        };
        // Finished later, the user already works somewhere: stay there.
        let first = *open.view.read(cx).mode() == Mode::First && self.order.is_empty();
        let mut added: Vec<String> = Vec::new();
        let mut runs: BTreeMap<String, ProjectRuns> = BTreeMap::new();
        let mut groups: Vec<(String, socode_core::project_scan::SuggestedGroup)> = Vec::new();
        let mut sources: Option<Vec<DataSource>> = None;
        let mut monocode = None;
        let mut tools = Vec::new();
        let mut browsers = Vec::new();
        let mut plugins = Vec::new();
        let mut prefs = self.workspace.preferences.clone();
        for change in changes {
            match change {
                Change::AddProject(path) => {
                    self.workspace.add_project(&path);
                    added.push(path);
                }
                Change::RemoveProject(path) => self.archive_project(&path, window, cx),
                Change::AddAction { project, config } => {
                    let saved = self.workspace.project_runs.get(&project).cloned();
                    runs.entry(project)
                        .or_insert_with(|| saved.unwrap_or_default())
                        .add(*config);
                }
                Change::AddGroup { project, group } => groups.push((project, group)),
                Change::AddDatabase {
                    source, password, ..
                } => {
                    let list = sources
                        .get_or_insert_with(|| DataSourceStore::new(&self.database_dir).load());
                    if let Some(password) = password.filter(|p| !p.is_empty())
                        && let Err(error) =
                            socode_core::db::source::save_password(&source.id, &password)
                    {
                        self.error = Some(format!("A password was not saved: {error}"));
                    }
                    socode_core::db_bridge::forget_source(&source.id);
                    match list.iter_mut().find(|s| s.id == source.id) {
                        Some(known) => *known = *source,
                        None => list.push(*source),
                    }
                }
                // The look was applied as it was picked.
                Change::Mode(_) | Change::Theme { .. } | Change::Scale(_) | Change::Photo(_) => {}
                Change::DefaultAgent(agent) => prefs.default_provider = Some(agent),
                Change::Place { app, to } => prefs.set_sidebar_place(&app, to),
                Change::Layout { to, .. } => to.apply(&mut prefs),
                Change::Notifications(on) => prefs.notifications = on,
                Change::IdleAgents(agents) => prefs.idle_agents = agents,
                Change::IdleTimeout(minutes) => prefs.idle_agent_minutes = minutes,
                Change::ImportMonocode(pick) => monocode = Some(pick),
                Change::ImportBrowser(pick) => browsers.push(pick),
                Change::ImportTool(pick) => tools.push(pick),
                Change::Shortcuts { shortcuts, .. } => {
                    for shortcut in crate::settings::usable_shortcuts(&prefs, &shortcuts) {
                        (prefs.keybindings)
                            .insert(shortcut.command.to_owned(), Some(shortcut.keys));
                    }
                }
                Change::AddCollections {
                    project,
                    collections,
                    environments,
                } => {
                    let added = crate::api::add_files(&project, &collections, &environments);
                    if let Err(error) = added {
                        self.error = Some(format!("API collections were not added: {error}"));
                    }
                    if let Some(api) = self.api.clone() {
                        api.update(cx, |api, cx| api.reload(cx));
                    }
                }
                Change::InstallPlugin(pick) => plugins.push(pick),
            }
        }
        // Groups name their members by the actions' names, new or saved.
        for (project, suggested) in groups {
            let saved = self.workspace.project_runs.get(&project).cloned();
            let project_runs = runs
                .entry(project)
                .or_insert_with(|| saved.unwrap_or_default());
            let mut group = RunGroup::named(&suggested.name);
            for name in &suggested.members {
                if let Some(config) = (project_runs.configs.iter()).find(|c| c.label() == *name) {
                    group.members.push(GroupMember {
                        config: config.id.clone(),
                        label: config.label(),
                        wait: config.ready,
                        ..GroupMember::default()
                    });
                }
            }
            project_runs.add_group(group);
        }
        for (project, project_runs) in runs {
            self.save_project_runs(&project, project_runs, cx);
        }
        if let Some(list) = sources {
            if let Err(error) = DataSourceStore::new(&self.database_dir).save(&list) {
                self.error = Some(format!("Data sources were not saved: {error}"));
            }
            if let Some(database) = self.database.clone() {
                database.update(cx, |view, cx| view.reload_sources(cx));
            }
        }
        prefs.onboarded = true;
        if prefs != self.workspace.preferences {
            self.workspace.preferences = prefs;
            self.apply_preferences(cx);
        }
        // New projects open in the sidebar, with their New session row.
        for path in &added {
            self.workspace.project_rail_expanded.insert(path.clone());
        }
        if first && let Some(project) = added.first().cloned() {
            self.select_project(project, window, cx);
            self.workspace.right_panel_tab = crate::right_panel::RightTab::Files;
            self.workspace.right_panel_open = true;
            self.sync_right_panel(cx);
            self.ensure_project_session(window, cx);
        }
        // The long ones go on behind the open app.
        self.import_sessions(monocode, tools, cx);
        self.import_browser_profiles(browsers, cx);
        for pick in plugins {
            crate::plugin_store::state::install(
                pick.key,
                Some(pick.version),
                Some(pick.fingerprint),
                false,
                cx,
            );
        }
        self.persist(cx);
        self.invalidate_chrome(cx);
        self.update_chat_visibility(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Copies what was picked from MonoCode and the other tools, in the
    /// background and one after the other: MonoCode's conversations can be
    /// the same sessions of an agent, and it knows more of them.
    fn import_sessions(
        &mut self,
        monocode: Option<MonocodePick>,
        tools: Vec<ToolPick>,
        cx: &mut Context<Self>,
    ) {
        if monocode.is_none() && tools.is_empty() {
            return;
        }
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            if let Some(pick) = monocode {
                let store = store.clone();
                let work =
                    (cx.background_executor()).spawn(async move { copy_monocode(&store, pick) });
                let copied = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.tool_copied("MonoCode", "Imported from MonoCode", copied, cx)
                });
            }
            for pick in tools {
                let (store, app) = (store.clone(), pick.app);
                let work =
                    (cx.background_executor()).spawn(async move { copy_tool(&store, &pick) });
                let copied = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.tool_copied(app.name(), app.imported(), copied, cx)
                });
            }
        })
        .detach();
    }

    fn tool_copied(
        &mut self,
        from: &'static str,
        title: &'static str,
        copied: Copied,
        cx: &mut Context<Self>,
    ) {
        for session in copied.sessions {
            if !self.order.contains(&session.id) {
                self.order.push(session.id);
                self.session_summaries.insert(session.id, session);
            }
        }
        if copied.notes > 0
            && let Some(notes) = self.notes.clone()
        {
            notes.update(cx, |notes, cx| notes.refresh(cx));
        }
        if copied.automations > 0
            && let Some(automations) = self.automations.clone()
        {
            automations.update(cx, |automations, cx| automations.refresh(cx));
        }
        let parts: Vec<String> = [
            (copied.new_sessions, "session"),
            (copied.notes, "note"),
            (copied.automations, "automation"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, noun)| format!("{n} {noun}{}", if n == 1 { "" } else { "s" }))
        .collect();
        let brought = crate::onboarding::model::listed(&parts, 3);
        match copied.error {
            Some(error) if parts.is_empty() => {
                self.error = Some(format!("{from} was not brought over: {error}"))
            }
            Some(error) => {
                self.error = Some(format!(
                    "Brought over {brought} from {from}, then stopped: {error}"
                ))
            }
            None if parts.is_empty() => {}
            None => self
                .notification_state
                .chats_imported
                .update(cx, |n, cx| n.show_titled(title, format!("{brought}."), cx)),
        }
        self.invalidate_chrome(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Brings what was picked of each browser profile over, as Settings'
    /// import does, in the background and one after the other: each may ask
    /// for the Keychain.
    fn import_browser_profiles(&mut self, picks: Vec<BrowserPick>, cx: &mut Context<Self>) {
        if picks.is_empty() {
            return;
        }
        let importer = crate::browser::import::importer(cx);
        let root = (self.browser_data_dir())
            .map(|dir| dir.join("Browser"))
            .unwrap_or_else(|| std::env::temp_dir().join("socode-browser"));
        let list = cx.background_executor().spawn({
            let importer = importer.clone();
            async move { importer.discover() }
        });
        cx.spawn(async move |this, cx| {
            let found = list.await;
            for pick in picks {
                let profile = (found.iter())
                    .filter(|b| b.browser == pick.browser)
                    .flat_map(|b| &b.profiles)
                    .find(|p| p.folder == pick.folder)
                    .cloned();
                let Some(profile) = profile else {
                    continue;
                };
                let request = socode_core::browser::import::ImportRequest {
                    profile,
                    cookies: pick.cookies,
                    passwords: pick.passwords,
                    bookmarks: pick.bookmarks,
                    tabs: pick.tabs,
                };
                let source = pick.browser.label();
                let outcome = crate::settings::import_browser_profile(
                    importer.clone(),
                    root.clone(),
                    crate::browser::Profile::Default,
                    request,
                    cx,
                    |_, _| {},
                    (
                        {
                            let this = this.clone();
                            async move |bookmarks: socode_core::browser::import::BookmarkRead,
                                        cx: &mut gpui::AsyncApp| {
                                this.update(cx, |this, cx| {
                                    // Where the cookies go: the first user's
                                    // default profile.
                                    let user =
                                        this.workspace.browse.model.default_user_profile_id();
                                    this.browse_import_bookmarks(Some(user), source, &bookmarks, cx)
                                })
                                .unwrap_or_else(|_| Err("the window closed".into()))
                            }
                        },
                        {
                            let this = this.clone();
                            async move |tabs: Vec<_>, cx: &mut gpui::AsyncApp| {
                                this.update(cx, |this, cx| {
                                    // Where the cookies went: the first user's
                                    // default profile.
                                    let user =
                                        this.workspace.browse.model.default_user_profile_id();
                                    this.browse_import_tabs(Some(user), &tabs, cx)
                                })
                                .unwrap_or_default()
                            }
                        },
                    ),
                )
                .await;
                if let crate::settings::ImportStatus::Failed(error) = outcome {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(format!(
                            "{} ({}) was not brought over: {error}",
                            pick.browser.label(),
                            pick.profile
                        ));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

/// What came over from an app, up to an error.
#[derive(Default)]
struct Copied {
    /// The sessions that were not here before; one started meanwhile is
    /// among them.
    sessions: Vec<Session>,
    new_sessions: usize,
    notes: usize,
    automations: usize,
    error: Option<String>,
}

/// The time sessions are brought over from, in Unix milliseconds.
fn since(all: bool) -> i64 {
    if all {
        return 0;
    }
    socode_core::time::now_ms() as i64 - RECENT_DAYS * 24 * 60 * 60 * 1000
}

/// Copies a tool's sessions and automations, each once: not one an earlier
/// import brought over, nor a session a chat here already goes on with.
fn copy_tool(store: &Database, pick: &ToolPick) -> Copied {
    let mut copied = Copied::default();
    let result = (|| {
        let (here, going_on) = {
            let sessions = locked(store)?.sessions()?;
            let here: HashSet<i64> = sessions.iter().map(|s| s.id).collect();
            let ids: HashSet<String> = (sessions.into_iter())
                .filter_map(|s| s.provider_id)
                .collect();
            (here, ids)
        };
        let since = since(pick.all_sessions).max(0) as u64;
        let wanted = (pick.found.sessions.iter())
            .filter(|s| pick.sessions && s.updated_at >= since && !going_on.contains(&s.id));
        let mut failed = None;
        // One lock per item: the app keeps working meanwhile.
        for session in wanted {
            if locked(store)?.outside_session_known(session)? {
                continue;
            }
            let Some(copy) = socode_core::store::read_outside_session(session) else {
                continue;
            };
            match locked(store)?.add_outside_session(session, copy) {
                Ok(()) => copied.new_sessions += 1,
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }
        if pick.automations && failed.is_none() {
            for automation in &pick.found.automations {
                if locked(store)?.add_outside_automation(automation)? {
                    copied.automations += 1;
                }
            }
        }
        copied.sessions = (locked(store)?.sessions()?.into_iter())
            .filter(|session| !here.contains(&session.id))
            .collect();
        failed.map_or(Ok(()), Err)
    })();
    copied.error = result.err();
    copied
}

fn copy_monocode(store: &Database, pick: MonocodePick) -> Copied {
    match MonocodeSource::installed() {
        Some(path) => copy_monocode_from(store, &path, pick),
        None => Copied::default(),
    }
}

/// Copies each thing once: what an earlier import brought over stays as the
/// user has it now, even deleted.
fn copy_monocode_from(store: &Database, path: &std::path::Path, pick: MonocodePick) -> Copied {
    let mut copied = Copied::default();
    let start = locked(store).and_then(|store| {
        let here: HashSet<i64> = store.sessions()?.iter().map(|s| s.id).collect();
        Ok((store.monocode_copied()?, here))
    });
    let (mut known, here) = match start {
        Ok(start) => start,
        Err(error) => {
            copied.error = Some(error);
            return copied;
        }
    };
    let since = since(pick.all_sessions);
    let result = (|| {
        let source = MonocodeSource::open(path)?;
        // One lock per item: the app keeps working meanwhile.
        if pick.sessions {
            for id in source.sessions(since)? {
                if !known.contains(&id) && locked(store)?.copy_monocode_session(&source, &id)? {
                    copied.new_sessions += 1;
                }
                known.insert(id);
            }
        }
        if pick.notes {
            for id in source.notes()? {
                if !known.contains(&id) && locked(store)?.copy_monocode_note(&source, &id)? {
                    copied.notes += 1;
                }
                known.insert(id);
            }
        }
        if pick.automations {
            for id in source.automations()? {
                if !known.contains(&id) && locked(store)?.copy_monocode_automation(&source, &id)? {
                    copied.automations += 1;
                }
                known.insert(id);
            }
        }
        Ok::<_, String>(())
    })();
    copied.error = result.err();
    let saved = locked(store).and_then(|store| {
        store.save_monocode_copied(&known)?;
        store.sessions()
    });
    match saved {
        Ok(sessions) => {
            copied.sessions = (sessions.into_iter())
                .filter(|session| !here.contains(&session.id))
                .collect()
        }
        Err(error) => copied.error = Some(error),
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::super::project_rail::ProjectRailRow;
    use super::*;
    use crate::onboarding::model::Candidate;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};
    use socode_core::store::Store;

    /// A fresh install: an empty database and the fresh-install state, the
    /// app started in `home`.
    fn fresh(cx: &mut TestAppContext) -> (WindowHandle<Shell>, Database) {
        let store: Database = Arc::new(Mutex::new(
            Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        let saved = Workspace::fresh_install_json();
        let shell_store = store.clone();
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    Shell::new(
                        shell_store,
                        Vec::new(),
                        "/Users/someone".into(),
                        Some(saved),
                        cx,
                    )
                })
            })
            .unwrap()
        });
        cx.refresh().unwrap();
        cx.run_until_parked();
        (window, store)
    }

    fn ticked(path: &str) -> Candidate {
        Candidate {
            path: path.into(),
            name: crate::workspace::project_name(path),
            techs: Vec::new(),
            note: "~/Dev".into(),
            changed: None,
            ticked: true,
            from: Vec::new(),
        }
    }

    fn user_projects(shell: &Shell) -> Vec<String> {
        (shell.workspace.projects.iter())
            .filter(|p| !shell.workspace.is_chats(p))
            .cloned()
            .collect()
    }

    #[gpui::test]
    fn onboard_fresh_install_opens_onboarding_and_lists_no_project(cx: &mut TestAppContext) {
        let (window, store) = fresh(cx);
        window
            .update(cx, |shell, _, cx| {
                let view = shell.onboarding_view().expect("the onboarding is open");
                assert_eq!(*view.read(cx).mode(), Mode::First);
                assert_eq!(view.read(cx).step(), crate::onboarding::Step::Welcome);
                assert!(
                    user_projects(shell).is_empty(),
                    "no folder is listed for the user"
                );
                assert!(shell.order.is_empty() && shell.workspace.active.is_none());
                assert!(!shell.workspace.preferences.onboarded);
            })
            .unwrap();
        // Nothing was created behind it either.
        assert!(locked(&store).unwrap().sessions().unwrap().is_empty());
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("onboarding").is_some());
        assert!(visual.debug_bounds("onboard-start").is_some());
    }

    #[gpui::test]
    fn onboard_existing_install_does_not_open_it(cx: &mut TestAppContext) {
        // A workspace saved before the onboarding existed has no `onboarded`.
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, _| {
                assert!(shell.workspace.preferences.onboarded);
                assert!(shell.onboarding.is_none());
                assert_eq!(
                    user_projects(shell),
                    ["/work/another-project", "/work/monocode"]
                );
            })
            .unwrap();
        // Saved with the key off but with projects: still an existing install.
        let mut state = Workspace::default();
        state.preferences.onboarded = false;
        state.add_project("/work/a");
        let saved = serde_json::to_string(&state).unwrap();
        assert!(!crate::onboarding::first_launch_saved(Some(&saved)));
        let restored = Workspace::restore(Some(&saved), &[], "/work/a");
        assert!(!crate::onboarding::first_launch(&restored, &[]));
        assert!(crate::onboarding::first_launch_saved(Some(
            &Workspace::fresh_install_json()
        )));
    }

    #[gpui::test]
    fn onboard_finishing_with_two_projects_lists_exactly_those_open_with_new_session_rows(
        cx: &mut TestAppContext,
    ) {
        let (window, _) = fresh(cx);
        let (a, b) = ("/work/alpha", "/work/beta");
        window
            .update(cx, |shell, _, cx| {
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| {
                    view.draft.offer(vec![
                        ticked(a),
                        ticked(b),
                        Candidate {
                            ticked: false,
                            ..ticked("/work/gamma")
                        },
                    ]);
                    view.go(crate::onboarding::Step::Review, cx);
                    view.finish(cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.onboarding.is_none());
                assert_eq!(user_projects(shell), [a, b]);
                assert!(shell.workspace.preferences.onboarded);
                for project in [a, b] {
                    assert!(shell.project_rail_expanded(project), "{project} is open");
                    let rows = shell.project_rail_tree_children(project, cx);
                    assert!(
                        matches!(rows.as_slice(), [ProjectRailRow::NewSession { project: p, .. }] if p == project),
                        "{project} shows New session"
                    );
                }
                assert_eq!(shell.workspace.project, a);
                assert!(shell.workspace.right_panel_open);
                assert_eq!(
                    shell.workspace.right_panel_tab,
                    crate::right_panel::RightTab::Files
                );
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("onboarding").is_none());
        assert!(visual.debug_bounds("rail-new-session-0").is_some());
        assert!(visual.debug_bounds("rail-new-session-1").is_some());
    }

    /// The parts of the workspace the onboarding could change.
    fn snapshot(shell: &Shell) -> serde_json::Value {
        let w = &shell.workspace;
        serde_json::json!({
            "projects": w.projects,
            "archived": w.archived_projects,
            "project": w.project,
            "preferences": w.preferences,
            "runs": w.project_runs,
            "modes": w.mode_bar,
            "expanded": w.project_rail_expanded,
            "sources": DataSourceStore::new(&shell.database_dir).load(),
        })
    }

    #[gpui::test]
    fn onboard_rerun_with_no_changes_changes_nothing(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        let mut before = serde_json::Value::Null;
        window
            .update(cx, |shell, _, cx| {
                before = snapshot(shell);
                shell.open_onboarding(Mode::Again, cx);
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| {
                    // Walk every step, then Save.
                    for step in crate::onboarding::Step::ALL {
                        view.go(step, cx);
                    }
                    assert!(view.changes().is_empty(), "{:?}", view.changes());
                    view.finish(cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                assert!(shell.onboarding.is_none());
                assert_eq!(snapshot(shell), before);
            })
            .unwrap();
        // Twice in a row: still nothing.
        window
            .update(cx, |shell, _, cx| {
                shell.open_onboarding(Mode::Again, cx);
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| view.finish(cx));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| assert_eq!(snapshot(shell), before))
            .unwrap();
    }

    #[gpui::test]
    fn onboard_rerun_diff_lists_an_added_project(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.open_onboarding(Mode::Again, cx);
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| {
                    view.draft.offer(vec![ticked("/work/third")]);
                    view.go(crate::onboarding::Step::Review, cx);
                    assert_eq!(view.changes(), [Change::AddProject("/work/third".into())]);
                    assert_eq!(view.changes()[0].line(), "Add project third to the sidebar");
                });
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("onboard-review-projects").is_some());
        assert!(visual.debug_bounds("onboard-finish").is_some());
        window
            .update(visual, |shell, _, cx| {
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| view.finish(cx));
            })
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(
                    user_projects(shell),
                    ["/work/another-project", "/work/monocode", "/work/third"]
                );
                assert!(
                    shell
                        .workspace
                        .project_rail_expanded
                        .contains("/work/third")
                );
                // A re-run does not move the user elsewhere.
                assert_eq!(shell.workspace.project, "/work/monocode");
            })
            .unwrap();
    }

    #[gpui::test]
    fn onboard_discard_puts_the_look_back(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        let mut theme = String::new();
        let view = window
            .update(cx, |shell, _, cx| {
                theme = shell.workspace.preferences.workspace_theme.clone();
                shell.open_onboarding(Mode::Again, cx);
                shell.onboarding_view().unwrap()
            })
            .unwrap();
        view.update(cx, |view, cx| {
            view.draft.appearance.theme = "moss".into();
            view.draft.appearance.scale = 110;
            view.look_changed(cx);
        });
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                // Applied live.
                assert_eq!(shell.workspace.preferences.workspace_theme, "moss");
                assert_eq!(shell.workspace.preferences.ui_scale, 110);
            })
            .unwrap();
        view.update(cx, |view, cx| view.leave(cx));
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                assert!(shell.onboarding.is_none());
                assert_eq!(shell.workspace.preferences.workspace_theme, theme);
                assert_eq!(shell.workspace.preferences.ui_scale, 100);
            })
            .unwrap();
    }

    /// "Set up later" keeps the choices: the next opening goes on with them,
    /// over what was changed in the app meanwhile.
    #[gpui::test]
    fn onboard_left_for_later_goes_on_with_its_choices(cx: &mut TestAppContext) {
        let (window, _) = fresh(cx);
        let theme = |shell: &Shell| shell.workspace.preferences.workspace_theme.clone();
        let mut before = String::new();
        window
            .update(cx, |shell, _, cx| {
                before = theme(shell);
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| {
                    view.draft.offer(vec![ticked("/work/alpha")]);
                    view.draft.appearance.theme = "moss".into();
                    view.look_changed(cx);
                    view.go(crate::onboarding::Step::Agents, cx);
                    view.leave(cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.onboarding.is_none());
                assert_eq!(theme(shell), before, "nothing was applied");
                assert!(user_projects(shell).is_empty());
                assert!(shell.workspace.preferences.onboarded, "it does not reopen");
                // Meanwhile the user adds a project and sets the idle limit.
                shell.workspace.add_project("/work/own");
                shell.workspace.preferences.idle_agents = 3;
                shell.open_onboarding(Mode::Again, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(theme(shell), "moss", "its look is back");
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| {
                    assert_eq!(view.step(), crate::onboarding::Step::Agents);
                    assert_eq!(view.draft.idle_agents, 3);
                    assert!(
                        view.changes()
                            .contains(&Change::AddProject("/work/alpha".into()))
                    );
                    view.finish(cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                assert_eq!(user_projects(shell), ["/work/own", "/work/alpha"]);
                assert_eq!(theme(shell), "moss");
                assert_eq!(shell.workspace.preferences.idle_agents, 3);
            })
            .unwrap();
    }

    #[gpui::test]
    fn onboard_project_setup_saves_ticked_actions_and_their_group(cx: &mut TestAppContext) {
        use socode_core::project_scan::{Scan, SuggestedGroup, Suggestion, Technology};
        let (window, _, _) = super::super::tests::window(cx);
        let project = "/work/monocode";
        let suggestion = |name: &str, command: &str, sure: bool| Suggestion {
            name: name.into(),
            icon: "play".into(),
            command: command.into(),
            folder: "backend".into(),
            sure,
            ready: socode_core::code::run::Wait::Port(8000),
            ..Suggestion::default()
        };
        window
            .update(cx, |shell, _, cx| {
                shell.open_onboarding(Mode::Project(project.into()), cx);
                let view = shell.onboarding_view().unwrap();
                view.update(cx, |view, cx| {
                    view.set_scan(
                        project,
                        Scan {
                            technologies: vec![Technology {
                                id: "django".into(),
                                name: "Django".into(),
                                icon: "django".into(),
                                folder: "backend".into(),
                                suggestions: vec![
                                    suggestion("Backend", "$PYTHON manage.py runserver", true),
                                    suggestion("Migrate", "$PYTHON manage.py migrate", false),
                                ],
                                ..Technology::default()
                            }],
                            groups: vec![SuggestedGroup {
                                name: "Full stack".into(),
                                members: vec!["Backend".into()],
                            }],
                            databases: Vec::new(),
                        },
                        cx,
                    );
                    // A re-run ticks nothing new by itself.
                    assert!(view.changes().is_empty(), "{:?}", view.changes());
                    let setup = view.draft.setups.get_mut(project).unwrap();
                    setup.techs[0].actions[0].ticked = true;
                    setup.groups[0].ticked = true;
                    assert_eq!(view.changes().len(), 2, "{:?}", view.changes());
                    view.finish(cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                let runs = &shell.workspace.project_runs[project];
                assert_eq!(runs.configs.len(), 1);
                let config = &runs.configs[0];
                assert_eq!(config.name, "Backend");
                assert_eq!(config.cwd, "backend");
                assert!(config.shell);
                assert_eq!(config.icon, "play");
                assert_eq!(runs.groups.len(), 1);
                assert_eq!(runs.groups[0].members[0].config, config.id);
                assert_eq!(
                    runs.groups[0].members[0].wait,
                    socode_core::code::run::Wait::Port(8000)
                );
            })
            .unwrap();
    }

    /// A tool's session is copied once, by whichever app names it.
    #[test]
    fn onboard_a_tools_sessions_are_copied_once() {
        use crate::onboarding::migrate::App;
        use socode_core::migrate::{Found, OutsideSession, Reader, Tool};
        let folder = tempfile::tempdir().unwrap();
        let id = "11111111-1111-4111-8111-111111111111";
        let file = folder.path().join(format!("{id}.jsonl"));
        let line = |kind: &str, uuid: &str, content: serde_json::Value| {
            serde_json::json!({
                "type": kind, "uuid": uuid, "sessionId": id, "cwd": "/work/blog",
                "timestamp": "2026-12-30T10:00:00Z",
                "message": {"role": kind, "content": content},
            })
            .to_string()
        };
        let text = [
            line("user", "a", "Fix the header".into()),
            line(
                "assistant",
                "b",
                serde_json::json!([{"type": "text", "text": "Done."}]),
            ),
        ];
        std::fs::write(&file, text.join("\n")).unwrap();
        let session = OutsideSession {
            reader: Reader::Provider,
            kind: socode_core::provider::Kind::Claude,
            id: id.into(),
            file,
            folder: "/work/blog".into(),
            project: "/work/blog".into(),
            worktree: None,
            title: Some("Header".into()),
            updated_at: 1_000,
        };
        let pick = |app: Tool, all_sessions: bool| ToolPick {
            app: App::Tool(app),
            found: Arc::new(Found {
                sessions: vec![session.clone()],
                ..Found::default()
            }),
            sessions: true,
            all_sessions,
            automations: false,
        };
        let store: Database = Arc::new(Mutex::new(
            Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        // Older than the last 30 days.
        let none = copy_tool(&store, &pick(Tool::ClaudeCode, false));
        assert!(none.error.is_none() && none.sessions.is_empty());
        let copied = copy_tool(&store, &pick(Tool::ClaudeCode, true));
        assert!(copied.error.is_none(), "{:?}", copied.error);
        assert_eq!(copied.new_sessions, 1);
        assert_eq!(copied.sessions[0].title, "Header");
        let again = copy_tool(&store, &pick(Tool::Orca, true));
        assert_eq!((again.new_sessions, again.sessions.len()), (0, 0));
    }
}
