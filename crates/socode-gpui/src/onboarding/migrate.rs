//! What the Migrate step can bring over from the other apps on this
//! computer, and what of it the user ticked. An app is listed when its data
//! exists. Nothing starts ticked, and nothing here writes: Done turns the
//! ticks into [`Change`]s.
use super::model::{ActionPick, Change, DbPick, Draft, EVERYWHERE, Saved, TechPicks, runs_already};
use socode_core::browser::import::{InstalledBrowser, SourceBrowser, SourceProfile};
use socode_core::migrate::{ApiCollection, Found, Tool};
use socode_core::project_scan::Suggestion;
use socode_core::store::MonocodeData;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

/// Sessions count as recent for this long.
pub(crate) const RECENT_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum App {
    Monocode,
    Tool(Tool),
    Browser(SourceBrowser),
}

impl App {
    pub(crate) fn id(self) -> &'static str {
        match self {
            App::Monocode => "monocode",
            App::Tool(tool) => tool.id(),
            App::Browser(browser) => browser.id(),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            App::Monocode => "MonoCode",
            App::Tool(tool) => tool.label(),
            App::Browser(browser) => browser.label(),
        }
    }

    pub(crate) fn group(self) -> &'static str {
        match self {
            App::Tool(Tool::Postman | Tool::Insomnia | Tool::TablePlus | Tool::DBeaver) => {
                "API and databases"
            }
            App::Monocode | App::Tool(_) => "Coding tools",
            App::Browser(_) => "Browsers",
        }
    }

    /// The title of the notice that its data has arrived.
    pub(crate) fn imported(self) -> &'static str {
        match self {
            App::Tool(Tool::Orca) => "Imported from Orca",
            App::Tool(Tool::Superset) => "Imported from Superset",
            App::Tool(Tool::Conductor) => "Imported from Conductor",
            App::Tool(Tool::ClaudeCode) => "Imported from Claude Code",
            App::Tool(Tool::Codex) => "Imported from Codex",
            App::Tool(Tool::Cursor) => "Imported from Cursor",
            _ => "Import finished",
        }
    }

    /// What it is called in the Applications folder.
    pub(crate) fn bundle(self) -> &'static str {
        match self {
            App::Browser(SourceBrowser::Brave) => "Brave Browser",
            App::Tool(Tool::VsCode) => "Visual Studio Code",
            app => app.name(),
        }
    }

    /// The agent it is, for one without an app of its own.
    pub(crate) fn agent(self) -> Option<&'static str> {
        match self {
            App::Tool(Tool::ClaudeCode) => Some("claude"),
            App::Tool(Tool::Codex) => Some("codex"),
            _ => None,
        }
    }

    /// It exports files that can be picked by hand.
    pub(crate) fn exports(self) -> bool {
        matches!(self, App::Tool(Tool::Postman | Tool::Insomnia))
    }

    /// What stays behind, and why.
    pub(crate) fn leaves(self) -> &'static [(&'static str, &'static str)] {
        match self {
            App::Monocode => &[(
                "Settings",
                "you choose how SOCode looks and works in the next steps.",
            )],
            App::Tool(Tool::Orca) => &[
                (
                    "Account tokens",
                    "Orca encrypts them. Sign in again under Connections.",
                ),
                (
                    "Theme and default agent",
                    "you choose them in the next steps.",
                ),
                ("Chats with Orca's bots", "they belong to no project."),
                (
                    "Quick commands that prompt an agent",
                    "SOCode's actions run commands.",
                ),
            ],
            App::Tool(Tool::Superset | Tool::Conductor) => &[
                (
                    "Worktree names",
                    "the worktrees themselves stay where they are.",
                ),
                ("Settings", "you choose them in the next steps."),
            ],
            App::Tool(Tool::ClaudeCode) => &[
                (
                    "MCP servers, skills and CLAUDE.md",
                    "they already work in SOCode. There is nothing to move.",
                ),
                (
                    "Sessions of deleted folders",
                    "they have no project to go to.",
                ),
            ],
            App::Tool(Tool::Codex) => &[
                ("Archived threads", "Codex does not resume them."),
                (
                    "Sessions of deleted folders",
                    "they have no project to go to.",
                ),
            ],
            App::Tool(Tool::Cursor | Tool::VsCode) => &[
                ("Extensions", "SOCode has its own plugins."),
                (
                    "Theme and font",
                    "you choose SOCode's look in the next step.",
                ),
            ],
            App::Tool(Tool::Zed) => &[
                ("Agent threads", "SOCode cannot read them yet."),
                (
                    "Theme and font",
                    "you choose SOCode's look in the next step.",
                ),
            ],
            App::Tool(Tool::Postman) => &[(
                "Tokens and passwords",
                "they stay out of your project files. Type them again.",
            )],
            App::Tool(Tool::Insomnia) => &[
                (
                    "Tokens and passwords",
                    "they stay out of your project files. Type them again.",
                ),
                ("gRPC and WebSocket requests", "SOCode sends HTTP requests."),
            ],
            App::Tool(Tool::TablePlus | Tool::DBeaver) => &[
                ("Passwords", "you type them again on the first connection."),
                (
                    "MySQL and other databases",
                    "SOCode opens PostgreSQL, SQLite, MongoDB and Redis.",
                ),
            ],
            App::Browser(SourceBrowser::Chrome) => &[
                ("Google sign-in", "Google ties it to Chrome. Sign in again."),
                ("Extensions", "add them again from the Chrome Web Store."),
            ],
            App::Browser(_) => &[
                (
                    "Google sign-in",
                    "Google ties it to that browser. Sign in again.",
                ),
                ("Extensions", "add them again from the Chrome Web Store."),
            ],
        }
    }
}

/// A kind of thing an app has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Item {
    Projects,
    Sessions,
    Notes,
    Commands,
    Automations,
    Shortcuts,
    Collections,
    Environments,
    Databases,
    Bookmarks,
    Tabs,
    Passwords,
    Cookies,
}

impl Item {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Item::Projects => "projects",
            Item::Sessions => "sessions",
            Item::Notes => "notes",
            Item::Commands => "commands",
            Item::Automations => "automations",
            Item::Shortcuts => "shortcuts",
            Item::Collections => "collections",
            Item::Environments => "environments",
            Item::Databases => "databases",
            Item::Bookmarks => "bookmarks",
            Item::Tabs => "tabs",
            Item::Passwords => "passwords",
            Item::Cookies => "cookies",
        }
    }

    pub(crate) fn label(self, app: App) -> &'static str {
        match self {
            Item::Projects if matches!(app, App::Tool(Tool::Cursor | Tool::VsCode | Tool::Zed)) => {
                "Recent projects"
            }
            Item::Projects => "Projects",
            Item::Sessions => "Sessions",
            Item::Notes => "Notes",
            Item::Commands => "Quick commands",
            Item::Automations => "Automations",
            Item::Shortcuts => "Keyboard shortcuts",
            Item::Collections => "Collections",
            Item::Environments => "Environments",
            Item::Databases => "Connections",
            // Arc keeps its bookmarks as the pinned tabs of its sidebar.
            Item::Bookmarks if app == App::Browser(SourceBrowser::Arc) => "Pinned tabs",
            Item::Bookmarks => "Bookmarks",
            Item::Tabs => "Open tabs",
            Item::Passwords => "Passwords",
            Item::Cookies => "Cookies",
        }
    }

    /// What to know before ticking it.
    pub(crate) fn note(self, app: App) -> String {
        match self {
            Item::Projects => "Added to your sidebar.".into(),
            Item::Sessions => match app {
                App::Tool(Tool::ClaudeCode | Tool::Codex) => {
                    "They show under the projects in your sidebar, and continue where they stopped."
                        .into()
                }
                _ => format!(
                    "Whole conversations. They show under the projects in your sidebar, and {} keeps \
                     its own copy.",
                    app.name()
                ),
            },
            Item::Commands => "They become actions of their projects.".into(),
            Item::Automations => "Added switched off, so nothing runs twice.".into(),
            Item::Shortcuts => "Those you changed that have a matching SOCode command.".into(),
            Item::Collections => "You choose their projects in Project setup.".into(),
            Item::Environments => {
                "They go with their collections. Secret values stay out of your project files."
                    .into()
            }
            Item::Databases => "Every project sees them.".into(),
            Item::Passwords => "macOS asks for your permission when the import starts.".into(),
            Item::Cookies => {
                "Keeps you signed in to your sites. macOS asks for your permission when the import starts."
                    .into()
            }
            Item::Notes | Item::Bookmarks | Item::Tabs => String::new(),
        }
    }

    /// Whether ticking the whole app ticks it. What reveals the most, and
    /// what would open by itself, the user ticks one by one.
    pub(crate) fn with_the_app(self) -> bool {
        !matches!(
            self,
            Item::Shortcuts | Item::Tabs | Item::Passwords | Item::Cookies
        )
    }
}

/// One browser profile, and how much of each thing it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Profile {
    pub folder: String,
    pub name: String,
    /// `None` when there is nothing, or it cannot be counted.
    pub bookmarks: Option<usize>,
    pub tabs: Option<usize>,
    pub passwords: bool,
    pub cookies: bool,
}

impl Profile {
    /// Reads the counts from the profile's files. Passwords and cookies are
    /// only said to be there: reading them needs the Keychain.
    fn of(found: &SourceProfile) -> Self {
        use socode_core::browser::import::{bookmarks, tabs};
        let some = |count: usize| (count > 0).then_some(count);
        Self {
            folder: found.folder.clone(),
            name: found.name.clone(),
            bookmarks: bookmarks::source(found.browser, &found.dir)
                .and_then(|source| bookmarks::read(&source).ok())
                .and_then(|read| some(read.pages)),
            tabs: (found.has_tabs)
                .then(|| tabs::read_tabs(&found.dir).ok())
                .flatten()
                .and_then(|read| some(read.tabs.len())),
            passwords: found.has_logins,
            cookies: found.has_cookies,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Holds {
    Monocode(MonocodeData),
    Tool {
        found: Arc<Found>,
        /// How many of its sessions are recent.
        recent: usize,
    },
    /// At least one profile.
    Browser(Vec<Profile>),
}

/// An app found on this computer, and its ticks.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub app: App,
    /// Where its data is, as shown.
    pub place: String,
    pub holds: Holds,
    pub ticks: BTreeSet<Item>,
    /// The ticked project folders; [`Item::Projects`] is ticked with them.
    pub projects: BTreeSet<String>,
    /// Every session, instead of the recent ones.
    pub all_sessions: bool,
    /// The browser profile shown and brought over.
    pub profile: usize,
    /// How many of an item were cleared in Project setup.
    pub cleared: BTreeMap<Item, usize>,
    /// The exported files picked by hand that its data is from too.
    pub files: Vec<PathBuf>,
}

impl Source {
    pub(crate) fn new(app: App, place: String, holds: Holds) -> Self {
        Self {
            app,
            place,
            holds,
            ticks: BTreeSet::new(),
            projects: BTreeSet::new(),
            all_sessions: false,
            profile: 0,
            cleared: BTreeMap::new(),
            files: Vec::new(),
        }
    }

    pub(crate) fn found(&self) -> Option<&Arc<Found>> {
        match &self.holds {
            Holds::Tool { found, .. } => Some(found),
            _ => None,
        }
    }

    /// The projects it can add.
    pub(crate) fn offered(&self) -> &[String] {
        match &self.holds {
            Holds::Monocode(data) => &data.projects,
            Holds::Tool { found, .. } => &found.projects,
            Holds::Browser(_) => &[],
        }
    }

    /// Adds what an exported file holds, ticked: it was picked for that.
    pub(crate) fn add_file(&mut self, path: PathBuf, file: Found) -> Result<(), String> {
        let Holds::Tool { found, .. } = &mut self.holds else {
            return Ok(());
        };
        if file.collections.is_empty() && found.collections.is_empty() {
            return Err("It holds only environments. Import its collection first.".into());
        }
        let found = Arc::make_mut(found);
        let at = found.collections.len();
        found.collections.extend(file.collections);
        for environment in file.environments {
            let mut environment = (*environment).clone();
            environment.collection = environment.collection.map(|ix| ix + at);
            found.environments.push(Arc::new(environment));
        }
        if !self.files.contains(&path) {
            self.files.push(path);
        }
        self.ticks.insert(Item::Collections);
        if !self.found().is_some_and(|f| f.environments.is_empty()) {
            self.ticks.insert(Item::Environments);
        }
        Ok(())
    }

    /// The browser profile picked.
    pub(crate) fn chosen_profile(&self) -> Option<&Profile> {
        match &self.holds {
            Holds::Browser(profiles) => profiles.get(self.profile).or(profiles.first()),
            Holds::Monocode(_) | Holds::Tool { .. } => None,
        }
    }

    /// What it has, in the order shown, each with how many when known.
    pub(crate) fn items(&self) -> Vec<(Item, Option<usize>)> {
        match &self.holds {
            Holds::Monocode(data) => [
                (Item::Projects, data.projects.len()),
                (Item::Sessions, data.sessions),
                (Item::Notes, data.notes),
                (Item::Automations, data.automations),
            ]
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(item, count)| (item, Some(count)))
            .collect(),
            Holds::Tool { found, .. } => [
                (Item::Projects, found.projects.len()),
                (Item::Sessions, found.sessions.len()),
                (Item::Commands, found.commands.len()),
                (Item::Automations, found.automations.len()),
                (Item::Shortcuts, found.shortcuts.len()),
                (Item::Collections, found.collections.len()),
                (Item::Environments, found.environments.len()),
                (Item::Databases, found.databases.len()),
            ]
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(item, count)| (item, Some(count)))
            .collect(),
            Holds::Browser(_) => {
                let Some(profile) = self.chosen_profile() else {
                    return Vec::new();
                };
                let mut items = Vec::new();
                items.extend(profile.bookmarks.map(|n| (Item::Bookmarks, Some(n))));
                items.extend(profile.tabs.map(|n| (Item::Tabs, Some(n))));
                items.extend(profile.passwords.then_some((Item::Passwords, None)));
                items.extend(profile.cookies.then_some((Item::Cookies, None)));
                items
            }
        }
    }

    /// The items ticked, of those it has.
    pub(crate) fn chosen(&self) -> Vec<Item> {
        (self.items().into_iter())
            .map(|(item, _)| item)
            .filter(|item| self.ticks.contains(item))
            .collect()
    }

    /// How many of `item` come over as ticked now.
    pub(crate) fn coming(&self, item: Item) -> Option<usize> {
        let count = (self.items().into_iter()).find(|(i, _)| *i == item)?.1?;
        Some(match (&self.holds, item) {
            (_, Item::Projects) => self.projects.len(),
            (Holds::Monocode(data), Item::Sessions) if !self.all_sessions => data.recent_sessions,
            (Holds::Tool { recent, .. }, Item::Sessions) if !self.all_sessions => *recent,
            _ => count.saturating_sub(self.cleared.get(&item).copied().unwrap_or(0)),
        })
    }

    /// The line beside its name: what is ticked, or what it has.
    pub(crate) fn summary(&self) -> String {
        if self.app.exports() && self.items().is_empty() {
            return "import from a file".into();
        }
        let chosen = self.chosen();
        let part = |item: Item, count: Option<usize>| match count {
            Some(n) => {
                let label = item.label(self.app).to_lowercase();
                let label = if n == 1 {
                    label.trim_end_matches('s').to_owned()
                } else {
                    label
                };
                format!("{n} {label}")
            }
            None => item.label(self.app).to_lowercase(),
        };
        let parts: Vec<String> = if chosen.is_empty() {
            (self.items().into_iter())
                .map(|(item, count)| part(item, count))
                .take(2)
                .collect()
        } else {
            (chosen.into_iter())
                .map(|item| part(item, self.coming(item)))
                .take(2)
                .collect()
        };
        parts.join(", ")
    }
}

/// The apps with data for this user, read in the background.
pub(crate) fn find(
    browsers: &[InstalledBrowser],
    home: &std::path::Path,
    now_ms: i64,
    prefs: &crate::settings::Preferences,
) -> Vec<Source> {
    let since = now_ms - RECENT_DAYS * 24 * 60 * 60 * 1000;
    let place = home;
    let home = &*home.to_string_lossy();
    let shown = |path: &std::path::Path| {
        let path = path.to_string_lossy();
        match path.strip_prefix(home) {
            Some(rest) if !home.is_empty() => format!("~{rest}"),
            _ => path.into_owned(),
        }
    };
    let mut found = Vec::new();
    if let Some(path) = socode_core::store::MonocodeSource::installed() {
        match socode_core::store::MonocodeSource::open(&path).and_then(|s| s.data(since)) {
            Ok(data) if !data.is_empty() => found.push(Source::new(
                App::Monocode,
                shown(path.parent().unwrap_or(&path)),
                Holds::Monocode(data),
            )),
            Ok(_) => {}
            Err(error) => log::warn!("onboarding: MonoCode: {error}"),
        }
    }
    for (tool, mut data) in socode_core::migrate::find(place) {
        data.shortcuts = crate::settings::usable_shortcuts(prefs, &data.shortcuts);
        let recent = data.sessions_since(since.max(0) as u64);
        found.push(Source::new(
            App::Tool(tool),
            shown(&tool.place(place)),
            Holds::Tool {
                found: Arc::new(data),
                recent,
            },
        ));
    }
    for browser in browsers {
        let source = Source::new(
            App::Browser(browser.browser),
            shown(&browser.root),
            Holds::Browser(browser.profiles.iter().map(Profile::of).collect()),
        );
        if !source.items().is_empty() || browser.profiles.len() > 1 {
            found.push(source);
        }
    }
    // The order of the groups; within one, as found.
    found.sort_by_key(|source| match source.app.group() {
        "Coding tools" => 0,
        "Browsers" => 1,
        _ => 2,
    });
    found
}

/// What to copy from MonoCode, besides its projects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MonocodePick {
    pub sessions: bool,
    pub all_sessions: bool,
    pub notes: bool,
    pub automations: bool,
}

/// What to copy from a tool in the background: sessions and automations.
#[derive(Clone, Debug)]
pub(crate) struct ToolPick {
    pub app: App,
    pub found: Arc<Found>,
    pub sessions: bool,
    pub all_sessions: bool,
    pub automations: bool,
}

impl PartialEq for ToolPick {
    fn eq(&self, other: &Self) -> bool {
        self.app == other.app
            && self.sessions == other.sessions
            && self.all_sessions == other.all_sessions
            && self.automations == other.automations
            && Arc::ptr_eq(&self.found, &other.found)
    }
}

/// What to bring over from a browser profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrowserPick {
    pub browser: SourceBrowser,
    pub folder: String,
    /// The profile's name, as shown.
    pub profile: String,
    pub bookmarks: bool,
    pub tabs: bool,
    pub passwords: bool,
    pub cookies: bool,
}

/// What the ticks bring over. The projects are not among them, nor what goes
/// through Project setup: those are in the draft like any other.
pub(crate) fn changes(sources: &[Source]) -> Vec<Change> {
    let mut changes = Vec::new();
    for source in sources {
        let chosen = source.chosen();
        let has = |item: Item| chosen.contains(&item);
        match source.app {
            App::Monocode => {
                let pick = MonocodePick {
                    sessions: has(Item::Sessions),
                    all_sessions: source.all_sessions,
                    notes: has(Item::Notes),
                    automations: has(Item::Automations),
                };
                if pick.sessions || pick.notes || pick.automations {
                    changes.push(Change::ImportMonocode(pick));
                }
            }
            App::Tool(_) => {
                let Some(found) = source.found() else {
                    continue;
                };
                let pick = ToolPick {
                    app: source.app,
                    found: found.clone(),
                    sessions: has(Item::Sessions),
                    all_sessions: source.all_sessions,
                    automations: has(Item::Automations),
                };
                if pick.sessions || pick.automations {
                    changes.push(Change::ImportTool(pick));
                }
                if has(Item::Shortcuts) {
                    changes.push(Change::Shortcuts {
                        from: source.app.name(),
                        shortcuts: found.shortcuts.clone(),
                    });
                }
            }
            App::Browser(browser) => {
                if let Some(profile) = source.chosen_profile()
                    && !chosen.is_empty()
                {
                    changes.push(Change::ImportBrowser(BrowserPick {
                        browser,
                        folder: profile.folder.clone(),
                        profile: profile.name.clone(),
                        bookmarks: has(Item::Bookmarks),
                        tabs: has(Item::Tabs),
                        passwords: has(Item::Passwords),
                        cookies: has(Item::Cookies),
                    }));
                }
            }
        }
    }
    changes
}

impl Draft {
    /// The apps something is ticked in.
    pub(crate) fn migrating(&self) -> Vec<&Source> {
        (self.sources.iter())
            .filter(|s| !s.chosen().is_empty())
            .collect()
    }

    /// Ticks or clears one item of the source at `ix`; its projects go into
    /// the draft's, or out of them.
    pub(crate) fn tick_item(&mut self, ix: usize, item: Item, on: bool) {
        let Some(source) = self.sources.get_mut(ix) else {
            return;
        };
        if item == Item::Projects {
            for path in source.offered().to_vec() {
                self.tick_project_of(ix, &path, on);
            }
        } else if on {
            source.ticks.insert(item);
            // They go where their collections go.
            if item == Item::Environments {
                source.ticks.insert(Item::Collections);
            }
        } else {
            source.ticks.remove(&item);
            if item == Item::Collections {
                source.ticks.remove(&Item::Environments);
            }
        }
    }

    /// Ticks or clears a whole app: everything it has except what the user
    /// ticks one by one. Any tick at all clears it.
    pub(crate) fn tick_source(&mut self, ix: usize) {
        let Some(source) = self.sources.get(ix) else {
            return;
        };
        let on = source.chosen().is_empty();
        for (item, _) in source.items() {
            if !on || item.with_the_app() {
                self.tick_item(ix, item, on);
            }
        }
    }

    /// Ticks or clears one project of the source at `ix`.
    pub(crate) fn tick_project_of(&mut self, ix: usize, path: &str, on: bool) {
        let Some(source) = self.sources.get_mut(ix) else {
            return;
        };
        if on {
            source.projects.insert(path.to_owned());
        } else {
            source.projects.remove(path);
        }
        if source.projects.is_empty() {
            source.ticks.remove(&Item::Projects);
        } else {
            source.ticks.insert(Item::Projects);
        }
        let app = source.app.name();
        let at = self.position(path).unwrap_or_else(|| {
            self.candidates
                .push(super::discover::candidate(&PathBuf::from(path), app.into()));
            self.candidates.len() - 1
        });
        let from = &mut self.candidates[at].from;
        from.retain(|known| *known != app);
        if on {
            from.push(app);
        }
    }

    /// Puts a project in the sidebar or takes it out, wherever it was
    /// ticked: out here, it is out of Migrate too.
    pub(crate) fn tick_project(&mut self, path: &str, on: bool) {
        if let Some(at) = self.position(path) {
            self.candidates[at].ticked = on;
        }
        if !on {
            let key = socode_core::files::path_key(path);
            for ix in 0..self.sources.len() {
                let known = (self.sources[ix].projects.iter())
                    .find(|p| socode_core::files::path_key(p) == key)
                    .cloned();
                if let Some(known) = known {
                    self.tick_project_of(ix, &known, false);
                }
            }
        }
    }

    /// Puts what Migrate ticked for Project setup into it, and takes out
    /// what it no longer ticks. What the user changed there stays. Whether
    /// the databases of every project are others now.
    pub(crate) fn bring(&mut self, saved: &Saved) -> bool {
        let chosen: Vec<String> = self.chosen().iter().map(|c| c.path.clone()).collect();
        let mut shared = self.setups.remove(EVERYWHERE).unwrap_or_default();
        shared.scanned = true;
        let before = shared.databases.len();
        for source in &mut self.sources {
            let Holds::Tool { found, .. } = &source.holds else {
                continue;
            };
            let name = source.app.name();
            source.cleared.clear();
            if source.ticks.contains(&Item::Databases) {
                for database in &found.databases {
                    let id = &database.source.id;
                    if !(shared.databases.iter()).any(|pick| pick.found.source.id == *id) {
                        let new = &database.source;
                        let known = saved.sources.iter().any(|s| {
                            (s.kind, &s.name, &s.database, &s.user)
                                == (new.kind, &new.name, &new.database, &new.user)
                        });
                        shared.databases.push(DbPick {
                            found: database.clone(),
                            ticked: true,
                            saved: known,
                        });
                    }
                }
                let cleared = (shared.databases.iter())
                    .filter(|pick| pick.found.origin == name && !pick.ticked)
                    .count();
                source.cleared.insert(Item::Databases, cleared);
            } else {
                shared.databases.retain(|pick| pick.found.origin != name);
            }
            let wanted = source.ticks.contains(&Item::Commands);
            let mut cleared = 0;
            // Those out of the list again too: they may come back.
            for (project, setup) in &mut self.setups {
                if !setup.scanned || project == EVERYWHERE {
                    continue;
                }
                let at = (setup.techs.iter()).position(|tech| tech.from == Some(name));
                let key = socode_core::files::path_key(project);
                let commands: Vec<_> = (found.commands.iter())
                    .filter(|command| {
                        let of = command.project.as_deref();
                        of.is_none_or(|of| socode_core::files::path_key(of) == key)
                    })
                    .collect();
                match at {
                    Some(at) if !wanted => {
                        setup.techs.remove(at);
                    }
                    Some(at) if chosen.contains(project) => {
                        cleared += (setup.techs[at].actions.iter())
                            .filter(|pick| pick.suggestion.sure && !pick.ticked)
                            .count();
                    }
                    None if wanted && !commands.is_empty() => {
                        let runs = saved.runs.get(project);
                        let actions = commands.into_iter().map(|command| {
                            let suggestion = Suggestion {
                                name: command.name.clone(),
                                icon: "terminal".into(),
                                command: command.command.clone(),
                                why: format!("Saved in {name}"),
                                // One for every project is ticked where it
                                // is wanted.
                                sure: command.project.is_some(),
                                ..Suggestion::default()
                            };
                            ActionPick {
                                ticked: suggestion.sure,
                                saved: runs_already(runs, &suggestion),
                                suggestion,
                            }
                        });
                        let tech = TechPicks {
                            name: name.into(),
                            icon: "console".into(),
                            folder: String::new(),
                            from: Some(name),
                            actions: actions.collect(),
                        };
                        // First: it was asked for.
                        setup.techs.insert(0, tech);
                    }
                    _ => {}
                }
            }
            source.cleared.insert(Item::Commands, cleared);
        }
        let changed = shared.databases.len() != before;
        if !shared.databases.is_empty() {
            self.setups.insert(EVERYWHERE.into(), shared);
        }
        changed
    }

    /// The API collections Migrate ticked: the app's id, the collection's
    /// place in it, and the collection.
    pub(crate) fn collections_offered(
        &self,
    ) -> impl Iterator<Item = (&'static str, usize, &Arc<ApiCollection>)> {
        (self.sources.iter())
            .filter(|source| source.ticks.contains(&Item::Collections))
            .filter_map(|source| Some((source.app.id(), source.found()?)))
            .flat_map(|(app, found)| {
                (found.collections.iter().enumerate()).map(move |(ix, one)| (app, ix, one))
            })
    }

    /// Whether `project` takes that collection.
    pub(crate) fn takes(&self, project: &str, app: &'static str, ix: usize) -> bool {
        (self.collections.get(project)).is_some_and(|picks| picks.contains(&(app, ix)))
    }

    /// How many collections are ticked in Migrate and in no project.
    pub(crate) fn collections_left(&self) -> usize {
        let chosen = self.chosen();
        self.collections_offered()
            .filter(|(app, ix, _)| !chosen.iter().any(|c| self.takes(&c.path, app, *ix)))
            .count()
    }

    /// What each chosen project gets of them, with their environments.
    pub(super) fn collection_changes(&self) -> Vec<Change> {
        let mut changes = Vec::new();
        for project in self.chosen() {
            for source in &self.sources {
                let Some(found) = source.found() else {
                    continue;
                };
                let app = source.app.id();
                let picked: Vec<usize> = (0..found.collections.len())
                    .filter(|_| source.ticks.contains(&Item::Collections))
                    .filter(|ix| self.takes(&project.path, app, *ix))
                    .collect();
                if picked.is_empty() {
                    continue;
                }
                changes.push(Change::AddCollections {
                    project: project.path.clone(),
                    environments: (found.environments.iter())
                        .filter(|_| source.ticks.contains(&Item::Environments))
                        .filter(|e| e.collection.is_none_or(|ix| picked.contains(&ix)))
                        .cloned()
                        .collect(),
                    collections: (picked.into_iter())
                        .map(|ix| found.collections[ix].clone())
                        .collect(),
                });
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{Mode, Saved, changes};
    use super::*;

    fn monocode() -> Source {
        Source::new(
            App::Monocode,
            "~/x".into(),
            Holds::Monocode(MonocodeData {
                projects: vec!["/work/a".into(), "/work/b".into()],
                sessions: 38,
                recent_sessions: 15,
                notes: 1,
                automations: 0,
            }),
        )
    }

    fn chrome() -> Source {
        let profile = |folder: &str, bookmarks| Profile {
            folder: folder.into(),
            name: folder.into(),
            bookmarks,
            tabs: Some(4),
            passwords: true,
            cookies: true,
        };
        Source::new(
            App::Browser(SourceBrowser::Chrome),
            "~/y".into(),
            Holds::Browser(vec![profile("Default", Some(9)), profile("Work", None)]),
        )
    }

    fn draft() -> Draft {
        let mut draft = Draft::from_saved(&Saved::default());
        draft.sources = vec![monocode(), chrome()];
        draft
    }

    #[test]
    fn onboard_nothing_is_ticked_until_the_user_does() {
        let draft = draft();
        assert!(draft.migrating().is_empty() && draft.chosen().is_empty());
        assert!(super::changes(&draft.sources).is_empty());
        assert_eq!(draft.sources[0].summary(), "2 projects, 38 sessions");
    }

    #[test]
    fn onboard_a_whole_browser_leaves_tabs_passwords_and_cookies_alone() {
        let mut draft = draft();
        draft.tick_source(1);
        assert_eq!(draft.sources[1].chosen(), [Item::Bookmarks]);
        draft.tick_item(1, Item::Passwords, true);
        let [Change::ImportBrowser(pick)] = &super::changes(&draft.sources)[..] else {
            panic!()
        };
        assert!(pick.bookmarks && pick.passwords && !pick.tabs && !pick.cookies);
        assert_eq!(pick.folder, "Default");
        // The other profile has no bookmarks to bring.
        draft.sources[1].profile = 1;
        assert_eq!(draft.sources[1].chosen(), [Item::Passwords]);
        draft.tick_source(1);
        assert!(draft.sources[1].chosen().is_empty());
    }

    #[test]
    fn onboard_projects_ticked_in_migrate_and_in_projects_stay_the_same() {
        let mut draft = draft();
        draft.tick_source(0);
        let names = |draft: &Draft| -> Vec<String> {
            draft.chosen().iter().map(|c| c.path.clone()).collect()
        };
        assert_eq!(names(&draft), ["/work/a", "/work/b"]);
        assert_eq!(draft.candidates[0].from, ["MonoCode"]);
        assert_eq!(draft.sources[0].summary(), "2 projects, 15 sessions");
        // Taken out in Projects: out of Migrate too.
        draft.tick_project("/work/a", false);
        assert_eq!(names(&draft), ["/work/b"]);
        assert_eq!(draft.sources[0].coming(Item::Projects), Some(1));
        // The last one gone clears Projects.
        draft.tick_project("/work/b", false);
        assert!(!draft.sources[0].ticks.contains(&Item::Projects));
        // Ticked by hand first, a project outlives its app's tick.
        draft.tick_project("/work/a", true);
        draft.tick_item(0, Item::Projects, true);
        draft.tick_item(0, Item::Projects, false);
        assert_eq!(names(&draft), ["/work/a"]);
        let all = changes(&Mode::First, &Saved::default(), &draft);
        assert!(all.contains(&Change::AddProject("/work/a".into())));
        assert!(all.contains(&Change::ImportMonocode(MonocodePick {
            sessions: true,
            all_sessions: false,
            notes: true,
            automations: false,
        })));
    }
}
