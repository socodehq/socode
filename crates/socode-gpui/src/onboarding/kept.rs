//! A first setup that was not finished, kept over a restart: what was chosen
//! so far, in `onboarding.json` in the app's data folder. Written at every
//! step, on "Set up later" and when the app quits; deleted by finishing.
//!
//! Only choices are written, by the names of what they are about: what a
//! database or a collection holds is read again from where it was found, and
//! a password typed here is never written. What is about something not found
//! yet (a scan still runs, a tool is still being read) waits in
//! [`OnboardingView::kept`] and is kept again meanwhile.
use super::migrate::Source;
use super::model::{
    Appearance, DbPick, Draft, EVERYWHERE, Layout, PluginPick, Saved, Setup, Step, TechPicks,
};
use super::{Event, Mode, OnboardingView, discover};
use crate::settings::SidebarPlace;
use gpui::Context;
use serde::{Deserialize, Serialize};
use socode_core::db::source::AgentAccess;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FILE: &str = "onboarding.json";

/// What differs from what was saved when it opened.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Kept {
    step: String,
    reached: usize,
    look: Option<Appearance>,
    agent: Option<String>,
    layout: Option<Layout>,
    places: Option<Vec<(String, SidebarPlace)>>,
    notifications: Option<bool>,
    idle_agents: Option<u32>,
    idle_agent_minutes: Option<u32>,
    plugins: Vec<PluginPick>,
    /// Folders to add, each with where it was found.
    add: Vec<(String, String)>,
    /// Folders to take out of the sidebar.
    remove: Vec<String>,
    /// By project, or [`EVERYWHERE`].
    setups: BTreeMap<String, KeptSetup>,
    /// By [`super::migrate::App::id`].
    sources: BTreeMap<String, KeptSource>,
    /// By project: an app's id and a collection's name.
    collections: BTreeMap<String, Vec<(String, String)>>,
}

/// What is not as the step first shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct KeptSetup {
    /// The app they are from (or none), the folder and the command.
    actions: Vec<(Option<String>, String, String)>,
    groups: Vec<String>,
    databases: Vec<KeptDatabase>,
}

impl KeptSetup {
    fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.groups.is_empty() && self.databases.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct KeptDatabase {
    /// Where it was found, and what it is called there.
    origin: String,
    name: String,
    ticked: bool,
    access: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct KeptSource {
    items: Vec<String>,
    projects: Vec<String>,
    all_sessions: bool,
    /// The browser profile's folder.
    profile: Option<String>,
    /// Exported files picked by hand.
    files: Vec<PathBuf>,
}

/// Takes the first of `list` that is `wanted` out of it.
fn take<T>(list: &mut Vec<T>, wanted: impl FnMut(&T) -> bool) -> Option<T> {
    let at = list.iter().position(wanted)?;
    Some(list.remove(at))
}

/// Whether an action comes ticked: what Migrate took from the project's own.
fn comes_ticked(tech: &TechPicks, sure: bool) -> bool {
    tech.from.is_some() && sure
}

impl KeptSetup {
    fn of(project: &str, setup: &Setup) -> Self {
        let mut kept = Self::default();
        for tech in &setup.techs {
            for pick in tech.actions.iter().filter(|pick| !pick.saved) {
                if pick.ticked != comes_ticked(tech, pick.suggestion.sure) {
                    kept.actions.push((
                        tech.from.map(str::to_owned),
                        pick.suggestion.folder.clone(),
                        pick.suggestion.command.clone(),
                    ));
                }
            }
        }
        kept.groups = (setup.groups.iter())
            .filter(|pick| pick.ticked && !pick.saved)
            .map(|pick| pick.group.name.clone())
            .collect();
        kept.databases = (setup.databases.iter())
            .filter(|pick| !pick.saved && (pick.ticked || project == EVERYWHERE))
            .map(|pick| KeptDatabase {
                origin: pick.found.origin.clone(),
                name: pick.found.source.name.clone(),
                ticked: pick.ticked,
                access: AgentAccess::of(&pick.found.source).key().into(),
            })
            .collect();
        kept
    }

    /// Puts into `setup` what it has of this, and forgets that.
    fn settle(&mut self, setup: &mut Setup) {
        for tech in &mut setup.techs {
            let from = tech.from;
            for at in 0..tech.actions.len() {
                let comes = comes_ticked(tech, tech.actions[at].suggestion.sure);
                let pick = &mut tech.actions[at];
                let known = take(&mut self.actions, |(app, folder, command)| {
                    app.as_deref() == from
                        && *folder == pick.suggestion.folder
                        && *command == pick.suggestion.command
                });
                if known.is_some() {
                    pick.ticked = !comes;
                }
            }
        }
        for pick in &mut setup.groups {
            if take(&mut self.groups, |name| *name == pick.group.name).is_some() {
                pick.ticked = true;
            }
        }
        for DbPick { found, ticked, .. } in &mut setup.databases {
            let Some(known) = take(&mut self.databases, |known| {
                known.origin == found.origin && known.name == found.source.name
            }) else {
                continue;
            };
            *ticked = known.ticked;
            if let Some(access) = (AgentAccess::ALL.into_iter()).find(|a| a.key() == known.access) {
                access.apply(&mut found.source);
            }
        }
    }

    /// Adds what `other` still waits for.
    fn join(&mut self, other: &Self) {
        self.actions.extend(other.actions.iter().cloned());
        self.groups.extend(other.groups.iter().cloned());
        self.databases.extend(other.databases.iter().cloned());
    }
}

impl KeptSource {
    fn of(source: &Source) -> Self {
        Self {
            items: (source.chosen().iter())
                .map(|item| item.id().to_owned())
                .collect(),
            projects: source.projects.iter().cloned().collect(),
            all_sessions: source.all_sessions,
            profile: (source.profile > 0)
                .then(|| source.chosen_profile())
                .flatten()
                .map(|profile| profile.folder.clone()),
            files: source.files.clone(),
        }
    }
}

impl Kept {
    pub(super) fn of(
        draft: &Draft,
        saved: &Saved,
        step: Step,
        reached: usize,
        waiting: &Kept,
    ) -> Self {
        fn changed<T: PartialEq + Clone>(now: &T, was: &T) -> Option<T> {
            (now != was).then(|| now.clone())
        }
        let was = Draft::from_saved(saved);
        let in_sidebar = |path: &str| was.position(path).is_some();
        let mut setups: BTreeMap<String, KeptSetup> = (draft.setups.iter())
            .map(|(project, setup)| (project.clone(), KeptSetup::of(project, setup)))
            .collect();
        for (project, rest) in &waiting.setups {
            setups.entry(project.clone()).or_default().join(rest);
        }
        setups.retain(|_, setup| !setup.is_empty());
        let mut sources: BTreeMap<String, KeptSource> = (draft.sources.iter())
            .map(|source| (source.app.id().to_owned(), KeptSource::of(source)))
            .filter(|(_, source)| *source != KeptSource::default())
            .collect();
        sources.extend(waiting.sources.clone());
        let mut collections = waiting.collections.clone();
        for (project, picks) in &draft.collections {
            let names = picks.iter().filter_map(|(app, ix)| {
                let source = draft.sources.iter().find(|s| s.app.id() == *app)?;
                let one = source.found()?.collections.get(*ix)?;
                Some(((*app).to_owned(), one.name.clone()))
            });
            (collections.entry(project.clone()).or_default()).extend(names);
        }
        collections.retain(|_, names| !names.is_empty());
        Self {
            step: step.id().into(),
            reached,
            look: changed(&draft.appearance, &was.appearance),
            agent: (draft.default_agent != was.default_agent)
                .then(|| draft.default_agent.clone())
                .flatten(),
            layout: changed(&draft.layout, &was.layout),
            places: changed(&draft.places, &was.places),
            notifications: changed(&draft.notifications, &was.notifications),
            idle_agents: changed(&draft.idle_agents, &was.idle_agents),
            idle_agent_minutes: changed(&draft.idle_agent_minutes, &was.idle_agent_minutes),
            plugins: draft.plugins.clone(),
            add: (draft.candidates.iter())
                .filter(|c| c.ticked && !in_sidebar(&c.path))
                .map(|c| (c.path.clone(), c.note.clone()))
                .collect(),
            remove: (draft.candidates.iter())
                .filter(|c| !c.ticked && in_sidebar(&c.path))
                .map(|c| c.path.clone())
                .collect(),
            setups,
            sources,
            collections,
        }
    }

    /// Puts into the draft what needs nothing looked up, and forgets that.
    fn settle_choices(&mut self, draft: &mut Draft) {
        fn put<T>(mine: &mut T, kept: Option<T>) {
            if let Some(kept) = kept {
                *mine = kept;
            }
        }
        put(&mut draft.appearance, self.look.take());
        if self.agent.is_some() {
            draft.default_agent = self.agent.take();
        }
        put(&mut draft.layout, self.layout.take());
        if let Some(places) = self.places.take() {
            for (app, place) in places {
                draft.set_place(&app, place);
            }
        }
        put(&mut draft.notifications, self.notifications.take());
        put(&mut draft.idle_agents, self.idle_agents.take());
        put(
            &mut draft.idle_agent_minutes,
            self.idle_agent_minutes.take(),
        );
        draft.plugins = std::mem::take(&mut self.plugins);
        for (path, note) in std::mem::take(&mut self.add) {
            if !Path::new(&path).is_dir() {
                continue;
            }
            match draft.position(&path) {
                Some(at) => draft.candidates[at].ticked = true,
                None => {
                    let mut candidate = discover::candidate(Path::new(&path), note);
                    candidate.ticked = true;
                    draft.candidates.push(candidate);
                }
            }
        }
        for path in std::mem::take(&mut self.remove) {
            if let Some(at) = draft.position(&path) {
                draft.candidates[at].ticked = false;
            }
        }
    }

    /// Ticks the source at `ix` as it was, and forgets that.
    fn settle_source(&mut self, draft: &mut Draft, ix: usize) {
        let Some(source) = draft.sources.get_mut(ix) else {
            return;
        };
        let Some(kept) = self.sources.remove(source.app.id()) else {
            return;
        };
        source.all_sessions = kept.all_sessions;
        if let super::migrate::Holds::Browser(profiles) = &source.holds {
            source.profile = (profiles.iter())
                .position(|p| Some(&p.folder) == kept.profile.as_ref())
                .unwrap_or(0);
        }
        source.ticks = (source.items().into_iter())
            .map(|(item, _)| item)
            .filter(|item| *item != super::migrate::Item::Projects)
            .filter(|item| kept.items.iter().any(|id| id == item.id()))
            .collect();
        for path in kept.projects {
            if draft.sources[ix].offered().contains(&path) {
                draft.tick_project_of(ix, &path, true);
            }
        }
    }

    /// Puts into the setups what was found by now, and forgets that.
    fn settle_setups(&mut self, draft: &mut Draft) {
        for (project, setup) in &mut draft.setups {
            if let Some(kept) = self.setups.get_mut(project).filter(|_| setup.scanned) {
                kept.settle(setup);
            }
        }
        self.setups.retain(|_, kept| !kept.is_empty());
        for (project, names) in &mut self.collections {
            names.retain(|(id, name)| {
                let at = (draft.sources.iter())
                    .filter(|source| source.app.id() == id)
                    .find_map(|source| {
                        let all = &source.found()?.collections;
                        Some((source.app.id(), all.iter().position(|c| c.name == *name)?))
                    });
                match at {
                    Some(pick) => {
                        (draft.collections.entry(project.clone()).or_default()).insert(pick);
                        false
                    }
                    None => true,
                }
            });
        }
        self.collections.retain(|_, names| !names.is_empty());
    }
}

/// A setup was left unfinished in an earlier run.
pub(crate) fn exists(data_dir: &Path) -> bool {
    data_dir.join(FILE).is_file()
}

fn read(data_dir: &Path) -> Option<Kept> {
    let text = std::fs::read_to_string(data_dir.join(FILE)).ok()?;
    serde_json::from_str(&text)
        .inspect_err(|error| log::warn!("onboarding: {FILE}: {error}"))
        .ok()
}

fn write(data_dir: &Path, kept: &Kept) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(kept)?;
    let new = data_dir.join(format!("{FILE}.new"));
    std::fs::write(&new, text)?;
    std::fs::rename(new, data_dir.join(FILE))
}

impl OnboardingView {
    /// The folder a first setup is kept in.
    fn keeps_in(&self) -> Option<&Path> {
        self.data_dir
            .as_deref()
            .filter(|_| self.mode == Mode::First && !self.finished)
    }

    /// Writes the choices made so far.
    pub(super) fn keep(&self) {
        let Some(folder) = self.keeps_in() else {
            return;
        };
        let kept = Kept::of(
            &self.draft,
            &self.saved,
            self.step,
            self.reached,
            &self.kept,
        );
        if let Err(error) = write(folder, &kept) {
            log::warn!("onboarding: the choices were not kept: {error}");
        }
    }

    /// Finished: nothing is left to go on with.
    pub(super) fn forget_kept(&mut self) {
        if let Some(folder) = self.keeps_in() {
            let _ = std::fs::remove_file(folder.join(FILE));
        }
        self.finished = true;
    }

    /// Goes on with the choices of an earlier run, when there are any.
    pub(crate) fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(mut kept) = self.keeps_in().and_then(read) else {
            return;
        };
        let look = self.draft.appearance.clone();
        kept.settle_choices(&mut self.draft);
        let steps = self.steps();
        let step = (steps.iter().copied())
            .find(|step| step.id() == kept.step)
            .unwrap_or(steps[0]);
        self.reached = kept.reached.min(steps.len() - 1);
        self.kept = kept;
        self.scan_chosen(cx);
        self.settle_sources(cx);
        self.go(step, cx);
        if self.draft.appearance != look {
            cx.emit(Event::Look(self.draft.appearance.clone()));
        }
    }

    /// Ticks the apps found as they were; those whose exported files are to
    /// be read again follow once they are.
    pub(super) fn settle_sources(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.draft.sources.len() {
            let app = self.draft.sources[ix].app;
            let files: Vec<PathBuf> = (self.kept.sources.get(app.id()).into_iter())
                .flat_map(|kept| &kept.files)
                .filter(|path| path.is_file())
                .cloned()
                .collect();
            if files.is_empty() {
                self.kept.settle_source(&mut self.draft, ix);
            } else {
                self.read_exports(app, files, cx);
            }
        }
        self.scan_chosen(cx);
        self.bring(cx);
    }

    /// The exported files of `app` are read: its ticks can be put back.
    pub(super) fn settle_exports(&mut self, app: super::migrate::App) {
        if let Some(ix) = self.draft.sources.iter().position(|s| s.app == app) {
            self.kept.settle_source(&mut self.draft, ix);
        }
    }

    pub(super) fn settle_setups(&mut self) {
        self.kept.settle_setups(&mut self.draft);
    }
}
