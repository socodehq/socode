//! Pointer input on the emulator screen (task.md C1, C2).
//!
//! Follows Orca's `emulator-screen-gesture.ts` and the pointer handlers of
//! `emulator-device-frame.tsx` (rules only): a pane point becomes 0..1 in
//! the picture as shown, the picture's turn is undone to reach the device's
//! own framebuffer coordinates, a press that starts in the home indicator
//! band is tagged as a bottom-edge swipe, and drags are sent live, one
//! sample per 4 px.

use socode_emulator::contract::{Phase, TouchPoint};

use super::frame::{Rect, Turn};

/// The shown bottom 7 % of the screen is the home indicator's band.
pub const HOME_INDICATOR_BAND_NORM: f64 = 0.93;
/// A drag sends a move once the pointer is this far from the last sample.
pub const MOVE_THRESHOLD_PX: f32 = 4.0;

/// The part of `screen` the picture covers: the screen letterboxed to
/// `aspect` (shown width / height), centred.
pub fn content_rect(screen: Rect, aspect: f32) -> Rect {
    if screen.w <= 0.0 || screen.h <= 0.0 || !aspect.is_finite() || aspect <= 0.0 {
        return screen;
    }
    let screen_aspect = screen.w / screen.h;
    if screen_aspect > aspect {
        let w = screen.h * aspect;
        Rect::new(screen.x + (screen.w - w) / 2.0, screen.y, w, screen.h)
    } else if screen_aspect < aspect {
        let h = screen.w / aspect;
        Rect::new(screen.x, screen.y + (screen.h - h) / 2.0, screen.w, h)
    } else {
        screen
    }
}

fn unit(point: (f32, f32), content: Rect) -> Option<(f64, f64)> {
    if content.w <= 0.0 || content.h <= 0.0 {
        return None;
    }
    Some((
        f64::from(point.0 - content.x) / f64::from(content.w),
        f64::from(point.1 - content.y) / f64::from(content.h),
    ))
}

/// The point as 0..1 of the content (as shown), or `None` outside it.
pub fn normalize(point: (f32, f32), content: Rect) -> Option<(f64, f64)> {
    unit(point, content).filter(|(u, v)| (0.0..=1.0).contains(u) && (0.0..=1.0).contains(v))
}

/// The point as 0..1 of the content, pulled onto its edge when outside (a
/// drag that leaves the screen keeps moving along its edge).
pub fn normalize_clamped(point: (f32, f32), content: Rect) -> (f64, f64) {
    unit(point, content).map_or((0.5, 0.5), |(u, v)| (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
}

/// Undoes the picture's turn: a shown point (u, v) in the device's own
/// framebuffer coordinates (P1's Q4, checked on a real simulator).
pub fn to_device(turn: Turn, u: f64, v: f64) -> (f64, f64) {
    match turn {
        Turn::R0 => (u, v),
        Turn::R90 => (v, 1.0 - u),
        Turn::R180 => (1.0 - u, 1.0 - v),
        Turn::R270 => (1.0 - v, u),
    }
}

/// The iOS edge of a press at `device` coordinates when it lies in the home
/// indicator band, which is always the shown bottom: 3 (bottom) upright, 4
/// (right) turned 90°, 1 (left) turned 270°, 2 (top) upside down.
pub fn home_edge(turn: Turn, device: (f64, f64)) -> Option<u8> {
    let (x, y) = device;
    let low = 1.0 - HOME_INDICATOR_BAND_NORM;
    match turn {
        Turn::R0 => (y >= HOME_INDICATOR_BAND_NORM).then_some(TouchPoint::EDGE_BOTTOM),
        Turn::R90 => (x >= HOME_INDICATOR_BAND_NORM).then_some(TouchPoint::EDGE_RIGHT),
        Turn::R270 => (x <= low).then_some(TouchPoint::EDGE_LEFT),
        Turn::R180 => (y <= low).then_some(TouchPoint::EDGE_TOP),
    }
}

/// One live touch from press to release.
#[derive(Debug)]
struct Touch {
    content: Rect,
    turn: Turn,
    edge: Option<u8>,
    /// Where the last sent sample was, in pane pixels.
    last_px: (f32, f32),
    /// The last sent point, in device coordinates.
    last: (f64, f64),
}

/// Turns pointer down, move and up into live touch phases.
#[derive(Debug, Default)]
pub struct PointerTracker {
    touch: Option<Touch>,
}

impl PointerTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.touch.is_some()
    }

    /// A press at `point` (pane pixels). `None` outside the content, which
    /// starts no touch. `edges` is false for Android, which has no edges.
    pub fn begin(
        &mut self,
        point: (f32, f32),
        content: Rect,
        turn: Turn,
        edges: bool,
    ) -> Option<TouchPoint> {
        let (u, v) = normalize(point, content)?;
        let device = to_device(turn, u, v);
        let edge = if edges { home_edge(turn, device) } else { None };
        self.touch = Some(Touch {
            content,
            turn,
            edge,
            last_px: point,
            last: device,
        });
        Some(touch_point(Phase::Begin, device, edge))
    }

    /// The pointer moved; a move once it is [`MOVE_THRESHOLD_PX`] from the
    /// last sent sample, kept on the screen.
    pub fn moved(&mut self, point: (f32, f32)) -> Option<TouchPoint> {
        let touch = self.touch.as_mut()?;
        let (dx, dy) = (point.0 - touch.last_px.0, point.1 - touch.last_px.1);
        if dx.hypot(dy) < MOVE_THRESHOLD_PX {
            return None;
        }
        let (u, v) = normalize_clamped(point, touch.content);
        touch.last_px = point;
        touch.last = to_device(touch.turn, u, v);
        Some(touch_point(Phase::Move, touch.last, touch.edge))
    }

    /// The button went up at `point` (kept on the screen).
    pub fn end(&mut self, point: (f32, f32)) -> Option<TouchPoint> {
        let touch = self.touch.take()?;
        let (u, v) = normalize_clamped(point, touch.content);
        Some(touch_point(
            Phase::End,
            to_device(touch.turn, u, v),
            touch.edge,
        ))
    }

    /// Ends the touch where it last was (lost focus, closed tab, rotation).
    pub fn cancel(&mut self) -> Option<TouchPoint> {
        let touch = self.touch.take()?;
        Some(touch_point(Phase::End, touch.last, touch.edge))
    }
}

fn touch_point(phase: Phase, (x, y): (f64, f64), edge: Option<u8>) -> TouchPoint {
    TouchPoint { phase, x, y, edge }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_point(p: Option<TouchPoint>, phase: Phase, x: f64, y: f64, edge: Option<u8>) {
        let p = p.expect("a touch point");
        assert_eq!(p.phase, phase);
        assert!(
            (p.x - x).abs() < 1e-6 && (p.y - y).abs() < 1e-6,
            "{p:?} != ({x}, {y})"
        );
        assert_eq!(p.edge, edge, "{p:?}");
    }

    #[test]
    fn content_is_letterboxed_to_the_aspect() {
        let screen = Rect::new(10.0, 20.0, 400.0, 200.0);
        assert_eq!(
            content_rect(screen, 1.0),
            Rect::new(110.0, 20.0, 200.0, 200.0)
        );
        assert_eq!(
            content_rect(screen, 4.0),
            Rect::new(10.0, 70.0, 400.0, 100.0)
        );
        assert_eq!(content_rect(screen, 2.0), screen);
        assert_eq!(content_rect(screen, 0.0), screen);
    }

    #[test]
    fn normalize_inside_and_outside() {
        let content = Rect::new(100.0, 50.0, 200.0, 400.0);
        assert_eq!(normalize((100.0, 50.0), content), Some((0.0, 0.0)));
        assert_eq!(normalize((300.0, 450.0), content), Some((1.0, 1.0)));
        assert_eq!(normalize((150.0, 150.0), content), Some((0.25, 0.25)));
        assert_eq!(normalize((99.0, 150.0), content), None);
        assert_eq!(normalize((150.0, 451.0), content), None);
        assert_eq!(
            normalize((150.0, 150.0), Rect::new(0.0, 0.0, 0.0, 10.0)),
            None
        );
        assert_eq!(normalize_clamped((50.0, 650.0), content), (0.0, 1.0));
        assert_eq!(normalize_clamped((200.0, 250.0), content), (0.5, 0.5));
    }

    #[test]
    fn turns_are_undone() {
        assert_eq!(to_device(Turn::R0, 0.25, 0.75), (0.25, 0.75));
        assert_eq!(to_device(Turn::R90, 0.25, 0.75), (0.75, 0.75));
        assert_eq!(to_device(Turn::R180, 0.25, 0.75), (0.75, 0.25));
        assert_eq!(to_device(Turn::R270, 0.25, 0.75), (0.25, 0.25));
        // P1: a tap at framebuffer (0.60, 0.40) in landscape_left (R90) is
        // the shown point (0.60, 0.60).
        let (x, y) = to_device(Turn::R90, 0.6, 0.6);
        assert!((x - 0.6).abs() < 1e-9 && (y - 0.4).abs() < 1e-9);
    }

    #[test]
    fn the_home_band_is_the_shown_bottom_in_every_turn() {
        for (turn, edge) in [
            (Turn::R0, TouchPoint::EDGE_BOTTOM),
            (Turn::R90, TouchPoint::EDGE_RIGHT),
            (Turn::R180, TouchPoint::EDGE_TOP),
            (Turn::R270, TouchPoint::EDGE_LEFT),
        ] {
            assert_eq!(
                home_edge(turn, to_device(turn, 0.5, 0.95)),
                Some(edge),
                "{turn:?}"
            );
            assert_eq!(
                home_edge(turn, to_device(turn, 0.5, 0.94)),
                Some(edge),
                "{turn:?}"
            );
            assert_eq!(home_edge(turn, to_device(turn, 0.5, 0.9)), None, "{turn:?}");
            assert_eq!(
                home_edge(turn, to_device(turn, 0.5, 0.02)),
                None,
                "{turn:?}"
            );
        }
        assert_eq!(home_edge(Turn::R0, (0.5, 0.93)), Some(3));
        assert_eq!(home_edge(Turn::R90, (0.93, 0.5)), Some(4));
        let low = 1.0 - HOME_INDICATOR_BAND_NORM;
        assert_eq!(home_edge(Turn::R270, (low, 0.5)), Some(1));
        assert_eq!(home_edge(Turn::R180, (0.5, low)), Some(2));
        assert_eq!(home_edge(Turn::R270, (0.071, 0.5)), None);
    }

    // Orca: inverse rotates drag phases and the home edge into raw panel
    // space; at rotation 90 the edge is 4.
    #[test]
    fn a_turned_drag_from_the_home_band_tags_every_point() {
        let content = Rect::new(0.0, 0.0, 400.0, 200.0);
        let mut t = PointerTracker::new();
        assert_point(
            t.begin((100.0, 190.0), content, Turn::R90, true),
            Phase::Begin,
            0.95,
            0.75,
            Some(4),
        );
        assert!(t.is_active());
        assert_point(t.moved((120.0, 100.0)), Phase::Move, 0.5, 0.7, Some(4));
        assert_point(t.end((140.0, 50.0)), Phase::End, 0.25, 0.65, Some(4));
        assert!(!t.is_active());
        // Orca's tap at rotation 90.
        assert_point(
            t.begin((100.0, 160.0), content, Turn::R90, true),
            Phase::Begin,
            0.8,
            0.75,
            None,
        );
    }

    #[test]
    fn android_presses_have_no_edge() {
        let content = Rect::new(0.0, 0.0, 100.0, 200.0);
        let mut t = PointerTracker::new();
        assert_point(
            t.begin((50.0, 199.0), content, Turn::R0, false),
            Phase::Begin,
            0.5,
            0.995,
            None,
        );
        let mut t = PointerTracker::new();
        assert_point(
            t.begin((50.0, 199.0), content, Turn::R0, true),
            Phase::Begin,
            0.5,
            0.995,
            Some(3),
        );
    }

    #[test]
    fn presses_outside_the_content_start_nothing() {
        let mut t = PointerTracker::new();
        let content = Rect::new(10.0, 10.0, 100.0, 100.0);
        assert_eq!(t.begin((5.0, 50.0), content, Turn::R0, true), None);
        assert!(!t.is_active());
        assert_eq!(t.moved((50.0, 50.0)), None);
        assert_eq!(t.end((50.0, 50.0)), None);
        assert_eq!(t.cancel(), None);
    }

    #[test]
    fn moves_wait_for_four_pixels_and_stay_on_the_screen() {
        let content = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut t = PointerTracker::new();
        t.begin((50.0, 50.0), content, Turn::R0, true);
        assert_eq!(t.moved((52.0, 52.0)), None);
        assert_eq!(t.moved((53.9, 50.0)), None);
        assert_point(t.moved((54.0, 50.0)), Phase::Move, 0.54, 0.5, None);
        // Measured from the last sent sample, not from the press.
        assert_eq!(t.moved((56.0, 50.0)), None);
        assert_point(t.moved((60.0, 50.0)), Phase::Move, 0.6, 0.5, None);
        // Outside the screen the touch slides along the edge.
        assert_point(t.moved((150.0, -20.0)), Phase::Move, 1.0, 0.0, None);
        assert_point(t.end((-10.0, 50.0)), Phase::End, 0.0, 0.5, None);
    }

    #[test]
    fn cancel_ends_at_the_last_sent_point() {
        let content = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut t = PointerTracker::new();
        t.begin((50.0, 96.0), content, Turn::R0, true);
        t.moved((50.0, 80.0));
        t.moved((50.0, 78.0)); // under the threshold: not sent
        assert_point(t.cancel(), Phase::End, 0.5, 0.8, Some(3));
        assert!(!t.is_active());
        assert_eq!(t.cancel(), None);
    }
}
