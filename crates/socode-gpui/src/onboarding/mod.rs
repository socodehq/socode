//! Onboard: the modal that sets SOCode up around the user's projects,
//! floating over the app it sets up. A step rail on the left (Migrate,
//! Appearance, Layout, Agents, Projects, Project setup, Connections,
//! Plugins, Review) shows what was chosen; every step can be skipped and
//! Back works.
//!
//! A fresh install opens it instead of listing a folder picked for the
//! user ([`first_launch`]); the command palette's "Onboard: set up SOCode"
//! and "Onboard: set up <project>", and Settings → General, open it again.
//! It always starts from what is saved ([`model::Draft::from_saved`]) and
//! finishing applies only the differences ([`model::changes`]); the look
//! applies live, and connections are made at once. "Set up later" keeps the
//! view with its choices, and the next opening goes on from there
//! ([`OnboardingView::resume`]); so does one after a restart ([`kept`]). The shell does the applying
//! (`shell/onboard.rs`).
mod controls;
pub(crate) mod discover;
pub(crate) mod kept;
pub(crate) mod migrate;
pub(crate) mod model;
mod steps;
#[cfg(test)]
mod tests;

use crate::input::{self, Input};
use crate::popover::{Anchor, AnchorSlot, popover};
use crate::theme::*;
use crate::workspace::Workspace;
use controls::{Look, Paint, button, second, third};
use discover::Agent;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Render,
    Role, ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
pub(crate) use model::{Appearance, Change, Mode, Saved, Step};
use model::{Draft, Setup};
use socode_core::project_scan::Missing;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

/// A fresh install that has not been onboarded: no projects, no sessions,
/// and preferences that say so.
pub(crate) fn first_launch(workspace: &Workspace, sessions: &[(i64, String)]) -> bool {
    !workspace.preferences.onboarded
        && sessions.is_empty()
        && workspace
            .projects
            .iter()
            .all(|project| workspace.is_chats(project))
}

/// [`first_launch`] for the saved workspace, before it is restored.
pub(crate) fn first_launch_saved(saved: Option<&str>) -> bool {
    let Some(state) = saved.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()) else {
        return false;
    };
    state["preferences"]["onboarded"].as_bool() == Some(false)
        && state["projects"].as_array().is_none_or(|p| p.is_empty())
}

/// What the shell hands the onboarding when it opens it.
pub(crate) struct Setting {
    pub mode: Mode,
    pub saved: Saved,
    /// The app's data folder (the services' sign-ins live there).
    pub data_dir: Option<PathBuf>,
    pub home: PathBuf,
    /// Folders the app has known (archived projects, sessions' folders).
    pub recent: Vec<String>,
    /// Look things up on this Mac and try the databases; tests leave it off.
    pub discover: bool,
}

pub(crate) enum Event {
    /// The look changed: apply it now.
    Look(Appearance),
    /// Open SOCode: apply these, then show the workspace.
    Finish(Vec<Change>),
    /// Set up later: put this look back and keep the choices.
    Later(Appearance),
    /// Close (a re-run): put this look back and change nothing else.
    Discard(Appearance),
}

/// How trying a ticked database went.
#[derive(Clone, Debug, PartialEq)]
enum Probe {
    Running,
    Passed,
    Failed(String),
}

impl Probe {
    /// The server answered, and it was the user or the password it refused.
    fn refused_login(&self) -> bool {
        let Probe::Failed(message) = self else {
            return false;
        };
        let message = message.to_lowercase();
        ["password", "authentication", "wrongpass", "noauth"]
            .iter()
            .any(|word| message.contains(word))
    }
}

/// A database opened to say what it needs: fields to fill in, or why it
/// cannot connect when there are none.
struct Fix {
    project: String,
    index: usize,
    fields: Vec<(Missing, Entity<Input>)>,
    _submits: Vec<Subscription>,
}

/// The open form of a service being connected.
struct Form {
    service: &'static str,
    /// What `inbox::Service::connect` calls each: "url", "email", "token".
    fields: Vec<(&'static str, Entity<Input>)>,
    busy: bool,
    error: Option<String>,
    _submits: Vec<Subscription>,
}

/// Documents and the Desktop, which macOS guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Guarded {
    Offered,
    Looking,
    Looked,
}

pub(crate) struct OnboardingView {
    mode: Mode,
    saved: Saved,
    pub(crate) draft: Draft,
    /// Choices of an earlier run about what is not found yet.
    kept: kept::Kept,
    finished: bool,
    step: Step,
    /// The furthest step reached; those before it count as done.
    reached: usize,
    agents: Option<Vec<Agent>>,
    /// The GitHub CLI's sign-in, once looked up (see `discover::github`).
    github: Option<Option<Option<String>>>,
    /// The other services that are connected.
    connected: HashSet<&'static str>,
    form: Option<Form>,
    /// The other apps were looked for.
    found_apps: bool,
    /// Why an exported file of an app could not be read.
    import_error: Option<(migrate::App, String)>,
    /// The app Migrate shows.
    shown_app: Option<migrate::App>,
    /// Apps whose project list is open.
    open_projects: HashSet<migrate::App>,
    /// Pictures of the other apps' icons, by [`migrate::App::id`].
    app_icons: HashMap<&'static str, PathBuf>,
    /// The project Project setup shows.
    shown_project: Option<String>,
    fix: Option<Fix>,
    /// By project and place in its databases.
    probes: HashMap<(String, usize), Probe>,
    guarded: Guarded,
    filter: Entity<Input>,
    /// The plugin whose access is being asked about.
    asked_plugin: Option<String>,
    /// The open menu's id, and where each menu's button is.
    menu: Option<SharedString>,
    menu_slots: RefCell<BTreeMap<SharedString, AnchorSlot>>,
    /// The Layout step's row under the pointer, marked in its preview.
    hovered: Option<&'static str>,
    data_dir: Option<PathBuf>,
    home: PathBuf,
    discover: bool,
    was_active: bool,
    paint: Paint,
    scroll: ScrollHandle,
    side_scroll: ScrollHandle,
    focus: FocusHandle,
    tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for OnboardingView {}
impl Focusable for OnboardingView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Seconds since 1970.
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |at| at.as_secs() as i64)
}

impl OnboardingView {
    pub(crate) fn new(setting: Setting, cx: &mut Context<Self>) -> Self {
        let Setting {
            mode,
            saved,
            data_dir,
            home,
            recent,
            discover,
        } = setting;
        let mut draft = Draft::from_saved(&saved);
        if let Mode::Project(project) = &mode {
            draft.candidates.retain(|c| &c.path == project);
            if draft.candidates.is_empty() {
                let mut candidate =
                    discover::candidate(std::path::Path::new(project), "In the sidebar".into());
                candidate.ticked = true;
                draft.candidates.push(candidate);
            }
        }
        let filter =
            cx.new(|cx| Input::field("Filter projects", "Filter by name", content(0.45), cx));
        let subscriptions = vec![
            cx.subscribe(&filter, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.on_app_quit(|this, _| {
                this.keep();
                async {}
            }),
        ];
        let step = Step::of(&mode)[0];
        let paint = Paint::of(&draft.appearance.theme, false);
        let mut this = Self {
            mode,
            saved,
            draft,
            kept: kept::Kept::default(),
            finished: false,
            step,
            reached: 0,
            agents: None,
            github: None,
            connected: HashSet::new(),
            form: None,
            found_apps: false,
            import_error: None,
            shown_app: None,
            open_projects: HashSet::new(),
            app_icons: HashMap::new(),
            shown_project: None,
            fix: None,
            probes: HashMap::new(),
            guarded: Guarded::Offered,
            filter,
            asked_plugin: None,
            menu: None,
            menu_slots: RefCell::default(),
            hovered: None,
            data_dir,
            home,
            discover,
            was_active: true,
            paint,
            scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        if discover {
            this.look_around(recent, cx);
        } else {
            this.agents = Some(Vec::new());
            this.github = Some(None);
            this.found_apps = true;
        }
        this.scan_chosen(cx);
        this
    }

    pub(crate) fn mode(&self) -> &Mode {
        &self.mode
    }

    #[cfg(test)]
    pub(crate) fn step(&self) -> Step {
        self.step
    }

    /// What finishing would apply now.
    pub(crate) fn changes(&self) -> Vec<Change> {
        model::changes(&self.mode, &self.saved, &self.draft)
    }

    /// Goes on with the choices kept by "Set up later", over what is saved
    /// now.
    pub(crate) fn resume(&mut self, saved: Saved, cx: &mut Context<Self>) {
        self.draft.rebase(&self.saved, &saved);
        self.saved = saved;
        self.probes.clear();
        self.fix = None;
        self.menu = None;
        if self.discover {
            self.refresh_agents(cx);
            self.refresh_connections(cx);
        }
        self.scan_chosen(cx);
        self.bring(cx);
        cx.emit(Event::Look(self.draft.appearance.clone()));
        cx.notify();
    }

    /// Projects, agents, connections and the other apps, each in the
    /// background.
    fn look_around(&mut self, recent: Vec<String>, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::Project(_)) {
            return;
        }
        let home = self.home.clone();
        self.look(
            move || discover::candidates(&home, &recent),
            |this, found, _| this.draft.offer(found),
            cx,
        );
        self.refresh_agents(cx);
        self.refresh_connections(cx);
        let importer = crate::browser::import::importer(cx);
        let home = self.home.clone();
        let prefs = self.saved.prefs.clone();
        self.look(
            move || migrate::find(&importer.discover(), &home, now() * 1000, &prefs),
            |this, sources, cx| {
                this.shown_app = sources.first().map(|s| s.app);
                this.draft.sources = sources;
                this.found_apps = true;
                this.look_for_icons(cx);
                this.settle_sources(cx);
            },
            cx,
        );
    }

    /// Runs `work` off the UI thread and hands `done` what it found.
    fn look<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_executor().spawn(async move { work() });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                done(this, found, cx);
                cx.notify();
            });
        }));
    }

    fn look_for_icons(&mut self, cx: &mut Context<Self>) {
        let apps: Vec<migrate::App> = self.draft.sources.iter().map(|s| s.app).collect();
        let folder = std::env::temp_dir().join("socode-onboarding-icons");
        self.look(
            move || {
                (apps.into_iter())
                    .filter_map(|app| Some((app.id(), discover::app_icon(app.bundle(), &folder)?)))
                    .collect::<HashMap<_, _>>()
            },
            |this, icons, _| this.app_icons = icons,
            cx,
        );
    }

    /// Looks for the agent CLIs again: one may have been installed or
    /// signed in meanwhile.
    fn refresh_agents(&mut self, cx: &mut Context<Self>) {
        self.look(
            discover::agents,
            |this, agents, _| {
                // New sessions start with the first agent that is ready,
                // unless one was picked already.
                if this.mode == Mode::First && this.draft.default_agent.is_none() {
                    this.draft.default_agent = (agents.iter())
                        .find(|a| a.ready)
                        .or(agents.iter().find(|a| a.installed))
                        .map(|a| a.kind.id().to_owned());
                }
                this.agents = Some(agents);
            },
            cx,
        );
    }

    /// Starts the scan of every ticked project that has none yet.
    fn scan_chosen(&mut self, cx: &mut Context<Self>) {
        let projects: Vec<String> = (self.draft.chosen().into_iter())
            .map(|c| c.path.clone())
            .filter(|path| !self.draft.setups.contains_key(path))
            .collect();
        for project in projects {
            self.draft.setups.insert(project.clone(), Setup::default());
            let home = self.home.clone();
            let sources = self.saved.sources.clone();
            let path = project.clone();
            self.look(
                move || {
                    socode_core::project_scan::scan(std::path::Path::new(&path), &home, &sources)
                },
                move |this, scan, cx| {
                    if this.draft.setups.get(&project).is_some_and(|s| !s.scanned) {
                        this.set_scan(&project, scan, cx);
                    }
                },
                cx,
            );
        }
    }

    /// Puts what Migrate ticked for Project setup there.
    fn bring(&mut self, cx: &mut Context<Self>) {
        let moved = self.draft.bring(&self.saved);
        self.settle_setups();
        if moved {
            // Their places in the list moved.
            self.probes
                .retain(|(project, _), _| project != model::EVERYWHERE);
            if (self.fix.as_ref()).is_some_and(|f| f.project == model::EVERYWHERE) {
                self.fix = None;
            }
        }
        // What came ticked is tried where the answer shows.
        if matches!(self.step, Step::Setup | Step::Review) {
            let projects: Vec<String> = (self.draft.setups_used())
                .map(|(project, _)| project.to_owned())
                .collect();
            for project in projects {
                self.try_databases(&project, cx);
            }
        }
        cx.notify();
    }

    /// Takes a project's scan into its setup.
    pub(crate) fn set_scan(
        &mut self,
        project: &str,
        scan: socode_core::project_scan::Scan,
        cx: &mut Context<Self>,
    ) {
        let setup = Setup::from_scan(
            project,
            scan,
            self.saved.runs.get(project),
            &self.saved.sources,
        );
        self.draft.setups.insert(project.to_owned(), setup);
        if self.fix.as_ref().is_some_and(|f| f.project == project) {
            self.fix = None;
        }
        self.bring(cx);
    }

    pub(crate) fn look_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(Event::Look(self.draft.appearance.clone()));
        cx.notify();
    }

    fn steps(&self) -> Vec<Step> {
        Step::of(&self.mode)
    }

    pub(crate) fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        let steps = self.steps();
        let Some(ix) = steps.iter().position(|s| *s == step) else {
            return;
        };
        self.reached = self.reached.max(ix);
        self.step = step;
        self.menu = None;
        self.hovered = None;
        if step == Step::Setup {
            self.scan_chosen(cx);
            self.bring(cx);
        }
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.side_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.keep();
        cx.notify();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let steps = self.steps();
        if let Some(ix) = steps.iter().position(|s| *s == self.step)
            && let Some(next) = steps.get(ix + 1)
        {
            self.go(*next, cx);
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let steps = self.steps();
        if let Some(ix) = steps.iter().position(|s| *s == self.step)
            && ix > 0
        {
            self.go(steps[ix - 1], cx);
        }
    }

    pub(crate) fn finish(&mut self, cx: &mut Context<Self>) {
        self.forget_kept();
        cx.emit(Event::Finish(self.changes()));
    }

    /// Leaves without finishing: a first setup keeps its choices for later,
    /// a re-run drops them.
    pub(crate) fn leave(&mut self, cx: &mut Context<Self>) {
        self.keep();
        let look = Appearance::of(&self.saved.prefs);
        cx.emit(if self.mode.again() {
            Event::Discard(look)
        } else {
            Event::Later(look)
        });
    }

    /// The picked look draws light: said by its mode, or by the system.
    fn light(&self, cx: &App) -> bool {
        match self.draft.appearance.mode.as_str() {
            "light" => true,
            "dark" => false,
            _ => matches!(
                cx.window_appearance(),
                gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
            ),
        }
    }

    /// What was chosen in `step`, for the rail.
    fn value(&self, step: Step) -> String {
        let count = |n: usize| match n {
            0 => "None".to_owned(),
            n => n.to_string(),
        };
        match step {
            Step::Welcome | Step::Review => String::new(),
            Step::Migrate => match self.draft.migrating().len() {
                0 => "None".into(),
                1 => "1 app".into(),
                n => format!("{n} apps"),
            },
            Step::Appearance => model::theme_label(&self.draft.appearance.theme),
            Step::Layout => if self.draft.default_layout() {
                "Default"
            } else {
                "Custom"
            }
            .into(),
            Step::Agents => self.draft.default_agent.as_ref().map_or_else(
                || "None".into(),
                |id| socode_core::provider::Kind::from_id(id).label().to_owned(),
            ),
            Step::Projects => count(self.draft.chosen().len()),
            Step::Setup => match self.draft.setup_count() {
                0 => "None".into(),
                1 => "1 item".into(),
                n => format!("{n} items"),
            },
            Step::Connections => match self.connected_names().len() {
                0 => "None".into(),
                n => format!("{n} connected"),
            },
            Step::Plugins => count(self.draft.plugins.len()),
        }
    }

    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let steps = self.steps();
        let current = steps.iter().position(|s| *s == self.step).unwrap_or(0);
        let rows = steps
            .iter()
            .enumerate()
            .filter(|(_, s)| **s != Step::Welcome);
        div()
            .w(px(232.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .px(px(12.))
            .pt(px(22.))
            .pb(px(20.))
            .bg(self.paint.panel)
            .rounded_l(px(INNER_RADIUS))
            .border_r_1()
            .border_color(controls::line())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .mb(px(26.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(gpui::img("app-icon-dark.png").size(px(26.)).rounded(px(7.)))
                    .child("Set up SOCode"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(rows.map(|(ix, step)| {
                        let step = *step;
                        let on = ix == current;
                        let done = !on && ix <= self.reached;
                        div()
                            // The look, then the work, then the review.
                            .when(matches!(step, Step::Layout | Step::Plugins), |d| {
                                d.pb(px(16.))
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("onboard-step-{}", step.id())))
                                    .debug_selector(move || format!("onboard-step-{}", step.id()))
                                    .role(Role::Tab)
                                    .aria_label(step.label())
                                    .aria_selected(on)
                                    .h(px(36.))
                                    .px(px(10.))
                                    .rounded(px(9.))
                                    .flex()
                                    .items_center()
                                    .gap(px(11.))
                                    .cursor_pointer()
                                    .map(|d| {
                                        if on {
                                            d.bg(controls::fill()).font_weight(FontWeight::MEDIUM)
                                        } else {
                                            d.text_color(if done { content(1.) } else { third() })
                                                .hover(|s| {
                                                    s.bg(controls::hover()).text_color(content(1.))
                                                })
                                        }
                                    })
                                    .child(icon(step.icon(), 16.).text_color(if on {
                                        accent_color()
                                    } else if done {
                                        second()
                                    } else {
                                        third()
                                    }))
                                    .child(div().flex_shrink_0().child(step.label()))
                                    .when(on || done, |d| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_right()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::NORMAL)
                                                .text_color(if on { second() } else { third() })
                                                .child(self.value(step)),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| this.go(step, cx))),
                            )
                    })),
            )
            .child(
                div()
                    .mt_auto()
                    .px(px(10.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(third())
                    .child("Your choices apply when you finish."),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let last = self.step == Step::Review;
        let first_step = self.steps().first() == Some(&self.step);
        let again = self.mode.again();
        div()
            .flex_shrink_0()
            .h(px(72.))
            .pl(px(26.))
            .pr(px(24.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_t_1()
            .border_color(controls::line())
            .when(!first_step, |d| {
                d.child(
                    button("onboard-back", "Back", Look::Quiet, 36.)
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                )
                .child(div().w(px(1.)).h(px(16.)).bg(controls::line()))
            })
            .child(
                button(
                    "onboard-later",
                    if again { "Close" } else { "Set up later" },
                    Look::Quiet,
                    36.,
                )
                .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
            )
            .child(div().flex_1())
            .when(!last, |d| {
                d.child(
                    button("onboard-skip", "Skip", Look::Quiet, 36.)
                        .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
                )
                .child(
                    button("onboard-continue", "Continue", Look::Primary, 36.)
                        .px(px(20.))
                        .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
                )
            })
            .when(last, |d| {
                d.child(
                    button(
                        "onboard-finish",
                        if again { "Save changes" } else { "Open SOCode" },
                        Look::Primary,
                        36.,
                    )
                    .px(px(20.))
                    .on_click(cx.listener(|this, _, _, cx| this.finish(cx))),
                )
            })
            .into_any_element()
    }

    /// A button that opens a menu of `options` (value, text), one of them
    /// picked.
    #[allow(clippy::too_many_arguments)]
    fn select(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        value: &str,
        options: Vec<(String, SharedString)>,
        height: f32,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, String, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        let id: SharedString = id.into();
        let label: SharedString = label.into();
        let open = self.menu.as_ref() == Some(&id);
        let slot = (self.menu_slots.borrow_mut())
            .entry(id.clone())
            .or_default()
            .clone();
        let shown = (options.iter()).find(|(v, _)| v == value).map_or_else(
            || SharedString::from(value.to_owned()),
            |(_, text)| text.clone(),
        );
        let selector = id.to_string();
        let weak = cx.weak_entity();
        let trigger = div()
            .id(id.clone())
            .debug_selector(move || selector.clone())
            .role(Role::ComboBox)
            .aria_label(format!("{label}: {shown}"))
            .aria_expanded(open)
            .relative()
            .w_full()
            .h(px(height))
            .px(px(12.))
            .rounded(px(8.))
            .bg(controls::fill())
            .hover(|s| s.bg(content(0.13)))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(height < 34., |d| d.text_size(px(12.)))
            .cursor_pointer()
            .child(slot.probe())
            .child(div().flex_1().min_w_0().truncate().child(shown))
            .child(icon("chevron-down-hi", 13.))
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    // The row a menu sits in may be pressable itself.
                    cx.stop_propagation();
                    this.menu = (this.menu.as_ref() != Some(&id)).then(|| id.clone());
                    cx.notify();
                }
            }));
        let width = slot.get().map_or(180., |b| b.size.width.as_f32()).max(180.);
        let current = value.to_owned();
        div()
            .relative()
            .min_w_0()
            .child(trigger)
            .when(open, |d| {
                d.child(
                    popover(
                        SharedString::from(format!("{id}-menu")),
                        Anchor::Slot(slot.clone()),
                    )
                    .width(width)
                    .max_height(320.)
                    .padding(4.)
                    .ignore(slot)
                    .on_dismiss(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.menu = None;
                            cx.notify();
                        });
                    })
                    .children(options.into_iter().map(|(option, text)| {
                        let on = option == current;
                        let change = change.clone();
                        let selector = format!("{id}-{option}");
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .role(Role::ListBoxOption)
                            .aria_label(text.clone())
                            .aria_selected(on)
                            .h(px(30.))
                            .px(px(9.))
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.5))
                            .cursor_pointer()
                            .hover(|s| s.bg(content(0.08)))
                            .child(div().flex_1().min_w_0().truncate().child(text))
                            .when(on, |d| d.child(icon("check", 12.).text_color(content(1.))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.menu = None;
                                change(this, option.clone(), cx);
                                cx.notify();
                            }))
                    })),
                )
            })
            .into_any_element()
    }
}

/// The card's largest size; a smaller window leaves a margin around it.
const CARD_WIDTH: f32 = 1240.;
const CARD_HEIGHT: f32 = 800.;
const CARD_MARGIN: f32 = 24.;
const CARD_RADIUS: f32 = 18.;
/// The corners of what fills the card up to its border: clipping is square,
/// so whatever has a background there rounds its own.
pub(super) const INNER_RADIUS: f32 = CARD_RADIUS - 1.;

impl Render for OnboardingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Back from installing an agent or signing in elsewhere.
        let active = window.is_window_active();
        if active && !self.was_active && self.discover {
            match self.step {
                Step::Agents => self.refresh_agents(cx),
                Step::Connections => self.refresh_connections(cx),
                _ => {}
            }
        }
        self.was_active = active;
        self.paint = Paint::of(&self.draft.appearance.theme, self.light(cx));
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 2. * CARD_MARGIN).clamp(640., CARD_WIDTH);
        let height = (f32::from(viewport.height) - 2. * CARD_MARGIN).clamp(480., CARD_HEIGHT);
        let card = div()
            .id("onboarding")
            .debug_selector(|| "onboarding".into())
            .key_context("Onboarding")
            .track_focus(&self.focus)
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(CARD_RADIUS))
            .border_1()
            .border_color(content(0.13))
            .shadow(vec![
                gpui::BoxShadow::new(px(0.), px(30.), gpui::black().opacity(0.45))
                    .blur_radius(px(70.))
                    .spread_radius(px(-10.)),
            ])
            .overflow_hidden()
            .bg(self.paint.surface)
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(content(1.))
            .font_family(crate::fonts::UI);
        // Welcome is the card's own page: the backdrop and nothing beside it.
        if self.step == Step::Welcome {
            return card.child(self.welcome_step(cx));
        }
        let body = match self.step {
            Step::Welcome => unreachable!("drawn above"),
            Step::Migrate => self.migrate_step(cx),
            Step::Appearance => self.appearance_step(cx),
            Step::Layout => self.layout_step(cx),
            Step::Agents => self.agents_step(cx),
            Step::Projects => self.projects_step(cx),
            Step::Setup => self.setup_step(cx),
            Step::Connections => self.connections_step(cx),
            Step::Plugins => self.plugins_step(cx),
            Step::Review => self.review_step(cx),
        };
        card.child(
            div().size_full().flex().child(self.rail(cx)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().flex().child(body))
                    .child(self.footer(cx)),
            ),
        )
        .children(self.plugin_sheet(cx))
    }
}
