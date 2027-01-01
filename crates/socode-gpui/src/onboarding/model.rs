//! What the onboarding works on, apart from how it is drawn: a snapshot of
//! what is saved when it opens ([`Saved`]), the choices made since
//! ([`Draft`]), and the differences between the two ([`Change`]), which is
//! all that finishing applies. Nothing here touches the app; the shell applies
//! the changes (`shell/onboard.rs`).
use super::migrate::{BrowserPick, MonocodePick, ToolPick};
use crate::settings::{Preferences, SIDEBAR_APPS, SidebarPlace};
use socode_core::code::run::{ProjectRuns, RunConfig};
use socode_core::db::source::DataSource;
use socode_core::files::path_key;
use socode_core::migrate::{ApiCollection, ApiEnvironment, Shortcut};
use socode_core::project_scan::{FoundDatabase, Missing, Scan, SuggestedGroup, Suggestion};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The setup of no single project: what every one of them sees.
pub(crate) const EVERYWHERE: &str = "";

/// How the onboarding was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A fresh install: every step, nothing saved yet.
    First,
    /// "Onboard: set up SOCode": every step, starting from what is saved.
    Again,
    /// "Onboard: set up <project>": the project's setup alone.
    Project(String),
}

impl Mode {
    pub(crate) fn again(&self) -> bool {
        !matches!(self, Mode::First)
    }
}

/// The steps, in rail order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Welcome,
    Migrate,
    Appearance,
    Layout,
    Agents,
    Projects,
    Setup,
    Connections,
    Plugins,
    Review,
}

impl Step {
    pub(crate) const ALL: [Step; 10] = [
        Step::Welcome,
        Step::Migrate,
        Step::Appearance,
        Step::Layout,
        Step::Agents,
        Step::Projects,
        Step::Setup,
        Step::Connections,
        Step::Plugins,
        Step::Review,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Migrate => "Migrate",
            Step::Appearance => "Appearance",
            Step::Layout => "Layout",
            Step::Agents => "Agents",
            Step::Projects => "Projects",
            Step::Setup => "Project setup",
            Step::Connections => "Connections",
            Step::Plugins => "Plugins",
            Step::Review => "Review",
        }
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Step::Welcome => "welcome",
            Step::Migrate => "migrate",
            Step::Appearance => "appearance",
            Step::Layout => "layout",
            Step::Agents => "agents",
            Step::Projects => "projects",
            Step::Setup => "setup",
            Step::Connections => "connections",
            Step::Plugins => "plugins",
            Step::Review => "review",
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Step::Welcome => "home-01",
            Step::Migrate => "login-01",
            Step::Appearance => "palette",
            Step::Layout => "panel-left",
            Step::Agents => "bot",
            Step::Projects => "folder-01",
            Step::Setup => "sliders",
            Step::Connections => "internet",
            Step::Plugins => "puzzle",
            Step::Review => "check-circle",
        }
    }

    /// The steps a mode shows.
    pub(crate) fn of(mode: &Mode) -> Vec<Step> {
        match mode {
            Mode::Project(_) => vec![Step::Setup, Step::Review],
            _ => Step::ALL.to_vec(),
        }
    }
}

/// `Preferences::transcript_layout` for prompts at full width.
const WIDE_PROMPTS: &str = "full";

/// What the Layout step sets besides where each app goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Layout {
    pub search: bool,
    pub chats: bool,
    pub activity: bool,
    pub compact: bool,
    pub monos: bool,
    /// Project tools on the right edge instead of in the title bar.
    pub tool_bar: bool,
    /// The user's prompts as wide as the answers instead of as bubbles.
    pub wide_prompts: bool,
}

impl Layout {
    pub(crate) fn of(prefs: &Preferences) -> Self {
        Self {
            search: prefs.sidebar_search,
            chats: prefs.chats,
            activity: prefs.sidebar_activity,
            compact: prefs.compact_session_cards,
            monos: prefs.monos,
            tool_bar: prefs.tool_window_bar,
            wide_prompts: prefs.transcript_layout != "chat",
        }
    }

    pub(crate) fn apply(self, prefs: &mut Preferences) {
        let was = Self::of(prefs);
        prefs.sidebar_search = self.search;
        prefs.chats = self.chats;
        prefs.sidebar_activity = self.activity;
        prefs.compact_session_cards = self.compact;
        prefs.monos = self.monos;
        prefs.tool_window_bar = self.tool_bar;
        if was.wide_prompts != self.wide_prompts {
            prefs.transcript_layout = if self.wide_prompts {
                WIDE_PROMPTS
            } else {
                "chat"
            }
            .into();
        }
    }

    /// What differs from `was`, in words.
    fn since(self, was: Self) -> String {
        let shown = |on: bool| if on { "shown" } else { "hidden" };
        let mut parts = Vec::new();
        for (now, before, name) in [
            (self.search, was.search, "search field"),
            (self.chats, was.chats, "Chats"),
            (self.activity, was.activity, "working agents"),
            (self.monos, was.monos, "Monos"),
        ] {
            if now != before {
                parts.push(format!("{name} {}", shown(now)));
            }
        }
        if self.compact != was.compact {
            let size = if self.compact { "compact" } else { "roomy" };
            parts.push(format!("{size} sessions"));
        }
        if self.tool_bar != was.tool_bar {
            parts.push(format!(
                "project tools {}",
                if self.tool_bar {
                    "on the right edge"
                } else {
                    "in the title bar"
                }
            ));
        }
        if self.wide_prompts != was.wide_prompts {
            parts.push(format!(
                "prompts {}",
                if self.wide_prompts {
                    "at full width"
                } else {
                    "as bubbles"
                }
            ));
        }
        capitalized(&parts.join(", "))
    }
}

/// The look the Appearance step edits; applied to the app as it is picked.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Appearance {
    /// `system`, `dark` or `light` (`Preferences::theme`).
    pub mode: String,
    /// A palette id (`Preferences::workspace_theme`).
    pub theme: String,
    pub scale: u32,
    /// The chat background photo (`Preferences::chat_background`).
    pub photo: Option<String>,
}

impl Appearance {
    pub(crate) fn of(prefs: &Preferences) -> Self {
        Self {
            mode: prefs.theme.clone(),
            theme: prefs.workspace_theme.clone(),
            scale: prefs.ui_scale,
            photo: prefs.chat_background.clone(),
        }
    }

    /// Writes this look into `prefs`, touching only what differs, so an
    /// unchanged look leaves `prefs` exactly as it was.
    pub(crate) fn apply(&self, prefs: &mut Preferences) {
        if prefs.theme != self.mode {
            prefs.theme = self.mode.clone();
        }
        if prefs.workspace_theme != self.theme {
            prefs.apply_workspace_theme(self.theme.clone());
        }
        if prefs.ui_scale != self.scale {
            prefs.ui_scale = self.scale;
        }
        if prefs.chat_background != self.photo {
            prefs.chat_background = self.photo.clone();
        }
    }
}

/// What is saved when the onboarding opens.
#[derive(Clone, Debug, Default)]
pub(crate) struct Saved {
    pub prefs: Preferences,
    /// The sidebar's projects, without Chats.
    pub projects: Vec<String>,
    pub runs: BTreeMap<String, ProjectRuns>,
    pub sources: Vec<DataSource>,
}

/// A folder the Projects step offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub path: String,
    pub name: String,
    /// Bundled file icon keys of what it is made of, most telling first.
    pub techs: Vec<String>,
    /// Where it was found, which the step groups by: "In the sidebar",
    /// "~/Dev", "Recent".
    pub note: String,
    /// When its repository last changed, Unix seconds.
    pub changed: Option<i64>,
    pub ticked: bool,
    /// The apps it was ticked for in Migrate.
    pub from: Vec<&'static str>,
}

impl Candidate {
    /// It goes into the sidebar, or stays there.
    pub(crate) fn on(&self) -> bool {
        self.ticked || !self.from.is_empty()
    }
}

/// A suggested action of a project, and what becomes of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ActionPick {
    pub suggestion: Suggestion,
    pub ticked: bool,
    /// One of the project's saved actions runs the same command already.
    pub saved: bool,
}

/// One technology's suggestions, as the step lists them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TechPicks {
    pub name: String,
    pub icon: String,
    pub folder: String,
    /// The app Migrate took them from.
    pub from: Option<&'static str>,
    pub actions: Vec<ActionPick>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupPick {
    pub group: SuggestedGroup,
    pub ticked: bool,
    pub saved: bool,
}

/// A database the project points at, and what becomes of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DbPick {
    pub found: FoundDatabase,
    pub ticked: bool,
    /// Already one of the saved data sources.
    pub saved: bool,
}

impl DbPick {
    /// "localhost:5432", or the tunnel it goes through.
    pub(crate) fn place(&self) -> String {
        self.found.source.address()
    }
}

/// One project's Actions and Databases.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Setup {
    /// False until its scan has answered.
    pub scanned: bool,
    pub techs: Vec<TechPicks>,
    pub groups: Vec<GroupPick>,
    pub databases: Vec<DbPick>,
}

/// One of the project's saved actions runs this already.
pub(super) fn runs_already(runs: Option<&ProjectRuns>, s: &Suggestion) -> bool {
    runs.is_some_and(|runs| {
        (runs.configs.iter())
            .any(|c| c.command.trim() == s.command.trim() && c.cwd.trim() == s.folder.trim())
    })
}

impl Setup {
    /// How much is ticked and not saved yet.
    pub(crate) fn ticked(&self) -> usize {
        let actions = (self.techs.iter())
            .flat_map(|t| &t.actions)
            .filter(|p| p.ticked && !p.saved)
            .count();
        let groups = (self.groups.iter())
            .filter(|p| p.ticked && !p.saved)
            .count();
        actions + groups + self.new_databases().count()
    }

    /// The ticked databases that are not saved yet, with their places.
    pub(crate) fn new_databases(&self) -> impl Iterator<Item = (usize, &DbPick)> {
        (self.databases.iter().enumerate()).filter(|(_, p)| p.ticked && !p.saved)
    }

    /// Marks what `runs` and `sources` hold by now.
    fn mark_saved(&mut self, runs: Option<&ProjectRuns>, sources: &[DataSource]) {
        for pick in self.techs.iter_mut().flat_map(|t| &mut t.actions) {
            pick.saved = runs_already(runs, &pick.suggestion);
        }
        for pick in &mut self.groups {
            pick.saved =
                runs.is_some_and(|runs| runs.groups.iter().any(|g| g.name == pick.group.name));
        }
        for pick in &mut self.databases {
            pick.saved = sources
                .iter()
                .any(|s| s.same_connection(&pick.found.source));
        }
    }

    /// The picks for `scan`, against what `runs` and `sources` hold: saved
    /// ones are marked and left alone, and nothing else is ticked until the
    /// user ticks it.
    pub(crate) fn from_scan(
        project: &str,
        scan: Scan,
        runs: Option<&ProjectRuns>,
        sources: &[DataSource],
    ) -> Self {
        let techs = (scan.technologies.into_iter())
            .filter(|t| !t.suggestions.is_empty())
            .map(|t| TechPicks {
                name: t.name,
                icon: t.icon,
                folder: t.folder,
                from: None,
                actions: (t.suggestions.into_iter())
                    .map(|suggestion| {
                        let saved = runs_already(runs, &suggestion);
                        ActionPick {
                            ticked: false,
                            saved,
                            suggestion,
                        }
                    })
                    .collect(),
            })
            .collect();
        let groups = (scan.groups.into_iter())
            .map(|group| {
                let saved =
                    runs.is_some_and(|runs| runs.groups.iter().any(|g| g.name == group.name));
                GroupPick {
                    ticked: false,
                    saved,
                    group,
                }
            })
            .collect();
        // The project's saved sources first, as Saved; then what was found.
        let key = path_key(project);
        let mut databases: Vec<DbPick> = (sources.iter())
            .filter(|s| s.projects.iter().any(|p| path_key(p) == key))
            .map(|source| DbPick {
                found: FoundDatabase {
                    source: source.clone(),
                    password: None,
                    origin: "Saved data source".into(),
                    missing: Vec::new(),
                },
                ticked: true,
                saved: true,
            })
            .collect();
        databases.extend(scan.databases.into_iter().map(|found| {
            let saved = sources.iter().any(|s| s.same_connection(&found.source));
            DbPick {
                ticked: false,
                saved,
                found,
            }
        }));
        Self {
            scanned: true,
            techs,
            groups,
            databases,
        }
    }
}

/// A plugin to install at the end, with the access the user allowed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PluginPick {
    pub key: String,
    pub name: String,
    pub version: String,
    /// The fingerprint of the access shown when it was picked.
    pub fingerprint: String,
}

/// The choices made so far.
#[derive(Clone, Debug)]
pub(crate) struct Draft {
    pub appearance: Appearance,
    pub default_agent: Option<String>,
    pub candidates: Vec<Candidate>,
    /// By project path; [`EVERYWHERE`] is what Migrate brings for all.
    pub setups: BTreeMap<String, Setup>,
    /// The API collections each project takes: the app's id, and the
    /// collection's place in it.
    pub collections: BTreeMap<String, BTreeSet<(&'static str, usize)>>,
    /// Each sidebar app's place, in `SIDEBAR_APPS` order.
    pub places: Vec<(String, SidebarPlace)>,
    pub layout: Layout,
    pub notifications: bool,
    /// The apps Migrate found, with their ticks.
    pub sources: Vec<super::migrate::Source>,
    pub plugins: Vec<PluginPick>,
    /// Agents kept running between turns (`Preferences::idle_agents`).
    pub idle_agents: u32,
    /// Minutes an idle agent waits; 0 is never
    /// (`Preferences::idle_agent_minutes`).
    pub idle_agent_minutes: u32,
}

impl Draft {
    /// Everything as it is saved now: running Done straight away changes
    /// nothing. Saved projects come ticked.
    pub(crate) fn from_saved(saved: &Saved) -> Self {
        Self {
            appearance: Appearance::of(&saved.prefs),
            default_agent: saved.prefs.default_provider.clone(),
            candidates: (saved.projects.iter())
                .map(|path| Candidate {
                    path: path.clone(),
                    name: crate::workspace::project_name(path),
                    techs: Vec::new(),
                    note: "In the sidebar".into(),
                    changed: None,
                    ticked: true,
                    from: Vec::new(),
                })
                .collect(),
            setups: BTreeMap::new(),
            collections: BTreeMap::new(),
            places: places_of(&saved.prefs),
            layout: Layout::of(&saved.prefs),
            notifications: saved.prefs.notifications,
            sources: Vec::new(),
            plugins: Vec::new(),
            idle_agents: saved.prefs.idle_agents,
            idle_agent_minutes: saved.prefs.idle_agent_minutes,
        }
    }

    /// The projects that go into the sidebar, in list order.
    pub(crate) fn chosen(&self) -> Vec<&Candidate> {
        self.candidates.iter().filter(|c| c.on()).collect()
    }

    /// Where the project at `path` is in the list.
    pub(crate) fn position(&self, path: &str) -> Option<usize> {
        let key = path_key(path);
        (self.candidates.iter()).position(|c| path_key(&c.path) == key)
    }

    /// Adds folders the step found, after those listed; one already listed
    /// keeps its tick and gains what is known about it.
    pub(crate) fn offer(&mut self, found: Vec<Candidate>) {
        for candidate in found {
            let key = path_key(&candidate.path);
            match (self.candidates.iter_mut()).find(|c| path_key(&c.path) == key) {
                Some(known) => {
                    if known.techs.is_empty() {
                        known.techs = candidate.techs;
                    }
                    known.changed = known.changed.or(candidate.changed);
                }
                None => self.candidates.push(candidate),
            }
        }
    }

    /// Whether the Layout step is as a fresh install has it.
    pub(crate) fn default_layout(&self) -> bool {
        let fresh = Preferences::fresh_install();
        self.layout == Layout::of(&fresh) && self.places == places_of(&fresh)
    }

    /// The setups that count: what every project sees, and each chosen
    /// project's.
    pub(crate) fn setups_used(&self) -> impl Iterator<Item = (&str, &Setup)> {
        (self.setups.get_key_value(EVERYWHERE).into_iter())
            .chain((self.chosen().into_iter()).filter_map(|c| self.setups.get_key_value(&c.path)))
            .map(|(project, setup)| (project.as_str(), setup))
    }

    /// How many actions, groups and databases are ticked in the projects
    /// chosen.
    pub(crate) fn setup_count(&self) -> usize {
        self.setups_used().map(|(_, setup)| setup.ticked()).sum()
    }

    /// Moves the choices onto a newer saved state: what was left as it was
    /// follows what is saved now, and what was chosen stays.
    pub(crate) fn rebase(&mut self, was: &Saved, now: &Saved) {
        fn follow<T: PartialEq>(mine: &mut T, was: T, now: T) {
            if *mine == was {
                *mine = now;
            }
        }
        let (before, after) = (Self::from_saved(was), Self::from_saved(now));
        follow(&mut self.appearance, before.appearance, after.appearance);
        // No agent saved is no reason to forget the one found here.
        if after.default_agent.is_some() {
            follow(
                &mut self.default_agent,
                before.default_agent,
                after.default_agent,
            );
        }
        follow(&mut self.places, before.places, after.places);
        follow(&mut self.layout, before.layout, after.layout);
        follow(
            &mut self.notifications,
            before.notifications,
            after.notifications,
        );
        follow(&mut self.idle_agents, before.idle_agents, after.idle_agents);
        follow(
            &mut self.idle_agent_minutes,
            before.idle_agent_minutes,
            after.idle_agent_minutes,
        );
        let holds = |saved: &Saved, path: &str| {
            let key = path_key(path);
            saved.projects.iter().any(|p| path_key(p) == key)
        };
        // Added to the sidebar meanwhile, or taken out of it.
        for path in now.projects.iter().filter(|p| !holds(was, p)) {
            match self.position(path) {
                Some(at) => self.candidates[at].ticked = true,
                None => self
                    .candidates
                    .extend((after.candidates.iter()).find(|c| &c.path == path).cloned()),
            }
        }
        for candidate in &mut self.candidates {
            if holds(was, &candidate.path) && !holds(now, &candidate.path) {
                candidate.ticked = false;
            }
        }
        for (project, setup) in &mut self.setups {
            setup.mark_saved(now.runs.get(project), &now.sources);
        }
    }

    pub(crate) fn place(&self, app: &str) -> SidebarPlace {
        (self.places.iter())
            .find(|(id, _)| id == app)
            .map_or(SidebarPlace::Menu, |(_, place)| *place)
    }

    pub(crate) fn set_place(&mut self, app: &str, place: SidebarPlace) {
        if let Some(slot) = self.places.iter_mut().find(|(id, _)| id == app) {
            slot.1 = place;
        }
    }
}

/// Each sidebar app's place in `prefs`, in `SIDEBAR_APPS` order.
pub(crate) fn places_of(prefs: &Preferences) -> Vec<(String, SidebarPlace)> {
    SIDEBAR_APPS
        .iter()
        .map(|&(app, ..)| (app.to_owned(), prefs.sidebar_place(app)))
        .collect()
}

/// One difference Done applies.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Change {
    AddProject(String),
    /// Out of the sidebar; its sessions stay.
    RemoveProject(String),
    AddAction {
        project: String,
        config: Box<RunConfig>,
    },
    AddGroup {
        project: String,
        group: SuggestedGroup,
    },
    AddDatabase {
        project: String,
        source: Box<DataSource>,
        password: Option<String>,
        /// What it still lacks, to say so.
        missing: Vec<Missing>,
    },
    /// API collections and the environments that go with them, as files of
    /// the project.
    AddCollections {
        project: String,
        collections: Vec<Arc<ApiCollection>>,
        environments: Vec<Arc<ApiEnvironment>>,
    },
    Mode(String),
    Theme {
        from: String,
        to: String,
    },
    Scale(u32),
    Photo(Option<String>),
    DefaultAgent(String),
    Place {
        app: String,
        to: SidebarPlace,
    },
    Layout {
        from: Layout,
        to: Layout,
    },
    Notifications(bool),
    ImportMonocode(MonocodePick),
    ImportBrowser(BrowserPick),
    ImportTool(ToolPick),
    /// Shortcuts of an editor, by the app's name.
    Shortcuts {
        from: &'static str,
        shortcuts: Vec<Shortcut>,
    },
    InstallPlugin(PluginPick),
    /// Agents kept ready between turns.
    IdleAgents(u32),
    /// Minutes an idle agent waits; 0 is never.
    IdleTimeout(u32),
}

pub(super) fn theme_label(id: &str) -> String {
    crate::settings::theme_options()
        .into_iter()
        .find(|(theme, ..)| theme == id)
        .map_or_else(|| id.to_owned(), |(_, label, ..)| label)
}

fn place_label(place: SidebarPlace) -> &'static str {
    match place {
        SidebarPlace::Top => "the sidebar",
        SidebarPlace::Projects => "each project",
        SidebarPlace::Menu => "the More menu",
    }
}

/// "a, b and c", or "a, b and 3 more" past `most`.
pub(crate) fn listed(names: &[impl AsRef<str>], most: usize) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    if names.len() > most {
        return format!(
            "{} and {} more",
            names[..most].join(", "),
            names.len() - most
        );
    }
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

impl Change {
    /// What it does, on one line.
    pub(crate) fn line(&self) -> String {
        let name = |path: &str| crate::workspace::project_name(path);
        match self {
            Change::AddProject(path) => format!("Add project {} to the sidebar", name(path)),
            Change::RemoveProject(path) => format!(
                "Take project {} out of the sidebar; its sessions are kept",
                name(path)
            ),
            Change::AddAction { project, config } => {
                format!("Add action {} to {}", config.label(), name(project))
            }
            Change::AddGroup { project, group } => {
                format!("Add group {} to {}", group.name, name(project))
            }
            Change::AddDatabase {
                project,
                source,
                missing,
                ..
            } => {
                let to = if project == EVERYWHERE {
                    "every project".to_owned()
                } else {
                    name(project)
                };
                let mut line = format!("Add database {} to {to}", source.name);
                if !missing.is_empty() {
                    let missing: Vec<&str> = missing.iter().map(|m| m.label()).collect();
                    line.push_str(&format!(" ({} missing)", missing.join(", ")));
                }
                line
            }
            Change::AddCollections {
                project,
                collections,
                ..
            } => {
                let names: Vec<&str> = collections.iter().map(|c| c.name.as_str()).collect();
                format!(
                    "Add API collections {} to {}",
                    listed(&names, 3),
                    name(project)
                )
            }
            Change::Mode(mode) => format!("Mode: {}", capitalized(mode)),
            Change::Theme { from, to } => {
                format!("Theme: {} → {}", theme_label(from), theme_label(to))
            }
            Change::Scale(scale) => format!("Interface size: {scale}%"),
            Change::Photo(Some(_)) => "Your photo behind chats".into(),
            Change::Photo(None) => "No photo behind chats".into(),
            Change::DefaultAgent(id) => format!(
                "New sessions use {}",
                socode_core::provider::Kind::from_id(id).label()
            ),
            Change::Place { app, to } => {
                let label = SIDEBAR_APPS
                    .iter()
                    .find(|(id, ..)| id == app)
                    .map_or(app.as_str(), |(_, label, ..)| label);
                format!("{label} moves to {}", place_label(*to))
            }
            Change::Layout { from, to } => to.since(*from),
            Change::Notifications(on) => {
                format!("Notifications {}", if *on { "on" } else { "off" })
            }
            Change::ImportMonocode(pick) => {
                let what: Vec<&str> = [
                    (pick.sessions, "sessions"),
                    (pick.notes, "notes"),
                    (pick.automations, "automations"),
                ]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect();
                format!("Bring over MonoCode's {}", listed(&what, 3))
            }
            Change::ImportBrowser(pick) => {
                let what: Vec<&str> = [
                    (pick.bookmarks, "bookmarks"),
                    (pick.tabs, "open tabs"),
                    (pick.passwords, "passwords"),
                    (pick.cookies, "cookies"),
                ]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect();
                format!(
                    "Bring over {} from {} ({})",
                    listed(&what, 4),
                    pick.browser.label(),
                    pick.profile
                )
            }
            Change::ImportTool(pick) => {
                let what: Vec<&str> = [
                    (pick.sessions, "sessions"),
                    (pick.automations, "automations"),
                ]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect();
                format!("Bring over {} from {}", listed(&what, 2), pick.app.name())
            }
            Change::Shortcuts { from, shortcuts } => {
                format!("Use {} keyboard shortcuts from {from}", shortcuts.len())
            }
            Change::InstallPlugin(pick) => format!("Install {}", pick.name),
            Change::IdleAgents(0) => "No agents kept ready: every turn starts its agent".into(),
            Change::IdleAgents(agents) => format!(
                "Keep {} ready between turns",
                crate::settings::idle_agents_label(*agents)
            ),
            Change::IdleTimeout(0) => {
                "Idle agents wait for their next turn without a time limit".into()
            }
            Change::IdleTimeout(minutes) => format!(
                "Idle agents stop after {}",
                crate::settings::idle_timeout_label(*minutes)
            ),
        }
    }

    /// The step it was chosen in.
    pub(crate) fn step(&self) -> Step {
        match self {
            Change::AddProject(_) | Change::RemoveProject(_) => Step::Projects,
            Change::AddAction { .. }
            | Change::AddGroup { .. }
            | Change::AddDatabase { .. }
            | Change::AddCollections { .. } => Step::Setup,
            Change::Mode(_) | Change::Theme { .. } | Change::Scale(_) | Change::Photo(_) => {
                Step::Appearance
            }
            Change::DefaultAgent(_) | Change::IdleAgents(_) | Change::IdleTimeout(_) => {
                Step::Agents
            }
            Change::Place { .. } | Change::Layout { .. } => Step::Layout,
            Change::Notifications(_) => Step::Connections,
            Change::ImportMonocode(_)
            | Change::ImportBrowser(_)
            | Change::ImportTool(_)
            | Change::Shortcuts { .. } => Step::Migrate,
            Change::InstallPlugin(_) => Step::Plugins,
        }
    }

    /// The project a project-only run may change.
    fn project(&self) -> Option<&str> {
        match self {
            Change::AddAction { project, .. }
            | Change::AddGroup { project, .. }
            | Change::AddDatabase { project, .. }
            | Change::AddCollections { project, .. } => {
                Some(project.as_str()).filter(|p| *p != EVERYWHERE)
            }
            _ => None,
        }
    }
}

/// What a project's setup adds.
fn setup_changes(project: &str, setup: &Setup, changes: &mut Vec<Change>) {
    for tech in &setup.techs {
        for pick in tech.actions.iter().filter(|p| p.ticked && !p.saved) {
            let s = &pick.suggestion;
            changes.push(Change::AddAction {
                project: project.to_owned(),
                config: Box::new(RunConfig {
                    name: s.name.clone(),
                    command: s.command.clone(),
                    cwd: s.folder.clone(),
                    env: s.env.clone(),
                    icon: s.icon.clone(),
                    shell: true,
                    ready: s.ready,
                    ..RunConfig::default()
                }),
            });
        }
    }
    for pick in setup.groups.iter().filter(|p| p.ticked && !p.saved) {
        changes.push(Change::AddGroup {
            project: project.to_owned(),
            group: pick.group.clone(),
        });
    }
    for pick in setup.databases.iter().filter(|p| p.ticked && !p.saved) {
        let mut source = pick.found.source.clone();
        // Passwords always go to the Keychain.
        source.save_password = true;
        if source.id.is_empty() {
            source.id = DataSource::new(String::new()).id;
        }
        // Found in the project's files: it belongs to the project. One from
        // the shell's set-up serves every project.
        if project != EVERYWHERE
            && source.projects.is_empty()
            && !pick.found.origin.starts_with('~')
        {
            source.projects = vec![project.to_owned()];
        }
        changes.push(Change::AddDatabase {
            project: project.to_owned(),
            source: Box::new(source),
            password: pick.found.password.clone(),
            missing: pick.found.missing.clone(),
        });
    }
}

/// The differences between what is saved and what was chosen, in the order
/// Done lists them. Empty when nothing was changed.
pub(crate) fn changes(mode: &Mode, saved: &Saved, draft: &Draft) -> Vec<Change> {
    let mut changes = Vec::new();
    if let Mode::Project(project) = mode {
        if let Some(setup) = draft.setups.get(project) {
            setup_changes(project, setup, &mut changes);
        }
        return changes;
    }
    let in_sidebar = |path: &str| {
        let key = path_key(path);
        saved.projects.iter().any(|p| path_key(p) == key)
    };
    for candidate in &draft.candidates {
        if candidate.on() && !in_sidebar(&candidate.path) {
            changes.push(Change::AddProject(candidate.path.clone()));
        }
    }
    for project in &saved.projects {
        let key = path_key(project);
        let kept = (draft.candidates.iter()).any(|c| c.on() && path_key(&c.path) == key);
        if !kept {
            changes.push(Change::RemoveProject(project.clone()));
        }
    }
    for (project, setup) in draft.setups_used() {
        setup_changes(project, setup, &mut changes);
    }
    changes.extend(draft.collection_changes());
    let was = Appearance::of(&saved.prefs);
    let now = &draft.appearance;
    if was.mode != now.mode {
        changes.push(Change::Mode(now.mode.clone()));
    }
    if was.theme != now.theme {
        changes.push(Change::Theme {
            from: was.theme.clone(),
            to: now.theme.clone(),
        });
    }
    if was.scale != now.scale {
        changes.push(Change::Scale(now.scale));
    }
    if was.photo != now.photo {
        changes.push(Change::Photo(now.photo.clone()));
    }
    if let Some(agent) = &draft.default_agent
        && saved.prefs.default_provider.as_ref() != Some(agent)
    {
        changes.push(Change::DefaultAgent(agent.clone()));
    }
    for (app, place) in &draft.places {
        if saved.prefs.sidebar_place(app) != *place {
            changes.push(Change::Place {
                app: app.clone(),
                to: *place,
            });
        }
    }
    let from = Layout::of(&saved.prefs);
    if draft.layout != from {
        changes.push(Change::Layout {
            from,
            to: draft.layout,
        });
    }
    if draft.notifications != saved.prefs.notifications {
        changes.push(Change::Notifications(draft.notifications));
    }
    if draft.idle_agents != saved.prefs.idle_agents {
        changes.push(Change::IdleAgents(draft.idle_agents));
    }
    if draft.idle_agent_minutes != saved.prefs.idle_agent_minutes {
        changes.push(Change::IdleTimeout(draft.idle_agent_minutes));
    }
    changes.extend(super::migrate::changes(&draft.sources));
    changes.extend(draft.plugins.iter().cloned().map(Change::InstallPlugin));
    // A project-only change for a project that is not kept would be lost.
    changes.retain(|change| {
        change.project().is_none_or(|project| {
            let key = path_key(project);
            draft
                .chosen()
                .iter()
                .any(|candidate| path_key(&candidate.path) == key)
        })
    });
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved_with(projects: &[&str]) -> Saved {
        Saved {
            prefs: Preferences::fresh_install(),
            projects: projects.iter().map(|p| p.to_string()).collect(),
            ..Saved::default()
        }
    }

    #[test]
    fn onboard_rerun_from_what_is_saved_changes_nothing() {
        let saved = saved_with(&["/work/a", "/work/b"]);
        let draft = Draft::from_saved(&saved);
        assert!(changes(&Mode::Again, &saved, &draft).is_empty());
        // The same look written back leaves the preferences as they were.
        let mut prefs = saved.prefs.clone();
        draft.appearance.apply(&mut prefs);
        assert_eq!(prefs, saved.prefs);
    }

    #[test]
    fn onboard_rerun_lists_an_added_and_a_removed_project() {
        let saved = saved_with(&["/work/a", "/work/b"]);
        let mut draft = Draft::from_saved(&saved);
        draft.offer(vec![Candidate {
            path: "/work/c".into(),
            name: "c".into(),
            techs: vec![],
            note: "~/Dev".into(),
            changed: None,
            ticked: true,
            from: vec![],
        }]);
        draft.candidates[1].ticked = false;
        let changes = changes(&Mode::Again, &saved, &draft);
        assert_eq!(
            changes,
            vec![
                Change::AddProject("/work/c".into()),
                Change::RemoveProject("/work/b".into()),
            ]
        );
        assert_eq!(changes[0].line(), "Add project c to the sidebar");
    }

    #[test]
    fn onboard_lists_the_performance_choices_it_changes() {
        let saved = saved_with(&[]);
        let mut draft = Draft::from_saved(&saved);
        assert_eq!(draft.idle_agents, saved.prefs.idle_agents);
        assert_eq!(draft.idle_agent_minutes, saved.prefs.idle_agent_minutes);
        draft.idle_agents = 10;
        draft.idle_agent_minutes = 0;
        let changes = changes(&Mode::Again, &saved, &draft);
        assert_eq!(
            changes,
            vec![Change::IdleAgents(10), Change::IdleTimeout(0)]
        );
        assert_eq!(changes[0].line(), "Keep 10 agents ready between turns");
        assert_eq!(
            changes[1].line(),
            "Idle agents wait for their next turn without a time limit"
        );
        assert_eq!(
            Change::IdleTimeout(60).line(),
            "Idle agents stop after 1 hour"
        );
    }

    #[test]
    fn onboard_layout_says_what_it_changes_and_writes_only_that() {
        let mut prefs = Preferences::fresh_install();
        let from = Layout::of(&prefs);
        let to = Layout {
            monos: !from.monos,
            wide_prompts: true,
            ..from
        };
        assert_eq!(
            Change::Layout { from, to }.line(),
            "Monos shown, prompts at full width"
        );
        to.apply(&mut prefs);
        assert_eq!(Layout::of(&prefs), to);
        from.apply(&mut prefs);
        assert_eq!(prefs, Preferences::fresh_install());
    }

    #[test]
    fn onboard_long_lists_are_cut_short() {
        assert_eq!(listed(&["a"], 3), "a");
        assert_eq!(listed(&["a", "b", "c"], 3), "a, b and c");
        assert_eq!(listed(&["a", "b", "c", "d"], 2), "a, b and 2 more");
    }

    #[test]
    fn onboard_saved_actions_and_sources_are_not_added_again() {
        let mut runs = ProjectRuns::default();
        runs.add(RunConfig {
            name: "Run".into(),
            command: "cargo run".into(),
            ..RunConfig::default()
        });
        let mut source = DataSource::new("app");
        source.projects = vec!["/work/a".into()];
        let scan = Scan {
            technologies: vec![socode_core::project_scan::Technology {
                id: "rust".into(),
                name: "Rust".into(),
                icon: "rust".into(),
                suggestions: vec![
                    Suggestion {
                        name: "Run".into(),
                        command: "cargo run".into(),
                        sure: true,
                        ..Suggestion::default()
                    },
                    Suggestion {
                        name: "Tests".into(),
                        command: "cargo test".into(),
                        sure: true,
                        ..Suggestion::default()
                    },
                ],
                ..Default::default()
            }],
            ..Scan::default()
        };
        let setup = Setup::from_scan("/work/a", scan, Some(&runs), &[source.clone()]);
        assert!(setup.techs[0].actions[0].saved && !setup.techs[0].actions[0].ticked);
        assert!(!setup.techs[0].actions[1].ticked, "the user ticks it");
        assert!(setup.databases[0].saved);
        let mut saved = saved_with(&["/work/a"]);
        saved.sources = vec![source];
        let mut draft = Draft::from_saved(&saved);
        let mut setup = setup;
        setup.techs[0].actions[1].ticked = true;
        draft.setups.insert("/work/a".into(), setup);
        let changes = changes(&Mode::Again, &saved, &draft);
        assert_eq!(changes.len(), 1);
        assert!(
            matches!(&changes[0], Change::AddAction { config, .. } if config.command == "cargo test" && config.shell)
        );
    }
}
