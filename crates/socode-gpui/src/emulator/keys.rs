//! Keyboard capture on the emulator screen (task.md C4, C13).
//!
//! Follows Orca's `use-emulator-screen-keyboard.ts` (rules only). The
//! focused screen first takes keys only after Enter or Space (or a click),
//! so tabbing through the app never types into the device by accident;
//! Escape gives the keyboard back and is never sent. App shortcuts (with
//! Cmd, Ctrl or Alt) and IME composition always pass through. Keys become
//! USB HID frames from the US table in `socode_emulator::keyboard`; a key
//! outside it passes through untouched.

use socode_emulator::contract::KeyFrame;
use socode_emulator::keyboard::{char_usage, named_key_usage, press_frames};

/// A key press as GPUI reports it.
#[derive(Clone, Copy, Debug)]
pub struct KeyInput<'a> {
    /// `Keystroke.key`: "a", "enter", "escape", "pageup", "f1", ...
    pub key: &'a str,
    /// The typed character ("A" or "!" with Shift), when there is one.
    pub key_char: Option<&'a str>,
    pub shift: bool,
    pub command: bool,
    pub control: bool,
    pub alt: bool,
}

#[derive(Debug, PartialEq)]
pub enum KeyOutcome {
    /// Not ours: let the app handle it.
    PassThrough,
    /// Enter or Space started capture; swallow the key.
    StartCapture,
    /// Escape gave the keyboard back; swallow the key.
    ReleaseCapture,
    /// Send these frames to the device and swallow the key.
    Send(Vec<KeyFrame>),
}

/// Whether the screen has the keyboard.
#[derive(Debug, Default)]
pub struct KeyCapture {
    capturing: bool,
}

impl KeyCapture {
    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    /// Takes the keyboard (a click on the screen).
    pub fn start(&mut self) {
        self.capturing = true;
    }

    /// Gives the keyboard back (blur, lost connection). The caller also
    /// cancels a running paste.
    pub fn release(&mut self) {
        self.capturing = false;
    }

    /// What a key press on the focused screen does.
    pub fn key_down(&mut self, input: &KeyInput, composing: bool) -> KeyOutcome {
        if composing || input.command || input.control || input.alt {
            return KeyOutcome::PassThrough;
        }
        if input.key == "escape" {
            if !self.capturing {
                return KeyOutcome::PassThrough;
            }
            self.capturing = false;
            return KeyOutcome::ReleaseCapture;
        }
        if !self.capturing {
            if matches!(input.key, "enter" | "space") {
                self.capturing = true;
                return KeyOutcome::StartCapture;
            }
            return KeyOutcome::PassThrough;
        }
        if let Some(usage) = named_key_usage(input.key) {
            return KeyOutcome::Send(press_frames(usage, input.shift));
        }
        let (text, from_key) = match input.key_char {
            Some(c) => (c, false),
            None => (input.key, true),
        };
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return KeyOutcome::PassThrough;
        };
        match char_usage(c) {
            // Without a typed character the key name is unshifted ("a"), so
            // Shift comes from the modifiers.
            Some((usage, shift)) => {
                KeyOutcome::Send(press_frames(usage, shift || (from_key && input.shift)))
            }
            None => KeyOutcome::PassThrough,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_emulator::keyboard::{ESCAPE, LEFT_SHIFT};

    fn key(key: &str) -> KeyInput<'_> {
        KeyInput {
            key,
            key_char: None,
            shift: false,
            command: false,
            control: false,
            alt: false,
        }
    }

    fn typed<'a>(key: &'a str, key_char: &'a str, shift: bool) -> KeyInput<'a> {
        KeyInput {
            key_char: Some(key_char),
            shift,
            ..self::key(key)
        }
    }

    fn capturing() -> KeyCapture {
        let mut capture = KeyCapture::default();
        capture.start();
        capture
    }

    #[test]
    fn enter_or_space_starts_capture_and_is_swallowed() {
        for name in ["enter", "space"] {
            let mut capture = KeyCapture::default();
            assert!(!capture.is_capturing());
            assert_eq!(
                capture.key_down(&key(name), false),
                KeyOutcome::StartCapture
            );
            assert!(capture.is_capturing());
        }
        let mut capture = KeyCapture::default();
        assert_eq!(
            capture.key_down(&typed("a", "a", false), false),
            KeyOutcome::PassThrough
        );
        assert_eq!(
            capture.key_down(&key("tab"), false),
            KeyOutcome::PassThrough
        );
        assert!(!capture.is_capturing());
    }

    #[test]
    fn escape_releases_and_is_never_sent() {
        let mut capture = KeyCapture::default();
        assert_eq!(
            capture.key_down(&key("escape"), false),
            KeyOutcome::PassThrough
        );
        capture.start();
        assert_eq!(
            capture.key_down(&key("escape"), false),
            KeyOutcome::ReleaseCapture
        );
        assert!(!capture.is_capturing());
        let mut capture = capturing();
        let shifted = KeyInput {
            shift: true,
            ..key("escape")
        };
        assert_eq!(
            capture.key_down(&shifted, false),
            KeyOutcome::ReleaseCapture
        );
        assert_ne!(
            capturing().key_down(&key("escape"), false),
            KeyOutcome::Send(press_frames(ESCAPE, false))
        );
    }

    #[test]
    fn shortcuts_and_composition_pass_through() {
        let mut capture = capturing();
        for input in [
            KeyInput {
                command: true,
                ..typed("v", "v", false)
            },
            KeyInput {
                control: true,
                ..key("a")
            },
            KeyInput {
                alt: true,
                ..key("left")
            },
            KeyInput {
                command: true,
                ..key("escape")
            },
        ] {
            assert_eq!(
                capture.key_down(&input, false),
                KeyOutcome::PassThrough,
                "{input:?}"
            );
        }
        assert_eq!(
            capture.key_down(&typed("a", "a", false), true),
            KeyOutcome::PassThrough
        );
        assert_eq!(
            capture.key_down(&key("escape"), true),
            KeyOutcome::PassThrough
        );
        assert!(capture.is_capturing());
    }

    #[test]
    fn named_keys_are_sent_with_shift_around_them() {
        let mut capture = capturing();
        assert_eq!(
            capture.key_down(&key("enter"), false),
            KeyOutcome::Send(vec![KeyFrame::down(40), KeyFrame::up(40)])
        );
        assert_eq!(
            capture.key_down(&typed("space", " ", false), false),
            KeyOutcome::Send(vec![KeyFrame::down(44), KeyFrame::up(44)])
        );
        let shift_left = KeyInput {
            shift: true,
            ..key("left")
        };
        assert_eq!(
            capture.key_down(&shift_left, false),
            KeyOutcome::Send(vec![
                KeyFrame::down(LEFT_SHIFT),
                KeyFrame::down(80),
                KeyFrame::up(80),
                KeyFrame::up(LEFT_SHIFT),
            ])
        );
        for (name, usage) in [
            ("backspace", 42),
            ("tab", 43),
            ("pagedown", 78),
            ("delete", 76),
        ] {
            assert_eq!(
                capture.key_down(&key(name), false),
                KeyOutcome::Send(press_frames(usage, false)),
                "{name}"
            );
        }
    }

    #[test]
    fn characters_use_the_typed_character() {
        let mut capture = capturing();
        assert_eq!(
            capture.key_down(&typed("a", "a", false), false),
            KeyOutcome::Send(press_frames(4, false))
        );
        assert_eq!(
            capture.key_down(&typed("a", "A", true), false),
            KeyOutcome::Send(press_frames(4, true))
        );
        assert_eq!(
            capture.key_down(&typed("1", "!", true), false),
            KeyOutcome::Send(press_frames(30, true))
        );
        assert_eq!(
            capture.key_down(&typed("/", "?", true), false),
            KeyOutcome::Send(press_frames(56, true))
        );
        // Without a typed character, the key name and Shift.
        let shift_b = KeyInput {
            shift: true,
            ..key("b")
        };
        assert_eq!(
            capture.key_down(&shift_b, false),
            KeyOutcome::Send(press_frames(5, true))
        );
        assert_eq!(
            capture.key_down(&key("-"), false),
            KeyOutcome::Send(press_frames(45, false))
        );
    }

    #[test]
    fn keys_outside_the_table_pass_through() {
        let mut capture = capturing();
        assert_eq!(capture.key_down(&key("f1"), false), KeyOutcome::PassThrough);
        assert_eq!(
            capture.key_down(&key("f13"), false),
            KeyOutcome::PassThrough
        );
        assert_eq!(
            capture.key_down(&typed("s", "\u{15F}", false), false),
            KeyOutcome::PassThrough
        );
        assert_eq!(
            capture.key_down(&typed("e", "\u{E9}", false), false),
            KeyOutcome::PassThrough
        );
        assert_eq!(
            capture.key_down(&typed("a", "ab", false), false),
            KeyOutcome::PassThrough
        );
        assert!(capture.is_capturing());
        capture.release();
        assert!(!capture.is_capturing());
    }
}
