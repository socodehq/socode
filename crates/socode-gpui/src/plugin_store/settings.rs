//! The settings a plugin declares, drawn by SOCode under its row in
//! Installed: a title and description beside a control for the type.

use gpui::{AnyElement, Context, Entity, FontWeight, SharedString, div, prelude::*, px};
use serde_json::{Value, json};
use socode_core::plugins::socode_plugins::contributions::{
    SettingEntry, SettingScope, SettingType,
};

use super::style::{Ink, Look, button};
use super::{MenuFor, PluginsView};
use crate::input::{self, Input};
use crate::plugins::{self, Plugins};
use crate::popover::{MenuAction, MenuItem};
use crate::settings::widgets::switch_control;
use crate::theme::content;

fn field_id(key: &str, setting: &str) -> String {
    format!("plugin-setting-{key}-{setting}")
}

impl PluginsView {
    pub(super) fn plugin_settings(
        &mut self,
        key: &str,
        entries: &[SettingEntry],
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = plugins::current_settings(key, cx);
        let (kept, error) = cx
            .try_global::<Plugins>()
            .map(|p| {
                (
                    p.kept_secrets.get(key).cloned().unwrap_or_default(),
                    p.setting_error
                        .clone()
                        .filter(|(k, _)| k == key)
                        .map(|(_, e)| e),
                )
            })
            .unwrap_or_default();
        let project = crate::plugin_workers::current_project();
        let small = |text: String| div().text_size(px(12.5)).text_color(ink.muted).child(text);
        let mut rows = div().flex().flex_col().gap(px(14.));
        for entry in entries {
            let is_kept = kept.contains(&entry.key);
            let controls =
                self.setting_controls(key, entry, current.get(&entry.key), is_kept, ink, cx);
            let mut label = div()
                .min_w(px(160.))
                .flex_1()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.title.clone()),
                )
                .children(entry.description.clone().map(small));
            if entry.scope == SettingScope::Project {
                label = label.child(small(match &project {
                    Some(path) => format!(
                        "For this project ({})",
                        std::path::Path::new(path)
                            .file_name()
                            .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned())
                    ),
                    None => "For projects without their own value".to_owned(),
                }));
            }
            if entry.kind == SettingType::Secret {
                label = label.child(small(
                    if is_kept {
                        "Kept in the keychain"
                    } else {
                        "Not set"
                    }
                    .into(),
                ));
            }
            rows = rows.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .child(label)
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .children(controls),
                    ),
            );
        }
        rows.children(error.map(|error| div().text_color(ink.red).child(error)))
            .into_any_element()
    }

    fn setting_controls(
        &mut self,
        key: &str,
        entry: &SettingEntry,
        value: Option<&Value>,
        kept: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = field_id(key, &entry.key);
        let (plugin, setting) = (key.to_owned(), entry.key.clone());
        match entry.kind {
            SettingType::Boolean => vec![switch_control(
                SharedString::from(id.clone()),
                id,
                entry.title.clone(),
                value.and_then(Value::as_bool).unwrap_or(false),
                false,
                move |on, _, cx| {
                    plugins::set_setting(plugin.clone(), setting.clone(), Some(json!(on)), cx)
                },
            )],
            SettingType::Enum => {
                let selected = value.and_then(Value::as_str).unwrap_or_default().to_owned();
                let (options, shown) = (entry.options.clone(), selected.clone());
                vec![self.choice(
                    MenuFor::Setting(plugin, setting),
                    "Value",
                    shown,
                    move || {
                        options
                            .iter()
                            .map(|o| {
                                MenuAction::new(o.clone(), o.clone())
                                    .checked(*o == selected)
                                    .into()
                            })
                            .collect::<Vec<MenuItem>>()
                    },
                    ink,
                    cx,
                )]
            }
            SettingType::String | SettingType::Text | SettingType::Number | SettingType::Secret => {
                let text = match value {
                    Some(Value::String(text)) => text.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                let input = self.setting_field(&id, key, entry, text, cx);
                let multiline = entry.kind == SettingType::Text;
                let (save_key, save_entry) = (key.to_owned(), entry.clone());
                let selector = id.clone();
                let mut controls = vec![
                    div()
                        .debug_selector(move || selector.clone())
                        .w(px(if entry.kind == SettingType::Number {
                            100.
                        } else {
                            220.
                        }))
                        .when(!multiline, |d| d.h(px(30.)))
                        .when(multiline, |d| d.py(px(5.)))
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(ink.edge)
                        .bg(ink.raised)
                        .child(input)
                        .into_any_element(),
                    button(
                        SharedString::from(format!("{id}-save")),
                        "Save",
                        Look::Plain,
                        false,
                        true,
                        ink,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.save_setting(&save_key, &save_entry, cx)
                    }))
                    .into_any_element(),
                ];
                if entry.kind == SettingType::Secret && kept {
                    controls.push(
                        button(
                            SharedString::from(format!("{id}-clear")),
                            "Clear",
                            Look::Danger,
                            false,
                            true,
                            ink,
                        )
                        .on_click(move |_, _, cx| {
                            plugins::set_secret_setting(plugin.clone(), setting.clone(), None, cx)
                        })
                        .into_any_element(),
                    );
                }
                controls
            }
        }
    }

    /// The text field of a `string`, `text`, `number` or `secret` setting,
    /// made once and filled with the value it had then (a secret's never).
    fn setting_field(
        &mut self,
        id: &str,
        key: &str,
        entry: &SettingEntry,
        text: String,
        cx: &mut Context<Self>,
    ) -> Entity<Input> {
        if let Some(input) = self.fields.get(id) {
            return input.clone();
        }
        let (kind, title) = (entry.kind, entry.title.clone());
        let input = cx.new(|cx| {
            let mut input = match kind {
                SettingType::Text => Input::multiline_field(&title, "", cx),
                SettingType::Secret => {
                    let mut input = Input::field(title, "Enter a new value", content(0.45), cx);
                    input.set_secret(true);
                    input
                }
                _ => Input::field(title, "Default", content(0.45), cx),
            };
            if kind != SettingType::Secret {
                input.set_text(text, cx);
            }
            input
        });
        self._subscriptions
            .push(cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify()));
        if kind != SettingType::Text {
            let (key, entry) = (key.to_owned(), entry.clone());
            self._subscriptions.push(
                cx.subscribe(&input, move |this, _, _: &input::Submitted, cx| {
                    this.save_setting(&key, &entry, cx)
                }),
            );
        }
        self.fields.insert(id.to_owned(), input.clone());
        input
    }

    /// Saves what the setting's field holds: empty resets a value to its
    /// default; a secret goes to the keychain and leaves the field.
    fn save_setting(&mut self, key: &str, entry: &SettingEntry, cx: &mut Context<Self>) {
        let Some(input) = self.fields.get(&field_id(key, &entry.key)).cloned() else {
            return;
        };
        let (key, setting) = (key.to_owned(), entry.key.clone());
        let text = input.read(cx).content.to_string();
        match entry.kind {
            SettingType::Secret if text.is_empty() => {}
            SettingType::Secret => {
                plugins::set_secret_setting(key, setting, Some(text), cx);
                input.update(cx, |input, cx| input.set_text(String::new(), cx));
            }
            SettingType::Number => match number(&text) {
                Ok(value) => plugins::set_setting(key, setting, value, cx),
                Err(()) => plugins::setting_failed(
                    key,
                    format!("\"{}\" must be a number", entry.title),
                    cx,
                ),
            },
            SettingType::String | SettingType::Text => {
                let value = (!text.is_empty()).then(|| json!(text));
                plugins::set_setting(key, setting, value, cx);
            }
            SettingType::Boolean | SettingType::Enum => {}
        }
        cx.notify();
    }
}

/// A typed number; nothing typed is no value.
fn number(text: &str) -> Result<Option<Value>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if let Ok(whole) = text.parse::<i64>() {
        return Ok(Some(json!(whole)));
    }
    (text.parse::<f64>().ok())
        .and_then(serde_json::Number::from_f64)
        .map(|n| Some(Value::Number(n)))
        .ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_kind() {
        assert_eq!(number(" 12 "), Ok(Some(json!(12))));
        assert_eq!(number("1.5"), Ok(Some(json!(1.5))));
        assert_eq!(number(""), Ok(None));
        assert_eq!(number("twelve"), Err(()));
        assert_eq!(number("NaN"), Err(()));
    }
}
