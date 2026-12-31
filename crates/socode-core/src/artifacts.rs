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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Published {
    pub url: String,
    /// The file as the call named it, empty without one.
    pub path: String,
    /// The title the call gave it.
    pub title: Option<String>,
    /// All of a document, when the call that made it held all of it.
    pub text: Option<String>,
    pub description: Option<String>,
    pub version: Option<u32>,
    /// Nobody else could open it then.
    pub private: bool,
}

impl Published {
    pub fn name(&self, page: Option<&str>) -> String {
        (self.title.clone()).unwrap_or_else(|| match self.path.is_empty() {
            true => "Untitled".into(),
            false => title(&self.path, page),
        })
    }

    /// Made with Claude Docs, which has no file and names no versions.
    pub fn is_document(&self) -> bool {
        self.path.is_empty() && self.version.is_none()
    }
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

/// The tool of the Claude Docs connector that `name` is.
fn docs_tool(name: &str) -> Option<&str> {
    name.split_once("Claude_Docs__").map(|(_, tool)| tool)
}

/// Whether a call of the tool `name` may have published something.
pub fn publishes(name: &str) -> bool {
    name == "Artifact" || docs_tool(name).is_some()
}

/// Whether `call` may have changed a document, so that an earlier call no
/// longer holds all of it.
pub fn edits_document(call: &ToolCall) -> bool {
    matches!(
        docs_tool(&call.name),
        Some("batch" | "create" | "update" | "delete")
    )
}

pub fn published(call: &ToolCall) -> Option<Published> {
    if call.state != ToolState::Completed || !publishes(&call.name) {
        return None;
    }
    let input: serde_json::Value = serde_json::from_str(&call.input).ok()?;
    if docs_tool(&call.name).is_some() {
        return document(&input, &call.output);
    }
    let path = input["file_path"].as_str().unwrap_or_default();
    let (_, page) =
        (call.output.strip_prefix("Published ")?).split_once("at https://claude.ai/")?;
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
        title: (path.is_empty()).then(|| filled(&input["title"])).flatten(),
        text: None,
        description: filled(&input["description"]),
        version: (notes.clone()).find_map(|n| n.strip_prefix("Version ")?.parse().ok()),
        private: notes.any(|n| n == "private") || rest.contains("readable by only you"),
    })
}

/// The document a Claude Docs call answered about. Advice to the agent
/// follows the JSON of its result.
fn document(input: &serde_json::Value, output: &str) -> Option<Published> {
    let results = serde_json::Deserializer::from_str(output);
    let result: serde_json::Value = results.into_iter().next()?.ok()?;
    let frame = &result["frame"];
    let url = (frame["artifactUrl"].as_str())
        .or(frame["url"].as_str())
        .filter(|url| is_address(url))?;
    let made = &input["container"]["create"];
    let alone = input["batch"].as_array().is_none_or(Vec::is_empty);
    Some(Published {
        url: url.to_owned(),
        title: filled(&made["name"]),
        text: filled(&made["doc"]["markdown"]).filter(|text| alone && is_whole(text)),
        ..Default::default()
    })
}

/// Whether `text` is a document, not an outline: it has no blocks kept
/// elsewhere or still to be written, and more than headings.
fn is_whole(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim);
    !text.contains("<?claude") && lines.any(|line| !line.is_empty() && !line.starts_with('#'))
}

fn filled(value: &serde_json::Value) -> Option<String> {
    (value.as_str())
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

pub fn is_address(url: &str) -> bool {
    url.starts_with("https://claude.ai/") && address(url).contains("/artifact/")
}

/// `url` without what may follow the artifact's id.
pub fn address(url: &str) -> &str {
    url[..url.find(['?', '#']).unwrap_or(url.len())].trim_end_matches('/')
}

/// Whether both address one artifact: a link may carry its title before the id.
pub fn same_artifact(a: &str, b: &str) -> bool {
    address(a) == address(b) || (is_address(a) && is_address(b) && id(a) == id(b))
}

/// The id at the end of an artifact's address.
pub fn id(url: &str) -> &str {
    let last = address(url).rsplit('/').next().unwrap_or_default();
    match last.rsplit_once('-') {
        // The length of an id.
        Some((_, id)) if id.len() == 22 => id,
        _ => last,
    }
}

/// Whether claude.ai's page at `url` is the one of the artifact at `home`.
pub fn shows_artifact(home: &str, url: &str) -> bool {
    let id = id(home);
    (address(url).strip_prefix("https://claude.ai/")).is_some_and(|path| {
        path.split('/').any(|part| {
            (part.strip_suffix(id)).is_some_and(|title| title.is_empty() || title.ends_with('-'))
        })
    })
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
        if edits_document(&call) {
            (found.iter_mut()).for_each(|found: &mut Found| found.made.text = None);
        }
        if let Some(mut made) = published(&call) {
            if made.path.is_empty() {
                found.push(Found {
                    call: call.id,
                    made,
                    at,
                    content: None,
                });
                continue;
            }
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
        if item.made.path.is_empty() {
            item.content = item.made.text.take().map(String::into_bytes);
            continue;
        }
        let path = PathBuf::from(&item.made.path);
        if !claimed.insert(path.clone()) {
            continue;
        }
        item.content = read(&path).or(item.content.take());
    }
    found
}

/// The last look through the stored chats: 1 took the artifacts published from
/// a file, 2 the rest.
const FILLED: &str = "artifact-library-filled";
const FILLS: &str = "2";

/// Keeps what the stored chats published before there was a library, once.
/// Holds the store for one chat at a time.
pub fn fill(store: &Mutex<Store>) -> Result<(), String> {
    let locked = || -> Result<MutexGuard<'_, Store>, String> {
        store.lock().map_err(|_| "The store is unavailable".into())
    };
    let (sessions, folders, before) = {
        let store = locked()?;
        let before = store.setting(FILLED)?;
        if before.as_deref() == Some(FILLS) {
            return Ok(());
        }
        (store.sessions()?, store.session_worktrees()?, before)
    };
    let mut claimed = HashSet::new();
    // The chat used last first: a file at one path is most likely its.
    for session in sessions {
        let rows = {
            let store = locked()?;
            if !store.session_mentions(session.id, &["\"Artifact\"", "Claude_Docs__"])? {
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
            if before.is_some() && !found.made.path.is_empty() {
                continue;
            }
            locked()?.save_artifact(&session, &found, session.updated_at)?;
        }
    }
    locked()?.save_setting(FILLED, FILLS)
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
        let now = at(" (Version 1, version id 0a1b) Icon: chart. Stored - readable by only you.");
        assert_eq!(now, Some((Some(1), true)));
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
    }

    #[test]
    fn an_artifact_without_a_file_has_the_title_of_its_call() {
        let mut call = ToolCall::new("1", "Artifact");
        call.input = json!({"type_url": "example/board", "title": "Team board"}).to_string();
        call.output = format!("Published board at {PLAN} (Version 1, version id 0a1b)");
        call.state = ToolState::Completed;
        let made = published(&call).unwrap();
        assert_eq!((&*made.path, &*made.name(None)), ("", "Team board"));
        assert!(!made.is_document());
        call.input = "{}".into();
        assert_eq!(published(&call).unwrap().name(None), "Untitled");
    }

    /// A call of the Claude Docs connector that made a document of `markdown`.
    fn document(markdown: &str) -> Row {
        let made = json!({"name": "Trip notes", "doc": {"blocks": {}, "markdown": markdown}});
        let input = json!({"batch": [], "container": {"kind": "project", "create": made}});
        let answer = json!({"verdict": "ok", "frame": {"url": PLAN, "artifactUrl": PLAN}});
        let output = format!("{answer}\n\nThe doc's viewer is at {PLAN}.");
        row("d", "mcp__claude_ai_Claude_Docs__batch", input, &output)
    }

    #[test]
    fn a_document_has_its_text_only_from_a_call_that_holds_all_of_it() {
        let whole = "# Trip\n\nWe leave on Monday.";
        let found = published_in(&[document(whole)], "/work", &mut HashSet::new());
        assert_eq!(found[0].made.url, PLAN);
        assert_eq!(found[0].made.name(None), "Trip notes");
        assert!(found[0].made.is_document());
        assert_eq!(contents(&[document(whole)]), [Some(whole.to_owned())]);

        for outline in [
            "# Trip\n\n<?claude block s1?>\n\nWe leave on Monday.",
            "# Trip\n\n## Days\n\n## Costs",
            "",
        ] {
            assert_eq!(contents(&[document(outline)]), [None], "{outline}");
        }
        let docs = |tool: &str| {
            let name = format!("mcp__claude_ai_Claude_Docs__{tool}");
            row("e", &name, json!({"ref": {}}), "{\"verdict\":\"ok\"}")
        };
        assert_eq!(contents(&[document(whole), docs("update")]), [None]);
        let read = contents(&[document(whole), docs("read")]);
        assert_eq!(read, [Some(whole.to_owned())]);
        // A result that is cut is no result.
        let mut cut = document(whole);
        cut.text = cut.text.replace("The doc's viewer", "").replace("}}", "");
        assert!(contents(&[cut]).is_empty());
    }

    #[test]
    fn a_link_may_carry_the_title_before_the_id() {
        let id = "a1B2c3D4e5F6g7H8i9J0k1";
        let link = |last: &str| format!("https://claude.ai/artifact/{last}");
        assert!(same_artifact(&link(id), &link(&format!("trip-notes-{id}"))));
        assert!(same_artifact(
            &link(id),
            &format!("https://claude.ai/code/artifact/{id}?a=b")
        ));
        assert!(!same_artifact(&link("plan-1"), &link("other-1")));
        assert!(!same_artifact(
            &link(id),
            &format!("https://example.com/{id}")
        ));
    }

    #[test]
    fn a_page_shows_an_artifact_when_its_path_has_the_id() {
        let id = "a1B2c3D4e5F6g7H8i9J0k1";
        let home = format!("https://claude.ai/artifact/trip-notes-{id}");
        for path in [
            format!("artifact/{id}"),
            format!("artifact/other-title-{id}"),
            format!("code/artifact/{id}"),
            format!("artifact/{id}/edit"),
            format!("artifact/{id}?version=2#part"),
        ] {
            let url = format!("https://claude.ai/{path}");
            assert!(shows_artifact(&home, &url), "{url}");
        }
        for url in [
            "https://claude.ai/new".to_owned(),
            format!("https://claude.ai/login?returnTo=/artifact/{id}"),
            "https://claude.ai/artifact/z1B2c3D4e5F6g7H8i9J0k1".to_owned(),
            format!("https://example.com/artifact/{id}"),
        ] {
            assert!(!shows_artifact(&home, &url), "{url}");
        }
    }

    #[test]
    fn an_artifact_named_after_the_path_is_no_address() {
        assert!(is_address(PLAN) && is_address(&format!("{PLAN}?version=2")));
        for url in [
            "https://claude.ai/login?returnTo=/artifact/a1",
            "https://claude.ai/new#/artifact/a1",
            "https://example.com/artifact/a1",
        ] {
            assert!(!is_address(url), "{url}");
        }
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
