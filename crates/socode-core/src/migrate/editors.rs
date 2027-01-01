//! VS Code, Cursor and Zed: the folders opened last, the shortcuts the user
//! gave commands that exist here too, and Cursor's conversations.
use super::sessions::{existing, OutsideSession, Places, Reader};
use super::{json_file, open_database, rows, Found, Shortcut};
use crate::code::lsp::client::uri_to_path;
use crate::provider::Kind;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// An editor lists every folder it ever opened: this many are offered.
const MOST_PROJECTS: usize = 40;

pub(super) fn vscode(place: &Path, places: &mut Places) -> Found {
    let user = place.join("User");
    Found {
        projects: recent(&user, places),
        shortcuts: shortcuts(&user.join("keybindings.json")),
        ..Found::default()
    }
}

pub(super) fn cursor(place: &Path, places: &mut Places) -> Found {
    let user = place.join("User");
    Found {
        projects: recent(&user, places),
        shortcuts: shortcuts(&user.join("keybindings.json")),
        sessions: chats(&user, places),
        ..Found::default()
    }
}

/// The folders VS Code's own list of recent ones names, then those it keeps
/// a workspace for, the last used first. A worktree is its project.
fn recent(user: &Path, places: &mut Places) -> Vec<String> {
    let mut folders = Vec::new();
    if let Some(db) = open_database(&user.join("globalStorage/state.vscdb")) {
        let lists: Vec<String> = rows(
            &db.conn,
            "SELECT CAST(value AS TEXT) FROM ItemTable
             WHERE key='history.recentlyOpenedPathsList'",
            |row| row.get(0),
        );
        for list in lists {
            let list: Value = serde_json::from_str(&list).unwrap_or_default();
            folders.extend(
                (list["entries"].as_array().into_iter().flatten())
                    .filter(|entry| entry["remoteAuthority"].is_null())
                    .filter_map(|entry| uri_to_path(entry["folderUri"].as_str()?)),
            );
        }
    }
    let mut kept: Vec<_> = (workspaces(user).into_iter())
        .map(|(_, folder, used)| (used, folder))
        .collect();
    kept.sort_by_key(|(used, _)| std::cmp::Reverse(*used));
    folders.extend(kept.into_iter().map(|(_, folder)| folder));
    projects(folders, places)
}

fn projects(folders: Vec<PathBuf>, places: &mut Places) -> Vec<String> {
    let mut found = existing(
        (folders.into_iter())
            .filter_map(|folder| Some(places.of(folder.to_str()?)?.project))
            .collect(),
    );
    found.truncate(MOST_PROJECTS);
    found
}

/// The workspaces of one local folder: id, folder, and when last used.
fn workspaces(user: &Path) -> Vec<(String, PathBuf, std::time::SystemTime)> {
    let entries = std::fs::read_dir(user.join("workspaceStorage"));
    (entries.into_iter().flatten().flatten())
        .filter_map(|entry| {
            let about = json_file(&entry.path().join("workspace.json"))?;
            let used = (std::fs::metadata(entry.path().join("state.vscdb")).ok())
                .or_else(|| entry.metadata().ok())?
                .modified()
                .ok()?;
            Some((
                entry.file_name().to_str()?.to_owned(),
                uri_to_path(about["folder"].as_str()?)?,
                used,
            ))
        })
        .collect()
}

/// VS Code's commands with a counterpart here.
const COMMANDS: &[(&str, &str)] = &[
    ("workbench.action.openSettings", "App: Settings"),
    ("workbench.action.showCommands", "App: Command Palette"),
    ("workbench.action.quickOpen", "App: Search"),
    ("workbench.action.findInFiles", "App: Find in Files"),
    ("workbench.action.replaceInFiles", "App: Replace in Files"),
    ("workbench.action.files.openFolder", "App: Open Project"),
    ("workbench.action.files.openFileFolder", "App: Open Project"),
    ("workbench.action.newWindow", "App: New Window"),
    (
        "workbench.action.toggleSidebarVisibility",
        "App: Toggle Sidebar",
    ),
    ("workbench.action.reloadWindow", "View: Reload"),
    ("workbench.action.zoomIn", "View: Zoom In"),
    ("workbench.action.zoomOut", "View: Zoom Out"),
    ("workbench.action.zoomReset", "View: Reset Zoom"),
    ("workbench.action.closeOtherEditors", "Tab: Close Others"),
    ("workbench.action.closeAllEditors", "Tab: Close All"),
    ("workbench.action.reopenClosedEditor", "Tab: Reopen Closed"),
    ("workbench.action.nextEditor", "Tab: Next"),
    ("workbench.action.previousEditor", "Tab: Previous"),
    ("workbench.action.navigateBack", "Tab: Back"),
    ("workbench.action.navigateForward", "Tab: Forward"),
    ("workbench.action.closeActiveEditor", "Pane: Close"),
    ("workbench.action.splitEditorRight", "Pane: Split Right"),
    ("workbench.action.splitEditor", "Pane: Split Right"),
    ("workbench.action.splitEditorDown", "Pane: Split Down"),
    ("workbench.action.focusLeftGroup", "Pane: Focus Left"),
    ("workbench.action.focusRightGroup", "Pane: Focus Right"),
    ("workbench.action.focusAboveGroup", "Pane: Focus Up"),
    ("workbench.action.focusBelowGroup", "Pane: Focus Down"),
    ("workbench.action.terminal.new", "Terminal: New"),
    (
        "workbench.action.terminal.toggleTerminal",
        "Terminal: Toggle Dock",
    ),
    ("actions.find", "Editor: Find"),
    ("editor.action.startFindReplaceAction", "Editor: Replace"),
];

fn shortcuts(path: &Path) -> Vec<Shortcut> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(list) = serde_json::from_str::<Vec<Value>>(&without_comments(&text)) else {
        return Vec::new();
    };
    let mut found: Vec<Shortcut> = Vec::new();
    for entry in list {
        // `-command` takes a default away.
        let command = (entry["command"].as_str())
            .and_then(|id| COMMANDS.iter().find(|(theirs, _)| *theirs == id));
        let (Some((_, command)), Some(keys)) = (command, entry["key"].as_str().and_then(keys))
        else {
            continue;
        };
        // The last rule counts.
        found.retain(|known| known.command != *command && known.keys != keys);
        found.push(Shortcut { command, keys });
    }
    found
}

/// `shift+cmd+p` as `cmd-shift-p`; `None` for two strokes in a row, and for
/// a key pressed without a modifier.
fn keys(theirs: &str) -> Option<String> {
    let theirs = theirs.trim().to_lowercase();
    if theirs.contains(' ') {
        return None;
    }
    let mut parts: Vec<&str> = theirs.split('+').collect();
    let key = match parts.pop()? {
        // `cmd++`
        "" => return None,
        "pageup" => "pageup",
        "pagedown" => "pagedown",
        key => key,
    };
    let held = |names: &[&str]| parts.iter().any(|part| names.contains(part));
    let mut ours = String::new();
    for (names, name) in [
        (&["ctrl"][..], "ctrl-"),
        (&["alt", "option"], "alt-"),
        (&["cmd", "meta", "win"], "cmd-"),
        (&["shift"], "shift-"),
    ] {
        if held(names) {
            ours.push_str(name);
        }
    }
    let known = ["ctrl", "alt", "option", "cmd", "meta", "win", "shift"];
    if ours.is_empty() || ours == "shift-" || !parts.iter().all(|part| known.contains(part)) {
        return None;
    }
    Some(ours + key)
}

/// `text` as plain JSON: its comments and trailing commas taken out.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                quoted = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                let mut last = ' ';
                for c in chars.by_ref().skip(1) {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (']' | '}', _) => {
                let kept = out.trim_end();
                if kept.ends_with(',') {
                    out.truncate(kept.len() - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Cursor's conversations, from the one table that lists them: the database
/// beside it holds gigabytes.
fn chats(user: &Path, places: &mut Places) -> Vec<OutsideSession> {
    let file = user.join("globalStorage/state.vscdb");
    let Some(db) = open_database(&file) else {
        return Vec::new();
    };
    let folders: HashMap<String, PathBuf> = (workspaces(user).into_iter())
        .map(|(id, folder, _)| (id, folder))
        .collect();
    let listed: Vec<(String, Option<String>, i64, Option<String>)> = rows(
        &db.conn,
        "SELECT h.composerId, h.workspaceId, coalesce(h.lastUpdatedAt, h.createdAt, 0),
                json_extract(h.value, '$.name')
         FROM composerHeaders h
         WHERE coalesce(h.isArchived,0)=0 AND coalesce(h.isSubagent,0)=0 AND json_valid(h.value)
           AND EXISTS(SELECT 1 FROM cursorDiskKV k
                      WHERE k.key >= 'bubbleId:' || h.composerId || ':'
                        AND k.key <  'bubbleId:' || h.composerId || ';')",
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    );
    (listed.into_iter())
        .filter_map(|(id, workspace, updated_at, title)| {
            let folder = folders.get(&workspace?)?.to_str()?;
            let place = places.of(folder)?;
            Some(OutsideSession {
                reader: Reader::Cursor,
                kind: Kind::Cursor,
                id,
                file: file.clone(),
                folder: folder.to_owned(),
                project: place.project,
                worktree: place.worktree,
                title: title.filter(|title| !title.trim().is_empty()),
                updated_at: updated_at.max(0) as u64,
            })
        })
        .collect()
}

/// Zed keeps one database per release channel; a window of several folders
/// lists them a line each.
pub(super) fn zed(place: &Path, places: &mut Places) -> Found {
    let mut folders: Vec<(String, String)> = Vec::new();
    for channel in ["0-stable", "0-preview"] {
        if let Some(db) = open_database(&place.join("db").join(channel).join("db.sqlite")) {
            folders.extend(rows(
                &db.conn,
                "SELECT timestamp, paths FROM workspaces
                 WHERE remote_connection_id IS NULL AND paths<>''",
                |row| Ok((row.get(0)?, row.get(1)?)),
            ));
        }
    }
    folders.sort_by(|a, b| b.0.cmp(&a.0));
    let folders = (folders.iter())
        .flat_map(|(_, paths)| paths.lines().map(PathBuf::from))
        .collect();
    Found {
        projects: projects(folders, places),
        ..Found::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_with_a_counterpart_come_over_as_the_last_rule_has_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keybindings.json");
        std::fs::write(
            &path,
            r#"// The user's own // rules
            [
              { "key": "shift+cmd+p", "command": "workbench.action.quickOpen" }, /* one */
              { "key": "ctrl+t", "command": "workbench.action.terminal.new", "when": "a // b" },
              { "key": "alt+cmd+t", "command": "workbench.action.terminal.new" },
              { "key": "cmd+k cmd+s", "command": "workbench.action.showCommands" },
              { "key": "f5", "command": "actions.find" },
              { "key": "cmd+j", "command": "-workbench.action.zoomIn" },
              { "key": "cmd+e", "command": "some.extension" },
            ]"#,
        )
        .unwrap();
        let found: Vec<_> = (shortcuts(&path).into_iter())
            .map(|s| (s.command, s.keys))
            .collect();
        assert_eq!(
            found,
            [
                ("App: Search", "cmd-shift-p".to_owned()),
                ("Terminal: New", "alt-cmd-t".to_owned()),
            ]
        );
    }
}
