//! Nothing is pushed, created or merged that the user did not confirm.
use super::super::session_changes::tests::{Fake, bounds, click, offered, pull, shown, totals};
use super::*;
use crate::pr_dialog::tests::Fake as PrFake;
use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use socode_core::scm::BranchTotals;

/// Lets a merge through only when `allowed`, and records it.
struct Merges {
    setup: MergeSetup,
    setups: Mutex<usize>,
    allowed: Option<Result<(), String>>,
    merged: Mutex<Vec<(String, i64, MergeMethod, String)>>,
}

impl Merges {
    fn new(allowed: Option<Result<(), String>>) -> Arc<Self> {
        Arc::new(Self {
            setup: MergeSetup {
                methods: vec![MergeMethod::Squash, MergeMethod::Rebase],
                account: Some("octo-dev".into()),
            },
            setups: Mutex::new(0),
            allowed,
            merged: Mutex::new(Vec::new()),
        })
    }
}

impl MergeHost for Merges {
    fn setup(&self, _: &str, _: &str) -> Result<MergeSetup, String> {
        *self.setups.lock().unwrap() += 1;
        Ok(self.setup.clone())
    }
    fn merge(
        &self,
        _: &str,
        repo: &str,
        number: i64,
        method: MergeMethod,
        head_sha: &str,
    ) -> Result<(), String> {
        let result = self.allowed.clone().expect("merged without being asked");
        let merge = (repo.to_owned(), number, method, head_sha.to_owned());
        self.merged.lock().unwrap().push(merge);
        result
    }
}

fn mergeable(number: i64) -> PullOverview {
    PullOverview {
        mergeable: Mergeable::Yes,
        ..pull(number)
    }
}

/// The menu open with one mergeable pull request, merging through `merges`.
fn with_pull(
    cx: &mut TestAppContext,
    merges: &Arc<Merges>,
) -> (WindowHandle<Shell>, i64, Arc<Fake>) {
    let fake = Fake::new(None, Some(vec![mergeable(7)]));
    let (window, chat) = shown(cx, &fake);
    window
        .update(cx, |shell, _, _| shell.merge_host = merges.clone())
        .unwrap();
    (window, chat, fake)
}

fn listed(window: WindowHandle<Shell>, chat: i64, cx: &mut TestAppContext) -> PullOverview {
    window
        .update(cx, |shell, _, _| {
            shell.session_changes[&chat].shown.pulls.as_ref().unwrap()[0].clone()
        })
        .unwrap()
}

fn error(window: WindowHandle<Shell>, cx: &mut TestAppContext) -> Option<String> {
    window
        .update(cx, |shell, _, _| shell.error.clone())
        .unwrap()
}

#[gpui::test]
fn create_pr_is_offered_for_a_branch_with_something_to_propose(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    window
        .update(cx, |shell, _, cx| {
            let mut offers = |totals: BranchTotals, asked: bool, open: bool| {
                let mut reading = Reading::default();
                reading.totals = Some(totals);
                reading.pulls = asked.then(Vec::new);
                reading.branch_open = open;
                shell.create_pr_button(chat, &reading, cx).is_some()
            };
            assert!(offers(totals(Some("main")), true, false));
            assert!(!offers(totals(Some("main")), true, true), "has one");
            assert!(!offers(totals(Some("main")), false, false), "not asked");
            assert!(!offers(totals(None), true, false), "default branch");
            let same = BranchTotals {
                files: 0,
                ..totals(Some("main"))
            };
            assert!(!offers(same, true, false), "nothing differs");
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    // Under the row, whose name has the room.
    let row = bounds(visual, format!("session-menu-totals-{chat}")).unwrap();
    let create = bounds(visual, format!("session-menu-create-pr-{chat}")).unwrap();
    assert!(create.top() >= row.bottom());

    // The chevron's menu, without opening the changes.
    click(visual, format!("session-menu-create-pr-options-{chat}"));
    window
        .update(visual, |shell, _, cx| {
            assert!(shell.menu_open(&MenuTarget::SessionCreatePr(chat)));
            assert!(!shell.workspace.right_panel_open);
            let labels: Vec<String> = (offered(shell.session_create_pr_menu(chat, cx).1))
                .into_iter()
                .map(|(_, label)| label)
                .collect();
            assert_eq!(labels, ["New Pull Request…", "Commit…", "Push"]);
        })
        .unwrap();
}

#[gpui::test]
fn an_open_pull_request_of_the_branch_hides_create_pr(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), Some(vec![pull(7)]));
    let (window, chat) = shown(cx, &fake);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-totals-{chat}")).is_some());
    assert!(bounds(cx, format!("session-menu-create-pr-{chat}")).is_none());
}

#[gpui::test]
fn create_pr_opens_the_apps_dialog_for_the_chats_worktree(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    let backend = Arc::new(PrFake::new());
    let worktree = "/work/acme-worktrees/sample".to_owned();
    window
        .update(cx, |shell, w, cx| {
            shell.sessions[&chat].update(cx, |session, _| {
                session.settings.worktree_cwd = Some(worktree.clone());
            });
            shell.session_worktrees.insert(chat, Some(worktree.clone()));
            shell.ensure_right_panel(w, cx);
            let changes = shell.right_panel.as_ref().unwrap().read(cx).changes.clone();
            changes.update(cx, |changes, _| changes.pr_backend = backend.clone());
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(visual, "pr-create".into()).is_none());
    click(visual, format!("session-menu-create-pr-{chat}"));
    assert!(bounds(visual, "pr-create".into()).is_some());
    window
        .update(visual, |shell, _, cx| {
            let changes = shell.right_panel.as_ref().unwrap().read(cx).changes.clone();
            assert_eq!(changes.read(cx).cwd(), worktree);
        })
        .unwrap();
    assert_eq!(backend.pushes.load(Ordering::SeqCst), 0);
    assert_eq!(backend.opens.load(Ordering::SeqCst), 0);
}

#[gpui::test]
fn a_pull_request_made_in_the_dialog_takes_create_pr_away(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    let mut backend = PrFake::new();
    // Nothing for the Inbox or a browser to open.
    backend.url = "";
    let backend = Arc::new(backend);
    window
        .update(cx, |shell, w, cx| {
            shell.ensure_right_panel(w, cx);
            let changes = shell.right_panel.as_ref().unwrap().read(cx).changes.clone();
            changes.update(cx, |changes, _| changes.pr_backend = backend.clone());
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let button = || format!("session-menu-create-pr-{chat}");
    click(visual, button());
    let reads = fake.reads.lock().unwrap().len();
    *fake.pulls.lock().unwrap() = Some(vec![pull(7)]);
    click(visual, "pr-create".into());
    assert_eq!(backend.opens.load(Ordering::SeqCst), 1);
    assert!(bounds(visual, "pr-create".into()).is_none());
    assert!(bounds(visual, button()).is_none());
    assert_eq!(fake.reads.lock().unwrap().len(), reads + 1);
    assert_eq!(listed(window, chat, visual).number, 7);
}

#[gpui::test]
fn only_the_checkout_that_got_a_pull_request_is_read_again(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    let folder = window
        .update(cx, |shell, _, _| {
            shell.session_changes[&chat].shown.folder.clone()
        })
        .unwrap();
    *fake.pulls.lock().unwrap() = Some(vec![pull(7)]);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    for (checkout, left) in [("/work/elsewhere".to_owned(), true), (folder, false)] {
        visual.update(|_, cx| cx.set_global(PullCreated(checkout)));
        visual.run_until_parked();
        let button = bounds(visual, format!("session-menu-create-pr-{chat}"));
        assert_eq!(button.is_some(), left);
        let reads = fake.reads.lock().unwrap().len();
        assert_eq!(reads, if left { 1 } else { 2 });
    }
}

#[gpui::test]
fn merge_is_offered_only_when_the_host_would_merge(cx: &mut TestAppContext) {
    let with = |number, state: &str, draft, mergeable| PullOverview {
        state: state.into(),
        draft,
        mergeable,
        ..pull(number)
    };
    let fake = Fake::new(
        None,
        Some(vec![
            mergeable(9),
            with(8, "open", false, Mergeable::Unknown),
            with(7, "open", false, Mergeable::No),
            with(6, "open", true, Mergeable::No),
            with(5, "merged", false, Mergeable::No),
        ]),
    );
    let (window, chat) = shown(cx, &fake);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for at in 0..5 {
        assert!(bounds(cx, format!("session-menu-pull-{chat}-{at}")).is_some());
        let button = bounds(cx, format!("session-menu-merge-{chat}-{at}"));
        assert_eq!(button.is_some(), at == 0, "{at}");
    }
}

#[gpui::test]
fn a_merge_is_confirmed_first_and_cancel_merges_nothing(cx: &mut TestAppContext) {
    let merges = Merges::new(None);
    let (window, chat, fake) = with_pull(cx, &merges);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let button = || format!("session-menu-merge-{chat}-0");
    click(visual, button());
    assert_eq!(*fake.asked.lock().unwrap(), [7]);
    let (message, detail) = visual.pending_prompt().unwrap();
    assert_eq!(message, "Merge pull request #7?");
    assert_eq!(
        detail,
        "Add a sample\nRepository: acme/widgets\nBase branch: main\nAccount: @octo-dev\n\
         Head commit: 0123abc\nThe branch is not deleted."
    );
    assert_eq!(
        merge_answers(&merges.setup),
        ["Squash and merge", "Rebase and merge", "Cancel"]
    );

    // A second click while the first waits for its answer is ignored.
    click(visual, button());
    assert_eq!(*merges.setups.lock().unwrap(), 1);
    visual.simulate_prompt_answer("Cancel");
    visual.run_until_parked();
    assert!(!visual.has_pending_prompt());
    assert!(merges.merged.lock().unwrap().is_empty());
    assert_eq!(error(window, visual), None);

    // It can be asked again.
    click(visual, button());
    assert!(visual.has_pending_prompt());
}

#[gpui::test]
fn return_does_not_merge_and_escape_cancels(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_prompt_builder(crate::modal::prompt_builder));
    let merges = Merges::new(None);
    let (window, chat, _) = with_pull(cx, &merges);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, format!("session-menu-merge-{chat}-0"));
    assert!(visual.update(|window, _| window.has_active_prompt()));
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(visual.update(|window, _| window.has_active_prompt()));
    assert!(merges.merged.lock().unwrap().is_empty());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!visual.update(|window, _| window.has_active_prompt()));
    assert!(merges.merged.lock().unwrap().is_empty());
    assert_eq!(error(window, visual), None);
}

#[gpui::test]
fn the_picked_method_merges_once_at_the_commit_that_was_shown(cx: &mut TestAppContext) {
    let merges = Merges::new(Some(Ok(())));
    let (window, chat, fake) = with_pull(cx, &merges);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, format!("session-menu-merge-{chat}-0"));
    fake.pulls.lock().unwrap().as_mut().unwrap()[0] = PullOverview {
        state: "merged".into(),
        ..pull(7)
    };
    visual.simulate_prompt_answer("Rebase and merge");
    visual.run_until_parked();
    assert_eq!(
        *merges.merged.lock().unwrap(),
        [(
            "acme/widgets".to_owned(),
            7,
            MergeMethod::Rebase,
            "0123abcd4567".to_owned()
        )]
    );
    // The list was read again.
    assert_eq!(listed(window, chat, visual).state, "merged");
    assert!(bounds(visual, format!("session-menu-merge-{chat}-0")).is_none());
    assert_eq!(error(window, visual), None);
}

#[gpui::test]
fn a_pull_request_that_changed_meanwhile_is_not_asked_about(cx: &mut TestAppContext) {
    for changed in [
        PullOverview {
            head_sha: "fedcba987654".into(),
            ..mergeable(7)
        },
        PullOverview {
            mergeable: Mergeable::No,
            ..pull(7)
        },
    ] {
        let merges = Merges::new(None);
        let (window, chat, fake) = with_pull(cx, &merges);
        fake.pulls.lock().unwrap().as_mut().unwrap()[0] = changed.clone();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        click(visual, format!("session-menu-merge-{chat}-0"));
        assert!(!visual.has_pending_prompt());
        assert!(merges.merged.lock().unwrap().is_empty());
        assert_eq!(listed(window, chat, visual), changed);
        assert!(error(window, visual).unwrap().contains("was not merged"));
    }
}

#[test]
fn a_merge_needs_an_allowed_method_and_a_known_account() {
    let (seen, mut setup) = (mergeable(7), Merges::new(None).setup.clone());
    assert!(merge_question(&seen, &seen, &setup).is_ok());
    setup.account = None;
    assert!(merge_question(&seen, &seen, &setup).is_err());
    setup.account = Some("octo-dev".into());
    setup.methods.clear();
    assert!(merge_question(&seen, &seen, &setup).is_err());
}

#[gpui::test]
fn a_refused_merge_is_reported_in_full_and_not_retried(cx: &mut TestAppContext) {
    let refusal = "GraphQL: Head branch was modified.\nReview and try the merge again.";
    let merges = Merges::new(Some(Err(refusal.into())));
    let (window, chat, _) = with_pull(cx, &merges);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, format!("session-menu-merge-{chat}-0"));
    visual.simulate_prompt_answer("Squash and merge");
    visual.run_until_parked();
    assert_eq!(error(window, visual).as_deref(), Some(refusal));
    assert_eq!(merges.merged.lock().unwrap().len(), 1);
    assert!(!visual.has_pending_prompt());
}
