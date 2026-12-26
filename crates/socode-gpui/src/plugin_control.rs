//! When a plugin hurts (docs/native/plugins/marketplace.md §11.3): a start
//! without plugins, the search for the one behind a problem, and a card
//! naming a plugin that slows SOCode down or keeps stopping.
//!
//! The card stands in the window's notice stack, over every screen: while
//! the search asks "Is the problem gone?", the user is somewhere else
//! looking at the problem.

use std::collections::BTreeSet;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, Global, Render, Role, Window, div,
    prelude::*, px, rgb,
};
use socode_core::plugin_hold::{self, Hold, Search, Verdict};
use socode_core::plugins::socode_plugins::consent::State;

use crate::notifications::{surface::toast_frame, tools_notice::action};
use crate::plugins::{self, Plugins};
use crate::theme::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Card {
    /// SOCode started without plugins.
    SafeStart,
    /// The search waits for the user's answer.
    Search,
    /// This plugin causes the problem; it stays off until the user decides.
    Found(String),
    NoPlugin,
    /// A plugin misbehaves by itself, and how.
    Trouble {
        key: String,
        text: String,
    },
}

#[derive(Default)]
pub(crate) struct Control {
    search: Option<Search>,
    cards: Vec<Card>,
}

struct Shared(Entity<Control>);
impl Global for Shared {}

fn entity(cx: &mut App) -> Entity<Control> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let control = cx.new(|_| Control::default());
    cx.set_global(Shared(control.clone()));
    control
}

/// The card, when there is something to say.
pub(crate) fn visible(cx: &App) -> Option<Entity<Control>> {
    let control = cx.try_global::<Shared>()?.0.clone();
    (!control.read(cx).cards.is_empty()).then_some(control)
}

/// Whether the user asked for a start without plugins by holding Option and
/// Shift.
pub(crate) fn safe_start_keys() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGEventSourceFlagsState(source: i32) -> u64;
        }
        const COMBINED_SESSION: i32 = 0;
        const OPTION_SHIFT: u64 = 0x0008_0000 | 0x0002_0000;
        // SAFETY: takes a constant and only reads the keyboard's state.
        let held = unsafe { CGEventSourceFlagsState(COMBINED_SESSION) };
        held & OPTION_SHIFT == OPTION_SHIFT
    }
    #[cfg(not(target_os = "macos"))]
    false
}

pub(crate) fn init(cx: &mut App) {
    if plugin_hold::current() == Hold::All {
        show(Card::SafeStart, cx);
    }
}

fn change(cx: &mut App, change: impl FnOnce(&mut Control)) {
    entity(cx).update(cx, |control, cx| {
        change(control);
        cx.notify();
    });
    crate::code_shell::refresh(cx);
    cx.refresh_windows();
}

fn show(card: Card, cx: &mut App) {
    change(cx, |control| {
        // One card per plugin, and one about the search or the safe start.
        control.cards.retain(|shown| match (shown, &card) {
            (Card::Trouble { key, .. }, Card::Trouble { key: new, .. }) => key != new,
            (Card::Trouble { .. }, _) | (_, Card::Trouble { .. }) => true,
            _ => false,
        });
        match card {
            Card::Trouble { .. } => control.cards.push(card),
            _ => control.cards.insert(0, card),
        }
    });
}

fn hold(hold: Hold, cx: &mut App) {
    plugin_hold::set(hold);
    plugins::reload(cx);
}

/// Tells the user that `key` misbehaves.
pub(crate) fn trouble(key: String, text: String, cx: &mut App) {
    show(Card::Trouble { key, text }, cx);
}

/// Whether a search is waiting for an answer.
pub(crate) fn searching(cx: &App) -> bool {
    (cx.try_global::<Shared>()).is_some_and(|shared| shared.0.read(cx).search.is_some())
}

/// The plugins that run when nothing is held, with the ones each needs.
fn suspects(cx: &App) -> Vec<(String, Vec<String>)> {
    let Some(plugins) = cx.try_global::<Plugins>() else {
        return Vec::new();
    };
    (plugins.list.iter())
        .filter(|p| p.state == State::Approved && p.waiting.is_none())
        .filter_map(|p| Some((p.key().to_owned(), p.manifest()?.requires.clone())))
        .collect()
}

/// How many plugins a search would look through.
pub(crate) fn suspect_count(cx: &App) -> usize {
    suspects(cx).len()
}

pub(crate) fn start_search(cx: &mut App) {
    let Some(search) = Search::start(&suspects(cx)) else {
        return;
    };
    hold(search.hold(), cx);
    change(cx, |control| control.search = Some(search));
    show(Card::Search, cx);
}

/// The user looked: whether the problem is gone.
pub(crate) fn answer(gone: bool, cx: &mut App) {
    let control = entity(cx);
    let Some(mut search) = control.read(cx).search.clone() else {
        return;
    };
    let verdict = search.answer(gone);
    let (next, card) = match &verdict {
        None => (search.hold(), Card::Search),
        Some(Verdict::Culprit(key)) => (
            Hold::Only(BTreeSet::from([key.clone()])),
            Card::Found(key.clone()),
        ),
        Some(Verdict::NoPlugin) => (Hold::None, Card::NoPlugin),
    };
    hold(next, cx);
    change(cx, |control| {
        control.search = verdict.is_none().then_some(search);
    });
    show(card, cx);
}

/// Turns every plugin on again that is only off for now.
pub(crate) fn release(cx: &mut App) {
    hold(Hold::None, cx);
    forget(cx);
}

/// Ends the search and takes its card, or the safe start's, away.
fn forget(cx: &mut App) {
    change(cx, |control| {
        control.search = None;
        (control.cards).retain(|card| matches!(card, Card::Trouble { .. }));
    });
}

/// Turns the plugin the search found off for good, and the others on.
fn keep_off(key: String, cx: &mut App) {
    // No reload in between: the culprit would run for a moment.
    plugin_hold::set(Hold::None);
    plugins::disable(key, cx);
    forget(cx);
}

fn dismiss(card: &Card, cx: &mut App) {
    change(cx, |control| control.cards.retain(|shown| shown != card));
}

/// Runs `then` with the Plugins screen in front, once the click is over.
fn in_store(
    cx: &mut App,
    then: impl FnOnce(
        &mut crate::plugin_store::PluginsView,
        &mut Context<crate::plugin_store::PluginsView>,
    ) + 'static,
) {
    cx.defer(move |cx| {
        crate::code_shell::in_window(cx, |window, cx| {
            crate::code_shell::with_shell(window, cx, |shell, window, cx| {
                shell.in_plugins(window, cx, then)
            });
        });
    });
}

impl Render for Control {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(card) = self.cards.first().cloned() else {
            return div().into_any_element();
        };
        let name = |key: &str, cx: &App| crate::plugin_workers::plugin_name(key, cx);
        let button = |id, label, strong, run: Box<dyn Fn(&mut App)>| {
            action(id, label, strong)
                // After this card's own update.
                .on_click(move |_, _, cx| run(cx))
                .into_any_element()
        };
        let (title, text, actions): (String, String, Vec<AnyElement>) = match &card {
            Card::SafeStart => (
                "SOCode started without plugins".into(),
                "They are all off until you turn them on or start SOCode again. Your settings did not change."
                    .into(),
                vec![
                    button("plugins-search", "Find the culprit", false, Box::new(start_search)),
                    button("plugins-release", "Turn plugins on", true, Box::new(release)),
                ],
            ),
            Card::Search => {
                let (off, left, questions) = self.search.as_ref().map_or((0, 0, 0), |s| {
                    (s.held(), s.suspects(), s.questions_left())
                });
                (
                    "Is the problem gone?".into(),
                    format!(
                        "{off} of {left} possible {} off now. Look for the problem, then answer. {}",
                        if left == 1 { "plugin is" } else { "plugins are" },
                        if questions == 1 {
                            "This is the last question.".to_owned()
                        } else {
                            format!("At most {questions} questions.")
                        }
                    ),
                    vec![
                        button("plugins-search-stop", "Stop", false, Box::new(release)),
                        button("plugins-search-still", "Still there", true, Box::new(|cx| answer(false, cx))),
                        button("plugins-search-gone", "It is gone", true, Box::new(|cx| answer(true, cx))),
                    ],
                )
            }
            Card::Found(key) => {
                let (off, report) = (key.clone(), key.clone());
                (
                    format!("{} causes the problem", name(key, cx)),
                    "It is off now, and your other plugins are on again.".into(),
                    vec![
                        button(
                            "plugins-found-report",
                            "Report…",
                            false,
                            Box::new(move |cx| crate::plugin_store::report(&report, cx)),
                        ),
                        button("plugins-found-on", "Turn it on again", false, Box::new(release)),
                        button(
                            "plugins-found-off",
                            "Keep it off",
                            true,
                            Box::new(move |cx| keep_off(off.clone(), cx)),
                        ),
                    ],
                )
            }
            Card::NoPlugin => (
                "No plugin causes the problem".into(),
                "It was there with each of them off. They are all on again.".into(),
                Vec::new(),
            ),
            Card::Trouble { key, text } => {
                let (off, details, this) = (key.clone(), card.clone(), card.clone());
                (
                    name(key, cx),
                    text.clone(),
                    vec![
                        button(
                            "plugin-trouble-details",
                            "Details",
                            false,
                            Box::new(move |cx| {
                                dismiss(&details, cx);
                                in_store(cx, |view, cx| view.show_monitor(cx));
                            }),
                        ),
                        button(
                            "plugin-trouble-off",
                            "Turn off",
                            true,
                            Box::new(move |cx| {
                                plugins::disable(off.clone(), cx);
                                dismiss(&this, cx);
                            }),
                        ),
                    ],
                )
            }
        };
        // The search and what it found end with one of their buttons.
        let closes = !matches!(card, Card::Search | Card::Found(_));
        toast_frame()
            .id("plugin-control")
            .debug_selector(|| "plugin-control".into())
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
                            .child(icon("package", 16.).text_color(rgb(0xfbbf24)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .when(closes, |d| {
                                d.child(
                                    icon_button("plugin-control-close", "Dismiss", "close")
                                        .on_click(move |_, _, cx| dismiss(&card, cx)),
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
                    .when(!actions.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .children(actions),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) fn cards(cx: &App) -> Vec<Card> {
    (cx.try_global::<Shared>()).map_or_else(Vec::new, |shared| shared.0.read(cx).cards.clone())
}
