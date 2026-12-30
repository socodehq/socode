use crate::theme::*;
use gpui::{AnyElement, BoxShadow, Hsla, div, hsla, point, prelude::*, px};

/// Past this the bar turns orange.
pub(crate) const WARM: f32 = 0.5;
/// Past this the thread is close to full: the bar glows.
pub(crate) const CRITICAL: f32 = 0.8;

const TRACK_WIDTH: f32 = 64.;
const TRACK_HEIGHT: f32 = 6.;
const ORANGE_HUE: f32 = 30. / 360.;

/// The meter's ink: quiet grey up to `WARM`, then orange that turns steadily
/// into red, fully red when the window is full.
pub(crate) fn tint(ratio: f32) -> Hsla {
    if ratio <= WARM {
        return content(0.55);
    }
    let t = ((ratio - WARM) / (1. - WARM)).min(1.);
    let lightness = if is_light() { 0.42 } else { 0.6 };
    hsla(ORANGE_HUE * (1. - t), 0.84, lightness, 1.)
}

/// A pill holding a slim progress bar and the percentage. Notches mark 50%
/// and 80%; past 80% the fill glows and the pill takes its colour.
pub(crate) fn bar(ratio: f32) -> AnyElement {
    let fill = ratio.clamp(0., 1.);
    let ink = tint(ratio);
    let critical = ratio >= CRITICAL;
    let warm = ratio > WARM;
    let notch = |at: f32| {
        div()
            .absolute()
            .top_0()
            .left(px(TRACK_WIDTH * at - 0.5))
            .w(px(1.))
            .h_full()
            .bg(content(0.22))
    };
    let track = div()
        .relative()
        .flex_shrink_0()
        .w(px(TRACK_WIDTH))
        .h(px(TRACK_HEIGHT))
        .rounded_full()
        .bg(content(0.1))
        .child(notch(WARM))
        .child(notch(CRITICAL))
        .when(fill > 0., |d| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(px((TRACK_WIDTH * fill).max(TRACK_HEIGHT)))
                    .rounded_full()
                    .bg(ink)
                    .when(warm, |d| {
                        let glow = if critical { 0.55 } else { 0.3 };
                        d.shadow(vec![BoxShadow {
                            color: ink
                                .opacity(glow * ((ratio - WARM) / (1. - WARM)).clamp(0.3, 1.)),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(if critical { 8. } else { 5. }),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                    }),
            )
        });
    div()
        .flex_shrink_0()
        .h(px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .border_1()
        .border_color(if critical {
            ink.opacity(0.35)
        } else {
            content(0.08)
        })
        .bg(if critical {
            ink.opacity(0.1)
        } else {
            content(0.03)
        })
        .child(track)
        .child(
            div()
                .min_w(px(28.))
                .text_size(px(11.))
                .line_height(px(14.))
                .font_weight(if warm {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(ink)
                .text_right()
                .child(format!("{:.0}%", ratio * 100.)),
        )
        .into_any_element()
}

/// One line under the headline that says what the level means.
pub(crate) fn advice(ratio: f32) -> Option<&'static str> {
    if ratio >= CRITICAL {
        Some("Nearly full — older turns will be compacted soon.")
    } else if ratio >= WARM {
        Some("Over half full.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_stays_grey_until_half_then_goes_from_orange_to_red() {
        assert_eq!(tint(0.2), tint(0.5));
        assert!(tint(0.51).h > tint(0.7).h);
        assert!(tint(0.7).h > tint(0.9).h);
        assert_eq!(tint(1.).h, 0.);
        assert_eq!(tint(1.2), tint(1.));
    }
}
