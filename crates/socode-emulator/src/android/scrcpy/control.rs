//! scrcpy v5.1 control messages, client to server and back (big-endian),
//! written after scrcpy's `app/src/control_msg.c` and
//! `app/src/device_msg.c` (Apache-2.0); see "scrcpy wire protocol" in
//! task.md. Never send a type the pinned server lacks: an unknown type makes
//! it throw.

use crate::error::EmulatorError;

pub const TYPE_INJECT_KEYCODE: u8 = 0;
pub const TYPE_INJECT_TEXT: u8 = 1;
pub const TYPE_INJECT_TOUCH_EVENT: u8 = 2;
pub const TYPE_INJECT_SCROLL_EVENT: u8 = 3;
pub const TYPE_BACK_OR_SCREEN_ON: u8 = 4;
pub const TYPE_EXPAND_NOTIFICATION_PANEL: u8 = 5;
pub const TYPE_EXPAND_SETTINGS_PANEL: u8 = 6;
pub const TYPE_COLLAPSE_PANELS: u8 = 7;
pub const TYPE_GET_CLIPBOARD: u8 = 8;
pub const TYPE_SET_CLIPBOARD: u8 = 9;
pub const TYPE_SET_DISPLAY_POWER: u8 = 10;
pub const TYPE_ROTATE_DEVICE: u8 = 11;
pub const TYPE_OPEN_HARD_KEYBOARD_SETTINGS: u8 = 15;
pub const TYPE_START_APP: u8 = 16;
pub const TYPE_RESET_VIDEO: u8 = 17;

/// The server keeps at most this many bytes of injected text per message.
pub const INJECT_TEXT_MAX: usize = 300;
/// The largest clipboard text a `SET_CLIPBOARD` may carry (2^18 − 14).
pub const CLIPBOARD_TEXT_MAX: usize = (1 << 18) - 14;
/// The largest clipboard text the device sends (2^18 − 5).
pub const DEVICE_CLIPBOARD_MAX: usize = (1 << 18) - 5;

/// Pointer ids (u64 on the wire).
pub const POINTER_ID_MOUSE: u64 = -1i64 as u64;
pub const POINTER_ID_GENERIC_FINGER: u64 = -2i64 as u64;
pub const POINTER_ID_VIRTUAL_MOUSE: u64 = -3i64 as u64;
pub const POINTER_ID_VIRTUAL_FINGER: u64 = -4i64 as u64;

/// Android `KeyEvent` meta state bits.
pub const META_SHIFT_ON: i32 = 0x01;
pub const META_ALT_ON: i32 = 0x02;
pub const META_ALT_LEFT_ON: i32 = 0x10;
pub const META_SHIFT_LEFT_ON: i32 = 0x40;
pub const META_CTRL_ON: i32 = 0x1000;
pub const META_CTRL_LEFT_ON: i32 = 0x2000;
pub const META_META_ON: i32 = 0x10000;

/// Android keycodes SOCode sends.
pub mod keycode {
    pub const HOME: i32 = 3;
    pub const BACK: i32 = 4;
    pub const DPAD_UP: i32 = 19;
    pub const DPAD_DOWN: i32 = 20;
    pub const DPAD_LEFT: i32 = 21;
    pub const DPAD_RIGHT: i32 = 22;
    pub const VOLUME_UP: i32 = 24;
    pub const VOLUME_DOWN: i32 = 25;
    pub const POWER: i32 = 26;
    pub const A: i32 = 29;
    pub const SHIFT_LEFT: i32 = 59;
    pub const TAB: i32 = 61;
    pub const ENTER: i32 = 66;
    pub const DEL: i32 = 67;
    pub const MENU: i32 = 82;
    pub const PAGE_UP: i32 = 92;
    pub const PAGE_DOWN: i32 = 93;
    pub const ESCAPE: i32 = 111;
    pub const FORWARD_DEL: i32 = 112;
    pub const MOVE_HOME: i32 = 122;
    pub const MOVE_END: i32 = 123;
    pub const APP_SWITCH: i32 = 187;
    pub const SLEEP: i32 = 223;
    pub const WAKEUP: i32 = 224;
    pub const CUT: i32 = 277;
    pub const COPY: i32 = 278;
    pub const PASTE: i32 = 279;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum KeyAction {
    Down = 0,
    Up = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TouchAction {
    Down = 0,
    Up = 1,
    Move = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CopyKey {
    None = 0,
    Copy = 1,
    Cut = 2,
}

/// A point in video pixels with the video size it refers to; the server
/// drops events whose size is not the current session size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
}

impl Position {
    /// Maps normalized 0..1 coordinates into a `width` x `height` video:
    /// `clamp(round(n·dim), 0, dim−1)`.
    pub fn from_normalized(x: f64, y: f64, width: u32, height: u32) -> Position {
        let pixel = |n: f64, dim: u32| -> i32 {
            let max = dim.saturating_sub(1) as f64;
            let n = if n.is_finite() { n } else { 0.0 };
            (n * dim as f64).round().clamp(0.0, max) as i32
        };
        Position {
            x: pixel(x, width),
            y: pixel(y, height),
            width: width.min(u16::MAX as u32) as u16,
            height: height.min(u16::MAX as u32) as u16,
        }
    }

    fn write(&self, buf: &mut Vec<u8>) {
        buf.extend_from_slice(&self.x.to_be_bytes());
        buf.extend_from_slice(&self.y.to_be_bytes());
        buf.extend_from_slice(&self.width.to_be_bytes());
        buf.extend_from_slice(&self.height.to_be_bytes());
    }
}

/// `sc_float_to_u16fp`: 0..1 to u16 fixed point, 1.0 → 0xFFFF.
pub fn float_to_u16fp(f: f32) -> u16 {
    let f = f.clamp(0.0, 1.0);
    let u = (f * 65536.0) as u32;
    u.min(0xFFFF) as u16
}

/// `sc_float_to_i16fp`: −1..1 to i16 fixed point, 1.0 → 0x7FFF.
pub fn float_to_i16fp(f: f32) -> i16 {
    let f = f.clamp(-1.0, 1.0);
    let i = (f * 32768.0) as i32;
    i.clamp(-0x8000, 0x7FFF) as i16
}

pub fn inject_keycode(action: KeyAction, keycode: i32, repeat: i32, metastate: i32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(14);
    buf.push(TYPE_INJECT_KEYCODE);
    buf.push(action as u8);
    buf.extend_from_slice(&keycode.to_be_bytes());
    buf.extend_from_slice(&repeat.to_be_bytes());
    buf.extend_from_slice(&metastate.to_be_bytes());
    buf
}

/// Cuts `text` to at most `max` bytes at a character boundary.
pub fn truncate_utf8(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `INJECT_TEXT`; text over 300 bytes is cut at a character boundary (send
/// longer text through [`split_text`]).
pub fn inject_text(text: &str) -> Vec<u8> {
    let text = truncate_utf8(text, INJECT_TEXT_MAX);
    let mut buf = Vec::with_capacity(5 + text.len());
    buf.push(TYPE_INJECT_TEXT);
    buf.extend_from_slice(&(text.len() as u32).to_be_bytes());
    buf.extend_from_slice(text.as_bytes());
    buf
}

/// Splits text into chunks of at most `max` UTF-8 bytes without breaking a
/// code point.
pub fn split_text(text: &str, max: usize) -> Vec<&str> {
    let max = max.max(4);
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let chunk = truncate_utf8(rest, max);
        chunks.push(chunk);
        rest = &rest[chunk.len()..];
    }
    chunks
}

/// `INJECT_TOUCH_EVENT` (32 bytes). Fingers send `action_button = buttons = 0`.
pub fn inject_touch(
    action: TouchAction,
    pointer_id: u64,
    position: Position,
    pressure: f32,
    action_button: u32,
    buttons: u32,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(32);
    buf.push(TYPE_INJECT_TOUCH_EVENT);
    buf.push(action as u8);
    buf.extend_from_slice(&pointer_id.to_be_bytes());
    position.write(&mut buf);
    buf.extend_from_slice(&float_to_u16fp(pressure).to_be_bytes());
    buf.extend_from_slice(&action_button.to_be_bytes());
    buf.extend_from_slice(&buttons.to_be_bytes());
    buf
}

/// A finger touch: pressure 1.0 while down and moving, 0 on up.
pub fn finger(action: TouchAction, pointer_id: u64, position: Position) -> Vec<u8> {
    let pressure = if action == TouchAction::Up { 0.0 } else { 1.0 };
    inject_touch(action, pointer_id, position, pressure, 0, 0)
}

/// `INJECT_SCROLL_EVENT` (21 bytes); `hscroll` and `vscroll` in −16..16.
pub fn inject_scroll(position: Position, hscroll: f32, vscroll: f32, buttons: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(21);
    buf.push(TYPE_INJECT_SCROLL_EVENT);
    position.write(&mut buf);
    buf.extend_from_slice(&float_to_i16fp(hscroll / 16.0).to_be_bytes());
    buf.extend_from_slice(&float_to_i16fp(vscroll / 16.0).to_be_bytes());
    buf.extend_from_slice(&buttons.to_be_bytes());
    buf
}

pub fn back_or_screen_on(action: KeyAction) -> Vec<u8> {
    vec![TYPE_BACK_OR_SCREEN_ON, action as u8]
}

pub fn expand_notification_panel() -> Vec<u8> {
    vec![TYPE_EXPAND_NOTIFICATION_PANEL]
}

pub fn expand_settings_panel() -> Vec<u8> {
    vec![TYPE_EXPAND_SETTINGS_PANEL]
}

pub fn collapse_panels() -> Vec<u8> {
    vec![TYPE_COLLAPSE_PANELS]
}

pub fn get_clipboard(copy_key: CopyKey) -> Vec<u8> {
    vec![TYPE_GET_CLIPBOARD, copy_key as u8]
}

/// `SET_CLIPBOARD`; `sequence` 0 asks for no acknowledgement.
pub fn set_clipboard(sequence: u64, paste: bool, text: &str) -> Result<Vec<u8>, EmulatorError> {
    if text.len() > CLIPBOARD_TEXT_MAX {
        return Err(EmulatorError::invalid_argument(format!(
            "Clipboard text is {} bytes; the most is {CLIPBOARD_TEXT_MAX}.",
            text.len()
        )));
    }
    let mut buf = Vec::with_capacity(14 + text.len());
    buf.push(TYPE_SET_CLIPBOARD);
    buf.extend_from_slice(&sequence.to_be_bytes());
    buf.push(paste as u8);
    buf.extend_from_slice(&(text.len() as u32).to_be_bytes());
    buf.extend_from_slice(text.as_bytes());
    Ok(buf)
}

pub fn set_display_power(on: bool) -> Vec<u8> {
    vec![TYPE_SET_DISPLAY_POWER, on as u8]
}

pub fn rotate_device() -> Vec<u8> {
    vec![TYPE_ROTATE_DEVICE]
}

pub fn open_hard_keyboard_settings() -> Vec<u8> {
    vec![TYPE_OPEN_HARD_KEYBOARD_SETTINGS]
}

/// `START_APP`: a package name (≤ 255 bytes); `+` first force-stops it,
/// `?` searches by label.
pub fn start_app(name: &str) -> Result<Vec<u8>, EmulatorError> {
    if name.is_empty() || name.len() > 255 {
        return Err(EmulatorError::invalid_argument(
            "An app name for START_APP must be 1 to 255 bytes.",
        ));
    }
    let mut buf = Vec::with_capacity(2 + name.len());
    buf.push(TYPE_START_APP);
    buf.push(name.len() as u8);
    buf.extend_from_slice(name.as_bytes());
    Ok(buf)
}

pub fn reset_video() -> Vec<u8> {
    vec![TYPE_RESET_VIDEO]
}

/// A message from the server on the control socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceMessage {
    Clipboard(String),
    AckClipboard(u64),
    UhidOutput { id: u16, data: Vec<u8> },
}

/// Reads device messages from the control socket's byte stream.
#[derive(Debug, Default)]
pub struct DeviceMessageParser {
    buf: Vec<u8>,
}

impl DeviceMessageParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds bytes; answers complete messages, or an error on an unknown type
    /// or an oversized clipboard (desync).
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<DeviceMessage>, String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let Some(&kind) = self.buf.first() else {
                return Ok(out);
            };
            let used = match kind {
                0 => {
                    if self.buf.len() < 5 {
                        return Ok(out);
                    }
                    let len = u32::from_be_bytes(self.buf[1..5].try_into().unwrap()) as usize;
                    if len > DEVICE_CLIPBOARD_MAX {
                        return Err(format!("device clipboard message of {len} bytes"));
                    }
                    if self.buf.len() < 5 + len {
                        return Ok(out);
                    }
                    let text = String::from_utf8_lossy(&self.buf[5..5 + len]).into_owned();
                    out.push(DeviceMessage::Clipboard(text));
                    5 + len
                }
                1 => {
                    if self.buf.len() < 9 {
                        return Ok(out);
                    }
                    let sequence = u64::from_be_bytes(self.buf[1..9].try_into().unwrap());
                    out.push(DeviceMessage::AckClipboard(sequence));
                    9
                }
                2 => {
                    if self.buf.len() < 5 {
                        return Ok(out);
                    }
                    let id = u16::from_be_bytes([self.buf[1], self.buf[2]]);
                    let len = u16::from_be_bytes([self.buf[3], self.buf[4]]) as usize;
                    if self.buf.len() < 5 + len {
                        return Ok(out);
                    }
                    out.push(DeviceMessage::UhidOutput {
                        id,
                        data: self.buf[5..5 + len].to_vec(),
                    });
                    5 + len
                }
                other => return Err(format!("unknown device message type {other}")),
            };
            self.buf.drain(..used);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos() -> Position {
        Position {
            x: 100,
            y: 200,
            width: 1080,
            height: 2400,
        }
    }

    #[test]
    fn keycode_is_14_bytes() {
        let msg = inject_keycode(
            KeyAction::Up,
            keycode::ENTER,
            0,
            META_SHIFT_ON | META_SHIFT_LEFT_ON,
        );
        assert_eq!(msg, vec![0, 1, 0, 0, 0, 66, 0, 0, 0, 0, 0, 0, 0, 0x41]);
    }

    #[test]
    fn touch_down_move_up_layout() {
        let down = finger(TouchAction::Down, POINTER_ID_GENERIC_FINGER, pos());
        assert_eq!(down.len(), 32);
        assert_eq!(
            down,
            vec![
                2, 0, // type, action
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE, // pointer -2
                0, 0, 0, 100, 0, 0, 0, 200, // x, y
                0x04, 0x38, 0x09, 0x60, // 1080, 2400
                0xFF, 0xFF, // pressure 1.0
                0, 0, 0, 0, 0, 0, 0, 0 // action button, buttons
            ]
        );
        let moved = finger(TouchAction::Move, POINTER_ID_GENERIC_FINGER, pos());
        assert_eq!(moved[1], 2);
        assert_eq!(&moved[22..24], &[0xFF, 0xFF], "move keeps pressure");
        let up = finger(TouchAction::Up, POINTER_ID_GENERIC_FINGER, pos());
        assert_eq!(up[1], 1);
        assert_eq!(&up[22..24], &[0, 0], "up clears pressure");
        let mouse = inject_touch(TouchAction::Down, POINTER_ID_MOUSE, pos(), 0.5, 1, 1);
        assert_eq!(&mouse[2..10], &[0xFF; 8]);
        assert_eq!(&mouse[22..24], &[0x80, 0x00]);
        assert_eq!(&mouse[24..32], &[0, 0, 0, 1, 0, 0, 0, 1]);
    }

    #[test]
    fn scroll_is_21_bytes_in_fixed_point() {
        let msg = inject_scroll(pos(), 0.0, -16.0, 0);
        assert_eq!(msg.len(), 21);
        assert_eq!(msg[0], 3);
        assert_eq!(&msg[13..15], &[0, 0]);
        assert_eq!(&msg[15..17], &[0x80, 0x00]);
        let up = inject_scroll(pos(), 8.0, 16.0, 0);
        assert_eq!(&up[13..15], &[0x40, 0x00]);
        assert_eq!(&up[15..17], &[0x7F, 0xFF]);
        let clamped = inject_scroll(pos(), 100.0, -100.0, 0);
        assert_eq!(&clamped[13..17], &[0x7F, 0xFF, 0x80, 0x00]);
        assert_eq!(float_to_i16fp(1.0 / 16.0), 2048);
    }

    #[test]
    fn text_counts_utf8_bytes_and_never_splits_a_code_point() {
        let msg = inject_text("hé");
        assert_eq!(msg, vec![1, 0, 0, 0, 3, b'h', 0xC3, 0xA9]);
        let long = "ş".repeat(200); // 400 bytes
        let msg = inject_text(&long);
        assert_eq!(u32::from_be_bytes(msg[1..5].try_into().unwrap()), 300);
        let text = "aş😀".repeat(50);
        let chunks = split_text(&text, 7);
        assert!(chunks.iter().all(|c| c.len() <= 7));
        assert_eq!(chunks.concat(), text);
        assert!(split_text("", 300).is_empty());
        assert_eq!(truncate_utf8("😀", 3), "");
    }

    #[test]
    fn small_messages() {
        assert_eq!(back_or_screen_on(KeyAction::Down), vec![4, 0]);
        assert_eq!(back_or_screen_on(KeyAction::Up), vec![4, 1]);
        assert_eq!(expand_notification_panel(), vec![5]);
        assert_eq!(expand_settings_panel(), vec![6]);
        assert_eq!(collapse_panels(), vec![7]);
        assert_eq!(get_clipboard(CopyKey::Cut), vec![8, 2]);
        assert_eq!(set_display_power(true), vec![10, 1]);
        assert_eq!(rotate_device(), vec![11]);
        assert_eq!(open_hard_keyboard_settings(), vec![15]);
        assert_eq!(reset_video(), vec![17]);
        assert_eq!(start_app("+com.x").unwrap(), b"\x10\x06+com.x".to_vec());
        assert!(start_app("").is_err());
        let clip = set_clipboard(7, true, "ok").unwrap();
        assert_eq!(
            clip,
            vec![9, 0, 0, 0, 0, 0, 0, 0, 7, 1, 0, 0, 0, 2, b'o', b'k']
        );
        assert_eq!(clip.len(), 14 + 2);
        assert!(set_clipboard(1, true, &"a".repeat(CLIPBOARD_TEXT_MAX + 1)).is_err());
    }

    #[test]
    fn positions_clamp_to_the_last_pixel() {
        assert_eq!(
            Position::from_normalized(0.5, 1.0, 1080, 2400),
            Position {
                x: 540,
                y: 2399,
                width: 1080,
                height: 2400
            }
        );
        let p = Position::from_normalized(-1.0, f64::NAN, 100, 100);
        assert_eq!((p.x, p.y), (0, 0));
    }

    #[test]
    fn device_messages_one_byte_at_a_time() {
        let mut stream = vec![0, 0, 0, 0, 3, b'a', b'b', b'c'];
        stream.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0, 9]);
        stream.extend_from_slice(&[2, 0, 1, 0, 2, 0xAA, 0xBB]);
        let mut parser = DeviceMessageParser::new();
        let mut got = Vec::new();
        for byte in &stream {
            got.extend(parser.feed(std::slice::from_ref(byte)).unwrap());
        }
        assert_eq!(
            got,
            vec![
                DeviceMessage::Clipboard("abc".into()),
                DeviceMessage::AckClipboard(9),
                DeviceMessage::UhidOutput {
                    id: 1,
                    data: vec![0xAA, 0xBB]
                }
            ]
        );
        assert!(DeviceMessageParser::new().feed(&[7]).is_err());
        assert!(DeviceMessageParser::new()
            .feed(&[0, 0xFF, 0xFF, 0xFF, 0xFF])
            .is_err());
    }
}
