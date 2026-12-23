//! How the Memory item and panel are drawn: SOCode's own parts (the footer
//! item's shape, a popover's title row, `section_label` headers, two-line
//! rows marked by a dot in their kind's colour instead of an icon tile, a
//! one-line strip for the offer, groups split by hairlines, 28px menu rows)
//! and colours taken from the theme: neutrals are the content ink at an
//! alpha, live work uses the accent, and each kind keeps one hue with a dark
//! and a light shade, as `run_tint` does.
use super::model::{
    self, Action, Detail, Glyph, Item, ItemId, Kind, Model, ProjectGroup, bytes_label, bytes_parts,
    cpu_label, duration_label,
};
use super::{DismissMemory, MemoryEvent, MemoryPanel, Page, ToggleMemory};
use crate::popover::{Align, Anchor, Side, popover};
use crate::right_panel::tabular;
use crate::theme::{accent_color, background_base, content, floating_fill, icon, is_light, tip};
use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, Render, Role, SharedString,
    Styled, Window, div, prelude::*, px, relative, rgb,
};
use socode_core::disk_usage;
use socode_core::memory::Pressure;

const WIDTH: f32 = 412.;
const ROW_GROUP: &str = "memory-row";
const LABEL_GROUP: &str = "memory-label";
/// Where a group's text starts: its header's mark and its rows' dots share
/// this inset, so names line up down the list.
const INSET: f32 = 14.;
/// A row's dot and the space after it: together the width of a project's
/// 13px mark and its 8px gap, so a row's title starts under its header's name.
const DOT: f32 = 6.;
const DOT_GAP: f32 = 11.;

fn shade(dark: u32, light: u32) -> Hsla {
    rgb(if is_light() { light } else { dark }).into()
}

pub(super) fn pressure_color(pressure: Pressure) -> Hsla {
    match pressure {
        Pressure::Normal => shade(0x34d399, 0x16a34a),
        Pressure::Warning => shade(0xfbbf24, 0xd97706),
        Pressure::Critical => shade(0xf87171, 0xdc2626),
    }
}

fn pressure_text(pressure: Pressure) -> &'static str {
    match pressure {
        Pressure::Normal => "Healthy",
        Pressure::Warning => "Memory is low",
        Pressure::Critical => "Memory is very low",
    }
}

fn kind_color(kind: Kind) -> Hsla {
    match kind {
        Kind::Agents => shade(0xe8957a, 0xc4603e),
        Kind::Code => shade(0x6fd3bd, 0x12876d),
        Kind::Simulator => shade(0x7ab8ff, 0x2a78cc),
        Kind::Terminals => shade(0xb6a8f6, 0x7259d6),
        Kind::Pages => shade(0xf29bc3, 0xc4437c),
        Kind::App => content(0.62),
        Kind::Leftovers => content(0.45),
    }
}

/// A chat's tile takes its provider's colour; Codex keeps its own indigo.
fn item_color(item: &Item) -> Hsla {
    match &item.glyph {
        Glyph::Provider(provider) if provider == "codex" => shade(0xa7b2ff, 0x5560d6),
        _ => kind_color(item.kind),
    }
}

fn row_key(id: &ItemId) -> SharedString {
    format!("memory-{id:?}").into()
}

/// The status dot: green, amber or red, with a soft halo that breathes only
/// while memory is short.
fn status_dot(pressure: Pressure, id: &'static str) -> AnyElement {
    let color = pressure_color(pressure);
    let dot = div().size(px(7.)).rounded_full().bg(color);
    let halo = div()
        .absolute()
        .size(px(13.))
        .rounded_full()
        .bg(color.opacity(0.18));
    let frame = div()
        .relative()
        .size(px(13.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    if pressure == Pressure::Normal {
        return frame.child(halo).child(dot).into_any_element();
    }
    frame
        .child(crate::pulse::looping(
            id,
            std::time::Duration::from_millis(1800),
            crate::pulse::Rate::Half,
            move |phase| {
                div()
                    .absolute()
                    .size(px(13.))
                    .rounded_full()
                    .bg(color.opacity(0.32 * (1. - phase)))
            },
        ))
        .child(dot)
        .into_any_element()
}

fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    kind: Button,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    let id: SharedString = id.into();
    let selector = id.clone();
    div()
        .id(gpui::ElementId::Name(id))
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(26.))
        .px(px(11.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(px(7.))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|d| match kind {
            Button::Solid => d
                .bg(content(1.))
                .text_color(background_base())
                .hover(|s| s.bg(content(0.86))),
            Button::Soft => d
                .bg(content(0.08))
                .text_color(content(1.))
                .hover(|s| s.bg(content(0.13))),
            Button::Ghost => d
                .text_color(content(0.72))
                .hover(|s| s.bg(content(0.06)).text_color(content(1.))),
        })
        .child(label)
}

#[derive(Clone, Copy)]
enum Button {
    Solid,
    Soft,
    Ghost,
}

impl Render for MemoryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.open;
        let pressure = self.pressure;
        let total = self.model.as_ref().map(|m| m.total);
        let free = self.model.as_ref().map(|m| m.host.free());
        let classic = self.classic;
        // Quiet while all is well; says so in words when memory runs short.
        // The figure lives in the tooltip and the panel.
        let label: SharedString = match pressure {
            Pressure::Normal => "Memory".into(),
            Pressure::Warning => "Low memory".into(),
            Pressure::Critical => "Very low memory".into(),
        };
        let description: SharedString = match (pressure, total, free) {
            (Pressure::Normal, Some(total), Some(free)) => format!(
                "SOCode uses {} · {} free",
                bytes_label(total),
                bytes_label(free)
            )
            .into(),
            (_, _, Some(free)) => {
                format!("{} · {} free", pressure_text(pressure), bytes_label(free)).into()
            }
            _ => "Memory".into(),
        };
        let weak = cx.weak_entity();
        let height = (window.viewport_size().height.as_f32() - 80.).clamp(320., 650.);
        div()
            .child(
                div()
                    .id("footer-memory")
                    .debug_selector(|| "footer-memory".into())
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Memory. {description}")))
                    .aria_expanded(open)
                    .track_focus(&self.trigger)
                    .key_context("MemoryItem")
                    .tab_index(0)
                    .relative()
                    .h(px(20.))
                    .px(px(if classic { 6. } else { 8. }))
                    .map(|d| {
                        if classic {
                            d.rounded_md()
                        } else {
                            d.rounded_full()
                        }
                    })
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .cursor_pointer()
                    .text_color(content(if open { 1. } else { 0.55 }))
                    .when(open, |d| d.bg(content(0.08)))
                    .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                    .when(!open, |d| d.tooltip(tip(description.clone())))
                    .child(self.anchor.probe())
                    // As its neighbours draw theirs: an icon, the figure, a
                    // plain 6px status dot, the chevron.
                    .child(icon("gauge", 12.).text_color(content(0.55)))
                    .child(label)
                    .child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(pressure_color(pressure)),
                    )
                    .child(icon("chevron-down", 12.).text_color(content(0.45)))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
                    .on_action(
                        cx.listener(|this, _: &ToggleMemory, window, cx| this.toggle(window, cx)),
                    ),
            )
            .when(open, |d| {
                d.child(
                    popover("memory-panel", Anchor::Slot(self.anchor.clone()))
                        .side(Side::Top)
                        .align(Align::End)
                        .gap(7.)
                        .width(WIDTH)
                        .height(height)
                        .max_height(height)
                        .padding(0.)
                        .on_dismiss(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close(window, cx));
                        })
                        .child(self.body(cx)),
                )
            })
    }
}

impl MemoryPanel {
    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let page = match self.page {
            Page::Home => self.home(cx),
            Page::Processes => self.processes(cx),
            Page::Disk => self.disk(cx),
        };
        div()
            .id("memory-body")
            .debug_selector(|| "memory-panel".into())
            .role(Role::Dialog)
            .aria_label("Memory")
            .track_focus(&self.panel)
            .key_context("MemoryPanel")
            .on_action(cx.listener(|this, _: &DismissMemory, window, cx| this.dismiss(window, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .text_size(px(13.))
            .text_color(content(1.))
            .child(page)
            .when(self.menu && self.page == Page::Home, |d| {
                d.child(self.menu(cx))
            })
            .into_any_element()
    }

    fn head(&self, title: &'static str, back: bool, cx: &mut Context<Self>) -> gpui::Div {
        let pressure = self.pressure;
        div()
            .h(px(44.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(if back { 8. } else { 14. }))
            .pr(px(8.))
            .when(back, |d| {
                d.child(
                    div()
                        .id("memory-back")
                        .debug_selector(|| "memory-back".into())
                        .role(Role::Button)
                        .aria_label("Back")
                        .h(px(28.))
                        .pl(px(4.))
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(7.))
                        .text_color(content(0.72))
                        .cursor_pointer()
                        .hover(|s| s.bg(content(0.06)).text_color(content(1.)))
                        .child(icon("chevron-left", 14.).text_color(content(0.6)))
                        .child("Back")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_page(Page::Home, window, cx)
                        })),
                )
            })
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .when(!back, |d| {
                d.child(
                    div()
                        .id("memory-state")
                        .role(Role::Status)
                        .ml(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(if pressure == Pressure::Normal {
                            content(0.5)
                        } else {
                            pressure_color(pressure)
                        })
                        .child(status_dot(pressure, "memory-head-dot"))
                        .child(pressure_text(pressure)),
                )
            })
            .child(div().flex_1())
    }

    fn icon_button(
        &self,
        id: &'static str,
        label: &'static str,
        path: &'static str,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Button)
            .aria_label(label)
            .tooltip(tip(label))
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .cursor_pointer()
            .text_color(content(0.55))
            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
            .child(icon(path, 14.).text_color(content(0.55)))
    }

    // ---- Home ----

    fn home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = self.model.clone() else {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.head("Memory", false, cx))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(content(0.5))
                        .child(crate::right_panel::spinner("memory-loading", "loader", 14.))
                        .child("Measuring…"),
                )
                .into_any_element();
        };
        let more = self
            .icon_button("memory-more", "More", "more-horizontal")
            .aria_expanded(self.menu)
            .when(self.menu, |d| d.bg(content(0.08)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = !this.menu;
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.head("Memory", false, cx).child(more))
            .child(self.summary(&model, cx))
            .children(self.offer_card(&model, cx))
            .child(
                div()
                    .id("memory-list")
                    .role(Role::List)
                    .aria_label("What SOCode runs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pb(px(6.))
                    .children(self.sections(&model, cx)),
            )
            .child(self.foot(cx))
            .into_any_element()
    }

    fn summary(&self, model: &Model, cx: &mut Context<Self>) -> AnyElement {
        let (number, unit) = bytes_parts(model.total);
        let ram = model.host.total.max(1) as f32;
        let others = model.other_apps();
        let focus = self.focus;
        let segment = |id: SharedString, width: u64, color: Hsla, on: bool| {
            div()
                .id(gpui::ElementId::Name(id))
                .h_full()
                .w(relative(width as f32 / ram))
                .bg(color)
                .when(!on, |d| d.opacity(0.3))
        };
        div()
            .px(px(14.))
            .pt(px(2.))
            .pb(px(14.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .child(
                                div()
                                    .text_size(px(26.))
                                    .line_height(px(30.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(number),
                            )
                            .child(
                                div()
                                    .ml(px(3.))
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.5))
                                    .child(unit),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(content(0.5))
                            .child(format!(
                                "used by SOCode · {} of {} free",
                                bytes_label(model.host.free()),
                                bytes_label(model.host.total)
                            )),
                    ),
            )
            .child(
                div()
                    .id("memory-bar")
                    .role(Role::Image)
                    .aria_label(SharedString::from(format!(
                        "SOCode {}, other apps {}, {} free",
                        bytes_label(model.total),
                        bytes_label(others),
                        bytes_label(model.host.free())
                    )))
                    .mt(px(12.))
                    .h(px(6.))
                    .flex()
                    .gap(px(2.))
                    .rounded(px(3.))
                    .overflow_hidden()
                    .bg(content(0.07))
                    .children(model.kinds.iter().map(|(kind, memory)| {
                        segment(
                            format!("memory-bar-{kind:?}").into(),
                            *memory,
                            kind_color(*kind),
                            focus.is_none_or(|f| f == *kind),
                        )
                        .tooltip(tip(format!(
                            "{} · {}",
                            kind.label(),
                            bytes_label(*memory)
                        )))
                    }))
                    .child(
                        segment(
                            "memory-bar-others".into(),
                            others,
                            content(0.16),
                            focus.is_none(),
                        )
                        .tooltip(tip(format!("Other apps · {}", bytes_label(others)))),
                    ),
            )
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_wrap()
                    .gap_x(px(14.))
                    .gap_y(px(6.))
                    .text_size(px(12.))
                    .children(model.kinds.iter().take(5).map(|(kind, memory)| {
                        let kind = *kind;
                        let on = focus.is_none_or(|f| f == kind);
                        div()
                            .id(gpui::ElementId::Name(
                                format!("memory-legend-{kind:?}").into(),
                            ))
                            .role(Role::Button)
                            .aria_label(SharedString::from(format!(
                                "{} {}",
                                kind.label(),
                                bytes_label(*memory)
                            )))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(content(0.5))
                            .when(!on, |d| d.opacity(0.35))
                            .hover(|s| s.text_color(content(1.)))
                            .child(div().size(px(7.)).rounded(px(2.)).bg(kind_color(kind)))
                            .child(kind.label())
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.72))
                                    .child(bytes_label(*memory)),
                            )
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                let next = hovered.then_some(kind);
                                if this.focus != next && (*hovered || this.focus == Some(kind)) {
                                    this.focus = next;
                                    cx.notify();
                                }
                            }))
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(content(0.5))
                            .child(div().size(px(7.)).rounded(px(2.)).bg(content(0.3)))
                            .child("Other apps")
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.72))
                                    .child(bytes_label(others)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn offer_card(&self, model: &Model, cx: &mut Context<Self>) -> Option<AnyElement> {
        if model.offers.is_empty() {
            return None;
        }
        let pressure = self.pressure;
        let tone = match pressure {
            Pressure::Normal => accent_color(),
            _ => pressure_color(pressure),
        };
        let total: u64 = model.offers.iter().map(|o| o.memory).sum();
        let summary = if model.offers.len() == 1 {
            model.offers[0].title.clone()
        } else {
            format!("{} things SOCode can let go of safely", model.offers.len())
        };
        let review = self.review.clone();
        Some(
            div()
                .id("memory-offer")
                .mx(px(INSET))
                .mb(px(8.))
                .flex_shrink_0()
                .rounded(px(8.))
                .overflow_hidden()
                .bg(tone.opacity(if is_light() { 0.07 } else { 0.09 }))
                .when(pressure != Pressure::Normal, |d| {
                    d.border_1().border_color(tone.opacity(0.4))
                })
                // One line: what can go and how much, then Review.
                .child(
                    div()
                        .min_h(px(38.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .pl(px(12.))
                        .pr(px(6.))
                        .py(px(6.))
                        .text_size(px(12.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .font_features(tabular())
                                        .child(format!("You can free {}", bytes_label(total))),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(content(0.6))
                                        .child(format!("\u{a0}· {summary}")),
                                ),
                        )
                        .when(review.is_none(), |d| {
                            d.child(
                                button(
                                    "memory-review",
                                    "Review",
                                    if pressure == Pressure::Normal {
                                        Button::Soft
                                    } else {
                                        Button::Solid
                                    },
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.review = this.model.as_ref().map(|m| {
                                            m.offers.iter().map(|o| o.id.clone()).collect()
                                        });
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
                .when_some(review, |d, picked| {
                    let chosen = model.offers_total(&picked);
                    d.child(
                        div()
                            .border_t_1()
                            .border_color(content(0.08))
                            .p(px(4.))
                            .children(model.offers.iter().map(|offer| {
                                let on = picked.contains(&offer.id);
                                let id = offer.id.clone();
                                div()
                                    .id(gpui::ElementId::Name(
                                        format!("memory-pick-{:?}", offer.id).into(),
                                    ))
                                    .role(Role::CheckBox)
                                    .aria_toggled(if on {
                                        gpui::Toggled::True
                                    } else {
                                        gpui::Toggled::False
                                    })
                                    .aria_label(SharedString::from(offer.title.clone()))
                                    .min_h(px(40.))
                                    .px(px(8.))
                                    .py(px(4.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(content(0.06)))
                                    .child(
                                        div()
                                            .size(px(16.))
                                            .flex_shrink_0()
                                            .rounded(px(4.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .map(|d| {
                                                if on {
                                                    d.bg(tone).child(icon("check", 11.).text_color(
                                                        if is_light()
                                                            || pressure != Pressure::Normal
                                                        {
                                                            background_base()
                                                        } else {
                                                            gpui::white()
                                                        },
                                                    ))
                                                } else {
                                                    d.border_1().border_color(content(0.3))
                                                }
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(div().truncate().child(offer.title.clone()))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(12.))
                                                    .text_color(content(0.5))
                                                    .child(offer.detail.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_features(tabular())
                                            .text_color(content(0.72))
                                            .child(bytes_label(offer.memory)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(picked) = this.review.as_mut()
                                            && !picked.remove(&id)
                                        {
                                            picked.insert(id.clone());
                                        }
                                        cx.notify();
                                    }))
                            }))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(6.))
                                    .pt(px(6.))
                                    .pb(px(4.))
                                    .px(px(4.))
                                    .child(
                                        button("memory-review-cancel", "Cancel", Button::Ghost)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.review = None;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        button(
                                            "memory-free",
                                            format!("Free {}", bytes_label(chosen)),
                                            Button::Solid,
                                        )
                                        .when(picked.is_empty(), |d| d.opacity(0.4))
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                if this
                                                    .review
                                                    .as_ref()
                                                    .is_some_and(|p| !p.is_empty())
                                                {
                                                    this.free_up(window, cx);
                                                }
                                            }),
                                        ),
                                    ),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    fn sections(&self, model: &Model, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut projects: Vec<&ProjectGroup> = model.projects.iter().collect();
        projects.sort_by_key(|p| {
            self.project_rank
                .get(&p.path)
                .copied()
                .unwrap_or(usize::MAX)
        });
        for project in projects {
            let path = project.path.clone();
            let blocker = project.sleep_blocker.clone();
            let sleep = div()
                .id(gpui::ElementId::Name(format!("memory-sleep-{path}").into()))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Sleep {}", project.name)))
                .tooltip(tip(blocker
                    .clone()
                    .unwrap_or_else(|| "Chats, tabs and drafts stay".into())))
                .map(|d| action_chip(d, blocker.is_some()))
                .child("Sleep")
                .when(blocker.is_none(), |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.sleep_project(path.clone(), window, cx);
                    }))
                });
            out.push(
                div()
                    .child(
                        self.label(
                            Some(crate::project_settings::project_icon(
                                &project.appearance,
                                &project.mark,
                                13.,
                            )),
                            project.name.clone(),
                            project
                                .idle
                                .map(|idle| format!("Idle {}", duration_label(idle))),
                            project.memory,
                            Some(sleep.into_any_element()),
                        ),
                    )
                    .children(self.rows(&project.items, cx))
                    .into_any_element(),
            );
        }
        if !model.other.is_empty() {
            out.push(self.section(None, "Other", &model.other, None, cx));
        }
        if !model.leftovers.is_empty() {
            let pids: Vec<u32> = model
                .leftovers
                .iter()
                .filter_map(|i| match i.id {
                    ItemId::Leftover(pid) => Some(pid),
                    _ => None,
                })
                .collect();
            let end = div()
                .id("memory-end-leftovers")
                .role(Role::Button)
                .aria_label("End all leftovers")
                .map(|d| action_chip(d, false))
                .child("End all")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let pids = pids.clone();
                    for pid in &pids {
                        this.forget(&ItemId::Leftover(*pid));
                    }
                    this.end_leftovers(pids, cx);
                    this.note("Ended the leftovers", cx);
                }));
            out.push(self.section(
                Some(crate::project_settings::project_icon(
                    &socode_core::project_appearance::ProjectAppearance {
                        mascot: Some("ghost".into()),
                        color: Some(0x8b949c),
                        ..Default::default()
                    },
                    "leftovers",
                    13.,
                )),
                "Left behind by a crash",
                &model.leftovers,
                Some(end.into_any_element()),
                cx,
            ));
        }
        if !model.app.is_empty() {
            out.push(self.section(None, "SOCode", &model.app, None, cx));
        }
        if !model.asleep.is_empty() {
            out.push(self.asleep(model, cx));
        }
        // Groups sit edge to edge, split by a hairline rather than by space.
        out.into_iter()
            .enumerate()
            .map(|(index, group)| {
                div()
                    .px(px(4.))
                    .py(px(4.))
                    .when(index > 0, |d| d.border_t_1().border_color(content(0.07)))
                    .child(group)
                    .into_any_element()
            })
            .collect()
    }

    fn section(
        &self,
        mark: Option<AnyElement>,
        title: &'static str,
        items: &[Item],
        action: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .child(self.label(
                mark,
                title.into(),
                None,
                items.iter().map(|i| i.memory).sum(),
                action,
            ))
            .children(self.rows(items, cx))
            .into_any_element()
    }

    fn label(
        &self,
        mark: Option<AnyElement>,
        name: String,
        tag: Option<String>,
        memory: u64,
        action: Option<AnyElement>,
    ) -> AnyElement {
        let has_action = action.is_some();
        div()
            .id(gpui::ElementId::Name(format!("memory-label-{name}").into()))
            .group(LABEL_GROUP)
            .h(px(30.))
            .pl(px(INSET - 4.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(content(0.5))
            .children(mark)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(content(0.72))
                    .child(name),
            )
            .when_some(tag, |d, tag| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(content(0.32))
                        .child(tag),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .relative()
                    .min_w(px(52.))
                    .flex()
                    .justify_end()
                    .font_weight(FontWeight::NORMAL)
                    .font_features(tabular())
                    .child(
                        div()
                            .when(has_action, |d| {
                                d.group_hover(LABEL_GROUP, |s| s.opacity(0.))
                            })
                            .child(bytes_label(memory)),
                    )
                    .when_some(action, |d, action| {
                        d.child(
                            div()
                                .absolute()
                                .right(px(-4.))
                                .top(px(-4.))
                                .opacity(0.)
                                .group_hover(LABEL_GROUP, |s| s.opacity(1.))
                                .child(action),
                        )
                    }),
            )
            .into_any_element()
    }

    fn rows(&self, items: &[Item], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut items: Vec<&Item> = items.iter().collect();
        items.sort_by_key(|item| self.rank.get(&item.id).copied().unwrap_or(usize::MAX));
        items.into_iter().map(|item| self.row(item, cx)).collect()
    }

    fn row(&self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let asking = self.asking.as_ref() == Some(&item.id);
        let dim = self.focus.is_some_and(|k| k != item.kind);
        let lit = self.focus == Some(item.kind);
        let color = item_color(item);
        let id = item.id.clone();
        let revealable = !matches!(item.id, ItemId::App(_) | ItemId::Leftover(_));
        // A dot in the kind's colour, as in the bar above, instead of an icon.
        let mark = div().size(px(DOT)).flex_shrink_0().rounded_full().bg(color);
        let detail: AnyElement = if asking {
            div()
                .text_color(content(0.72))
                .child(
                    item.action
                        .as_ref()
                        .and_then(Action::ask)
                        .unwrap_or_default(),
                )
                .into_any_element()
        } else {
            match &item.detail {
                Detail::Answering { tool } => div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .child(crate::pulse::looping(
                        gpui::ElementId::Name(format!("memory-live-{:?}", item.id).into()),
                        std::time::Duration::from_millis(1600),
                        crate::pulse::Rate::Half,
                        |phase| {
                            let wave = (phase * std::f32::consts::TAU).cos() * 0.5 + 0.5;
                            div()
                                .size(px(6.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(accent_color())
                                .opacity(0.35 + 0.65 * wave)
                        },
                    ))
                    .child(div().truncate().child(match tool {
                        Some((name, _)) => format!("Answering · {name} at "),
                        None => "Answering".into(),
                    }))
                    .when_some(tool.clone(), |d, (_, cpu)| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_color(content(0.72))
                                .child(format!("{} CPU", cpu_label(cpu))),
                        )
                    })
                    .into_any_element(),
                Detail::Ready { idle } => div()
                    .flex()
                    .min_w_0()
                    .child(div().truncate().child(match idle {
                        Some(idle) => format!("Idle {} · ", duration_label(*idle)),
                        None => String::new(),
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(pressure_color(Pressure::Normal))
                            .child(if idle.is_some() { "ready" } else { "Ready" }),
                    )
                    .child(div().truncate().child(" for the next message"))
                    .into_any_element(),
                Detail::Text(text) => div().truncate().child(text.clone()).into_any_element(),
            }
        };
        let trailing: AnyElement = if asking {
            let confirm = id.clone();
            div()
                .flex()
                .flex_shrink_0()
                .gap(px(4.))
                .child(
                    button(format!("{}-cancel", row_key(&id)), "Cancel", Button::Ghost).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.asking = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    button(
                        format!("{}-confirm", row_key(&id)),
                        item.action.as_ref().map_or("OK", Action::label),
                        Button::Solid,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.act(confirm.clone(), true, window, cx);
                    })),
                )
                .into_any_element()
        } else {
            let action = item.action.clone();
            let act_id = id.clone();
            div()
                .relative()
                .min_w(px(64.))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child(
                    div()
                        .text_color(content(0.72))
                        .font_features(tabular())
                        .when(action.is_some(), |d| {
                            d.group_hover(ROW_GROUP, |s| s.opacity(0.))
                        })
                        .child(bytes_label(item.memory)),
                )
                .when_some(action, |d, action| {
                    let label = action.label();
                    let chip = div()
                        .id(gpui::ElementId::Name(
                            format!("{}-act", row_key(&act_id)).into(),
                        ))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("{label} {}", item.title)))
                        .map(|d| action_chip(d, false))
                        .when_some(action.tip(), |d, text| d.tooltip(tip(text)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.act(act_id.clone(), false, window, cx);
                        }));
                    d.child(
                        div()
                            .absolute()
                            .right(px(-2.))
                            .top(px(-4.))
                            .opacity(0.)
                            .group_hover(ROW_GROUP, |s| s.opacity(1.))
                            .child(chip),
                    )
                })
                .into_any_element()
        };
        let reveal = id.clone();
        let selector = row_key(&id);
        div()
            .id(gpui::ElementId::Name(row_key(&id)))
            .debug_selector(move || selector.to_string())
            .group(ROW_GROUP)
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{}, {}",
                item.title,
                bytes_label(item.memory)
            )))
            .relative()
            .min_h(px(40.))
            .pl(px(INSET))
            .pr(px(10.))
            .py(px(5.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .hover(|s| s.bg(content(0.06)))
            .when(asking, |d| d.bg(content(0.06)))
            .when(lit, |d| d.bg(kind_color(item.kind).opacity(0.07)))
            .when(dim, |d| d.opacity(0.35))
            .when(revealable && !asking, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send(MemoryEvent::Reveal(reveal.clone()), window, cx);
                        this.close(window, cx);
                    }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // The dot sits on the title's line; the detail lines up
                    // under the title, not under the dot.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(DOT_GAP))
                            .child(mark)
                            .child(div().min_w_0().truncate().child(item.title.clone())),
                    )
                    .child(
                        div()
                            .mt(px(1.))
                            .pl(px(DOT + DOT_GAP))
                            .text_size(px(12.))
                            .text_color(content(0.5))
                            .overflow_hidden()
                            .child(detail),
                    ),
            )
            .child(trailing)
            .into_any_element()
    }

    fn asleep(&self, model: &Model, cx: &mut Context<Self>) -> AnyElement {
        div()
            .pl(px(INSET - 4.))
            .pr(px(10.))
            .py(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(6.))
            .text_size(px(12.))
            .text_color(content(0.5))
            .child("Asleep, using nothing")
            .children(model.asleep.iter().map(|project| {
                let path = project.path.clone();
                div()
                    .id(gpui::ElementId::Name(
                        format!("memory-wake-{}", project.path).into(),
                    ))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Wake {}", project.name)))
                    .tooltip(tip(format!("Wake {}", project.name)))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(4.))
                    .py(px(2.))
                    .mx(px(-4.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_color(content(0.72))
                    .hover(|s| s.bg(content(0.06)).text_color(content(1.)))
                    .child(
                        div()
                            .opacity(0.6)
                            .child(crate::project_settings::project_icon(
                                &project.appearance,
                                &project.mark,
                                11.,
                            )),
                    )
                    .child(project.name.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send(MemoryEvent::Wake(path.clone()), window, cx);
                        this.refresh_soon(cx);
                    }))
            }))
            .into_any_element()
    }

    fn foot(&self, cx: &mut Context<Self>) -> AnyElement {
        let link = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(label)
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_color(content(0.6))
                .hover(|s| s.bg(content(0.06)).text_color(content(1.)))
                .child(label)
                .child(icon("chevron-right", 12.).text_color(content(0.32)))
        };
        div()
            .h(px(40.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(INSET - 8.))
            .pr(px(6.))
            .border_t_1()
            .border_color(content(0.08))
            .text_size(px(12.5))
            .child(link("memory-processes", "All processes").on_click(
                cx.listener(|this, _, window, cx| this.show_page(Page::Processes, window, cx)),
            ))
            .child(link("memory-disk", "Disk usage").on_click(
                cx.listener(|this, _, window, cx| this.show_page(Page::Disk, window, cx)),
            ))
            .when_some(self.note.clone(), |d, note| {
                d.child(
                    div()
                        .id("memory-note")
                        .role(Role::Status)
                        .ml_auto()
                        .pr(px(8.))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(pressure_color(Pressure::Normal))
                        .child(icon("check", 12.).text_color(pressure_color(Pressure::Normal)))
                        .child(div().truncate().child(note)),
                )
            })
            .into_any_element()
    }

    fn menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let entry = |id: &'static str, label: &'static str, path: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::MenuItem)
                .aria_label(label)
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(content(0.08)))
                .child(icon(path, 14.).text_color(content(0.5)))
                .child(label)
        };
        div()
            .id("memory-menu")
            .role(Role::Menu)
            .absolute()
            .top(px(40.))
            .right(px(10.))
            .w(px(228.))
            .p(px(4.))
            .rounded(px(10.))
            .bg(floating_fill())
            .border_1()
            .border_color(content(0.1))
            .shadow(crate::popover::shadow())
            .occlude()
            .child(
                entry("memory-stop-idle", "Stop idle agents", "power-service").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.menu = false;
                        this.stop_idle_agents(cx);
                    }),
                ),
            )
            .child(
                entry("memory-sleep-others", "Sleep other projects", "moon").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.menu = false;
                        this.send(MemoryEvent::SleepOthers, window, cx);
                        this.refresh_soon(cx);
                    },
                )),
            )
            .child(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(content(0.08)))
            .child(
                entry("memory-performance", "Performance settings", "sliders").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.menu = false;
                        this.send(MemoryEvent::OpenPerformance, window, cx);
                        this.close(window, cx);
                    }),
                ),
            )
            .into_any_element()
    }

    // ---- All processes ----

    fn processes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.trim().to_lowercase();
        let mut rows: Vec<model::ProcRow> = self
            .model
            .as_ref()
            .map(|m| m.processes.clone())
            .unwrap_or_default();
        rows.retain(|row| {
            query.is_empty()
                || row.name.to_lowercase().contains(&query)
                || row.place.to_lowercase().contains(&query)
                || row.pid.to_string().contains(&query)
        });
        if self.sort_cpu {
            rows.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(a.pid.cmp(&b.pid)));
        }
        let count = rows.len();
        let sort = |id: &'static str, label: &'static str, on: bool, width: f32| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Sort by {label}")))
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .w(px(width))
                .flex()
                .justify_end()
                .cursor_pointer()
                .text_color(content(if on { 1. } else { 0.5 }))
                .hover(|s| s.text_color(content(1.)))
                .child(label)
        };
        let query_text = self.query.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.head("All processes", true, cx))
            .child(
                div()
                    .mx(px(10.))
                    .mt(px(2.))
                    .mb(px(4.))
                    .h(px(30.))
                    .flex_shrink_0()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(8.))
                    .bg(content(0.045))
                    .border_1()
                    .border_color(content(0.08))
                    .child(icon("search", 12.).text_color(content(0.35)))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(
                div()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.5))
                    .child(div().flex_1().child(format!(
                        "{count} process{}",
                        if count == 1 { "" } else { "es" }
                    )))
                    .child(sort("memory-sort-cpu", "CPU", self.sort_cpu, 56.).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.sort_cpu = true;
                            cx.notify();
                        }),
                    ))
                    .child(
                        sort("memory-sort-mem", "Memory", !self.sort_cpu, 64.).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.sort_cpu = false;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("memory-process-list")
                    .role(Role::List)
                    .aria_label("Processes")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(4.))
                    .pb(px(8.))
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div()
                                .py(px(24.))
                                .text_center()
                                .text_size(px(12.))
                                .text_color(content(0.5))
                                .child(format!("No process matches “{query_text}”.")),
                        )
                    })
                    .children(rows.into_iter().map(|row| {
                        div()
                            .id(gpui::ElementId::Name(
                                format!("memory-proc-{}", row.pid).into(),
                            ))
                            .role(Role::ListItem)
                            .min_h(px(40.))
                            .px(px(10.))
                            .py(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .rounded(px(8.))
                            .hover(|s| s.bg(content(0.06)))
                            .child(
                                div()
                                    .size(px(7.))
                                    .mx(px(3.))
                                    .flex_shrink_0()
                                    .rounded(px(2.))
                                    .bg(kind_color(row.kind)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(row.name.clone()))
                                    .child(
                                        div()
                                            .mt(px(1.))
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(content(0.5))
                                            .child(format!("{} · {}", row.place, row.pid)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(56.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .text_color(content(if row.cpu >= 50. { 1. } else { 0.5 }))
                                    .child(cpu_label(row.cpu)),
                            )
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .text_color(content(0.72))
                                    .child(bytes_label(row.memory)),
                            )
                    })),
            )
            .into_any_element()
    }

    // ---- Disk usage ----

    fn disk(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let refresh = (self.disk.report.is_some() && !self.disk.scanning()).then(|| {
            self.icon_button("memory-disk-again", "Measure again", "refresh-cw")
                .on_click(cx.listener(|this, _, _, cx| this.scan_disk(cx)))
        });
        let content_el: AnyElement = if self.disk.scanning() {
            self.disk_progress(cx)
        } else if let Some(report) = self.disk.report.clone() {
            self.disk_report(&report, cx)
        } else {
            self.disk_intro(cx)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.head("Disk usage", true, cx).children(refresh))
            .child(
                div()
                    .id("memory-disk-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content_el),
            )
            .child(self.foot_note_only())
            .into_any_element()
    }

    fn foot_note_only(&self) -> AnyElement {
        div()
            .when_some(self.note.clone(), |d, note| {
                d.h(px(36.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .border_t_1()
                    .border_color(content(0.08))
                    .text_size(px(12.))
                    .text_color(pressure_color(Pressure::Normal))
                    .child(icon("check", 12.).text_color(pressure_color(Pressure::Normal)))
                    .child(div().truncate().child(note))
            })
            .into_any_element()
    }

    fn disk_intro(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .px(px(16.))
            .py(px(18.))
            .child(
                div()
                    .size(px(40.))
                    .rounded(px(10.))
                    .bg(accent_color().opacity(0.13))
                    .flex()
                    .items_center()
                    .justify_center()
                    .mb(px(14.))
                    .child(icon("hard-drive", 18.).text_color(accent_color())),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child("What SOCode keeps on disk"))
            .child(
                div()
                    .mt(px(4.))
                    .mb(px(14.))
                    .text_color(content(0.5))
                    .child(
                        "Build output, worktrees you have merged, and SOCode’s own caches. It takes a minute and runs in the background.",
                    ),
            )
            .child(
                button("memory-measure", "Measure", Button::Solid)
                    .on_click(cx.listener(|this, _, _, cx| this.scan_disk(cx))),
            )
            .into_any_element()
    }

    fn disk_progress(&self, cx: &mut Context<Self>) -> AnyElement {
        let progress = self.disk.progress.clone();
        let fraction = progress
            .as_ref()
            .filter(|p| p.total > 0)
            .map_or(0.03, |p| (p.done as f32 / p.total as f32).clamp(0.03, 1.));
        let line = progress.map_or_else(String::new, |p| {
            if p.total > 0 {
                format!(
                    "{} · {} of {}",
                    p.current,
                    (p.done + 1).min(p.total),
                    p.total
                )
            } else {
                p.current
            }
        });
        div()
            .px(px(16.))
            .py(px(18.))
            .child(
                div()
                    .size(px(40.))
                    .rounded(px(10.))
                    .bg(accent_color().opacity(0.13))
                    .flex()
                    .items_center()
                    .justify_center()
                    .mb(px(14.))
                    .child(icon("hard-drive", 18.).text_color(accent_color())),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Measuring…"))
            .child(
                div()
                    .mt(px(12.))
                    .mb(px(8.))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(content(0.08))
                    .overflow_hidden()
                    .child(div().h_full().w(relative(fraction)).bg(accent_color())),
            )
            .child(
                div()
                    .id("memory-disk-progress")
                    .role(Role::Status)
                    .mb(px(12.))
                    .truncate()
                    .text_size(px(12.))
                    .text_color(content(0.5))
                    .child(line),
            )
            .child(
                button("memory-measure-cancel", "Cancel", Button::Soft)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_disk_scan(cx))),
            )
            .into_any_element()
    }

    fn disk_report(&self, report: &disk_usage::Report, cx: &mut Context<Self>) -> AnyElement {
        let groups = [
            (disk_usage::Group::BuildOutput, "Build output", Kind::Code),
            (disk_usage::Group::Worktrees, "Worktrees", Kind::Terminals),
            (disk_usage::Group::SOCode, "SOCode", Kind::Simulator),
        ];
        let total = report.total().max(1);
        let (number, unit) = bytes_parts(report.freeable());
        let age = std::time::Duration::from_millis(
            socode_core::time::now_ms().saturating_sub(report.scanned_at_ms),
        );
        let measured = if age.as_secs() < 60 {
            "just now".to_owned()
        } else {
            format!("{} ago", duration_label(age))
        };
        div()
            .pb(px(10.))
            .child(
                div()
                    .px(px(14.))
                    .pt(px(2.))
                    .pb(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .child(
                                        div()
                                            .text_size(px(26.))
                                            .line_height(px(30.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(number),
                                    )
                                    .child(
                                        div()
                                            .ml(px(3.))
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(content(0.5))
                                            .child(unit),
                                    ),
                            )
                            .child(div().text_size(px(12.)).text_color(content(0.5)).child(
                                format!(
                                    "can be freed · {} measured {}",
                                    bytes_label(report.total()),
                                    measured
                                ),
                            )),
                    )
                    .child(
                        div()
                            .mt(px(12.))
                            .h(px(6.))
                            .flex()
                            .gap(px(2.))
                            .rounded(px(3.))
                            .overflow_hidden()
                            .bg(content(0.07))
                            .children(groups.iter().map(|(group, _, kind)| {
                                let size: u64 = report
                                    .targets
                                    .iter()
                                    .filter(|t| t.group == *group)
                                    .filter_map(|t| t.size)
                                    .sum();
                                div()
                                    .h_full()
                                    .w(relative(size as f32 / total as f32))
                                    .bg(kind_color(*kind))
                            })),
                    ),
            )
            .when_some(self.disk.error.clone(), |d, error| {
                d.child(
                    div()
                        .id("memory-disk-error")
                        .role(Role::Alert)
                        .mx(px(14.))
                        .mb(px(6.))
                        .text_size(px(12.))
                        .text_color(pressure_color(Pressure::Critical))
                        .child(error),
                )
            })
            .children(groups.iter().filter_map(|(group, title, kind)| {
                let targets: Vec<&disk_usage::Target> = report
                    .targets
                    .iter()
                    .filter(|t| t.group == *group)
                    .collect();
                if targets.is_empty() {
                    return None;
                }
                let size: u64 = targets.iter().filter_map(|t| t.size).sum();
                Some(
                    div()
                        .px(px(4.))
                        .pt(px(6.))
                        .child(self.label(
                            Some(dot(kind_color(*kind))),
                            (*title).into(),
                            None,
                            size,
                            None,
                        ))
                        .children(targets.into_iter().map(|t| self.disk_row(t, *kind, cx))),
                )
            }))
            .into_any_element()
    }

    fn disk_row(
        &self,
        target: &disk_usage::Target,
        kind: Kind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let asking = self.disk.asking.as_deref() == Some(target.id.as_str());
        let busy = self.disk.busy.as_deref() == Some(target.id.as_str());
        let color = kind_color(kind);
        let glyph = match target.action {
            Some(disk_usage::Action::RemoveWorktree { .. }) => "git-branch",
            Some(disk_usage::Action::CargoClean { .. } | disk_usage::Action::Remove { .. }) => {
                "package"
            }
            Some(disk_usage::Action::Reveal { .. }) => "smart-phone",
            Some(disk_usage::Action::ClearCache { .. }) => "globe",
            None => "database",
        };
        let label = target.action.as_ref().map(|action| match action {
            disk_usage::Action::CargoClean { .. } => "Clean",
            disk_usage::Action::Remove { .. } | disk_usage::Action::RemoveWorktree { .. } => {
                "Remove"
            }
            disk_usage::Action::ClearCache { .. } => "Clear",
            disk_usage::Action::Reveal { .. } => "Show",
        });
        let id = target.id.clone();
        let detail: SharedString = if asking {
            match target.action {
                Some(disk_usage::Action::RemoveWorktree { .. }) => {
                    "Removes its folder. The branch stays.".into()
                }
                _ => format!("Frees {}.", target.size.map_or("—".into(), bytes_label)).into(),
            }
        } else {
            target.detail.clone().into()
        };
        let key = format!("memory-disk-{}", target.id);
        let trailing: AnyElement = if busy {
            crate::right_panel::spinner(SharedString::from(format!("{key}-busy")), "loader", 14.)
        } else if asking {
            let confirm = id.clone();
            div()
                .flex()
                .flex_shrink_0()
                .gap(px(4.))
                .child(
                    button(format!("{key}-cancel"), "Cancel", Button::Ghost).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.disk.asking = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button(
                        format!("{key}-confirm"),
                        label.unwrap_or("OK"),
                        Button::Solid,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.disk_act(confirm.clone(), true, window, cx)
                    })),
                )
                .into_any_element()
        } else {
            div()
                .relative()
                .min_w(px(64.))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child(
                    div()
                        .text_color(content(if label.is_some() { 0.72 } else { 0.45 }))
                        .when(label.is_some(), |d| {
                            d.group_hover(ROW_GROUP, |s| s.opacity(0.))
                        })
                        .child(target.size.map_or_else(|| "—".to_owned(), bytes_label)),
                )
                .when_some(label, |d, label| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(-2.))
                            .top(px(-4.))
                            .opacity(0.)
                            .group_hover(ROW_GROUP, |s| s.opacity(1.))
                            .child(
                                div()
                                    .id(gpui::ElementId::Name(format!("{key}-act").into()))
                                    .role(Role::Button)
                                    .aria_label(SharedString::from(format!(
                                        "{label} {}",
                                        target.name
                                    )))
                                    .map(|d| action_chip(d, false))
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.disk_act(id.clone(), false, window, cx)
                                    })),
                            ),
                    )
                })
                .into_any_element()
        };
        div()
            .id(gpui::ElementId::Name(key.into()))
            .group(ROW_GROUP)
            .role(Role::ListItem)
            .relative()
            .min_h(px(44.))
            .pl(px(6.))
            .pr(px(10.))
            .py(px(5.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .hover(|s| s.bg(content(0.06)))
            .when(asking, |d| d.bg(content(0.06)))
            .child(
                div()
                    .size(px(30.))
                    .flex_shrink_0()
                    .rounded(px(7.))
                    .bg(color.opacity(if is_light() { 0.11 } else { 0.14 }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, 14.).text_color(color)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(target.name.clone()))
                    .child(
                        div()
                            .mt(px(1.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(content(if asking { 0.72 } else { 0.5 }))
                            .child(detail),
                    ),
            )
            .child(trailing)
            .into_any_element()
    }
}

/// A small square in a colour, marking a kind in the disk report.
fn dot(color: Hsla) -> AnyElement {
    div()
        .size(px(8.))
        .flex_shrink_0()
        .rounded(px(2.5))
        .bg(color)
        .into_any_element()
}

/// The chip a row's action shows over its figure.
fn action_chip(d: gpui::Stateful<gpui::Div>, disabled: bool) -> gpui::Stateful<gpui::Div> {
    d.h(px(24.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .map(|d| {
            if disabled {
                d.bg(content(0.05)).text_color(content(0.32))
            } else {
                d.cursor_pointer()
                    .bg(content(0.1))
                    .text_color(content(1.))
                    .hover(|s| s.bg(content(0.15)))
            }
        })
}
