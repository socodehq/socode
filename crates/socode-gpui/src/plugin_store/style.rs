//! The Plugins screen's look: its colours, its artwork and the few controls
//! it draws its own way (docs/native/plugins/marketplace.md §9).

use gpui::{
    AnyElement, Div, ElementId, FontWeight, Hsla, Img, ObjectFit, Role, SharedString, Stateful,
    Svg, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba,
};
use socode_core::plugins::socode_plugins::capabilities::Kind;
use socode_core::plugins::socode_plugins::catalog::Risk;
use socode_core::plugins::socode_plugins::catalog::risk::SENSITIVE;

use crate::settings::Preferences;
use crate::theme::{self, tip};

/// The screen's colours. On a neutral theme they are the store's; a theme
/// with a colour of its own keeps it here too. The artwork behind the title
/// is drawn on neutral themes and the one SOCode comes with.
#[derive(Clone, Copy)]
pub(super) struct Ink {
    pub light: bool,
    pub art: bool,
    pub page: Hsla,
    pub card: Hsla,
    pub raised: Hsla,
    pub line: Hsla,
    pub edge: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub solid: Hsla,
    pub on_solid: Hsla,
    pub accent: Hsla,
    pub amber: Hsla,
    pub orange: Hsla,
    pub red: Hsla,
    pub green: Hsla,
}

impl Ink {
    pub(super) fn now() -> Self {
        let light = theme::is_light();
        let base = theme::background_base();
        let status =
            |dark: u32, bright: u32| -> Hsla { rgb(if light { bright } else { dark }).into() };
        let (amber, orange, red, green) = (
            status(0xf0b649, 0x8f5f00),
            status(0xf59057, 0xb04d0e),
            status(0xf58383, 0xc02f2f),
            status(0x4fd69c, 0x0f7a55),
        );
        let neutral = base.to_rgb();
        let spread =
            neutral.r.max(neutral.g).max(neutral.b) - neutral.r.min(neutral.g).min(neutral.b);
        if spread > 0.02 {
            return Self {
                light,
                art: own_tint(base),
                page: base,
                card: theme::opaque_ink(0.03),
                raised: theme::opaque_ink(0.08),
                line: theme::content(0.08),
                edge: theme::content(0.14),
                text: theme::content(1.),
                muted: theme::content(0.7),
                faint: theme::content(0.52),
                solid: theme::content(1.),
                on_solid: base,
                accent: theme::accent_color(),
                amber,
                orange,
                red,
                green,
            };
        }
        let pick =
            |dark: u32, bright: u32| -> Hsla { rgba(if light { bright } else { dark }).into() };
        Self {
            light,
            art: true,
            page: pick(0x050a13ff, 0xffffffff),
            card: pick(0x0b111cff, 0xffffffff),
            raised: pick(0x141b28ff, 0xf0f2f6ff),
            line: pick(0xffffff12, 0x10203012),
            edge: pick(0xffffff20, 0x10203024),
            text: pick(0xeceff5ff, 0x131822ff),
            muted: pick(0x98a2b3ff, 0x556072ff),
            faint: pick(0x737e90ff, 0x6d7788ff),
            solid: pick(0xf3f4f6ff, 0x131822ff),
            on_solid: pick(0x0a0d13ff, 0xffffffff),
            accent: theme::accent_color(),
            amber,
            orange,
            red,
            green,
        }
    }

    /// `color` at `alpha` over the page, opaque.
    pub(super) fn tint(&self, color: Hsla, alpha: f32) -> Hsla {
        let (page, color) = (self.page.to_rgb(), color.to_rgb());
        let mix = |a: f32, b: f32| a + (b - a) * alpha;
        gpui::Rgba {
            r: mix(page.r, color.r),
            g: mix(page.g, color.g),
            b: mix(page.b, color.b),
            a: 1.,
        }
        .into()
    }
}

/// Whether `base` has the tint of the theme SOCode comes with.
fn own_tint(base: Hsla) -> bool {
    let (hue, saturation) = Preferences::OWN_TINT;
    (base.h - hue as f32 / 360.).abs() < 0.005 && (base.s - saturation as f32 / 100.).abs() < 0.02
}

/// How a risk level is told: its name, icon, colour and what it means.
pub(super) struct Level {
    pub label: &'static str,
    pub icon: &'static str,
    pub color: Hsla,
    /// Only the two highest are coloured in lists.
    pub loud: bool,
    pub text: &'static str,
}

pub(super) fn level(risk: Risk, ink: &Ink) -> Level {
    let (label, icon, color, text) = match risk {
        Risk::ColorsOnly => (
            "Colors only",
            "palette",
            ink.muted,
            "Holds colors, shortcuts or templates only and runs no code.",
        ),
        Risk::Sealed => (
            "Sealed",
            "square-lock",
            ink.muted,
            "Runs in a closed page. It cannot reach the network, your files or other apps.",
        ),
        Risk::Limited => (
            "Limited access",
            "eye",
            ink.accent,
            "Can do only what is listed below.",
        ),
        Risk::Network => (
            "Uses the network",
            "internet",
            ink.amber,
            "Can connect to the hosts listed below, and nowhere else.",
        ),
        Risk::Sensitive => (
            "Sensitive access",
            "shield-alert",
            ink.orange,
            "Can affect your files, agents or programs in the ways listed below.",
        ),
        Risk::FullAccess => (
            "Full access",
            "alert-circle",
            ink.red,
            "Runs as a program on your Mac, with the same access you have. The list below covers only what it asks SOCode for.",
        ),
    };
    Level {
        label,
        icon,
        color,
        loud: risk >= Risk::Sensitive,
        text,
    }
}

/// The dot beside one capability.
pub(super) fn capability_color(kind: Kind, ink: &Ink) -> Hsla {
    if SENSITIVE.contains(&kind) {
        ink.orange
    } else if kind == Kind::Net {
        ink.amber
    } else {
        ink.accent
    }
}

/// The backdrop of a plugin's pictures, by what the plugin is for.
pub(super) fn cover_art(contributes: impl Fn(&str) -> bool) -> &'static str {
    if contributes("customEditors") {
        "store-violet.webp"
    } else if contributes("agentTools") || contributes("hooks") || contributes("skills") {
        "store-amber.webp"
    } else if contributes("themes") {
        "store-blue.webp"
    } else {
        "store-green.webp"
    }
}

/// Artwork filling its parent.
pub(super) fn art(path: &'static str) -> Img {
    crate::image_memory::image(path)
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(ObjectFit::Cover)
}

/// A vertical fade over its parent, from `from` at the top.
pub(super) fn fade(from: Hsla, to: Hsla) -> Div {
    div().absolute().inset_0().bg(linear_gradient(
        180.,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    ))
}

pub(super) fn glyph(path: &'static str, side: f32, color: Hsla) -> Svg {
    theme::icon(path, side).text_color(color)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Plain,
    Primary,
    /// Without a frame.
    Quiet,
    Danger,
}

/// A text button. `big` is the plugin page's.
pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    look: Look,
    big: bool,
    enabled: bool,
    ink: &Ink,
) -> Stateful<Div> {
    let label = label.into();
    let (fill, text, edge) = match look {
        _ if !enabled => (gpui::transparent_black(), ink.faint, ink.edge),
        Look::Plain => (ink.raised, ink.text, ink.edge),
        Look::Primary => (ink.solid, ink.on_solid, gpui::transparent_black()),
        Look::Quiet => (
            gpui::transparent_black(),
            ink.muted,
            gpui::transparent_black(),
        ),
        Look::Danger => (ink.raised, ink.red, ink.edge),
    };
    let ink = *ink;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(if big { 38. } else { 30. }))
        .px(px(if big { 20. } else { 13. }))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .rounded(px(if big { 10. } else { 8. }))
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_size(px(if big { 14. } else { 13. }))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text)
        .whitespace_nowrap()
        .when(enabled, |d| {
            d.cursor_pointer().hover(move |s| match look {
                Look::Primary => s.bg(ink.solid.opacity(0.88)),
                Look::Quiet => s.text_color(ink.text),
                Look::Plain | Look::Danger => s.border_color(ink.faint),
            })
        })
        .child(label)
}

/// A square button with only an icon, named by its tooltip.
pub(super) fn square(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: &'static str,
    big: bool,
    framed: bool,
    ink: &Ink,
) -> Stateful<Div> {
    let label = label.into();
    let ink = *ink;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(tip(label))
        .size(px(if big { 38. } else { 30. }))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(if big { 10. } else { 8. }))
        .cursor_pointer()
        .when(framed, |d| {
            d.border_1().border_color(ink.edge).bg(ink.raised)
        })
        .hover(move |s| s.bg(ink.text.opacity(0.08)))
        .child(glyph(icon, 16., ink.muted))
}

/// An icon and a word or two, the small facts of a card.
pub(super) fn fact(icon: &'static str, text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(5.))
        .text_color(color)
        .child(glyph(icon, 13., color))
        .child(text.into())
}

/// A coloured note with a title: a risk level, a needed update, a stop.
pub(super) fn callout(
    color: Hsla,
    icon: &'static str,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    ink: &Ink,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(13.))
        .px(px(16.))
        .py(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(color.opacity(0.3))
        .bg(ink.tint(color, 0.1))
        .child(glyph(icon, 18., color))
        .child(
            div()
                .flex_1()
                .min_w(px(180.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink.text)
                        .child(title.into()),
                )
                .child(div().text_color(ink.muted).child(text.into())),
        )
        .children(actions)
}

/// The framed list settings and rows sit in.
pub(super) fn list(ink: &Ink) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(14.))
        .border_1()
        .border_color(ink.line)
        .bg(ink.card)
}

/// 12408 as "12.4k".
pub(super) fn rounded(count: u64) -> String {
    let short = |value: f64, unit: &str| {
        let text = format!("{value:.1}");
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    match count {
        0..=999 => count.to_string(),
        1_000..=999_949 => short(count as f64 / 1_000., "k"),
        _ => short(count as f64 / 1_000_000., "M"),
    }
}

pub(super) fn bytes(size: u64) -> String {
    match size {
        0..=1023 => format!("{size} B"),
        1024..=1_048_575 => format!("{} KB", size.div_ceil(1024)),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        assert_eq!(rounded(12), "12");
        assert_eq!(rounded(1_000), "1k");
        assert_eq!(rounded(12_408), "12.4k");
        assert_eq!(rounded(2_310_000), "2.3M");
        assert_eq!(bytes(2_047), "2 KB");
        assert_eq!(bytes(2_520_621), "2.4 MB");
    }

    #[test]
    fn the_theme_socode_comes_with_has_the_artwork() {
        assert!(own_tint(gpui::hsla(217. / 360., 0.37, 0.07, 1.)));
        // Dracula, which is close to it in saturation only.
        assert!(!own_tint(rgb(0x282a36).into()));
    }

    #[test]
    fn covers_follow_what_a_plugin_is_for() {
        assert_eq!(cover_art(|k| k == "hooks"), "store-amber.webp");
        assert_eq!(cover_art(|k| k == "themes"), "store-blue.webp");
        assert_eq!(cover_art(|_| false), "store-green.webp");
    }
}
