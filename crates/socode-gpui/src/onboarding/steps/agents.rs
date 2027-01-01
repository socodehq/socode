//! Agents: which ones are on this Mac, how long they stay ready and the one
//! new sessions start with.
use super::super::OnboardingView;
use super::super::controls::*;
use super::super::discover::Agent;
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use socode_core::provider::Kind;

/// The agent counts offered; Settings offers more.
const KEPT: [u32; 4] = [0, 3, 5, 10];
/// The idle timeouts offered, in minutes; 0 last as Never.
const MINUTES: [u32; 5] = [15, 30, 60, 240, 0];

/// The `choices` offered: `picks`, and the saved `current` when it is
/// another of Settings' choices, in the table's order.
fn offered(
    choices: &'static [(u32, &'static str, &'static str)],
    picks: &[u32],
    current: u32,
    text: impl Fn(u32) -> String,
) -> Vec<(&'static str, SharedString, Option<&'static str>)> {
    (choices.iter())
        .filter(|(value, ..)| picks.contains(value) || *value == current)
        .map(|(value, id, _)| (*id, text(*value).into(), None))
        .collect()
}

/// "15 min", "1 hour", "4 hours", "Never": short enough for a segment.
fn duration(minutes: u32) -> String {
    match minutes {
        0 => "Never".into(),
        60 => "1 hour".into(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} min"),
    }
}

/// Cards four to a row.
fn grid(agents: &[&Agent]) -> Div {
    let here = agents.first().is_some_and(|a| a.installed);
    div()
        .flex()
        .flex_wrap()
        .gap_y(px(8.))
        .mx(px(-4.))
        .children(agents.iter().map(|agent| {
            let id = agent.kind.id();
            div().w(gpui::relative(0.25)).px(px(4.)).child(
                div()
                    .debug_selector(move || format!("onboard-agent-{id}"))
                    .h(px(if here { 56. } else { 44. }))
                    .px(px(12.))
                    .rounded(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .map(|d| {
                        if here {
                            d.bg(fill())
                        } else {
                            d.border_1().border_color(line()).text_color(second())
                        }
                    })
                    .child(
                        agent_tile(id, if here { 30. } else { 26. })
                            .when(!here, |d| d.opacity(0.7)),
                    )
                    .child(named(
                        agent.kind.label(),
                        if here {
                            agent.detail.clone()
                        } else {
                            String::new()
                        },
                    )),
            )
        }))
}

impl OnboardingView {
    pub(in crate::onboarding) fn agents_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let page = div()
            .id("onboard-agents")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(36.))
            .pt(px(40.))
            .pb(px(28.))
            .child(heading("Agents", "The coding agents SOCode works with."));
        let agents = self.agents.clone();
        let (here, missing): (Vec<&Agent>, Vec<&Agent>) =
            (agents.iter().flatten()).partition(|a| a.installed);
        let title = |text: &'static str| section(text).mt(px(26.)).mb(px(8.));
        let page = page
            .child(title("On this Mac"))
            .when(here.is_empty(), |d| {
                d.child(small(if agents.is_some() {
                    "None yet. Install Claude Code, Codex or another one, and it shows up here."
                } else {
                    "Looking for agents…"
                }))
            })
            .child(grid(&here))
            .when(!missing.is_empty(), |d| {
                d.child(title("Not installed")).child(grid(&missing))
            });
        let setting =
            |first: bool, name: &'static str, about: &'static str, control: AnyElement| {
                div()
                    .min_h(px(64.))
                    .flex()
                    .items_center()
                    .gap(px(24.))
                    .when(!first, |d| d.border_t_1().border_color(line()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(name))
                            .child(small(about)),
                    )
                    .child(div().w(px(400.)).flex_shrink_0().child(control))
            };
        let weak = cx.weak_entity();
        let kept = segments(
            "onboard-kept",
            "Agents kept ready",
            &self.draft.idle_agents.to_string(),
            &offered(
                &crate::settings::IDLE_AGENT_CHOICES,
                &KEPT,
                self.draft.idle_agents,
                |n| if n == 0 { "None".into() } else { n.to_string() },
            ),
            28.,
            move |value, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Ok(agents) = value.parse() {
                        this.draft.idle_agents = agents;
                    }
                    cx.notify();
                });
            },
        );
        let weak = cx.weak_entity();
        let stop = segments(
            "onboard-stop",
            "Stop an idle agent after",
            &self.draft.idle_agent_minutes.to_string(),
            &offered(
                &crate::settings::IDLE_TIMEOUT_CHOICES,
                &MINUTES,
                self.draft.idle_agent_minutes,
                duration,
            ),
            28.,
            move |value, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Ok(minutes) = value.parse() {
                        this.draft.idle_agent_minutes = minutes;
                    }
                    cx.notify();
                });
            },
        );
        let default = self.draft.default_agent.clone();
        let options: Vec<(String, SharedString)> = (here.iter())
            .map(|a| (a.kind.id().to_owned(), a.kind.label().into()))
            .collect();
        page.child(
            div()
                .mt(px(28.))
                .border_t_1()
                .border_color(line())
                .child(setting(
                    true,
                    "Keep ready",
                    "Agents that answer your next message at once. Each uses memory.",
                    kept.into_any_element(),
                ))
                .child(setting(
                    false,
                    "Stop after",
                    "How long a ready agent waits for you.",
                    stop.into_any_element(),
                ))
                .when(!options.is_empty(), |d| {
                    let value = default.clone().unwrap_or_default();
                    let label = if value.is_empty() {
                        "Choose an agent".to_owned()
                    } else {
                        // One saved before may not be on this Mac now.
                        Kind::from_id(&value).label().to_owned()
                    };
                    let known = options.iter().any(|(id, _)| *id == value);
                    let shown = if known { value.clone() } else { label };
                    d.child(setting(
                        false,
                        "Default agent",
                        "New sessions start with it.",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .when(!value.is_empty(), |d| d.child(agent_tile(&value, 30.)))
                            .child(div().flex_1().child(self.select(
                                "onboard-default-agent",
                                "Default agent",
                                &shown,
                                options,
                                34.,
                                cx,
                                |this, id, _| this.draft.default_agent = Some(id),
                            )))
                            .into_any_element(),
                    ))
                }),
        )
        .into_any_element()
    }
}
