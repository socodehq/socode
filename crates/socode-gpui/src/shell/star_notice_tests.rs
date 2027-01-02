//! The card that asks for a GitHub star, in the window.
use super::{Shell, tests::window};
use crate::notifications::star_notice::THANKS;
use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use socode_core::github_star::{self, Star};

fn notice(
    star: Star,
    give: fn() -> Result<(), String>,
    cx: &mut TestAppContext,
) -> (WindowHandle<Shell>, VisualTestContext) {
    let (window, _, _) = window(cx);
    window
        .update(cx, |shell, _, cx| {
            shell.notification_state.star.update(cx, |notice, cx| {
                notice.give = give;
                notice.checked(star, cx);
            })
        })
        .unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut visual);
    (window, visual)
}
fn redraw(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.refresh().unwrap();
}
fn click(id: &'static str, visual: &mut VisualTestContext) {
    let bounds = visual.debug_bounds(id).unwrap();
    visual.simulate_click(bounds.center(), Default::default());
    redraw(visual);
}
fn saved(window: &WindowHandle<Shell>, visual: &mut VisualTestContext) -> (bool, u64) {
    window
        .update(visual, |shell, _, _| {
            let prefs = &shell.workspace.preferences;
            (prefs.star_answered, prefs.star_ask_after)
        })
        .unwrap()
}

#[gpui::test]
fn gives_the_star_thanks_and_leaves(cx: &mut TestAppContext) {
    let (window, mut visual) = notice(Star::NotGiven, || Ok(()), cx);
    click("star-notice-star", &mut visual);
    assert_eq!(saved(&window, &mut visual), (true, 0));
    assert_eq!(visual.opened_url(), None);
    assert!(visual.debug_bounds("star-notice").is_some());
    assert!(visual.debug_bounds("star-notice-star").is_none());
    visual.executor().advance_clock(THANKS);
    redraw(&mut visual);
    assert!(visual.debug_bounds("star-notice").is_none());
}

#[gpui::test]
fn opens_the_browser_when_the_star_cannot_be_given(cx: &mut TestAppContext) {
    let (window, mut visual) = notice(Star::NotGiven, || Err("HTTP 403".into()), cx);
    click("star-notice-star", &mut visual);
    assert_eq!(visual.opened_url().as_deref(), Some(github_star::PAGE));
    assert_eq!(saved(&window, &mut visual), (true, 0));
    assert!(visual.debug_bounds("star-notice").is_none());
}

#[gpui::test]
fn opens_the_browser_without_an_account(cx: &mut TestAppContext) {
    let (window, mut visual) = notice(Star::NoAccount, || panic!("no account"), cx);
    click("star-notice-star", &mut visual);
    assert_eq!(visual.opened_url().as_deref(), Some(github_star::PAGE));
    assert_eq!(saved(&window, &mut visual), (true, 0));
}

#[gpui::test]
fn a_closed_card_comes_back_later_and_a_refused_one_never(cx: &mut TestAppContext) {
    let (window, mut visual) = notice(Star::NotGiven, || Ok(()), cx);
    click("star-notice-close", &mut visual);
    let (answered, after) = saved(&window, &mut visual);
    assert!(!answered && after > socode_core::time::now_ms());
    assert!(visual.debug_bounds("star-notice").is_none());

    let (window, mut visual) = notice(Star::NotGiven, || Ok(()), cx);
    click("star-notice-refuse", &mut visual);
    assert!(saved(&window, &mut visual).0);
    assert!(visual.debug_bounds("star-notice").is_none());
}

#[gpui::test]
fn says_nothing_when_starred_or_unknown(cx: &mut TestAppContext) {
    let (window, mut visual) = notice(Star::Given, || Ok(()), cx);
    assert!(visual.debug_bounds("star-notice").is_none());
    assert!(saved(&window, &mut visual).0);
    let (window, mut visual) = notice(Star::Unknown, || Ok(()), cx);
    assert!(visual.debug_bounds("star-notice").is_none());
    assert_eq!(saved(&window, &mut visual), (false, 0));
}
