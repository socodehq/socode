//! The onboarding's building blocks: check boxes, segments, menus, buttons
//! and cards, drawn in the inks the pages share.
use crate::theme::*;
use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, Role, SharedString, Stateful, Window, div,
    prelude::*, px,
};

/// Text that explains; `content(1.)` is what it explains.
pub(super) fn second() -> Hsla {
    content(0.68)
}
/// Text that can be missed.
pub(super) fn third() -> Hsla {
    content(0.56)
}
pub(super) fn line() -> Hsla {
    content(0.09)
}
pub(super) fn fill() -> Hsla {
    content(0.08)
}
pub(super) fn hover() -> Hsla {
    content(0.05)
}
/// The green of a finished check, as the dialogs use it.
pub(super) fn ok_color() -> Hsla {
    gpui::rgb(if light() { 0x1a7f45 } else { 0x5fce8e }).into()
}
/// The orange of a warning.
pub(super) fn warn_color() -> Hsla {
    gpui::rgb(if light() { 0x9a5b00 } else { 0xf0b35a }).into()
}
fn light() -> bool {
    background_base().l > 0.5
}

/// The colours of the picked theme, drawn opaque: the card floats over the
/// app, whose own panes may be glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Paint {
    pub surface: Hsla,
    pub panel: Hsla,
    pub solid: Hsla,
}

impl Paint {
    pub(super) fn of(theme: &str, light: bool) -> Self {
        let palette = (crate::settings::theme_options().into_iter())
            .find(|(id, ..)| id == theme)
            .map(|(_, _, dark, pale)| if light { pale } else { dark });
        match palette {
            Some(p) => Self {
                surface: gpui::rgb(p.surface).into(),
                panel: gpui::rgb(p.panel).into(),
                solid: gpui::rgb(p.solid).into(),
            },
            None => Self {
                surface: background_base(),
                panel: background_base(),
                solid: background_base(),
            },
        }
    }
}

/// The page's title and the line under it.
pub(super) fn heading(title: impl Into<SharedString>, lead: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .child(
            div()
                .text_size(px(24.))
                .line_height(px(30.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(content(1.))
                .child(title.into()),
        )
        .child(
            div()
                .mt(px(6.))
                .text_size(px(13.5))
                .line_height(px(20.))
                .text_color(second())
                .child(lead.into()),
        )
}

/// A section's title inside a page.
pub(super) fn section(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// The quiet name over a group of rows.
pub(super) fn group_name(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(12.))
        .pt(px(14.))
        .pb(px(5.))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(third())
        .child(text.into())
}

/// A small explaining line.
pub(super) fn small(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(third())
        .child(text.into())
}

/// A name with a small line under it, both on one line each.
pub(super) fn named(name: impl Into<SharedString>, sub: impl Into<SharedString>) -> Div {
    let sub: SharedString = sub.into();
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(name.into()),
        )
        .when(!sub.is_empty(), |d| d.child(small(sub).truncate()))
}

/// A hairline card holding rows.
pub(super) fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(line())
}

/// A pointer row of a list, stronger when it is the one shown.
pub(super) fn list_row(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .h(px(40.))
        .px(px(12.))
        .rounded(px(9.))
        .flex()
        .items_center()
        .gap(px(11.))
        .cursor_pointer()
        .map(|d| {
            if on {
                d.bg(fill())
            } else {
                d.hover(|s| s.bg(hover()))
            }
        })
}

/// A check box's three states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tick {
    Off,
    Some,
    On,
}

impl From<bool> for Tick {
    fn from(on: bool) -> Self {
        if on { Tick::On } else { Tick::Off }
    }
}

/// A 16px check box.
pub(super) fn check(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    state: impl Into<Tick>,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let state = state.into();
    let id: SharedString = id.into();
    let selector = id.to_string();
    let mut ink = background_base();
    ink.a = 1.;
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(Role::CheckBox)
        .aria_label(label.into())
        .aria_toggled(match state {
            Tick::Off => gpui::Toggled::False,
            Tick::Some => gpui::Toggled::Mixed,
            Tick::On => gpui::Toggled::True,
        })
        .size(px(16.))
        .flex_shrink_0()
        .rounded(px(5.))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .map(|d| match state {
            Tick::Off => d
                .border_color(content(0.38))
                .hover(|s| s.border_color(second())),
            _ => d.border_color(content(1.)).bg(content(1.)),
        })
        .when(state == Tick::On, |d| {
            d.child(icon("check", 11.).text_color(ink))
        })
        .when(state == Tick::Some, |d| {
            d.child(div().w(px(8.)).h(px(2.)).rounded(px(1.)).bg(ink))
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            toggle(window, cx)
        })
        .into_any_element()
}

/// The tick of something saved already: it stays, so it cannot be cleared.
pub(super) fn kept() -> Div {
    div()
        .size(px(16.))
        .flex_shrink_0()
        .rounded(px(5.))
        .bg(content(0.3))
        .flex()
        .items_center()
        .justify_center()
        .child(icon("check", 11.).text_color(background_base()))
}

/// Equal segments, one of them picked. Selectors are `{id}-{option}`.
pub(super) fn segments(
    id: &'static str,
    label: &'static str,
    value: &str,
    options: &[(&'static str, SharedString, Option<&'static str>)],
    height: f32,
    change: impl Fn(&'static str, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let change = std::rc::Rc::new(change);
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(label)
        .flex()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(10.))
        .bg(fill())
        .children(options.iter().map(|(option, text, glyph)| {
            let (option, glyph) = (*option, *glyph);
            let on = value == option;
            let change = change.clone();
            let selector = format!("{id}-{option}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .role(Role::RadioButton)
                .aria_label(text.clone())
                .aria_selected(on)
                .flex_1()
                .min_w_0()
                .h(px(height))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .whitespace_nowrap()
                .cursor_pointer()
                .map(|d| {
                    if on {
                        d.bg(content(0.13)).text_color(content(1.))
                    } else {
                        d.text_color(second()).hover(|s| s.text_color(content(1.)))
                    }
                })
                .when_some(glyph, |d, glyph| {
                    d.child(icon(glyph, 15.).text_color(content(if on { 1. } else { 0.68 })))
                })
                .child(text.clone())
                .on_click(move |_, window, cx| change(option, window, cx))
        }))
}

/// How a button of the pages looks.
#[derive(Clone, Copy)]
pub(super) enum Look {
    /// Text alone, washed under the pointer.
    Quiet,
    Filled,
    Primary,
    /// Text and fill of one color. Hover is set once, so a button must not
    /// add its own.
    Tinted(Hsla),
}

/// A page's button; `id` is its selector too.
pub(super) fn button(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    look: Look,
    height: f32,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let text: SharedString = text.into();
    let selector = id.to_string();
    let mut ink = background_base();
    ink.a = 1.;
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(text.clone())
        .flex_shrink_0()
        .h(px(height))
        .px(px(if height > 32. { 14. } else { 12. }))
        .rounded(px(if height > 32. { 9. } else { 8. }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .whitespace_nowrap()
        .when(height < 34., |d| d.text_size(px(12.)))
        .cursor_pointer()
        .map(|d| match look {
            Look::Quiet => d
                .text_color(second())
                .hover(|s| s.bg(hover()).text_color(content(1.))),
            Look::Filled => d
                .bg(fill())
                .text_color(content(1.))
                .hover(|s| s.bg(content(0.13))),
            Look::Primary => d
                .bg(content(1.))
                .text_color(ink)
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|s| s.bg(content(0.86))),
            Look::Tinted(tint) => d
                .bg(tint.opacity(0.13))
                .text_color(tint)
                .hover(move |s| s.bg(tint.opacity(0.21))),
        })
        .child(text)
}

/// A bundled file icon (`material-icons.json`'s key), drawn in color, or a
/// folder without one.
pub(super) fn tech(key: Option<&String>, side: f32) -> AnyElement {
    match key {
        Some(key) => gpui::img(format!("mi/{key}.svg"))
            .size(px(side))
            .flex_shrink_0()
            .into_any_element(),
        None => icon("folder", side).into_any_element(),
    }
}

/// An agent's mark on its own colours.
pub(super) fn agent_tile(id: &str, side: f32) -> Div {
    let tile = div()
        .size(px(side))
        .flex_shrink_0()
        .rounded(px(side * 0.27))
        .flex()
        .items_center()
        .justify_center();
    match provider_tile(id) {
        Some((top, bottom)) => tile.bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(top, 0.),
            gpui::linear_color_stop(bottom, 1.),
        )),
        None => tile.bg(content(0.1)),
    }
    .child(provider_glyph(id, side * 0.58))
}

/// A service's mark on a quiet tile.
pub(super) fn service_tile(id: &str, side: f32) -> Div {
    let (path, color) = match id {
        "linear" => ("inbox-linear", content(0.85)),
        "jira" => ("inbox-jira", gpui::rgb(0x2684ff).into()),
        "monday" => ("inbox-monday", gpui::rgb(0xff3d57).into()),
        "gitlab" => ("inbox-gitlab", gpui::rgb(0xfc6d26).into()),
        "azuredevops" => ("inbox-azuredevops", gpui::rgb(0x2f8fe0).into()),
        _ => ("inbox-github", content(0.85)),
    };
    div()
        .size(px(side))
        .flex_shrink_0()
        .rounded(px(side * 0.27))
        .bg(fill())
        .flex()
        .items_center()
        .justify_center()
        .child(icon(path, side * 0.6).text_color(color))
}

/// A one-line text field's frame.
pub(super) fn field(input: &gpui::Entity<crate::input::Input>, height: f32) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(height))
        .px(px(11.))
        .rounded(px(8.))
        .bg(fill())
        .flex()
        .items_center()
        .child(div().flex_1().min_w_0().child(input.clone()))
}
