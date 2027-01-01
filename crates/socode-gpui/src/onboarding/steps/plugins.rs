//! Recommended plugins, as cards from the catalog. Install asks about the
//! plugin's access first and adds it to what is installed at the end.
use super::super::OnboardingView;
use super::super::controls::*;
use super::super::model::{PluginPick, Step};
use crate::plugin_store::{offer, state};
use crate::theme::*;
use gpui::{AnyElement, App, Context, Div, FontWeight, SharedString, div, prelude::*, px, rgb};
use socode_core::plugins::socode_plugins::catalog::types::{Shelf, Summary};

/// What is recommended, in card order, each with the colour of its card.
const RECOMMENDED: [(&str, u32); 5] = [
    ("socode.spreadsheet", 0x2fae74),
    ("socode.csv", 0x3aa6c9),
    ("socode.pdf", 0xf2675a),
    ("socode.word", 0x4b8df8),
    ("imacross.json-ist", 0x5bb987),
];
/// The first cards are wider.
const WIDE: usize = 2;
/// How many other plugins show their icon.
const MORE: usize = 9;

fn listed(key: &str, cx: &App) -> Option<Summary> {
    cx.try_global::<state::Store>()?.summary(key).cloned()
}

impl OnboardingView {
    /// A plugin's icon from the catalog.
    pub(super) fn plugin_icon(&self, key: &str, side: f32, cx: &mut App) -> AnyElement {
        match state::icon_file(key, cx) {
            Some(path) => gpui::img(path)
                .size(px(side))
                .rounded(px(side * 0.26))
                .flex_shrink_0()
                .into_any_element(),
            None => div()
                .size(px(side))
                .flex_shrink_0()
                .rounded(px(side * 0.26))
                .bg(fill())
                .flex()
                .items_center()
                .justify_center()
                .child(icon("puzzle", side * 0.55))
                .into_any_element(),
        }
    }

    fn plugin_card(&self, summary: &Summary, tint: u32, cx: &mut Context<Self>) -> Div {
        let key = summary.key.clone();
        state::open_entry(&key, cx);
        let shot = (cx.try_global::<state::Store>())
            .and_then(|s| s.entries.get(&key))
            .and_then(|entry| entry.images.first().map(|image| image.url.clone()));
        let shot = shot.and_then(|url| state::picture(&url, cx));
        let tint: gpui::Hsla = rgb(tint).into();
        let here = state::installed(&key, cx).is_some();
        let added = self.draft.plugins.iter().any(|p| p.key == key);
        let install = if here {
            small("Installed").flex_shrink_0().into_any_element()
        } else {
            button(
                format!("onboard-install-{key}"),
                if added { "Added" } else { "Install" },
                if added {
                    Look::Tinted(ok_color())
                } else {
                    Look::Filled
                },
                30.,
            )
            .rounded_full()
            .min_w(px(68.))
            .font_weight(FontWeight::SEMIBOLD)
            .aria_label(format!(
                "{} {}",
                if added { "Do not install" } else { "Install" },
                summary.name
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                if added {
                    this.draft.plugins.retain(|p| p.key != key);
                } else {
                    this.asked_plugin = Some(key.clone());
                }
                cx.notify();
            }))
            .into_any_element()
        };
        let fact = |glyph: &'static str, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(icon(glyph, 13.))
                .child(text)
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(14.))
            .overflow_hidden()
            .border_1()
            .border_color(line())
            .bg(self.paint.solid)
            .hover(|s| s.border_color(tint.opacity(0.55)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded_t(px(13.))
                    .bg(tint.opacity(0.26))
                    .children(shot.map(|path| {
                        div()
                            .absolute()
                            .left(px(20.))
                            .top(px(18.))
                            .w(gpui::relative(1.06))
                            // The store's pictures are 16:10. An image without
                            // a height would take its file's.
                            .aspect_ratio(1.6)
                            .rounded_tl(px(8.))
                            .shadow_lg()
                            .child(
                                crate::image_memory::image(path)
                                    .size_full()
                                    .rounded_tl(px(8.))
                                    .object_fit(gpui::ObjectFit::Cover),
                            )
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(16.))
                    .pt(px(13.))
                    .pb(px(12.))
                    .border_t_1()
                    .border_color(line())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(self.plugin_icon(&summary.key, 40., cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(14.))
                                            .line_height(px(19.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(summary.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .text_size(px(12.))
                                            .line_height(px(17.))
                                            .text_color(second())
                                            .child(summary.publisher.name.clone())
                                            .when(summary.shelf == Shelf::Official, |d| {
                                                d.child(
                                                    crate::image_memory::image("store-check.svg")
                                                        .size(px(13.)),
                                                )
                                            }),
                                    ),
                            )
                            .child(install),
                    )
                    .child(
                        div()
                            .mt(px(10.))
                            .truncate()
                            .text_size(px(12.5))
                            .child(summary.tagline.clone()),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .h(px(16.))
                            .flex()
                            .gap(px(14.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(third())
                            .child(fact("arrow-down-circle", summary.installs.to_string()))
                            .children(summary.rating.filter(|r| r.count > 0).map(|r| {
                                fact("star-filled", format!("{:.1} ({})", r.average, r.count))
                            })),
                    ),
            )
    }

    pub(in crate::onboarding) fn plugins_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let page = div()
            .size_full()
            .px(px(36.))
            .pt(px(40.))
            .pb(px(24.))
            .flex()
            .flex_col();
        let found: Vec<(Summary, u32)> = (RECOMMENDED.iter())
            .filter_map(|(key, tint)| Some((listed(key, cx)?, *tint)))
            .filter(|(summary, _)| state::runs_here(summary))
            .collect();
        if found.is_empty() {
            let checking = cx.try_global::<state::Store>().is_some_and(|s| s.checking);
            return page
                .child(heading(
                    "Recommended plugins",
                    if checking {
                        "Loading plugins…"
                    } else {
                        "SOCode could not load its plugins now. You can add them any time: click Plugins in SOCode and choose Browse plugins."
                    },
                ))
                .into_any_element();
        }
        let wide = found.len().min(WIDE);
        let mut rows = Vec::new();
        for part in [&found[..wide], &found[wide..]] {
            if part.is_empty() {
                continue;
            }
            rows.push(div().flex_1().min_h_0().flex().gap(px(14.)).children(
                (part.iter()).map(|(summary, tint)| self.plugin_card(summary, *tint, cx)),
            ));
        }
        let mut more: Vec<Summary> = cx
            .try_global::<state::Store>()
            .map(|store| store.index.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| {
                s.icon.is_some()
                    && state::runs_here(s)
                    && !RECOMMENDED.iter().any(|(key, _)| *key == s.key)
            })
            .collect();
        more.sort_by_key(|s| std::cmp::Reverse(s.installs));
        more.truncate(MORE);
        let solid = self.paint.solid;
        let icons: Vec<AnyElement> = (more.iter().enumerate())
            .map(|(ix, s)| {
                div()
                    .id(SharedString::from(format!("onboard-more-{ix}")))
                    .when(ix > 0, |d| d.ml(px(-5.)))
                    .p(px(2.))
                    .rounded(px(11.))
                    .bg(solid)
                    .tooltip(tip(s.name.clone()))
                    .child(self.plugin_icon(&s.key, 34., cx))
                    .into_any_element()
            })
            .collect();
        page.child(heading(
            "Recommended plugins",
            "Open spreadsheets, documents and data next to your code.",
        ))
        .child(
            div()
                .mt(px(20.))
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(14.))
                .children(rows),
        )
        .child(
            div()
                .mt(px(14.))
                .flex_shrink_0()
                .px(px(18.))
                .py(px(15.))
                .rounded(px(14.))
                .border_1()
                .border_color(line())
                .bg(solid)
                .flex()
                .items_center()
                .gap(px(22.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Explore more plugins"),
                        )
                        .child(
                            small("Click Plugins in SOCode and choose Browse plugins.")
                                .text_color(second()),
                        ),
                )
                .child(div().flex().children(icons)),
        )
        .into_any_element()
    }

    /// Asks about the access of the plugin being added.
    pub(in crate::onboarding) fn plugin_sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.asked_plugin.clone()?;
        if self.step != Step::Plugins {
            return None;
        }
        let offer = offer(&key, cx);
        let name = listed(&key, cx).map_or_else(|| key.clone(), |s| s.name);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.asked_plugin = None;
            cx.notify();
        };
        Some(
            div()
                .id("onboard-plugin-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(gpui::black().opacity(0.5))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _, _, cx| close(this, cx)))
                .child(
                    div()
                        .id("onboard-plugin-sheet")
                        .debug_selector(|| "onboard-plugin-sheet".into())
                        .occlude()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .w(px(440.))
                        .max_h(px(560.))
                        .flex()
                        .flex_col()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(content(0.14))
                        .bg(self.paint.solid)
                        .shadow_lg()
                        .child(
                            div()
                                .px(px(20.))
                                .pt(px(18.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(self.plugin_icon(&key, 34., cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(15.))
                                        .line_height(px(20.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(offer.title),
                                ),
                        )
                        .child(
                            div()
                                .id("onboard-plugin-access")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .px(px(20.))
                                .py(px(12.))
                                .children(offer.body),
                        )
                        .child(
                            div()
                                .px(px(20.))
                                .pb(px(18.))
                                .pt(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(small(offer.note).flex_1())
                                .child(
                                    button("onboard-plugin-cancel", "Cancel", Look::Quiet, 34.)
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| close(this, cx)),
                                        ),
                                )
                                .children(offer.release.map(|(version, fingerprint)| {
                                    let pick = PluginPick {
                                        key,
                                        name,
                                        version,
                                        fingerprint,
                                    };
                                    button("onboard-plugin-allow", "Install", Look::Primary, 34.)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.draft.plugins.retain(|p| p.key != pick.key);
                                            this.draft.plugins.push(pick.clone());
                                            close(this, cx);
                                        }))
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
