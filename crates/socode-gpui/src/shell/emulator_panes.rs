//! Mobile emulator panes (task.md B6–B8, B15). One emulator per scope
//! (project and worktree: the device is the worktree's), opened by New
//! Mobile Emulator (⌘⌥⇧E) or by an agent's attach. By default it is a tab
//! split right of the conversation, as in Orca, or a tab of the chat's side
//! panel where chats have one (`session_panel.rs`); with the setting
//! "Separate window", or "Move to Separate Window" on the tab, the same
//! view shows in a window of its own and its pane entry stays without a
//! tab. Closing the last one of a worktree tells the hub, which lets the
//! device go after 1.5 s unless a tab comes back (B8, B13).
use super::tab_router::ClosedTab;
use super::*;
use crate::emulator::window::{self as emulator_window, EmulatorWindow};
use crate::emulator::{EmulatorView, EmulatorViewEvent};
use crate::workspace::{EmulatorPane, EmulatorPlacement};
use gpui::WindowHandle;
use socode_core::emulator_bridge;
use socode_emulator::hub_api::EmulatorHubApi;
use std::path::{Path, PathBuf};

/// A pane's view with the subscription that saves its label and device.
pub(super) struct EmulatorViewSlot {
    pub view: Entity<EmulatorView>,
    _changed: Subscription,
}

impl Shell {
    /// The feature is on and some platform can run (F3: off hides the
    /// action, the palette rows and the menu rows).
    pub(super) fn emulator_available(&self, cx: &App) -> bool {
        self.workspace.preferences.mobile_emulator_enabled
            && Self::emulator_hub(cx).is_some_and(|hub| !hub.backends().is_empty())
    }

    /// The worktree whose device pane `pane` shows: its owner session's
    /// working copy, as the agent tools key it.
    pub(super) fn emulator_pane_worktree(&self, pane: i64, cx: &App) -> Option<PathBuf> {
        let owner = self.workspace.emulator_panes.get(&pane)?.owner;
        if !self.session_summaries.contains_key(&owner) {
            return None;
        }
        let folder = self.session_working_copy(owner, cx);
        Some(emulator_bridge::worktree_key(Path::new(folder)))
    }

    /// The emulator pane of `worktree` in this window, if any.
    pub(super) fn emulator_pane_of(&self, worktree: &Path, cx: &App) -> Option<i64> {
        let mut panes: Vec<i64> = self.workspace.emulator_panes.keys().copied().collect();
        panes.sort_unstable_by(|a, b| b.cmp(a));
        panes
            .into_iter()
            .find(|pane| self.emulator_pane_worktree(*pane, cx).as_deref() == Some(worktree))
    }

    fn works_in(&self, id: i64, worktree: &Path, cx: &App) -> bool {
        self.session_summaries.contains_key(&id)
            && emulator_bridge::worktree_key(Path::new(self.session_working_copy(id, cx)))
                == worktree
    }

    /// A session of this window working in `worktree`, preferring the one
    /// in front; never `leaving`, which is being deleted.
    pub(super) fn emulator_owner_in(
        &self,
        worktree: &Path,
        leaving: Option<i64>,
        cx: &App,
    ) -> Option<i64> {
        let in_worktree = |id: i64| Some(id) != leaving && self.works_in(id, worktree, cx);
        (self.terminal_owner().filter(|id| in_worktree(*id)))
            .or_else(|| self.order.iter().copied().find(|id| in_worktree(*id)))
            .or_else(|| {
                let mut ids: Vec<i64> = self.session_summaries.keys().copied().collect();
                ids.sort_unstable();
                ids.into_iter().find(|id| *id > 0 && in_worktree(*id))
            })
    }

    /// The pane's view, made the first time it is needed; it lives as long
    /// as the pane, wherever the pane shows.
    pub(super) fn emulator_view(
        &mut self,
        pane: i64,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EmulatorView>> {
        if let Some(slot) = self.emulator_views.get(&pane) {
            return Some(slot.view.clone());
        }
        let state = self.workspace.emulator_panes.get(&pane)?.clone();
        let worktree = self.emulator_pane_worktree(pane, cx)?;
        let hub = Self::emulator_hub(cx)?;
        hub.tab_shown(&worktree);
        let label = (!state.label.is_empty()).then(|| state.label.clone());
        let view = cx.new(|cx| EmulatorView::new(worktree, hub, state.device.clone(), label, cx));
        view.update(cx, |view, cx| {
            view.set_in_window(state.placement == EmulatorPlacement::Window, cx)
        });
        let changed = cx.subscribe(&view, move |this, view, event: &EmulatorViewEvent, cx| {
            match event {
                EmulatorViewEvent::Changed => {
                    let (device, label) = {
                        let view = view.read(cx);
                        (view.device(), view.device_name())
                    };
                    let label = label.unwrap_or_default();
                    if let Some(pane) = this.workspace.emulator_panes.get_mut(&pane)
                        && (pane.device != device || pane.label != label)
                    {
                        pane.device = device;
                        pane.label = label;
                        this.save_state(cx);
                    }
                    this.invalidate_chrome(cx);
                    cx.notify();
                }
                EmulatorViewEvent::OpenTerminal {
                    cwd,
                    command,
                    title,
                } => {
                    let (cwd, command, title) = (cwd.clone(), command.clone(), title.clone());
                    cx.spawn(async move |this, cx| {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.open_emulator_terminal(pane, &cwd, command, title, window, cx);
                        });
                    })
                    .detach();
                }
                EmulatorViewEvent::MoveToWindow | EmulatorViewEvent::MoveToPane => {
                    let to_window = *event == EmulatorViewEvent::MoveToWindow;
                    // With the window at hand, once this event is over.
                    cx.spawn(async move |this, cx| {
                        let _ = this.update_in(cx, |this, window, cx| {
                            if to_window {
                                this.move_emulator_to_window(pane, true, window, cx);
                            } else {
                                this.move_emulator_to_pane(pane, window, cx);
                            }
                        });
                    })
                    .detach();
                }
            }
        });
        self.emulator_views.insert(
            pane,
            EmulatorViewSlot {
                view: view.clone(),
                _changed: changed,
            },
        );
        Some(view)
    }

    /// L3: a terminal tab in the device's worktree running its log stream,
    /// in the dock of the pane owner's project (it ends with the app, like
    /// a plugin's terminal).
    fn open_emulator_terminal(
        &mut self,
        pane: i64,
        cwd: &Path,
        command: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = self.workspace.emulator_panes.get(&pane).map(|p| p.owner);
        let owner_project = owner
            .filter(|owner| self.session_summaries.contains_key(owner))
            .map(|owner| self.session_metadata(owner, cx).summary.cwd.clone());
        let key = |path: &str| socode_core::files::path_key(path);
        let project = owner_project
            .and_then(|cwd| {
                self.workspace
                    .projects
                    .iter()
                    .find(|p| key(p) == key(&cwd))
                    .cloned()
            })
            .unwrap_or_else(|| self.workspace.project.clone());
        let opened = self.plugin_open_terminal(
            &project,
            cwd.to_string_lossy().into_owned(),
            Vec::new(),
            Some(command),
            Some(title),
            true,
            window,
            cx,
        );
        if let Err(error) = opened {
            log::warn!("emulator: the log stream terminal did not open: {error}");
        }
    }

    /// The tab's label (B11): "Starting…", the device's name, or "Mobile
    /// Emulator".
    pub(super) fn emulator_pane_title(&self, pane: i64, cx: &App) -> Option<String> {
        let state = self.workspace.emulator_panes.get(&pane)?;
        Some(match self.emulator_views.get(&pane) {
            Some(slot) => slot.view.read(cx).title(),
            None if !state.label.is_empty() => state.label.clone(),
            None => crate::emulator::copy::TITLE.to_string(),
        })
    }

    /// The pane's body under its group's strip.
    pub(super) fn emulator_pane_surface(
        &mut self,
        pane: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.emulator_view(pane, cx);
        div()
            .id(("emulator-pane", pane.unsigned_abs() as usize))
            .debug_selector(move || format!("emulator-pane-{pane}"))
            .role(Role::Region)
            .aria_label(crate::emulator::copy::TITLE)
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().min_w_0().children(view))
            .into_any_element()
    }

    /// A new emulator pane entry for `owner`, not yet placed.
    fn create_emulator_pane(
        &mut self,
        owner: i64,
        device: Option<String>,
        placement: EmulatorPlacement,
    ) -> i64 {
        let pane = self.workspace.next_pane_id();
        self.workspace.emulator_panes.insert(
            pane,
            EmulatorPane {
                owner,
                device,
                label: String::new(),
                placement,
            },
        );
        pane
    }

    /// B6: beside the conversation, in the group right of the focused pane
    /// when there is one, else in a new group split to its right. `show`
    /// makes it the group's visible tab. One the user opens from a chat with
    /// a side panel is a tab of that panel.
    fn place_emulator_pane(&mut self, pane: i64, show: bool, cx: &mut Context<Self>) {
        if self.workspace.is_open(pane) {
            return;
        }
        let scope = self.pane_scope(pane, cx);
        if show
            && let Some(scope) = &scope
            && let Some(host) = self.panel_host(scope, OpenIn::default(), cx)
            && self.workspace.add_to_panel(host, pane, true)
        {
            return;
        }
        let tab = scope.and_then(|scope| self.scope_title_tab(&scope, cx));
        let Some(tab) = tab else {
            // The scope's first tab: it becomes one.
            self.workspace.open(pane);
            return;
        };
        let in_tab = |id: &i64| self.workspace.tab_of(*id) == Some(tab);
        let focused =
            (self.workspace.active.filter(in_tab)).unwrap_or_else(|| self.workspace.tab_focus(tab));
        let focused = self.workspace.visible_of(focused).unwrap_or(focused);
        let layout = self.workspace.layout(tab);
        match layout.neighbor(focused, Edge::Right) {
            Some(right) => {
                let right = self.workspace.visible_of(right).unwrap_or(right);
                self.workspace
                    .add_to_group(pane, right, Some(usize::MAX), show);
            }
            None => {
                let before = self.active_leaves();
                self.workspace.place(pane, focused, Edge::Right);
                self.begin_pane_motion(before, cx);
            }
        }
    }

    /// ⌘⌥⇧E, the palette and the group's `+` menu: the scope's emulator,
    /// shown (and flashed) when it is open, else a new one.
    pub(super) fn new_emulator_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.emulator_available(cx) {
            return;
        }
        let Some(owner) = self
            .terminal_owner()
            .or_else(|| self.project_session_for_terminal())
        else {
            // No session to lend its worktree: make one for the emulator.
            self.with_pane_owner(cx, move |this, window, cx| {
                this.new_emulator_pane(window, cx)
            });
            return;
        };
        let worktree =
            emulator_bridge::worktree_key(Path::new(self.session_working_copy(owner, cx)));
        if let Some(pane) = self.emulator_pane_of(&worktree, cx) {
            self.flash_tab(pane);
            self.open_emulator_pane(pane, window, cx);
            return;
        }
        let placement = if self.workspace.preferences.emulator_in_window() {
            EmulatorPlacement::Window
        } else {
            EmulatorPlacement::Pane
        };
        let pane = self.create_emulator_pane(owner, None, placement);
        if placement == EmulatorPlacement::Pane {
            self.place_emulator_pane(pane, true, cx);
            self.pane_motion = None;
            self.fit_sidebar(cx);
        }
        self.open_emulator_pane(pane, window, cx);
    }

    /// Shows an emulator pane: its tab, or its window (opened when needed).
    pub(super) fn open_emulator_pane(
        &mut self,
        pane: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.workspace.emulator_panes.get(&pane).cloned() else {
            return;
        };
        if let Some(worktree) = self.emulator_pane_worktree(pane, cx)
            && let Some(hub) = Self::emulator_hub(cx)
        {
            hub.tab_shown(&worktree);
        }
        if state.placement == EmulatorPlacement::Window {
            self.show_emulator_window(pane, true, cx);
            self.persist(cx);
            return;
        }
        if self.browser_mode() || self.workspace.mode == crate::modes::AppMode::Sprint {
            self.set_mode(crate::modes::AppMode::Dev, window, cx);
        }
        self.place_emulator_pane(pane, true, cx);
        if self.open_panel_tab(pane, window, cx) {
            return;
        }
        if let Some(session) = self.ensure_session(state.owner, cx) {
            self.workspace.project = session.read(cx).summary.cwd.clone();
        }
        if let Some(monos) = &self.monos {
            monos.update(cx, |m, cx| m.close(cx));
        }
        self.navigation_revision += 1;
        self.leave_app_views(cx);
        self.leave_app_search(cx);
        self.close_preview(cx);
        self.workspace.open(pane);
        self.workspace
            .project_focus
            .insert(self.workspace.project.clone(), pane);
        self.history.record(pane);
        self.review_focused = false;
        self.merge_scope_tabs(cx);
        if let Some(tab) = self.workspace.tab_of(pane) {
            self.remember_title_tab(TitleTab::Session(tab));
        }
        self.reveal_active_tab(cx);
        self.focus_emulator_pane(window, cx);
        self.persist(cx);
        cx.notify();
    }

    /// The focused pane's screen takes the keyboard, when it is an emulator.
    pub(super) fn focus_emulator_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let view = (self.focused_pane()).and_then(|pane| self.emulator_view(pane, cx));
        if let Some(view) = &view {
            window.focus(&view.focus_handle(cx), cx);
        }
        view.is_some()
    }

    /// The agent of `session` attached a device to `worktree` (A23): open its
    /// emulator, in the background unless `show`, in that chat's side panel
    /// where it has one. Called for `HubEvent::OpenTab`.
    pub(crate) fn ensure_emulator_pane(
        &mut self,
        worktree: &Path,
        session: Option<i64>,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.emulator_available(cx) {
            return;
        }
        let pane = match self.emulator_pane_of(worktree, cx) {
            Some(pane) => pane,
            None => {
                let session = session.filter(|id| self.works_in(*id, worktree, cx));
                let owner = session.or_else(|| self.emulator_owner_in(worktree, None, cx));
                let Some(owner) = owner else {
                    log::info!(
                        "emulator: no conversation of this window works in {}",
                        worktree.display()
                    );
                    return;
                };
                let placement = if self.workspace.preferences.emulator_in_window() {
                    EmulatorPlacement::Window
                } else {
                    EmulatorPlacement::Pane
                };
                let pane = self.create_emulator_pane(owner, None, placement);
                if placement == EmulatorPlacement::Pane {
                    match session.and_then(|id| self.agent_panel_host(id, cx)) {
                        Some(host) => {
                            self.add_agent_panel_tab(host, pane, cx);
                        }
                        None => self.place_emulator_pane(pane, false, cx),
                    }
                }
                pane
            }
        };
        if show && !self.show_agent_panel_tab(pane, window, cx) {
            self.open_emulator_pane(pane, window, cx);
            return;
        }
        // In the background: the view follows the session; a pane joins
        // its group without taking the front, a window opens unfocused.
        let placement = self.workspace.emulator_panes[&pane].placement;
        let view = self.emulator_view(pane, cx);
        if let Some(view) = view {
            view.update(cx, |view, cx| view.refresh_session(cx));
        }
        match placement {
            EmulatorPlacement::Window => self.show_emulator_window(pane, false, cx),
            EmulatorPlacement::Pane => {
                self.place_emulator_pane(pane, false, cx);
                self.pane_motion = None;
            }
        }
        self.persist(cx);
        cx.notify();
    }

    /// Opens the pane's window, or brings it forward when `focus`.
    fn show_emulator_window(&mut self, pane: i64, focus: bool, cx: &mut Context<Self>) {
        if let Some(handle) = self.emulator_windows.get(&pane).copied() {
            let alive = handle
                .update(cx, |_, window, _| {
                    if focus {
                        window.activate_window();
                    }
                })
                .is_ok();
            if alive {
                return;
            }
            self.emulator_windows.remove(&pane);
        }
        let Some(view) = self.emulator_view(pane, cx) else {
            return;
        };
        view.update(cx, |view, cx| view.set_in_window(true, cx));
        let bounds = (view.read(cx).device())
            .and_then(|device| self.workspace.emulator_window_bounds.get(&device).copied());
        let shell = cx.entity().downgrade();
        let handle = emulator_window::open(
            view,
            bounds,
            focus,
            move |bounds, cx| {
                let _ = shell.update(cx, |this, cx| this.emulator_window_closed(pane, bounds, cx));
            },
            cx,
        );
        if let Some(handle) = handle {
            self.emulator_windows.insert(pane, handle);
        }
    }

    /// The device's window remembers where it was.
    fn save_emulator_window_bounds(&mut self, pane: i64, bounds: gpui::Bounds<Pixels>, cx: &App) {
        let device = self
            .emulator_views
            .get(&pane)
            .and_then(|slot| slot.view.read(cx).device())
            .or_else(|| self.workspace.emulator_panes.get(&pane)?.device.clone());
        if let Some(device) = device {
            self.workspace
                .emulator_window_bounds
                .insert(device, emulator_window::saved(bounds));
        }
    }

    /// The user closed the emulator's window: that is closing its tab (B15).
    fn emulator_window_closed(
        &mut self,
        pane: i64,
        bounds: gpui::Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.emulator_windows.remove(&pane);
        self.save_emulator_window_bounds(pane, bounds, cx);
        if let Some(scope) = self.pane_scope(pane, cx)
            && let Some(state) = self.workspace.emulator_panes.get(&pane)
        {
            let tab = ClosedTab::Emulator {
                owner: state.owner,
                device: state.device.clone(),
            };
            self.remember_closed(scope, tab, Vec::new());
        }
        self.drop_emulator_pane(pane, cx);
        self.persist(cx);
        cx.notify();
    }

    /// "Move to Separate Window": the pane leaves its group, the same view
    /// shows in a window of its own.
    pub(super) fn move_emulator_to_window(
        &mut self,
        pane: i64,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.workspace.emulator_panes.get_mut(&pane) else {
            return;
        };
        state.placement = EmulatorPlacement::Window;
        if self.workspace.tab_of(pane).is_some() {
            let active = self.workspace.active;
            let before = self.active_leaves();
            if self.workspace.close_pane(pane) {
                self.history
                    .prune(&self.workspace.open_sessions(), self.workspace.active);
                self.navigation_revision += 1;
                self.begin_pane_motion(before, cx);
                self.fit_sidebar(cx);
                if self.workspace.active != active
                    && let Some(active) = self.workspace.active
                {
                    self.open(active, window, cx);
                }
            } else {
                // Its title tab held nothing else.
                self.close(pane, window, cx);
            }
        }
        let keyboard = self.panel_tab() == Some(pane);
        if self.workspace.remove_from_panel(pane) && keyboard {
            self.focus_panel(window, cx);
        }
        self.show_emulator_window(pane, focus, cx);
        self.persist(cx);
        cx.notify();
    }

    /// "Move Back to Pane": the window closes (without closing the tab) and
    /// the view returns beside the conversation.
    pub(super) fn move_emulator_to_pane(
        &mut self,
        pane: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.workspace.emulator_panes.get_mut(&pane) else {
            return;
        };
        state.placement = EmulatorPlacement::Pane;
        if let Some(handle) = self.emulator_windows.remove(&pane) {
            self.close_emulator_window(pane, handle, cx);
        }
        if let Some(slot) = self.emulator_views.get(&pane) {
            slot.view
                .update(cx, |view, cx| view.set_in_window(false, cx));
        }
        self.open_emulator_pane(pane, window, cx);
    }

    /// Closes `handle` without it counting as closing the tab.
    fn close_emulator_window(
        &mut self,
        pane: i64,
        handle: WindowHandle<EmulatorWindow>,
        cx: &mut Context<Self>,
    ) {
        let bounds = handle
            .update(cx, |root, window, _| {
                root.release();
                let bounds = window.bounds();
                window.remove_window();
                bounds
            })
            .ok();
        if let Some(bounds) = bounds {
            self.save_emulator_window_bounds(pane, bounds, cx);
        }
    }

    /// Forgets a pane entry: its view, its window, and (when no other pane
    /// of this window shows the worktree) the hub's tab (B8).
    pub(super) fn drop_emulator_pane(&mut self, pane: i64, cx: &mut Context<Self>) {
        let worktree = self
            .emulator_views
            .get(&pane)
            .map(|slot| slot.view.read(cx).worktree().to_path_buf())
            .or_else(|| self.emulator_pane_worktree(pane, cx));
        self.workspace.emulator_panes.remove(&pane);
        self.emulator_views.remove(&pane);
        if let Some(handle) = self.emulator_windows.remove(&pane) {
            self.close_emulator_window(pane, handle, cx);
        }
        let Some(worktree) = worktree else {
            return;
        };
        let still_shown = (self.workspace.emulator_panes.keys().copied())
            .any(|other| self.emulator_pane_worktree(other, cx).as_deref() == Some(&worktree));
        if !still_shown && let Some(hub) = Self::emulator_hub(cx) {
            hub.tab_closed(&worktree);
        }
    }

    /// `persist`: emulator panes no tab holds any more let their devices go.
    pub(super) fn forget_closed_emulator_panes(&mut self, cx: &mut Context<Self>) {
        let gone: Vec<i64> = (self.emulator_views.keys().copied())
            .chain(self.emulator_windows.keys().copied())
            .filter(|pane| !self.workspace.emulator_panes.contains_key(pane))
            .collect();
        let pruned = self.workspace.prune_emulator_panes();
        for pane in pruned.into_iter().chain(gone) {
            let worktree = self
                .emulator_views
                .get(&pane)
                .map(|slot| slot.view.read(cx).worktree().to_path_buf());
            self.emulator_views.remove(&pane);
            if let Some(handle) = self.emulator_windows.remove(&pane) {
                self.close_emulator_window(pane, handle, cx);
            }
            let Some(worktree) = worktree else {
                continue;
            };
            let still_shown = (self.workspace.emulator_panes.keys().copied())
                .any(|other| self.emulator_pane_worktree(other, cx).as_deref() == Some(&worktree));
            if !still_shown && let Some(hub) = Self::emulator_hub(cx) {
                hub.tab_closed(&worktree);
            }
        }
    }

    /// Reopen Closed Tab for an emulator: the scope's open one, else a new
    /// pane reattaching the saved device (the opening mode is not asked).
    pub(super) fn reopen_emulator(
        &mut self,
        owner: i64,
        device: Option<String>,
        how: OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.emulator_available(cx) {
            return;
        }
        let worktree =
            emulator_bridge::worktree_key(Path::new(self.session_working_copy(owner, cx)));
        if let Some(pane) = self.emulator_pane_of(&worktree, cx) {
            self.open_emulator_pane(pane, window, cx);
            return;
        }
        let pane = self.create_emulator_pane(owner, device, EmulatorPlacement::Pane);
        self.place_or_open(pane, how, cx);
        self.fit_sidebar(cx);
        self.open_emulator_pane(pane, window, cx);
    }

    /// The tab menu's placement row for an emulator pane (B15).
    pub(super) fn emulator_tab_menu(&self, id: i64) -> Vec<crate::popover::MenuItem> {
        if !self.workspace.emulator_panes.contains_key(&id) {
            return Vec::new();
        }
        vec![
            crate::popover::MenuItem::Separator,
            crate::popover::MenuAction::new("emulator-window", "Move to Separate Window")
                .icon("window-restore")
                .into(),
        ]
    }

    /// Palette rows: one "Go to Mobile Emulator" per open emulator, noted
    /// with its device and worktree.
    pub(super) fn emulator_palette_rows(&self, cx: &App) -> Vec<(i64, String)> {
        let mut rows: Vec<(i64, String)> = (self.workspace.emulator_panes.keys().copied())
            .map(|pane| {
                let device = self
                    .emulator_pane_title(pane, cx)
                    .unwrap_or_else(|| crate::emulator::copy::TITLE.into());
                let worktree = self
                    .emulator_pane_worktree(pane, cx)
                    .and_then(|w| w.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default();
                (pane, format!("{device} \u{b7} {worktree}"))
            })
            .collect();
        rows.sort_by_key(|(pane, _)| std::cmp::Reverse(*pane));
        rows
    }

    /// The open emulator of the focused scope, for the group `+` menu's
    /// "Go to Mobile Emulator".
    pub(super) fn scope_emulator_pane(&self, cx: &App) -> Option<i64> {
        let owner = self
            .terminal_owner()
            .or_else(|| self.project_session_for_terminal())?;
        let worktree =
            emulator_bridge::worktree_key(Path::new(self.session_working_copy(owner, cx)));
        self.emulator_pane_of(&worktree, cx)
    }

    /// The emulator settings reach the hub, the agents' bridge and the
    /// Android backend (E1, F3, A13).
    pub(super) fn apply_emulator_preferences(&mut self, cx: &mut Context<Self>) {
        let Some(hub) = Self::emulator_hub(cx) else {
            return;
        };
        let prefs = &self.workspace.preferences;
        let settings = socode_emulator::hub::HubSettings {
            enabled: prefs.mobile_emulator_enabled,
            opening: socode_emulator::hub::OpeningMode::from_saved(
                (!prefs.mobile_emulator_opening.is_empty())
                    .then_some(prefs.mobile_emulator_opening.as_str()),
                prefs.mobile_emulator_device.as_deref(),
            ),
            default_device: prefs.mobile_emulator_device.clone(),
            recent: prefs.mobile_emulator_recent_devices.clone(),
        };
        let was_on = hub.enabled();
        if hub.settings() != settings {
            hub.set_settings(settings);
        }
        emulator_bridge::set_enabled(prefs.mobile_emulator_enabled && !hub.backends().is_empty());
        super::emulator_agent::set_android_sdk(prefs.android_sdk_path.as_deref());
        // F3: turning it off closes every emulator tab and window.
        if was_on && !prefs.mobile_emulator_enabled && !self.workspace.emulator_panes.is_empty() {
            cx.spawn(async move |this, cx| {
                let _ = this.update_in(cx, |this, window, cx| this.close_all_emulators(window, cx));
            })
            .detach();
        }
    }

    /// The devices chosen last (A9), saved with the preferences.
    pub(crate) fn remember_emulator_recents(
        &mut self,
        recent: Vec<socode_emulator::hub::RecentDevice>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.preferences.mobile_emulator_recent_devices != recent {
            self.workspace.preferences.mobile_emulator_recent_devices = recent;
            self.save_state(cx);
        }
    }

    /// Turning the feature off closes every emulator (F3); the hub stops
    /// the streams and shuts down what SOCode booted.
    pub(super) fn close_all_emulators(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<i64> = self.workspace.emulator_panes.keys().copied().collect();
        for pane in panes {
            if self.workspace.tab_of(pane).is_some() {
                self.finish_close_pane(pane, window, cx);
            } else if self.workspace.panel_of(pane).is_some() {
                self.close_panel_pane(pane, window, cx);
            }
            self.drop_emulator_pane(pane, cx);
        }
        self.persist(cx);
    }
}

#[cfg(test)]
#[path = "emulator_panel_tests.rs"]
pub(super) mod panel_tests;

#[cfg(test)]
mod tests {
    use socode_emulator::hub::{EmulatorHub, HubConfig};
    use socode_emulator::hub_api::fake::{FAKE_IPHONE_UDID, FakeBackend};
    use socode_emulator::hub_api::{AttachOrigin, AttachOutcome, AttachRequest, EmulatorHubApi};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// B8: closing the tab lets the device go after 1.5 s; a tab that comes
    /// back within that time keeps it (what the shell's close and reopen
    /// tell the hub).
    #[test]
    fn a_reopened_tab_cancels_the_close_delay() {
        let now = Arc::new(Mutex::new(Instant::now()));
        let clock = now.clone();
        let backend = Arc::new(FakeBackend::ios());
        let hub = EmulatorHub::new(
            vec![backend.clone()],
            HubConfig {
                clock: Some(Arc::new(move || *clock.lock().unwrap())),
                worktree_exists: Some(Arc::new(|_| true)),
                ..HubConfig::default()
            },
        );
        let worktree = std::path::PathBuf::from("/tmp/socode-p5-worktree");
        let attach = |hub: &EmulatorHub| {
            hub.attach(AttachRequest {
                worktree: worktree.clone(),
                device: Some(FAKE_IPHONE_UDID.into()),
                platform: None,
                origin: AttachOrigin::User,
                session: None,
                show: true,
            })
            .unwrap()
        };
        assert!(matches!(attach(&hub), AttachOutcome::Attached(_)));
        hub.tab_shown(&worktree);
        let advance = |by: Duration| {
            let mut now = now.lock().unwrap();
            *now += by;
        };
        // Closed, then reopened inside the grace: the session stays.
        hub.tab_closed(&worktree);
        advance(Duration::from_millis(800));
        hub.run_due();
        hub.tab_shown(&worktree);
        advance(Duration::from_secs(2));
        hub.run_due();
        assert!(hub.session_for(&worktree).is_some());
        // Closed for good: after 1.5 s it is gone.
        hub.tab_closed(&worktree);
        advance(Duration::from_millis(1600));
        hub.run_due();
        assert!(hub.session_for(&worktree).is_none());
    }
}
