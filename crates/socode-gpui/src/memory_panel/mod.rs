//! The footer's Memory item and its panel: what SOCode uses, by project and
//! kind, beside the rest of the Mac, with what can safely go.
//!
//! The item shows one status dot (the kernel's memory pressure) and SOCode's
//! total. It replaces the pressure-only "High usage" chip and its "Running
//! work" dialog. Cost: a sample is one libproc sweep (~1 ms) plus a few
//! lookups, every 3 s while closed and every 2 s while open, off the UI
//! thread, and the item redraws only when its figure or dot changes. The
//! panel's pages (All processes, Disk usage) open inside it, with Back.
pub(crate) mod model;
mod view;

use crate::input::{self, Input};
use crate::popover::AnchorSlot;
use crate::theme::content;
use gpui::{
    App, AppContext, Context, FocusHandle, Focusable, KeyBinding, ScrollHandle, SharedString, Task,
    Window, actions,
};
use model::{Action, Inputs, ItemId, Kind, Model, OfferId, Sampler};
use socode_core::disk_usage;
use socode_core::memory::Pressure;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

actions!(memory_panel, [DismissMemory, ToggleMemory]);

pub(crate) fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissMemory, Some("MemoryPanel")),
        KeyBinding::new("enter", ToggleMemory, Some("MemoryItem")),
        KeyBinding::new("space", ToggleMemory, Some("MemoryItem")),
    ]);
}

const OPEN_EVERY: Duration = Duration::from_secs(2);
const CLOSED_EVERY: Duration = Duration::from_secs(3);
/// Leftovers need `ps`; they are looked for when the panel opens and then
/// this often while it stays open.
const LEFTOVERS_EVERY: Duration = Duration::from_secs(30);
const NOTE_FOR: Duration = Duration::from_millis(3400);

/// What the panel asks the shell to do: the things only the shell owns.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MemoryEvent {
    StopAnswer(i64),
    EndTerminal(ItemId),
    SleepPage(i64),
    ShutDown(i64),
    Sleep(Vec<String>),
    SleepOthers,
    Wake(String),
    /// Show what a row stands for: its chat, terminal, page or emulator.
    Reveal(ItemId),
    OpenPerformance,
    RemoveWorktree {
        repo: PathBuf,
        path: PathBuf,
    },
}

/// How the panel reads the shell's state for a sample, on the UI thread.
pub(crate) type Collect = Rc<dyn Fn(&mut App) -> Option<Inputs>>;
/// How the panel hands the shell what only the shell can do. It runs
/// deferred, after the panel's own update, so the shell may read the panel.
pub(crate) type Dispatch = Rc<dyn Fn(MemoryEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Home,
    Processes,
    Disk,
}

#[derive(Default)]
pub(crate) struct DiskState {
    pub(crate) report: Option<disk_usage::Report>,
    pub(crate) progress: Option<disk_usage::Progress>,
    cancel: Option<Arc<AtomicBool>>,
    pub(crate) asking: Option<String>,
    /// The target whose action runs now.
    pub(crate) busy: Option<String>,
    pub(crate) error: Option<String>,
    loaded: bool,
    _task: Option<Task<()>>,
}

impl DiskState {
    pub(crate) fn scanning(&self) -> bool {
        self.cancel.is_some()
    }
}

pub(crate) struct MemoryPanel {
    collect: Collect,
    dispatch: Dispatch,
    sampler: Arc<Mutex<Sampler>>,
    pub(crate) model: Option<Arc<Model>>,
    pub(crate) pressure: Pressure,
    pub(crate) open: bool,
    pub(crate) page: Page,
    /// Offers checked in Review; `None` while it is closed.
    pub(crate) review: Option<HashSet<OfferId>>,
    /// The row asking before an action that would lose work.
    pub(crate) asking: Option<ItemId>,
    pub(crate) menu: bool,
    /// The kind a legend entry lights up while hovered.
    pub(crate) focus: Option<Kind>,
    pub(crate) note: Option<SharedString>,
    note_task: Option<Task<()>>,
    /// Rows keep the place they had when the panel opened, so nothing moves
    /// under the pointer between samples.
    pub(crate) rank: HashMap<ItemId, usize>,
    pub(crate) project_rank: HashMap<String, usize>,
    rerank: bool,
    leftovers: Vec<(u32, String)>,
    leftovers_at: Option<Instant>,
    pub(crate) sort_cpu: bool,
    pub(crate) search: gpui::Entity<Input>,
    pub(crate) query: String,
    pub(crate) disk: DiskState,
    pub(crate) classic: bool,
    projects: Vec<PathBuf>,
    pub(crate) trigger: FocusHandle,
    pub(crate) panel: FocusHandle,
    previous_focus: Option<FocusHandle>,
    pub(crate) anchor: AnchorSlot,
    pub(crate) scroll: ScrollHandle,
    pub(crate) pending: bool,
    _sampling: Option<Task<()>>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl MemoryPanel {
    pub(crate) fn new(collect: Collect, dispatch: Dispatch, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            let mut input =
                Input::field("Find a process", "Name, project or PID", content(0.35), cx);
            input.set_font_size(12.5);
            input
        });
        let subscriptions = vec![
            cx.subscribe(&search, |this, search, _: &input::Changed, cx| {
                this.query = search.read(cx).content.to_string();
                cx.notify();
            }),
        ];
        // Tests drive `set_model` directly rather than the machine's load.
        let sampling = (!cfg!(test)).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    let Ok(open) = this.update(cx, |this, cx| {
                        this.sample(cx);
                        this.open
                    }) else {
                        break;
                    };
                    let every = if open { OPEN_EVERY } else { CLOSED_EVERY };
                    cx.background_executor().timer(every).await;
                }
            })
        });
        Self {
            collect,
            dispatch,
            sampler: Arc::default(),
            model: None,
            pressure: Pressure::Normal,
            open: false,
            page: Page::Home,
            review: None,
            asking: None,
            menu: false,
            focus: None,
            note: None,
            note_task: None,
            rank: HashMap::new(),
            project_rank: HashMap::new(),
            rerank: true,
            leftovers: Vec::new(),
            leftovers_at: None,
            sort_cpu: false,
            search,
            query: String::new(),
            disk: DiskState::default(),
            classic: false,
            projects: Vec::new(),
            trigger: cx.focus_handle(),
            panel: cx.focus_handle(),
            previous_focus: None,
            anchor: AnchorSlot::default(),
            scroll: ScrollHandle::new(),
            pending: false,
            _sampling: sampling,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn set_classic(&mut self, classic: bool, cx: &mut Context<Self>) {
        if self.classic != classic {
            self.classic = classic;
            cx.notify();
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Takes one sample off the UI thread; a sample still running is not
    /// doubled. A hidden app samples nothing.
    fn sample(&mut self, cx: &mut Context<Self>) {
        if self.pending || cx.active_window().is_none() && !self.open {
            return;
        }
        let Some(inputs) = (self.collect)(cx) else {
            return;
        };
        self.projects = inputs
            .projects
            .iter()
            .map(|p| p.path.clone().into())
            .collect();
        let want_leftovers = self.open
            && self
                .leftovers_at
                .is_none_or(|at| at.elapsed() >= LEFTOVERS_EVERY);
        if want_leftovers {
            self.leftovers_at = Some(Instant::now());
        }
        let known_leftovers = self.leftovers.clone();
        let sampler = self.sampler.clone();
        self.pending = true;
        let work = cx.background_executor().spawn(async move {
            let leftovers = if want_leftovers {
                socode_core::orphans::list()
                    .into_iter()
                    .map(|l| (l.pid, l.name))
                    .collect()
            } else {
                known_leftovers
            };
            let extras = model::Extras {
                agents: socode_core::process::agents()
                    .into_iter()
                    .map(|a| (a.session, a.pid, a.identity))
                    .collect(),
                idle: socode_core::provider::idle_agents()
                    .into_iter()
                    .map(|a| (a.owner, a.pid, a.idle_since))
                    .collect(),
                leftovers,
            };
            let model = sampler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .sample(&inputs, &extras);
            let pressure = Pressure::from_level(socode_core::resources::usage().memory_pressure);
            (model, pressure, extras.leftovers)
        });
        cx.spawn(async move |this, cx| {
            let (model, pressure, leftovers) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                this.leftovers = leftovers;
                this.set_model(model, pressure, cx);
            });
        })
        .detach();
    }

    /// Shows a sample. Closed, the item redraws only when its figure or its
    /// dot changes.
    pub(crate) fn set_model(&mut self, model: Model, pressure: Pressure, cx: &mut Context<Self>) {
        let shown = |m: Option<&Model>| m.map(|m| model::bytes_label(m.total));
        let changed =
            shown(self.model.as_deref()) != shown(Some(&model)) || self.pressure != pressure;
        if self.rerank {
            self.rerank = false;
            self.rank_rows(&model);
        }
        self.model = Some(Arc::new(model));
        self.pressure = pressure;
        if self.open || changed {
            cx.notify();
        }
    }

    fn rank_rows(&mut self, model: &Model) {
        self.rank.clear();
        self.project_rank.clear();
        for (ix, project) in model.projects.iter().enumerate() {
            self.project_rank.insert(project.path.clone(), ix);
            for (row, item) in project.items.iter().enumerate() {
                self.rank.insert(item.id.clone(), row);
            }
        }
        for list in [&model.other, &model.leftovers, &model.app] {
            for (row, item) in list.iter().enumerate() {
                self.rank.insert(item.id.clone(), row);
            }
        }
    }

    pub(crate) fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.previous_focus = window.focused(cx).filter(|f| *f != self.trigger);
        self.open = true;
        self.page = Page::Home;
        self.review = None;
        self.asking = None;
        self.menu = false;
        self.focus = None;
        self.rerank = true;
        self.leftovers_at = None;
        if let Some(model) = self.model.clone() {
            self.rank_rows(&model);
        }
        window.focus(&self.panel, cx);
        self.sample(cx);
        cx.notify();
    }

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.menu = false;
        self.asking = None;
        self.review = None;
        self.focus = None;
        match self.previous_focus.take() {
            Some(focus) => window.focus(&focus, cx),
            None => window.focus(&self.trigger, cx),
        }
        cx.notify();
    }

    /// Escape steps back one level: a menu, a question, Review, a page,
    /// then the panel.
    pub(crate) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu {
            self.menu = false;
        } else if self.asking.is_some() || self.disk.asking.is_some() {
            self.asking = None;
            self.disk.asking = None;
        } else if self.review.is_some() {
            self.review = None;
        } else if self.page != Page::Home {
            self.page = Page::Home;
        } else {
            self.close(window, cx);
            return;
        }
        cx.notify();
    }

    pub(crate) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.menu = false;
        self.focus = None;
        self.asking = None;
        if page == Page::Processes {
            window.focus(&self.search.focus_handle(cx), cx);
        } else {
            window.focus(&self.panel, cx);
        }
        if page == Page::Disk && !self.disk.loaded {
            self.disk.loaded = true;
            self.disk.report = disk_usage::load(&crate::data_dir());
        }
        cx.notify();
    }

    /// A short line at the panel's foot saying what an action did.
    pub(crate) fn note(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        self.note_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.note = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A row's action: asks first when work would be lost, then does what
    /// the panel can itself and hands the rest to the shell.
    pub(crate) fn send(&self, event: MemoryEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dispatch = self.dispatch.clone();
        window.defer(cx, move |window, cx| dispatch(event, window, cx));
    }

    pub(crate) fn act(
        &mut self,
        id: ItemId,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.model.clone() else {
            return;
        };
        let Some(item) = model.item(&id).cloned() else {
            return;
        };
        let Some(action) = item.action.clone() else {
            return;
        };
        if action.ask().is_some() && !confirmed {
            self.asking = Some(id);
            cx.notify();
            return;
        }
        self.asking = None;
        let freed = model::bytes_label(item.memory);
        match (&action, &item.id) {
            (Action::StopAnswer, ItemId::Session(session)) => {
                self.send(MemoryEvent::StopAnswer(*session), window, cx);
                self.note("Stopped the answer", cx);
            }
            (Action::StopIdle, ItemId::Session(session)) => {
                let ids = HashSet::from([*session]);
                cx.background_executor()
                    .spawn(async move { socode_core::provider::retire_idle_sessions(&ids) })
                    .detach();
                self.forget(&id);
                self.note(format!("Stopped {} · freed {freed}", item.title), cx);
            }
            (Action::EndTerminal { .. }, _) => {
                self.send(MemoryEvent::EndTerminal(id.clone()), window, cx);
                self.forget(&id);
                self.note(format!("Ended {} · freed {freed}", item.title), cx);
            }
            (Action::SleepPage, ItemId::Page(pane)) => {
                self.send(MemoryEvent::SleepPage(*pane), window, cx);
                self.forget(&id);
                self.note(format!("Put {} to sleep · freed {freed}", item.title), cx);
            }
            (Action::StopCode { identity }, ItemId::Code(pid)) => {
                let (pid, identity) = (*pid, identity.clone());
                let stop = cx
                    .background_executor()
                    .spawn(async move { crate::code_shell::processes::stop(pid, &identity) });
                let title = item.title.clone();
                cx.spawn(async move |this, cx| {
                    if let Err(error) = stop.await {
                        let _ = this.update(cx, |this, cx| {
                            this.note(format!("Couldn't stop {title}: {error}"), cx)
                        });
                    }
                })
                .detach();
                self.forget(&id);
                self.note(format!("Stopped {} · freed {freed}", item.title), cx);
            }
            (Action::ShutDown, ItemId::Emulator(pane)) => {
                self.send(MemoryEvent::ShutDown(*pane), window, cx);
                self.forget(&id);
                self.note(format!("Shut down {} · freed {freed}", item.title), cx);
            }
            (Action::EndLeftover, ItemId::Leftover(pid)) => {
                self.end_leftovers(vec![*pid], cx);
                self.forget(&id);
                self.note(format!("Ended {} · freed {freed}", item.title), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn end_leftovers(&mut self, pids: Vec<u32>, cx: &mut Context<Self>) {
        self.leftovers.retain(|(pid, _)| !pids.contains(pid));
        cx.background_executor()
            .spawn(async move { socode_core::orphans::end(&pids) })
            .detach();
    }

    /// Drops a row the user ended until the next sample confirms it.
    fn forget(&mut self, id: &ItemId) {
        let Some(model) = self.model.as_deref() else {
            return;
        };
        let mut model = model.clone();
        let mut freed = 0;
        let mut drop = |items: &mut Vec<model::Item>| {
            items.retain(|item| {
                let keep = &item.id != id;
                if !keep {
                    freed += item.memory;
                }
                keep
            })
        };
        for project in &mut model.projects {
            drop(&mut project.items);
        }
        drop(&mut model.other);
        drop(&mut model.leftovers);
        model.total = model.total.saturating_sub(freed);
        self.model = Some(Arc::new(model));
    }

    pub(crate) fn sleep_project(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send(MemoryEvent::Sleep(vec![path]), window, cx);
        self.refresh_soon(cx);
    }

    /// Frees what Review has checked.
    pub(crate) fn free_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(model), Some(picked)) = (self.model.clone(), self.review.take()) else {
            return;
        };
        let total = model.offers_total(&picked);
        let mut sleep = Vec::new();
        for offer in model.offers.iter().filter(|o| picked.contains(&o.id)) {
            match &offer.id {
                OfferId::IdleAgents => {
                    let ids: HashSet<i64> = offer.sessions.iter().copied().collect();
                    cx.background_executor()
                        .spawn(async move { socode_core::provider::retire_idle_sessions(&ids) })
                        .detach();
                    for id in &offer.sessions {
                        self.forget(&ItemId::Session(*id));
                    }
                }
                OfferId::Sleep(path) => sleep.push(path.clone()),
                OfferId::Leftovers => {
                    self.end_leftovers(offer.pids.clone(), cx);
                    for pid in &offer.pids {
                        self.forget(&ItemId::Leftover(*pid));
                    }
                }
            }
        }
        if !sleep.is_empty() {
            self.send(MemoryEvent::Sleep(sleep), window, cx);
        }
        self.note(format!("Freed {}", model::bytes_label(total)), cx);
        self.refresh_soon(cx);
    }

    pub(crate) fn stop_idle_agents(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.model.clone() else {
            return;
        };
        let ids: HashSet<i64> = model
            .projects
            .iter()
            .flat_map(|p| p.items.iter())
            .chain(model.other.iter())
            .filter(|item| item.action == Some(Action::StopIdle))
            .filter_map(|item| match item.id {
                ItemId::Session(id) => Some(id),
                _ => None,
            })
            .collect();
        if ids.is_empty() {
            self.note("No idle agents", cx);
            return;
        }
        let n = ids.len();
        for id in &ids {
            self.forget(&ItemId::Session(*id));
        }
        cx.background_executor()
            .spawn(async move { socode_core::provider::retire_idle_sessions(&ids) })
            .detach();
        self.note(
            format!("Stopped {n} idle agent{}", if n == 1 { "" } else { "s" }),
            cx,
        );
        self.refresh_soon(cx);
    }

    /// Samples again shortly, once the shell has carried out what was asked.
    fn refresh_soon(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            let _ = this.update(cx, |this, cx| this.sample(cx));
        })
        .detach();
    }

    // ---- Disk usage ----

    pub(crate) fn scan_disk(&mut self, cx: &mut Context<Self>) {
        if self.disk.scanning() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.disk.cancel = Some(cancel.clone());
        self.disk.error = None;
        self.disk.asking = None;
        self.disk.progress = Some(disk_usage::Progress {
            done: 0,
            total: 0,
            current: "Starting".into(),
        });
        let inputs = disk_usage::Inputs {
            projects: self.projects.clone(),
            data_dir: crate::data_dir(),
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
        };
        let (progress_tx, progress_rx) = async_channel::unbounded();
        let work = cx.background_executor().spawn(async move {
            let report = disk_usage::scan(&inputs, &cancel, |progress| {
                let _ = progress_tx.try_send(progress);
            });
            let cancelled = cancel.load(Ordering::SeqCst);
            if !cancelled {
                let _ = disk_usage::save(&inputs.data_dir, &report);
            }
            (report, cancelled)
        });
        self.disk._task = Some(cx.spawn(async move |this, cx| {
            let updates = cx.spawn({
                let this = this.clone();
                async move |cx| {
                    while let Ok(progress) = progress_rx.recv().await {
                        if this
                            .update(cx, |this, cx| {
                                this.disk.progress = Some(progress);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            });
            let (report, cancelled) = work.await;
            drop(updates);
            let _ = this.update(cx, |this, cx| {
                this.disk.cancel = None;
                this.disk.progress = None;
                if !cancelled {
                    this.disk.report = Some(report);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn cancel_disk_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.disk.cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        self.disk.progress = None;
        cx.notify();
    }

    pub(crate) fn disk_act(
        &mut self,
        id: String,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self
            .disk
            .report
            .as_ref()
            .and_then(|r| r.targets.iter().find(|t| t.id == id))
            .cloned()
        else {
            return;
        };
        let Some(action) = target.action.clone() else {
            return;
        };
        if let disk_usage::Action::Reveal { path } = &action {
            let path = path.clone();
            cx.background_executor()
                .spawn(async move { socode_core::files::reveal_path(&path) })
                .detach();
            return;
        }
        // A worktree goes through the app's own Delete Worktree dialog, which
        // shows what it holds and asks there.
        if let disk_usage::Action::RemoveWorktree { repo, path, .. } = &action {
            self.send(
                MemoryEvent::RemoveWorktree {
                    repo: repo.clone(),
                    path: path.clone(),
                },
                window,
                cx,
            );
            self.close(window, cx);
            return;
        }
        if !confirmed {
            self.disk.asking = Some(id);
            cx.notify();
            return;
        }
        self.disk.asking = None;
        self.disk.busy = Some(id.clone());
        let work = cx
            .background_executor()
            .spawn(async move { disk_usage::apply(&action) });
        let freed = target.size.map(model::bytes_label);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.disk.busy = None;
                match result {
                    Ok(()) => {
                        this.drop_disk_target(&id);
                        let text = match freed {
                            Some(freed) => format!("{} · freed {freed}", target.name),
                            None => format!("Cleared {}", target.name),
                        };
                        this.note(text, cx);
                    }
                    Err(error) => this.disk.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn drop_disk_target(&mut self, id: &str) {
        if let Some(report) = self.disk.report.as_mut() {
            report.targets.retain(|t| t.id != id);
            let _ = disk_usage::save(&crate::data_dir(), report);
        }
    }
}

#[cfg(test)]
mod tests;
