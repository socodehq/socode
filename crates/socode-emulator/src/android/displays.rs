//! A device's displays, from scrcpy-server's `list_displays=true` output
//! (`LogUtils.buildDisplayListMessage`, v5.1):
//!
//! ```text
//! [server] INFO: Device: [Google] google sdk_gphone64_arm64 (Android 13)
//! [server] List of displays:
//!     --display-id=0    (1080x2400 420dpi, internal, "Built-in Screen")
//!     --display-id=2    (720x480 142dpi, overlay, "Overlay #1")
//! ```
//!
//! The dpi is left out when it is 1 (mirror-only displays), the type when it
//! is not one scrcpy names, and the parenthesis says "display info
//! unavailable" when the device gives none.

/// One display a stream can show (`display_id`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidDisplay {
    pub id: u32,
    /// The display's size in its current rotation; `None` when unknown.
    pub size: Option<(u32, u32)>,
    pub dpi: Option<u32>,
    /// `internal`, `external`, `wifi`, `overlay` or `virtual`.
    pub kind: Option<String>,
    pub name: Option<String>,
}

impl AndroidDisplay {
    /// The device's main display.
    pub fn is_default(&self) -> bool {
        self.id == 0
    }

    /// A virtual display scrcpy-server makes to mirror the screen (Android
    /// 14+ captures through one, named "scrcpy"): a running stream's own,
    /// not one to show.
    pub fn is_scrcpy_mirror(&self) -> bool {
        self.kind.as_deref() == Some("virtual") && self.name.as_deref() == Some("scrcpy")
    }
}

/// Parses the server's display list; lines that are not display rows are
/// skipped.
pub fn parse_display_list(text: &str) -> Vec<AndroidDisplay> {
    text.lines().filter_map(parse_row).collect()
}

fn parse_row(line: &str) -> Option<AndroidDisplay> {
    let rest = line.trim().strip_prefix("--display-id=")?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let id = rest[..digits].parse().ok()?;
    let mut display = AndroidDisplay {
        id,
        size: None,
        dpi: None,
        kind: None,
        name: None,
    };
    let rest = rest[digits..].trim();
    let Some(inner) = rest
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
    else {
        return Some(display);
    };
    // The name is quoted and may itself hold commas.
    let (fields, name) = match inner.find(", \"") {
        Some(at) => (&inner[..at], Some(&inner[at + 2..])),
        None => (inner, None),
    };
    display.name = name
        .map(|name| name.trim_matches('"').to_string())
        .filter(|name| !name.is_empty());
    let mut parts = fields.split(", ");
    if let Some(first) = parts.next() {
        let mut words = first.split(' ');
        if let Some((w, h)) = words.next().and_then(|size| size.split_once('x')) {
            display.size = w.parse().ok().zip(h.parse().ok());
        }
        display.dpi = words
            .next()
            .and_then(|dpi| dpi.strip_suffix("dpi"))
            .and_then(|dpi| dpi.parse().ok());
    }
    display.kind = parts
        .next()
        .map(str::to_string)
        .filter(|kind| !kind.is_empty());
    Some(display)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_server_list() {
        let text = "[server] INFO: Device: [Google] google sdk_gphone64_arm64 (Android 13)\n\
                    [server] List of displays:\n    \
                    --display-id=0    (1080x2400 420dpi, internal, \"Built-in Screen\")\n    \
                    --display-id=2    (720x480 142dpi, overlay, \"Overlay #1, test\")\r\n    \
                    --display-id=7    (640x360, \"Mirror\")\n    \
                    --display-id=9    (display info unavailable)\n    \
                    --display-id=11\n";
        let displays = parse_display_list(text);
        assert_eq!(
            displays,
            vec![
                AndroidDisplay {
                    id: 0,
                    size: Some((1080, 2400)),
                    dpi: Some(420),
                    kind: Some("internal".into()),
                    name: Some("Built-in Screen".into()),
                },
                AndroidDisplay {
                    id: 2,
                    size: Some((720, 480)),
                    dpi: Some(142),
                    kind: Some("overlay".into()),
                    name: Some("Overlay #1, test".into()),
                },
                AndroidDisplay {
                    id: 7,
                    size: Some((640, 360)),
                    dpi: None,
                    kind: None,
                    name: Some("Mirror".into()),
                },
                AndroidDisplay {
                    id: 9,
                    size: None,
                    dpi: None,
                    kind: None,
                    name: None,
                },
                AndroidDisplay {
                    id: 11,
                    size: None,
                    dpi: None,
                    kind: None,
                    name: None,
                },
            ]
        );
        assert!(displays[0].is_default());
        assert!(!displays[0].is_scrcpy_mirror());
        let mirror = parse_display_list("    --display-id=35    (576x1280, virtual, \"scrcpy\")");
        assert_eq!(mirror[0].size, Some((576, 1280)));
        assert!(mirror[0].is_scrcpy_mirror());
    }

    #[test]
    fn nothing_listed() {
        assert!(parse_display_list("[server] List of displays:\n    (none)\n").is_empty());
        assert!(parse_display_list("").is_empty());
        assert!(parse_display_list("--display-id=x (1x1)").is_empty());
    }
}
