//! Layout: where each app goes and what the window shows. The row under the
//! pointer is marked in the picture on the right.
use super::super::OnboardingView;
use super::super::controls::*;
use super::super::model::Layout;
use super::preview::app_glyph;
use crate::settings::widgets::switch_control;
use crate::settings::{SIDEBAR_APPS, SidebarPlace};
use crate::theme::*;
use gpui::{
    AnyElement, Context, Div, FontWeight, Role, SharedString, Stateful, div, prelude::*, px,
};

/// The places an app can go, as the table's columns.
const PLACES: [(SidebarPlace, &str); 3] = [
    (SidebarPlace::Top, "Sidebar"),
    (SidebarPlace::Projects, "Each project"),
    (SidebarPlace::Menu, "More menu"),
];
const NAMES: f32 = 146.;

/// A part of the window that is on or off.
type Part = (&'static str, &'static str, fn(&mut Layout) -> &mut bool);

const PARTS: [Part; 4] = [
    ("search", "Search field", |l| &mut l.search),
    ("chats", "Chats", |l| &mut l.chats),
    ("activity", "Working agents", |l| &mut l.activity),
    ("compact", "Compact sessions", |l| &mut l.compact),
];

/// A part with two named states: off, then on.
type Choice = (Part, &'static str, [&'static str; 2]);

const MONOS: Choice = (
    ("monos", "Monos", |l| &mut l.monos),
    "Long-term project agents",
    ["Hide", "Show"],
);
const WINDOW: [Choice; 2] = [
    (
        ("tools", "Project tools", |l| &mut l.tool_bar),
        "",
        ["Title bar", "Right edge"],
    ),
    (
        ("prompts", "Your prompts", |l| &mut l.wide_prompts),
        "",
        ["Bubbles", "Full width"],
    ),
];

impl OnboardingView {
    /// A row whose part the picture marks while the pointer is on it.
    fn pointing(&self, part: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!("onboard-part-{part}")))
            .debug_selector(move || format!("onboard-part-{part}"))
            .rounded(px(8.))
            .hover(|s| s.bg(hover()))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hovered = Some(part);
                } else if this.hovered == Some(part) {
                    this.hovered = None;
                }
                cx.notify();
            }))
    }

    fn app_row(
        &self,
        &(app, name, glyph, project): &(&'static str, &'static str, &'static str, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = self.draft.place(app);
        self.pointing(app, cx)
            .h(px(34.))
            .flex()
            .items_center()
            .child(
                div()
                    .w(px(NAMES))
                    .pl(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(icon(app_glyph(app, glyph), 16.).text_color(second()))
                    .child(name),
            )
            .children(PLACES.map(|(to, column)| {
                let cell = div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center();
                if to == SidebarPlace::Projects && !project {
                    return cell
                        .id(SharedString::from(format!("onboard-place-{app}-none")))
                        .text_color(third())
                        .tooltip(tip(format!("{name} are not tied to one project")))
                        .child("–");
                }
                let on = place == to;
                let selector = format!("onboard-place-{app}-{}", to.id());
                cell.id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .role(Role::RadioButton)
                    .aria_label(format!("{name}: {column}"))
                    .aria_selected(on)
                    .cursor_pointer()
                    .child(div().size(px(16.)).rounded_full().map(|d| {
                        if on {
                            d.border_5().border_color(content(1.))
                        } else {
                            d.border_1().border_color(content(0.32))
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.set_place(app, to);
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    fn part_row(&self, (id, name, part): Part, cx: &mut Context<Self>) -> AnyElement {
        let mut layout = self.draft.layout;
        let on = *part(&mut layout);
        let weak = cx.weak_entity();
        self.pointing(id, cx)
            .w(gpui::relative(0.5))
            .h(px(34.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .child(name)
            .child(switch_control(
                SharedString::from(format!("onboard-switch-{id}")),
                format!("onboard-switch-{id}"),
                name,
                on,
                false,
                move |on, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        *part(&mut this.draft.layout) = on;
                        cx.notify();
                    });
                },
            ))
            .into_any_element()
    }

    fn choice_row(
        &self,
        ((id, name, part), about, [off, on]): Choice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut layout = self.draft.layout;
        let value = if *part(&mut layout) { "on" } else { "off" };
        let weak = cx.weak_entity();
        self.pointing(id, cx)
            .h(px(if about.is_empty() { 40. } else { 52. }))
            .pl(px(12.))
            .pr(px(6.))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .when(!about.is_empty(), |d| d.child(small(about))),
            )
            .child(
                segments(
                    id,
                    name,
                    value,
                    &[("off", off.into(), None), ("on", on.into(), None)],
                    25.,
                    move |value, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            *part(&mut this.draft.layout) = value == "on";
                            cx.notify();
                        });
                    },
                )
                .w(px(206.))
                .p(px(2.))
                .text_size(px(12.)),
            )
            .into_any_element()
    }

    pub(in crate::onboarding) fn layout_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let title = |text: &'static str| {
            div()
                .mt(px(20.))
                .mb(px(6.))
                .px(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(text)
        };
        let columns = div()
            .mt(px(18.))
            .h(px(26.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .text_color(third())
            .child(
                div()
                    .w(px(NAMES))
                    .pl(px(12.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(1.))
                    .child("Apps"),
            )
            .children(PLACES.map(|(_, name)| div().flex_1().text_center().child(name)));
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .id("onboard-layout")
                    .w(px(432.))
                    .flex_shrink_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(24.))
                    .pt(px(40.))
                    .pb(px(20.))
                    .child(
                        heading("Layout", "Point at a row to find it in the preview.").px(px(12.)),
                    )
                    .child(columns)
                    .children(SIDEBAR_APPS.iter().map(|app| self.app_row(app, cx)))
                    .child(title("Show in the sidebar"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .children(PARTS.map(|part| self.part_row(part, cx))),
                    )
                    .child(self.choice_row(MONOS, cx))
                    .child(title("Window"))
                    .children(WINDOW.map(|choice| self.choice_row(choice, cx))),
            )
            .child(self.stage())
            .into_any_element()
    }
}
