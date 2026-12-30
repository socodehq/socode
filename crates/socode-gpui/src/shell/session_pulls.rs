//! What the side menu's Changes section does to pull requests: Create PR,
//! through the app's own dialog, and Merge, after a confirmation.
use super::session_changes::{ChangesHost, Reading, unless_testing};
use super::*;
use crate::{
    changes::{Changes, PullCreated, split_button},
    pr_dialog::small_button,
    right_panel::spinner,
    theme::{content, tip},
};
use gpui::{AsyncApp, WeakEntity};
use socode_core::{
    files::path_key,
    scm::{self, MergeMethod, MergeSetup, Mergeable, PullOverview},
};

/// What a merge goes through: `gh`, or a fake in tests.
pub(crate) trait MergeHost: Send + Sync {
    fn setup(&self, cwd: &str, repo: &str) -> Result<MergeSetup, String>;
    fn merge(
        &self,
        cwd: &str,
        repo: &str,
        number: i64,
        method: MergeMethod,
        head_sha: &str,
    ) -> Result<(), String>;
}

struct Gh;
impl MergeHost for Gh {
    fn setup(&self, cwd: &str, repo: &str) -> Result<MergeSetup, String> {
        unless_testing(|| scm::merge_setup(cwd, repo))
    }
    fn merge(
        &self,
        cwd: &str,
        repo: &str,
        number: i64,
        method: MergeMethod,
        head_sha: &str,
    ) -> Result<(), String> {
        unless_testing(|| scm::merge_pull(cwd, repo, number, method, head_sha))
    }
}

pub(super) fn default_host() -> Arc<dyn MergeHost> {
    #[cfg(feature = "selftest")]
    if super::session_changes_fixture::on() {
        return Arc::new(super::session_changes_fixture::Sample);
    }
    Arc::new(Gh)
}

// ---- Create PR ----

impl Shell {
    /// A checkout that just got a pull request no longer offers one, and its
    /// list is read again.
    pub(super) fn observe_created_pulls(&mut self, cx: &mut Context<Self>) {
        let observer = cx.observe_global::<PullCreated>(|this, cx| {
            let checkout = path_key(&cx.global::<PullCreated>().0);
            for changes in this.session_changes.values_mut() {
                if path_key(&changes.shown.folder) == checkout {
                    changes.shown.branch_open = true;
                    changes.stale = true;
                }
            }
            cx.notify();
        });
        self.observations.push(observer);
    }

    /// Offered for a branch with something to propose and no open pull
    /// request, once the host has answered.
    pub(super) fn create_pr_button(
        &self,
        host: i64,
        changes: &Reading,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let totals = changes.totals.as_ref()?;
        if changes.pulls.is_none()
            || changes.branch_open
            || totals.base.is_none()
            || totals.files == 0
        {
            return None;
        }
        let target = MenuTarget::SessionCreatePr(host);
        let open = self.menu_open(&target);
        let anchor = AnchorSlot::default();
        let (create, options) = split_button(
            "session-menu-create-pr",
            "session-menu-create-pr-options",
            22.,
            content(1.),
            open,
        );
        let split = div()
            .relative()
            .flex()
            .flex_shrink_0()
            .child(anchor.probe())
            // A press here is not one of the row around it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                create
                    .debug_selector(move || format!("session-menu-create-pr-{host}"))
                    .aria_label("Create PR")
                    .px(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.8)))
                    .child("Create PR")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_session_create_pr_menu(host, "new", window, cx)
                    })),
            )
            .child(
                options
                    .debug_selector(move || format!("session-menu-create-pr-options-{host}"))
                    .aria_label("More Git actions")
                    .when(!open, |d| d.tooltip(tip("More Git actions")))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.8)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_menu_under(&target, &anchor, window, cx)
                    })),
            );
        Some(split.into_any_element())
    }

    pub(super) fn session_create_pr_menu(
        &self,
        _host: i64,
        _cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let items: Vec<MenuItem> = vec![
            MenuAction::new("new", "New Pull Request…")
                .icon("git-pull-request")
                .into(),
            MenuItem::Separator,
            MenuAction::new("commit", "Commit…").into(),
            MenuAction::new("push", "Push").into(),
        ];
        ("Git actions".into(), items, 214., MenuStyle::Git)
    }

    pub(super) fn run_session_create_pr_menu(
        &mut self,
        host: i64,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run: fn(&mut Changes, &mut Window, &mut Context<Changes>) = match action {
            "new" => Changes::new_pull_request,
            "commit" => Changes::open_commit_dialog,
            "push" => Changes::push,
            _ => return,
        };
        let folder = self.session_working_copy(host, cx).to_owned();
        self.menu_chose(host, cx);
        self.focus_pane(host, window, cx);
        self.sync_git(cx);
        // The Changes view hears of the chat's checkout after this update. If
        // it still acts on another one then, nothing is done.
        cx.defer_in(window, move |this, window, cx| {
            this.git_tool(window, cx, |changes, window, cx| {
                if path_key(changes.cwd()) == path_key(&folder) {
                    run(changes, window, cx);
                }
            });
        });
    }
}

// ---- Merge ----

/// What to confirm before merging the pull request the user saw as `seen`,
/// or why it cannot be merged as it is `now`.
fn merge_question(
    seen: &PullOverview,
    now: &PullOverview,
    setup: &MergeSetup,
) -> Result<String, String> {
    let number = seen.number;
    if now.head_sha != seen.head_sha {
        return Err(format!(
            "Pull request #{number} was not merged: it has new commits. Review them, then merge it again."
        ));
    }
    if now.mergeable != Mergeable::Yes {
        return Err(format!(
            "Pull request #{number} was not merged: it can no longer be merged as it is."
        ));
    }
    if setup.methods.is_empty() {
        return Err(format!(
            "Pull request #{number} was not merged: {} allows no way to merge it.",
            seen.repo
        ));
    }
    let Some(account) = &setup.account else {
        return Err(format!(
            "Pull request #{number} was not merged: the GitHub account it would be merged with is unknown."
        ));
    };
    let head: String = now.head_sha.chars().take(7).collect();
    Ok(format!(
        "{}\nRepository: {}\nBase branch: {}\nAccount: @{account}\nHead commit: {head}\nThe branch is not deleted.",
        now.title, now.repo, now.base
    ))
}

/// A button for each allowed method, in the order of `setup`, then Cancel.
fn merge_answers(setup: &MergeSetup) -> Vec<&'static str> {
    (setup.methods.iter().map(|method| method.label()))
        .chain(["Cancel"])
        .collect()
}

/// Merges `pull` only once the user picks one of the methods its repository
/// allows, and only at the commit they saw.
async fn ask_and_merge(
    shell: &WeakEntity<Shell>,
    folder: String,
    pull: PullOverview,
    changes: Arc<dyn ChangesHost>,
    merges: Arc<dyn MergeHost>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let (cwd, repo, number) = (folder.clone(), pull.repo.clone(), pull.number);
    let host = merges.clone();
    let asked = cx.background_executor().spawn(async move {
        let setup = host.setup(&cwd, &repo)?;
        let now = changes.pull(&cwd, Some(&repo), number)?;
        Ok::<_, String>((setup, now))
    });
    let (setup, now) = asked.await?;
    let detail = merge_question(&pull, &now, &setup)?;
    let answers = merge_answers(&setup);
    let prompt = shell.update_in(cx, |_, window, cx| {
        crate::modal::without_default(|| {
            window.prompt(
                gpui::PromptLevel::Warning,
                &format!("Merge pull request #{number}?"),
                Some(&detail),
                &answers,
                cx,
            )
        })
    });
    let Ok(prompt) = prompt else {
        return Ok(());
    };
    let Some(method) = (prompt.await.ok()).and_then(|at| setup.methods.get(at).copied()) else {
        return Ok(());
    };
    let merge = cx.background_executor().spawn(async move {
        merges.merge(&folder, &pull.repo, pull.number, method, &pull.head_sha)
    });
    merge.await
}

impl Shell {
    pub(super) fn merge_button(
        &self,
        host: i64,
        at: usize,
        pull: &PullOverview,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if pull.mergeable != Mergeable::Yes {
            return None;
        }
        let merging = self.session_changes.get(&host)?.merging;
        let button = small_button("session-menu-merge", "Merge")
            .debug_selector(move || format!("session-menu-merge-{host}-{at}"))
            .gap_1()
            .when(merging.is_some(), |d| d.opacity(0.4))
            .when(merging == Some(pull.number), |d| {
                d.child(spinner("session-menu-merge-spin", "loader", 12.))
            });
        let pull = pull.clone();
        let button = button
            .on_click(cx.listener(move |this, _, _, cx| this.start_merge(host, pull.clone(), cx)));
        Some(button.into_any_element())
    }

    /// One at a time for a chat.
    fn start_merge(&mut self, host: i64, pull: PullOverview, cx: &mut Context<Self>) {
        let Some(changes) = self.session_changes.get_mut(&host) else {
            return;
        };
        if changes.merging.is_some() {
            return;
        }
        changes.merging = Some(pull.number);
        let folder = changes.shown.folder.clone();
        let (source, merges) = (self.changes_host.clone(), self.merge_host.clone());
        cx.spawn(async move |this, cx| {
            let ended = ask_and_merge(&this, folder, pull, source, merges, cx).await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = ended {
                    this.error = Some(error);
                }
                if let Some(changes) = this.session_changes.get_mut(&host) {
                    changes.merging = None;
                    // The list shows what the host says now, not what was asked.
                    changes.stale = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
#[path = "session_pulls_tests.rs"]
mod tests;
