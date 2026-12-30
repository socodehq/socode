//! What a chat's `Artifact` tool call published on claude.ai, and which file
//! contents its record still proves (docs/native/artifacts.md).
use crate::{
    store::Store,
    tool::{ToolCall, ToolState},
    transcript::Row,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

/// The largest file kept. Pages an agent writes are far smaller; what is
/// larger is most likely data that found its way into a page.
pub const MAX_BYTES: u64 = 24 * 1024 * 1024;
/// How many versions of one artifact are kept.
pub const KEEP_VERSIONS: usize = 10;

/// What a finished call published. Its result is the only record of the
/// address.
#[derive(Clone, Debug, PartialEq)]
pub struct Published {
    pub url: String,
    /// The file as the call named it.
    pub path: String,
    pub description: Option<String>,
    pub version: Option<u32>,
    /// Nobody else could open it then.
    pub private: bool,
}

/// An artifact as SOCode keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Artifact {
    pub id: i64,
    pub url: String,
    /// The published file, where the agent wrote it.
    pub path: String,
    pub project: String,
    pub session: i64,
    pub title: String,
    pub description: Option<String>,
    pub private: bool,
    /// Newest first, never empty.
    pub versions: Vec<Version>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub number: u32,
    /// Unix milliseconds.
    pub at: u64,
    /// SOCode's copy, if there is one.
    pub file: Option<PathBuf>,
}

pub fn published(call: &ToolCall) -> Option<Published> {
    if call.name != "Artifact" || call.state != ToolState::Completed {
        return None;
    }
    let input: serde_json::Value = serde_json::from_str(&call.input).ok()?;
    let path = input["file_path"].as_str()?;
    let (_, page) =
        (call.output.strip_prefix("Published ")?).split_once(" at https://claude.ai/")?;
    let (page, rest) = page.split_at(
        page.find(|c: char| c.is_whitespace() || c == '(')
            .unwrap_or(page.len()),
    );
    let url = format!("https://claude.ai/{page}");
    let note = (rest.trim_start().strip_prefix('('))
        .and_then(|note| note.split_once(')'))
        .map_or("", |(note, _)| note);
    let mut notes = note.split(',').map(str::trim);
    is_address(&url).then(|| Published {
        url,
        path: path.to_owned(),
        description: (input["description"].as_str())
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned),
        version: (notes.clone()).find_map(|n| n.strip_prefix("Version ")?.parse().ok()),
        private: notes.any(|n| n == "private"),
    })
}

pub fn is_address(url: &str) -> bool {
    url.starts_with("https://claude.ai/") && url.contains("/artifact/")
}

/// `url` without what may follow the artifact's id.
pub fn address(url: &str) -> &str {
    url[..url.find(['?', '#']).unwrap_or(url.len())].trim_end_matches('/')
}

pub fn is_html(path: &str) -> bool {
    has_extension(path, &["html", "htm"])
}

pub fn is_markdown(path: &str) -> bool {
    has_extension(path, &["md", "markdown"])
}

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    (Path::new(path).extension())
        .is_some_and(|e| extensions.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

/// The page's own title, else the file's name.
pub fn title(path: &str, page: Option<&str>) -> String {
    page.and_then(html_title).unwrap_or_else(|| {
        Path::new(path)
            .file_stem()
            .map_or_else(|| path.to_owned(), |name| name.to_string_lossy().into())
    })
}

fn html_title(page: &str) -> Option<String> {
    let lower = page.to_ascii_lowercase();
    let start = lower.find("<title")?;
    // A drawing has titles of its own.
    if lower[..start].contains("<svg") {
        return None;
    }
    let start = start + lower[start..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let text = decode_entities(&page[start..end]);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // On bytes: the twelfth may be inside a letter.
        let Some(end) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let decoded = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The file's content, unless it is gone or too large to keep.
pub fn read(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::metadata(path).ok()?;
    (file.is_file() && file.len() <= MAX_BYTES)
        .then(|| std::fs::read(path).ok())
        .flatten()
}

/// A publish found in a stored chat.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub call: String,
    pub made: Published,
    /// When the turn it belongs to began, if the chat has that.
    pub at: Option<u64>,
    pub content: Option<Vec<u8>>,
}

/// Every publish in `rows`, a chat that works in `folder`, with the content
/// it published. The last publish of a file has the file itself, unless a
/// newer chat in `claimed` published another from there. The rest have what the
/// chat's own writes and edits add up to, and only while nothing else that
/// could have changed the file ran in between.
pub fn published_in(rows: &[Row], folder: &str, claimed: &mut HashSet<PathBuf>) -> Vec<Found> {
    const HARMLESS: [&str; 9] = [
        "Artifact",
        "Glob",
        "Grep",
        "LS",
        "Read",
        "TodoWrite",
        "ToolSearch",
        "WebFetch",
        "WebSearch",
    ];
    let mut known: HashMap<PathBuf, String> = HashMap::new();
    let mut found = Vec::new();
    let mut at = None;
    for row in rows {
        at = row.sent_at.or(at);
        if row.role != "tool" {
            continue;
        }
        let Ok(call) = serde_json::from_str::<ToolCall>(&row.text) else {
            known.clear();
            continue;
        };
        if let Some(mut made) = published(&call) {
            let path = Path::new(folder).join(&made.path);
            made.path = path.to_string_lossy().into_owned();
            found.push(Found {
                call: call.id,
                made,
                at,
                content: known.get(&path).map(|text| text.clone().into_bytes()),
            });
        } else if matches!(call.name.as_str(), "Write" | "Edit") {
            if call.state == ToolState::Failed {
                continue;
            }
            let input: serde_json::Value = serde_json::from_str(&call.input).unwrap_or_default();
            let Some(path) = input["file_path"].as_str() else {
                known.clear();
                continue;
            };
            let path = Path::new(folder).join(path);
            let text = (call.state == ToolState::Completed)
                .then(|| match call.name.as_str() {
                    "Write" => input["content"].as_str().map(str::to_owned),
                    _ => edited(known.get(&path)?, &input),
                })
                .flatten();
            match text {
                Some(text) => drop(known.insert(path, text)),
                None => drop(known.remove(&path)),
            }
        } else if !HARMLESS.contains(&call.name.as_str()) {
            known.clear();
        }
    }
    for item in found.iter_mut().rev() {
        let path = PathBuf::from(&item.made.path);
        if !claimed.insert(path.clone()) {
            continue;
        }
        item.content = read(&path).or(item.content.take());
    }
    found
}

/// Set once the stored chats have been looked through.
const FILLED: &str = "artifact-library-filled";

/// Keeps what the stored chats published before there was a library, once.
/// Holds the store for one chat at a time.
pub fn fill(store: &Mutex<Store>) -> Result<(), String> {
    let locked = || -> Result<MutexGuard<'_, Store>, String> {
        store.lock().map_err(|_| "The store is unavailable".into())
    };
    let (sessions, folders) = {
        let store = locked()?;
        if store.setting(FILLED)?.is_some() {
            return Ok(());
        }
        (store.sessions()?, store.session_worktrees()?)
    };
    let mut claimed = HashSet::new();
    // The chat used last first: a file at one path is most likely its.
    for session in sessions {
        let rows = {
            let store = locked()?;
            if !store.session_mentions(session.id, &["\"Artifact\""])? {
                continue;
            }
            // A chat that cannot be read has nothing to give.
            let Ok(chat) = store.load(session.id) else {
                continue;
            };
            let mut rows = chat.rows;
            if let Ok(Some(before)) = store.history_before(session.id) {
                if let Ok(page) = store.load_before(session.id, before, true) {
                    rows.splice(0..0, page.rows);
                }
            }
            rows
        };
        let worktree = folders
            .get(&session.id)
            .and_then(|folder| folder.as_deref());
        for found in published_in(&rows, worktree.unwrap_or(&session.cwd), &mut claimed) {
            locked()?.save_artifact(&session, &found, session.updated_at)?;
        }
    }
    locked()?.save_setting(FILLED, "1")
}

fn edited(text: &str, input: &serde_json::Value) -> Option<String> {
    let (old, new) = (input["old_string"].as_str()?, input["new_string"].as_str()?);
    let times = text.matches(old).count();
    let all = input["replace_all"].as_bool().unwrap_or(false);
    (!old.is_empty() && (times == 1 || (all && times > 0))).then(|| text.replace(old, new))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PLAN: &str = "https://claude.ai/artifact/plan-1";

    fn row(id: &str, name: &str, input: serde_json::Value, output: &str) -> Row {
        let mut call = ToolCall::new(id, name);
        call.input = input.to_string();
        call.output = output.to_owned();
        call.state = ToolState::Completed;
        Row {
            role: "tool".into(),
            text: serde_json::to_string(&call).unwrap(),
            first: false,
            sent_at: None,
        }
    }

    fn write(path: &str, content: &str) -> Row {
        let input = json!({"file_path": path, "content": content});
        row("w", "Write", input, "")
    }

    fn edit(path: &str, old: &str, new: &str) -> Row {
        let input = json!({"file_path": path, "old_string": old, "new_string": new});
        row("e", "Edit", input, "")
    }

    fn publish(id: &str, path: &str, version: u32) -> Row {
        let output = format!("Published {path} at {PLAN} (Version {version}, private)");
        row(id, "Artifact", json!({"file_path": path}), &output)
    }

    fn contents(rows: &[Row]) -> Vec<Option<String>> {
        (published_in(rows, "/gone", &mut HashSet::new()).into_iter())
            .map(|found| found.content.map(|c| String::from_utf8(c).unwrap()))
            .collect()
    }

    #[test]
    fn a_result_names_the_version_and_who_could_open_it() {
        let read = |output: &str| {
            let mut call = ToolCall::new("1", "Artifact");
            call.input = json!({"file_path": "plan.html"}).to_string();
            call.output = output.into();
            call.state = ToolState::Completed;
            published(&call).map(|made| (made.version, made.private))
        };
        let at = |note: &str| read(&format!("Published plan.html at {PLAN}{note}"));
        assert_eq!(at(" (Version 3, private)\nMore"), Some((Some(3), true)));
        assert_eq!(at(" (Version 4, shared)"), Some((Some(4), false)));
        assert_eq!(at(""), Some((None, false)));
        for other in [
            "Published plan.html at https://example.com/artifact/plan-1".into(),
            "Published plan.html at https://claude.ai/settings".into(),
            format!("See {PLAN} for an example."),
        ] {
            assert_eq!(read(&other), None, "{other}");
        }
    }

    #[test]
    fn only_a_finished_publish_call_is_an_artifact() {
        let made = |name: &str, input: serde_json::Value, state| {
            let mut call = ToolCall::new("1", name);
            call.input = input.to_string();
            call.output = format!("Published plan.html at {PLAN}");
            call.state = state;
            published(&call)
        };
        let input = json!({"file_path": "plan.html", "description": "A week away"});
        let found = made("Artifact", input.clone(), ToolState::Completed).unwrap();
        assert_eq!((&*found.url, &*found.path), (PLAN, "plan.html"));
        assert_eq!(found.description.as_deref(), Some("A week away"));
        assert_eq!(made("Artifact", input.clone(), ToolState::Running), None);
        assert_eq!(made("Write", input, ToolState::Completed), None);
        let read = json!({"action": "read"});
        assert_eq!(made("Artifact", read, ToolState::Completed), None);
    }

    #[test]
    fn an_address_is_the_same_whatever_follows_its_id() {
        for other in ["", "/", "?version=2", "#part", "/?a=b#c"] {
            assert_eq!(address(&format!("{PLAN}{other}")), PLAN, "{other}");
        }
    }

    #[test]
    fn the_title_is_the_pages_own_else_the_files_name() {
        let named = |page: &str| title("/work/trip-plan.html", Some(page));
        assert_eq!(
            named("<!doctype html><html><head><TITLE lang=en>\n A week\n &amp; more </Title>"),
            "A week & more"
        );
        assert_eq!(
            named("<title>One</title><svg><title>Two</title></svg>"),
            "One"
        );
        for page in [
            "<p>No title</p>",
            "<title> </title>",
            "<title>Never closed",
            "<svg><title>A drawing's</title></svg>",
        ] {
            assert_eq!(named(page), "trip-plan", "{page}");
        }
        assert_eq!(title("/work/notes.md", None), "notes");
    }

    #[test]
    fn a_lost_file_is_rebuilt_from_the_chats_own_writes_and_edits() {
        let rows = [
            write("plan.html", "<p>Day one</p>"),
            publish("1", "plan.html", 1),
            edit("/gone/plan.html", "one", "two"),
            write("other.html", "x"),
            publish("2", "plan.html", 2),
        ];
        let [first, second] = &contents(&rows)[..] else {
            panic!()
        };
        assert_eq!(first.as_deref(), Some("<p>Day one</p>"));
        assert_eq!(second.as_deref(), Some("<p>Day two</p>"));
    }

    #[test]
    fn a_lost_file_is_not_guessed() {
        let made = write("plan.html", "one one");
        let shown = publish("1", "plan.html", 1);
        let shell = row("b", "Bash", json!({"command": "make"}), "");
        for between in [
            shell,
            edit("plan.html", "one", "two"),
            edit("plan.html", "missing", "two"),
            row("w", "Write", json!({"file_path": "plan.html"}), ""),
        ] {
            assert_eq!(contents(&[made.clone(), between, shown.clone()]), [None]);
        }
        assert_eq!(contents(std::slice::from_ref(&shown)), [None]);
        let mut failed = edit("plan.html", "missing", "two");
        failed.text = failed.text.replace("completed", "failed");
        assert_eq!(contents(&[made, failed, shown]), [Some("one one".into())]);
    }

    #[test]
    fn the_file_belongs_to_the_last_publish_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_str().unwrap();
        std::fs::write(dir.path().join("plan.html"), "now").unwrap();
        let rows = [publish("1", "plan.html", 1), publish("2", "plan.html", 2)];
        let mut claimed = HashSet::new();
        let found = published_in(&rows, folder, &mut claimed);
        assert_eq!(found[0].content, None);
        assert_eq!(found[1].content.as_deref(), Some(&b"now"[..]));
        // An older chat's page from the same path was another one.
        assert_eq!(
            published_in(&rows[..1], folder, &mut claimed)[0].content,
            None
        );
    }

    #[test]
    fn a_very_large_file_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.html");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_BYTES).unwrap();
        assert!(read(&path).is_some());
        file.set_len(MAX_BYTES + 1).unwrap();
        assert!(read(&path).is_none());
        assert!(read(dir.path()).is_none());
    }

    #[test]
    fn entities_are_decoded_beside_wide_letters() {
        assert_eq!(decode_entities("a &amp; b &#8212; c"), "a & b \u{2014} c");
        let wide = "&\u{20ac}\u{20ac}\u{20ac}\u{20ac}\u{20ac}";
        assert_eq!(decode_entities(wide), wide);
    }
}
