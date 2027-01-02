//! A card that asks for a star on GitHub, shown when the user's account has
//! not given one. Its button gives the star through the GitHub CLI; without
//! an account there, or when that fails, it opens the repository in the
//! default browser instead.
use super::{surface::toast_frame, tools_notice::action};
use crate::{settings::Preferences, theme::*};
use gpui::{
    Context, EventEmitter, FontWeight, Render, Role, Task, Window, div, prelude::*, px, rgb,
};
use socode_core::github_star::{self, Star};
use std::time::Duration;

/// A closed card comes back after this long.
const LATER_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// The card waits until SOCode has been used for this many sessions.
const MIN_SESSIONS: usize = 3;
/// How long after the launch GitHub is asked.
pub(crate) const LAUNCH_DELAY: Duration = Duration::from_secs(30);
pub(crate) const THANKS: Duration = Duration::from_secs(5);

/// Whether this launch may ask at all.
pub(crate) fn due(prefs: &Preferences, sessions: usize, now: u64) -> bool {
    !prefs.star_answered && sessions >= MIN_SESSIONS && now >= prefs.star_ask_after
}

/// Development builds started with `SOCODE_STAR_PREVIEW` show the card at
/// once, whatever GitHub or the saved answer says. Its button is real.
pub(crate) fn preview() -> bool {
    cfg!(debug_assertions) && std::env::var_os("SOCODE_STAR_PREVIEW").is_some()
}

pub(crate) enum StarNoticeEvent {
    /// Never ask again: starred, sent to GitHub, or refused.
    Answered,
    /// Closed without an answer: ask again from this time on.
    Later(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Hidden,
    /// `account`: the star can be given from here.
    Asking {
        account: bool,
    },
    Giving,
    Thanks,
}

pub(crate) struct StarNotice {
    state: State,
    pub(crate) give: fn() -> Result<(), String>,
    task: Option<Task<()>>,
}
impl EventEmitter<StarNoticeEvent> for StarNotice {}

impl StarNotice {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Hidden,
            give: github_star::give,
            task: None,
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.state != State::Hidden
    }

    /// Asks GitHub about the star and shows the card if it is missing.
    pub(crate) fn check(&mut self, cx: &mut Context<Self>) {
        let star = cx
            .background_executor()
            .spawn(async { github_star::check() });
        self.task = Some(cx.spawn(async move |this, cx| {
            let star = star.await;
            let _ = this.update(cx, |this, cx| this.checked(star, cx));
        }));
    }

    pub(crate) fn checked(&mut self, star: Star, cx: &mut Context<Self>) {
        match star {
            Star::Given => cx.emit(StarNoticeEvent::Answered),
            Star::NotGiven => self.set(State::Asking { account: true }, cx),
            Star::NoAccount => self.set(State::Asking { account: false }, cx),
            // The next launch asks again.
            Star::Unknown => {}
        }
    }

    fn set(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    fn open_page(&mut self, cx: &mut Context<Self>) {
        cx.open_url(github_star::PAGE);
        self.set(State::Hidden, cx);
        cx.emit(StarNoticeEvent::Answered);
    }

    fn star(&mut self, cx: &mut Context<Self>) {
        match self.state {
            State::Asking { account: true } => {}
            State::Asking { account: false } => return self.open_page(cx),
            _ => return,
        }
        self.set(State::Giving, cx);
        let give = self.give;
        let given = cx.background_executor().spawn(async move { give() });
        self.task = Some(cx.spawn(async move |this, cx| {
            let given = given.await.is_ok();
            let _ = this.update(cx, |this, cx| {
                if given {
                    this.set(State::Thanks, cx);
                    cx.emit(StarNoticeEvent::Answered);
                } else {
                    this.open_page(cx);
                }
            });
            if given {
                cx.background_executor().timer(THANKS).await;
                let _ = this.update(cx, |this, cx| this.set(State::Hidden, cx));
            }
        }));
    }

    fn refuse(&mut self, cx: &mut Context<Self>) {
        self.set(State::Hidden, cx);
        cx.emit(StarNoticeEvent::Answered);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let asking = matches!(self.state, State::Asking { .. });
        self.set(State::Hidden, cx);
        if asking {
            let after = socode_core::time::now_ms() + LATER_MS;
            cx.emit(StarNoticeEvent::Later(after));
        }
    }
}

impl Render for StarNotice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, text) = match self.state {
            State::Hidden => return div().into_any_element(),
            State::Thanks => ("Thanks for the star!", "It helps others find SOCode."),
            _ => (
                "Enjoying SOCode?",
                "Give it a star on GitHub. It helps others find it.",
            ),
        };
        let label = match self.state {
            State::Asking { account: true } => Some("Star on GitHub"),
            State::Asking { account: false } => Some("Open GitHub"),
            State::Giving => Some("Starring…"),
            _ => None,
        };
        let asking = matches!(self.state, State::Asking { .. });
        let star = match self.state {
            State::Thanks => "star-filled",
            _ => "star",
        };
        toast_frame()
            .id("star-notice")
            .debug_selector(|| "star-notice".into())
            .role(Role::Status)
            .child(
                div()
                    .px(px(14.))
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(star, 16.).text_color(rgb(0xfbbf24)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            // A star on its way is not called back.
                            .when(self.state != State::Giving, |d| {
                                d.child(
                                    icon_button("star-notice-close", "Dismiss", "close")
                                        .debug_selector(|| "star-notice-close".into())
                                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(content(0.7))
                            .child(text),
                    )
                    .when_some(label, |d, label| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .when(asking, |d| {
                                    d.child(
                                        action("star-notice-refuse", "Don't show again", false)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.refuse(cx)),
                                            ),
                                    )
                                })
                                .child(
                                    action("star-notice-star", label, true)
                                        .on_click(cx.listener(|this, _, _, cx| this.star(cx))),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_someone_who_uses_the_app_and_has_not_answered() {
        let mut prefs = Preferences::default();
        assert!(!due(&prefs, MIN_SESSIONS - 1, 10));
        assert!(due(&prefs, MIN_SESSIONS, 10));
        prefs.star_ask_after = 11;
        assert!(!due(&prefs, MIN_SESSIONS, 10));
        assert!(due(&prefs, MIN_SESSIONS, 11));
        prefs.star_answered = true;
        assert!(!due(&prefs, MIN_SESSIONS, 11));
    }
}
