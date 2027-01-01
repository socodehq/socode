//! Appearance: mode, theme and interface size, each applied to the app as it
//! is picked, beside a picture of SOCode in that look.
use super::super::OnboardingView;
use super::super::controls::*;
use crate::settings::UI_SCALE_PERCENTS;
use crate::theme::*;
use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, div, prelude::*, px, rgb};

/// The interface sizes offered; 90% is the default.
const SCALES: [(u32, &str); 4] = [(80, "80"), (90, "90"), (100, "100"), (110, "110")];

fn legend(text: &'static str) -> Div {
    div()
        .mt(px(30.))
        .mb(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

impl OnboardingView {
    pub(in crate::onboarding) fn appearance_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = self.draft.appearance.clone();
        let light = self.light(cx);
        let weak = cx.weak_entity();
        let mode = segments(
            "onboard-mode",
            "Mode",
            &look.mode,
            &[
                ("system", "System".into(), Some("sliders")),
                ("light", "Light".into(), Some("sun")),
                ("dark", "Dark".into(), Some("moon")),
            ],
            30.,
            move |mode, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.draft.appearance.mode = mode.into();
                    this.look_changed(cx);
                });
            },
        );
        let surface = self.paint.surface;
        let themes = div()
            .flex()
            .flex_wrap()
            .gap_y(px(14.))
            .mx(px(-6.))
            .children(crate::settings::theme_options().into_iter().map(
                |(id, name, dark, pale)| {
                    let palette = if light { pale } else { dark };
                    let on = look.theme == id;
                    let selector = format!("onboard-theme-{id}");
                    let ink = gpui::Hsla::from(rgb(palette.content));
                    let bar = |width: f32, alpha: f32| {
                        div()
                            .w(px(width))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(ink.opacity(alpha))
                    };
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .role(Role::RadioButton)
                        .aria_label(SharedString::from(name.clone()))
                        .aria_selected(on)
                        .w(gpui::relative(0.25))
                        .px(px(6.))
                        .cursor_pointer()
                        .child(
                            // The ring stands off the picture by the page's
                            // own colour.
                            div()
                                .rounded(px(12.))
                                .border_2()
                                .border_color(if on {
                                    accent_color()
                                } else {
                                    gpui::transparent_black()
                                })
                                .p(px(2.))
                                .bg(surface)
                                .child(
                                    div()
                                        .h(px(48.))
                                        .rounded(px(8.))
                                        .overflow_hidden()
                                        .border_1()
                                        .border_color(ink.opacity(0.18))
                                        .bg(rgb(palette.surface))
                                        .flex()
                                        .child(
                                            div()
                                                .w(px(22.))
                                                .h_full()
                                                .bg(rgb(palette.panel))
                                                .border_r_1()
                                                .border_color(ink.opacity(0.14)),
                                        )
                                        .child(
                                            div()
                                                .pl(px(8.))
                                                .pt(px(11.))
                                                .flex()
                                                .flex_col()
                                                .gap(px(5.))
                                                .child(bar(26., 0.75))
                                                .child(bar(17., 0.35))
                                                .child(
                                                    div()
                                                        .w(px(14.))
                                                        .h(px(7.))
                                                        .rounded(px(3.))
                                                        .bg(rgb(palette.accent)),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .mt(px(5.))
                                .truncate()
                                .text_center()
                                .text_size(px(12.))
                                .line_height(px(15.))
                                .text_color(if on { content(1.) } else { second() })
                                .child(name),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.appearance.theme = id.clone();
                            this.look_changed(cx);
                        }))
                },
            ));
        let mut scales: Vec<(&'static str, SharedString, Option<&'static str>)> = SCALES
            .iter()
            .map(|(_, id)| (*id, format!("{id}%").into(), None))
            .collect();
        // Another size set in Settings stays among them.
        let current = look.scale.to_string();
        if !scales.iter().any(|(id, ..)| *id == current) && UI_SCALE_PERCENTS.contains(&look.scale)
        {
            scales.push(("current", format!("{current}%").into(), None));
        }
        let value = if scales.iter().any(|(id, ..)| *id == current) {
            current.as_str()
        } else {
            "current"
        };
        let weak = cx.weak_entity();
        let size = segments(
            "onboard-scale",
            "Interface size",
            value,
            &scales,
            30.,
            move |value, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Ok(scale) = value.parse() {
                        this.draft.appearance.scale = scale;
                        this.look_changed(cx);
                    }
                });
            },
        );
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .id("onboard-look")
                    .w(px(412.))
                    .flex_shrink_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(36.))
                    .pt(px(40.))
                    .pb(px(24.))
                    .child(heading("Appearance", "SOCode changes as you choose."))
                    .child(legend("Mode"))
                    .child(mode)
                    .child(legend("Theme"))
                    .child(themes)
                    .child(legend("Interface size"))
                    .child(size),
            )
            .child(self.stage())
            .into_any_element()
    }
}
