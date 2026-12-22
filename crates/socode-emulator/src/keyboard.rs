//! The US keyboard as USB HID usages (page 0x07), shared by the emulator
//! tab's keyboard capture and paste (C4, C5) and the agents' typing (D5).
//!
//! The table follows Orca's `src/shared/emulator/emulator-keyboard-frame.ts`
//! (rules only, no code copied): letters and digits, the US punctuation with
//! and without Shift, and the editing keys. Shift is its own frame around
//! the key (usage 225), which is what the simulator's
//! `IndigoHIDMessageForKeyboardArbitrary` expects. Anything outside the
//! table is not typed: other layouts and non-ASCII text are open question 9
//! and 26 in task.md.

use crate::contract::{Button, KeyFrame};

pub const LEFT_CONTROL: u16 = 0xE0;
pub const LEFT_SHIFT: u16 = 0xE1;
pub const LEFT_ALT: u16 = 0xE2;
/// Command on a Mac keyboard.
pub const LEFT_GUI: u16 = 0xE3;

pub const ENTER: u16 = 40;
pub const ESCAPE: u16 = 41;
pub const BACKSPACE: u16 = 42;
pub const TAB: u16 = 43;
pub const SPACE: u16 = 44;
pub const HOME: u16 = 74;
pub const PAGE_UP: u16 = 75;
/// Forward delete.
pub const DELETE: u16 = 76;
pub const END: u16 = 77;
pub const PAGE_DOWN: u16 = 78;
pub const RIGHT: u16 = 79;
pub const LEFT: u16 = 80;
pub const DOWN: u16 = 81;
pub const UP: u16 = 82;
/// The letter V, for the paste chord.
pub const KEY_V: u16 = 0x19;

/// Paste and agent text: at most this many UTF-8 bytes (C5).
pub const MAX_TEXT_BYTES: usize = 4096;
/// Paste sends this many frames, then pauses (C5).
pub const FRAMES_PER_CHUNK: usize = 48;
/// Frames are sent this far apart; CoreSimulator drops events that share a
/// tick (C4).
pub const FRAME_INTERVAL_MS: u64 = 4;

/// The usage of a character and whether it needs Shift, on a US layout.
/// `'\n'` is Enter and `'\t'` is Tab; `'\r'` has none (callers skip it).
pub fn char_usage(c: char) -> Option<(u16, bool)> {
    Some(match c {
        'a'..='z' => (4 + (c as u16 - 'a' as u16), false),
        'A'..='Z' => (4 + (c as u16 - 'A' as u16), true),
        '1'..='9' => (30 + (c as u16 - '1' as u16), false),
        '0' => (39, false),
        '!' => (30, true),
        '@' => (31, true),
        '#' => (32, true),
        '$' => (33, true),
        '%' => (34, true),
        '^' => (35, true),
        '&' => (36, true),
        '*' => (37, true),
        '(' => (38, true),
        ')' => (39, true),
        '\n' => (ENTER, false),
        '\t' => (TAB, false),
        ' ' => (SPACE, false),
        '-' => (45, false),
        '_' => (45, true),
        '=' => (46, false),
        '+' => (46, true),
        '[' => (47, false),
        '{' => (47, true),
        ']' => (48, false),
        '}' => (48, true),
        '\\' => (49, false),
        '|' => (49, true),
        ';' => (51, false),
        ':' => (51, true),
        '\'' => (52, false),
        '"' => (52, true),
        '`' => (53, false),
        '~' => (53, true),
        ',' => (54, false),
        '<' => (54, true),
        '.' => (55, false),
        '>' => (55, true),
        '/' => (56, false),
        '?' => (56, true),
        _ => return None,
    })
}

/// A named key as GPUI's `Keystroke.key` spells it ("enter", "pageup",
/// "delete", ...). Single characters go through [`char_usage`].
pub fn named_key_usage(name: &str) -> Option<u16> {
    Some(match name {
        "enter" | "return" => ENTER,
        "escape" => ESCAPE,
        "backspace" => BACKSPACE,
        "tab" => TAB,
        "space" => SPACE,
        "home" => HOME,
        "pageup" => PAGE_UP,
        "delete" => DELETE,
        "end" => END,
        "pagedown" => PAGE_DOWN,
        "right" => RIGHT,
        "left" => LEFT,
        "down" => DOWN,
        "up" => UP,
        _ => return None,
    })
}

/// The editing buttons that are keyboard keys on iOS (D18).
pub fn button_usage(button: Button) -> Option<u16> {
    Some(match button {
        Button::Enter => ENTER,
        Button::Tab => TAB,
        Button::Backspace => BACKSPACE,
        Button::ForwardDelete => DELETE,
        Button::Up => UP,
        Button::Down => DOWN,
        Button::Left => LEFT,
        Button::Right => RIGHT,
        Button::PageUp => PAGE_UP,
        Button::PageDown => PAGE_DOWN,
        Button::LineHome => HOME,
        Button::LineEnd => END,
        _ => return None,
    })
}

/// One key press: Shift down, key down, key up, Shift up (without Shift
/// only the key).
pub fn press_frames(usage: u16, shift: bool) -> Vec<KeyFrame> {
    chord_frames(if shift { &[LEFT_SHIFT] } else { &[] }, usage)
}

/// Modifiers pressed in order around the key and released in reverse.
pub fn chord_frames(modifiers: &[u16], usage: u16) -> Vec<KeyFrame> {
    let mut frames = Vec::with_capacity(2 + 2 * modifiers.len());
    frames.extend(modifiers.iter().map(|m| KeyFrame::down(*m)));
    frames.push(KeyFrame::down(usage));
    frames.push(KeyFrame::up(usage));
    frames.extend(modifiers.iter().rev().map(|m| KeyFrame::up(*m)));
    frames
}

/// A character the US table cannot type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Untypable(pub char);

impl std::fmt::Display for Untypable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} (U+{:04X})", self.0, self.0 as u32)
    }
}

/// Whether every character of `text` can be typed with the US table
/// (`'\r'` is skipped).
pub fn is_typable(text: &str) -> bool {
    text.chars().all(|c| c == '\r' || char_usage(c).is_some())
}

/// The frames that type `text`, checked as a whole before any frame is
/// made: the first character outside the table fails the whole text, so
/// nothing is half typed. `'\r'` is skipped (a pasted CRLF types one Enter).
pub fn text_frames(text: &str) -> Result<Vec<KeyFrame>, Untypable> {
    let mut frames = Vec::with_capacity(text.len() * 2);
    for c in text.chars() {
        if c == '\r' {
            continue;
        }
        let (usage, shift) = char_usage(c).ok_or(Untypable(c))?;
        frames.extend(press_frames(usage, shift));
    }
    Ok(frames)
}

/// Releases for every usage still pressed, newest first (C9).
pub fn release_frames(pressed: &[u16]) -> Vec<KeyFrame> {
    pressed.iter().rev().map(|u| KeyFrame::up(*u)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_shift() {
        assert_eq!(char_usage('a'), Some((4, false)));
        assert_eq!(char_usage('z'), Some((29, false)));
        assert_eq!(char_usage('A'), Some((4, true)));
        assert_eq!(char_usage('Z'), Some((29, true)));
        assert_eq!(char_usage('1'), Some((30, false)));
        assert_eq!(char_usage('9'), Some((38, false)));
        assert_eq!(char_usage('0'), Some((39, false)));
        assert_eq!(char_usage('!'), Some((30, true)));
        assert_eq!(char_usage(')'), Some((39, true)));
    }

    #[test]
    fn the_whole_us_punctuation_table() {
        let table = [
            ('\n', 40, false),
            ('\t', 43, false),
            (' ', 44, false),
            ('-', 45, false),
            ('_', 45, true),
            ('=', 46, false),
            ('+', 46, true),
            ('[', 47, false),
            ('{', 47, true),
            (']', 48, false),
            ('}', 48, true),
            ('\\', 49, false),
            ('|', 49, true),
            (';', 51, false),
            (':', 51, true),
            ('\'', 52, false),
            ('"', 52, true),
            ('`', 53, false),
            ('~', 53, true),
            (',', 54, false),
            ('<', 54, true),
            ('.', 55, false),
            ('>', 55, true),
            ('/', 56, false),
            ('?', 56, true),
            ('@', 31, true),
            ('#', 32, true),
            ('$', 33, true),
            ('%', 34, true),
            ('^', 35, true),
            ('&', 36, true),
            ('*', 37, true),
            ('(', 38, true),
        ];
        for (c, usage, shift) in table {
            assert_eq!(char_usage(c), Some((usage, shift)), "{c:?}");
        }
        // Every printable ASCII character is typable.
        assert!((0x20u8..0x7F).all(|b| char_usage(b as char).is_some()));
        for c in ['ş', 'é', '€', '\u{1F600}', '\r', '\u{7F}'] {
            assert_eq!(char_usage(c), None, "{c:?}");
        }
    }

    #[test]
    fn named_keys_and_buttons() {
        for (name, usage) in [
            ("enter", 40),
            ("escape", 41),
            ("backspace", 42),
            ("tab", 43),
            ("space", 44),
            ("home", 74),
            ("pageup", 75),
            ("delete", 76),
            ("end", 77),
            ("pagedown", 78),
            ("right", 79),
            ("left", 80),
            ("down", 81),
            ("up", 82),
        ] {
            assert_eq!(named_key_usage(name), Some(usage), "{name}");
        }
        assert_eq!(named_key_usage("f13"), None);
        assert_eq!(button_usage(Button::Enter), Some(ENTER));
        assert_eq!(button_usage(Button::ForwardDelete), Some(DELETE));
        assert_eq!(button_usage(Button::LineHome), Some(HOME));
        assert_eq!(button_usage(Button::LineEnd), Some(END));
        assert_eq!(button_usage(Button::Home), None);
        assert_eq!(button_usage(Button::VolumeUp), None);
    }

    #[test]
    fn text_becomes_frames_with_shift_around_the_key() {
        let frames = text_frames("aB\r\n").unwrap();
        assert_eq!(
            frames,
            vec![
                KeyFrame::down(4),
                KeyFrame::up(4),
                KeyFrame::down(LEFT_SHIFT),
                KeyFrame::down(5),
                KeyFrame::up(5),
                KeyFrame::up(LEFT_SHIFT),
                KeyFrame::down(ENTER),
                KeyFrame::up(ENTER),
            ]
        );
        assert_eq!(text_frames("ok ş"), Err(Untypable('ş')));
        assert_eq!(Untypable('ş').to_string(), "'ş' (U+015F)");
        assert!(is_typable("Hello, world!\r\n"));
        assert!(!is_typable("naïve"));
        assert!(text_frames("").unwrap().is_empty());
    }

    #[test]
    fn chords_release_in_reverse() {
        assert_eq!(
            chord_frames(&[LEFT_GUI, LEFT_SHIFT], KEY_V),
            vec![
                KeyFrame::down(LEFT_GUI),
                KeyFrame::down(LEFT_SHIFT),
                KeyFrame::down(KEY_V),
                KeyFrame::up(KEY_V),
                KeyFrame::up(LEFT_SHIFT),
                KeyFrame::up(LEFT_GUI),
            ]
        );
        assert_eq!(
            release_frames(&[LEFT_SHIFT, 4]),
            vec![KeyFrame::up(4), KeyFrame::up(LEFT_SHIFT)]
        );
    }
}
