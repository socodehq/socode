//! Welcome: the card's own page, before the steps.
use super::super::model::Step;
use super::super::{INNER_RADIUS, OnboardingView};
use crate::theme::*;
use gpui::{AnyElement, Context, FontWeight, ObjectFit, Role, div, prelude::*, px};

impl OnboardingView {
    /// The whole card: the generated backdrop (`assets/onboarding-welcome.jpg`,
    /// made with Recraft like socode.dev's backgrounds), the app icon, what
    /// SOCode is, and the way in.
    pub(in crate::onboarding) fn welcome_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let again = self.mode.again();
        let (title, lead) = if again {
            (
                "Set up SOCode again",
                "Everything you have is already filled in: your projects, actions, databases and layout. Change what you like; only your changes are saved, and nothing is removed unless you untick it.",
            )
        } else {
            (
                "Welcome to SOCode",
                "Your coding agents with an editor, terminals, a browser and your databases, in one native app. A few steps set it up around your projects.",
            )
        };
        let feature = |glyph: &'static str, name: &'static str, text: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .p(px(14.))
                .rounded(px(12.))
                .border_1()
                .border_color(gpui::white().opacity(0.1))
                .bg(gpui::black().opacity(0.28))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(gpui::white().opacity(0.95))
                        .child(icon(glyph, 15.).text_color(gpui::white().opacity(0.8)))
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(gpui::white().opacity(0.6))
                        .child(text),
                )
        };
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(gpui::rgb(0x05070b))
            .rounded(px(INNER_RADIUS))
            .child(
                gpui::img("onboarding-welcome.jpg")
                    .rounded(px(INNER_RADIUS))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px(px(48.))
                    // The backdrop is dark in every theme, so the page is
                    // written in white whatever the app's look.
                    .text_color(gpui::white())
                    .child(
                        div()
                            .rounded(px(20.))
                            .shadow(vec![
                                gpui::BoxShadow::new(px(0.), px(18.), gpui::black().opacity(0.5))
                                    .blur_radius(px(44.))
                                    .spread_radius(px(-6.)),
                            ])
                            .child(gpui::img("app-icon-dark.png").size(px(84.)).rounded(px(20.))),
                    )
                    .child(
                        div()
                            .mt(px(26.))
                            .text_size(px(32.))
                            .line_height(px(38.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .mt(px(10.))
                            .max_w(px(540.))
                            .text_center()
                            .text_size(px(14.5))
                            .line_height(px(22.))
                            .text_color(gpui::white().opacity(0.68))
                            .child(lead),
                    )
                    .when(!again, |d| {
                        d.child(
                            div()
                                .mt(px(30.))
                                .w(px(640.))
                                .flex()
                                .gap(px(10.))
                                .child(feature(
                                    "bot",
                                    "Agents",
                                    "Claude Code, Codex and more, side by side in sessions.",
                                ))
                                .child(feature(
                                    "play",
                                    "Actions",
                                    "Servers, tests and builds one click away, found for you.",
                                ))
                                .child(feature(
                                    "database",
                                    "Databases",
                                    "Postgres, MongoDB, SQLite and Redis, for you and your agents.",
                                )),
                        )
                    })
                    .child(
                        div()
                            .mt(px(30.))
                            .flex()
                            .gap(px(8.))
                            .justify_center()
                            .child(
                                div()
                                    .id("onboard-start")
                                    .debug_selector(|| "onboard-start".into())
                                    .role(Role::Button)
                                    .aria_label(if again { "Review my setup" } else { "Get started" })
                                    .h(px(38.))
                                    .px(px(22.))
                                    .rounded(px(10.))
                                    .flex()
                                    .items_center()
                                    .bg(gpui::white().opacity(0.94))
                                    .hover(|s| s.bg(gpui::white().opacity(0.82)))
                                    .text_color(gpui::rgb(0x0b1018))
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .child(if again { "Review my setup" } else { "Get started" })
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.go(Step::Migrate, cx)),
                                    ),
                            )
                            .when(again, |d| {
                                d.child(
                                    div()
                                        .id("onboard-add-project")
                                        .role(Role::Button)
                                        .aria_label("Add a project")
                                        .h(px(38.))
                                        .px(px(18.))
                                        .rounded(px(10.))
                                        .flex()
                                        .items_center()
                                        .border_1()
                                        .border_color(gpui::white().opacity(0.2))
                                        .hover(|s| s.bg(gpui::white().opacity(0.08)))
                                        .text_size(px(13.5))
                                        .cursor_pointer()
                                        .child("Add a project")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.go(Step::Projects, cx)),
                                        ),
                                )
                            }),
                    )
                    .when(!again, |d| {
                        d.child(
                            div()
                                .mt(px(14.))
                                .text_size(px(12.))
                                .text_color(gpui::white().opacity(0.42))
                                .child("About two minutes · run Onboard from the command palette any time"),
                        )
                    }),
            )
            .into_any_element()
    }
}
