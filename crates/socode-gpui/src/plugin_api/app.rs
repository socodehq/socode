//! `app.*` host methods (docs/native/plugins/host-api.md §3): the app's
//! themes and a short list of appearance settings.
//!
//! Reading the themes and the current one needs no capability; changing
//! the theme and reading or changing settings need `app:settings`. Only
//! the keys in [`KEYS`] are served: never accounts, paths, agent access or
//! plugin approvals. Changes go through the shell like a change in
//! Settings, so the Settings page shows them and they are saved.

use gpui::App;
use serde_json::{Map, Value, json};
use socode_core::plugins::socode_plugins::protocol::ErrorCode;

use super::Request;
use crate::settings::{Preferences, UI_SCALE_PERCENTS};

/// The settings plugins may read and change, by their dotted names.
pub(super) const KEYS: &[&str] = &[
    "appearance.colorScheme",
    "appearance.uiScale",
    "appearance.accentColor",
    "appearance.sidebarOpacity",
    "appearance.paneGlass",
    "terminal.fontSize",
    "editor.wordWrap",
    "chat.transcriptLayout",
];

pub(super) fn call(request: Request, cx: &mut App) {
    match request.method.as_str() {
        "app.themes" => themes(request),
        "app.theme.get" => theme_get(request, cx),
        "app.theme.set" => theme_set(request, cx),
        "app.settings.get" => settings_get(request, cx),
        "app.settings.set" => settings_set(request, cx),
        _ => request.unknown(),
    }
}

/// Every theme the pickers offer: built-in ones, then plugins' (with the
/// key of the plugin that adds it).
fn themes(request: Request) {
    let themes: Vec<Value> = crate::settings::theme_options()
        .into_iter()
        .map(|(id, title, ..)| {
            let mut theme = json!({ "id": id, "title": title });
            if let Some(plugin) = theme_plugin(&id) {
                theme["plugin"] = json!(plugin);
            }
            theme
        })
        .collect();
    request.ok(json!({ "themes": themes }));
}

/// The plugin key in a plugin theme's id (`plugin:<key>/<theme id>`).
fn theme_plugin(id: &str) -> Option<&str> {
    let (key, _) = id.strip_prefix("plugin:")?.split_once('/')?;
    Some(key)
}

fn theme_get(request: Request, cx: &mut App) {
    let Some(preferences) = cx.try_global::<Preferences>() else {
        return request.fail(
            ErrorCode::Unavailable,
            "SOCode's settings are not loaded yet",
        );
    };
    let scheme = if crate::theme::is_light() {
        "light"
    } else {
        "dark"
    };
    request.ok(json!({ "id": preferences.workspace_theme, "scheme": scheme }));
}

/// Applies a theme the way Settings > Appearance does.
fn theme_set(request: Request, cx: &mut App) {
    let id = match request.str_param("id") {
        Ok(id) => id,
        Err(error) => return request.answer(Err(error)),
    };
    if !(crate::settings::theme_options().iter()).any(|(known, ..)| *known == id) {
        return request.fail(
            ErrorCode::InvalidParams,
            format!("Unknown theme \"{id}\"; app.themes lists them"),
        );
    }
    let applied = crate::code_shell::in_window(cx, |window, cx| {
        crate::shell::browser_links::change_preferences(window, cx, move |p| {
            p.apply_workspace_theme(id)
        });
    });
    match applied {
        Some(()) => request.ok(json!({})),
        None => request.fail(ErrorCode::Unavailable, "SOCode's window is not open yet"),
    }
}

fn settings_get(request: Request, cx: &mut App) {
    let keys = match requested_keys(request.params.get("keys")) {
        Ok(keys) => keys,
        Err(message) => return request.fail(ErrorCode::InvalidParams, message),
    };
    let Some(preferences) = cx.try_global::<Preferences>() else {
        return request.fail(
            ErrorCode::Unavailable,
            "SOCode's settings are not loaded yet",
        );
    };
    let values: Map<String, Value> = keys
        .into_iter()
        .filter_map(|key| Some((key.clone(), read(preferences, &key)?)))
        .collect();
    request.ok(json!({ "values": values }));
}

/// `keys` of `app.settings.get`: every listed key when left out.
fn requested_keys(keys: Option<&Value>) -> Result<Vec<String>, String> {
    let list = match keys {
        None | Some(Value::Null) => return Ok(KEYS.iter().map(|k| (*k).to_owned()).collect()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err("\"keys\" must be a list of strings".into()),
    };
    list.iter()
        .map(|key| match key.as_str() {
            Some(key) if KEYS.contains(&key) => Ok(key.to_owned()),
            Some(key) => Err(unknown_key(key)),
            None => Err("\"keys\" must be a list of strings".into()),
        })
        .collect()
}

/// Checks every value first, so a call changes all of its settings or
/// none, then applies them through the shell.
fn settings_set(request: Request, cx: &mut App) {
    let Some(values) = request
        .params
        .get("values")
        .and_then(Value::as_object)
        .cloned()
    else {
        return request.fail(ErrorCode::InvalidParams, "\"values\" must be an object");
    };
    if values.is_empty() {
        return request.fail(ErrorCode::InvalidParams, "\"values\" names no setting");
    }
    let Some(current) = cx.try_global::<Preferences>() else {
        return request.fail(
            ErrorCode::Unavailable,
            "SOCode's settings are not loaded yet",
        );
    };
    let mut trial = current.clone();
    for (key, value) in &values {
        if let Err(message) = write(&mut trial, key, value) {
            return request.fail(ErrorCode::InvalidParams, message);
        }
    }
    let applied: Vec<String> = values.keys().cloned().collect();
    let done = crate::code_shell::in_window(cx, |window, cx| {
        crate::shell::browser_links::change_preferences(window, cx, move |p| {
            for (key, value) in &values {
                let _ = write(p, key, value);
            }
        });
    });
    match done {
        Some(()) => request.ok(json!({ "applied": applied })),
        None => request.fail(ErrorCode::Unavailable, "SOCode's window is not open yet"),
    }
}

fn unknown_key(key: &str) -> String {
    format!(
        "\"{key}\" is not a setting plugins may use; they are {}",
        KEYS.join(", ")
    )
}

/// A setting's value, if `key` is one plugins may read.
fn read(p: &Preferences, key: &str) -> Option<Value> {
    Some(match key {
        "appearance.colorScheme" => json!(p.theme),
        "appearance.uiScale" => json!(p.ui_scale),
        "appearance.accentColor" => json!(p.accent_color),
        "appearance.sidebarOpacity" => json!(p.sidebar_opacity),
        "appearance.paneGlass" => json!(p.body_glass),
        "terminal.fontSize" => json!(p.terminal_font_size),
        "editor.wordWrap" => json!(p.file_word_wrap),
        "chat.transcriptLayout" => json!(p.transcript_layout),
        _ => return None,
    })
}

/// Sets one setting after checking its type and range; the error names
/// what is allowed.
fn write(p: &mut Preferences, key: &str, value: &Value) -> Result<(), String> {
    let number = |min: u32, max: u32| {
        value
            .as_u64()
            .filter(|n| (min as u64..=max as u64).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| format!("\"{key}\" must be a whole number from {min} to {max}"))
    };
    let boolean = || {
        value
            .as_bool()
            .ok_or_else(|| format!("\"{key}\" must be true or false"))
    };
    let choice = |allowed: &[&str]| {
        value
            .as_str()
            .filter(|v| allowed.contains(v))
            .map(str::to_owned)
            .ok_or_else(|| format!("\"{key}\" must be one of {}", allowed.join(", ")))
    };
    match key {
        "appearance.colorScheme" => p.theme = choice(&["system", "dark", "light"][..])?,
        "appearance.uiScale" => {
            let scale = value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| UI_SCALE_PERCENTS.contains(n));
            p.ui_scale = scale.ok_or_else(|| {
                let allowed: Vec<String> = UI_SCALE_PERCENTS.iter().map(u32::to_string).collect();
                format!("\"{key}\" must be one of {}", allowed.join(", "))
            })?;
        }
        "appearance.accentColor" => {
            p.accent_color = match value {
                Value::Null => None,
                Value::String(hex) if is_hex_color(hex) => Some(hex.to_lowercase()),
                _ => {
                    return Err(format!(
                        "\"{key}\" must be a color such as \"#3b82f6\", or null for the theme's own"
                    ));
                }
            };
        }
        "appearance.sidebarOpacity" => p.sidebar_opacity = number(15, 100)?,
        "appearance.paneGlass" => p.body_glass = boolean()?,
        "terminal.fontSize" => p.terminal_font_size = number(9, 20)?,
        "editor.wordWrap" => p.file_word_wrap = boolean()?,
        "chat.transcriptLayout" => p.transcript_layout = choice(&["full", "chat"][..])?,
        _ => return Err(unknown_key(key)),
    }
    Ok(())
}

/// `#rrggbb`.
fn is_hex_color(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_key_reads_and_writes_back() {
        let mut p = Preferences::default();
        for key in KEYS {
            let value = read(&p, key).unwrap_or_else(|| panic!("{key} is not readable"));
            // The accent's default is null, which is also a valid value.
            write(&mut p, key, &value).unwrap_or_else(|e| panic!("{key}: {e}"));
        }
        assert_eq!(p, Preferences::default());
    }

    #[test]
    fn settings_are_checked_by_type_and_range() {
        let mut p = Preferences::default();
        assert!(write(&mut p, "terminal.fontSize", &json!(14)).is_ok());
        assert_eq!(p.terminal_font_size, 14);
        assert!(write(&mut p, "terminal.fontSize", &json!(40)).is_err());
        assert!(write(&mut p, "terminal.fontSize", &json!("14")).is_err());
        assert!(write(&mut p, "appearance.uiScale", &json!(110)).is_ok());
        assert!(write(&mut p, "appearance.uiScale", &json!(115)).is_err());
        assert!(write(&mut p, "appearance.colorScheme", &json!("light")).is_ok());
        assert!(write(&mut p, "appearance.colorScheme", &json!("sepia")).is_err());
        assert!(write(&mut p, "appearance.accentColor", &json!("#A1B2C3")).is_ok());
        assert_eq!(p.accent_color.as_deref(), Some("#a1b2c3"));
        assert!(write(&mut p, "appearance.accentColor", &json!("red")).is_err());
        assert!(write(&mut p, "appearance.accentColor", &Value::Null).is_ok());
        assert!(write(&mut p, "editor.wordWrap", &json!(1)).is_err());
    }

    #[test]
    fn keys_outside_the_list_are_refused() {
        let mut p = Preferences::default();
        for key in [
            "binaryPaths",
            "default_access",
            "plugins.consent.x",
            "theme",
        ] {
            let error = write(&mut p, key, &json!("x")).unwrap_err();
            assert!(error.contains("terminal.fontSize"), "{error}");
            assert!(read(&p, key).is_none());
        }
        assert_eq!(p, Preferences::default());
    }

    #[test]
    fn requested_keys_default_to_all_and_refuse_unknown_ones() {
        assert_eq!(requested_keys(None).unwrap().len(), KEYS.len());
        assert_eq!(
            requested_keys(Some(&json!(["editor.wordWrap"]))).unwrap(),
            vec!["editor.wordWrap".to_owned()]
        );
        assert!(requested_keys(Some(&json!(["accounts"]))).is_err());
        assert!(requested_keys(Some(&json!("editor.wordWrap"))).is_err());
    }

    #[test]
    fn plugin_themes_name_their_plugin() {
        assert_eq!(
            theme_plugin("plugin:local.dracula/dracula"),
            Some("local.dracula")
        );
        assert_eq!(theme_plugin("default"), None);
    }
}
