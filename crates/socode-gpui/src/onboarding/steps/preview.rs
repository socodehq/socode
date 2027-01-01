//! The picture of SOCode beside the Appearance and Layout steps: the app's
//! own sidebar, session tab, transcript and composer in miniature, in the
//! picked look and layout.
use super::super::controls::*;
use super::super::{INNER_RADIUS, OnboardingView};
use crate::settings::{SIDEBAR_APPS, SidebarPlace};
use crate::theme::*;
use gpui::{
    AnyElement, Div, FontWeight, ObjectFit, Pixels, SharedString, Svg, div, prelude::*, px,
};

const WIDTH: f32 = 528.;
const HEIGHT: f32 = 600.;

/// Sizes at the picked interface size.
#[derive(Clone, Copy)]
struct Scale(f32);

impl Scale {
    fn px(self, size: f32) -> Pixels {
        px(size * self.0)
    }
    fn icon(self, path: &'static str, size: f32) -> Svg {
        icon(path, size * self.0)
    }
}

/// The icon the sidebar shows an app with.
pub(super) fn app_glyph(app: &str, glyph: &'static str) -> &'static str {
    if app == "notes" { "note" } else { glyph }
}

impl OnboardingView {
    /// The right side of a step: the welcome page's backdrop, with the
    /// picture of the app on it.
    pub(super) fn stage(&self) -> AnyElement {
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(gpui::rgb(0x05070b))
            .rounded_tr(px(INNER_RADIUS))
            .child(
                gpui::img("onboarding-welcome.jpg")
                    .rounded_tr(px(INNER_RADIUS))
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
                    .items_center()
                    .justify_center()
                    .child(self.preview()),
            )
            .into_any_element()
    }

    /// Marks what the row under the pointer moves.
    fn spot(&self, element: Div, part: &str) -> Div {
        if self.hovered == Some(part) {
            element
                .bg(accent_color().opacity(0.2))
                .border_1()
                .border_color(accent_color())
                .text_color(content(1.))
        } else {
            element.border_1().border_color(gpui::transparent_black())
        }
    }

    fn preview(&self) -> AnyElement {
        let z = Scale(self.draft.appearance.scale as f32 / 90.);
        div()
            .debug_selector(|| "onboard-preview".into())
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .flex_shrink_0()
            .rounded(px(13.))
            .overflow_hidden()
            .border_1()
            .border_color(content(0.16))
            .bg(self.paint.surface)
            .shadow(vec![
                gpui::BoxShadow::new(px(0.), px(30.), gpui::black().opacity(0.75))
                    .blur_radius(px(60.))
                    .spread_radius(px(-12.)),
            ])
            .flex()
            .text_size(z.px(11.5))
            .line_height(z.px(16.))
            .child(self.preview_sidebar(z))
            .child(self.preview_session(z))
            .when(self.draft.layout.tool_bar, |d| {
                d.child(
                    self.spot(
                        div()
                            .w(z.px(30.))
                            .flex_shrink_0()
                            .h_full()
                            .pt(z.px(10.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(z.px(13.))
                            .bg(self.paint.panel),
                        "tools",
                    )
                    .children(tools(z)),
                )
            })
            .into_any_element()
    }

    fn preview_sidebar(&self, z: Scale) -> Div {
        let layout = self.draft.layout;
        let light = |color: u32| div().size(px(9.)).rounded_full().bg(gpui::rgb(color));
        let row = |glyph: &'static str, text: &'static str| {
            div()
                .h(z.px(25.))
                .flex_shrink_0()
                .px(z.px(7.))
                .rounded(z.px(6.))
                .flex()
                .items_center()
                .gap(z.px(8.))
                .text_color(second())
                .child(z.icon(glyph, 13.).text_color(third()))
                .child(text)
        };
        let apps = |place: SidebarPlace| {
            (SIDEBAR_APPS.iter())
                .filter(move |(app, ..)| self.draft.place(app) == place)
                .map(|&(app, name, glyph, _)| (app, name, app_glyph(app, glyph)))
        };
        let in_menu = apps(SidebarPlace::Menu).any(|(app, ..)| self.hovered == Some(app));
        let mut names: Vec<String> = (self.draft.chosen().iter())
            .take(2)
            .map(|c| c.name.clone())
            .collect();
        for name in ["northwind", "ledger"] {
            if names.len() < 2 {
                names.push(name.into());
            }
        }
        let sessions: [&[(&str, &str, &str)]; 2] = [
            &[
                ("claude", "Low-stock badges", "19m"),
                ("codex", "Discount applied twice", "3h"),
            ],
            &[("claude", "CSV export for reports", "1d")],
        ];
        div()
            .w(z.px(188.))
            .flex_shrink_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .px(z.px(7.))
            .pt(px(11.))
            .pb(z.px(7.))
            .bg(self.paint.panel)
            .rounded_l(px(12.))
            .border_r_1()
            .border_color(line())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(4.))
                    .mb(z.px(11.))
                    .child(light(0xff5f57))
                    .child(light(0xfebc2e))
                    .child(light(0x28c840))
                    .child(z.icon("sidebar", 12.).ml(px(6.))),
            )
            .when(layout.search, |d| {
                d.child(
                    self.spot(
                        div()
                            .h(z.px(26.))
                            .flex_shrink_0()
                            .mb(z.px(3.))
                            .px(z.px(7.))
                            .rounded(z.px(7.))
                            .bg(content(0.03))
                            .flex()
                            .items_center()
                            .gap(z.px(8.))
                            .text_color(second()),
                        "search",
                    )
                    .when(self.hovered != Some("search"), |d| {
                        d.border_color(content(0.1))
                    })
                    .child(z.icon("search", 13.).text_color(third()))
                    .child("Search"),
                )
            })
            .when(layout.chats, |d| {
                d.child(self.spot(row("message-multiple", "Chats"), "chats"))
            })
            .when(layout.monos, |d| {
                d.child(self.spot(row("ghost", "Monos"), "monos"))
            })
            .children(
                apps(SidebarPlace::Top).map(|(app, name, glyph)| self.spot(row(glyph, name), app)),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .mt(z.px(7.))
                    .h(z.px(22.))
                    .px(z.px(7.))
                    .flex()
                    .items_center()
                    .gap(z.px(8.))
                    .text_size(z.px(10.5))
                    .text_color(third())
                    .child(div().flex_1().child("Projects"))
                    .child(z.icon("filter", 11.))
                    .child(z.icon("plus", 11.))
                    .child(
                        z.icon("more-horizontal", 12.)
                            .when(in_menu, |s| s.text_color(accent_color())),
                    )
                    .when(in_menu, |d| {
                        d.child(
                            gpui::deferred(
                                div()
                                    .absolute()
                                    .top(z.px(23.))
                                    .right(z.px(2.))
                                    .w(z.px(136.))
                                    .p(z.px(4.))
                                    .rounded(z.px(9.))
                                    .border_1()
                                    .border_color(content(0.16))
                                    .bg(self.paint.solid)
                                    .shadow_lg()
                                    .text_size(z.px(11.5))
                                    .children(apps(SidebarPlace::Menu).map(
                                        |(app, name, glyph)| self.spot(row(glyph, name), app),
                                    )),
                            )
                            .with_priority(1),
                        )
                    }),
            )
            .children(
                names
                    .into_iter()
                    .zip(sessions)
                    .enumerate()
                    .map(|(ix, (name, sessions))| {
                        let each = apps(SidebarPlace::Projects).map(|(app, _, glyph)| {
                            self.spot(
                                div()
                                    .size(z.px(17.))
                                    .rounded(z.px(4.))
                                    .flex()
                                    .items_center()
                                    .justify_center(),
                                app,
                            )
                            .child(z.icon(glyph, 11.))
                        });
                        div()
                            .flex_shrink_0()
                            .mt(z.px(6.))
                            .rounded(z.px(8.))
                            .border_1()
                            .border_color(line())
                            .bg(content(0.025))
                            .pb(z.px(3.))
                            .child(
                                div()
                                    .h(z.px(27.))
                                    .pl(z.px(6.))
                                    .pr(z.px(4.))
                                    .rounded_t(z.px(7.))
                                    .when(ix == 0, |d| d.bg(content(0.07)))
                                    .flex()
                                    .items_center()
                                    .gap(z.px(5.))
                                    .child(z.icon("chevron-down-2", 9.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name),
                                    )
                                    .child(div().flex().children(each)),
                            )
                            .children(sessions.iter().enumerate().map(|(n, session)| {
                                self.preview_session_row(z, session, ix == 0 && n == 0)
                            }))
                    }),
            )
            .child(div().flex_1())
            .when(layout.activity, |d| {
                d.child(
                    self.spot(
                        div()
                            .flex_shrink_0()
                            .mb(z.px(6.))
                            .px(z.px(7.))
                            .py(z.px(5.))
                            .rounded(z.px(8.))
                            .bg(content(0.05)),
                        "activity",
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(z.px(6.))
                            .text_size(z.px(10.5))
                            .text_color(third())
                            .child(div().size(z.px(6.)).rounded_full().bg(ok_color()))
                            .child(div().flex_1().child("Working"))
                            .child("2"),
                    )
                    .children(
                        [
                            ("claude", "Low-stock badges", "42s"),
                            ("codex", "Uptime rollups", "3m"),
                        ]
                        .map(|(agent, title, time)| {
                            div()
                                .h(z.px(20.))
                                .flex()
                                .items_center()
                                .gap(z.px(6.))
                                .child(provider_icon(agent, 10. * z.0))
                                .child(div().flex_1().min_w_0().truncate().child(title))
                                .child(div().text_size(z.px(10.)).text_color(third()).child(time))
                        }),
                    ),
                )
            })
            // The mode bar at the sidebar's foot.
            .child(
                div()
                    .flex_shrink_0()
                    .h(z.px(24.))
                    .rounded(z.px(7.))
                    .bg(content(0.03))
                    .flex()
                    .children(
                        ["source-code", "internet", "kanban", "rocket"]
                            .into_iter()
                            .enumerate()
                            .map(|(n, glyph)| {
                                div()
                                    .flex_1()
                                    .rounded(z.px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(n == 0, |d| d.bg(content(0.1)))
                                    .child(z.icon(glyph, 11.).text_color(if n == 0 {
                                        content(1.)
                                    } else {
                                        third()
                                    }))
                            }),
                    ),
            )
    }

    fn preview_session_row(
        &self,
        z: Scale,
        &(agent, title, time): &(&'static str, &'static str, &'static str),
        on: bool,
    ) -> Div {
        let compact = self.draft.layout.compact;
        self.spot(
            div()
                .mx(z.px(3.))
                .mt(z.px(2.))
                .h(z.px(if compact { 24. } else { 38. }))
                .pl(z.px(17.))
                .pr(z.px(6.))
                .rounded(z.px(6.))
                .when(on, |d| d.bg(content(0.09)))
                .flex()
                .items_center()
                .gap(z.px(6.)),
            "compact",
        )
        .child(provider_icon(agent, 10.5 * z.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(title))
                .when(!compact, |d| {
                    d.child(
                        div()
                            .text_size(z.px(10.))
                            .line_height(z.px(13.))
                            .text_color(third())
                            .child("main"),
                    )
                }),
        )
        .child(div().text_size(z.px(10.)).text_color(third()).child(time))
    }

    fn preview_session(&self, z: Scale) -> Div {
        let layout = self.draft.layout;
        let photo = self.draft.appearance.photo.clone();
        let chip = |text: &'static str| {
            div()
                .px(z.px(4.))
                .rounded(z.px(4.))
                .bg(content(0.09))
                .font_family(crate::fonts::mono())
                .text_size(z.px(10.5))
                .child(text)
        };
        let words = |text: &'static str| {
            (text.split(' ')).map(|word| div().child(SharedString::from(word)).into_any_element())
        };
        let answer = div()
            .flex()
            .flex_wrap()
            .gap_x(z.px(3.))
            .gap_y(z.px(3.))
            .text_color(content(0.86))
            .children(words("Done. Cards read the count from"))
            .child(chip("withStock"))
            .children(words(
                "and show a badge when five or fewer are left. All 6 tests pass.",
            ));
        let diff = |sign: &'static str, text: &'static str, color: u32| {
            div()
                .px(z.px(9.))
                .bg(gpui::rgba(color))
                .whitespace_nowrap()
                .child(format!("{sign} {text}"))
        };
        let pill = |children: Vec<AnyElement>| {
            div()
                .h(z.px(21.))
                .px(z.px(6.))
                .rounded(z.px(6.))
                .bg(content(0.06))
                .flex()
                .items_center()
                .gap(z.px(4.))
                .text_size(z.px(10.5))
                .whitespace_nowrap()
                .children(children)
        };
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .children(photo.map(|path| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(
                        gpui::img(std::path::PathBuf::from(path))
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .bg(self.paint.surface.opacity(0.6)),
                    )
            }))
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(34.))
                            .flex_shrink_0()
                            .px(z.px(6.))
                            .flex()
                            .items_center()
                            .gap(z.px(6.))
                            .border_b_1()
                            .border_color(line())
                            .child(
                                div()
                                    .h(z.px(24.))
                                    .px(z.px(4.))
                                    .rounded(z.px(7.))
                                    .bg(content(0.1))
                                    .flex()
                                    .items_center()
                                    .gap(z.px(6.))
                                    .child(agent_tile("claude", 17. * z.0))
                                    .child("Low-stock badges")
                                    .child(z.icon("close", 9.)),
                            )
                            .child(z.icon("plus", 11.))
                            .child(div().flex_1())
                            .when(!layout.tool_bar, |d| {
                                d.child(
                                    self.spot(
                                        div()
                                            .px(z.px(4.))
                                            .py(z.px(3.))
                                            .rounded(z.px(6.))
                                            .flex()
                                            .items_center()
                                            .gap(z.px(8.)),
                                        "tools",
                                    )
                                    .children(tools(z)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .p(z.px(14.))
                            .flex()
                            .flex_col()
                            .justify_end()
                            .gap(z.px(11.))
                            .child(
                                self.spot(
                                    div()
                                        .px(z.px(10.))
                                        .py(z.px(7.))
                                        .rounded(z.px(9.))
                                        .bg(user_bubble_fill())
                                        .map(|d| {
                                            if layout.wide_prompts {
                                                d.w_full()
                                            } else {
                                                d.self_end().max_w(gpui::relative(0.82))
                                            }
                                        }),
                                    "prompts",
                                )
                                .child("Show a badge on products that are almost sold out."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(z.px(7.))
                                    .text_color(third())
                                    .child(agent_tile("claude", 16. * z.0))
                                    .child("Claude worked for 1m 30s"),
                            )
                            .child(answer)
                            .child(
                                div()
                                    .rounded(z.px(8.))
                                    .border_1()
                                    .border_color(line())
                                    .overflow_hidden()
                                    .bg(self.paint.solid)
                                    .font_family(crate::fonts::mono())
                                    .text_size(z.px(10.))
                                    .line_height(z.px(17.))
                                    .child(
                                        div()
                                            .px(z.px(9.))
                                            .py(z.px(3.))
                                            .border_b_1()
                                            .border_color(line())
                                            .flex()
                                            .items_center()
                                            .gap(z.px(6.))
                                            .text_color(second())
                                            .child(tech(Some(&"javascript".to_owned()), 11. * z.0))
                                            .child("public/app.js"),
                                    )
                                    .child(diff("-", "card.append(title, price)", 0xe5534b26))
                                    .child(diff(
                                        "+",
                                        "card.append(title, price, badge)",
                                        0x3fb95029,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(z.px(10.))
                                    .children(
                                        [
                                            "response-copy",
                                            "response-note",
                                            "response-fork",
                                            "response-opinion",
                                        ]
                                        .map(|glyph| z.icon(glyph, 11.5)),
                                    )
                                    .child(
                                        div()
                                            .text_size(z.px(10.))
                                            .text_color(third())
                                            .child("18:06"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .mx(z.px(10.))
                            .p(z.px(8.))
                            .rounded(z.px(11.))
                            .border_1()
                            .border_color(content(0.14))
                            .bg(composer_fill())
                            .child(
                                div()
                                    .mb(z.px(12.))
                                    .px(z.px(2.))
                                    .text_color(third())
                                    .child("Ask, build, or describe a change…"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(z.px(5.))
                                    .child(pill(vec![z.icon("plus", 10.).into_any_element()]))
                                    .child(pill(vec![
                                        provider_icon("claude", 10. * z.0).into_any_element(),
                                        div().child("Opus").into_any_element(),
                                        div().text_color(third()).child("High").into_any_element(),
                                    ]))
                                    .child(pill(vec![
                                        z.icon("pencil-edit", 10.).into_any_element(),
                                        div().child("Auto-accept edits").into_any_element(),
                                    ]))
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .size(z.px(22.))
                                            .rounded(z.px(7.))
                                            .bg(accent_color())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(z.icon("arrow-up", 12.).text_color(on_accent())),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .h(z.px(28.))
                            .px(z.px(15.))
                            .flex()
                            .items_center()
                            .gap(z.px(5.))
                            .text_size(z.px(10.5))
                            .text_color(third())
                            .child(z.icon("folder", 11.))
                            .child("Current checkout")
                            .child(z.icon("git-branch-hi", 11.).ml(z.px(6.)))
                            .child("main")
                            .child(div().flex_1())
                            .child(
                                div()
                                    .w(z.px(40.))
                                    .h(z.px(4.))
                                    .rounded_full()
                                    .bg(content(0.12))
                                    .child(
                                        div()
                                            .w(gpui::relative(0.36))
                                            .h_full()
                                            .rounded_full()
                                            .bg(content(0.5)),
                                    ),
                            )
                            .child("36%"),
                    ),
            )
    }
}

/// The project's tools, as the title bar and the right edge show them.
fn tools(z: Scale) -> impl Iterator<Item = Svg> {
    ["folder-tree", "git-branch-hi", "terminal"]
        .into_iter()
        .map(move |glyph| z.icon(glyph, 12.5))
}

/// Ink that reads on the accent.
fn on_accent() -> gpui::Hsla {
    if accent_color().l > 0.62 {
        gpui::rgb(0x0b0d10).into()
    } else {
        gpui::white()
    }
}
