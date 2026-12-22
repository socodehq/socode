//! BGRA camera frames made on the host (L1): the generated test pattern and
//! the aspect-fill scaler video frames go through. Pure, tested anywhere.

/// A BGRA frame, `width * 4` bytes per row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Frame {
        Frame {
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 4],
        }
    }

    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }

    /// The BGRA bytes at (`x`, `y`).
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = y as usize * self.stride() + x as usize * 4;
        self.pixels[at..at + 4].try_into().expect("four bytes")
    }

    fn fill_rect(&mut self, x0: u32, y0: u32, w: u32, h: u32, bgra: [u8; 4]) {
        let x1 = (x0 + w).min(self.width);
        if x0 >= x1 {
            return;
        }
        // One row, then copied: fast enough in debug builds too.
        let span: Vec<u8> = bgra.repeat((x1 - x0) as usize);
        let stride = self.stride();
        for y in y0..(y0 + h).min(self.height) {
            let at = y as usize * stride + x0 as usize * 4;
            self.pixels[at..at + span.len()].copy_from_slice(&span);
        }
    }
}

/// The eight SMPTE-style bars, BGRA.
pub const BARS: [[u8; 4]; 8] = [
    [0xff, 0xff, 0xff, 0xff], // white
    [0x00, 0xff, 0xff, 0xff], // yellow
    [0xff, 0xff, 0x00, 0xff], // cyan
    [0x00, 0xff, 0x00, 0xff], // green
    [0xff, 0x00, 0xff, 0xff], // magenta
    [0x00, 0x00, 0xff, 0xff], // red
    [0xff, 0x00, 0x00, 0xff], // blue
    [0x10, 0x10, 0x10, 0xff], // black
];

/// The test pattern's frame `index`: colour bars over the top two thirds, a
/// dark band below with a white block that sweeps across once every two
/// seconds at 30 fps (so motion is visible), and the frame index in binary
/// as 16 squares along the bottom edge (white is 1), readable back from a
/// captured frame.
pub fn test_pattern(width: u32, height: u32, index: u64) -> Frame {
    let mut frame = Frame::new(width, height);
    let bars_h = height * 2 / 3;
    let bar_w = width.div_ceil(8);
    for (i, colour) in BARS.iter().enumerate() {
        frame.fill_rect(i as u32 * bar_w, 0, bar_w, bars_h, *colour);
    }
    frame.fill_rect(0, bars_h, width, height - bars_h, [0x30, 0x30, 0x30, 0xff]);
    let block = (height / 8).max(1);
    let travel = width.saturating_sub(block).max(1) as u64;
    let x = ((index % 60) * travel / 59).min(travel) as u32;
    frame.fill_rect(
        x,
        bars_h + block / 2,
        block,
        block,
        [0xff, 0xff, 0xff, 0xff],
    );
    let bit = (width / 16).max(1);
    let row = height.saturating_sub(bit);
    for i in 0..16u32 {
        let on = (index >> (15 - i)) & 1 == 1;
        let colour = if on { [0xff; 4] } else { [0, 0, 0, 0xff] };
        frame.fill_rect(i * bit, row, bit, bit, colour);
    }
    frame
}

/// Reads [`test_pattern`]'s frame index back (its low 16 bits) from a frame
/// of the same size.
pub fn read_pattern_index(frame: &Frame) -> u16 {
    let bit = (frame.width / 16).max(1);
    let y = frame.height.saturating_sub(bit) + bit / 2;
    (0..16u32).fold(0u16, |acc, i| {
        let [b, g, r, _] = frame.pixel(i * bit + bit / 2, y.min(frame.height - 1));
        let on = (b as u32 + g as u32 + r as u32) > 3 * 128;
        (acc << 1) | u16::from(on)
    })
}

/// Scales a BGRA image (`src_stride` bytes per row) to fill `dst_w` x
/// `dst_h`, keeping its aspect and cropping the overflow evenly (nearest
/// neighbour; camera frames are small).
pub fn scale_aspect_fill(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    dst_w: u32,
    dst_h: u32,
) -> Frame {
    let mut out = Frame::new(dst_w, dst_h);
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return out;
    }
    // The visible source window: the full side that limits, cropped other.
    let (sw, sh) = (src_w as u64, src_h as u64);
    let (dw, dh) = (dst_w as u64, dst_h as u64);
    let (win_w, win_h) = if sw * dh > sh * dw {
        (sh * dw / dh, sh)
    } else {
        (sw, sw * dh / dw)
    };
    let (off_x, off_y) = ((sw - win_w) / 2, (sh - win_h) / 2);
    // Source byte offsets per destination column, computed once.
    let columns: Vec<usize> = (0..dw)
        .map(|x| (off_x + x * win_w / dw).min(sw - 1) as usize * 4)
        .collect();
    let stride = out.stride();
    for (y, dst_row) in out.pixels.chunks_exact_mut(stride).enumerate() {
        let sy = (off_y + y as u64 * win_h / dh).min(sh - 1) as usize;
        let src_row = &src[sy * src_stride..sy * src_stride + src_w as usize * 4];
        for (dst, &sx) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
            dst.copy_from_slice(&src_row[sx..sx + 4]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pattern_has_bars_and_carries_its_index() {
        let f = test_pattern(1280, 720, 0x1234);
        assert_eq!(f.pixels.len(), 1280 * 720 * 4);
        assert_eq!(f.pixel(10, 10), BARS[0]);
        assert_eq!(f.pixel(1279, 10), BARS[7]);
        assert_eq!(f.pixel(5 * 160 + 3, 100), BARS[5]);
        assert_eq!(read_pattern_index(&f), 0x1234);
        assert_eq!(read_pattern_index(&test_pattern(1280, 720, 0)), 0);
        assert_eq!(read_pattern_index(&test_pattern(640, 480, 65535)), 65535);
    }

    #[test]
    fn the_pattern_moves() {
        assert_ne!(test_pattern(320, 240, 1), test_pattern(320, 240, 2));
    }

    #[test]
    fn scaling_fills_and_crops_evenly() {
        // A 4x2 source: left half red, right half blue.
        let red = [0, 0, 0xff, 0xff];
        let blue = [0xff, 0, 0, 0xff];
        let mut src = Vec::new();
        for _ in 0..2 {
            src.extend_from_slice(&red);
            src.extend_from_slice(&red);
            src.extend_from_slice(&blue);
            src.extend_from_slice(&blue);
        }
        // Into a square: the middle 2x2 is kept, one column of each colour.
        let out = scale_aspect_fill(&src, 4, 2, 16, 4, 4);
        assert_eq!(out.pixel(0, 0), red);
        assert_eq!(out.pixel(1, 3), red);
        assert_eq!(out.pixel(2, 0), blue);
        assert_eq!(out.pixel(3, 3), blue);
        // Same aspect: a plain upscale.
        let out = scale_aspect_fill(&src, 4, 2, 16, 8, 4);
        assert_eq!(out.pixel(3, 2), red);
        assert_eq!(out.pixel(4, 2), blue);
        // Padded rows are honoured.
        let mut padded = Vec::new();
        for row in src.chunks(16) {
            padded.extend_from_slice(row);
            padded.extend_from_slice(&[9; 16]);
        }
        assert_eq!(scale_aspect_fill(&padded, 4, 2, 32, 8, 4), out);
        assert_eq!(scale_aspect_fill(&[], 0, 0, 0, 2, 2), Frame::new(2, 2));
    }
}
