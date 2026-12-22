//! Input over the scrcpy control socket (C1, C3–C6, C14, D3–D6, D17, D18,
//! D24, D25; H5, H8): taps, sampled gestures, text, paste, buttons, scroll,
//! and the emulator tab's input sink.

use super::scrcpy::control::{
    self, keycode, KeyAction, Position, TouchAction, META_SHIFT_LEFT_ON, META_SHIFT_ON,
    POINTER_ID_GENERIC_FINGER,
};
use super::scrcpy::session::ScrcpySession;
use crate::contract::{Button, InputEvent, InputSink, Phase, TouchPoint};
use crate::error::{EmulatorError, ErrorCode};
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Replayed gestures last 300 ms by default, in 16 ms steps (D4).
pub const GESTURE_DURATION_MS: u64 = 300;
pub const GESTURE_STEP_MS: u64 = 16;
/// Pixel delta per scroll notch (C3) and the most notches per message.
pub const SCROLL_PIXELS_PER_NOTCH: f64 = 20.0;
pub const SCROLL_MAX_PER_MESSAGE: f64 = 16.0;
/// Paste fallback: chunks, spacing and cap (C5).
pub const TEXT_CHUNK_BYTES: usize = 300;
pub const FALLBACK_CHUNK_PAUSE: Duration = Duration::from_millis(20);
pub const FALLBACK_MAX_BYTES: usize = 32 << 10;
/// `Shift` around a key: SHIFT_ON | SHIFT_LEFT_ON.
pub const META_SHIFT: i32 = META_SHIFT_ON | META_SHIFT_LEFT_ON;

/// The keycode of a button, `None` when Android has no such button.
pub fn button_keycode(button: Button) -> Option<i32> {
    Some(match button {
        Button::Home => keycode::HOME,
        Button::Back => keycode::BACK,
        Button::Recents => keycode::APP_SWITCH,
        Button::Power | Button::Lock => keycode::POWER,
        Button::VolumeUp => keycode::VOLUME_UP,
        Button::VolumeDown => keycode::VOLUME_DOWN,
        Button::Enter => keycode::ENTER,
        Button::Tab => keycode::TAB,
        Button::Backspace => keycode::DEL,
        Button::ForwardDelete => keycode::FORWARD_DEL,
        Button::Up => keycode::DPAD_UP,
        Button::Down => keycode::DPAD_DOWN,
        Button::Left => keycode::DPAD_LEFT,
        Button::Right => keycode::DPAD_RIGHT,
        Button::PageUp => keycode::PAGE_UP,
        Button::PageDown => keycode::PAGE_DOWN,
        Button::LineHome => keycode::MOVE_HOME,
        Button::LineEnd => keycode::MOVE_END,
        Button::SideButton | Button::Siri | Button::SwipeHome => return None,
    })
}

/// The messages of one button press. Back uses `BACK_OR_SCREEN_ON`, which
/// also wakes a dark screen.
pub fn button_messages(button: Button) -> Option<Vec<Vec<u8>>> {
    if button == Button::Back {
        return Some(vec![
            control::back_or_screen_on(KeyAction::Down),
            control::back_or_screen_on(KeyAction::Up),
        ]);
    }
    let code = button_keycode(button)?;
    Some(key_press(code, false))
}

/// Down and up of `code`; with `shift`, SHIFT_LEFT is held around it.
pub fn key_press(code: i32, shift: bool) -> Vec<Vec<u8>> {
    if !shift {
        return vec![
            control::inject_keycode(KeyAction::Down, code, 0, 0),
            control::inject_keycode(KeyAction::Up, code, 0, 0),
        ];
    }
    vec![
        control::inject_keycode(KeyAction::Down, keycode::SHIFT_LEFT, 0, META_SHIFT),
        control::inject_keycode(KeyAction::Down, code, 0, META_SHIFT),
        control::inject_keycode(KeyAction::Up, code, 0, META_SHIFT),
        control::inject_keycode(KeyAction::Up, keycode::SHIFT_LEFT, 0, 0),
    ]
}

/// Whether text can go through `INJECT_TEXT` (printable ASCII, newline,
/// tab); anything else takes the clipboard paste path (H8).
pub fn injectable(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\n' || c == '\t' || (' '..='~').contains(&c))
}

/// A gesture's path, sampled so the finger moves at a steady pace: each
/// segment gets `ceil(duration/16/segments)` steps (Orca's sampling).
pub fn gesture_samples(points: &[TouchPoint], duration_ms: u64) -> Vec<(f64, f64)> {
    let Some(first) = points.first() else {
        return Vec::new();
    };
    let segments = points.len().saturating_sub(1).max(1) as u64;
    let steps = (duration_ms.div_ceil(GESTURE_STEP_MS))
        .div_ceil(segments)
        .max(1);
    let mut samples = vec![(first.x, first.y)];
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        for step in 1..=steps {
            let t = step as f64 / steps as f64;
            samples.push((from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t));
        }
    }
    samples
}

/// Splits a scroll of `notches` into messages of at most ±16.
pub fn scroll_steps(notches: f64) -> Vec<f64> {
    let mut left = if notches.is_finite() { notches } else { 0.0 };
    let mut steps = Vec::new();
    while left.abs() > 1e-9 {
        let step = left.clamp(-SCROLL_MAX_PER_MESSAGE, SCROLL_MAX_PER_MESSAGE);
        steps.push(step);
        left -= step;
    }
    steps
}

/// A US-layout HID usage (keyboard page 0x07) as the tab sends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidKey {
    /// A character to type (already shifted when Shift is down).
    Char(char),
    /// An Android keycode to press.
    Code(i32),
    Shift,
    Ignored,
}

/// Maps a HID usage with the Shift state (C4's table).
pub fn hid_key(usage: u16, shift: bool) -> HidKey {
    const DIGITS: &[u8; 10] = b"1234567890";
    const SHIFTED_DIGITS: &[u8; 10] = b"!@#$%^&*()";
    let pick = |plain: char, shifted: char| HidKey::Char(if shift { shifted } else { plain });
    match usage {
        4..=29 => {
            let c = (b'a' + (usage - 4) as u8) as char;
            HidKey::Char(if shift { c.to_ascii_uppercase() } else { c })
        }
        30..=39 => {
            let i = (usage - 30) as usize;
            pick(DIGITS[i] as char, SHIFTED_DIGITS[i] as char)
        }
        40 => HidKey::Code(keycode::ENTER),
        41 => HidKey::Code(keycode::ESCAPE),
        42 => HidKey::Code(keycode::DEL),
        43 => HidKey::Code(keycode::TAB),
        44 => HidKey::Char(' '),
        45 => pick('-', '_'),
        46 => pick('=', '+'),
        47 => pick('[', '{'),
        48 => pick(']', '}'),
        49 => pick('\\', '|'),
        51 => pick(';', ':'),
        52 => pick('\'', '"'),
        53 => pick('`', '~'),
        54 => pick(',', '<'),
        55 => pick('.', '>'),
        56 => pick('/', '?'),
        74 => HidKey::Code(keycode::MOVE_HOME),
        75 => HidKey::Code(keycode::PAGE_UP),
        76 => HidKey::Code(keycode::FORWARD_DEL),
        77 => HidKey::Code(keycode::MOVE_END),
        78 => HidKey::Code(keycode::PAGE_DOWN),
        79 => HidKey::Code(keycode::DPAD_RIGHT),
        80 => HidKey::Code(keycode::DPAD_LEFT),
        81 => HidKey::Code(keycode::DPAD_DOWN),
        82 => HidKey::Code(keycode::DPAD_UP),
        225 | 229 => HidKey::Shift,
        _ => HidKey::Ignored,
    }
}

fn not_sized() -> EmulatorError {
    EmulatorError::new(
        ErrorCode::NotReady,
        "The Android stream has no video size yet; retry shortly.",
    )
}

/// Input operations on a live session.
pub struct Input<'a> {
    pub session: &'a ScrcpySession,
}

impl Input<'_> {
    fn position(&self, x: f64, y: f64) -> Result<Position, EmulatorError> {
        let (w, h) = self.session.video_size().ok_or_else(not_sized)?;
        Ok(Position::from_normalized(x, y, w, h))
    }

    pub fn touch(
        &self,
        action: TouchAction,
        pointer: u64,
        x: f64,
        y: f64,
    ) -> Result<(), EmulatorError> {
        let position = self.position(x, y)?;
        self.session
            .send(&control::finger(action, pointer, position))
    }

    /// D3: down then up with the generic finger; `hold` between them (D24).
    pub fn tap(&self, x: f64, y: f64, hold: Duration) -> Result<(), EmulatorError> {
        self.touch(TouchAction::Down, POINTER_ID_GENERIC_FINGER, x, y)?;
        if !hold.is_zero() {
            std::thread::sleep(hold);
        }
        self.touch(TouchAction::Up, POINTER_ID_GENERIC_FINGER, x, y)
    }

    /// D4: the whole path over `duration_ms` in 16 ms steps.
    pub fn gesture(&self, points: &[TouchPoint], duration_ms: u64) -> Result<(), EmulatorError> {
        if points.len() < 2 {
            return Err(EmulatorError::invalid_argument(
                "A gesture needs at least 2 points.",
            ));
        }
        let samples = gesture_samples(points, duration_ms);
        let last = samples.len() - 1;
        for (index, (x, y)) in samples.into_iter().enumerate() {
            let action = match index {
                0 => TouchAction::Down,
                i if i == last => TouchAction::Up,
                _ => TouchAction::Move,
            };
            if index > 0 {
                std::thread::sleep(Duration::from_millis(GESTURE_STEP_MS));
            }
            if let Err(err) = self.touch(action, POINTER_ID_GENERIC_FINGER, x, y) {
                if action != TouchAction::Down {
                    let _ = self.touch(TouchAction::Up, POINTER_ID_GENERIC_FINGER, x, y);
                }
                return Err(err);
            }
        }
        Ok(())
    }

    /// `INJECT_TEXT` in 300-byte chunks (ASCII only; see [`injectable`]).
    pub fn inject_text(&self, text: &str) -> Result<(), EmulatorError> {
        for chunk in control::split_text(text, TEXT_CHUNK_BYTES) {
            self.session.send(&control::inject_text(chunk))?;
        }
        Ok(())
    }

    /// C5: the clipboard with paste; without an acknowledgement, the text
    /// goes as `INJECT_TEXT` chunks 20 ms apart (32 KiB at most). Answers the
    /// method that ran.
    pub fn paste(&self, text: &str) -> Result<&'static str, EmulatorError> {
        if self.session.paste(text)? {
            return Ok("clipboard");
        }
        if text.len() > FALLBACK_MAX_BYTES {
            return Err(EmulatorError::new(
                ErrorCode::CommandFailed,
                "The device did not take the clipboard paste, and the text is too long to type.",
            ));
        }
        for (i, chunk) in control::split_text(text, TEXT_CHUNK_BYTES)
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                std::thread::sleep(FALLBACK_CHUNK_PAUSE);
            }
            self.session.send(&control::inject_text(chunk))?;
        }
        Ok("inject_text")
    }

    /// D5: ASCII types as text, anything else pastes. Answers the method.
    pub fn type_text(&self, text: &str) -> Result<&'static str, EmulatorError> {
        if injectable(text) {
            self.inject_text(text)?;
            Ok("inject_text")
        } else {
            self.paste(text)
        }
    }

    pub fn button(&self, button: Button) -> Result<(), EmulatorError> {
        let messages = button_messages(button).ok_or_else(|| {
            EmulatorError::unsupported(format!("Android has no {} button.", button.as_str()))
        })?;
        for message in messages {
            self.session.send(&message)?;
        }
        Ok(())
    }

    /// C3: `INJECT_SCROLL_EVENT` at a point; `notches_x`/`notches_y` follow
    /// Android's axes (positive `y` scrolls up, showing content above).
    pub fn scroll(
        &self,
        x: f64,
        y: f64,
        notches_x: f64,
        notches_y: f64,
    ) -> Result<(), EmulatorError> {
        let position = self.position(x, y)?;
        let xs = scroll_steps(notches_x);
        let ys = scroll_steps(notches_y);
        for i in 0..xs.len().max(ys.len()) {
            let h = xs.get(i).copied().unwrap_or(0.0) as f32;
            let v = ys.get(i).copied().unwrap_or(0.0) as f32;
            self.session
                .send(&control::inject_scroll(position, h, v, 0))?;
        }
        Ok(())
    }
}

/// The tab's input channel: events queue to one worker thread per session,
/// which sends them in order (C1–C6). Pointer ids: one finger uses the
/// generic finger (−2), a pinch uses ids 0 and 1.
///
/// The sink outlives a stream restart (audio or display changes, L7):
/// [`retarget`](Self::retarget) points it at the new session, so the tab
/// keeps the sink it has.
pub struct AndroidInputSink {
    tx: mpsc::Sender<InputEvent>,
    session: Arc<Mutex<Weak<ScrcpySession>>>,
}

impl AndroidInputSink {
    pub fn new(session: &Arc<ScrcpySession>) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<InputEvent>();
        let current = Arc::new(Mutex::new(Arc::downgrade(session)));
        let worker = current.clone();
        let _ = std::thread::Builder::new()
            .name("socode-android-input".into())
            .spawn(move || input_worker(worker, rx));
        Arc::new(AndroidInputSink {
            tx,
            session: current,
        })
    }

    /// Sends later events to `session`.
    pub fn retarget(&self, session: &Arc<ScrcpySession>) {
        *self.session.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(session);
    }
}

impl InputSink for AndroidInputSink {
    fn send(&self, event: InputEvent) -> Result<(), EmulatorError> {
        self.tx.send(event).map_err(|_| {
            EmulatorError::new(
                ErrorCode::HelperFailed,
                "The Android input channel is closed.",
            )
        })
    }
}

#[derive(Default)]
struct Pressed {
    /// Pointer id → last position.
    pointers: BTreeMap<u64, (f64, f64)>,
    /// Keycodes held down.
    keys: Vec<i32>,
    shift: bool,
}

fn pointer_id(index: usize, count: usize) -> u64 {
    if count == 1 {
        POINTER_ID_GENERIC_FINGER
    } else {
        index as u64
    }
}

fn handle_event(
    session: &ScrcpySession,
    pressed: &mut Pressed,
    event: InputEvent,
) -> Result<(), EmulatorError> {
    let input = Input { session };
    match event {
        InputEvent::Touch { fingers } => {
            let count = fingers.len();
            for (index, finger) in fingers.iter().enumerate() {
                let id = pointer_id(index, count);
                let action = match finger.phase {
                    Phase::Begin => TouchAction::Down,
                    Phase::Move => TouchAction::Move,
                    Phase::End => TouchAction::Up,
                };
                input.touch(action, id, finger.x, finger.y)?;
                if action == TouchAction::Up {
                    pressed.pointers.remove(&id);
                } else {
                    pressed.pointers.insert(id, (finger.x, finger.y));
                }
            }
            Ok(())
        }
        InputEvent::Key { frame } => match hid_key(frame.usage, pressed.shift) {
            HidKey::Shift => {
                pressed.shift = frame.down;
                Ok(())
            }
            HidKey::Char(c) => {
                if frame.down {
                    input.inject_text(c.encode_utf8(&mut [0u8; 4]))
                } else {
                    Ok(())
                }
            }
            HidKey::Code(code) => {
                let meta = if pressed.shift { META_SHIFT } else { 0 };
                let action = if frame.down {
                    pressed.keys.push(code);
                    KeyAction::Down
                } else {
                    pressed.keys.retain(|k| *k != code);
                    KeyAction::Up
                };
                session.send(&control::inject_keycode(action, code, 0, meta))
            }
            HidKey::Ignored => Ok(()),
        },
        InputEvent::Text { text } => input.type_text(&text).map(|_| ()),
        InputEvent::Paste { text } => input.paste(&text).map(|_| ()),
        InputEvent::Button { button } => input.button(button),
        InputEvent::ReleaseAll => {
            for (id, (x, y)) in std::mem::take(&mut pressed.pointers) {
                let _ = input.touch(TouchAction::Up, id, x, y);
            }
            for code in std::mem::take(&mut pressed.keys).into_iter().rev() {
                let _ = session.send(&control::inject_keycode(KeyAction::Up, code, 0, 0));
            }
            pressed.shift = false;
            Ok(())
        }
    }
}

/// Runs until the sink is dropped; events for a closed session are
/// dropped (a restart retargets the sink to the next one).
fn input_worker(current: Arc<Mutex<Weak<ScrcpySession>>>, rx: mpsc::Receiver<InputEvent>) {
    let mut pressed = Pressed::default();
    let mut last: *const ScrcpySession = std::ptr::null();
    while let Ok(event) = rx.recv() {
        let session = current.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
        let Some(session) = session else {
            continue;
        };
        if session.is_closed() {
            continue;
        }
        if Arc::as_ptr(&session) != last {
            // Nothing is held down on a new stream.
            last = Arc::as_ptr(&session);
            pressed = Pressed::default();
        }
        if let Err(err) = handle_event(&session, &mut pressed, event) {
            crate::android::probe(|| format!("input failed: {err}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_map_to_keycodes() {
        assert_eq!(button_keycode(Button::Home), Some(3));
        assert_eq!(button_keycode(Button::Recents), Some(187));
        assert_eq!(button_keycode(Button::Lock), Some(26));
        assert_eq!(button_keycode(Button::VolumeDown), Some(25));
        assert_eq!(button_keycode(Button::ForwardDelete), Some(112));
        assert_eq!(button_keycode(Button::LineEnd), Some(123));
        assert_eq!(button_keycode(Button::Siri), None);
        assert_eq!(button_keycode(Button::SwipeHome), None);
        assert_eq!(
            button_messages(Button::Back).unwrap(),
            vec![vec![4, 0], vec![4, 1]]
        );
        let home = button_messages(Button::Home).unwrap();
        assert_eq!(home.len(), 2);
        assert_eq!(home[0], control::inject_keycode(KeyAction::Down, 3, 0, 0));
        let shifted = key_press(keycode::DPAD_LEFT, true);
        assert_eq!(shifted.len(), 4);
        assert_eq!(&shifted[0][2..6], &59i32.to_be_bytes());
        assert_eq!(&shifted[1][10..14], &0x41i32.to_be_bytes());
        assert_eq!(&shifted[3][10..14], &0i32.to_be_bytes());
    }

    #[test]
    fn text_paths() {
        assert!(injectable("Hello, world!\n\tok ~"));
        assert!(injectable(""));
        assert!(!injectable("café"));
        assert!(!injectable("😀"));
        assert!(!injectable("a\rb"));
    }

    #[test]
    fn gestures_are_sampled_evenly() {
        let points = [
            TouchPoint::new(Phase::Begin, 0.5, 0.8),
            TouchPoint::new(Phase::End, 0.5, 0.2),
        ];
        let samples = gesture_samples(&points, 300);
        // 300 ms / 16 ms = 19 steps for one segment, plus the start.
        assert_eq!(samples.len(), 20);
        assert_eq!(samples[0], (0.5, 0.8));
        assert!((samples[19].1 - 0.2).abs() < 1e-12);
        let three = [
            TouchPoint::new(Phase::Begin, 0.0, 0.0),
            TouchPoint::new(Phase::Move, 0.5, 0.0),
            TouchPoint::new(Phase::End, 1.0, 0.0),
        ];
        let samples = gesture_samples(&three, 300);
        assert_eq!(samples.len(), 1 + 2 * 10);
        assert_eq!(samples[10], (0.5, 0.0));
        assert!(gesture_samples(&[], 300).is_empty());
        assert_eq!(gesture_samples(&points, 0).len(), 2);
    }

    #[test]
    fn scroll_splits_at_sixteen() {
        assert_eq!(scroll_steps(3.0), vec![3.0]);
        assert_eq!(scroll_steps(-40.0), vec![-16.0, -16.0, -8.0]);
        assert!(scroll_steps(0.0).is_empty());
        assert!(scroll_steps(f64::NAN).is_empty());
    }

    #[test]
    fn hid_usages_follow_the_us_table() {
        assert_eq!(hid_key(4, false), HidKey::Char('a'));
        assert_eq!(hid_key(29, true), HidKey::Char('Z'));
        assert_eq!(hid_key(30, false), HidKey::Char('1'));
        assert_eq!(hid_key(39, false), HidKey::Char('0'));
        assert_eq!(hid_key(31, true), HidKey::Char('@'));
        assert_eq!(hid_key(44, true), HidKey::Char(' '));
        assert_eq!(hid_key(52, true), HidKey::Char('"'));
        assert_eq!(hid_key(56, false), HidKey::Char('/'));
        assert_eq!(hid_key(40, false), HidKey::Code(66));
        assert_eq!(hid_key(42, false), HidKey::Code(67));
        assert_eq!(hid_key(76, false), HidKey::Code(112));
        assert_eq!(hid_key(82, false), HidKey::Code(19));
        assert_eq!(hid_key(225, false), HidKey::Shift);
        assert_eq!(hid_key(50, false), HidKey::Ignored);
        assert_eq!(pointer_id(0, 1), POINTER_ID_GENERIC_FINGER);
        assert_eq!(pointer_id(1, 2), 1);
    }
}
