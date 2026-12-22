//! The iPhone Duo HID service's protocol (L5).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimDuoHID/main.m`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0. Modified for SOCode: rewritten in Rust, the
//! line parser and payload encoder split out so they can be tested.
//!
//! `socode-sim-duo` reads one command per line on stdin and answers each
//! with `OK` or `ERROR` on its own line, until stdin closes:
//!
//! ```text
//! angle <degrees>                     hinge angle, 0 to 180
//! sweep <from> <to> <milliseconds>    eased hinge move, at most 1500 ms
//! orientation <1|2|3|4>               portrait, upside down, landscape left/right
//! key <page> <usage> <0|1>            a hardware button up or down
//! ```

/// The hinge's HID vendor page and usage (Device Hub's events).
pub const HINGE_PAGE: u32 = 0xff61;
pub const HINGE_USAGE: u32 = 0x5b;
/// The buttons service: consumer page 0x0b, usage 1.
pub const BUTTONS_PAGE: u32 = 0x0b;
pub const BUTTONS_USAGE: u32 = 1;
/// The longest sweep.
pub const MAX_SWEEP_MS: f64 = 1500.0;
/// One sweep step, about a 60 Hz frame.
pub const SWEEP_STEP_MS: f64 = 16.667;

/// A parsed command line.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Angle(f64),
    Sweep { from: f64, to: f64, millis: f64 },
    Orientation(u32),
    Key { page: u32, usage: u32, down: bool },
}

fn angle(raw: &str) -> Option<f64> {
    let v: f64 = raw.parse().ok()?;
    (v.is_finite() && (0.0..=180.0).contains(&v)).then_some(v)
}

/// Parses one line; `None` for anything malformed (answered `ERROR`).
pub fn parse_line(line: &str) -> Option<Command> {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        ["angle", a] => angle(a).map(Command::Angle),
        ["sweep", from, to, ms] => {
            let millis: f64 = ms.parse().ok()?;
            if !millis.is_finite() || !(0.0..=MAX_SWEEP_MS).contains(&millis) {
                return None;
            }
            Some(Command::Sweep {
                from: angle(from)?,
                to: angle(to)?,
                millis,
            })
        }
        ["orientation", o] => {
            let o: u32 = o.parse().ok()?;
            orientation_name(o).map(|_| Command::Orientation(o))
        }
        ["key", page, usage, down] => {
            let page: u32 = page.parse().ok()?;
            let usage: u32 = usage.parse().ok()?;
            let down = match *down {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            (page <= 0xffff && usage <= 0xffff).then_some(Command::Key { page, usage, down })
        }
        _ => None,
    }
}

/// The hinge angles of a sweep, one per step, eased out (cubic).
pub fn sweep_angles(from: f64, to: f64, millis: f64) -> Vec<f64> {
    let frames = ((millis / SWEEP_STEP_MS).ceil() as usize).max(1);
    (1..=frames)
        .map(|i| {
            let progress = i as f64 / frames as f64;
            let eased = 1.0 - (1.0 - progress).powi(3);
            from + (to - from) * eased
        })
        .collect()
}

/// The pause between sweep steps.
pub fn sweep_step_micros(millis: f64) -> u64 {
    let frames = ((millis / SWEEP_STEP_MS).ceil() as usize).max(1);
    (millis * 1000.0 / frames as f64) as u64
}

/// CoreDevice's orientation names; inputs use the screen orientation
/// convention (1 portrait, 2 upside down, 3 landscape left, 4 landscape
/// right), whose landscape names are the physical device's opposite.
pub fn orientation_name(orientation: u32) -> Option<&'static str> {
    match orientation {
        1 => Some("portrait"),
        2 => Some("pud"),
        3 => Some("landscape-left"),
        4 => Some("landscape-right"),
        _ => None,
    }
}

// The vendor payload is a small serialized dictionary, captured from Device
// Hub's 0xff61/0x5b vendor event: a 4-byte header per item (24-bit count,
// type byte; 0x80 marks the last item of a container), strings padded to 4
// bytes.

fn header(out: &mut Vec<u8>, count: u32, kind: u8) {
    out.extend_from_slice(&[
        (count & 0xff) as u8,
        ((count >> 8) & 0xff) as u8,
        ((count >> 16) & 0xff) as u8,
        kind,
    ]);
}

fn string(out: &mut Vec<u8>, text: &str, key: bool, last: bool) {
    let len = text.len() + usize::from(key);
    header(
        out,
        len as u32,
        (if key { 8 } else { 9 }) | if last { 0x80 } else { 0 },
    );
    out.extend_from_slice(text.as_bytes());
    if key {
        out.push(0);
    }
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn payload_head(out: &mut Vec<u8>, source: &str, kind: &str) {
    header(out, 0xd3, 0);
    header(out, 4, 0x81);
    string(out, "provider", true, false);
    string(
        out,
        "com.apple.Virtualization.VirtualMachines",
        false,
        false,
    );
    string(out, "source", true, false);
    string(out, source, false, false);
    string(out, "type", true, false);
    string(out, kind, false, false);
    string(out, "value", true, false);
}

/// The vendor event payload that sets the hinge angle.
pub fn hinge_payload(degrees: f64) -> Vec<u8> {
    let mut out = Vec::with_capacity(160);
    payload_head(&mut out, "hinge-slider-control", "range");
    header(&mut out, 0x3f, 0x84);
    out.extend_from_slice(&degrees.to_le_bytes());
    out
}

/// The vendor event payload for the physical orientation (Duo's motion
/// controller reads this, not the PurpleWorkspace GSEvent).
pub fn orientation_payload(orientation: u32) -> Option<Vec<u8>> {
    let value = orientation_name(orientation)?;
    let mut out = Vec::with_capacity(160);
    payload_head(&mut out, "orientation-picker-control", "enum");
    string(&mut out, value, false, true);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_parse_with_their_ranges() {
        assert_eq!(parse_line("angle 90\n"), Some(Command::Angle(90.0)));
        assert_eq!(parse_line("angle 180.5"), None);
        assert_eq!(parse_line("angle -1"), None);
        assert_eq!(parse_line("angle nan"), None);
        assert_eq!(parse_line("angle 90 x"), None);
        assert_eq!(
            parse_line("sweep 0 180 300"),
            Some(Command::Sweep {
                from: 0.0,
                to: 180.0,
                millis: 300.0
            })
        );
        assert_eq!(parse_line("sweep 0 180 1501"), None);
        assert_eq!(parse_line("orientation 3"), Some(Command::Orientation(3)));
        assert_eq!(parse_line("orientation 5"), None);
        assert_eq!(
            parse_line("key 12 64 1"),
            Some(Command::Key {
                page: 12,
                usage: 64,
                down: true
            })
        );
        assert_eq!(parse_line("key 12 64 2"), None);
        assert_eq!(parse_line("key 70000 1 0"), None);
        assert_eq!(parse_line(""), None);
    }

    #[test]
    fn sweeps_ease_out_and_end_on_the_target() {
        let steps = sweep_angles(0.0, 180.0, 100.0);
        assert_eq!(steps.len(), 6);
        assert_eq!(*steps.last().unwrap(), 180.0);
        assert!(steps.windows(2).all(|w| w[1] > w[0]));
        // Eased out: the first step covers more than a linear one.
        assert!(steps[0] > 180.0 / 6.0);
        assert_eq!(sweep_angles(30.0, 30.0, 0.0), vec![30.0]);
        assert_eq!(sweep_step_micros(100.0), 16_666);
    }

    #[test]
    fn the_hinge_payload_matches_device_hubs_layout() {
        let p = hinge_payload(90.0);
        assert_eq!(&p[..8], &[0xd3, 0, 0, 0, 4, 0, 0, 0x81]);
        // "provider" key: 9 bytes with its NUL, type 8, padded to 12.
        assert_eq!(&p[8..12], &[9, 0, 0, 8]);
        assert_eq!(&p[12..21], b"provider\0");
        assert_eq!(p.len() % 4, 0);
        // The double closes the payload after its 0x84 header.
        let tail = &p[p.len() - 12..];
        assert_eq!(&tail[..4], &[0x3f, 0, 0, 0x84]);
        assert_eq!(f64::from_le_bytes(tail[4..].try_into().unwrap()), 90.0);
        let text = String::from_utf8_lossy(&p);
        assert!(text.contains("hinge-slider-control"));
        assert!(text.contains("range"));
    }

    #[test]
    fn the_orientation_payload_ends_with_its_value() {
        let p = orientation_payload(4).unwrap();
        let text = String::from_utf8_lossy(&p);
        assert!(text.contains("orientation-picker-control"));
        // The last string carries the 0x80 flag (type 0x89).
        let pos = p.windows(15).position(|w| w == b"landscape-right").unwrap();
        assert_eq!(&p[pos - 4..pos], &[15, 0, 0, 0x89]);
        assert_eq!(p.len() % 4, 0);
        assert!(orientation_payload(0).is_none());
    }
}
