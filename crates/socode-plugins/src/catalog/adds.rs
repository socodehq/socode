//! What a plugin adds to SOCode, in words: the "What it adds" list of the
//! store page and the consent sheet (marketplace.md §9.3). Read from the
//! manifest's `contributes` as JSON, so a catalog written by a newer build
//! still lists what this one knows, and skips the rest.

use serde_json::Value;

/// One contribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// "Command", "Editor", …
    pub kind: &'static str,
    /// Its title as the author wrote it.
    pub title: String,
    /// What it needs to be understood: file types, where a button is, …
    pub note: String,
}

const MAX_ITEMS: usize = 200;
const MAX_TEXT: usize = 160;

/// `(manifest key, what one is called)`, in the order they are listed.
const KINDS: &[(&str, &str)] = &[
    ("modes", "Mode"),
    ("panels", "Panel"),
    ("customEditors", "Editor"),
    ("newFiles", "New file"),
    ("themes", "Theme"),
    ("agentTools", "Agent tool"),
    ("hooks", "Hook"),
    ("commands", "Command"),
    ("buttons", "Button"),
    ("statusItems", "Status bar item"),
    ("skills", "Agent skill"),
    ("mcpServers", "MCP server"),
    ("languageServers", "Language server"),
    ("editorProviders", "Code help"),
    ("keybindings", "Shortcut"),
    ("services", "Service for other plugins"),
    ("settings", "Setting"),
];

/// Everything `contributes` lists that this build can name.
pub fn adds(contributes: &Value) -> Vec<Added> {
    let mut added = Vec::new();
    for &(key, kind) in KINDS {
        for item in contributes
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if added.len() == MAX_ITEMS {
                return added;
            }
            let title = title(key, item);
            if title.is_empty() {
                continue;
            }
            let note = note(key, item);
            // One editor declared once per file type is still one editor.
            let same = added
                .iter_mut()
                .find(|a| a.kind == kind && a.title == title);
            match same {
                Some(same) if same.note.is_empty() => same.note = note,
                Some(same) if note.is_empty() || same.note.split(", ").any(|n| n == note) => {}
                Some(same) => {
                    same.note.push_str(", ");
                    same.note.push_str(&note);
                }
                None => added.push(Added { kind, title, note }),
            }
        }
    }
    added
}

fn text(item: &Value, field: &str) -> String {
    let text = item.get(field).and_then(Value::as_str).unwrap_or_default();
    text.chars().take(MAX_TEXT).collect()
}

fn list(item: &Value, field: &str) -> Vec<String> {
    item.get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(12)
        .map(|s| s.chars().take(MAX_TEXT).collect())
        .collect()
}

fn title(key: &str, item: &Value) -> String {
    match key {
        "hooks" => match text(item, "on").as_str() {
            "agent.tool.before" => "Checks agents' tool calls before they run".into(),
            "editor.save.before" => "Changes files as you save them".into(),
            on => on.to_owned(),
        },
        "keybindings" => text(item, "key"),
        "mcpServers" => text(item, "name"),
        "editorProviders" => text(item, "kind"),
        "services" => text(item, "description"),
        "skills" => {
            let path = text(item, "path");
            path.trim_end_matches('/')
                .trim_end_matches("/SKILL.md")
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned()
        }
        "languageServers" => text(item, "id"),
        _ => text(item, "title"),
    }
}

fn note(key: &str, item: &Value) -> String {
    match key {
        "customEditors" => {
            let mut names = list(item, "extensions");
            names.extend(list(item, "filenames"));
            names.join(", ")
        }
        "newFiles" => text(item, "extension"),
        "languageServers" => list(item, "extensions").join(", "),
        "editorProviders" => list(item, "languages").join(", "),
        "keybindings" => {
            let action = text(item, "action");
            if action.is_empty() {
                text(item, "command")
            } else {
                action
            }
        }
        "agentTools" if item.get("readOnly").and_then(Value::as_bool) == Some(true) => {
            "Only reads".into()
        }
        "agentTools" => "Asks you each time".into(),
        "buttons" => match text(item, "place").as_str() {
            "editor.toolbar" => "Editor toolbar",
            "editor.context" => "Editor menu",
            "files.context" => "File menu",
            "chat.message" => "Under an agent's reply",
            "terminal.toolbar" => "Terminal toolbar",
            "composer.toolbar" => "Prompt box",
            _ => "",
        }
        .into(),
        "panels" => {
            let mut areas = list(item, "areas");
            if areas.is_empty() {
                areas.push(text(item, "area"));
            }
            let names = areas.iter().map(|area| match area.as_str() {
                "right" => "Right panel",
                "dock" => "Dock",
                "tab" => "Tab",
                _ => "",
            });
            names.collect::<Vec<_>>().join(", ")
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_contributions_are_named_and_the_rest_is_skipped() {
        let added = adds(&json!({
            "themes": [{ "id": "night", "title": "Night", "path": "night.json" }],
            "customEditors": [
                { "title": "Drawing", "extensions": [".draw", ".draw.svg"] },
                { "title": "Drawing", "extensions": [".draw.png"] },
            ],
            "agentTools": [
                { "title": "Status", "readOnly": true },
                { "title": "Deploy" },
            ],
            "hooks": [{ "on": "agent.tool.before" }],
            "buttons": [{ "title": "Protect", "place": "files.context" }],
            "holograms": [{ "title": "From a newer SOCode" }],
            "commands": [{ "id": "untitled" }, "not an object"],
        }));
        let lines: Vec<String> = added
            .iter()
            .map(|a| format!("{}|{}|{}", a.kind, a.title, a.note))
            .collect();
        assert_eq!(
            lines,
            [
                "Editor|Drawing|.draw, .draw.svg, .draw.png",
                "Theme|Night|",
                "Agent tool|Status|Only reads",
                "Agent tool|Deploy|Asks you each time",
                "Hook|Checks agents' tool calls before they run|",
                "Button|Protect|File menu",
            ]
        );
        assert!(adds(&Value::Null).is_empty());
    }

    #[test]
    fn a_manifests_own_contributions_read_the_same() {
        let manifest = crate::Manifest::parse(
            r#"{"manifestVersion":1,"id":"p","name":"P","version":"1.0.0",
            "engines":{"socode":">=0.1.0"},"execution":"data",
            "contributes":{"themes":[{"id":"n","title":"Night","path":"n.json"}]}}"#,
        )
        .unwrap();
        let added = adds(&serde_json::to_value(&manifest.contributes).unwrap());
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].title, "Night");
    }
}
