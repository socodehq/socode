//! The Claude Code sessions kept for a project's folders, for a list to
//! resume one from: an id, a title and when the session was last written.
//!
//! Listing reads file names and times, then at most `HEAD` bytes from the
//! start and `TAIL` from the end of each file it lists: the first prompt is
//! at the start, and Claude Code writes a session's name again as the
//! session goes on, so its last name is near the end.
use super::{kept_for_another, kept_under, History};
use std::{
    collections::HashSet,
    io::{BufRead, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const HEAD: u64 = 64 * 1024;
const TAIL: u64 = 64 * 1024;
/// A title is one line of at most this many characters.
const TITLE: usize = 120;

/// A session Claude Code keeps, as a list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeSessionEntry {
    pub id: String,
    /// The name Claude Code gave the session, else the first line of its
    /// first prompt, else the start of its id.
    pub title: String,
    /// When its file was last written, in milliseconds.
    pub updated_at: u64,
}

/// The sessions the Claude Code home `home` keeps for `folders`, last written
/// first: at most `cap`, the most recent ones, without those in `known`.
/// Files without a conversation of their own (empty, or a subagent's),
/// files that say they are kept for another folder of the same name, links
/// and files that cannot be read are left out. Empty once `cancelled` is set. It
/// reads files: off the UI thread.
pub fn list_claude_sessions(
    home: &Path,
    folders: &[&str],
    known: &HashSet<String>,
    cap: usize,
    cancelled: &AtomicBool,
) -> Vec<ClaudeSessionEntry> {
    let mut names: Vec<String> = Vec::new();
    for folder in folders {
        for name in kept_under(folder) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut files: Vec<(u64, String, PathBuf, u64)> = Vec::new();
    for name in names {
        let entries = std::fs::read_dir(home.join("projects").join(name));
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            let id = (path.extension().is_some_and(|ext| ext == "jsonl"))
                .then(|| path.file_stem().and_then(|stem| stem.to_str()))
                .flatten()
                .filter(|id| session_id(id) && !known.contains(*id));
            let (Some(id), Ok(meta)) = (id, entry.metadata()) else {
                continue;
            };
            let written = (meta.modified().ok())
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_millis() as u64);
            // The same id under a second folder is the first one's session.
            if meta.is_file() && meta.len() > 0 && seen.insert(id.to_owned()) {
                files.push((written, id.to_owned(), path, meta.len()));
            }
        }
    }
    files.sort_by(|a, b| (b.0, &a.1).cmp(&(a.0, &b.1)));
    files.truncate(cap);
    let mut sessions = Vec::new();
    for (updated_at, id, path, len) in files {
        if cancelled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        if let Some(title) = glance(&path, len, folders) {
            let title = title.unwrap_or_else(|| id[..8].to_owned());
            sessions.push(ClaudeSessionEntry {
                id,
                title,
                updated_at,
            });
        }
    }
    sessions
}

/// A session id as Claude Code names a session's file: a UUID in lower case.
fn session_id(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(ix, byte)| match ix {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// The title the ends of the session file at `path`, `len` bytes long, give
/// it, if any; `None` when they show no conversation of the session's own,
/// or one kept for a folder that is none of `folders`.
fn glance(path: &Path, len: u64, folders: &[&str]) -> Option<Option<String>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut history = History::default();
    let whole = len <= HEAD + TAIL;
    feed(
        &mut history,
        &mut file,
        if whole { len } else { HEAD },
        false,
    );
    // Where it began: several folders have one name (`my_app`, `my-app`).
    let name = (path.parent().and_then(Path::file_name)).and_then(|name| name.to_str());
    if kept_for_another(&history.folders, name?, folders) {
        return None;
    }
    if !whole {
        file.seek(SeekFrom::End(-(TAIL as i64))).ok()?;
        feed(&mut history, &mut file, TAIL, true);
    }
    // Lines of a subagent only, or a whole file without a line of the
    // session's: not a conversation to resume.
    if !history.own_lines && (history.subagent_lines || whole) {
        return None;
    }
    let prompt = (history.transcript.rows.iter()).find(|row| row.role == "user");
    let names = [
        history.custom_title.as_deref(),
        history.ai_title.as_deref(),
        prompt.map(|row| row.text.as_str()),
    ];
    let title = names.into_iter().flatten().find_map(one_line);
    Some(title)
}

/// The first line of `text` with something to read, as a title: without
/// characters that are not drawn or that turn the text around.
fn one_line(text: &str) -> Option<String> {
    let turns = |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    (text.lines())
        .map(|line| {
            let shown: String = (line.chars())
                .map(|c| if c == '\t' { ' ' } else { c })
                .filter(|c| !c.is_control() && !turns(*c))
                .collect();
            shown.trim().chars().take(TITLE).collect::<String>()
        })
        .find(|line| !line.is_empty())
}

/// Gives `history` the whole lines in the next `limit` bytes of `file`;
/// `cut` when they begin in the middle of a line.
fn feed(history: &mut History, file: &mut std::fs::File, limit: u64, mut cut: bool) {
    let mut reader = std::io::BufReader::new(file.take(limit));
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if std::mem::take(&mut cut) => {}
            // A line cut short by the limit is not JSON, and is left out.
            Ok(_) => history.line(&line),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    const C: &str = "00000000-0000-4000-8000-00000000000c";

    fn prompt(text: &str) -> Value {
        json!({"type": "user", "isSidechain": false, "message": {"role": "user", "content": text}})
    }

    fn answer(text: &str) -> Value {
        json!({"type": "assistant", "isSidechain": false,
            "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
    }

    /// Keeps `lines` as the session `id` of `folder`, last written at `at`
    /// seconds.
    fn keep(home: &Path, folder: &str, id: &str, at: u64, lines: &[Value]) {
        let dir = home.join("projects").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        let file = dir.join(format!("{id}.jsonl"));
        std::fs::write(&file, text.join("\n")).unwrap();
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at);
        (std::fs::File::options().write(true).open(file).unwrap())
            .set_modified(at)
            .unwrap();
    }

    fn list(home: &Path, folders: &[&str], known: &[&str], cap: usize) -> Vec<(String, String)> {
        let known = known.iter().map(|id| (*id).to_owned()).collect();
        let sessions = list_claude_sessions(home, folders, &known, cap, &AtomicBool::new(false));
        (sessions.into_iter())
            .map(|session| (session.id, session.title))
            .collect()
    }

    #[test]
    fn a_title_is_the_session_s_name_then_its_first_prompt_then_its_id() {
        let home = tempfile::tempdir().unwrap();
        let named = json!({"type": "custom-title", "customTitle": " Billing export "});
        let made_up = json!({"type": "ai-title", "aiTitle": "Made up"});
        keep(
            home.path(),
            "-work-app",
            A,
            30,
            &[prompt("Export the invoices"), made_up.clone(), named],
        );
        keep(
            home.path(),
            "-work-app",
            B,
            20,
            &[
                json!({"type": "mode", "sessionId": B}),
                prompt("<system-reminder>Not typed</system-reminder>"),
                prompt(&format!("\n  {}  \nand its tests", "r".repeat(300))),
                answer("Renamed it."),
            ],
        );
        keep(
            home.path(),
            "-work-app",
            C,
            10,
            &[answer("No prompt here.")],
        );
        assert_eq!(
            list(home.path(), &["/work/app"], &[], 200),
            [
                (A.to_owned(), "Billing export".to_owned()),
                (B.to_owned(), "r".repeat(TITLE)),
                (C.to_owned(), "00000000".to_owned()),
            ]
        );
        // The name Claude Code made up, without one that was given.
        keep(
            home.path(),
            "-work-app",
            C,
            10,
            &[prompt("Hello"), made_up, answer(&"long ".repeat(100))],
        );
        assert_eq!(list(home.path(), &["/work/app"], &[], 200)[2].1, "Made up");
        let listed = list_claude_sessions(
            home.path(),
            &["/work/app"],
            &HashSet::new(),
            200,
            &AtomicBool::new(false),
        );
        assert_eq!(listed[0].updated_at, 30_000);
        let stopped = AtomicBool::new(true);
        let none = list_claude_sessions(home.path(), &["/work/app"], &HashSet::new(), 9, &stopped);
        assert!(none.is_empty(), "a list nobody waits for is not read");
    }

    #[test]
    fn a_long_session_is_read_at_its_ends_only() {
        let home = tempfile::tempdir().unwrap();
        // The middle is far more than is read: a name there is not seen,
        // the first prompt and the last name are.
        let mut lines = vec![prompt("Start the migration")];
        lines.push(json!({"type": "ai-title", "aiTitle": "An early name"}));
        lines.extend((0..400).map(|step| answer(&format!("Step {step} {}", "x".repeat(1000)))));
        keep(home.path(), "-work-app", A, 10, &lines);
        assert_eq!(
            list(home.path(), &["/work/app"], &[], 200)[0].1,
            "An early name"
        );
        lines.insert(200, json!({"type": "ai-title", "aiTitle": "A middle name"}));
        lines[1] = json!({"type": "mode"});
        keep(home.path(), "-work-app", A, 10, &lines);
        assert_eq!(
            list(home.path(), &["/work/app"], &[], 200)[0].1,
            "Start the migration"
        );
        lines.push(json!({"type": "ai-title", "aiTitle": "The last name"}));
        keep(home.path(), "-work-app", A, 10, &lines);
        assert_eq!(
            list(home.path(), &["/work/app"], &[], 200)[0].1,
            "The last name"
        );
    }

    #[test]
    fn a_file_is_read_in_bytes_whatever_the_cuts_fall_on() {
        let home = tempfile::tempdir().unwrap();
        // A two-byte letter on either side of each cut.
        for pad in ["", "x"] {
            let mut lines = vec![prompt(&format!("{pad}Start {}", "\u{15f}".repeat(40_000)))];
            lines.extend((0..90).map(|_| answer(&format!("{pad}{}", "\u{15f}".repeat(1000)))));
            lines.push(json!({"type": "ai-title", "aiTitle": "Bid\u{202e}i\tand\u{7} bell"}));
            keep(home.path(), "-work-app", A, 10, &lines);
            assert_eq!(
                list(home.path(), &["/work/app"], &[], 200),
                [(A.to_owned(), "Bidi and bell".to_owned())]
            );
            // A first line longer than what is read: the id stands in.
            lines.pop();
            keep(home.path(), "-work-app", A, 10, &lines);
            assert_eq!(list(home.path(), &["/work/app"], &[], 200)[0].1, "00000000");
        }
    }

    #[test]
    fn a_session_another_folder_of_the_same_name_keeps_is_left_out() {
        let home = tempfile::tempdir().unwrap();
        let ran_in = |cwd: &str| {
            let mut line = prompt("Hi");
            line["cwd"] = json!(cwd);
            [line, answer("Hello.")]
        };
        keep(home.path(), "-work-my-app", A, 30, &ran_in("/work/my_app"));
        keep(home.path(), "-work-my-app", B, 20, &ran_in("/work/my-app"));
        // Without a folder in its lines, the name is all there is.
        keep(home.path(), "-work-my-app", C, 10, &[prompt("Hi")]);
        let ids = |folder: &str| -> Vec<String> {
            (list(home.path(), &[folder], &[], 200).into_iter())
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(ids("/work/my_app"), [A, C]);
        assert_eq!(ids("/work/my-app"), [B, C]);
    }

    #[test]
    fn the_list_is_the_newest_sessions_of_the_folders_that_are_not_known() {
        let home = tempfile::tempdir().unwrap();
        let turn = [prompt("Hi"), answer("Hello.")];
        keep(home.path(), "-work-app", A, 10, &turn);
        keep(home.path(), "-work-app-feature", B, 30, &turn);
        keep(home.path(), "-work-app", C, 20, &turn);
        // The same id under a second folder, and another folder's session.
        keep(home.path(), "-work-app-feature", A, 40, &turn);
        let other = "00000000-0000-4000-8000-00000000000d";
        keep(home.path(), "-work-another", other, 50, &turn);
        let folders = ["/work/app", "/work/app-feature", "/work/none"];
        let ids = |known: &[&str], cap| -> Vec<String> {
            (list(home.path(), &folders, known, cap).into_iter())
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(ids(&[], 200), [B, C, A]);
        assert_eq!(ids(&[], 2), [B, C], "the most recent ones");
        assert_eq!(ids(&[B], 200), [C, A], "one the app already continues");
        assert_eq!(list(home.path(), &["/work/app/"], &[], 200).len(), 2);
        assert!(list(home.path(), &["/work/none"], &[], 200).is_empty());
        assert!(list(&home.path().join("missing"), &folders, &[], 200).is_empty());
    }

    #[test]
    fn files_without_a_conversation_of_their_own_are_left_out() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("projects").join("-work-app");
        let mut inside = prompt("Inside a subagent");
        inside["isSidechain"] = json!(true);
        keep(home.path(), "-work-app", A, 10, &[inside]);
        keep(home.path(), "-work-app", B, 20, &[]);
        keep(home.path(), "-work-app", C, 30, &[json!({"type": "mode"})]);
        // Not sessions: other names, other kinds of file, a folder.
        std::fs::write(dir.join("agent-1234.jsonl"), prompt("Hi").to_string()).unwrap();
        std::fs::write(dir.join(format!("{A}.json")), prompt("Hi").to_string()).unwrap();
        std::fs::create_dir_all(dir.join(format!("{B}.jsonl.d"))).unwrap();
        #[cfg(unix)]
        {
            let real = home.path().join("real.jsonl");
            std::fs::write(&real, prompt("Hi").to_string()).unwrap();
            let link = dir.join("00000000-0000-4000-8000-00000000000f.jsonl");
            std::os::unix::fs::symlink(real, link).unwrap();
        }
        assert!(list(home.path(), &["/work/app"], &[], 200).is_empty());
        // Lines that are not understood hide nothing that is.
        let malformed = "00000000-0000-4000-8000-00000000000e";
        std::fs::write(
            dir.join(format!("{malformed}.jsonl")),
            format!(
                "not json\n[1, 2]\n{{\"type\": 5}}\n\u{0}\n{}",
                prompt("Kept")
            ),
        )
        .unwrap();
        assert_eq!(
            list(home.path(), &["/work/app"], &[], 200),
            [(malformed.to_owned(), "Kept".to_owned())]
        );
    }
}
