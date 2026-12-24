//! Ratings on a plugin's page: the average, what people wrote, the user's
//! own rating, and the dialogs to sign in, rate and report (marketplace.md
//! §8, §9.2).

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, Role, SharedString, div, prelude::*, px,
};
use socode_core::plugin_account::{MAX_REVIEW, OwnRating, Review, Reviews, SignIn};
use socode_core::plugins::socode_plugins::catalog::types::Rating;

use super::account::{self, Flow, Turn};
use super::parts::{ago, name_of};
use super::sheet::{Parts, muted};
use super::state::{self, Store, now};
use super::style::{Ink, Look, button, callout, fact, glyph, list, rounded, square};
use super::{PluginsView, Sheet};
use crate::input::Input;

const WORDS: [&str; 5] = ["Bad", "Poor", "Okay", "Good", "Great"];

/// What the user is writing.
pub(super) struct Draft {
    key: String,
    pub(super) stars: u8,
    text: gpui::Entity<Input>,
}

/// "4.6 (12)" with a star, for cards and a page's head.
pub(super) fn rating_fact(rating: Rating, color: gpui::Hsla) -> gpui::Div {
    let text = format!("{:.1} ({})", rating.average, rounded(rating.count));
    fact("star-filled", text, color)
}

/// Five stars, `value` of them filled; the last one in part.
fn stars(value: f64, side: f32, ink: &Ink) -> gpui::Div {
    let ink = *ink;
    div()
        .flex()
        .flex_shrink_0()
        .gap(px(2.))
        .children((0..5u8).map(move |ix| {
            let part = (value - f64::from(ix)).clamp(0., 1.) as f32;
            if part == 1. {
                return glyph("star-filled", side, ink.amber).into_any_element();
            }
            div()
                .relative()
                .flex_shrink_0()
                .size(px(side))
                .child(glyph("star", side, ink.faint))
                .when(part > 0., |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(part * side))
                            .h_full()
                            .overflow_hidden()
                            .child(glyph("star-filled", side, ink.amber)),
                    )
                })
                .into_any_element()
        }))
}

/// "Dec 26, 2026", in the user's own time.
fn date(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or_else(String::new, |t| {
        t.with_timezone(&chrono::Local)
            .format("%b %-d, %Y")
            .to_string()
    })
}

fn date_and_time(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or_else(String::new, |t| {
        t.with_timezone(&chrono::Local)
            .format("%b %-d at %H:%M")
            .to_string()
    })
}

/// What stands under the user's own rating.
fn standing_of(own: &OwnRating, now: i64) -> String {
    match own.state.as_str() {
        "removed" => "SOCode's reviewers removed this rating.".into(),
        "held" => "SOCode's reviewers look at this rating before it is published.".into(),
        _ if own.counts_at > now => format!("It is published on {}.", date(own.counts_at)),
        _ if own.text_hidden => "SOCode's reviewers hid the text. The stars still count.".into(),
        _ => "Everybody can see it.".into(),
    }
}

/// Ratings that are not in the average, in a sentence.
fn left_out(reviews: &Reviews) -> Option<String> {
    let many = |n: u64| format!("{n} {}", if n == 1 { "rating" } else { "ratings" });
    let mut parts = Vec::new();
    if reviews.pending > 0 {
        parts.push(format!("{} not counted yet", many(reviews.pending)));
    }
    if reviews.removed > 0 {
        parts.push(format!(
            "{} removed by the reviewers",
            many(reviews.removed)
        ));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

impl PluginsView {
    pub(super) fn ratings(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        account::open(key, cx);
        let page = (cx.global::<Store>().people.pages.get(key).cloned()).unwrap_or_default();
        let mut body = div()
            .debug_selector(|| "plugin-ratings".into())
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(self.own_rating(key, ink, cx));
        if let Some(reviews) = &page.reviews {
            body = body.child(summary(reviews, ink));
            if !reviews.reviews.is_empty() {
                body = body.child(
                    list(ink).children(
                        (reviews.reviews.iter().enumerate())
                            .map(|(ix, review)| self.review(key, ix, review, ink, cx))
                            .collect::<Vec<_>>(),
                    ),
                );
            }
        } else if page.loading {
            body = body.child(muted("Loading ratings…", ink));
        }
        if let Some(error) = &page.error {
            let retry = key.to_owned();
            body = body.child(callout(
                ink.muted,
                "alert-circle",
                "The ratings could not be loaded",
                error.clone(),
                vec![
                    button(
                        "plugin-ratings-retry",
                        "Try again",
                        Look::Plain,
                        false,
                        true,
                        ink,
                    )
                    .on_click(move |_, _, cx| account::retry(&retry, cx))
                    .into_any_element(),
                ],
                ink,
            ));
        } else if page.reviews.as_ref().is_some_and(|r| r.next.is_some()) {
            let more = key.to_owned();
            body = body.child(
                div().flex().justify_center().child(
                    button(
                        "plugin-ratings-more",
                        "Show more",
                        Look::Plain,
                        false,
                        !page.loading,
                        ink,
                    )
                    .on_click(move |_, _, cx| {
                        account::more(&more, cx);
                        cx.refresh_windows();
                    }),
                ),
            );
        }
        body.into_any_element()
    }

    /// The user's rating, or how to give one.
    fn own_rating(&self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let turn = account::turn(key, cx);
        let rate = |label: &'static str, look, cx: &mut Context<Self>| {
            let key = key.to_owned();
            button("plugin-rate", label, look, false, true, ink)
                .debug_selector(|| "plugin-rate".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_sheet(Sheet::Rate(key.clone()), window, cx)
                }))
                .into_any_element()
        };
        let (title, text, actions) = match turn {
            Turn::Own(own) => return self.own_written(key, &own, ink, cx),
            Turn::Install => (
                "Rate this plugin",
                "You can rate a plugin a day after you install it.".to_owned(),
                Vec::new(),
            ),
            Turn::NoReceipt => (
                "Rate this plugin",
                "This copy did not come with the store's receipt, which a rating needs. It gets one with the plugin's next update, or when you install it from the store again."
                    .to_owned(),
                Vec::new(),
            ),
            Turn::Wait(from) => (
                "Rate this plugin",
                format!(
                    "Try it for a day first. You can rate it from {}.",
                    date_and_time(from)
                ),
                Vec::new(),
            ),
            Turn::NewAccount(from) => (
                "Rate this plugin",
                format!(
                    "Your GitHub account must be 30 days old. You can rate from {}.",
                    date(from)
                ),
                Vec::new(),
            ),
            Turn::Rate => (
                "How do you like it?",
                "Your stars and a few words help others choose.".to_owned(),
                vec![rate("Rate", Look::Primary, cx)],
            ),
        };
        callout(ink.muted, "star", title, text, actions, ink)
            .debug_selector(|| "plugin-own-rating".into())
            .into_any_element()
    }

    fn own_written(
        &self,
        key: &str,
        own: &OwnRating,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (edit, gone) = (key.to_owned(), key.to_owned());
        let installed = state::installed(key, cx).is_some();
        let sending = cx.global::<Store>().people.sending;
        let removed = own.state == "removed";
        div()
            .debug_selector(|| "plugin-own-rating".into())
            .p(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(ink.edge)
            .bg(ink.raised)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Your rating"))
                    .child(stars(own.stars.into(), 14., ink))
                    .child(div().flex_1())
                    .when(!removed && installed, |d| {
                        d.child(
                            button("plugin-rate", "Edit", Look::Plain, false, !sending, ink)
                                .debug_selector(|| "plugin-rate".into())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_sheet(Sheet::Rate(edit.clone()), window, cx)
                                })),
                        )
                    })
                    .when(!removed, |d| {
                        d.child(
                            button(
                                "plugin-rate-take-back",
                                "Take back",
                                Look::Quiet,
                                false,
                                !sending,
                                ink,
                            )
                            .on_click(move |_, _, cx| account::take_back(gone.clone(), cx)),
                        )
                    }),
            )
            .when(!own.text.is_empty(), |d| {
                d.child(div().mt(px(8.)).child(own.text.clone()))
            })
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(12.5))
                    .text_color(ink.muted)
                    .child(standing_of(own, now())),
            )
            .children(problem(ink, cx))
            .into_any_element()
    }

    fn review(
        &self,
        key: &str,
        ix: usize,
        review: &Review,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, id) = (key.to_owned(), review.id);
        let own = cx.global::<Store>().people.login.as_ref() == Some(&review.login);
        div()
            .px(px(16.))
            .py(px(14.))
            .when(ix > 0, |d| d.border_t_1().border_color(ink.line))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(review.login.clone()),
                    )
                    .child(stars(review.stars.into(), 12., ink))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(ink.faint)
                            .child(format!("{} · {}", review.version, ago(review.updated_at))),
                    )
                    .when(!own, |d| {
                        d.child(
                            square(
                                SharedString::from(format!("plugin-review-report-{id}")),
                                "Report this review",
                                "alert-circle",
                                false,
                                false,
                                ink,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_sheet(Sheet::Report(key.clone(), id), window, cx)
                                },
                            )),
                        )
                    }),
            )
            .child(div().mt(px(5.)).child(review.text.clone()))
            .into_any_element()
    }

    /// The text field and stars for `key`, from the rating it has.
    fn draft(&mut self, key: &str, cx: &mut Context<Self>) -> &mut Draft {
        if self.draft.as_ref().is_none_or(|d| d.key != key) {
            let own = match account::turn(key, cx) {
                Turn::Own(own) => Some(own),
                _ => None,
            };
            let text = cx.new(|cx| {
                let mut input = Input::multiline_field(
                    "Your review",
                    "What works well, and what does not? (optional)",
                    cx,
                );
                input.set_font_size(13.);
                input.set_max_chars(MAX_REVIEW);
                input.set_text(
                    own.as_ref().map_or_else(String::new, |o| o.text.clone()),
                    cx,
                );
                input
            });
            self.draft = Some(Draft {
                key: key.to_owned(),
                stars: own.map_or(0, |o| o.stars),
                text,
            });
        }
        self.draft.as_mut().expect("made above")
    }

    pub(super) fn rate_sheet(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        let name = name_of(key, cx);
        let store = cx.global::<Store>();
        let Some(login) = store.people.login.clone() else {
            return sign_in_sheet(
                "To rate plugins, sign in with GitHub. SOCode reads your public profile only, and shows your GitHub name with your rating.",
                ink,
                cx,
            );
        };
        let sending = store.people.sending;
        let draft = self.draft(key, cx);
        let (given, text) = (draft.stars, draft.text.clone());
        let picker = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .children((1..=5u8).map(|n| {
                let on = n <= given;
                let word = WORDS[usize::from(n) - 1];
                let label = format!("{n} {}: {word}", if n == 1 { "star" } else { "stars" });
                let hover = ink.text.opacity(0.08);
                div()
                    .id(SharedString::from(format!("plugin-star-{n}")))
                    .debug_selector(move || format!("plugin-star-{n}"))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_selected(n == given)
                    .tooltip(crate::theme::tip(label))
                    .p(px(5.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(glyph(
                        if on { "star-filled" } else { "star" },
                        24.,
                        if on { ink.amber } else { ink.faint },
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(draft) = &mut this.draft {
                            draft.stars = n;
                        }
                        cx.notify();
                    }))
            }))
            .child(div().ml(px(8.)).text_color(ink.muted).child(match given {
                0 => "Choose your stars",
                n => WORDS[usize::from(n) - 1],
            }));
        let mut body = vec![
            picker.into_any_element(),
            div()
                .mt(px(14.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(ink.edge)
                .bg(ink.page)
                .child(text.clone())
                .into_any_element(),
            div()
                .mt(px(8.))
                .text_size(px(12.5))
                .child(muted(
                    "A new rating is published after two days. You can change it or take it back at any time.",
                    ink,
                ))
                .into_any_element(),
        ];
        body.extend(problem(ink, cx));
        let key = key.to_owned();
        let ready = given > 0 && !sending;
        Parts {
            note: format!("Shown as {login}"),
            confirm: Some(
                button(
                    "plugin-sheet-rate",
                    if sending { "Saving…" } else { "Save" },
                    Look::Primary,
                    false,
                    ready,
                    ink,
                )
                .debug_selector(|| "plugin-sheet-confirm".into())
                .when(ready, |d| {
                    d.on_click(cx.listener(move |_, _, _, cx| {
                        let version = state::installed(&key, cx)
                            .and_then(|p| Some(p.manifest()?.version.clone()))
                            .unwrap_or_default();
                        let words = text.read(cx).content.to_string();
                        account::rate(key.clone(), given, words, version, cx);
                        cx.notify();
                    }))
                })
                .into_any_element(),
            ),
            ..Parts::new(format!("Rate {name}"), body)
        }
    }

    pub(super) fn report_sheet(
        &mut self,
        key: &str,
        id: i64,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Parts {
        let people = &cx.global::<Store>().people;
        if people.login.is_none() {
            return sign_in_sheet(
                "To report a review, sign in with GitHub. SOCode reads your public profile only, and does not show who reported it.",
                ink,
                cx,
            );
        }
        let sending = people.sending;
        let mut body = vec![muted(
            "SOCode's reviewers will read it. They take down spam, insults and reviews that are not about the plugin; a low rating alone is not a reason.",
            ink,
        )];
        body.extend(problem(ink, cx));
        let key = key.to_owned();
        Parts {
            confirm: Some(
                button(
                    "plugin-sheet-report",
                    "Report",
                    Look::Danger,
                    false,
                    !sending,
                    ink,
                )
                .debug_selector(|| "plugin-sheet-confirm".into())
                .on_click(move |_, _, cx| {
                    account::report(key.clone(), id, cx);
                    cx.refresh_windows();
                })
                .into_any_element(),
            ),
            ..Parts::new("Report this review?", body)
        }
    }

    pub(super) fn delete_account_sheet(&mut self, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        let sending = cx.global::<Store>().people.sending;
        let mut body = vec![muted(
            "Your account at the plugin store, your ratings and your reviews are deleted. Your plugins stay installed, and nothing changes at GitHub.",
            ink,
        )];
        body.extend(problem(ink, cx));
        Parts {
            confirm: Some(
                button(
                    "plugin-sheet-delete",
                    "Delete",
                    Look::Danger,
                    false,
                    !sending,
                    ink,
                )
                .debug_selector(|| "plugin-sheet-confirm".into())
                .on_click(|_, _, cx| {
                    account::sign_out(true, cx);
                    cx.refresh_windows();
                })
                .into_any_element(),
            ),
            ..Parts::new("Delete your store account?", body)
        }
    }

    /// Closes a dialog whose work is done.
    pub(super) fn written(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.sheet,
            Some(Sheet::Rate(_) | Sheet::Report(..) | Sheet::DeleteAccount)
        ) {
            self.sheet = None;
            self.draft = None;
            cx.notify();
        }
    }

    /// Who is signed in to the store, with the way out.
    pub(super) fn account_row(&self, ink: &Ink, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let people = &cx.global::<Store>().people;
        let (login, sending) = (people.login.clone()?, people.sending);
        Some(
            div()
                .debug_selector(|| "plugins-account".into())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(14.))
                .child(glyph("inbox-github", 18., ink.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(login))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(ink.muted)
                                .child("Signed in with GitHub to rate plugins"),
                        ),
                )
                .child(
                    button(
                        "plugins-sign-out",
                        "Sign out",
                        Look::Plain,
                        false,
                        !sending,
                        ink,
                    )
                    .on_click(|_, _, cx| account::sign_out(false, cx)),
                )
                .child(
                    button(
                        "plugins-delete-account",
                        "Delete account…",
                        Look::Danger,
                        false,
                        !sending,
                        ink,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_sheet(Sheet::DeleteAccount, window, cx)
                    })),
                ),
        )
    }
}

fn problem(ink: &Ink, cx: &gpui::App) -> Option<AnyElement> {
    let problem = cx.global::<Store>().people.problem.clone()?;
    Some(
        div()
            .mt(px(12.))
            .text_color(ink.red)
            .child(problem)
            .into_any_element(),
    )
}

/// The average, how the stars are spread, and what is not in them.
fn summary(reviews: &Reviews, ink: &Ink) -> AnyElement {
    let left_out = left_out(reviews).map(|text| {
        div()
            .mt(px(12.))
            .text_size(px(12.5))
            .text_color(ink.faint)
            .child(text)
    });
    let Some(average) = reviews.average else {
        return div()
            .child(muted("Nobody's rating is published yet.", ink))
            .children(left_out)
            .into_any_element();
    };
    let most = reviews.stars.iter().copied().max().unwrap_or(0).max(1);
    let bars = (0..5usize).rev().map(|ix| {
        let count = reviews.stars[ix];
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(px(12.))
            .text_color(ink.muted)
            .child(div().w(px(8.)).child((ix + 1).to_string()))
            .child(
                div()
                    .flex_1()
                    .h(px(6.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(ink.raised)
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(ink.amber)
                            .w(gpui::relative(count as f32 / most as f32)),
                    ),
            )
            .child(div().w(px(36.)).text_right().child(rounded(count)))
    });
    let count = reviews.count;
    div()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(28.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(40.))
                                .line_height(px(46.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{average:.1}")),
                        )
                        .child(stars(average, 15., ink))
                        .child(div().text_color(ink.muted).child(format!(
                            "{} {}",
                            rounded(count),
                            if count == 1 { "rating" } else { "ratings" }
                        ))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .children(bars),
                ),
        )
        .children(left_out)
        .into_any_element()
}

/// Signing in, in the dialog that needs it: `why`, then GitHub's code.
fn sign_in_sheet(why: &'static str, ink: &Ink, cx: &mut Context<PluginsView>) -> Parts {
    let flow = cx.global::<Store>().people.flow.clone();
    let mut body = vec![muted(why, ink)];
    let mut note = String::new();
    let confirm = match flow {
        Flow::Code(code) => {
            let copied = code.clone();
            body = vec![
                muted("Enter this code on GitHub's page:", ink),
                div()
                    .mt(px(12.))
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(ink.edge)
                    .bg(ink.page)
                    .child(
                        div()
                            .debug_selector(|| "plugin-sign-in-code".into())
                            .font_family(crate::fonts::mono())
                            .text_size(px(24.))
                            .line_height(px(32.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(code.clone()),
                    )
                    .child(
                        square(
                            "plugin-sign-in-copy",
                            "Copy code",
                            "copy-01",
                            false,
                            true,
                            ink,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            this.toast("Code copied", None, cx);
                        })),
                    )
                    .into_any_element(),
            ];
            note = "Waiting for GitHub…".into();
            button(
                "plugin-sign-in-open",
                "Copy and open GitHub",
                Look::Primary,
                false,
                true,
                ink,
            )
            .debug_selector(|| "plugin-sheet-confirm".into())
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                cx.open_url(SignIn::URL);
            })
        }
        flow => {
            let idle = flow == Flow::Idle;
            button(
                "plugin-sign-in",
                if idle {
                    "Continue with GitHub"
                } else {
                    "Asking GitHub…"
                },
                Look::Primary,
                false,
                idle,
                ink,
            )
            .debug_selector(|| "plugin-sheet-confirm".into())
            .on_click(|_, _, cx| account::sign_in(cx))
        }
    };
    body.extend(problem(ink, cx));
    Parts {
        note,
        confirm: Some(confirm.into_any_element()),
        ..Parts::new("Sign in with GitHub", body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rating_says_who_can_see_it() {
        let mut own: OwnRating = serde_json::from_value(serde_json::json!({
            "plugin": "a.b", "stars": 4, "version": "1.0.0", "state": "ok", "countsAt": 100,
        }))
        .unwrap();
        assert!(standing_of(&own, 50).starts_with("It is published on "));
        assert_eq!(standing_of(&own, 100), "Everybody can see it.");
        own.text_hidden = true;
        assert!(standing_of(&own, 100).contains("hid the text"));
        own.state = "removed".into();
        assert!(standing_of(&own, 50).contains("removed"));
    }

    #[test]
    fn what_is_left_out_of_the_average_is_told() {
        let mut reviews = Reviews::default();
        assert_eq!(left_out(&reviews), None);
        (reviews.pending, reviews.removed) = (1, 2);
        assert_eq!(
            left_out(&reviews).unwrap(),
            "1 rating not counted yet, 2 ratings removed by the reviewers"
        );
    }
}
