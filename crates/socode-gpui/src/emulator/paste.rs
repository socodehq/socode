//! Pasting text into an iOS device as typed keys (task.md C5).
//!
//! Follows Orca's `emulator-keyboard-paste.ts` (rules only): at most 4096
//! UTF-8 bytes, `\r` skipped, the whole text checked before the first frame
//! (nothing is half typed), frames sent in chunks of 48 that never split a
//! key press, and a pause of 4 ms per frame between chunks so the device's
//! timer-spaced events cannot overlap. Errors carry no text, so the pasted
//! content never reaches a log or a message. Android pastes through the
//! device clipboard instead and only uses the size check.

use socode_emulator::contract::KeyFrame;
use socode_emulator::keyboard::{FRAME_INTERVAL_MS, FRAMES_PER_CHUNK, MAX_TEXT_BYTES, text_frames};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// More than [`MAX_TEXT_BYTES`] bytes.
    TooLarge,
    /// A character outside the US keyboard table.
    Unsupported,
    /// The device took no frames.
    NotReady,
}

impl PasteError {
    /// What the user reads.
    pub fn message(&self) -> &'static str {
        match self {
            PasteError::TooLarge => "Paste is too large for emulator keyboard input.",
            PasteError::Unsupported => "Emulator keyboard paste supports US keyboard text only.",
            PasteError::NotReady => {
                "Emulator keyboard paste failed because the device is not ready."
            }
        }
    }
}

impl std::fmt::Display for PasteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

/// The frames that type a paste, chunked. Empty text (or only `\r`) gives
/// no chunks, which callers treat as nothing to do.
#[derive(Clone, Debug, PartialEq)]
pub struct PastePlan {
    pub chunks: Vec<Vec<KeyFrame>>,
    /// The text's UTF-8 length, the only thing results report about it.
    pub bytes: usize,
}

/// Checks the whole text and splits its frames into chunks of at most
/// [`FRAMES_PER_CHUNK`], cut only between key presses.
pub fn plan_paste(text: &str) -> Result<PastePlan, PasteError> {
    plan_paste_with(text, MAX_TEXT_BYTES, FRAMES_PER_CHUNK)
}

fn plan_paste_with(
    text: &str,
    max_bytes: usize,
    frames_per_chunk: usize,
) -> Result<PastePlan, PasteError> {
    let bytes = text.len();
    if bytes > max_bytes {
        return Err(PasteError::TooLarge);
    }
    let frames = text_frames(text).map_err(|_| PasteError::Unsupported)?;
    let mut chunks = Vec::new();
    let mut chunk: Vec<KeyFrame> = Vec::new();
    let mut press: Vec<KeyFrame> = Vec::new();
    let mut held = 0usize;
    for frame in frames {
        if frame.down {
            held += 1;
        } else {
            held = held.saturating_sub(1);
        }
        press.push(frame);
        if held > 0 {
            continue;
        }
        if !chunk.is_empty() && chunk.len() + press.len() > frames_per_chunk {
            chunks.push(std::mem::take(&mut chunk));
        }
        chunk.append(&mut press);
    }
    chunk.append(&mut press);
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    Ok(PastePlan { chunks, bytes })
}

/// The pause after a chunk of `frames` frames before the next one.
pub fn chunk_delay_ms(frames: usize) -> u64 {
    FRAME_INTERVAL_MS.max(frames as u64 * FRAME_INTERVAL_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_emulator::keyboard::LEFT_SHIFT;

    // Orca: rejects unsupported text without exposing pasted content.
    #[test]
    fn unsupported_text_is_rejected_without_its_content() {
        let err = plan_paste("token=secret\u{1F642}").unwrap_err();
        assert_eq!(err, PasteError::Unsupported);
        let shown = format!("{err:?} {err}");
        assert!(
            !shown.contains("token") && !shown.contains("secret"),
            "{shown}"
        );
        assert_eq!(
            err.message(),
            "Emulator keyboard paste supports US keyboard text only."
        );
    }

    // Orca: rejects a later unsupported character before sending any
    // keyboard frames.
    #[test]
    fn a_late_unsupported_character_fails_the_whole_text() {
        assert_eq!(plan_paste("abc\u{1F642}"), Err(PasteError::Unsupported));
        assert_eq!(plan_paste("ok \u{15F}"), Err(PasteError::Unsupported));
    }

    #[test]
    fn the_size_limit_counts_utf8_bytes() {
        let max = "a".repeat(MAX_TEXT_BYTES);
        assert_eq!(plan_paste(&max).unwrap().bytes, 4096);
        assert_eq!(plan_paste(&format!("{max}a")), Err(PasteError::TooLarge));
        // Too large wins over unsupported: the size is checked first.
        assert_eq!(
            plan_paste(&"\u{15F}".repeat(2049)),
            Err(PasteError::TooLarge)
        );
        assert_eq!(
            PasteError::TooLarge.message(),
            "Paste is too large for emulator keyboard input."
        );
        assert_eq!(
            PasteError::NotReady.to_string(),
            "Emulator keyboard paste failed because the device is not ready."
        );
    }

    #[test]
    fn carriage_returns_are_skipped() {
        let plan = plan_paste("a\r\nb").unwrap();
        assert_eq!(plan.bytes, 4);
        assert_eq!(plan.chunks.len(), 1);
        assert_eq!(plan.chunks[0].len(), 6);
        assert_eq!(plan.chunks[0][2], KeyFrame::down(40));
        assert_eq!(
            plan_paste("\r\r").unwrap().chunks,
            Vec::<Vec<KeyFrame>>::new()
        );
        assert_eq!(
            plan_paste("").unwrap(),
            PastePlan {
                chunks: vec![],
                bytes: 0
            }
        );
    }

    #[test]
    fn chunks_hold_48_frames_and_never_split_a_press() {
        // 30 shifted letters are 120 frames: 12 presses per chunk.
        let plan = plan_paste(&"A".repeat(30)).unwrap();
        let sizes: Vec<usize> = plan.chunks.iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![48, 48, 24]);
        // A mix whose presses do not line up with 48: "a" is 2 frames, "A" 4.
        let plan = plan_paste(&"aA".repeat(20)).unwrap();
        let total: usize = plan.chunks.iter().map(Vec::len).sum();
        assert_eq!(total, 120);
        for chunk in &plan.chunks {
            assert!(chunk.len() <= FRAMES_PER_CHUNK);
            // Every chunk releases everything it pressed.
            let downs = chunk.iter().filter(|f| f.down).count();
            assert_eq!(downs * 2, chunk.len());
            assert_eq!(chunk.last().map(|f| f.down), Some(false));
            assert_ne!(chunk.first(), Some(&KeyFrame::up(LEFT_SHIFT)));
        }
        assert_eq!(plan.chunks[0].len(), 48);
    }

    // Orca: cancels before sending the next chunk (with two frames per
    // chunk, "abc" is three chunks the caller can stop between).
    #[test]
    fn small_chunks_are_cut_between_presses() {
        let plan = plan_paste_with("abc", MAX_TEXT_BYTES, 2).unwrap();
        assert_eq!(plan.bytes, 3);
        assert_eq!(
            plan.chunks,
            vec![
                vec![KeyFrame::down(4), KeyFrame::up(4)],
                vec![KeyFrame::down(5), KeyFrame::up(5)],
                vec![KeyFrame::down(6), KeyFrame::up(6)],
            ]
        );
        // A press longer than the chunk still goes out whole.
        let plan = plan_paste_with("A", MAX_TEXT_BYTES, 2).unwrap();
        assert_eq!(plan.chunks.len(), 1);
        assert_eq!(plan.chunks[0].len(), 4);
    }

    #[test]
    fn chunk_delay_is_four_ms_per_frame() {
        assert_eq!(chunk_delay_ms(0), 4);
        assert_eq!(chunk_delay_ms(1), 4);
        assert_eq!(chunk_delay_ms(2), 8);
        assert_eq!(chunk_delay_ms(48), 192);
    }
}
