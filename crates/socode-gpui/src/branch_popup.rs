//! The Git branches popup, after IntelliJ's: a search field, the Git actions,
//! then the Current branch and the Starred, Recent, Local and Remote ones as
//! folding trees. A branch's icon stars it, which keeps it in Starred, and its `›`
//! (or a right click) opens its own actions: checkout, branch from it, merge,
//! rebase, star, rename, delete. A click on a branch checks it out, or, with
//! the "Clicking a branch" preference on "actions", opens those actions too
//! (Checkout first). A search keeps the trees, with only the branches it finds
//! (`word_match`), and selects the best one. The list is virtualized, and rows
//! are rebuilt only when the data, the search or a fold changes, so hundreds of
//! branches stay light.
use crate::{everywhere::highlighted, input, popover, theme::*};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    MouseButton, Pixels, Point, Role, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, rgb, uniform_list,
};
use socode_core::{
    git::{self, Branch, BranchInfo, BranchRow},
    scm,
};
use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
};

const ROW: f32 = 28.;
const BLUE: u32 = 0x60a5fa;
const STAR: u32 = 0xfbbf24;

pub(crate) enum PopupEvent {
    Close,
    /// A branch was created, switched, updated, renamed or deleted.
    Changed(String),
    /// A branch's name went to the clipboard; nothing in the repository changed.
    Copied(String),
    /// The branch to check out is already checked out at this path.
    CheckedOutIn(String),
    /// Checking the branch out would overwrite local changes to `files` files.
    WouldOverwrite {
        branch: Branch,
        files: usize,
    },
    Merge(String),
    Rebase(String),
    Update,
    Commit,
    Push,
    Fetch,
}

pub(crate) enum Checkout {
    Done,
    /// The branch is checked out in the checkout at this path, not here.
    Elsewhere(String),
    /// Local changes to this many files are in the way.
    Blocked(usize),
}
pub(crate) fn try_checkout(cwd: &Path, branch: &Branch) -> Result<Checkout, String> {
    if let Some(path) = socode_core::worktree::merge::checkout_of(cwd, &branch.name)
        && path.exists()
        && path.canonicalize().ok() != git::checkout_root(cwd)
    {
        return Ok(Checkout::Elsewhere(path.to_string_lossy().into_owned()));
    }
    git::checkout(cwd, branch)
        .map(|()| Checkout::Done)
        .or_else(|error| {
            git::overwritten_by_checkout(&error)
                .map(Checkout::Blocked)
                .ok_or(error)
        })
}
pub(crate) fn stash_question(files: usize) -> String {
    let files = if files == 1 {
        "1 file".to_owned()
    } else {
        format!("{files} files")
    };
    format!("You have uncommitted changes in {files}.")
}
pub(crate) fn same_folder(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => socode_core::files::path_key(a) == socode_core::files::path_key(b),
    }
}
pub(crate) fn worktree_question(path: &str, project: &str) -> String {
    if same_folder(path, project) {
        return "This branch is already open in the project folder.".into();
    }
    let name = Path::new(path)
        .file_name()
        .map_or(path.into(), |n| n.to_string_lossy());
    format!("This branch is already open in the “{name}” worktree.")
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    name: String,
    remote: Option<String>,
    has_upstream: bool,
    starred: bool,
}
impl Target {
    fn of(row: &BranchRow) -> Self {
        Self {
            name: row.name.clone(),
            remote: row.remote.clone(),
            has_upstream: row.upstream.is_some(),
            starred: row.starred,
        }
    }
    /// `origin/feature` for a remote branch, `feature` for a local one.
    fn full(&self) -> String {
        match &self.remote {
            Some(remote) => format!("{remote}/{}", self.name),
            None => self.name.clone(),
        }
    }
}

enum Mode {
    List,
    /// One branch's actions.
    Branch(Target),
    /// The search field is a name field: create from `base`, or rename `old`.
    Create {
        base: Option<String>,
    },
    Rename {
        old: String,
    },
    /// Waiting for a yes: delete this branch, `force`d when unmerged.
    Delete {
        name: String,
        force: bool,
    },
}

/// Where the list was when a branch's actions opened, to come back to.
struct Place {
    query: String,
    row: usize,
    name: String,
    remote: Option<String>,
    scroll: Point<Pixels>,
}

#[derive(Clone)]
enum Row {
    Action {
        id: &'static str,
        label: &'static str,
        icon: &'static str,
        keys: &'static str,
    },
    Rule,
    Section {
        key: &'static str,
        title: &'static str,
        open: bool,
    },
    Folder {
        key: String,
        name: String,
        depth: usize,
        open: bool,
    },
    Branch {
        ix: usize,
        depth: usize,
        label: String,
    },
    Note(String),
}

#[derive(Default)]
struct Node {
    dirs: Vec<(String, Node)>,
    leaves: Vec<usize>,
}
impl Node {
    fn insert(&mut self, parts: &[&str], ix: usize) {
        match parts {
            [] => {}
            [_] => self.leaves.push(ix),
            [dir, rest @ ..] => {
                let at = match self.dirs.iter().position(|(name, _)| name == dir) {
                    Some(at) => at,
                    None => {
                        self.dirs.push((dir.to_string(), Node::default()));
                        self.dirs.len() - 1
                    }
                };
                self.dirs[at].1.insert(rest, ix);
            }
        }
    }
    fn flatten(
        &mut self,
        branches: &[BranchRow],
        scope: &str,
        depth: usize,
        is_open: &dyn Fn(&str) -> bool,
        out: &mut Vec<Row>,
    ) {
        self.dirs.sort_by_key(|d| d.0.to_lowercase());
        self.leaves
            .sort_by_key(|&ix| branches[ix].name.to_lowercase());
        for (name, dir) in &mut self.dirs {
            let key = format!("{scope}/{name}");
            let open = is_open(&key);
            out.push(Row::Folder {
                key: key.clone(),
                name: name.clone(),
                depth,
                open,
            });
            if open {
                dir.flatten(branches, &key, depth + 1, is_open, out);
            }
        }
        for &ix in &self.leaves {
            let name = &branches[ix].name;
            out.push(Row::Branch {
                ix,
                depth,
                label: name.rsplit('/').next().unwrap_or(name).to_owned(),
            });
        }
    }
}

pub(crate) struct BranchPopup {
    cwd: PathBuf,
    info: Option<BranchInfo>,
    search: Entity<input::Input>,
    expanded: HashSet<String>,
    /// What was folded during this search, which starts with everything open.
    folded: HashSet<String>,
    rows: Vec<Row>,
    /// The search the rows were built for.
    built_for: String,
    scroll: UniformListScrollHandle,
    place: Option<Place>,
    mode: Mode,
    active: usize,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<PopupEvent> for BranchPopup {}
impl Focusable for BranchPopup {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

const ACTIONS: [(&str, &str, &str, &str); 4] = [
    ("update", "Update Project", "refresh-cw", "⌥⌘U"),
    ("commit", "Commit…", "git-commit", "⌥⌘K"),
    ("push", "Push…", "cloud-upload", ""),
    ("fetch", "Fetch", "arrow-down-circle", ""),
];

impl BranchPopup {
    pub(crate) fn new(cwd: PathBuf, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            input::Input::field(
                "Search for branches and actions",
                "Search for branches and actions",
                content(0.4),
                cx,
            )
        });
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
                // Coming back from a branch's actions puts the search back
                // as it was: the rows and the selection are already right.
                if !matches!(this.mode, Mode::List) {
                    this.active = 0;
                    cx.notify();
                } else if this.query(cx) != this.built_for {
                    this.folded.clear();
                    this.rebuild(cx);
                    this.select_match();
                }
            }),
            cx.subscribe(&search, |this, _, _: &input::Submitted, cx| this.submit(cx)),
        ];
        let load = cwd.clone();
        let work = cx
            .background_executor()
            .spawn(async move { git::branch_info(&load) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(info) => this.info = Some(info),
                    Err(error) => this.error = Some(error),
                }
                this.rebuild(cx);
                if matches!(this.mode, Mode::List) && !this.built_for.is_empty() {
                    this.select_match();
                }
            });
        })
        .detach();
        let mut this = Self {
            cwd,
            info: None,
            search,
            expanded: ["sec:current", "sec:starred", "sec:recent", "sec:local"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            folded: HashSet::new(),
            rows: vec![],
            built_for: String::new(),
            scroll: UniformListScrollHandle::new(),
            place: None,
            mode: Mode::List,
            active: 0,
            busy: false,
            error: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }
    pub(crate) fn focus(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }

    fn query(&self, cx: &gpui::App) -> String {
        self.search.read(cx).content.trim().to_lowercase()
    }
    fn current(&self) -> Option<&str> {
        self.info.as_ref().and_then(|i| i.current.as_deref())
    }

    /// Rows for the list mode: actions, then the trees — or, while searching,
    /// the matching actions, then the trees of the matching branches. Current
    /// and Recent only repeat Local's, so a search leaves them out.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::List) {
            cx.notify();
            return;
        }
        let query = self.query(cx);
        self.built_for.clone_from(&query);
        let mut rows = Vec::new();
        let actions = ACTIONS
            .iter()
            .filter(|(_, label, _, _)| query.is_empty() || label.to_lowercase().contains(&query));
        for &(id, label, icon, keys) in actions {
            rows.push(Row::Action {
                id,
                label,
                icon,
                keys,
            });
        }
        if query.is_empty() {
            rows.push(Row::Action {
                id: "new",
                label: "New Branch…",
                icon: "plus",
                keys: "",
            });
        }
        let Some(info) = &self.info else {
            rows.push(Row::Note(
                self.error
                    .clone()
                    .unwrap_or_else(|| "Loading branches…".into()),
            ));
            self.rows = rows;
            cx.notify();
            return;
        };
        if !rows.is_empty() {
            rows.push(Row::Rule);
        }
        let searching = !query.is_empty();
        let found: Vec<bool> = info
            .branches
            .iter()
            .map(|b| !searching || word_match(&query, &Target::of(b).full()).is_some())
            .collect();
        let is_open = |key: &str| {
            if searching {
                !self.folded.contains(key)
            } else {
                self.expanded.contains(key)
            }
        };
        if !searching {
            // None on a detached HEAD or before the first commit.
            let current = info.current.as_ref().and_then(|name| {
                info.branches
                    .iter()
                    .position(|b| b.remote.is_none() && &b.name == name)
            });
            if let Some(ix) = current {
                let open = is_open("sec:current");
                rows.push(Row::Section {
                    key: "sec:current",
                    title: "Current",
                    open,
                });
                if open {
                    rows.push(Row::Branch {
                        ix,
                        depth: 0,
                        label: info.branches[ix].name.clone(),
                    });
                }
            }
        }
        let mut starred = starred_order(&info.branches);
        starred.retain(|&ix| found[ix]);
        if !starred.is_empty() {
            let open = is_open("sec:starred");
            rows.push(Row::Section {
                key: "sec:starred",
                title: "Starred",
                open,
            });
            if open {
                rows.extend(starred.into_iter().map(|ix| Row::Branch {
                    ix,
                    depth: 0,
                    label: Target::of(&info.branches[ix]).full(),
                }));
            }
        }
        if !searching {
            let open = is_open("sec:recent");
            let recent: Vec<usize> = info
                .recent
                .iter()
                .filter_map(|name| {
                    info.branches
                        .iter()
                        .position(|b| b.remote.is_none() && &b.name == name)
                })
                .filter(|&ix| !info.branches[ix].starred)
                .collect();
            if !recent.is_empty() {
                rows.push(Row::Section {
                    key: "sec:recent",
                    title: "Recent",
                    open,
                });
                if open {
                    rows.extend(recent.into_iter().map(|ix| Row::Branch {
                        ix,
                        depth: 0,
                        label: info.branches[ix].name.clone(),
                    }));
                }
            }
        }
        let any = |remote: bool| {
            let mut all = info.branches.iter().zip(&found);
            all.any(|(b, &found)| found && b.remote.is_some() == remote)
        };
        if !searching || any(false) {
            let open = is_open("sec:local");
            rows.push(Row::Section {
                key: "sec:local",
                title: "Local",
                open,
            });
            if open {
                let mut tree = Node::default();
                for (ix, branch) in info.branches.iter().enumerate() {
                    if found[ix] && branch.remote.is_none() {
                        tree.insert(&branch.name.split('/').collect::<Vec<_>>(), ix);
                    }
                }
                tree.flatten(&info.branches, "local", 0, &is_open, &mut rows);
            }
        }
        if !searching || any(true) {
            let open = is_open("sec:remote");
            rows.push(Row::Section {
                key: "sec:remote",
                title: "Remote",
                open,
            });
            if open {
                let mut remotes: Vec<&str> = info
                    .branches
                    .iter()
                    .zip(&found)
                    .filter_map(|(b, &found)| b.remote.as_deref().filter(|_| found))
                    .collect();
                remotes.sort_unstable();
                remotes.dedup();
                for remote in remotes {
                    let key = format!("remote/{remote}");
                    let open = is_open(&key);
                    rows.push(Row::Folder {
                        key: key.clone(),
                        name: remote.to_owned(),
                        depth: 0,
                        open,
                    });
                    if open {
                        let mut tree = Node::default();
                        for (ix, branch) in info.branches.iter().enumerate() {
                            if found[ix] && branch.remote.as_deref() == Some(remote) {
                                tree.insert(&branch.name.split('/').collect::<Vec<_>>(), ix);
                            }
                        }
                        tree.flatten(&info.branches, &key, 1, &is_open, &mut rows);
                    }
                }
            }
        }
        if rows.is_empty() {
            rows.push(Row::Note("No matches".into()));
        }
        self.rows = rows;
        self.active = self.active.min(self.rows.len().saturating_sub(1));
        cx.notify();
    }

    /// Selects what Enter is for after a new search: an action it names, else
    /// the branch it fits best.
    fn select_match(&mut self) {
        let mut best = None;
        if let (Some(info), Some(Row::Section { .. })) = (&self.info, self.rows.first()) {
            let rows = self.rows.iter().enumerate();
            best = rows
                .filter_map(|(at, row)| {
                    let Row::Branch { ix, .. } = row else {
                        return None;
                    };
                    let branch = &info.branches[*ix];
                    let full = Target::of(branch).full();
                    let (cost, _) = word_match(&self.built_for, &full)?;
                    let order = (cost, !branch.starred, branch.remote.is_some(), full.len());
                    Some((order, at))
                })
                .min();
        }
        self.active = best.map_or(0, |(_, at)| at);
        self.scroll
            .scroll_to_item(self.active, ScrollStrategy::Center);
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        let keys = if self.built_for.is_empty() {
            &mut self.expanded
        } else {
            &mut self.folded
        };
        if !keys.remove(key) {
            keys.insert(key.to_owned());
        }
        self.rebuild(cx);
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.visible_len();
        self.active = self
            .active
            .saturating_add_signed(delta)
            .min(count.saturating_sub(1));
        if matches!(self.mode, Mode::List) {
            self.scroll
                .scroll_to_item(self.active, ScrollStrategy::Nearest);
        }
        cx.notify();
    }
    fn visible_len(&self) -> usize {
        match &self.mode {
            Mode::List => self.rows.len(),
            Mode::Branch(target) => self.branch_actions(target).len(),
            _ => 0,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match &self.mode {
            Mode::List => self.activate_row(self.active, false, cx),
            Mode::Branch(target) => {
                let actions = self.branch_actions(target);
                if let Some(&(id, _, true)) = actions
                    .get(self.active)
                    .map(|(id, _, on)| (id, (), on))
                    .as_ref()
                {
                    self.run_branch_action(id, cx);
                }
            }
            Mode::Create { .. } | Mode::Rename { .. } => self.submit_name(cx),
            Mode::Delete { .. } => self.confirm_delete(cx),
        }
    }
    /// What a click or Enter does to a row. A branch is checked out, or shows
    /// its actions when the preference says so and the click is not `direct`
    /// (made with the platform's command key).
    fn activate_row(&mut self, ix: usize, direct: bool, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else {
            return;
        };
        match row {
            Row::Action { id, .. } => match id {
                "update" => cx.emit(PopupEvent::Update),
                "commit" => cx.emit(PopupEvent::Commit),
                "push" => cx.emit(PopupEvent::Push),
                "fetch" => cx.emit(PopupEvent::Fetch),
                "new" => self.begin_name(Mode::Create { base: None }, "", cx),
                _ => {}
            },
            Row::Section { key, .. } => self.toggle(key, cx),
            Row::Folder { key, .. } => self.toggle(&key, cx),
            Row::Branch { ix, .. } => {
                if !direct && click_opens_actions(cx) {
                    self.open_branch(ix, cx);
                } else if let Some(target) = self.info.as_ref().and_then(|i| i.branches.get(ix)) {
                    self.checkout(Target::of(target), cx);
                }
            }
            Row::Rule | Row::Note(_) => {}
        }
    }
    /// Right arrow on a branch, when a click opens its actions: open them,
    /// unless the arrow still has text to cross in the search field.
    fn open_active_branch(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(self.mode, Mode::List)
            || !click_opens_actions(cx)
            || !self.search.read(cx).caret_at_end()
        {
            return false;
        }
        let Some(&Row::Branch { ix, .. }) = self.rows.get(self.active) else {
            return false;
        };
        self.open_branch(ix, cx);
        true
    }

    fn begin_name(&mut self, mode: Mode, text: &str, cx: &mut Context<Self>) {
        let (label, placeholder) = match &mode {
            Mode::Create { base: Some(base) } => (
                "New branch name".to_owned(),
                format!("New branch from ‘{base}’ — name, then Enter"),
            ),
            Mode::Create { base: None } => (
                "New branch name".to_owned(),
                "New branch name, then Enter".to_owned(),
            ),
            Mode::Rename { old } => ("Branch name".to_owned(), format!("Rename ‘{old}’ to…")),
            _ => unreachable!(),
        };
        self.mode = mode;
        self.error = None;
        self.search.update(cx, |input, cx| {
            input.set_text(text.to_owned(), cx);
            input.set_placeholder(placeholder.clone(), cx);
        });
        let _ = label;
        cx.notify();
    }
    /// Back to the list: where it was when a branch's actions opened (the
    /// search, the branch's row and the scroll position), else its top.
    fn back_to_list(&mut self, cx: &mut Context<Self>) {
        let place = self.place.take();
        self.mode = Mode::List;
        self.error = None;
        self.active = 0;
        let query = place.as_ref().map(|p| p.query.clone()).unwrap_or_default();
        self.search.update(cx, |input, cx| {
            if input.content.as_ref() != query {
                input.set_text(query, cx);
            }
            input.set_placeholder("Search for branches and actions".to_owned(), cx);
        });
        self.rebuild(cx);
        let Some(place) = place else {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            return;
        };
        let branches = self.info.as_ref().map(|i| i.branches.as_slice());
        let same = |row: &Row| {
            let Row::Branch { ix, .. } = row else {
                return false;
            };
            branches
                .and_then(|b| b.get(*ix))
                .is_some_and(|b| b.name == place.name && b.remote == place.remote)
        };
        // A current, starred or recent branch has several rows: the one it was on.
        let rows = self.rows.iter().enumerate().filter(|(_, row)| same(row));
        if let Some((at, _)) = rows.min_by_key(|(at, _)| at.abs_diff(place.row)) {
            self.active = at;
        }
        self.scroll.0.borrow().base_handle.set_offset(place.scroll);
    }
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::List) {
            cx.emit(PopupEvent::Close);
        } else {
            self.back_to_list(cx);
        }
    }

    fn run(
        &mut self,
        done: impl Into<String>,
        work: impl FnOnce(PathBuf) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = done.into();
        self.run_saying(move |cwd| work(cwd).map(|()| done), cx);
    }
    /// `run` for work that says what it did itself.
    fn run_saying(
        &mut self,
        work: impl FnOnce(PathBuf) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.run_emitting(move |cwd| work(cwd).map(PopupEvent::Changed), cx);
    }
    /// `run` for work that picks the event it ends with.
    fn run_emitting(
        &mut self,
        work: impl FnOnce(PathBuf) -> Result<PopupEvent, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let cwd = self.cwd.clone();
        let task = cx.background_executor().spawn(async move { work(cwd) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(event) => cx.emit(event),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn checkout(&mut self, target: Target, cx: &mut Context<Self>) {
        if target.remote.is_none() && self.current() == Some(target.name.as_str()) {
            cx.emit(PopupEvent::Close);
            return;
        }
        let branch = Branch {
            name: target.name,
            remote: target.remote,
        };
        self.run_emitting(
            move |cwd| {
                Ok(match try_checkout(&cwd, &branch)? {
                    Checkout::Done => PopupEvent::Changed("Switched branch".into()),
                    Checkout::Elsewhere(path) => PopupEvent::CheckedOutIn(path),
                    Checkout::Blocked(files) => PopupEvent::WouldOverwrite { branch, files },
                })
            },
            cx,
        );
    }
    fn submit_name(&mut self, cx: &mut Context<Self>) {
        let name = self.search.read(cx).content.trim().to_owned();
        if name.is_empty() {
            return;
        }
        match &self.mode {
            Mode::Create { base } => {
                let base = base.clone();
                self.run(
                    "Created branch",
                    move |cwd| git::create_branch_from(&cwd, &name, base.as_deref()),
                    cx,
                );
            }
            Mode::Rename { old } => {
                let old = old.clone();
                self.run(
                    "Renamed branch",
                    move |cwd| git::rename_branch(&cwd, &old, &name),
                    cx,
                );
            }
            _ => {}
        }
    }

    /// (id, label, enabled) for one branch's actions, after IntelliJ's menu.
    fn branch_actions(&self, target: &Target) -> Vec<(&'static str, String, bool)> {
        branch_actions_for(target, self.current())
    }
    fn run_branch_action(&mut self, id: &str, cx: &mut Context<Self>) {
        let Mode::Branch(target) = &self.mode else {
            return;
        };
        let target = target.clone();
        let full = target.full();
        match id {
            "checkout" => self.checkout(target, cx),
            "branch" => self.begin_name(Mode::Create { base: Some(full) }, "", cx),
            "rebase" => cx.emit(PopupEvent::Rebase(full)),
            "merge" => cx.emit(PopupEvent::Merge(full)),
            "update" => cx.emit(PopupEvent::Update),
            "update-branch" => {
                let name = target.name;
                self.run_saying(
                    move |cwd| {
                        scm::update_branch(&cwd, &name).map(|gained| updated_message(&name, gained))
                    },
                    cx,
                );
            }
            "push" => cx.emit(PopupEvent::Push),
            "copy-name" => {
                cx.write_to_clipboard(ClipboardItem::new_string(full.clone()));
                cx.emit(PopupEvent::Copied(format!("Copied ‘{full}’")));
            }
            "star" => {
                let at = self.info.as_ref().and_then(|info| {
                    info.branches
                        .iter()
                        .position(|b| b.name == target.name && b.remote == target.remote)
                });
                self.back_to_list(cx);
                if let Some(at) = at {
                    self.toggle_star(at, cx);
                }
            }
            "rename" => {
                let old = target.name.clone();
                self.begin_name(Mode::Rename { old: old.clone() }, &old, cx)
            }
            "delete" => self.delete(target.name, cx),
            _ => {}
        }
    }
    fn delete(&mut self, name: String, cx: &mut Context<Self>) {
        self.mode = Mode::Delete { name, force: false };
        self.error = None;
        cx.notify();
    }
    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Mode::Delete { name, force } = &self.mode else {
            return;
        };
        let (name, force) = (name.clone(), *force);
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let cwd = self.cwd.clone();
        let target = name.clone();
        let task = cx
            .background_executor()
            .spawn(async move { git::delete_branch(&cwd, &target, force) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(PopupEvent::Changed("Deleted branch".into())),
                    Err(error) if !force && error.contains("not fully merged") => {
                        this.mode = Mode::Delete { name, force: true };
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_star(&mut self, bix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.info.as_mut().and_then(|i| i.branches.get_mut(bix)) else {
            return;
        };
        row.starred = !row.starred;
        let starred = row.starred;
        let branch = Branch {
            name: row.name.clone(),
            remote: row.remote.clone(),
        };
        self.error = None;
        let was = self.active;
        self.rebuild(cx);
        // Starred grew or shrank above the pointer: follow the branch's row.
        let same = |row: Option<&Row>| matches!(row, Some(Row::Branch { ix, .. }) if *ix == bix);
        if !same(self.rows.get(was)) {
            let near = (was.saturating_sub(2)..=was + 2).filter(|&at| same(self.rows.get(at)));
            if let Some(at) = near.min_by_key(|at| at.abs_diff(was)) {
                self.active = at;
            }
        }
        let cwd = self.cwd.clone();
        let target = branch.clone();
        let task = cx
            .background_executor()
            .spawn(async move { git::star_branch(&cwd, &target, starred) });
        cx.spawn(async move |this, cx| {
            let Err(error) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let row = this.info.as_mut().and_then(|info| {
                    info.branches
                        .iter_mut()
                        .find(|b| b.name == branch.name && b.remote == branch.remote)
                });
                if let Some(row) = row {
                    row.starred = !starred;
                }
                this.error = Some(error);
                this.rebuild(cx);
            });
        })
        .detach();
    }

    fn open_branch(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.info.as_ref().and_then(|i| i.branches.get(ix)) else {
            return;
        };
        // From the list only: an action that asks for a name comes back here.
        if matches!(self.mode, Mode::List) {
            self.place = Some(Place {
                query: self.search.read(cx).content.to_string(),
                row: self.active,
                name: row.name.clone(),
                remote: row.remote.clone(),
                scroll: self.scroll.0.borrow().base_handle.offset(),
            });
        }
        self.mode = Mode::Branch(Target::of(row));
        self.error = None;
        self.active = 0;
        cx.notify();
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return div().w_full().h(px(ROW)).into_any_element();
        };
        let active = ix == self.active;
        let wrap = |inner: AnyElement| {
            div()
                .w_full()
                .h(px(ROW))
                .px(px(6.))
                .flex()
                .child(inner)
                .into_any_element()
        };
        let base = div()
            .id(("branch-row", ix))
            .debug_selector(move || format!("branch-row-{ix}"))
            .flex_1()
            .min_w_0()
            .h(px(ROW))
            .px(px(8.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .cursor_pointer()
            .text_color(content(0.9))
            .when(active, |d| d.bg(content(0.09)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.active != ix {
                    this.active = ix;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                this.activate_row(ix, event.modifiers().secondary(), cx)
            }));
        match row {
            Row::Action {
                label,
                icon: name,
                keys,
                ..
            } => wrap(
                base.child(icon(name, 14.).text_color(content(0.6)))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(content(0.35))
                            .child(keys),
                    )
                    .into_any_element(),
            ),
            Row::Rule => div()
                .w_full()
                .h(px(9.))
                .px(px(14.))
                .flex()
                .items_center()
                .child(div().h(px(1.)).w_full().bg(content(0.08)))
                .into_any_element(),
            Row::Section { title, open, .. } => wrap(
                base.text_color(content(0.75))
                    .font_weight(FontWeight::MEDIUM)
                    .child(
                        icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.,
                        )
                        .text_color(content(0.5)),
                    )
                    .child(title)
                    .into_any_element(),
            ),
            Row::Folder {
                name, depth, open, ..
            } => wrap(
                base.pl(px(8. + 14. + depth as f32 * 16.))
                    .child(
                        icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.,
                        )
                        .text_color(content(0.5)),
                    )
                    .child(crate::file_icons::file_type_icon(&name, true, open, 14.))
                    .child(div().min_w_0().truncate().child(name))
                    .into_any_element(),
            ),
            Row::Note(text) => div()
                .w_full()
                .px(px(14.))
                .h(px(ROW))
                .flex()
                .items_center()
                .text_size(px(12.))
                .text_color(content(0.45))
                .child(text)
                .into_any_element(),
            Row::Branch {
                ix: bix,
                depth,
                label,
            } => {
                let Some(info) = &self.info else {
                    return wrap(base.into_any_element());
                };
                let Some(branch) = info.branches.get(bix) else {
                    return wrap(base.into_any_element());
                };
                let is_current = branch.remote.is_none()
                    && info.current.as_deref() == Some(branch.name.as_str());
                let starred = branch.starred;
                let star_label = if starred {
                    "Unstar branch"
                } else {
                    "Star branch"
                };
                let upstream =
                    shown_upstream(&branch.name, branch.upstream.as_deref()).map(str::to_owned);
                // The label is the end of the full name the search looked at.
                let full = Target::of(branch).full();
                let cut = full.len() - label.len();
                let marks: Vec<Range<usize>> = word_match(&self.built_for, &full)
                    .map(|(_, ranges)| ranges)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| r.end > cut)
                    .map(|r| r.start.max(cut) - cut..r.end - cut)
                    .collect();
                let behind = branch.behind;
                let ahead = branch.ahead;
                wrap(
                    base.pl(px(8. + 14. + depth as f32 * 16.))
                        .child(
                            div()
                                .id(("branch-star", ix))
                                .debug_selector(move || format!("branch-star-{ix}"))
                                .role(Role::Button)
                                .aria_label(star_label)
                                .tooltip(tip(star_label))
                                .flex_shrink_0()
                                .child(if starred {
                                    icon("star-filled", 14.).text_color(rgb(STAR))
                                } else if active {
                                    icon("star", 14.).text_color(content(0.55))
                                } else {
                                    icon("git-branch", 14.).text_color(content(0.55))
                                })
                                .hover(|s| s.text_color(rgb(STAR)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_star(bix, cx);
                                })),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("branch-label-{ix}"))
                                .min_w_0()
                                .truncate()
                                .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(highlighted(label.into(), &marks, false)),
                        )
                        .when(behind > 0, |d| {
                            d.child(
                                div()
                                    .debug_selector(move || format!("branch-behind-{ix}"))
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(rgb(BLUE))
                                    .child(format!("↙{behind}")),
                            )
                        })
                        .when(ahead > 0, |d| {
                            d.child(
                                div()
                                    .debug_selector(move || format!("branch-ahead-{ix}"))
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(rgb(0x4ade80))
                                    .child(format!("↗{ahead}")),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .justify_end()
                                .when_some(upstream, |d, upstream| {
                                    d.child(
                                        div()
                                            .debug_selector(move || format!("branch-upstream-{ix}"))
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(content(0.4))
                                            .child(upstream),
                                    )
                                }),
                        )
                        .when(is_current, |d| d.child(icon("check-2", 14.)))
                        .child(
                            div()
                                .id(("branch-more", ix))
                                .debug_selector(move || format!("branch-more-{ix}"))
                                .role(Role::Button)
                                .aria_label("Branch actions")
                                .tooltip(tip("Branch actions"))
                                .size(px(20.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .hover(|s| s.bg(content(0.12)))
                                .child(icon("chevron-right", 12.).text_color(content(0.5)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_branch(bix, cx);
                                })),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                this.open_branch(bix, cx);
                            }),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    fn branch_menu(&self, target: &Target, cx: &mut Context<Self>) -> AnyElement {
        let actions = self.branch_actions(target);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("branch-menu-back")
                    .role(Role::Button)
                    .h(px(34.))
                    .mx(px(6.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(content(0.7))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.07)))
                    .child(icon("chevron-left", 12.).text_color(content(0.5)))
                    .child(icon("git-branch", 14.).text_color(content(0.55)))
                    .child(div().min_w_0().truncate().child(target.full()))
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        if !repeated(event) {
                            this.back_to_list(cx)
                        }
                    })),
            )
            .child(div().mx(px(14.)).h(px(1.)).bg(content(0.08)))
            .children(
                actions
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (id, label, enabled))| {
                        let destructive = id == "delete";
                        div()
                            .id(("branch-action", ix))
                            .debug_selector(move || format!("branch-action-{ix}"))
                            .h(px(ROW))
                            .mx(px(6.))
                            .mt(px(if ix == 0 { 4. } else { 0. }))
                            .px(px(10.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .when(self.active == ix && enabled, |d| d.bg(content(0.09)))
                            .text_color(if !enabled {
                                content(0.3)
                            } else if destructive {
                                rgb(0xf87171).into()
                            } else {
                                content(0.9)
                            })
                            .when(enabled, |d| {
                                d.cursor_pointer()
                                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                        if *hovered && this.active != ix {
                                            this.active = ix;
                                            cx.notify();
                                        }
                                    }))
                                    .on_click(cx.listener(
                                        move |this, event: &gpui::ClickEvent, _, cx| {
                                            if !repeated(event) {
                                                this.run_branch_action(id, cx)
                                            }
                                        },
                                    ))
                            })
                            .child(label)
                    }),
            )
            .into_any_element()
    }
}

/// The upstream label to show next to a branch, or `None` when it only repeats
/// the local branch's name on a remote (such as `origin/feature/x` for `feature/x`).
fn shown_upstream<'a>(branch: &str, upstream: Option<&'a str>) -> Option<&'a str> {
    let upstream = upstream?;
    match upstream.split_once('/') {
        Some((remote, name)) if !remote.is_empty() && name == branch => None,
        _ => Some(upstream),
    }
}

/// What Update did to a branch that is not checked out.
fn updated_message(branch: &str, gained: usize) -> String {
    match gained {
        0 => format!("‘{branch}’ is already up to date"),
        1 => format!("‘{branch}’ updated: 1 new commit"),
        n => format!("‘{branch}’ updated: {n} new commits"),
    }
}

/// Starred branches: local before remote, each by name.
fn starred_order(branches: &[BranchRow]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..branches.len())
        .filter(|&ix| branches[ix].starred)
        .collect();
    order.sort_by_key(|&ix| {
        let branch = &branches[ix];
        (
            branch.remote.is_some(),
            Target::of(branch).full().to_lowercase(),
        )
    });
    order
}

/// Finds a lowercase `query` in `name` the way IntelliJ's search does: its
/// letters in order, where a skip may only land on the start of a word, so
/// `cvegroup` finds `cve_123_group`. Answers the cost (skips, then a first
/// letter inside a word; lower is better) and the byte ranges to highlight.
fn word_match(query: &str, name: &str) -> Option<(usize, Vec<Range<usize>>)> {
    let query: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    let chars: Vec<(usize, char, char)> = name
        .char_indices()
        .flat_map(|(at, ch)| ch.to_lowercase().map(move |lower| (at, ch, lower)))
        .collect();
    let starts_word = |c: usize| {
        let ch = chars[c].1;
        c == 0 || !ch.is_alphanumeric() || {
            let before = chars[c - 1].1;
            !before.is_alphanumeric()
                || (ch.is_uppercase() && !before.is_uppercase())
                || ch.is_numeric() != before.is_numeric()
        }
    };
    // From the last letter back: for each place of letter `q`, the lowest cost
    // of the letters after it and where the next one goes.
    let mut places: Vec<Vec<Option<(usize, usize)>>> = vec![];
    for (q, &letter) in query.iter().enumerate().rev() {
        let after = places.last();
        let mut skip: Option<(usize, usize)> = None;
        let mut row = vec![None; chars.len()];
        for c in (0..chars.len()).rev() {
            if chars[c].2 == letter {
                row[c] = if q + 1 == query.len() {
                    Some((0, c))
                } else {
                    let next = after.and_then(|row| *row.get(c + 1)?);
                    next.map(|(cost, _)| (cost, c + 1))
                        .into_iter()
                        .chain(skip)
                        .min()
                };
            }
            if let Some((cost, _)) = after.and_then(|row| row[c])
                && starts_word(c)
            {
                skip = skip.into_iter().chain([(cost + 2, c)]).min();
            }
        }
        places.push(row);
    }
    let first = places.last()?.iter().enumerate();
    let (cost, mut at) = first
        .filter_map(|(c, place)| Some((place.as_ref()?.0 + usize::from(!starts_word(c)), c)))
        .min()?;
    let mut ranges: Vec<Range<usize>> = vec![];
    for row in places.iter().rev() {
        let (start, ch, _) = chars[at];
        let end = start + ch.len_utf8();
        match ranges.last_mut() {
            Some(last) if last.end >= start => last.end = end,
            _ => ranges.push(start..end),
        }
        at = row[at]?.1;
    }
    Some((cost, ranges))
}

/// The second click of a double click. The actions replace the list under
/// the pointer, so it would run whichever action took the branch's place.
fn repeated(event: &gpui::ClickEvent) -> bool {
    event.click_count() > 1
}

/// The "Clicking a branch" preference is "actions": a click on a branch opens
/// its actions instead of checking it out.
fn click_opens_actions(cx: &gpui::App) -> bool {
    cx.try_global::<crate::settings::Preferences>()
        .is_some_and(|p| p.branch_click == "actions")
}

/// (id, label, enabled) for one branch's actions, after IntelliJ's menu.
fn branch_actions_for(target: &Target, current: Option<&str>) -> Vec<(&'static str, String, bool)> {
    let full = target.full();
    let is_current = target.remote.is_none() && current == Some(target.name.as_str());
    let mut out = vec![
        ("checkout", "Checkout".to_owned(), !is_current),
        ("branch", format!("New Branch from ‘{full}’…"), true),
    ];
    if let Some(current) = current.filter(|_| !is_current) {
        out.push(("rebase", format!("Rebase ‘{current}’ onto ‘{full}’"), true));
        out.push(("merge", format!("Merge ‘{full}’ into ‘{current}’"), true));
    }
    if is_current {
        out.push(("update", "Update Project".to_owned(), true));
        out.push(("push", "Push…".to_owned(), true));
    } else if target.remote.is_none() && target.has_upstream {
        out.push(("update-branch", "Update".to_owned(), true));
    }
    out.push(("copy-name", "Copy Branch Name".to_owned(), true));
    let star = if target.starred { "Unstar" } else { "Star" };
    out.push(("star", star.to_owned(), true));
    if target.remote.is_none() {
        out.push(("rename", "Rename…".to_owned(), true));
        out.push(("delete", "Delete".to_owned(), !is_current));
    }
    out
}

impl gpui::Render for BranchPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body: AnyElement = match &self.mode {
            Mode::List => {
                let entity = cx.entity();
                uniform_list("branch-rows", self.rows.len(), move |range, _, cx| {
                    entity.update(cx, |this, cx| {
                        range.map(|ix| this.row(ix, cx)).collect::<Vec<_>>()
                    })
                })
                .track_scroll(&self.scroll)
                .py(px(4.))
                .flex_1()
                .min_h_0()
                .into_any_element()
            }
            Mode::Branch(target) => {
                let target = target.clone();
                self.branch_menu(&target, cx)
            }
            Mode::Delete { name, force } => {
                let message = if *force {
                    format!("\"{name}\" is not fully merged. Delete it anyway?")
                } else {
                    format!("Delete branch \"{name}\"?")
                };
                div()
                    .flex_1()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(div().text_size(px(13.)).child(message))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                crate::modal::danger_button("branch-delete-yes", "Delete")
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.confirm_delete(cx)),
                                    ),
                            )
                            .child(
                                crate::modal::ghost_button("branch-delete-no", "Cancel")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.back_to_list(cx))),
                            ),
                    )
                    .into_any_element()
            }
            Mode::Create { .. } | Mode::Rename { .. } => div()
                .flex_1()
                .p(px(14.))
                .text_size(px(12.))
                .text_color(content(0.5))
                .child("Type a name and press Enter. Esc goes back.")
                .into_any_element(),
        };
        div()
            .id("branch-popup")
            .role(Role::Dialog)
            .aria_label("Git branches")
            .key_context("GitPicker")
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                this.submit(cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Right, _, cx| {
                if this.open_active_branch(cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Left, _, cx| {
                if matches!(this.mode, Mode::Branch(_)) {
                    this.back_to_list(cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &popover::Cancel, _, cx| {
                this.cancel(cx);
                cx.stop_propagation();
            }))
            // The Shell binds Escape to DismissMenu, which would stop the session behind us.
            .on_action(cx.listener(|this, _: &crate::shell::DismissMenu, _, cx| {
                this.cancel(cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(44.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(content(0.07))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("search", 14.).text_color(content(0.4)))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(body)
            .when(self.busy, |d| {
                d.child(
                    div()
                        .px(px(14.))
                        .py(px(6.))
                        .text_size(px(11.))
                        .text_color(content(0.5))
                        .child("Working…"),
                )
            })
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .id("branch-popup-error")
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .px(px(14.))
                        .py(px(8.))
                        .text_size(px(11.))
                        .text_color(rgb(0xf87171))
                        .child(SharedString::from(error)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, remote: Option<&str>) -> BranchRow {
        BranchRow {
            name: name.into(),
            remote: remote.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn local_branches_fold_into_folders_with_folders_first() {
        let branches = vec![
            row("master", None),
            row("AK/FIX/gated", None),
            row("AK/FIX/other", None),
            row("AK/top", None),
            row("Chatbot", None),
        ];
        let mut tree = Node::default();
        for (ix, branch) in branches.iter().enumerate() {
            tree.insert(&branch.name.split('/').collect::<Vec<_>>(), ix);
        }
        let mut rows = vec![];
        tree.flatten(&branches, "local", 0, &|key| key == "local/AK", &mut rows);
        let shape: Vec<String> = rows
            .iter()
            .map(|r| match r {
                Row::Folder {
                    name, depth, open, ..
                } => format!("dir {depth} {name} {open}"),
                Row::Branch { depth, label, .. } => format!("branch {depth} {label}"),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "dir 0 AK true",
                "dir 1 FIX false",
                "branch 1 top",
                "branch 0 Chatbot",
                "branch 0 master"
            ]
        );
    }

    #[test]
    fn a_remote_target_names_itself_with_its_remote() {
        let target = Target::of(&row("AK/x", Some("origin")));
        assert_eq!(target.full(), "origin/AK/x");
        assert_eq!(Target::of(&row("main", None)).full(), "main");
    }

    #[test]
    fn update_says_how_many_commits_the_branch_gained() {
        assert_eq!(
            updated_message("master", 0),
            "‘master’ is already up to date"
        );
        assert_eq!(
            updated_message("master", 1),
            "‘master’ updated: 1 new commit"
        );
        assert_eq!(
            updated_message("master", 3),
            "‘master’ updated: 3 new commits"
        );
    }

    #[test]
    fn redundant_upstream_is_hidden() {
        assert_eq!(shown_upstream("feature/x", Some("origin/feature/x")), None);
        assert_eq!(
            shown_upstream("feature/x", Some("upstream/feature/x")),
            None
        );
        assert_eq!(
            shown_upstream("feature/x", Some("origin/main")),
            Some("origin/main")
        );
        assert_eq!(
            shown_upstream("main", Some("origin/feature/main")),
            Some("origin/feature/main")
        );
        assert_eq!(shown_upstream("feature/x", None), None);
    }

    #[test]
    fn update_action_is_offered_only_for_non_current_local_branches_with_upstream() {
        let tracked = |name: &str, upstream: Option<&str>| BranchRow {
            name: name.into(),
            remote: None,
            upstream: upstream.map(str::to_owned),
            ..Default::default()
        };

        let other_tracked = branch_actions_for(
            &Target::of(&tracked("master", Some("origin/master"))),
            Some("preprod"),
        );
        let ids: Vec<&str> = other_tracked.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(
            ids,
            [
                "checkout",
                "branch",
                "rebase",
                "merge",
                "update-branch",
                "copy-name",
                "star",
                "rename",
                "delete"
            ]
        );
        assert_eq!(
            other_tracked[4],
            ("update-branch", "Update".to_owned(), true)
        );

        let current_tracked = branch_actions_for(
            &Target::of(&tracked("preprod", Some("origin/preprod"))),
            Some("preprod"),
        );
        let ids: Vec<&str> = current_tracked.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(
            ids,
            [
                "checkout",
                "branch",
                "update",
                "push",
                "copy-name",
                "star",
                "rename",
                "delete"
            ]
        );
        assert_eq!(
            current_tracked[2],
            ("update", "Update Project".to_owned(), true)
        );

        let local_no_upstream =
            branch_actions_for(&Target::of(&tracked("scratch", None)), Some("preprod"));
        assert!(
            !local_no_upstream
                .iter()
                .any(|(id, _, _)| *id == "update-branch" || *id == "update")
        );

        let remote_branch =
            branch_actions_for(&Target::of(&row("master", Some("origin"))), Some("preprod"));
        assert!(
            !remote_branch
                .iter()
                .any(|(id, _, _)| *id == "update-branch" || *id == "update")
        );

        let detached =
            branch_actions_for(&Target::of(&tracked("master", Some("origin/master"))), None);
        let ids: Vec<&str> = detached.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(
            ids,
            [
                "checkout",
                "branch",
                "update-branch",
                "copy-name",
                "star",
                "rename",
                "delete"
            ]
        );
    }

    #[test]
    fn starred_branches_go_local_first_then_by_name() {
        let star = |name: &str, remote: Option<&str>| BranchRow {
            starred: true,
            ..row(name, remote)
        };
        let branches = vec![
            row("feature/a", None),
            star("zeta", Some("origin")),
            star("main", None),
            row("feature/b", Some("origin")),
            star("Feature/c", None),
        ];
        let names = |order: Vec<usize>| -> Vec<String> {
            order
                .into_iter()
                .map(|ix| Target::of(&branches[ix]).full())
                .collect()
        };
        assert_eq!(
            names(starred_order(&branches)),
            ["Feature/c", "main", "origin/zeta"]
        );
    }

    /// The parts of `name` a search highlights.
    fn marked<'a>(query: &str, name: &'a str) -> Option<Vec<&'a str>> {
        let (_, ranges) = word_match(query, name)?;
        Some(ranges.into_iter().map(|r| &name[r]).collect())
    }

    #[test]
    fn a_search_skips_to_the_starts_of_words() {
        for (query, name, parts) in [
            ("cvegroup", "cve_123456_group", &["cve", "group"][..]),
            (
                "releaseapi",
                "RELEASE/billing-service-api",
                &["RELEASE", "api"],
            ),
            ("release api", "RELEASE/new-api", &["RELEASE", "api"]),
            ("origin/top", "origin/topic", &["origin/top"]),
            ("cve12", "cve-2024-12", &["cve", "12"]),
            ("fixbar", "fixFooBar", &["fix", "Bar"]),
            // Inside a word too, as long as nothing is skipped.
            ("eatur", "my-feature", &["eatur"]),
            // A word's start wins over an earlier place inside one.
            ("main", "domain/main", &["main"]),
            ("ş", "aŞ-b", &["Ş"]),
        ] {
            assert_eq!(marked(query, name).as_deref(), Some(parts), "{query}");
        }
        assert_eq!(word_match("main", "domain/main").unwrap().1[0].start, 7);
        for (query, name) in [
            ("main", "merge-again"),
            ("groupcve", "cve_1_group"),
            ("nothing", "main"),
            ("", "main"),
        ] {
            assert_eq!(marked(query, name), None, "{query}");
        }
        let cost = |name| word_match("api", name).unwrap().0;
        assert!(cost("new-api") < cost("rapid"));
        assert!(cost("rapid") < cost("a/p/i"));
        // Many ways to fail, still one pass over the table.
        assert_eq!(marked(&("a".repeat(60) + "b"), &"a-".repeat(120)), None);
    }

    /// The list as text: `[Section]`, `folder/` and branch labels, indented.
    fn outline(
        window: gpui::WindowHandle<BranchPopup>,
        cx: &mut gpui::TestAppContext,
    ) -> Vec<String> {
        window
            .read_with(cx, |popup, _| {
                let rows = popup.rows.iter();
                rows.map(|r| match r {
                    Row::Section { title, .. } => format!("[{title}]"),
                    Row::Folder { name, depth, .. } => format!("{}{name}/", " ".repeat(*depth)),
                    Row::Branch { label, depth, .. } => format!("{}{label}", " ".repeat(*depth)),
                    Row::Action { label, .. } => (*label).to_owned(),
                    Row::Rule => "-".into(),
                    Row::Note(text) => text.clone(),
                })
                .collect()
            })
            .unwrap()
    }

    #[gpui::test]
    fn a_search_keeps_the_trees_and_selects_the_best_branch(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(Default::default(), cx);
        let before = outline(window, cx);
        press(window, "f x", cx);
        assert_eq!(
            outline(window, cx),
            [
                "[Local]", "feat/", " x", "[Remote]", "origin/", " feat/", "  x"
            ]
        );
        assert_eq!(active(window, cx), 2, "the local branch, not its section");

        // A fold made in a search ends with it, and leaves the list's own.
        point_at(window, 1, cx);
        press(window, "enter", cx);
        assert_eq!(
            outline(window, cx),
            ["[Local]", "feat/", "[Remote]", "origin/", " feat/", "  x"]
        );
        press(window, "backspace", cx);
        assert!(outline(window, cx).contains(&" x".to_owned()));
        press(window, "backspace", cx);
        assert_eq!(outline(window, cx), before);
        assert_eq!(active(window, cx), 0);

        // An action the search names stays first.
        press(window, "p u s h", cx);
        assert_eq!(outline(window, cx)[0], "Push…");
        assert_eq!(active(window, cx), 0);
        press(window, "backspace backspace backspace backspace q q", cx);
        assert_eq!(outline(window, cx), ["No matches"]);

        press(window, "backspace backspace f x enter", cx);
        assert_eq!(head(&root), "feat/x");
    }

    #[gpui::test]
    fn a_search_leads_with_the_starred_branches(cx: &mut gpui::TestAppContext) {
        let (_root, window) = popup_on_two_branches(Default::default(), cx);
        window
            .update(cx, |popup, _, _| {
                let branches = &mut popup.info.as_mut().unwrap().branches;
                let topic = |b: &&mut BranchRow| b.name == "topic" && b.remote.is_some();
                branches.iter_mut().find(topic).unwrap().starred = true;
            })
            .unwrap();
        press(window, "t o p", cx);
        assert_eq!(
            outline(window, cx),
            [
                "[Starred]",
                "origin/topic",
                "[Local]",
                "topic",
                "[Remote]",
                "origin/",
                " topic"
            ]
        );
        assert_eq!(active(window, cx), 1);
    }

    #[gpui::test]
    fn the_selection_stays_in_view(cx: &mut gpui::TestAppContext) {
        let (_root, window) = popup_on_two_branches(Default::default(), cx);
        window
            .update(cx, |popup, _, cx| {
                let info = popup.info.as_mut().unwrap();
                info.branches
                    .extend((0..200).map(|n| row(&format!("b{n:03}"), None)));
                info.branches.push(row("zz-b", None));
                popup.rebuild(cx);
            })
            .unwrap();
        let drawn = |cx: &mut gpui::TestAppContext| {
            let at = active(window, cx);
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual
                .debug_bounds(Box::leak(format!("branch-row-{at}").into_boxed_str()))
                .is_some()
        };
        press(window, "b", cx);
        assert!(drawn(cx), "the best match");
        press(window, &"down ".repeat(60), cx);
        assert!(active(window, cx) > 50);
        assert!(drawn(cx), "after the arrow keys");
        press(window, "backspace", cx);
        assert_eq!(active(window, cx), 0);
        assert!(drawn(cx), "the top again");
    }

    #[test]
    fn a_branch_offers_the_star_it_does_not_have() {
        let label = |branch: &BranchRow| {
            branch_actions_for(&Target::of(branch), Some("main"))
                .into_iter()
                .find(|(id, _, _)| *id == "star")
                .map(|(_, label, on)| (label, on))
        };
        assert_eq!(
            label(&row("topic", Some("origin"))),
            Some(("Star".into(), true))
        );
        let starred = BranchRow {
            starred: true,
            ..row("main", None)
        };
        assert_eq!(label(&starred), Some(("Unstar".into(), true)));
    }

    #[gpui::test]
    fn starring_a_row_lists_it_under_starred_and_out_of_recent(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().to_path_buf();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(&["init"]);
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut popup = BranchPopup::new(repo.clone(), cx);
                    popup.info = Some(BranchInfo {
                        current: Some("main".into()),
                        default_branch: Some("main".into()),
                        recent: vec!["topic".into()],
                        branches: vec![
                            BranchRow {
                                starred: true,
                                ..row("main", None)
                            },
                            row("topic", None),
                        ],
                        detached: false,
                    });
                    popup.rebuild(cx);
                    popup
                })
            })
            .unwrap()
        });
        let shape = |cx: &mut gpui::TestAppContext| -> Vec<String> {
            window
                .read_with(cx, |popup, _| {
                    popup
                        .rows
                        .iter()
                        .filter_map(|r| match r {
                            Row::Section { title, .. } => Some(format!("[{title}]")),
                            Row::Branch { label, .. } => Some(label.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap()
        };
        assert_eq!(
            shape(cx),
            [
                "[Current]",
                "main",
                "[Starred]",
                "main",
                "[Recent]",
                "topic",
                "[Local]",
                "main",
                "topic",
                "[Remote]"
            ]
        );
        window
            .update(cx, |popup, _, cx| popup.toggle_star(1, cx))
            .unwrap();
        assert_eq!(
            shape(cx),
            [
                "[Current]",
                "main",
                "[Starred]",
                "main",
                "topic",
                "[Local]",
                "main",
                "topic",
                "[Remote]"
            ]
        );
        cx.run_until_parked();
        window
            .read_with(cx, |popup, _| assert_eq!(popup.error, None))
            .unwrap();
        assert_eq!(git(&["config", "branch.topic.socode-starred"]), "true");
    }

    #[gpui::test]
    fn the_current_branch_leads_the_list_and_folds(cx: &mut gpui::TestAppContext) {
        let (_root, window) = popup_on_two_branches(Default::default(), cx);
        let top = |cx: &mut gpui::TestAppContext| -> Vec<String> {
            window
                .read_with(cx, |popup, _| {
                    popup
                        .rows
                        .iter()
                        .filter_map(|r| match r {
                            Row::Section { title, .. } => Some(format!("[{title}]")),
                            Row::Branch { label, .. } => Some(label.clone()),
                            _ => None,
                        })
                        .take(2)
                        .collect()
                })
                .unwrap()
        };
        let set = |current: Option<&str>, cx: &mut gpui::TestAppContext| {
            window
                .update(cx, |popup, _, cx| {
                    popup.info.as_mut().unwrap().current = current.map(str::to_owned);
                    popup.rebuild(cx);
                })
                .unwrap()
        };
        // A branch in a folder shows its whole name.
        set(Some("feat/x"), cx);
        assert_eq!(top(cx), ["[Current]", "feat/x"]);
        window
            .update(cx, |popup, _, cx| popup.toggle("sec:current", cx))
            .unwrap();
        assert_eq!(top(cx)[0], "[Current]");
        assert_ne!(top(cx)[1], "feat/x");
        // Detached, or on a branch without a commit: nothing to show.
        for current in [None, Some("unborn")] {
            set(current, cx);
            assert_ne!(top(cx)[0], "[Current]");
        }
    }

    /// A repository on `main` with the branches `topic` and `feat/x`, each
    /// also on the remote `origin`, and its popup once they have loaded.
    fn popup_on_two_branches(
        prefs: crate::settings::Preferences,
        cx: &mut gpui::TestAppContext,
    ) -> (tempfile::TempDir, gpui::WindowHandle<BranchPopup>) {
        let root = tempfile::tempdir().unwrap();
        for args in [
            &["init", "-b", "main"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "first",
            ],
            &["branch", "topic"],
            &["branch", "feat/x"],
            &["remote", "add", "origin", "."],
            &["fetch", "origin"],
        ] {
            let out = std::process::Command::new("git")
                .current_dir(root.path())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        }
        let repo = root.path().to_path_buf();
        let window = cx.update(|cx| {
            input::bind(cx);
            cx.set_global(prefs);
            cx.open_window(Default::default(), |window, cx| {
                let popup = cx.new(|cx| BranchPopup::new(repo, cx));
                window.focus(&popup.read(cx).focus(cx), cx);
                popup
            })
            .unwrap()
        });
        cx.run_until_parked();
        cx.refresh().unwrap();
        cx.run_until_parked();
        (root, window)
    }
    fn head(root: &tempfile::TempDir) -> String {
        let out = std::process::Command::new("git")
            .current_dir(root.path())
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }
    /// The list row of the local branch `name`.
    fn row_of(
        window: gpui::WindowHandle<BranchPopup>,
        name: &str,
        cx: &mut gpui::TestAppContext,
    ) -> usize {
        window
            .read_with(cx, |popup, _| {
                let info = popup.info.as_ref().expect("branches loaded");
                popup
                    .rows
                    .iter()
                    .position(
                        |r| matches!(r, Row::Branch { ix, .. } if info.branches[*ix].name == name),
                    )
                    .expect("a row for the branch")
            })
            .unwrap()
    }
    /// The branch whose actions are open and the selected action's id.
    fn open_actions(
        window: gpui::WindowHandle<BranchPopup>,
        cx: &mut gpui::TestAppContext,
    ) -> Option<(String, &'static str, bool)> {
        window
            .read_with(cx, |popup, _| match &popup.mode {
                Mode::Branch(target) => {
                    let (id, _, enabled) = popup.branch_actions(target)[popup.active].clone();
                    Some((target.full(), id, enabled))
                }
                _ => None,
            })
            .unwrap()
    }
    fn click_row(
        window: gpui::WindowHandle<BranchPopup>,
        row: usize,
        modifiers: gpui::Modifiers,
        cx: &mut gpui::TestAppContext,
    ) {
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let label = visual
            .debug_bounds(Box::leak(format!("branch-label-{row}").into_boxed_str()))
            .expect("the branch row is drawn");
        visual.simulate_click(label.center(), modifiers);
        visual.run_until_parked();
    }
    fn press(window: gpui::WindowHandle<BranchPopup>, keys: &str, cx: &mut gpui::TestAppContext) {
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes(keys);
        visual.run_until_parked();
    }
    fn active(window: gpui::WindowHandle<BranchPopup>, cx: &mut gpui::TestAppContext) -> usize {
        window.read_with(cx, |popup, _| popup.active).unwrap()
    }
    fn text(window: gpui::WindowHandle<BranchPopup>, cx: &mut gpui::TestAppContext) -> String {
        window
            .read_with(cx, |popup, cx| popup.search.read(cx).content.to_string())
            .unwrap()
    }
    fn point_at(
        window: gpui::WindowHandle<BranchPopup>,
        row: usize,
        cx: &mut gpui::TestAppContext,
    ) {
        window
            .update(cx, |popup, _, cx| {
                popup.active = row;
                cx.notify();
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_click_on_a_branch_checks_it_out_by_default(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(Default::default(), cx);
        let topic = row_of(window, "topic", cx);
        // The arrows do not leave the list.
        point_at(window, topic, cx);
        press(window, "right", cx);
        assert_eq!(open_actions(window, cx), None);
        assert_eq!(head(&root), "main");
        click_row(window, topic, gpui::Modifiers::none(), cx);
        assert_eq!(open_actions(window, cx), None);
        assert_eq!(head(&root), "topic");
    }

    #[gpui::test]
    fn enter_on_a_branch_checks_it_out_by_default(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(Default::default(), cx);
        let topic = row_of(window, "topic", cx);
        point_at(window, topic, cx);
        press(window, "enter", cx);
        assert_eq!(head(&root), "topic");
    }

    fn actions_on_click() -> crate::settings::Preferences {
        crate::settings::Preferences {
            branch_click: "actions".into(),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn a_click_on_a_branch_can_open_its_actions_instead(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(actions_on_click(), cx);
        let opened = Some(("topic".to_owned(), "checkout", true));
        let topic = row_of(window, "topic", cx);
        click_row(window, topic, gpui::Modifiers::none(), cx);
        assert_eq!(open_actions(window, cx), opened);
        assert_eq!(head(&root), "main", "the click alone switches nothing");

        // Left arrow and Escape go back to the branch's row.
        press(window, "left", cx);
        assert_eq!(open_actions(window, cx), None);
        assert_eq!(active(window, cx), topic);
        press(window, "right", cx);
        assert_eq!(open_actions(window, cx), opened);
        press(window, "escape", cx);
        assert_eq!(open_actions(window, cx), None);
        assert_eq!(active(window, cx), topic);
        assert_eq!(head(&root), "main");

        // Enter opens the actions, Enter again takes Checkout.
        press(window, "enter", cx);
        assert_eq!(open_actions(window, cx), opened);
        assert_eq!(head(&root), "main");
        press(window, "enter", cx);
        assert_eq!(head(&root), "topic");
    }

    fn branch_at(popup: &BranchPopup, row: usize) -> usize {
        let Row::Branch { ix, .. } = popup.rows[row] else {
            panic!("row {row} is not a branch");
        };
        ix
    }
    fn row_of_action(
        window: gpui::WindowHandle<BranchPopup>,
        action: &str,
        cx: &mut gpui::TestAppContext,
    ) -> usize {
        window
            .read_with(cx, |popup, _| {
                popup
                    .rows
                    .iter()
                    .position(|r| matches!(r, Row::Action { id, .. } if *id == action))
                    .expect("the action's row")
            })
            .unwrap()
    }
    fn naming_a_new_branch(
        window: gpui::WindowHandle<BranchPopup>,
        cx: &mut gpui::TestAppContext,
    ) -> bool {
        window
            .read_with(cx, |popup, _| {
                matches!(popup.mode, Mode::Create { base: None })
            })
            .unwrap()
    }

    #[gpui::test]
    fn copying_a_branch_name_puts_its_full_name_on_the_clipboard(cx: &mut gpui::TestAppContext) {
        let (_root, window) = popup_on_two_branches(Default::default(), cx);
        press(window, "t o p", cx);
        let local = row_of(window, "topic", cx);
        let said = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = said.clone();
        window
            .update(cx, |_, _, cx| {
                cx.subscribe_self(move |_, event: &PopupEvent, _| {
                    if let PopupEvent::Copied(what) = event {
                        heard.borrow_mut().push(what.clone());
                    }
                })
                .detach()
            })
            .unwrap();
        // Remote's section and origin's folder are in between.
        for (at, name) in [(local, "topic"), (local + 3, "origin/topic")] {
            window
                .update(cx, |popup, _, cx| {
                    popup.open_branch(branch_at(popup, at), cx);
                    popup.run_branch_action("copy-name", cx);
                })
                .unwrap();
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(name));
        }
        cx.run_until_parked();
        assert_eq!(*said.borrow(), ["Copied ‘topic’", "Copied ‘origin/topic’"]);
    }

    #[gpui::test]
    fn going_back_from_a_branch_keeps_the_search_and_the_row(cx: &mut gpui::TestAppContext) {
        // Escape from the chevron's actions is the same in both settings.
        for prefs in [Default::default(), actions_on_click()] {
            let (root, window) = popup_on_two_branches(prefs, cx);
            press(window, "t o p", cx);
            // Past Remote's section and origin's folder.
            let remote = row_of(window, "topic", cx) + 3;
            assert_eq!(text(window, cx), "top");
            window
                .update(cx, |popup, _, cx| {
                    popup.active = remote;
                    popup.open_branch(branch_at(popup, remote), cx);
                })
                .unwrap();
            assert_eq!(
                open_actions(window, cx),
                Some(("origin/topic".to_owned(), "checkout", true))
            );
            // Typing while the actions show is not a new search, and Enter
            // after coming back is on the branch again, not on the first row.
            press(window, "z down escape", cx);
            assert_eq!(open_actions(window, cx), None);
            assert_eq!(text(window, cx), "top");
            assert_eq!(active(window, cx), remote);

            // An action that asks for a name comes back to the same place.
            window
                .update(cx, |popup, _, cx| {
                    popup.open_branch(branch_at(popup, remote), cx);
                    popup.run_branch_action("branch", cx);
                })
                .unwrap();
            press(window, "n e w escape", cx);
            assert_eq!(text(window, cx), "top");
            assert_eq!(active(window, cx), remote);
            assert_eq!(head(&root), "main");

            // New Branch… from the list has no place to return to, and the
            // left arrow stays in the name being typed.
            press(window, "backspace backspace backspace", cx);
            let new = row_of_action(window, "new", cx);
            point_at(window, new, cx);
            press(window, "enter", cx);
            assert!(naming_a_new_branch(window, cx));
            press(window, "a b left c", cx);
            assert_eq!(text(window, cx), "acb");
            assert!(naming_a_new_branch(window, cx));
            press(window, "escape", cx);
            assert_eq!(text(window, cx), "");
            assert_eq!(active(window, cx), 0);
        }
    }

    #[gpui::test]
    fn going_back_from_a_branch_keeps_the_scroll_position(cx: &mut gpui::TestAppContext) {
        let (_root, window) = popup_on_two_branches(actions_on_click(), cx);
        window
            .update(cx, |popup, _, cx| {
                let info = popup.info.as_mut().unwrap();
                info.branches
                    .extend((0..200).map(|n| row(&format!("b{n:03}"), None)));
                popup.rebuild(cx);
            })
            .unwrap();
        cx.run_until_parked();
        let far = row_of(window, "b150", cx);
        window
            .update(cx, |popup, _, cx| {
                popup.scroll.scroll_to_item(far, ScrollStrategy::Top);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        let offset = |cx: &mut gpui::TestAppContext| {
            window
                .read_with(cx, |popup, _| popup.scroll.0.borrow().base_handle.offset())
                .unwrap()
        };
        let scrolled = offset(cx);
        assert!(scrolled.y < px(-1000.), "scrolled down: {scrolled:?}");
        click_row(window, far, gpui::Modifiers::none(), cx);
        assert_eq!(
            open_actions(window, cx),
            Some(("b150".to_owned(), "checkout", true))
        );
        press(window, "left", cx);
        assert_eq!(active(window, cx), far);
        assert_eq!(offset(cx), scrolled);
    }

    #[gpui::test]
    fn the_second_click_of_a_double_click_runs_no_action(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(actions_on_click(), cx);
        let topic = row_of(window, "topic", cx);
        click_row(window, topic, gpui::Modifiers::none(), cx);
        let opened = Some(("topic".to_owned(), "checkout", true));
        assert_eq!(open_actions(window, cx), opened);
        let click = |click_count: usize, cx: &mut gpui::TestAppContext| {
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            let position = visual.debug_bounds("branch-action-0").unwrap().center();
            visual.simulate_event(gpui::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: gpui::Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            visual.simulate_event(gpui::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: gpui::Modifiers::none(),
                click_count,
            });
            visual.run_until_parked();
        };
        click(2, cx);
        assert_eq!(open_actions(window, cx), opened);
        assert_eq!(head(&root), "main");
        click(1, cx);
        assert_eq!(head(&root), "topic");
    }

    #[gpui::test]
    fn an_unknown_click_setting_checks_out(cx: &mut gpui::TestAppContext) {
        let prefs = crate::settings::Preferences {
            branch_click: "menu".into(),
            ..Default::default()
        };
        let (root, window) = popup_on_two_branches(prefs, cx);
        let topic = row_of(window, "topic", cx);
        click_row(window, topic, gpui::Modifiers::none(), cx);
        assert_eq!(open_actions(window, cx), None);
        assert_eq!(head(&root), "topic");
    }

    #[gpui::test]
    fn a_remote_branch_opens_its_actions_too(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(actions_on_click(), cx);
        press(window, "o r i g i n / t o p", cx);
        assert_eq!(outline(window, cx), ["[Remote]", "origin/", " topic"]);
        click_row(window, 2, gpui::Modifiers::none(), cx);
        // The pointer now rests on another action, which that selects.
        point_at(window, 0, cx);
        assert_eq!(
            open_actions(window, cx),
            Some(("origin/topic".to_owned(), "checkout", true))
        );
        assert_eq!(head(&root), "main");
        press(window, "enter", cx);
        assert_eq!(head(&root), "topic");
    }

    #[gpui::test]
    fn enter_keeps_its_meaning_on_rows_that_are_not_other_branches(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(actions_on_click(), cx);
        let events = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = events.clone();
        window
            .update(cx, |_, _, cx| {
                cx.subscribe_self(move |_, _: &PopupEvent, _| flag.set(true))
                    .detach()
            })
            .unwrap();
        // A folder folds and unfolds.
        let folder = window
            .read_with(cx, |popup, _| {
                popup
                    .rows
                    .iter()
                    .position(
                        |r| matches!(r, Row::Folder { name, open: false, .. } if name == "feat"),
                    )
                    .expect("feat/x is in a closed folder")
            })
            .unwrap();
        point_at(window, folder, cx);
        press(window, "right", cx);
        press(window, "enter", cx);
        window
            .read_with(cx, |popup, _| {
                assert!(matches!(popup.mode, Mode::List));
                assert!(matches!(popup.rows[folder], Row::Folder { open: true, .. }));
            })
            .unwrap();
        // The current branch shows its actions; Enter on its Checkout,
        // which is off, does nothing.
        let main = row_of(window, "main", cx);
        point_at(window, main, cx);
        press(window, "enter", cx);
        let on_main = Some(("main".to_owned(), "checkout", false));
        assert_eq!(open_actions(window, cx), on_main);
        press(window, "enter", cx);
        assert_eq!(open_actions(window, cx), on_main);
        assert_eq!(head(&root), "main");
        assert!(!events.get(), "nothing ran and the popup stayed open");
        press(window, "left", cx);
        assert_eq!(active(window, cx), main);
        // New Branch… asks for a name.
        let new = row_of_action(window, "new", cx);
        point_at(window, new, cx);
        press(window, "right", cx);
        press(window, "enter", cx);
        assert!(naming_a_new_branch(window, cx));
    }

    #[gpui::test]
    fn a_command_click_checks_out_even_when_a_click_opens_actions(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(actions_on_click(), cx);
        let topic = row_of(window, "topic", cx);
        click_row(window, topic, gpui::Modifiers::secondary_key(), cx);
        assert_eq!(open_actions(window, cx), None);
        assert_eq!(head(&root), "topic");
    }

    #[gpui::test]
    fn the_right_arrow_moves_in_a_search_before_it_opens_actions(cx: &mut gpui::TestAppContext) {
        let (_root, window) = popup_on_two_branches(actions_on_click(), cx);
        press(window, "t o p left", cx);
        window
            .read_with(cx, |popup, _| {
                assert!(matches!(popup.rows[popup.active], Row::Branch { .. }))
            })
            .unwrap();
        press(window, "right", cx);
        assert_eq!(
            open_actions(window, cx),
            None,
            "the caret had a letter to cross"
        );
        press(window, "right", cx);
        assert_eq!(
            open_actions(window, cx),
            Some(("topic".to_owned(), "checkout", true))
        );
    }

    #[gpui::test]
    fn the_current_branch_and_other_rows_keep_their_click(cx: &mut gpui::TestAppContext) {
        let (root, window) = popup_on_two_branches(actions_on_click(), cx);
        // A section still folds.
        let local = window
            .read_with(cx, |popup, _| {
                popup
                    .rows
                    .iter()
                    .position(|r| {
                        matches!(
                            r,
                            Row::Section {
                                key: "sec:local",
                                open: true,
                                ..
                            }
                        )
                    })
                    .unwrap()
            })
            .unwrap();
        window
            .update(cx, |popup, _, cx| popup.activate_row(local, false, cx))
            .unwrap();
        window
            .read_with(cx, |popup, _| {
                assert!(matches!(popup.mode, Mode::List));
                assert!(!popup.expanded.contains("sec:local"));
            })
            .unwrap();
        window
            .update(cx, |popup, _, cx| popup.activate_row(local, false, cx))
            .unwrap();
        // The current branch shows its actions, where Checkout is off. The
        // pointer rests on whichever action took the row's place, so the
        // active action is not the one to look at.
        let main = row_of(window, "main", cx);
        click_row(window, main, gpui::Modifiers::none(), cx);
        let checkout = window
            .read_with(cx, |popup, _| match &popup.mode {
                Mode::Branch(target) => {
                    let (id, _, enabled) = popup.branch_actions(target)[0].clone();
                    Some((target.full(), id, enabled))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(checkout, Some(("main".to_owned(), "checkout", false)));
        assert_eq!(head(&root), "main");
    }

    #[gpui::test]
    fn branch_rows_fill_popup_and_keep_chevron_visible_at_right_edge(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{Bounds, VisualTestContext, WindowBounds, WindowOptions, point, size};

        let popup_width = px(420.);
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(popup_width, px(560.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut popup = BranchPopup::new(PathBuf::from("/nonexistent"), cx);
                        popup.info = Some(BranchInfo {
                            current: Some("short".into()),
                            default_branch: Some("main".into()),
                            recent: vec![],
                            branches: vec![
                                BranchRow {
                                    name: "short".into(),
                                    remote: None,
                                    upstream: Some("origin/other".into()),
                                    ahead: 1,
                                    behind: 2,
                                    starred: false,
                                },
                                BranchRow {
                                    name: "medium-branch-name-that-fits-alone".into(),
                                    remote: None,
                                    upstream: None,
                                    ahead: 0,
                                    behind: 71,
                                    starred: false,
                                },
                                BranchRow {
                                    name: "medium-branch-name-that-fits-alone".into(),
                                    remote: None,
                                    upstream: Some(
                                        "origin/very-long-upstream-name-that-must-shrink-first-before-branch"
                                            .into(),
                                    ),
                                    ahead: 0,
                                    behind: 71,
                                    starred: false,
                                },
                                BranchRow {
                                    name: "very-long-branch-name-that-overflows-the-entire-popup-width-even-alone-1234567890"
                                        .into(),
                                    remote: None,
                                    upstream: Some("origin/different-upstream-name".into()),
                                    ahead: 3,
                                    behind: 71,
                                    starred: false,
                                },
                            ],
                            detached: false,
                        });
                        popup.rebuild(cx);
                        popup
                    })
                },
            )
            .unwrap()
        });
        cx.refresh().unwrap();
        cx.run_until_parked();

        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        let branch_rows: Vec<(usize, usize, String)> = window
            .read_with(cx, |popup, _| {
                popup
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, r)| match r {
                        Row::Branch { ix: bix, label, .. } => Some((ix, *bix, label.clone())),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap();
        // The four local branches, and the current one again under Current.
        assert_eq!(branch_rows.len(), 5);

        let bounds = |visual: &mut VisualTestContext, selector: String| {
            visual
                .update(|window, _| window.debug_bounds(&selector))
                .unwrap_or_else(|| panic!("missing bounds for {selector}"))
        };

        // Action row (index 0) shares `base` and spans the popup width with 6px margins too.
        let action_row = bounds(visual, "branch-row-0".into());
        assert!((action_row.origin.x - px(6.)).abs() <= px(1.));
        assert!((action_row.right() - (popup_width - px(6.))).abs() <= px(1.));

        for (ix, _, label) in &branch_rows {
            let row = bounds(visual, format!("branch-row-{ix}"));
            let more = bounds(visual, format!("branch-more-{ix}"));
            // Row keeps 6px side margins inside the popup width.
            assert!(
                (row.origin.x - px(6.)).abs() <= px(1.),
                "{label}: row left {:?}",
                row.origin.x
            );
            assert!(
                (row.right() - (popup_width - px(6.))).abs() <= px(1.),
                "{label}: row right {:?} vs expected {:?}",
                row.right(),
                popup_width - px(6.)
            );
            // Chevron is 20px wide and sits at the right edge of the row (inside 8px padding).
            assert!(
                (more.size.width - px(20.)).abs() <= px(1.),
                "{label}: chevron width {:?}",
                more.size.width
            );
            assert!(
                (more.right() - (popup_width - px(14.))).abs() <= px(1.),
                "{label}: chevron right {:?} vs expected {:?}",
                more.right(),
                popup_width - px(14.)
            );
        }

        // Upstream shrinks first while the branch label keeps its full natural width.
        let medium_plain = branch_rows.iter().find(|(_, bix, _)| *bix == 1).unwrap().0;
        let medium_with_upstream = branch_rows.iter().find(|(_, bix, _)| *bix == 2).unwrap().0;
        let plain_label = bounds(visual, format!("branch-label-{medium_plain}"));
        let with_up_label = bounds(visual, format!("branch-label-{medium_with_upstream}"));
        let with_up_upstream = bounds(visual, format!("branch-upstream-{medium_with_upstream}"));
        assert!(
            (with_up_label.size.width - plain_label.size.width).abs() <= px(1.),
            "branch label shrank before upstream ran out: {:?} vs {:?}",
            with_up_label.size.width,
            plain_label.size.width
        );
        assert!(
            with_up_upstream.size.width > px(10.),
            "expected upstream to occupy remaining space, got {:?}",
            with_up_upstream.size.width
        );

        // Once the branch label alone exceeds the row, upstream shrinks to zero and
        // the branch label shrinks while behind/ahead counts and chevron stay intact.
        let very_long = branch_rows.iter().find(|(_, bix, _)| *bix == 3).unwrap().0;
        let long_upstream = bounds(visual, format!("branch-upstream-{very_long}"));
        let long_behind = bounds(visual, format!("branch-behind-{very_long}"));
        let long_ahead = bounds(visual, format!("branch-ahead-{very_long}"));
        let long_more = bounds(visual, format!("branch-more-{very_long}"));
        assert!(
            long_upstream.size.width <= px(1.),
            "upstream should shrink to zero before branch shrinks, got {:?}",
            long_upstream.size.width
        );
        assert!(long_behind.size.width > px(10.));
        assert!(long_ahead.size.width > px(10.));
        assert!(long_ahead.right() < long_more.origin.x);
    }

    #[gpui::test]
    fn a_branch_checked_out_in_another_worktree_is_offered_not_switched(
        cx: &mut gpui::TestAppContext,
    ) {
        let (root, window) = popup_on_two_branches(Default::default(), cx);
        let other = tempfile::tempdir().unwrap();
        let worktree = other.path().join("topic");
        let out = std::process::Command::new("git")
            .current_dir(root.path())
            .args(["worktree", "add"])
            .arg(&worktree)
            .arg("topic")
            .output()
            .unwrap();
        assert!(out.status.success(), "git worktree add: {out:?}");
        let heard = std::rc::Rc::new(std::cell::RefCell::new(None));
        let sink = heard.clone();
        window
            .update(cx, |_, _, cx| {
                cx.subscribe_self(move |_, event: &PopupEvent, _| {
                    if let PopupEvent::CheckedOutIn(path) = event {
                        *sink.borrow_mut() = Some(PathBuf::from(path));
                    }
                })
                .detach()
            })
            .unwrap();
        for remote in [None, Some("origin".to_owned())] {
            let target = Target {
                name: "topic".into(),
                remote,
                has_upstream: false,
                starred: false,
            };
            window
                .update(cx, |popup, _, cx| popup.checkout(target, cx))
                .unwrap();
            cx.run_until_parked();
            let path = heard.borrow_mut().take().expect("CheckedOutIn");
            assert_eq!(
                path.canonicalize().unwrap(),
                worktree.canonicalize().unwrap()
            );
        }
        assert_eq!(head(&root), "main");
        window
            .read_with(cx, |popup, _| assert_eq!(popup.error, None))
            .unwrap();
    }
}
