//! The three application destinations share one navigation and focus boundary.
use super::panel_places::{ToolHost, app_from_key, view_key};
use super::tab_router::OpenIn;
use super::*;
use crate::{automations, inbox, notes};

pub(super) use crate::workspace::AppView;

impl Shell {
    /// The app view in the focused pane.
    pub(super) fn active_app_view(&self) -> Option<AppView> {
        match self.focused_view()? {
            TitleTab::App(view) | TitleTab::ProjectApp { view, .. } => Some(*view),
            _ => None,
        }
    }

    /// Whether an app view's pane has focus.
    pub(super) fn app_view_open(&self) -> bool {
        self.active_app_view().is_some()
    }

    pub(super) fn app_view_label(&self) -> Option<&'static str> {
        self.active_app_view().map(AppView::label)
    }

    /// Reads how many notes the store holds for the sidebar's Notes row.
    pub(super) fn load_note_count(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.list_notes().map(|notes| notes.len()) });
        cx.spawn(async move |this, cx| {
            let Ok(count) = work.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.note_count != Some(count) {
                    this.note_count = Some(count);
                    this.notify_sidebar(cx);
                }
            });
        })
        .detach();
    }

    /// Notes saves what it holds whenever its pane loses focus or closes.
    /// The Sprint board's tab slows its polling once it is out of sight.
    pub(super) fn leave_app_views(&mut self, cx: &mut Context<Self>) {
        if self.active_app_view() == Some(AppView::Notes)
            && let Some(notes) = &self.notes
        {
            notes.update(cx, |notes, cx| notes.flush(cx));
        }
        if self.active_app_view() == Some(AppView::Sprint)
            && self.workspace.mode != crate::modes::AppMode::Sprint
        {
            self.left_sprint_mode(cx);
        }
        self.invalidate_chrome(cx);
    }

    /// Close the focused app view's tab; its group's next tab takes over.
    pub(super) fn close_app_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active_app_view() {
            self.close_view_tab(&TitleTab::App(view), window, cx);
        }
    }

    fn prepare_app_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_preview(cx);
        self.close_menu(cx);
        if self.settings_in_front() {
            self.close_settings(window, cx);
        }
        self.navigation_revision += 1;
        self.pending_composer_focus = None;
    }

    /// Whether the app was moved out of the sidebar. It is then in the panel
    /// or the left column and nowhere else, so it opens there.
    pub(super) fn app_moved(&self, view: AppView, cx: &App) -> bool {
        self.sections_movable(cx)
            && view_key(view).is_some_and(|key| {
                self.active_extra_keys(cx).contains(&key)
                    && self.workspace.panel_places.host_of(key) != ToolHost::Sidebar
            })
    }

    /// The app the panel or the left column has in front, while it is drawn.
    pub(super) fn drawn_app(&self, host: ToolHost, cx: &App) -> Option<AppView> {
        app_from_key(self.drawn_item(host, cx)?.key())
    }

    /// Readies the apps drawn beside the workspace when one came to the front
    /// or the project changed, as focusing their tab does. Notes saves when
    /// it leaves.
    pub(super) fn settle_moved_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drawn = [ToolHost::Panel, ToolHost::Column].map(|host| self.drawn_app(host, cx));
        let project = self.workspace.project.clone();
        if self.drawn_apps.0 == drawn && self.drawn_apps.1 == project {
            return;
        }
        let same_project = self.drawn_apps.1 == project;
        let before = self.drawn_apps.0;
        if before.contains(&Some(AppView::Notes))
            && !(same_project && drawn.contains(&Some(AppView::Notes)))
            && let Some(notes) = self.notes.clone()
        {
            notes.update(cx, |notes, cx| notes.flush(cx));
        }
        for view in drawn.into_iter().flatten() {
            if !same_project || !before.contains(&Some(view)) {
                self.ready_app_view(view, window, cx);
            }
        }
        // Automations waits for its service: look again on the next frame.
        if (drawn.into_iter().flatten()).all(|view| self.app_view_handle(view).is_some()) {
            self.drawn_apps = (drawn, project);
        }
    }

    /// An app's page filling the panel or the left column.
    pub(super) fn moved_app_body(&self, view: AppView) -> AnyElement {
        div()
            .debug_selector(move || format!("moved-app-{}", view.label()))
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .overflow_hidden()
            .children(self.app_view_element(view))
            .into_any_element()
    }

    /// The keyboard goes to an app beside the workspace.
    pub(super) fn focus_moved_app(
        &mut self,
        view: AppView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ensure_app_entity(view, window, cx)
            && let Some(focus) = self.app_focus_handle(view, cx)
        {
            window.focus(&focus, cx);
        }
    }

    /// Whether an app has something new, for a dot on its icon.
    pub(super) fn app_unread(&self, view: AppView, cx: &App) -> bool {
        view == AppView::Inbox
            && (self.inbox.as_ref()).is_some_and(|inbox| inbox.read(cx).unread_count() > 0)
    }

    /// Escape in an app: its tab closes, or one beside the workspace stays and
    /// hands the keyboard back to the chat.
    fn leave_app_view(&mut self, view: AppView, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_moved(view, cx) {
            return self.focus_active(window, cx);
        }
        let view = TitleTab::App(view);
        match self.workspace.detached_view(&view) {
            Some(pane) => self.close_detached_tab(pane, window, cx),
            None => self.close_view_tab(&view, window, cx),
        }
    }

    /// Open `view` as a tab of the current scope (one per scope), or where it
    /// was moved to.
    fn show_app_view(&mut self, view: AppView, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_moved(view, cx)
            && let Some(key) = view_key(view)
        {
            let tab = crate::right_panel::RightTab::Extra(crate::right_panel::ExtraTab(key));
            self.open_tool(tab, true, window, cx);
            return;
        }
        self.open_view_tab(TitleTab::App(view), OpenIn::default(), window, cx);
    }

    /// Open any app view, as the sidebar, rail and menus do.
    pub(super) fn open_app(&mut self, view: AppView, window: &mut Window, cx: &mut Context<Self>) {
        match view {
            AppView::Inbox => self.open_inbox(window, cx),
            AppView::Notes => self.open_notes(window, cx),
            AppView::Automations => self.open_automations(window, cx),
            AppView::Database => self.open_database(window, cx),
            AppView::Api => self.open_api(window, cx),
            AppView::Redis => self.open_redis(window, cx),
            AppView::Sprint => self.open_sprint_tab(window, cx),
            AppView::Plugins => self.open_plugins(window, cx),
        }
    }

    /// Make `view`'s entity if need be, without refreshing it. False when
    /// it cannot be made yet (Automations before its service is up).
    pub(super) fn ensure_app_entity(
        &mut self,
        view: AppView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match view {
            AppView::Notes => {
                if self.notes.is_none() {
                    self.make_notes(window, cx);
                    self.ready_notes(cx);
                }
            }
            AppView::Inbox => self.ensure_background_inbox(window, cx),
            AppView::Automations => {
                if self.automations.is_none() {
                    let Some(service) = self.automation_state.service.clone() else {
                        self.initialize_automations(cx);
                        return false;
                    };
                    self.make_automations(service, window, cx);
                    self.ready_automations(cx);
                }
            }
            AppView::Database => {
                self.ensure_database(window, cx);
            }
            AppView::Api => {
                self.ensure_api(cx);
            }
            AppView::Redis => {
                self.ensure_redis(cx);
            }
            AppView::Sprint => {
                self.ensure_sprint_board(window, cx);
            }
            AppView::Plugins => {
                self.ensure_plugins(cx);
            }
        }
        true
    }

    /// The Database or API view of detached tab `pane`, ready for the tab's
    /// own project, which the main window may not be showing.
    pub(super) fn ready_detached_view(
        &mut self,
        pane: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project =
            (self.view_pane_project(pane)).unwrap_or_else(|| self.workspace.project.clone());
        match self.workspace.view_panes.get(&pane) {
            Some(TitleTab::App(AppView::Database)) => self.ready_database(project, window, cx),
            Some(TitleTab::App(AppView::Api)) => self.ready_api(project, cx),
            _ => {}
        }
    }

    /// Runs `f` with the window that shows `view`: a detached one once it
    /// has come forward and given its tab the keyboard, else `window`.
    pub(super) fn in_view_window(
        &mut self,
        view: AppView,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let host = (self.workspace.detached_view(&TitleTab::App(view)))
            .and_then(|pane| self.workspace.window_of(pane))
            .and_then(|id| self.detached.open.get(&id))
            .map(|host| host.handle);
        let Some(host) = host else {
            return f(self, window, cx);
        };
        let shell = cx.entity();
        // Twice, to run after the sync that opening the view has queued.
        cx.defer(move |cx| {
            cx.defer(move |cx| {
                let _ = host.update(cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| f(shell, window, cx))
                });
            })
        });
    }

    /// Make `view` ready for the current scope: made, given the project
    /// and refreshed.
    pub(super) fn ready_app_view(
        &mut self,
        view: AppView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_app_entity(view, window, cx) {
            return;
        }
        match view {
            AppView::Notes => self.ready_notes(cx),
            AppView::Inbox => {
                if let Some(inbox) = &self.inbox {
                    inbox.update(cx, |inbox, cx| inbox.refresh(cx));
                }
            }
            AppView::Automations => self.ready_automations(cx),
            AppView::Database => self.ready_database(self.workspace.project.clone(), window, cx),
            AppView::Api => self.ready_api(self.workspace.project.clone(), cx),
            AppView::Redis => self.ready_redis(cx),
            AppView::Sprint => {
                self.sync_sprint_board(window, cx);
            }
            // It follows the store by itself.
            AppView::Plugins => {}
        }
    }

    /// `view`'s entity as an element, once it is made.
    pub(super) fn app_view_element(&self, view: AppView) -> Option<AnyElement> {
        match view {
            AppView::Notes => self.notes.clone().map(IntoElement::into_any_element),
            AppView::Inbox => self.inbox.clone().map(IntoElement::into_any_element),
            AppView::Automations => self.automations.clone().map(IntoElement::into_any_element),
            AppView::Database => self.database.clone().map(IntoElement::into_any_element),
            AppView::Api => self.api.clone().map(IntoElement::into_any_element),
            AppView::Redis => self.redis.clone().map(IntoElement::into_any_element),
            AppView::Sprint => {
                (self.sprint_board.as_ref()).map(|mode| mode.view.clone().into_any_element())
            }
            AppView::Plugins => self.plugins.clone().map(IntoElement::into_any_element),
        }
    }

    /// An app view's entity, when it has been made.
    pub(super) fn app_view_handle(&self, view: AppView) -> Option<gpui::AnyView> {
        match view {
            AppView::Notes => self.notes.clone().map(Into::into),
            AppView::Inbox => self.inbox.clone().map(Into::into),
            AppView::Automations => self.automations.clone().map(Into::into),
            AppView::Database => self.database.clone().map(Into::into),
            AppView::Api => self.api.clone().map(Into::into),
            AppView::Redis => self.redis.clone().map(Into::into),
            AppView::Sprint => (self.sprint_board.as_ref()).map(|mode| mode.view.clone().into()),
            AppView::Plugins => self.plugins.clone().map(Into::into),
        }
    }

    /// The focused app view (or Search page) takes the keyboard. False when
    /// no view pane has focus.
    pub(super) fn focus_app_view(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(pane) = self.workspace.active
            && self.workspace.view_panes.get(&pane) == Some(&TitleTab::Search)
        {
            if let Some(open) = self.search_panes.get(&pane) {
                window.focus(&open.view.focus_handle(cx), cx);
            }
            return true;
        }
        let Some(view) = self.active_app_view() else {
            return false;
        };
        let focus = self.app_focus_handle(view, cx);
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        true
    }

    fn app_focus_handle(&self, view: AppView, cx: &App) -> Option<FocusHandle> {
        match view {
            AppView::Notes => self.notes.as_ref().map(|view| view.focus_handle(cx)),
            AppView::Inbox => self.inbox.as_ref().map(|view| view.focus_handle(cx)),
            AppView::Automations => self.automations.as_ref().map(|view| view.focus_handle(cx)),
            AppView::Database => self.database.as_ref().map(|view| view.focus_handle(cx)),
            AppView::Api => self.api.as_ref().map(|view| view.focus_handle(cx)),
            AppView::Redis => self.redis.as_ref().map(|view| view.focus_handle(cx)),
            AppView::Sprint => (self.sprint_board.as_ref()).map(|mode| mode.view.focus_handle(cx)),
            AppView::Plugins => self.plugins.as_ref().map(|view| view.focus_handle(cx)),
        }
    }

    /// The Plugins screen, made if need be, without showing it.
    pub(super) fn ensure_plugins(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<crate::plugin_store::PluginsView> {
        (self.plugins)
            .get_or_insert_with(|| cx.new(crate::plugin_store::PluginsView::new))
            .clone()
    }

    pub(super) fn open_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ensure_plugins(cx);
        self.show_app_view(AppView::Plugins, window, cx);
    }

    /// Opens the plugins on this Mac, as Settings → Plugins does.
    pub(super) fn open_installed_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_plugins(window, cx);
        self.ensure_plugins(cx)
            .update(cx, |view, cx| view.show_installed(cx));
    }

    /// Opens the Plugins screen and runs `then` on it.
    pub(crate) fn in_plugins(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(
            &mut crate::plugin_store::PluginsView,
            &mut Context<crate::plugin_store::PluginsView>,
        ),
    ) {
        self.open_plugins(window, cx);
        self.ensure_plugins(cx).update(cx, then);
    }

    /// Opens the page a `socode://plugins/…` link names.
    pub(super) fn follow_plugin_link(
        &mut self,
        link: crate::plugin_store::links::Link,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_plugins(window, cx);
        self.ensure_plugins(cx)
            .update(cx, |view, cx| view.follow(link, cx));
    }

    fn make_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| notes::Notes::new(self.store.clone(), cx));
        self.app_view_events.push(cx.subscribe_in(
            &view,
            window,
            |this, _, event: &notes::Event, window, cx| match event {
                notes::Event::Close => this.leave_app_view(AppView::Notes, window, cx),
                notes::Event::OpenSource(id) => this.open(*id, window, cx),
                notes::Event::AddToChat(note) => this.note_to_chat(note.clone(), window, cx),
                notes::Event::OpenSprintBoard(note) => {
                    this.open_monday_note_board(note, window, cx)
                }
                notes::Event::StartCard { item_id, board_id } => {
                    this.start_sprint_card(item_id.clone(), board_id.clone(), window, cx)
                }
            },
        ));
        self.app_view_events
            .push(cx.observe(&view, |this, notes, cx| {
                if let Some(count) = notes.read(cx).count()
                    && this.note_count != Some(count)
                {
                    this.note_count = Some(count);
                    this.notify_sidebar(cx);
                }
            }));
        self.notes = Some(view);
    }

    fn ready_notes(&mut self, cx: &mut Context<Self>) {
        if let Some(notes) = &self.notes {
            let cwd = self.workspace.project.clone();
            let projects = self.workspace.projects.clone();
            let scope = self.project_app_scope(AppView::Notes).then(|| cwd.clone());
            notes.update(cx, |notes, cx| {
                notes.set_appearances(self.workspace.project_appearance.clone(), cx);
                notes.set_context(cwd, projects, cx);
                notes.set_scope(scope, cx);
                notes.refresh(cx);
            });
        }
    }

    pub(super) fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ready_app_view(AppView::Notes, window, cx);
        self.show_app_view(AppView::Notes, window, cx);
    }

    pub(super) fn open_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ensure_background_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| inbox.refresh(cx));
        }
        self.show_app_view(AppView::Inbox, window, cx);
    }

    /// Open the Inbox with `pr` selected.
    pub(super) fn reveal_pull_request(
        &mut self,
        pr: inbox::RevealPr,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| inbox.reveal_pull_request(pr, cx));
        }
    }

    pub(super) fn ensure_background_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inbox.is_none() {
            let projects = self.workspace.projects.iter().map(Into::into).collect();
            let cwd = self.workspace.project.clone().into();
            let view = cx.new(|cx| inbox::Inbox::new(self.store.clone(), projects, cwd, cx));
            self.app_view_events.push(cx.subscribe_in(
                &view,
                window,
                |this, _, event: &inbox::Event, window, cx| match event {
                    inbox::Event::Close => this.leave_app_view(AppView::Inbox, window, cx),
                    inbox::Event::OpenSession(id) => this.open(*id, window, cx),
                    inbox::Event::StartSession { item, prompt } => {
                        this.start_inbox_session(item.as_ref().clone(), prompt.clone(), cx);
                    }
                    inbox::Event::StartCard(item) => {
                        this.start_card_from_inbox(item, window, cx);
                    }
                    inbox::Event::ShowOnSprintBoard(item) => {
                        let id = if item.number > 0 {
                            item.number.to_string()
                        } else {
                            item.id.clone()
                        };
                        this.show_card_on_sprint_board(id, window, cx);
                    }
                    inbox::Event::CheckoutPr(item) => {
                        this.checkout_pr(item.as_ref().clone(), cx);
                    }
                    inbox::Event::ResolveConflicts { item, base } => {
                        this.resolve_pr_conflicts(item.as_ref().clone(), base.clone(), window, cx);
                    }
                    inbox::Event::ItemsChanged(items) => {
                        this.inbox_automation_events(items.clone(), cx)
                    }
                },
            ));
            self.app_view_events
                .push(cx.observe(&view, |this, inbox, cx| {
                    if let Some(automations) = &this.automations {
                        let connections = inbox
                            .read(cx)
                            .connection_statuses()
                            .into_iter()
                            .map(|(provider, (connected, _))| (provider, connected))
                            .collect();
                        automations
                            .update(cx, |view, cx| view.set_trigger_connections(connections, cx));
                    }
                    this.invalidate_chrome(cx);
                    this.sync_settings(cx);
                    cx.notify();
                }));
            self.inbox = Some(view);
        }
        if let Some(inbox) = &self.inbox {
            let projects = self.workspace.projects.iter().map(Into::into).collect();
            let cwd = self.workspace.project.clone().into();
            inbox.update(cx, |inbox, cx| {
                inbox.set_appearances(self.workspace.project_appearance.clone(), cx);
                inbox.set_context(projects, cwd, cx);
            });
        }
    }

    pub(super) fn open_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.automation_state.service.is_none() {
            self.automation_state.open_requested = Some(self.navigation_revision);
            self.initialize_automations(cx);
            return;
        }
        self.prepare_app_view(window, cx);
        self.ready_app_view(AppView::Automations, window, cx);
        self.show_app_view(AppView::Automations, window, cx);
    }

    fn make_automations(
        &mut self,
        service: super::automation_runs::ServiceHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.workspace.project.clone();
        let projects = self.workspace.projects.clone();
        let view = cx.new(|cx| automations::Automations::new(service, cwd, projects, cx));
        view.update(cx, |view, cx| view.set_database(self.store.clone(), cx));
        self.app_view_events.push(cx.subscribe_in(
            &view,
            window,
            |this, _, event: &automations::Event, window, cx| match event {
                automations::Event::Close => this.leave_app_view(AppView::Automations, window, cx),
                automations::Event::Launch(run) => {
                    this.launch_automation(run.as_ref().clone(), true, cx)
                }
                automations::Event::OpenSession(id) => {
                    let native = locked(&this.store)
                        .ok()
                        .and_then(|store| store.resolve_existing_session_id(id));
                    if let Some(id) = native {
                        this.open(id, window, cx);
                    }
                }
            },
        ));
        self.automations = Some(view);
    }

    fn ready_automations(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &self.automations {
            let cwd = self.workspace.project.clone();
            let projects = self.workspace.projects.clone();
            view.update(cx, |view, cx| {
                view.set_appearances(self.workspace.project_appearance.clone(), cx);
                let connections = self
                    .inbox
                    .as_ref()
                    .map(|inbox| inbox.read(cx).connection_statuses())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(provider, (connected, _))| (provider, connected))
                    .collect();
                view.set_trigger_connections(connections, cx);
                view.set_context(cwd, projects, cx);
                view.refresh(cx);
            });
        }
    }

    /// The Database view, made if need be, without showing it.
    pub(super) fn ensure_database(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::database::DatabaseView> {
        if let Some(view) = &self.database {
            return view.clone();
        }
        let dir = self.database_dir.clone();
        let view = cx.new(|cx| crate::database::DatabaseView::new(dir, cx));
        self.app_view_events.push(cx.subscribe_in(
            &view,
            window,
            |this, _, event: &crate::database::Event, window, cx| match event {
                crate::database::Event::Close => this.leave_app_view(AppView::Database, window, cx),
            },
        ));
        // The view notifies often; only a new title redraws the strips.
        self.app_view_events.push(cx.observe(&view, |this, _, cx| {
            let titles: Vec<_> = (this.workspace.view_panes.iter())
                .filter(|(_, view)| **view == TitleTab::App(AppView::Database))
                .map(|(pane, _)| this.database_tab_title(*pane, cx))
                .collect();
            if this.database_titles != titles {
                this.database_titles = titles;
                this.invalidate_chrome(cx);
                this.schedule_detached_sync(cx);
                cx.notify();
            }
        }));
        self.database = Some(view.clone());
        view
    }

    /// A Database tab is named after the data source its project shows.
    pub(super) fn database_tab_title(&self, pane: i64, cx: &App) -> Option<String> {
        let scope = self.project_app_scope(AppView::Database).then(|| {
            (self.view_pane_project(pane)).unwrap_or_else(|| self.workspace.project.clone())
        });
        self.database
            .as_ref()?
            .read(cx)
            .view_title(scope.as_deref())
    }

    /// Database tabs kept from the last run are named before they are opened.
    pub(super) fn name_restored_database_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = (self.workspace.view_panes.values())
            .any(|view| *view == TitleTab::App(AppView::Database));
        if open {
            self.ensure_database(window, cx);
            self.schedule_detached_sync(cx);
        }
    }

    pub(super) fn open_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ready_app_view(AppView::Database, window, cx);
        self.show_app_view(AppView::Database, window, cx);
    }

    fn ready_database(&mut self, project: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.ensure_database(window, cx);
        let scope = (self.project_app_scope(AppView::Database)).then_some(project);
        let projects = self.workspace.projects.clone();
        view.update(cx, |view, cx| view.set_scope(scope, projects, cx));
    }

    /// The API view, made if need be, without showing it.
    pub(super) fn ensure_api(&mut self, cx: &mut Context<Self>) -> Entity<crate::api::ApiView> {
        if let Some(view) = &self.api {
            return view.clone();
        }
        let dir = self.api_state_dir.clone();
        let view = cx.new(|cx| crate::api::ApiView::new(dir, cx));
        self.app_view_events.push(
            cx.subscribe(
                &view,
                |this, _, event: &crate::api::Event, cx| match event {
                    crate::api::Event::AskAgent {
                        project,
                        title,
                        prompt,
                    } => {
                        let api = TitleTab::App(AppView::Api);
                        if this.workspace.detached_view(&api).is_some() {
                            this.main_comes_forward(cx);
                        }
                        this.start_api_chat(project.clone(), title.clone(), prompt.clone(), cx)
                    }
                },
            ),
        );
        self.api = Some(view.clone());
        view
    }

    /// Opens the API view and adds the cURL command to the project's collection.
    pub(super) fn send_curl_to_api(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_api(window, cx);
        self.in_view_window(AppView::Api, window, cx, move |shell, window, cx| {
            if let Some(view) = shell.api.clone() {
                view.update(cx, |view, cx| {
                    view.import_curl_request(&command, window, cx)
                });
            }
        });
    }

    /// A new chat in `project` with `prompt` in its composer, not yet sent.
    fn start_api_chat(
        &mut self,
        project: String,
        title: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let choice = self.new_chat_choice(&project);
        let kind = choice.kind;
        let settings = socode_core::agent::Settings {
            model: choice.model,
            effort: crate::conversation::preferred_effort(kind.id(), cx),
            access: self
                .workspace
                .preferences
                .default_access
                .as_deref()
                .map(socode_core::agent::AccessMode::from_id)
                .unwrap_or_default(),
            account: crate::accounts::get(cx)
                .map(|accounts| accounts.read(cx).selected(kind, &project))
                .unwrap_or_default(),
            ..Default::default()
        };
        let store = self.store.clone();
        self.navigation_revision += 1;
        let revision = self.navigation_revision;
        let work = cx.background_executor().spawn(async move {
            if !std::path::Path::new(&project).is_dir() {
                return Err("Choose a project folder first".to_owned());
            }
            let store = locked(&store)?;
            let mut summary = store.create(kind.id(), &project)?;
            store.title(summary.id, &title)?;
            summary.title = title;
            store.save_agent_settings(summary.id, &settings)?;
            Ok::<_, String>((summary, settings, prompt))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((summary, settings, prompt)) => {
                    let id = summary.id;
                    this.draft_sessions.insert(id);
                    this.add(summary, cx);
                    this.sessions[&id].update(cx, |view, cx| {
                        view.install_transfer(settings, Some(prompt), cx)
                    });
                    if this.navigation_revision == revision {
                        this.activate_session(id, window, cx);
                    }
                    this.persist(cx);
                }
                Err(error) => {
                    this.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn open_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ready_app_view(AppView::Api, window, cx);
        self.show_app_view(AppView::Api, window, cx);
    }

    /// The Redis view, made if need be, without showing it. It shares the
    /// Database view's data sources.
    pub(super) fn ensure_redis(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<crate::redis_view::RedisView> {
        if let Some(view) = &self.redis {
            return view.clone();
        }
        let dir = self.database_dir.clone();
        let view = cx.new(|cx| crate::redis_view::RedisView::new(dir, cx));
        self.app_view_events.push(cx.subscribe(
            &view,
            |this, _, event: &crate::redis_view::Event, cx| match event {
                crate::redis_view::Event::SourcesChanged => {
                    if let Some(database) = this.database.clone() {
                        database.update(cx, |view, cx| view.reload_sources(cx));
                    }
                }
            },
        ));
        self.redis = Some(view.clone());
        view
    }

    pub(super) fn open_redis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ready_app_view(AppView::Redis, window, cx);
        self.show_app_view(AppView::Redis, window, cx);
    }

    /// The Sprint board as a tab of the current scope (one per project),
    /// the open one shown again. `open_sprint_board` picks between this and
    /// Sprint mode.
    pub(super) fn open_sprint_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ready_app_view(AppView::Sprint, window, cx);
        self.show_app_view(AppView::Sprint, window, cx);
    }

    fn ready_redis(&mut self, cx: &mut Context<Self>) {
        let view = self.ensure_redis(cx);
        let scope =
            (self.project_app_scope(AppView::Redis)).then(|| self.workspace.project.clone());
        let projects = self.workspace.projects.clone();
        view.update(cx, |view, cx| view.set_scope(scope, projects, cx));
    }

    fn ready_api(&mut self, project: String, cx: &mut Context<Self>) {
        let view = self.ensure_api(cx);
        let scope = (self.project_app_scope(AppView::Api)).then(|| project.clone());
        let projects = self.workspace.projects.clone();
        view.update(cx, |view, cx| view.set_scope(scope, projects, project, cx));
    }

    fn note_to_chat(
        &mut self,
        note: socode_core::notes::Note,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = note
            .source_cwd
            .clone()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| self.workspace.project.clone());
        let choice = self.new_chat_choice(&cwd);
        let kind = choice.kind;
        let store = self.store.clone();
        let settings = socode_core::agent::Settings {
            model: choice.model,
            effort: crate::conversation::preferred_effort(kind.id(), cx),
            access: self
                .workspace
                .preferences
                .default_access
                .as_deref()
                .map(socode_core::agent::AccessMode::from_id)
                .unwrap_or_default(),
            account: crate::accounts::get(cx)
                .map(|accounts| accounts.read(cx).selected(kind, &cwd))
                .unwrap_or_default(),
            ..Default::default()
        };
        self.leave_app_views(cx);
        self.navigation_revision += 1;
        let revision = self.navigation_revision;
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            let mut summary = store.create(kind.id(), &cwd)?;
            if !note.title.trim().is_empty() {
                store.title(summary.id, &note.title)?;
                summary.title = note.title.clone();
            }
            store.save_agent_settings(summary.id, &settings)?;
            Ok::<_, String>((summary, settings, note))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((summary, settings, note)) => {
                    let id = summary.id;
                    this.add(summary, cx);
                    this.sessions[&id].update(cx, |view, cx| {
                        view.seed_new_settings(settings, cx);
                        view.input.update(cx, |input, cx| {
                            input.set_text(format!("@note/{} ", note.slug), cx)
                        });
                    });
                    if this.navigation_revision == revision {
                        this.activate_session(id, window, cx);
                    }
                    this.persist(cx);
                }
                Err(error) => {
                    this.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
        self.update_chat_visibility(cx);
        self.focus_active(window, cx);
    }

    fn start_inbox_session(
        &mut self,
        item: socode_core::inbox::Item,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let cwd = if item.project_path.is_empty() {
            self.workspace.project.clone()
        } else {
            item.project_path.clone()
        };
        let choice = self.new_chat_choice(&cwd);
        let kind = choice.kind;
        let settings = socode_core::agent::Settings {
            model: choice.model,
            effort: crate::conversation::preferred_effort(kind.id(), cx),
            access: self
                .workspace
                .preferences
                .default_access
                .as_deref()
                .map(socode_core::agent::AccessMode::from_id)
                .unwrap_or_default(),
            account: crate::accounts::get(cx)
                .map(|accounts| accounts.read(cx).selected(kind, &cwd))
                .unwrap_or_default(),
            ..Default::default()
        };
        let store = self.store.clone();
        self.navigation_revision += 1;
        let revision = self.navigation_revision;
        let work = cx.background_executor().spawn(async move {
            if !std::path::Path::new(&cwd).is_dir() {
                return Err("Choose a project folder before starting work on this item".into());
            }
            let store = locked(&store)?;
            let mut summary = store.create(kind.id(), &cwd)?;
            summary.title = format!("{} · {}", item.reference(), item.title);
            summary.work_item = Some(item.work_item());
            store.title(summary.id, &summary.title)?;
            store.set_work_item(summary.id, summary.work_item.as_ref())?;
            store.save_agent_settings(summary.id, &settings)?;
            Ok::<_, String>((summary, settings, prompt))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((summary, settings, prompt)) => {
                    let id = summary.id;
                    this.add(summary, cx);
                    this.sessions[&id]
                        .update(cx, |view, cx| view.quick_submit(prompt, settings, cx));
                    if this.navigation_revision == revision {
                        this.activate_session(id, window, cx);
                    }
                    this.persist(cx);
                }
                Err(error) => {
                    this.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
