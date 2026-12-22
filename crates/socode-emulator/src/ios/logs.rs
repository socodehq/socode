//! iOS logs (D12): `simctl spawn <udid> log show --last <n>s --style
//! ndjson [--info] [--debug] [--predicate …]` read into log entries.
//!
//! Seen on iOS 27.0 (open question 12): each line is a JSON object with
//! `eventType` (`logEvent` for log lines; activities and signposts have
//! other types), `timestamp` ("2026-12-19 17:42:12.189588+0100"),
//! `messageType` (Debug, Info, Default, Error, Fault), `subsystem`,
//! `category`, `processID`, `processImagePath` and `eventMessage`. `log
//! show` prints a `getpwuid_r` warning on stderr inside the simulator,
//! which means nothing. It is slow: about 9 s for 60 s of history with a
//! predicate, 17 s without, so the backend always passes a predicate when
//! it can.

use crate::contract::{LogEntry, LogQuery};
use serde::Deserialize;
use std::time::Duration;

/// The default look-back when the query gives none.
pub const DEFAULT_SINCE: Duration = Duration::from_secs(60);
/// The answer's text budget (D12): oldest entries go first.
pub const MAX_ANSWER_BYTES: usize = 256 << 10;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEvent {
    #[serde(default)]
    event_type: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    message_type: Option<String>,
    #[serde(default)]
    subsystem: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default, rename = "processID")]
    process_id: Option<u64>,
    #[serde(default)]
    process_image_path: Option<String>,
    #[serde(default)]
    event_message: Option<String>,
}

/// A level letter: Debug D, Info I, Default I (os_log's "notice"), Error
/// E, Fault F.
pub fn level_letter(message_type: &str) -> Option<&'static str> {
    Some(match message_type {
        "Debug" => "D",
        "Info" | "Default" => "I",
        "Error" => "E",
        "Fault" => "F",
        _ => return None,
    })
}

fn rank(letter: char) -> u8 {
    match letter.to_ascii_uppercase() {
        'V' => 0,
        'D' => 1,
        'I' => 2,
        'W' => 3,
        'E' => 4,
        'F' => 5,
        _ => 0,
    }
}

/// "2026-12-19 17:42:12.189588+0100" → "2026-12-19T17:42:12.189588+01:00".
pub fn rfc3339(timestamp: &str) -> String {
    let mut text = timestamp.trim().replacen(' ', "T", 1);
    let len = text.len();
    if len > 5 {
        let (head, zone) = text.split_at(len - 5);
        let bytes = zone.as_bytes();
        if (bytes[0] == b'+' || bytes[0] == b'-') && bytes[1..].iter().all(u8::is_ascii_digit) {
            text = format!("{head}{}:{}", &zone[..3], &zone[3..]);
        }
    }
    text
}

/// One `ndjson` line as an entry; `None` for anything but a log event.
pub fn parse_line(line: &str) -> Option<LogEntry> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    let event: RawEvent = serde_json::from_str(line).ok()?;
    if event.event_type.as_deref().is_some_and(|t| t != "logEvent") {
        return None;
    }
    let process = event
        .process_image_path
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
        .filter(|p| !p.is_empty());
    let subsystem = event.subsystem.as_deref().filter(|s| !s.is_empty());
    let category = event.category.as_deref().filter(|c| !c.is_empty());
    let tag = match (process, subsystem) {
        (Some(process), Some(subsystem)) => Some(match category {
            Some(category) => format!("{process}[{subsystem}:{category}]"),
            None => format!("{process}[{subsystem}]"),
        }),
        (Some(process), None) => Some(process.to_string()),
        (None, Some(subsystem)) => Some(subsystem.to_string()),
        (None, None) => None,
    };
    Some(LogEntry {
        timestamp: event.timestamp.as_deref().map(rfc3339),
        level: event
            .message_type
            .as_deref()
            .and_then(level_letter)
            .map(str::to_string),
        tag,
        pid: event.process_id.and_then(|p| u32::try_from(p).ok()),
        message: event.event_message.unwrap_or_default(),
    })
}

/// Escapes a string for an NSPredicate literal in double quotes.
fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The `log show` arguments after `spawn <udid>` for `query`.
/// `process_name` is the executable when `query.app` named an installed
/// app's bundle id (open question 12: `app` matches the process by name,
/// and the subsystem by the bundle id or a sub-domain of it).
pub fn show_args(query: &LogQuery, process_name: Option<&str>) -> Vec<String> {
    let since = query.since.unwrap_or(DEFAULT_SINCE).as_secs().max(1);
    let mut args = vec![
        "log".to_string(),
        "show".to_string(),
        "--last".to_string(),
        format!("{since}s"),
        "--style".to_string(),
        "ndjson".to_string(),
    ];
    let min = query.min_level.map(rank).unwrap_or(0);
    if min <= rank('I') {
        args.push("--info".into());
    }
    if min <= rank('D') {
        args.push("--debug".into());
    }
    let mut clauses = Vec::new();
    if let Some(app) = query
        .app
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        let mut names = vec![format!("process == {}", quote(app))];
        if let Some(process) = process_name.filter(|p| *p != app) {
            names.push(format!("process == {}", quote(process)));
        }
        names.push(format!("subsystem == {}", quote(app)));
        names.push(format!(
            "subsystem BEGINSWITH {}",
            quote(&format!("{app}."))
        ));
        clauses.push(format!("({})", names.join(" OR ")));
    }
    if min >= rank('W') {
        clauses.push("(messageType == error OR messageType == fault)".into());
    }
    if !clauses.is_empty() {
        args.push("--predicate".into());
        args.push(clauses.join(" AND "));
    }
    args
}

/// The newest `query.lines` entries at or above the query's level, oldest
/// first, within [`MAX_ANSWER_BYTES`].
pub fn parse_output(text: &str, query: &LogQuery) -> Vec<LogEntry> {
    let min = query.min_level.map(rank).unwrap_or(0);
    let mut entries: Vec<LogEntry> = text
        .lines()
        .filter_map(parse_line)
        .filter(|entry| {
            entry
                .level
                .as_deref()
                .and_then(|l| l.chars().next())
                .is_none_or(|l| rank(l) >= min)
        })
        .collect();
    let keep = query.lines.max(1) as usize;
    if entries.len() > keep {
        entries.drain(..entries.len() - keep);
    }
    let mut budget = MAX_ANSWER_BYTES;
    let mut first = entries.len();
    for (index, entry) in entries.iter().enumerate().rev() {
        let size = entry.message.len() + entry.tag.as_ref().map_or(0, String::len) + 64;
        if size > budget {
            break;
        }
        budget -= size;
        first = index;
    }
    entries.drain(..first);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"getpwuid_r did not find a match for uid 501
{"timezoneName":"","messageType":"Default","eventType":"logEvent","subsystem":"com.apple.SpringBoard","category":"SystemUIScene","processID":96409,"processImagePath":"\/private\/var\/run\/RuntimeRoot\/System\/Library\/CoreServices\/SpringBoard.app\/SpringBoard","timestamp":"2026-12-19 17:42:12.189588+0100","eventMessage":"scene ready"}
{"messageType":"Error","eventType":"logEvent","subsystem":"com.apple.BoardServices","category":"","processID":96409,"processImagePath":"\/x\/SpringBoard","timestamp":"2026-12-19 17:42:12.189667+0100","eventMessage":"port is incompatible"}
{"eventType":"activityCreateEvent","processID":1,"eventMessage":"activity"}
{"messageType":"Debug","eventType":"logEvent","subsystem":"","processID":12,"processImagePath":"\/x\/Preferences","timestamp":"2026-12-19 17:42:13.000000-0500","eventMessage":"debugging"}
{"messageType":"Fault","eventType":"logEvent","processID":12,"timestamp":"2026-12-19 17:42:14.000000+0000","eventMessage":"a fault"}
not json at all"#;

    fn query(lines: u32, level: Option<char>) -> LogQuery {
        LogQuery {
            lines,
            app: None,
            min_level: level,
            since: None,
        }
    }

    #[test]
    fn reads_log_events_only() {
        let entries = parse_output(SAMPLE, &query(200, None));
        assert_eq!(entries.len(), 4);
        assert_eq!(
            entries[0],
            LogEntry {
                timestamp: Some("2026-12-19T17:42:12.189588+01:00".into()),
                level: Some("I".into()),
                tag: Some("SpringBoard[com.apple.SpringBoard:SystemUIScene]".into()),
                pid: Some(96409),
                message: "scene ready".into(),
            }
        );
        assert_eq!(
            entries[1].tag.as_deref(),
            Some("SpringBoard[com.apple.BoardServices]")
        );
        assert_eq!(entries[2].tag.as_deref(), Some("Preferences"));
        assert_eq!(
            entries[2].timestamp.as_deref(),
            Some("2026-12-19T17:42:13.000000-05:00")
        );
        assert_eq!(entries[3].tag, None);
        assert_eq!(entries[3].level.as_deref(), Some("F"));
    }

    #[test]
    fn levels_and_line_counts() {
        let errors = parse_output(SAMPLE, &query(200, Some('W')));
        assert_eq!(
            errors
                .iter()
                .map(|e| e.message.as_str())
                .collect::<Vec<_>>(),
            ["port is incompatible", "a fault"]
        );
        let info = parse_output(SAMPLE, &query(200, Some('I')));
        assert_eq!(info.len(), 3, "debug is left out");
        let last = parse_output(SAMPLE, &query(2, None));
        assert_eq!(last.len(), 2);
        assert_eq!(last[1].message, "a fault", "the newest lines are kept");
    }

    #[test]
    fn the_answer_budget_drops_the_oldest() {
        let line = format!(
            "{{\"eventType\":\"logEvent\",\"messageType\":\"Default\",\"eventMessage\":\"{}\"}}\n",
            "x".repeat(10_000)
        );
        let text = line.repeat(100);
        let entries = parse_output(&text, &query(2000, None));
        assert!(entries.len() < 100);
        assert!(entries.len() >= 20);
    }

    #[test]
    fn show_arguments() {
        let mut q = query(200, None);
        q.since = Some(Duration::from_secs(30));
        assert_eq!(
            show_args(&q, None),
            ["log", "show", "--last", "30s", "--style", "ndjson", "--info", "--debug"]
        );
        q.app = Some("com.apple.Preferences".into());
        q.min_level = Some('E');
        let args = show_args(&q, Some("Preferences"));
        assert_eq!(args[6], "--predicate");
        assert_eq!(
            args[7],
            "(process == \"com.apple.Preferences\" OR process == \"Preferences\" OR subsystem == \"com.apple.Preferences\" OR subsystem BEGINSWITH \"com.apple.Preferences.\") AND (messageType == error OR messageType == fault)"
        );
        q.app = Some("My\"App".into());
        q.min_level = Some('I');
        let args = show_args(&q, None);
        assert_eq!(args[6], "--info");
        assert!(args[8].contains("process == \"My\\\"App\""), "{}", args[8]);
        q.since = None;
        assert_eq!(show_args(&q, None)[3], "60s");
    }

    #[test]
    fn timestamps() {
        assert_eq!(
            rfc3339("2026-12-19 17:42:12.189588+0100"),
            "2026-12-19T17:42:12.189588+01:00"
        );
        assert_eq!(rfc3339("2026-12-19 17:42:12Z"), "2026-12-19T17:42:12Z");
        assert_eq!(rfc3339("x"), "x");
    }
}
