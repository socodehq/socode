//! The Changes section reads the chat's own checkout, only while it shows.
use super::*;
use crate::right_panel::RightTab;
use crate::shell::tests::window;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, size};
use socode_core::{contributions::Contribution, scm::Mergeable, session_groups::WorkItem};

const REPO: &str = "acme/widgets";

/// An open pull request that could be merged, with no checks.
pub(crate) fn pull(number: i64) -> PullOverview {
    PullOverview {
        repo: REPO.into(),
        host: "github.com".into(),
        number,
        title: "Add a sample".into(),
        url: format!("https://github.com/{REPO}/pull/{number}"),
        state: "open".into(),
        draft: false,
        additions: 12,
        deletions: 3,
        base: "main".into(),
        head: "feature/sample".into(),
        head_sha: "0123abcd4567".into(),
        checks: Checks::default(),
        mergeable: Mergeable::Unknown,
    }
}

pub(crate) fn totals(base: Option<&str>) -> BranchTotals {
    BranchTotals {
        base: base.map(str::to_owned),
        files: 2,
        additions: 12,
        deletions: 3,
    }
}

/// Answers with what it holds; `None` cannot be asked.
#[derive(Default)]
pub(crate) struct Fake {
    pub(crate) totals: Mutex<Option<BranchTotals>>,
    pub(crate) pulls: Mutex<Option<Vec<PullOverview>>>,
    /// Pull requests that are not the branch's.
    pub(crate) others: Vec<PullOverview>,
    /// The folder of each read.
    pub(crate) reads: Mutex<Vec<String>>,
    /// The numbers asked for one by one.
    pub(crate) asked: Mutex<Vec<i64>>,
}

impl Fake {
    pub(crate) fn new(totals: Option<BranchTotals>, pulls: Option<Vec<PullOverview>>) -> Arc<Self> {
        Arc::new(Self {
            totals: Mutex::new(totals),
            pulls: Mutex::new(pulls),
            ..Default::default()
        })
    }
    fn reads(&self) -> usize {
        self.reads.lock().unwrap().len()
    }
}

impl ChangesHost for Fake {
    fn totals(&self, cwd: &str) -> Result<BranchTotals, String> {
        self.reads.lock().unwrap().push(cwd.to_owned());
        (self.totals.lock().unwrap().clone()).ok_or_else(|| "no checkout".into())
    }
    fn branch_pulls(&self, _: &str) -> Result<Vec<PullOverview>, String> {
        (self.pulls.lock().unwrap().clone()).ok_or_else(|| "signed out".into())
    }
    fn pull(&self, _: &str, repo: Option<&str>, number: i64) -> Result<PullOverview, String> {
        self.asked.lock().unwrap().push(number);
        let pulls = self.pulls.lock().unwrap().clone().unwrap_or_default();
        (pulls.iter().chain(&self.others))
            .find(|pull| pull.number == number && Some(pull.repo.as_str()) == repo)
            .cloned()
            .ok_or_else(|| "not found".into())
    }
}

/// A wide window with the setting on, reading from `fake`: the window and
/// the chat in front, its menu shut.
fn on(cx: &mut TestAppContext, fake: &Arc<Fake>) -> (WindowHandle<Shell>, i64) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (window, _, chat) = window(cx);
    cx.simulate_window_resize(window.into(), size(px(1800.), px(900.)));
    window
        .update(cx, |shell, w, cx| {
            shell.changes_host = fake.clone();
            shell.workspace.preferences.session_side_panel = true;
            shell.workspace.preferences.close_session_tab = "keep".into();
            shell.apply_preferences(cx);
            shell.open(chat, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    (window, chat)
}

pub(crate) fn toggle_menu(cx: &mut TestAppContext, window: WindowHandle<Shell>, chat: i64) {
    window
        .update(cx, |shell, w, cx| shell.toggle_session_menu(chat, w, cx))
        .unwrap();
    cx.run_until_parked();
}

/// [`on`] with the menu open.
pub(crate) fn shown(cx: &mut TestAppContext, fake: &Arc<Fake>) -> (WindowHandle<Shell>, i64) {
    let (window, chat) = on(cx, fake);
    toggle_menu(cx, window, chat);
    (window, chat)
}

pub(crate) fn bounds(cx: &mut VisualTestContext, name: String) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(Box::leak(name.into_boxed_str()))
}

pub(crate) fn click(cx: &mut VisualTestContext, name: String) {
    let at = bounds(cx, name.clone()).unwrap_or_else(|| panic!("{name} is drawn"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

/// Rests the pointer on `name`: whether a tooltip is up then.
pub(crate) fn tipped(cx: &mut VisualTestContext, name: String) -> bool {
    let at = bounds(cx, name.clone()).unwrap_or_else(|| panic!("{name} is drawn"));
    cx.simulate_mouse_move(at.center(), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.debug_bounds("theme-tip").is_some()
}

/// The ids and labels of a menu's actions.
pub(crate) fn offered(items: Vec<MenuItem>) -> Vec<(String, String)> {
    (items.into_iter())
        .filter_map(|item| match item {
            MenuItem::Action(action) => Some((action.id.to_string(), action.label.to_string())),
            _ => None,
        })
        .collect()
}

fn changes_shown(shell: &Shell, cx: &App) -> bool {
    shell.workspace.right_panel_open
        && (shell.right_panel.as_ref())
            .is_some_and(|panel| panel.read(cx).tab() == RightTab::Changes)
}

#[test]
fn the_tooltip_says_what_the_totals_are_compared_with() {
    assert_eq!(
        totals_tip(Some("main")),
        "Compared with main: this branch's commits and uncommitted changes"
    );
    assert_eq!(
        totals_tip(None),
        "Uncommitted changes, compared with the last commit"
    );
}

#[test]
fn the_tooltips_name_the_totals_and_a_pull_requests_state() {
    let mut totals = BranchTotals {
        base: None,
        files: 7,
        additions: 1412,
        deletions: 96,
    };
    assert_eq!(totals_text(&totals), "7 files changed, +1,412 -96");
    totals.files = 1;
    assert_eq!(totals_text(&totals), "1 file changed, +1,412 -96");

    let checks = Checks {
        failed: 1,
        ..Default::default()
    };
    assert_eq!(pull_text("Open", &checks), "Open \u{b7} 1 failing");
    assert_eq!(pull_text("Merged", &Checks::default()), "Merged");
}

#[test]
fn the_light_themes_colors_can_be_read() {
    let light = crate::settings::Preferences {
        theme: "light".into(),
        ..Default::default()
    };
    crate::theme::configure(&light, false);
    let on_white = |color: gpui::Hsla| {
        let color = gpui::white().blend(color).to_rgb();
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let luminance =
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
        1.05 / (luminance + 0.05)
    };
    for add in [true, false] {
        assert!(on_white(diff_foreground(add)) >= 4.5, "{add}");
    }
    for state in ["Open", "Draft", "Merged", "Closed"] {
        assert!(on_white(state_ink(state)) >= 3., "{state}");
    }
    crate::theme::configure(&Default::default(), false);
    assert_eq!(state_ink("Open"), state_color("Open"));
}

#[test]
fn failing_checks_are_named_before_pending_and_passed_ones() {
    let text = |passed, failed, pending| {
        checks_text(&Checks {
            passed,
            failed,
            pending,
            url: None,
        })
    };
    assert_eq!(text(4, 1, 2).as_deref(), Some("1 failing"));
    assert_eq!(text(4, 0, 2).as_deref(), Some("2 pending"));
    assert_eq!(text(4, 0, 0).as_deref(), Some("All checks passed"));
    assert_eq!(text(0, 0, 0), None);
}

#[gpui::test]
fn the_totals_are_of_the_chats_worktree(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), None);
    let (window, chat) = on(cx, &fake);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let git = folder.path().join(".git");
    std::fs::create_dir(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/feature/sample\n").unwrap();
    let config = format!("[remote \"origin\"]\n\turl = git@github.com:{REPO}.git\n");
    std::fs::write(git.join("config"), config).unwrap();
    window
        .update(cx, |shell, _, _| {
            shell.session_worktrees.insert(chat, Some(path.clone()));
        })
        .unwrap();
    toggle_menu(cx, window, chat);
    assert_eq!(*fake.reads.lock().unwrap(), [path]);
    window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.session_changes[&chat].shown.name, "widgets")
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-totals-{chat}")).is_some());
}

#[gpui::test]
fn the_totals_row_opens_the_apps_changes(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(None)), None);
    let (window, chat) = shown(cx, &fake);
    window
        .update(cx, |shell, _, cx| {
            assert!(!changes_shown(shell, cx));
            // A folder without a remote goes by its own name.
            assert_eq!(shell.session_changes[&chat].shown.name, "monocode");
        })
        .unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-totals-{chat}"));
    window
        .update(cx, |shell, _, cx| {
            assert!(changes_shown(shell, cx));
            assert!(!shell.session_menu_open(chat, cx));
        })
        .unwrap();
    assert!(bounds(cx, "right-panel".into()).is_some());
    assert!(bounds(cx, format!("session-menu-{chat}")).is_none());
    window
        .update(cx, |shell, w, cx| shell.set_right_panel_open(false, w, cx))
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-menu-{chat}")).is_some());
}

#[gpui::test]
fn an_overlaid_menu_also_comes_back_from_the_changes(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(None)), None);
    let (window, chat) = on(cx, &fake);
    window
        .update(cx, |shell, w, cx| {
            shell.new_browser_pane(Some("about:blank".into()), w, cx)
        })
        .unwrap();
    toggle_menu(cx, window, chat);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(px(900.), px(700.)));
    cx.run_until_parked();
    cx.refresh().unwrap();
    click(cx, format!("session-menu-totals-{chat}"));
    window
        .update(cx, |shell, w, cx| {
            assert!(!shell.session_menu_open(chat, cx));
            assert!(changes_shown(shell, cx));
            shell.set_right_panel_open(false, w, cx);
            assert!(shell.session_menu_open(chat, cx));
            assert!(!shell.menu_docked(chat, cx));
        })
        .unwrap();
    cx.run_until_parked();
    assert!(bounds(cx, format!("session-menu-card-{chat}")).is_some());
}

#[gpui::test]
fn each_pull_request_shows_how_its_checks_ended(cx: &mut TestAppContext) {
    let with = |number, passed, failed, pending| {
        let mut pull = pull(number);
        pull.checks = Checks {
            passed,
            failed,
            pending,
            url: Some(format!("{}/checks", pull.url)),
        };
        pull
    };
    let fake = Fake::new(
        None,
        Some(vec![
            with(9, 2, 1, 0),
            with(8, 3, 0, 0),
            with(7, 0, 0, 1),
            with(6, 0, 0, 0),
        ]),
    );
    let (window, chat) = shown(cx, &fake);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for (at, checks) in [(0, true), (1, true), (2, true), (3, false)] {
        assert!(bounds(cx, format!("session-menu-pull-{chat}-{at}")).is_some());
        let mark = bounds(cx, format!("session-menu-pull-checks-{chat}-{at}"));
        assert_eq!(mark.is_some(), checks, "{at}");
    }
    // The failing one's mark is a button for its checks page.
    click(cx, format!("session-menu-pull-checks-{chat}-0"));
    window
        .update(cx, |shell, _, _| {
            let pages: Vec<_> = shell.workspace.browser_panes.iter().collect();
            assert_eq!(pages.len(), 1);
            let (pane, page) = pages[0];
            assert_eq!(page.url, "https://github.com/acme/widgets/pull/9/checks");
            assert_eq!(shell.workspace.panel_of(*pane), Some(chat));
        })
        .unwrap();
}

#[gpui::test]
fn a_pull_request_opens_beside_the_chat(cx: &mut TestAppContext) {
    let fake = Fake::new(None, Some(vec![pull(7)]));
    let (window, chat) = shown(cx, &fake);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click(cx, format!("session-menu-pull-title-{chat}-0"));
    window
        .update(cx, |shell, _, _| {
            let mut pages = shell.workspace.browser_panes.iter();
            let (pane, page) = pages.next().unwrap();
            assert_eq!(page.url, pull(7).url);
            assert_eq!(shell.workspace.panel_of(*pane), Some(chat));
        })
        .unwrap();
}

#[gpui::test]
fn linked_and_opened_pull_requests_are_listed_once(cx: &mut TestAppContext) {
    let linked = PullOverview {
        repo: "acme/gadgets".into(),
        ..pull(22)
    };
    let landed = PullOverview {
        state: "merged".into(),
        ..pull(31)
    };
    let fake = Arc::new(Fake {
        pulls: Mutex::new(Some(vec![pull(7)])),
        others: vec![linked, landed],
        ..Default::default()
    });
    let (window, chat) = on(cx, &fake);
    window
        .update(cx, |shell, _, cx| {
            shell.sessions[&chat].update(cx, |session, _| {
                session.summary.work_item = Some(WorkItem {
                    kind: "pr".into(),
                    repo: "acme/gadgets".into(),
                    number: 22,
                    url: "https://github.com/acme/gadgets/pull/22".into(),
                });
            });
            let store = locked(&shell.store).unwrap();
            for (at, reference) in [(1, "acme/widgets#31"), (2, "Acme/widgets#7")] {
                let opened = Contribution {
                    session: chat,
                    kind: Kind::Opened,
                    reference: reference.into(),
                    at,
                    additions: 0,
                    deletions: 0,
                };
                store.record_contribution(&opened, false).unwrap();
            }
        })
        .unwrap();
    toggle_menu(cx, window, chat);
    window
        .update(cx, |shell, _, _| {
            let listed = shell.session_changes[&chat].shown.pulls.as_ref().unwrap();
            let numbers: Vec<i64> = listed.iter().map(|pull| pull.number).collect();
            assert_eq!(numbers, [7, 22, 31]);
        })
        .unwrap();
    assert_eq!(*fake.asked.lock().unwrap(), [22, 31]);
}

#[gpui::test]
fn the_more_menu_copies_the_link_and_the_number(cx: &mut TestAppContext) {
    let fake = Fake::new(None, Some(vec![pull(9), pull(7)]));
    let (window, chat) = shown(cx, &fake);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    click(visual, format!("session-menu-pull-more-{chat}-1"));
    window
        .update(visual, |shell, w, cx| {
            let target = MenuTarget::SessionPull(chat, 1);
            assert!(shell.menu_open(&target));
            // The row under the button was not pressed.
            assert!(shell.workspace.browser_panes.is_empty());
            let labels: Vec<String> = (offered(shell.session_pull_menu(chat, 1).1).into_iter())
                .map(|(_, label)| label)
                .collect();
            assert_eq!(labels, ["Open in Browser", "Copy Link", "Copy Number"]);
            for (action, text) in [
                ("copy-link", "https://github.com/acme/widgets/pull/7"),
                ("copy-number", "#7"),
            ] {
                shell.run_menu(target.clone(), action, None, w, cx);
                let copied = cx.read_from_clipboard().and_then(|item| item.text());
                assert_eq!(copied.as_deref(), Some(text));
            }
        })
        .unwrap();
}

#[gpui::test]
fn an_open_menu_hides_the_tooltips_of_its_button_and_row(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let options = || format!("session-menu-create-pr-options-{chat}");
    assert!(tipped(visual, options()));
    click(visual, options());
    assert!(!tipped(visual, options()));

    let fake = Fake::new(None, Some(vec![pull(7)]));
    let (window, chat) = shown(cx, &fake);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let more = || format!("session-menu-pull-more-{chat}-0");
    assert!(tipped(visual, more()));
    click(visual, more());
    assert!(!tipped(visual, more()));
}

#[gpui::test]
fn a_host_that_cannot_be_asked_leaves_the_totals(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(Some("main"))), None);
    let (window, chat) = shown(cx, &fake);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(visual, format!("session-menu-totals-{chat}")).is_some());
    for name in ["session-menu-pull", "session-menu-create-pr"] {
        assert!(bounds(visual, format!("{name}-{chat}")).is_none());
        assert!(bounds(visual, format!("{name}-{chat}-0")).is_none());
    }
    // Nor the totals: no section, and nothing to complain about.
    *fake.totals.lock().unwrap() = None;
    toggle_menu(visual, window, chat);
    toggle_menu(visual, window, chat);
    assert!(bounds(visual, format!("session-menu-changes-{chat}")).is_none());
    window
        .update(visual, |shell, _, _| assert!(shell.error.is_none()))
        .unwrap();
}

#[gpui::test]
fn without_changes_or_pull_requests_there_is_no_section(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(BranchTotals::default()), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    assert_eq!(fake.reads(), 1);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(bounds(cx, format!("session-menu-changes-{chat}")).is_none());
}

#[gpui::test]
fn only_an_open_menu_reads(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(None)), Some(Vec::new()));
    let (window, chat) = on(cx, &fake);
    let redraw = |cx: &mut TestAppContext| {
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.run_until_parked();
    };
    let wait = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(REFRESH);
        cx.run_until_parked();
    };
    redraw(cx);
    wait(cx);
    assert_eq!(fake.reads(), 0);

    toggle_menu(cx, window, chat);
    assert_eq!(fake.reads(), 1);
    redraw(cx);
    assert_eq!(fake.reads(), 1);
    wait(cx);
    assert_eq!(fake.reads(), 2);

    toggle_menu(cx, window, chat);
    wait(cx);
    redraw(cx);
    assert_eq!(fake.reads(), 2);
    // Opening it reads at once.
    toggle_menu(cx, window, chat);
    assert_eq!(fake.reads(), 3);
}

#[gpui::test]
fn a_finished_turn_reads_again(cx: &mut TestAppContext) {
    let fake = Fake::new(Some(totals(None)), Some(Vec::new()));
    let (window, chat) = shown(cx, &fake);
    let working = |cx: &mut TestAppContext, busy: bool| {
        window
            .update(cx, |shell, _, cx| {
                shell.sessions[&chat].update(cx, |session, _| session.busy = busy);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
    };
    working(cx, true);
    assert_eq!(fake.reads(), 1);
    working(cx, false);
    assert_eq!(fake.reads(), 2);
}
