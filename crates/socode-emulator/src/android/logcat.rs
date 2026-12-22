//! `adb logcat -d -v threadtime` lines to log entries (D12).
//!
//! The format is the regex
//! `^(\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3})\s+(\d+)\s+(\d+)\s+([A-Z])\s+([^:]+):(.*)$`
//! written out by hand: only the first colon after the level splits the tag
//! from the message, and an unparsed line becomes a bare message.

use crate::contract::{LogEntry, LogQuery};

/// Default and maximum line counts (D12).
pub const DEFAULT_LINES: u32 = 200;
pub const MAX_LINES: u32 = 2000;

fn digits(s: &str, n: usize) -> Option<&str> {
    let head = s.get(..n)?;
    head.bytes().all(|b| b.is_ascii_digit()).then_some(&s[n..])
}

fn lit(s: &str, c: char) -> Option<&str> {
    s.strip_prefix(c)
}

/// `MM-DD hh:mm:ss.mmm` at the start of `s`; answers the rest.
fn timestamp(s: &str) -> Option<&str> {
    let s = digits(s, 2)?;
    let s = lit(s, '-')?;
    let s = digits(s, 2)?;
    let s = lit(s, ' ')?;
    let s = digits(s, 2)?;
    let s = lit(s, ':')?;
    let s = digits(s, 2)?;
    let s = lit(s, ':')?;
    let s = digits(s, 2)?;
    let s = lit(s, '.')?;
    digits(s, 3)
}

/// `\s+` then one or more digits; answers the number and the rest.
fn ws_number(s: &str) -> Option<(u32, &str)> {
    let trimmed = s.trim_start();
    if trimmed.len() == s.len() {
        return None;
    }
    let end = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    if end == 0 {
        return None;
    }
    Some((trimmed[..end].parse().ok()?, &trimmed[end..]))
}

/// Parses one `threadtime` line.
pub fn parse_line(line: &str) -> LogEntry {
    let line = line.trim_end_matches('\r');
    parse_threadtime(line).unwrap_or_else(|| LogEntry {
        timestamp: None,
        level: None,
        tag: None,
        pid: None,
        message: line.to_string(),
    })
}

fn parse_threadtime(line: &str) -> Option<LogEntry> {
    let rest = timestamp(line)?;
    let stamp = &line[..line.len() - rest.len()];
    let (pid, rest) = ws_number(rest)?;
    let (_tid, rest) = ws_number(rest)?;
    let trimmed = rest.trim_start();
    if trimmed.len() == rest.len() {
        return None;
    }
    let mut chars = trimmed.chars();
    let level = chars.next().filter(|c| c.is_ascii_uppercase())?;
    let rest = chars.as_str();
    let after_level = rest.trim_start();
    if after_level.len() == rest.len() {
        return None;
    }
    let (tag, message) = after_level.split_once(':')?;
    if tag.is_empty() {
        return None;
    }
    Some(LogEntry {
        timestamp: Some(stamp.to_string()),
        level: Some(level.to_string()),
        tag: Some(tag.trim_end().to_string()),
        pid: Some(pid),
        message: message.strip_prefix(' ').unwrap_or(message).to_string(),
    })
}

/// Parses a dump, dropping logcat's `--------- beginning of …` markers.
pub fn parse(text: &str) -> Vec<LogEntry> {
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with("--------- "))
        .map(parse_line)
        .collect()
}

/// The `logcat` arguments for a query: `-d -v threadtime`, `-T <epoch>` for
/// `since`, `--pid` for an app, a level filter, `-b crash` on request; the
/// caller keeps the last `lines` entries.
pub fn args(query: &LogQuery, pid: Option<u32>, since_epoch_ms: Option<u128>) -> Vec<String> {
    let mut args = vec![
        "logcat".to_string(),
        "-d".into(),
        "-v".into(),
        "threadtime".into(),
    ];
    match since_epoch_ms {
        Some(ms) => {
            args.push("-T".into());
            args.push(format!("{}.{:03}", ms / 1000, ms % 1000));
        }
        None => {
            args.push("-t".into());
            args.push(query.lines.clamp(1, MAX_LINES).to_string());
        }
    }
    if let Some(pid) = pid {
        args.push(format!("--pid={pid}"));
    }
    if let Some(level) = query.min_level {
        let level = level.to_ascii_uppercase();
        if matches!(level, 'V' | 'D' | 'I' | 'W' | 'E' | 'F') {
            args.push(format!("*:{level}"));
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threadtime_lines_parse() {
        let entry = parse_line(
            "12-19 16:45:01.123  1234  1250 I ActivityManager: Start proc 4321:com.x/u0a1 for activity",
        );
        assert_eq!(entry.timestamp.as_deref(), Some("12-19 16:45:01.123"));
        assert_eq!(entry.pid, Some(1234));
        assert_eq!(entry.level.as_deref(), Some("I"));
        assert_eq!(entry.tag.as_deref(), Some("ActivityManager"));
        assert_eq!(entry.message, "Start proc 4321:com.x/u0a1 for activity");

        let spaced = parse_line("01-02 03:04:05.006 99 100 E chromium  : [ERROR:x.cc(1)] boom\r");
        assert_eq!(spaced.tag.as_deref(), Some("chromium"));
        assert_eq!(spaced.message, "[ERROR:x.cc(1)] boom");

        let empty = parse_line("01-02 03:04:05.006 99 100 D Tag:");
        assert_eq!(empty.message, "");

        for raw in [
            "--------- beginning of main",
            "garbage line",
            "1-02 03:04:05.006 99 100 D Tag: x",
            "01-02 03:04:05.006 99 100 d Tag: x",
            "01-02 03:04:05.006 99 100 D NoColon",
            "01-02 03:04:05.006 x 100 D Tag: x",
        ] {
            let entry = parse_line(raw);
            assert_eq!(entry.level, None, "{raw}");
            assert_eq!(entry.message, raw);
        }
        let all = parse("--------- beginning of main\n01-02 03:04:05.006 1 2 W A: b\n\n");
        assert_eq!(all.len(), 1);
    }

    #[test]
    fn query_arguments() {
        let query = LogQuery {
            lines: 5000,
            app: Some("com.x".into()),
            min_level: Some('w'),
            since: None,
        };
        assert_eq!(
            args(&query, Some(42), None),
            vec![
                "logcat",
                "-d",
                "-v",
                "threadtime",
                "-t",
                "2000",
                "--pid=42",
                "*:W"
            ]
        );
        assert_eq!(
            args(&query, None, Some(1_700_000_000_123)),
            vec![
                "logcat",
                "-d",
                "-v",
                "threadtime",
                "-T",
                "1700000000.123",
                "*:W"
            ]
        );
    }
}
