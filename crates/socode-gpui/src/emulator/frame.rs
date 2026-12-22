//! Device frame geometry for the emulator tab (task.md B2, B3).
//!
//! Follows Orca's `emulator-device-frame-layout.ts` and
//! `emulator-phone-hardware-buttons.tsx` (rules only): which frame a device
//! gets (phone or tablet), how the picture is turned to show it upright, the
//! bezel and corner sizes, and how the shell and screen fit into the pane.
//! Every rectangle is in pane pixels, relative to the pane's top-left.

use socode_emulator::contract::{FormFactor, Orientation};

/// Horizontal room between the pane's edge and the device.
pub const PANE_PADDING_X: f32 = 12.0;
/// Vertical room between the pane's edge and the device.
pub const PANE_PADDING_Y: f32 = 24.0;
/// The screen's width/height before the first frame (a tall phone).
pub const DEFAULT_ASPECT: f32 = 9.0 / 19.0;
/// Left free in the fit so fractional sizes never clip the frame's edges.
const FIT_MARGIN: f32 = 0.5;
/// Fit passes; the chrome depends on the screen size it surrounds.
const FIT_ITERATIONS: usize = 4;
/// The frame's width before a size is known.
const FALLBACK_MAX_WIDTH: f32 = 460.0;
const FALLBACK_BEZEL: f32 = 10.0;
const FALLBACK_OUTER_RADIUS: f32 = 54.0;
const FALLBACK_INNER_RADIUS: f32 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    /// Whether the point lies inside, edges included.
    #[cfg(test)]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    #[cfg(test)]
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// The rectangle shrunk by `by` on every side.
    pub fn inset(&self, by: f32) -> Rect {
        Rect::new(
            self.x + by,
            self.y + by,
            (self.w - 2.0 * by).max(0.0),
            (self.h - 2.0 * by).max(0.0),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Phone,
    Tablet,
}

/// Which frame a device gets: the backend's form factor (the device type)
/// first, then the name, then the raw stream's shape (a tall default before
/// the first frame).
pub fn frame_kind(name: &str, form: FormFactor, stream: Option<(f32, f32)>) -> FrameKind {
    match form {
        FormFactor::Tablet => return FrameKind::Tablet,
        FormFactor::Phone => return FrameKind::Phone,
        FormFactor::Unknown => {}
    }
    let name = name.to_ascii_lowercase();
    if name.contains("ipad") || name.contains("tablet") {
        return FrameKind::Tablet;
    }
    if name.contains("iphone") {
        return FrameKind::Phone;
    }
    let aspect = match stream {
        Some((w, h)) if w > 0.0 && h > 0.0 => w / h,
        _ => DEFAULT_ASPECT,
    };
    if aspect > 0.62 && aspect < 1.62 {
        FrameKind::Tablet
    } else {
        FrameKind::Phone
    }
}

/// Clockwise quarter turns applied to the picture to show it upright.
/// Orca's rotation 90 is [`Turn::R90`], 180 [`Turn::R180`] and −90
/// [`Turn::R270`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Turn {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Turn {
    /// Whether the turn swaps width and height.
    pub fn is_quarter(self) -> bool {
        matches!(self, Turn::R90 | Turn::R270)
    }
}

/// How the stream is shown: its turn and the shown size in stream pixels
/// (width and height swapped for a quarter turn).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualGeometry {
    pub turn: Turn,
    pub width: f32,
    pub height: f32,
}

impl VisualGeometry {
    /// Shown width / height.
    pub fn aspect(&self) -> f32 {
        self.width / self.height
    }
}

/// How to show a stream of `stream` pixels (Orca's
/// `resolveVisualStreamGeometry`). The device's reported orientation wins;
/// without one the UI's `visual` orientation (what the last successful
/// rotate asked for) decides, so the frame and the input rectangle follow a
/// rotate even while a portrait-locked app keeps portrait pixels.
///
/// `frames_turned` says whether the device draws a landscape UI turned
/// inside a portrait frame (iOS, P1's Q4); Android's frames arrive upright
/// and are never turned. Landscape-shaped frames are already upright,
/// except that without a report a landscape frame shown in portrait is a
/// stale stream and turns back (Orca's −90).
pub fn visual_geometry(
    stream: Option<(u32, u32)>,
    reported: Option<Orientation>,
    visual: Orientation,
    frames_turned: bool,
) -> VisualGeometry {
    let orientation = reported.unwrap_or(visual);
    let (width, height) = match stream {
        Some((w, h)) if w > 0 && h > 0 => (w as f32, h as f32),
        _ if !frames_turned && is_landscape(orientation) => (19.0, 9.0),
        _ => (9.0, 19.0),
    };
    if !frames_turned {
        return VisualGeometry {
            turn: Turn::R0,
            width,
            height,
        };
    }
    let portrait_frame = width <= height;
    let turn = match orientation {
        Orientation::PortraitUpsideDown => Turn::R180,
        Orientation::LandscapeLeft if portrait_frame => Turn::R90,
        Orientation::LandscapeRight if portrait_frame => Turn::R270,
        Orientation::Portrait if reported.is_none() && !portrait_frame => Turn::R270,
        _ => Turn::R0,
    };
    let (width, height) = if turn.is_quarter() {
        (height, width)
    } else {
        (width, height)
    };
    VisualGeometry {
        turn,
        width,
        height,
    }
}

fn is_landscape(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::LandscapeLeft | Orientation::LandscapeRight
    )
}

/// The frame's sizes around a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chrome {
    /// Black border between the shell's edge and the screen.
    pub bezel: f32,
    /// Room on each side of the shell for the side buttons.
    pub outset: f32,
    /// Side button thickness.
    pub side_button: f32,
    /// The shell's corner radius.
    pub outer_radius: f32,
    /// The screen's corner radius.
    pub inner_radius: f32,
}

/// The chrome around a screen whose short side is `screen_short_side`
/// (task.md's table).
pub fn chrome(kind: FrameKind, screen_short_side: f32) -> Chrome {
    let s = screen_short_side;
    match kind {
        FrameKind::Phone => {
            let bezel = (s * 0.021).clamp(7.0, 15.0);
            let outer_radius = (s * 0.135).clamp(44.0, 92.0);
            Chrome {
                bezel,
                outset: (s * 0.012).clamp(3.0, 7.0),
                side_button: (s * 0.01).clamp(3.0, 6.0),
                outer_radius,
                inner_radius: (outer_radius - bezel).clamp(34.0, 82.0),
            }
        }
        FrameKind::Tablet => {
            let bezel = (s * 0.026).clamp(8.0, 22.0);
            let outer_radius = (s * 0.065).clamp(24.0, 56.0);
            Chrome {
                bezel,
                outset: 0.0,
                side_button: 0.0,
                outer_radius,
                inner_radius: (outer_radius - 0.7 * bezel).clamp(18.0, 48.0),
            }
        }
    }
}

/// A decorative phone button, flush outside the shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideButton {
    pub rect: Rect,
    /// On the shell's left side (else the right).
    pub left: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameLayout {
    pub kind: FrameKind,
    pub chrome: Chrome,
    /// The device's body (black, outer radius).
    pub shell: Rect,
    /// The screen inside the bezel (inner radius).
    pub screen: Rect,
    pub buttons: Vec<SideButton>,
}

/// The largest `aspect`-shaped size inside `w`×`h` (at least 1 px).
fn contain(w: f32, h: f32, aspect: f32) -> (f32, f32) {
    if w / h > aspect {
        ((h * aspect).max(1.0), h)
    } else {
        (w, (w / aspect).max(1.0))
    }
}

/// The device centred in a pane of `pane_w`×`pane_h`, showing a screen of
/// `aspect` (shown width / height). Without an aspect, or in a pane with no
/// room, the frame takes the pane's width up to 460 px with a 10 px bezel.
pub fn layout(pane_w: f32, pane_h: f32, aspect: Option<f32>, kind: FrameKind) -> FrameLayout {
    let avail_w = pane_w - 2.0 * PANE_PADDING_X;
    let avail_h = pane_h - 2.0 * PANE_PADDING_Y;
    let aspect = aspect.filter(|a| a.is_finite() && *a > 0.0);
    let Some(aspect) = aspect.filter(|_| avail_w > 0.0 && avail_h > 0.0) else {
        return fallback_layout(pane_w, pane_h, aspect.unwrap_or(DEFAULT_ASPECT), kind);
    };

    let (mut screen_w, mut screen_h) = contain(avail_w, avail_h, aspect);
    for _ in 0..FIT_ITERATIONS {
        let c = chrome(kind, screen_w.min(screen_h));
        let w = (avail_w - 2.0 * c.outset - 2.0 * c.bezel - FIT_MARGIN).max(1.0);
        let h = (avail_h - 2.0 * c.bezel - FIT_MARGIN).max(1.0);
        (screen_w, screen_h) = contain(w, h, aspect);
    }

    let chrome = chrome(kind, screen_w.min(screen_h));
    let shell_w = screen_w + 2.0 * chrome.bezel;
    let shell_h = screen_h + 2.0 * chrome.bezel;
    let shell = Rect::new(
        (pane_w - shell_w) / 2.0,
        (pane_h - shell_h) / 2.0,
        shell_w,
        shell_h,
    );
    let buttons = if kind == FrameKind::Phone && aspect < 1.0 {
        side_buttons(shell, chrome.side_button)
    } else {
        Vec::new()
    };
    FrameLayout {
        kind,
        chrome,
        shell,
        screen: shell.inset(chrome.bezel),
        buttons,
    }
}

fn fallback_layout(pane_w: f32, pane_h: f32, aspect: f32, kind: FrameKind) -> FrameLayout {
    let shell_w = (pane_w - 2.0 * PANE_PADDING_X).clamp(0.0, FALLBACK_MAX_WIDTH);
    let screen_h = (shell_w - 2.0 * FALLBACK_BEZEL).max(0.0) / aspect;
    let shell_h = screen_h + 2.0 * FALLBACK_BEZEL;
    let shell = Rect::new(
        (pane_w - shell_w) / 2.0,
        (pane_h - shell_h) / 2.0,
        shell_w,
        shell_h,
    );
    FrameLayout {
        kind,
        chrome: Chrome {
            bezel: FALLBACK_BEZEL,
            outset: 0.0,
            side_button: 0.0,
            outer_radius: FALLBACK_OUTER_RADIUS,
            inner_radius: FALLBACK_INNER_RADIUS,
        },
        shell,
        screen: shell.inset(FALLBACK_BEZEL),
        buttons: Vec::new(),
    }
}

/// Action, volume up and volume down on the left, power on the right.
fn side_buttons(shell: Rect, thickness: f32) -> Vec<SideButton> {
    let h = shell.h;
    let action = (0.04 * h).clamp(18.0, 34.0);
    let volume = (0.08 * h).clamp(34.0, 64.0);
    let power = (0.095 * h).clamp(42.0, 76.0);
    let left_x = shell.x - thickness;
    let right_x = shell.x + shell.w;
    let button = |x: f32, top: f32, height: f32, left: bool| SideButton {
        rect: Rect::new(x, shell.y + top * h, thickness, height),
        left,
    };
    vec![
        button(left_x, 0.16, action, true),
        button(left_x, 0.24, volume, true),
        button(left_x, 0.33, volume, true),
        button(right_x, 0.24, power, false),
    ]
}

/// The pane size (padding included) whose [`layout`] shows a screen about
/// `screen_height` tall: what a separate emulator window asks for.
pub fn natural_pane_size(aspect: f32, kind: FrameKind, screen_height: f32) -> (f32, f32) {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        DEFAULT_ASPECT
    };
    let screen_w = screen_height * aspect;
    let c = chrome(kind, screen_w.min(screen_height));
    (
        screen_w + 2.0 * c.outset + 2.0 * c.bezel + FIT_MARGIN + 2.0 * PANE_PADDING_X,
        screen_height + 2.0 * c.bezel + FIT_MARGIN + 2.0 * PANE_PADDING_Y,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn rect_helpers() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(110.0, 70.0));
        assert!(!r.contains(9.9, 30.0));
        assert!(!r.contains(50.0, 70.1));
        assert_eq!(r.center(), (60.0, 45.0));
        assert_eq!(r.inset(5.0), Rect::new(15.0, 25.0, 90.0, 40.0));
    }

    #[test]
    fn kind_prefers_form_factor_then_name_then_shape() {
        assert_eq!(
            frame_kind("Big Screen", FormFactor::Tablet, Some((390.0, 844.0))),
            FrameKind::Tablet
        );
        assert_eq!(
            frame_kind("iPad lookalike", FormFactor::Phone, Some((1000.0, 1000.0))),
            FrameKind::Phone
        );
        assert_eq!(
            frame_kind("iPad Pro 13-inch (M5)", FormFactor::Unknown, None),
            FrameKind::Tablet
        );
        assert_eq!(
            frame_kind("Pixel Tablet", FormFactor::Unknown, None),
            FrameKind::Tablet
        );
        assert_eq!(
            frame_kind("IPHONE 18 Pro", FormFactor::Unknown, None),
            FrameKind::Phone
        );
        // Unknown family falls through to the name and the shape.
        assert_eq!(
            frame_kind("Medium", FormFactor::Unknown, Some((1600.0, 2560.0))),
            FrameKind::Tablet
        );
        assert_eq!(
            frame_kind("Pixel 9", FormFactor::Unknown, Some((1080.0, 2424.0))),
            FrameKind::Phone
        );
        assert_eq!(
            frame_kind("Desktop", FormFactor::Unknown, Some((1920.0, 1080.0))),
            FrameKind::Phone
        );
        assert_eq!(
            frame_kind("Fold", FormFactor::Unknown, Some((1800.0, 2000.0))),
            FrameKind::Tablet
        );
        // Before the first frame the shape is a tall phone.
        assert_eq!(
            frame_kind("Pixel 9", FormFactor::Unknown, None),
            FrameKind::Phone
        );
    }

    #[test]
    fn turn_quarters() {
        assert_eq!(Turn::default(), Turn::R0);
        assert!(!Turn::R0.is_quarter());
        assert!(Turn::R90.is_quarter());
        assert!(!Turn::R180.is_quarter());
        assert!(Turn::R270.is_quarter());
    }

    // Orca: uses reported orientation for raw panel geometry.
    #[test]
    fn reported_orientation_turns_a_portrait_frame() {
        let cases = [
            (Orientation::LandscapeLeft, Turn::R90, 2853.0, 2007.0),
            (Orientation::LandscapeRight, Turn::R270, 2853.0, 2007.0),
            (Orientation::PortraitUpsideDown, Turn::R180, 2007.0, 2853.0),
            (Orientation::Portrait, Turn::R0, 2007.0, 2853.0),
        ];
        for (reported, turn, width, height) in cases {
            let g = visual_geometry(
                Some((2007, 2853)),
                Some(reported),
                Orientation::Portrait,
                true,
            );
            assert_eq!(
                g,
                VisualGeometry {
                    turn,
                    width,
                    height
                },
                "{reported:?}"
            );
        }
    }

    // Orca: preserves an already landscape frame.
    #[test]
    fn landscape_frames_are_not_turned_again() {
        let g = visual_geometry(
            Some((844, 390)),
            Some(Orientation::LandscapeLeft),
            Orientation::Portrait,
            true,
        );
        assert_eq!(
            g,
            VisualGeometry {
                turn: Turn::R0,
                width: 844.0,
                height: 390.0
            }
        );
        assert!(close(g.aspect(), 844.0 / 390.0));
    }

    // Orca: uses visual orientation for the interactive screen rectangle.
    #[test]
    fn visual_orientation_decides_without_a_report() {
        let g = visual_geometry(Some((390, 844)), None, Orientation::LandscapeLeft, true);
        assert_eq!(
            g,
            VisualGeometry {
                turn: Turn::R90,
                width: 844.0,
                height: 390.0
            }
        );
        // The report wins over the UI's orientation.
        let g = visual_geometry(
            Some((390, 844)),
            Some(Orientation::Portrait),
            Orientation::LandscapeLeft,
            true,
        );
        assert_eq!(g.turn, Turn::R0);
    }

    // Orca: rotates a stale landscape stream back into portrait geometry.
    #[test]
    fn a_stale_landscape_stream_turns_back() {
        let g = visual_geometry(Some((844, 390)), None, Orientation::Portrait, true);
        assert_eq!(
            g,
            VisualGeometry {
                turn: Turn::R270,
                width: 390.0,
                height: 844.0
            }
        );
    }

    #[test]
    fn upright_frames_are_never_turned() {
        for o in [
            Orientation::Portrait,
            Orientation::PortraitUpsideDown,
            Orientation::LandscapeLeft,
            Orientation::LandscapeRight,
        ] {
            let g = visual_geometry(Some((1080, 2424)), Some(o), Orientation::Portrait, false);
            assert_eq!(g.turn, Turn::R0, "{o:?}");
            assert_eq!((g.width, g.height), (1080.0, 2424.0));
        }
        let g = visual_geometry(Some((2424, 1080)), None, Orientation::Portrait, false);
        assert_eq!((g.turn, g.width, g.height), (Turn::R0, 2424.0, 1080.0));
    }

    #[test]
    fn without_a_stream_the_frame_is_a_tall_phone() {
        let g = visual_geometry(None, None, Orientation::Portrait, true);
        assert_eq!((g.turn, g.width, g.height), (Turn::R0, 9.0, 19.0));
        let g = visual_geometry(None, None, Orientation::LandscapeLeft, true);
        assert_eq!((g.turn, g.width, g.height), (Turn::R90, 19.0, 9.0));
        let g = visual_geometry(None, None, Orientation::LandscapeLeft, false);
        assert_eq!((g.turn, g.width, g.height), (Turn::R0, 19.0, 9.0));
        let g = visual_geometry(Some((0, 0)), None, Orientation::Portrait, false);
        assert_eq!((g.width, g.height), (9.0, 19.0));
    }

    #[test]
    fn chrome_follows_the_table() {
        let small = chrome(FrameKind::Phone, 100.0);
        assert_eq!(
            small,
            Chrome {
                bezel: 7.0,
                outset: 3.0,
                side_button: 3.0,
                outer_radius: 44.0,
                inner_radius: 37.0
            }
        );
        let mid = chrome(FrameKind::Phone, 500.0);
        assert!(close(mid.bezel, 10.5));
        assert!(close(mid.outset, 6.0));
        assert!(close(mid.side_button, 5.0));
        assert!(close(mid.outer_radius, 67.5));
        assert!(close(mid.inner_radius, 57.0));
        let large = chrome(FrameKind::Phone, 2000.0);
        assert_eq!(
            (
                large.bezel,
                large.outset,
                large.side_button,
                large.outer_radius
            ),
            (15.0, 7.0, 6.0, 92.0)
        );
        assert_eq!(large.inner_radius, 77.0);

        let tablet = chrome(FrameKind::Tablet, 100.0);
        assert_eq!(
            tablet,
            Chrome {
                bezel: 8.0,
                outset: 0.0,
                side_button: 0.0,
                outer_radius: 24.0,
                inner_radius: 18.4
            }
        );
        let tablet = chrome(FrameKind::Tablet, 2000.0);
        assert_eq!((tablet.bezel, tablet.outer_radius), (22.0, 56.0));
        assert!(close(tablet.inner_radius, 40.6));
    }

    #[test]
    fn layout_fits_and_centres_a_phone() {
        let l = layout(600.0, 900.0, Some(9.0 / 19.0), FrameKind::Phone);
        let c = l.chrome;
        // Height bound: the screen fills the padded height minus the bezels.
        assert!(close(l.screen.h, 900.0 - 48.0 - 2.0 * c.bezel - 0.5));
        assert!(close(l.screen.w / l.screen.h, 9.0 / 19.0));
        assert_eq!(c, chrome(FrameKind::Phone, l.screen.w));
        assert!(close(l.shell.w, l.screen.w + 2.0 * c.bezel));
        assert!(close(l.shell.center().0, 300.0));
        assert!(close(l.shell.center().1, 450.0));
        assert!(close(l.screen.x - l.shell.x, c.bezel));
        assert!(l.shell.x - c.outset >= PANE_PADDING_X);
        assert!(l.shell.y >= PANE_PADDING_Y - 0.01);
    }

    #[test]
    fn layout_in_a_narrow_pane_is_width_bound() {
        let l = layout(300.0, 2000.0, Some(9.0 / 19.0), FrameKind::Phone);
        let c = l.chrome;
        let used = l.screen.w + 2.0 * c.bezel + 2.0 * c.outset;
        assert!(used <= 300.0 - 24.0, "{used}");
        assert!(used >= 300.0 - 24.0 - 1.0, "{used}");
        assert!(close(l.screen.w / l.screen.h, 9.0 / 19.0));
    }

    #[test]
    fn phone_buttons_sit_flush_outside_a_portrait_shell() {
        let l = layout(600.0, 900.0, Some(9.0 / 19.0), FrameKind::Phone);
        let (shell, t) = (l.shell, l.chrome.side_button);
        assert_eq!(l.buttons.len(), 4);
        let [action, up, down, power] = [l.buttons[0], l.buttons[1], l.buttons[2], l.buttons[3]];
        for b in [action, up, down] {
            assert!(b.left);
            assert!(close(b.rect.x + b.rect.w, shell.x));
            assert!(close(b.rect.w, t));
        }
        assert!(!power.left);
        assert!(close(power.rect.x, shell.x + shell.w));
        assert!(close(action.rect.y, shell.y + 0.16 * shell.h));
        assert!(close(up.rect.y, shell.y + 0.24 * shell.h));
        assert!(close(down.rect.y, shell.y + 0.33 * shell.h));
        assert!(close(power.rect.y, shell.y + 0.24 * shell.h));
        assert!(close(action.rect.h, (0.04 * shell.h).clamp(18.0, 34.0)));
        assert!(close(up.rect.h, (0.08 * shell.h).clamp(34.0, 64.0)));
        assert!(close(power.rect.h, (0.095 * shell.h).clamp(42.0, 76.0)));
        // The buttons stay inside the pane.
        assert!(action.rect.x >= PANE_PADDING_X - 0.01);
        assert!(power.rect.x + power.rect.w <= 600.0 - PANE_PADDING_X + 0.01);
    }

    #[test]
    fn landscape_phones_and_tablets_have_no_buttons() {
        let l = layout(900.0, 600.0, Some(19.0 / 9.0), FrameKind::Phone);
        assert!(l.buttons.is_empty());
        assert!(close(l.screen.w / l.screen.h, 19.0 / 9.0));
        let l = layout(900.0, 900.0, Some(3.0 / 4.0), FrameKind::Tablet);
        assert!(l.buttons.is_empty());
        assert_eq!(l.chrome.outset, 0.0);
    }

    #[test]
    fn without_a_size_the_frame_falls_back() {
        let l = layout(1000.0, 1200.0, None, FrameKind::Phone);
        assert_eq!(l.shell.w, 460.0);
        assert_eq!(l.chrome.bezel, 10.0);
        assert_eq!((l.chrome.outer_radius, l.chrome.inner_radius), (54.0, 44.0));
        assert!(close(l.screen.w / l.screen.h, DEFAULT_ASPECT));
        assert!(close(l.shell.center().0, 500.0));
        assert!(l.buttons.is_empty());
        // A narrow pane gives its full width (less the padding).
        let l = layout(200.0, 400.0, None, FrameKind::Phone);
        assert_eq!(l.shell.w, 176.0);
        // A pane with no room falls back too, without negative sizes.
        let l = layout(10.0, 10.0, Some(0.5), FrameKind::Phone);
        assert_eq!(l.shell.w, 0.0);
        assert_eq!(l.screen.w, 0.0);
        let l = layout(400.0, 400.0, Some(f32::NAN), FrameKind::Tablet);
        assert_eq!(l.chrome.outer_radius, 54.0);
    }

    #[test]
    fn natural_pane_size_round_trips_through_layout() {
        for (aspect, kind, height) in [
            (9.0 / 19.0, FrameKind::Phone, 700.0),
            (19.0 / 9.0, FrameKind::Phone, 360.0),
            (3.0 / 4.0, FrameKind::Tablet, 800.0),
            (9.0 / 19.0, FrameKind::Phone, 200.0),
        ] {
            let (w, h) = natural_pane_size(aspect, kind, height);
            let l = layout(w, h, Some(aspect), kind);
            assert!(
                (l.screen.h - height).abs() < 1.0,
                "{aspect} {height}: {}",
                l.screen.h
            );
            assert!((l.screen.w - height * aspect).abs() < 1.0);
        }
    }
}
