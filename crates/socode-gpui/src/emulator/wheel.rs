//! Wheel and trackpad scrolling as a slow finger drag (task.md C3).
//!
//! Follows Orca's `use-emulator-wheel-gesture.ts` and the wheel part of
//! `emulator-screen-gesture.ts` (rules only). A device has no scroll wheel,
//! so scrolling becomes one long touch: `begin` at the pointer, a first
//! `move` one tick later (UIKit ignores a pan whose first move shares the
//! touch-down frame), then each 16 ms tick covers 0.35 of the distance still
//! to go and ends on an even six-frame tail, so the last motion UIKit sees is
//! slow and nothing flings. The finger stays between 0.12 and 0.88 (the
//! system owns the screen's edges) and lifts and starts again at the other
//! side when it reaches a limit. Time is passed in, in milliseconds; the
//! view runs a timer for [`WheelGesture::next_tick`].

use socode_emulator::contract::{Phase, TouchPoint};

use super::frame::Turn;

/// Pixels per wheel line (for line-based wheel deltas).
pub const LINE_PX: f32 = 16.0;
/// Finger distance per scrolled distance.
pub const SENSITIVITY: f64 = 1.2;
/// The finger's range on each axis.
pub const MIN_POS: f64 = 0.12;
pub const MAX_POS: f64 = 0.88;
/// Time between moves.
pub const TICK_MS: u64 = 16;
/// The finger lifts this long after its last move.
pub const END_DELAY_MS: u64 = 80;
/// Each tick covers this share of the remaining distance.
const STEP_FRACTION: f64 = 0.35;
/// The first move after a `begin` covers about this distance.
const FIRST_MOVE_DISTANCE: f64 = 0.012;
const FIRST_MOVE_MAX_FRACTION: f64 = 0.9;
/// At or under this remaining distance the even tail starts.
const TAIL_DISTANCE: f64 = 0.01;
const TAIL_FRAMES: u32 = 6;
const EPSILON: f64 = 1e-9;

/// One straight piece of finger travel, kept inside the finger's range.
/// `None` for a vector too small to move.
fn step(point: (f64, f64), delta: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
    if delta.0.hypot(delta.1) < EPSILON {
        return None;
    }
    let start_on = |p: f64, d: f64| {
        let p = p.clamp(MIN_POS, MAX_POS);
        if p <= MIN_POS && d < 0.0 {
            MAX_POS
        } else if p >= MAX_POS && d > 0.0 {
            MIN_POS
        } else {
            p
        }
    };
    let start = (start_on(point.0, delta.0), start_on(point.1, delta.1));
    let limit = |d: f64| if d < 0.0 { MIN_POS } else { MAX_POS };
    let fraction_to_limit = |p: f64, d: f64| {
        if d == 0.0 {
            f64::INFINITY
        } else {
            (limit(d) - p) / d
        }
    };
    let fx = fraction_to_limit(start.0, delta.0);
    let fy = fraction_to_limit(start.1, delta.1);
    let fraction = fx.min(fy).min(1.0);
    let end_on = |p: f64, d: f64, f: f64| {
        if fraction == f {
            limit(d)
        } else {
            p + d * fraction
        }
    };
    Some((
        start,
        (end_on(start.0, delta.0, fx), end_on(start.1, delta.1, fy)),
    ))
}

/// A line-based wheel delta (`ScrollDelta::Lines`) in pixels.
pub fn lines_to_px(lines: (f32, f32)) -> (f32, f32) {
    (lines.0 * LINE_PX, lines.1 * LINE_PX)
}

/// The finger vector in device coordinates for a scroll of `delta_px`
/// (GPUI's pixel delta, whose sign is already the content's motion) over a
/// content of `content_size` shown with `turn`.
pub fn finger_vector(
    delta_px: (f32, f32),
    content_size: (f32, f32),
    turn: Turn,
) -> Option<(f64, f64)> {
    let (w, h) = (f64::from(content_size.0), f64::from(content_size.1));
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let x = f64::from(delta_px.0) / w * SENSITIVITY;
    let y = f64::from(delta_px.1) / h * SENSITIVITY;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(match turn {
        Turn::R0 => (x, y),
        Turn::R90 => (y, -x),
        Turn::R180 => (-x, -y),
        Turn::R270 => (-y, x),
    })
}

#[derive(Debug)]
struct Drag {
    /// Where the finger is.
    at: (f64, f64),
    /// Distance still to travel.
    remaining: (f64, f64),
    next_move: Option<u64>,
    end_at: Option<u64>,
    tail_frames: u32,
    first_move: bool,
}

/// The touch a scroll drives.
#[derive(Debug, Default)]
pub struct WheelGesture {
    drag: Option<Drag>,
}

impl WheelGesture {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.drag.is_some()
    }

    /// A wheel event at `anchor` (the pointer, in device coordinates). The
    /// first one puts the finger down; later ones add to the distance still
    /// to go, restart the tail and keep the finger down.
    pub fn scroll(
        &mut self,
        delta_px: (f32, f32),
        content_size: (f32, f32),
        turn: Turn,
        anchor: (f64, f64),
        now_ms: u64,
    ) -> Vec<TouchPoint> {
        let Some(delta) = finger_vector(delta_px, content_size, turn) else {
            return Vec::new();
        };
        let mut sent = Vec::new();
        let drag = match self.drag.as_mut() {
            Some(drag) => drag,
            None => {
                let Some((start, _)) = step(anchor, delta) else {
                    return sent;
                };
                sent.push(TouchPoint::new(Phase::Begin, start.0, start.1));
                self.drag.insert(Drag {
                    at: start,
                    remaining: (0.0, 0.0),
                    next_move: None,
                    end_at: None,
                    tail_frames: 0,
                    first_move: true,
                })
            }
        };
        drag.remaining.0 += delta.0;
        drag.remaining.1 += delta.1;
        drag.tail_frames = 0;
        drag.end_at = None;
        if drag.next_move.is_none() {
            drag.next_move = Some(now_ms + TICK_MS);
        }
        sent
    }

    /// When [`tick`](Self::tick) has work next.
    pub fn next_tick(&self) -> Option<u64> {
        let drag = self.drag.as_ref()?;
        match (drag.next_move, drag.end_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Does what is due at `now_ms`: one move, or lifting the finger.
    pub fn tick(&mut self, now_ms: u64) -> Vec<TouchPoint> {
        let Some(drag) = self.drag.as_mut() else {
            return Vec::new();
        };
        if drag.end_at.is_some_and(|at| at <= now_ms) {
            return self.cancel();
        }
        if drag.next_move.is_some_and(|at| at <= now_ms) {
            return drag.advance(now_ms);
        }
        Vec::new()
    }

    /// Lifts the finger where it is; queued moves are dropped (pointer
    /// down, closed tab, lost connection, rotation).
    pub fn cancel(&mut self) -> Vec<TouchPoint> {
        self.drag
            .take()
            .map(|drag| TouchPoint::new(Phase::End, drag.at.0, drag.at.1))
            .into_iter()
            .collect()
    }
}

impl Drag {
    fn advance(&mut self, now_ms: u64) -> Vec<TouchPoint> {
        let mut sent = Vec::new();
        let distance = self.remaining.0.hypot(self.remaining.1);
        if self.tail_frames == 0 && !self.first_move && distance <= TAIL_DISTANCE {
            self.tail_frames = TAIL_FRAMES;
        }
        let fraction = if self.tail_frames > 0 {
            1.0 / f64::from(self.tail_frames)
        } else if self.first_move {
            FIRST_MOVE_MAX_FRACTION.min(FIRST_MOVE_DISTANCE / distance)
        } else {
            STEP_FRACTION
        };
        let wanted = (self.remaining.0 * fraction, self.remaining.1 * fraction);
        let Some((start, end)) = step(self.at, wanted) else {
            self.next_move = None;
            self.end_at = Some(now_ms + END_DELAY_MS);
            return sent;
        };
        if start != self.at {
            // At a limit: lift and put the finger down at the other side.
            sent.push(TouchPoint::new(Phase::End, self.at.0, self.at.1));
            sent.push(TouchPoint::new(Phase::Begin, start.0, start.1));
            self.at = start;
            self.first_move = true;
        } else {
            self.first_move = false;
            let moved = (end.0 - start.0, end.1 - start.1);
            let completes_step = moved.0.hypot(moved.1) >= distance * fraction - EPSILON;
            if completes_step && self.tail_frames > 0 {
                self.tail_frames -= 1;
            }
            self.remaining.0 -= moved.0;
            self.remaining.1 -= moved.1;
            self.at = end;
            sent.push(TouchPoint::new(Phase::Move, end.0, end.1));
        }
        if self.remaining.0.hypot(self.remaining.1) < EPSILON {
            self.next_move = None;
            self.end_at = Some(now_ms + END_DELAY_MS);
        } else {
            self.next_move = Some(now_ms + TICK_MS);
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::super::gesture::to_device;
    use super::*;

    const CONTENT: (f32, f32) = (400.0, 800.0);

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// Ticks at every due time until the gesture ends; every point sent.
    fn run(g: &mut WheelGesture) -> Vec<(u64, TouchPoint)> {
        let mut sent = Vec::new();
        while let Some(at) = g.next_tick() {
            sent.extend(g.tick(at).into_iter().map(|p| (at, p)));
            assert!(sent.len() < 10_000, "the gesture never ends");
        }
        sent
    }

    // Orca: unmounting during a wheel gesture cancels queued moves and sends
    // only begin and end.
    #[test]
    fn cancel_drops_queued_moves_and_sends_only_begin_and_end() {
        let mut g = WheelGesture::new();
        let begin = g.scroll((0.0, 100.0), CONTENT, Turn::R0, (0.5, 0.5), 0);
        assert_eq!(begin, vec![TouchPoint::new(Phase::Begin, 0.5, 0.5)]);
        assert!(g.is_active());
        assert_eq!(g.cancel(), vec![TouchPoint::new(Phase::End, 0.5, 0.5)]);
        assert!(!g.is_active());
        assert_eq!(g.tick(15_000), vec![]);
        assert_eq!(g.next_tick(), None);
        assert_eq!(g.cancel(), vec![]);
    }

    #[test]
    fn the_first_move_waits_a_tick_and_is_small() {
        let mut g = WheelGesture::new();
        g.scroll((0.0, 100.0), CONTENT, Turn::R0, (0.5, 0.3), 1000);
        assert_eq!(g.next_tick(), Some(1016));
        assert_eq!(g.tick(1015), vec![]);
        let first = g.tick(1016);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].phase, Phase::Move);
        assert!(near(first[0].x, 0.5));
        assert!(near(first[0].y, 0.3 + FIRST_MOVE_DISTANCE), "{first:?}");
        assert_eq!(g.next_tick(), Some(1032));
        // Then 0.35 of what remains.
        let second = g.tick(1032);
        let remaining = 100.0 / 800.0 * 1.2 - FIRST_MOVE_DISTANCE;
        assert!(
            near(second[0].y, first[0].y + remaining * 0.35),
            "{second:?}"
        );
    }

    #[test]
    fn the_drag_covers_the_whole_distance_ends_on_an_even_tail_and_lifts_after_80_ms() {
        let mut g = WheelGesture::new();
        g.scroll((0.0, 100.0), CONTENT, Turn::R0, (0.5, 0.3), 0);
        let sent = run(&mut g);
        let (end_at, end) = *sent.last().unwrap();
        assert_eq!(end.phase, Phase::End);
        let moves: Vec<_> = sent
            .iter()
            .filter(|(_, p)| p.phase == Phase::Move)
            .collect();
        let (last_move_at, last_move) = *moves.last().unwrap();
        assert_eq!(end_at, last_move_at + END_DELAY_MS);
        assert!(near(last_move.y, 0.3 + 0.15));
        assert!(near(end.y, last_move.y));
        assert!(moves.iter().all(|(_, p)| near(p.x, 0.5)));
        // Every move is downwards and 16 ms after the one before.
        for pair in moves.windows(2) {
            assert!(pair[1].1.y > pair[0].1.y);
            assert_eq!(pair[1].0, pair[0].0 + TICK_MS);
        }
        // The last six steps are equal and small: no final jump.
        let steps: Vec<f64> = moves.windows(2).map(|w| w[1].1.y - w[0].1.y).collect();
        let tail = &steps[steps.len() - 6..];
        assert!(tail.iter().all(|s| (s - tail[0]).abs() < 1e-9), "{tail:?}");
        assert!(tail[0] <= TAIL_DISTANCE / 6.0 + 1e-9);
        assert!(!g.is_active());
    }

    // GPUI's pixel delta already has the content's sign: content moving up
    // (negative y) is a finger moving up.
    #[test]
    fn the_finger_follows_the_content() {
        let mut g = WheelGesture::new();
        g.scroll((0.0, -100.0), CONTENT, Turn::R0, (0.5, 0.7), 0);
        let sent = run(&mut g);
        let last_move = sent
            .iter()
            .rev()
            .find(|(_, p)| p.phase == Phase::Move)
            .unwrap()
            .1;
        assert!(near(last_move.y, 0.7 - 0.15), "{last_move:?}");
        assert_eq!(
            finger_vector((40.0, 0.0), CONTENT, Turn::R0),
            Some((0.12, 0.0))
        );
        assert_eq!(lines_to_px((1.0, -3.0)), (16.0, -48.0));
    }

    #[test]
    fn the_vector_is_turned_back_like_points() {
        assert_eq!(finger_vector((1.0, 1.0), (0.0, 10.0), Turn::R0), None);
        for turn in [Turn::R0, Turn::R90, Turn::R180, Turn::R270] {
            let (dx, dy) = finger_vector((40.0, -80.0), CONTENT, turn).unwrap();
            // The same motion as a shown point moving by (+0.12, -0.12).
            let a = to_device(turn, 0.4, 0.6);
            let b = to_device(turn, 0.52, 0.48);
            assert!(near(dx, b.0 - a.0) && near(dy, b.1 - a.1), "{turn:?}");
        }
        assert_eq!(
            finger_vector((40.0, 0.0), CONTENT, Turn::R90),
            Some((0.0, -0.12))
        );
        assert_eq!(
            finger_vector((40.0, 0.0), CONTENT, Turn::R270),
            Some((-0.0, 0.12))
        );
        assert_eq!(
            finger_vector((40.0, 0.0), CONTENT, Turn::R180),
            Some((-0.12, -0.0))
        );
    }

    #[test]
    fn the_start_is_kept_off_the_edges() {
        let mut g = WheelGesture::new();
        // Moving up from near the top: clamped into the range.
        let sent = g.scroll((0.0, -10.0), CONTENT, Turn::R0, (0.02, 0.5), 0);
        assert_eq!(sent, vec![TouchPoint::new(Phase::Begin, MIN_POS, 0.5)]);
        // Moving down from the bottom limit: starts again at the top.
        let mut g = WheelGesture::new();
        let sent = g.scroll((0.0, 10.0), CONTENT, Turn::R0, (0.5, 0.95), 0);
        assert_eq!(sent, vec![TouchPoint::new(Phase::Begin, 0.5, MIN_POS)]);
        // No motion: no touch.
        let mut g = WheelGesture::new();
        assert_eq!(
            g.scroll((0.0, 0.0), CONTENT, Turn::R0, (0.5, 0.5), 0),
            vec![]
        );
        assert!(!g.is_active());
    }

    #[test]
    fn a_long_scroll_lifts_at_the_limit_and_starts_again_at_the_other_side() {
        let mut g = WheelGesture::new();
        // 2.4 of finger travel from 0.5: more than one stroke.
        let begin = g.scroll((0.0, 1600.0), CONTENT, Turn::R0, (0.5, 0.5), 0);
        let sent: Vec<_> = begin
            .into_iter()
            .map(|p| (0, p))
            .chain(run(&mut g))
            .collect();
        assert!(sent.iter().all(|(_, p)| (MIN_POS..=MAX_POS).contains(&p.y)));
        let restart = sent
            .windows(2)
            .position(|w| w[0].1.phase == Phase::End && w[1].1.phase == Phase::Begin)
            .expect("a restart");
        assert!(near(sent[restart].1.y, MAX_POS));
        assert!(near(sent[restart + 1].1.y, MIN_POS));
        // The total travel still adds up.
        let mut travelled = 0.0;
        for w in sent.windows(2) {
            if w[1].1.phase == Phase::Move {
                travelled += w[1].1.y - w[0].1.y;
            }
        }
        assert!(near(travelled, 2.4), "{travelled}");
    }

    #[test]
    fn a_new_scroll_adds_distance_and_cancels_a_pending_end() {
        let mut g = WheelGesture::new();
        g.scroll((0.0, 20.0), CONTENT, Turn::R0, (0.5, 0.3), 0);
        // Run until only the end is pending.
        let now = loop {
            let at = g.next_tick().unwrap();
            let sent = g.tick(at);
            if g.next_tick() == Some(at + END_DELAY_MS)
                && sent.iter().all(|p| p.phase == Phase::Move)
            {
                break at;
            }
        };
        let y = g.drag.as_ref().unwrap().at.1;
        // Another event before the finger lifts: no new begin, no end.
        assert_eq!(
            g.scroll((0.0, 20.0), CONTENT, Turn::R0, (0.5, 0.9), now + 10),
            vec![]
        );
        assert_eq!(g.next_tick(), Some(now + 10 + TICK_MS));
        let sent = run(&mut g);
        assert_eq!(
            sent.iter().filter(|(_, p)| p.phase == Phase::Begin).count(),
            0
        );
        assert_eq!(
            sent.iter().filter(|(_, p)| p.phase == Phase::End).count(),
            1
        );
        let end = sent.last().unwrap().1;
        assert!(near(end.y, y + 20.0 / 800.0 * 1.2), "{end:?}");
    }
}
