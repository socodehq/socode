//! Plugin buttons in the app's own screens (`contributes.buttons`,
//! contribution-points.md §19): icons in the file editor's, terminal's,
//! prompt box's and agent messages' toolbars, and entries in the file
//! editor's and file tree's right-click menus. A click runs the plugin's
//! command in its worker with the place's context as `args`.
//!
//! Places ask for their buttons while they draw; with no plugin buttons
//! that is a walk over the active plugins and no allocation. Plugins are a
//! Global whose changes refresh every window (`plugins::apply`), so a
//! toolbar shows a new plugin's buttons on its next frame.

use gpui::{
    AnyWindowHandle, App, Div, EntityInputHandler, Role, SharedString, Stateful, WeakEntity, div,
    prelude::*, px,
};
use serde_json::Value;
use socode_core::plugins::socode_plugins::contributions::{ButtonEntry, ButtonTarget};

use crate::plugin_views::render::style::{FALLBACK_ICON, icon_path};
use crate::popover::{MenuAction, MenuItem};
use crate::theme::{content, tip};

pub(crate) use socode_core::plugins::socode_plugins::contributions::ButtonPlace as Place;

/// Menu picks of plugin buttons: `plugin-button:<key>/<id>`.
const MENU_PREFIX: &str = "plugin-button:";

/// More plugin entries than this in one menu go into a "Plugins" submenu.
const SUBMENU_AFTER: usize = 3;

/// One plugin button shown in a place.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Button {
    pub key: String,
    pub id: String,
    pub title: SharedString,
    pub command: String,
    /// The app's icon path for the entry's icon (the fallback glyph for a
    /// name SOCode does not have); `None` when the entry names none.
    pub icon: Option<&'static str>,
}

impl Button {
    fn menu_id(&self) -> String {
        format!("{MENU_PREFIX}{}/{}", self.key, self.id)
    }
}

/// The buttons of active plugins for `place`, in plugin order. `path` is
/// the file or folder the place is about (editor and file places), which
/// `extensions` and `target` filter on. Plugins that are off in its project
/// (the focused one without a path) offer none.
pub(crate) fn buttons(place: Place, path: Option<&str>, is_dir: bool, cx: &App) -> Vec<Button> {
    let Some(plugins) = cx.try_global::<crate::plugins::Plugins>() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (key, manifest) in plugins.active_at(path) {
        // Commands run in a worker; a tier without one cannot answer.
        if !manifest.execution.has_worker() {
            continue;
        }
        for entry in &manifest.contributes.buttons {
            if shows(entry, place, path, is_dir) && runs_in_worker(manifest, &entry.command) {
                found.push(Button {
                    key: key.to_owned(),
                    id: entry.id.clone(),
                    title: SharedString::from(entry.title.clone()),
                    command: entry.command.clone(),
                    icon: entry.icon.as_deref().map(icon_path),
                });
            }
        }
    }
    found
}

/// Whether `command` is one of the plugin's handler commands (an alias
/// names a built-in action, which no worker answers).
fn runs_in_worker(
    manifest: &socode_core::plugins::socode_plugins::Manifest,
    command: &str,
) -> bool {
    manifest
        .contributes
        .commands
        .iter()
        .any(|c| c.id == command && c.action.is_none())
}

/// Whether `entry` shows in `place` for `path` (a folder when `is_dir`).
fn shows(entry: &ButtonEntry, place: Place, path: Option<&str>, is_dir: bool) -> bool {
    if entry.place != place {
        return false;
    }
    if place == Place::FilesContext {
        let fits = match entry.target.unwrap_or(ButtonTarget::File) {
            ButtonTarget::File => !is_dir,
            ButtonTarget::Folder => is_dir,
            ButtonTarget::Any => true,
        };
        if !fits {
            return false;
        }
    }
    if entry.extensions.is_empty() {
        return true;
    }
    let Some(path) = path else {
        return false;
    };
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_lowercase();
    entry
        .extensions
        .iter()
        .any(|extension| name.ends_with(&extension.to_lowercase()))
}

/// A toolbar's icon button for `button`, `side` points square, its tooltip
/// the button's title. The place adds `on_click` and calls [`run`].
pub(crate) fn icon_button(button: &Button, side: f32) -> Stateful<Div> {
    div()
        .id(SharedString::from(button.menu_id()))
        .role(Role::Button)
        .aria_label(button.title.clone())
        .tooltip(tip(button.title.clone()))
        .group("plugin-button")
        .cursor_pointer()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded_md()
        .hover(|s| s.bg(content(0.1)))
        .child(
            crate::theme::icon(button.icon.unwrap_or(FALLBACK_ICON), 14.)
                .group_hover("plugin-button", |s| s.text_color(content(1.))),
        )
}

/// Runs `button`'s command with `args`; `then` gets the command's answer.
pub(crate) fn run(
    button: &Button,
    args: Value,
    cx: &mut App,
    then: impl FnOnce(Value, &mut App) + 'static,
) {
    crate::plugin_workers::invoke_with(button.key.clone(), button.command.clone(), args, cx, then);
}

/// A menu's plugin entries, after a separator; more than a few go into one
/// "Plugins" submenu. Empty when there are no buttons.
pub(crate) fn menu_items(buttons: &[Button]) -> Vec<MenuItem> {
    if buttons.is_empty() {
        return Vec::new();
    }
    let actions: Vec<MenuAction> = buttons
        .iter()
        .map(|button| {
            let action = MenuAction::new(button.menu_id(), button.title.clone());
            match button.icon {
                Some(icon) => action.icon(icon),
                None => action,
            }
        })
        .collect();
    let mut items = vec![MenuItem::Separator];
    if actions.len() > SUBMENU_AFTER {
        items.push(
            MenuAction::new("plugin-buttons", "Plugins")
                .icon("package")
                .submenu(actions)
                .into(),
        );
    } else {
        items.extend(actions.into_iter().map(MenuItem::from));
    }
    items
}

/// Whether a menu pick is a plugin button's.
pub(crate) fn is_pick(id: &str) -> bool {
    id.starts_with(MENU_PREFIX)
}

/// Runs the plugin button a menu pick names, if it is still there, with
/// `args`. Returns whether the pick was a plugin button's.
pub(crate) fn run_pick(id: &str, args: Value, cx: &mut App) -> bool {
    let Some((key, button)) = parse_pick(id) else {
        return false;
    };
    let command = cx
        .try_global::<crate::plugins::Plugins>()
        .and_then(|plugins| {
            plugins
                .active()
                .filter(|(k, m)| *k == key && m.execution.has_worker())
                .find_map(|(_, m)| {
                    m.contributes
                        .buttons
                        .iter()
                        .find(|b| b.id == button && runs_in_worker(m, &b.command))
                })
                .map(|b| b.command.clone())
        });
    if let Some(command) = command {
        crate::plugin_workers::invoke_with(key.to_owned(), command, args, cx, |_, _| {});
    }
    true
}

/// The plugin key and button id of a menu pick. Entry ids hold no `/`, so
/// the last one splits them.
fn parse_pick(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(MENU_PREFIX)?
        .rsplit_once('/')
        .filter(|(key, button)| !key.is_empty() && !button.is_empty())
}

/// The language name a file passes in `args.language`: the editor's
/// language id where it has one, else the file's extension, else
/// `plaintext`.
pub(crate) fn language(path: &str) -> String {
    if let Some(id) = crate::editor_syntax::language_id(path) {
        return id.to_owned();
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            extension.to_lowercase()
        }
        _ => "plaintext".to_owned(),
    }
}

/// The 1-based line and column (in characters) of byte `offset` in `text`.
pub(crate) fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

/// Inserts a command answer's `insertText` at the caret of `input` (the
/// prompt box), in `window`.
pub(crate) fn insert_answer(
    input: &WeakEntity<crate::input::Input>,
    window: AnyWindowHandle,
    answer: &Value,
    cx: &mut App,
) {
    let Some(text) = answer
        .get("insertText")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    else {
        return;
    };
    let Some(input) = input.upgrade() else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| {
        input.update(cx, |input, cx| {
            input.replace_text_in_range(None, text, window, cx)
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(place: Place) -> ButtonEntry {
        ButtonEntry {
            id: "b".into(),
            title: "B".into(),
            command: "c".into(),
            place,
            icon: Some("sparkles".into()),
            extensions: Vec::new(),
            target: None,
        }
    }

    #[test]
    fn buttons_show_only_in_their_place() {
        let e = entry(Place::EditorToolbar);
        assert!(shows(&e, Place::EditorToolbar, Some("/a/b.rs"), false));
        assert!(!shows(&e, Place::EditorContext, Some("/a/b.rs"), false));
        assert!(!shows(&e, Place::ComposerToolbar, None, false));
    }

    #[test]
    fn extensions_match_case_insensitive_suffixes() {
        let mut e = entry(Place::EditorContext);
        e.extensions = vec![".md".into(), ".Tar.GZ".into()];
        assert!(shows(&e, Place::EditorContext, Some("/a/README.MD"), false));
        assert!(shows(&e, Place::EditorContext, Some("/a/x.tar.gz"), false));
        assert!(!shows(&e, Place::EditorContext, Some("/a/x.rs"), false));
        assert!(!shows(&e, Place::EditorContext, Some("/a.md/x.rs"), false));
        // A filtered button needs a file to match.
        assert!(!shows(&e, Place::EditorContext, None, false));
    }

    #[test]
    fn files_context_target_defaults_to_files() {
        let mut e = entry(Place::FilesContext);
        assert!(shows(&e, Place::FilesContext, Some("/a/b.rs"), false));
        assert!(!shows(&e, Place::FilesContext, Some("/a/src"), true));
        e.target = Some(ButtonTarget::Folder);
        assert!(!shows(&e, Place::FilesContext, Some("/a/b.rs"), false));
        assert!(shows(&e, Place::FilesContext, Some("/a/src"), true));
        e.target = Some(ButtonTarget::Any);
        assert!(shows(&e, Place::FilesContext, Some("/a/b.rs"), false));
        assert!(shows(&e, Place::FilesContext, Some("/a/src/"), true));
    }

    #[test]
    fn folder_targets_filter_on_the_folder_name() {
        let mut e = entry(Place::FilesContext);
        e.target = Some(ButtonTarget::Folder);
        e.extensions = vec![".app".into()];
        assert!(shows(
            &e,
            Place::FilesContext,
            Some("/Apps/Tool.app/"),
            true
        ));
        assert!(!shows(&e, Place::FilesContext, Some("/Apps/tools"), true));
    }

    #[test]
    fn menu_picks_name_plugin_and_button() {
        assert_eq!(
            parse_pick("plugin-button:dev:/x/y/fmt"),
            Some(("dev:/x/y", "fmt"))
        );
        assert_eq!(
            parse_pick("plugin-button:acme.tools/run"),
            Some(("acme.tools", "run"))
        );
        assert_eq!(parse_pick("plugin-button:/run"), None);
        assert_eq!(parse_pick("copy-path"), None);
        assert!(is_pick("plugin-button:a/b"));
        assert!(!is_pick("plugin-buttons"));
    }

    fn button(id: &str) -> Button {
        Button {
            key: "acme".into(),
            id: id.into(),
            title: SharedString::from(id.to_owned()),
            command: "c".into(),
            icon: None,
        }
    }

    #[test]
    fn menus_group_plugin_entries_and_fold_many_into_a_submenu() {
        assert!(menu_items(&[]).is_empty());
        let few = menu_items(&[button("a"), button("b")]);
        assert_eq!(few.len(), 3);
        assert!(matches!(few[0], MenuItem::Separator));
        assert!(matches!(&few[1], MenuItem::Action(a) if a.id == "plugin-button:acme/a"));
        let many: Vec<Button> = ["a", "b", "c", "d"].into_iter().map(button).collect();
        let items = menu_items(&many);
        assert_eq!(items.len(), 2);
        match &items[1] {
            MenuItem::Action(action) => {
                assert!(action.label == "Plugins");
                assert_eq!(action.submenu.len(), 4);
            }
            _ => panic!("expected the Plugins submenu"),
        }
    }

    #[test]
    fn line_and_column_are_one_based_characters() {
        let text = "ab\nşc\n";
        assert_eq!(line_column(text, 0), (1, 1));
        assert_eq!(line_column(text, 2), (1, 3));
        assert_eq!(line_column(text, 3), (2, 1));
        // After the two-byte letter: one character in.
        assert_eq!(line_column(text, 5), (2, 2));
        // Inside it: clamped back to its start.
        assert_eq!(line_column(text, 4), (2, 1));
        assert_eq!(line_column(text, 99), (3, 1));
    }

    #[test]
    fn language_falls_back_to_the_extension() {
        assert_eq!(language("/a/b.rs"), "rust");
        assert_eq!(language("/a/b.MDX"), "mdx");
        assert_eq!(language("/a/Makefile"), "plaintext");
        assert_eq!(language("/a/.env"), "plaintext");
    }
}
