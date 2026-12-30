//! The side menu's Changes: how much a chat's checkout differs from the
//! default branch, and the pull requests linked to the chat or its branch.
//! Read off the UI thread, and only while the menu is drawn.
use super::session_menu::{menu_row, pressable, row_tip};
use super::*;
use crate::{
    inbox::state_color,
    right_panel::{format_integer, tabular},
    theme::{content, diff_foreground, icon, icon_button_menu, is_light, tip},
};
use gpui::Task;
use socode_core::{
    contributions::Kind,
    scm::{self, BranchTotals, Checks, PullOverview, local_repo},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_secs(60);
const MAX_PULLS: usize = 8;

/// Where the section reads from: `git` and `gh`, or a fake in tests.
pub(crate) trait ChangesHost: Send + Sync {
    fn totals(&self, cwd: &str) -> Result<BranchTotals, String>;
    fn branch_pulls(&self, cwd: &str) -> Result<Vec<PullOverview>, String>;
    fn pull(&self, cwd: &str, repo: Option<&str>, number: i64) -> Result<PullOverview, String>;
}

struct Scm;
impl ChangesHost for Scm {
    fn totals(&self, cwd: &str) -> Result<BranchTotals, String> {
        unless_testing(|| scm::branch_totals(cwd))
    }
    fn branch_pulls(&self, cwd: &str) -> Result<Vec<PullOverview>, String> {
        unless_testing(|| scm::branch_pulls(cwd))
    }
    fn pull(&self, cwd: &str, repo: Option<&str>, number: i64) -> Result<PullOverview, String> {
        unless_testing(|| scm::pull_overview(cwd, repo, number))
    }
}

pub(super) fn default_host() -> Arc<dyn ChangesHost> {
    #[cfg(feature = "selftest")]
    if super::session_changes_fixture::on() {
        return Arc::new(super::session_changes_fixture::Sample);
    }
    Arc::new(Scm)
}

/// Tests that bring no fake start no process either.
pub(super) fn unless_testing<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if cfg!(test) {
        return Err("Not available in tests".into());
    }
    run()
}

/// What one read of a chat's checkout found.
#[derive(Clone, Default)]
pub(super) struct Reading {
    pub(super) folder: String,
    /// The repository's name, or the folder's without a remote.
    name: String,
    pub(super) totals: Option<BranchTotals>,
    /// Open ones first. `None` when the host could not be asked.
    pub(super) pulls: Option<Vec<PullOverview>>,
    /// The branch itself has an open pull request, not only the chat.
    pub(super) branch_open: bool,
}

#[derive(Default)]
pub(super) struct SessionChanges {
    pub(super) shown: Reading,
    read_at: Option<Instant>,
    loading: bool,
    /// The next draw reads again, however new `shown` is.
    pub(super) stale: bool,
    /// The chat was working when last drawn.
    busy: bool,
    /// Redraws an open menu once `shown` is old; replaced by each read.
    _wake: Option<Task<()>>,
    /// The pull request being merged from this menu.
    pub(super) merging: Option<i64>,
}

fn read(
    host: &dyn ChangesHost,
    store: &Database,
    session: i64,
    folder: String,
    linked: Option<(String, i64)>,
) -> Reading {
    let name = local_repo(Path::new(&folder))
        .and_then(|repo| Some(project_name(&repo.remote?.base)))
        .unwrap_or_else(|| project_name(&folder));
    let totals = host.totals(&folder).ok();
    let pulls = host.branch_pulls(&folder).ok();
    let branch_open = pulls.iter().flatten().any(|pull| pull.state == "open");
    let pulls = pulls.map(|mut pulls| {
        let made = locked(store)
            .and_then(|store| store.contributions(&[session], 0))
            .unwrap_or_default();
        let made = (made.iter().rev())
            .filter(|item| matches!(item.kind, Kind::Opened | Kind::Merged))
            .filter_map(|item| {
                let (repo, number) = item.reference.split_once('#')?;
                Some((repo.to_owned(), number.parse::<i64>().ok()?))
            });
        for (repo, number) in linked.into_iter().chain(made) {
            if pulls.len() >= MAX_PULLS {
                break;
            }
            let listed = (pulls.iter())
                .any(|pull| pull.number == number && pull.repo.eq_ignore_ascii_case(&repo));
            if !listed {
                pulls.extend(host.pull(&folder, Some(&repo), number).ok());
            }
        }
        pulls.sort_by_key(|pull| pull.state != "open");
        pulls.truncate(MAX_PULLS);
        pulls
    });
    Reading {
        folder,
        name,
        totals,
        pulls,
        branch_open,
    }
}

fn totals_tip(base: Option<&str>) -> String {
    match base {
        Some(base) => {
            format!("Compared with {base}: this branch's commits and uncommitted changes")
        }
        None => "Uncommitted changes, compared with the last commit".into(),
    }
}

fn totals_text(totals: &BranchTotals) -> String {
    let files = match totals.files {
        1 => "1 file".to_owned(),
        files => format!("{} files", format_integer(files)),
    };
    format!(
        "{files} changed, +{} -{}",
        format_integer(totals.additions),
        format_integer(totals.deletions)
    )
}

fn pull_text(state: &str, checks: &Checks) -> String {
    match checks_text(checks) {
        Some(checks) => format!("{state} \u{b7} {checks}"),
        None => state.to_owned(),
    }
}

fn checks_text(checks: &Checks) -> Option<String> {
    if checks.failed > 0 {
        Some(format!("{} failing", checks.failed))
    } else if checks.pending > 0 {
        Some(format!("{} pending", checks.pending))
    } else {
        (checks.passed > 0).then(|| "All checks passed".into())
    }
}

/// The inbox's color for a pull request's state, dark enough for a glyph on a
/// light theme.
fn state_ink(state: &str) -> gpui::Hsla {
    if !is_light() {
        return state_color(state);
    }
    match state {
        "Merged" => rgb(0x7c3aed).into(),
        "Closed" => rgb(0xbe123c).into(),
        "Draft" => content(0.55),
        _ => rgb(0x047857).into(),
    }
}

/// A line below a row, starting where the row's label does.
fn under_row() -> gpui::Div {
    div().flex().items_center().pl(px(TAB_TILE.w + 16.)).pr_2()
}

fn line_counts(additions: i64, deletions: i64) -> gpui::Div {
    div()
        .flex_shrink_0()
        .flex()
        .gap(px(6.))
        .text_size(px(12.))
        .font_features(tabular())
        .child(
            div()
                .text_color(diff_foreground(true))
                .child(format!("+{}", format_integer(additions))),
        )
        .child(
            div()
                .text_color(diff_foreground(false))
                .child(format!("-{}", format_integer(deletions))),
        )
}

// ---- Reading ----

impl Shell {
    /// A menu that is shut reads anew when it opens next.
    pub(super) fn expire_closed_changes(&mut self, cx: &App) {
        let mut cached = std::mem::take(&mut self.session_changes);
        cached.retain(|host, changes| {
            changes.stale |= !self.session_menu_open(*host, cx);
            self.session_summaries.contains_key(host)
        });
        self.session_changes = cached;
    }

    /// Starts a read when what `host`'s menu shows is missing, of another
    /// folder, old, or from before the chat's last turn ended.
    fn refresh_changes(&mut self, host: i64, folder: &str, cx: &mut Context<Self>) {
        // A menu sliding shut is still drawn.
        if !self.session_menu_open(host, cx) {
            return;
        }
        let session = self.session_metadata(host, cx);
        let busy = session.busy;
        let linked = (session.summary.work_item.as_ref())
            .filter(|item| item.kind == "pr")
            .map(|item| (item.repo.clone(), item.number as i64));
        let now = cx.background_executor().now();
        let changes = self.session_changes.entry(host).or_default();
        let finished = std::mem::replace(&mut changes.busy, busy) && !busy;
        changes.stale |= finished;
        let fresh = changes.shown.folder == folder
            && (changes.read_at).is_some_and(|at| now.duration_since(at) < REFRESH);
        if changes.loading || (fresh && !changes.stale) {
            return;
        }
        changes.loading = true;
        changes.stale = false;
        let (source, store) = (self.changes_host.clone(), self.store.clone());
        let folder = folder.to_owned();
        let work = cx
            .background_executor()
            .spawn(async move { read(&*source, &store, host, folder, linked) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| this.changes_read(host, found, cx));
        })
        .detach();
    }

    fn changes_read(&mut self, host: i64, found: Reading, cx: &mut Context<Self>) {
        // A chat that moved meanwhile reads its new folder on the next draw.
        let current = self.session_summaries.contains_key(&host)
            && self.session_working_copy(host, cx) == found.folder;
        let Some(changes) = self.session_changes.get_mut(&host) else {
            return;
        };
        changes.loading = false;
        if current {
            changes.shown = found;
            changes.read_at = Some(cx.background_executor().now());
            changes._wake = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REFRESH).await;
                let _ = this.update(cx, |this, cx| {
                    if this.session_menu_open(host, cx) {
                        cx.notify();
                    }
                });
            }));
        }
        cx.notify();
    }

    fn listed_pull(&self, host: i64, at: usize) -> Option<&PullOverview> {
        let shown = &self.session_changes.get(&host)?.shown;
        shown.pulls.as_ref()?.get(at)
    }
}

// ---- What a row does ----

impl Shell {
    fn open_menu_changes(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(host, window, cx);
        self.show_changes(window, cx);
    }

    /// Drops `target`'s menu under `anchor`, or takes it away again.
    pub(super) fn toggle_menu_under(
        &mut self,
        target: &MenuTarget,
        anchor: &AnchorSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_open(target) {
            self.close_menu(cx);
        } else {
            self.open_menu(target.clone(), Anchor::Slot(anchor.clone()), window, cx);
        }
    }

    pub(super) fn session_pull_menu(
        &self,
        host: i64,
        at: usize,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let label = match self.listed_pull(host, at) {
            Some(pull) => format!("Pull request #{}", pull.number),
            None => "Pull request".into(),
        };
        let items: Vec<MenuItem> = vec![
            MenuAction::new("open", "Open in Browser")
                .icon("external-link")
                .into(),
            MenuItem::Separator,
            MenuAction::new("copy-link", "Copy Link").into(),
            MenuAction::new("copy-number", "Copy Number").into(),
        ];
        (label.into(), items, 228., MenuStyle::Explorer)
    }

    pub(super) fn run_session_pull_menu(
        &mut self,
        host: i64,
        at: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pull) = self.listed_pull(host, at) else {
            return;
        };
        let (url, number) = (pull.url.clone(), pull.number);
        self.menu_chose(host, cx);
        match action {
            "open" => crate::shell::browser_links::open_link(&url, false, window, cx),
            "copy-link" => cx.write_to_clipboard(ClipboardItem::new_string(url)),
            "copy-number" => cx.write_to_clipboard(ClipboardItem::new_string(format!("#{number}"))),
            _ => {}
        }
    }
}

// ---- Drawing ----

impl Shell {
    pub(super) fn menu_changes_section(
        &mut self,
        host: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let folder = self.session_working_copy(host, cx).to_owned();
        self.refresh_changes(host, &folder, cx);
        let changes = (self.session_changes.get(&host))
            .map(|changes| changes.shown.clone())
            .filter(|shown| shown.folder == folder)?;
        let mut rows = Vec::new();
        if let Some(totals) = changes.totals.as_ref().filter(|totals| totals.files > 0) {
            // Create PR: session_pulls.rs.
            let create = self.create_pr_button(host, &changes, cx);
            rows.push(self.totals_row(host, &changes.name, totals, create, cx));
        }
        for (at, pull) in changes.pulls.iter().flatten().enumerate() {
            rows.push(self.pull_block(host, at, pull, cx));
        }
        (!rows.is_empty()).then(|| self.folding_section(host, "changes", "Changes", rows, cx))
    }

    fn totals_row(
        &self,
        host: i64,
        name: &str,
        totals: &BranchTotals,
        create: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = menu_row(
            "session-menu-totals",
            format!("session-menu-totals-{host}"),
            icon("file-diff", 16.),
            name.to_owned(),
        );
        let menu_open = self.menu_open(&MenuTarget::SessionCreatePr(host));
        let row = pressable(row, format!("Open the changes in {name}"), false)
            .child(line_counts(totals.additions, totals.deletions))
            .when(!menu_open, |d| {
                d.tooltip(row_tip(
                    &totals_text(totals),
                    &totals_tip(totals.base.as_deref()),
                ))
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_menu_changes(host, window, cx)),
            );
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(row)
            .children(create.map(|button| under_row().py_1().child(button)))
            .into_any_element()
    }

    fn pull_block(
        &self,
        host: i64,
        at: usize,
        pull: &PullOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, state) = match pull.state.as_str() {
            "merged" => ("git-merge", "Merged"),
            "closed" => ("git-pull-request-closed", "Closed"),
            _ if pull.draft => ("git-pull-request-draft", "Draft"),
            _ => ("git-pull-request", "Open"),
        };
        let target = MenuTarget::SessionPull(host, at);
        let menu_open = self.menu_open(&target);
        let anchor = AnchorSlot::default();
        let more = icon_button_menu(
            "session-menu-pull-more",
            "More",
            "more-horizontal",
            menu_open,
        )
        .debug_selector(move || format!("session-menu-pull-more-{host}-{at}"))
        .relative()
        .when(menu_open, |d| d.bg(content(0.07)))
        .child(anchor.probe())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_menu_under(&target, &anchor, window, cx)
        }));
        let row = menu_row(
            "session-menu-pull-title",
            format!("session-menu-pull-title-{host}-{at}"),
            icon(glyph, 16.).text_color(state_ink(state)),
            pull.title.clone(),
        );
        let url = pull.url.clone();
        let title = pressable(row, format!("{state} pull request: {}", pull.title), false)
            .child(more)
            .when(!menu_open, |d| {
                d.tooltip(row_tip(&pull.title, &pull_text(state, &pull.checks)))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_menu_url(host, url.clone(), window, cx)
            }));
        div()
            .id(("session-menu-pull", at))
            .debug_selector(move || format!("session-menu-pull-{host}-{at}"))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(title)
            .child(
                under_row()
                    .h(px(20.))
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(content(0.45))
                    .child(format!("#{}", pull.number))
                    .child(line_counts(pull.additions, pull.deletions))
                    .child(div().flex_1())
                    .children(self.checks_mark(host, at, &pull.checks, cx)),
            )
            // Merge: session_pulls.rs.
            .children(
                self.merge_button(host, at, pull, cx)
                    .map(|button| under_row().py_1().child(button)),
            )
            .into_any_element()
    }

    fn checks_mark(
        &self,
        host: i64,
        at: usize,
        checks: &Checks,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let text = checks_text(checks)?;
        let mark = div()
            .id("session-menu-pull-checks")
            .debug_selector(move || format!("session-menu-pull-checks-{host}-{at}"))
            .flex_shrink_0();
        let mark = if checks.failed > 0 {
            mark.text_color(diff_foreground(false))
                .when_some(checks.url.clone(), |d, url| {
                    d.role(Role::Button)
                        .aria_label(text.clone())
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .tooltip(tip("Open checks"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_menu_url(host, url.clone(), window, cx)
                        }))
                })
                .child(text)
        } else if checks.pending > 0 {
            mark.child(text)
        } else {
            mark.size(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .aria_label(text.clone())
                .tooltip(tip(text))
                .child(div().size(px(6.)).rounded_full().bg(diff_foreground(true)))
        };
        Some(mark.into_any_element())
    }
}

#[cfg(test)]
#[path = "session_changes_tests.rs"]
pub(super) mod tests;
