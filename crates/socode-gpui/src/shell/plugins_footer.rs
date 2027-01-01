//! The footer's Plugins button: a menu with the plugins' status items and the
//! installed plugins that leads to the Plugins screen, and a right-click menu
//! that takes the button off the footer. Also what the updates chip
//! (`harness_footer`) shows and does about plugins.
use super::*;
use crate::plugin_store::{
    installed::attention,
    parts::name_of,
    state::{self, Busy, Store},
};

/// More plugins than this are left to the Plugins screen.
const LISTED: usize = 8;

/// What the updates chip remembers about plugins until SOCode quits.
#[derive(Default)]
pub(super) struct PluginUpdates {
    /// "key@version" of the updates the user dismissed.
    dismissed: HashSet<String>,
    /// Started from the chip, by key, until they are done.
    started: HashMap<String, PluginRow>,
    /// Done, shown until dismissed.
    updated: Vec<PluginRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PluginRow {
    pub key: String,
    pub name: String,
    pub installed: String,
    pub version: String,
    pub state: PluginState,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PluginState {
    Pending,
    /// The new version asks for more access.
    Review,
    Updating,
    Updated,
    Failed(String),
}

impl PluginState {
    /// "Update all" installs it.
    pub fn installs(&self) -> bool {
        matches!(self, Self::Pending | Self::Failed(_))
    }
    /// It counts as a waiting update.
    pub fn waits(&self) -> bool {
        self.installs() || *self == Self::Review
    }
}

impl PluginRow {
    fn mark(&self) -> String {
        format!("{}@{}", self.key, self.version)
    }
}

impl Shell {
    /// Keeps the updates chip, the Plugins button's menu and what the chip
    /// started current.
    pub(super) fn follow_plugin_updates(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<Store>() {
            return;
        }
        let mut shown = self.plugin_update_rows(cx);
        cx.observe_global::<Store>(move |this, cx| {
            this.settle_plugin_updates(cx);
            if this.menu_open(&MenuTarget::Plugins) {
                this.refresh_plugins_menu(cx);
            }
            if this.plugins.is_none() && cx.global::<Store>().done.is_some() {
                // Without the Plugins screen nobody else would say it, and
                // the screen must not say it later.
                cx.global_mut::<Store>().done = None;
            }
            let now = this.plugin_update_rows(cx);
            if now != shown || this.menu_open(&MenuTarget::HarnessUpdates) {
                shown = now;
                this.harness_updates_changed(cx);
            }
        })
        .detach();
        // Reloading, turning on and removing plugins.
        if cx.has_global::<crate::plugins::Plugins>() {
            cx.observe_global::<crate::plugins::Plugins>(|this, cx| {
                if this.menu_open(&MenuTarget::Plugins) {
                    this.refresh_plugins_menu(cx);
                }
            })
            .detach();
        }
    }

    /// Moves what the chip started and is now installed to the done ones.
    fn settle_plugin_updates(&mut self, cx: &App) {
        let store = cx.global::<Store>();
        let ended: Vec<String> = (self.plugin_updates.started.keys())
            .filter(|key| !store.busy.contains_key(*key))
            .cloned()
            .collect();
        for key in ended {
            let Some(mut row) = self.plugin_updates.started.remove(&key) else {
                continue;
            };
            if store.update(&key).is_none() && !store.failures.contains_key(&key) {
                row.state = PluginState::Updated;
                self.plugin_updates.updated.push(row);
            }
        }
    }

    /// The plugins in the updates chip.
    pub(super) fn plugin_update_rows(&self, cx: &App) -> Vec<PluginRow> {
        let Some(store) = cx.try_global::<Store>() else {
            return Vec::new();
        };
        let waiting = store.updates.iter().map(|update| PluginRow {
            key: update.key.clone(),
            name: update.name.clone(),
            installed: update.installed.clone(),
            version: update.release.version.clone(),
            state: match (store.busy.get(&update.key), store.failures.get(&update.key)) {
                (Some(Busy::Installing | Busy::Updating), _) => PluginState::Updating,
                (None, _) if !update.new_access.is_empty() => PluginState::Review,
                (None, Some(error)) => PluginState::Failed(error.clone()),
                (None, None) => PluginState::Pending,
            },
        });
        let done = (self.plugin_updates.updated.iter())
            .filter(|row| store.update(&row.key).is_none())
            .cloned();
        waiting
            .chain(done)
            .filter(|row| !self.plugin_updates.dismissed.contains(&row.mark()))
            .collect()
    }

    /// Updates one plugin, or opens the review its new access needs.
    pub(super) fn update_plugin(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = (self.plugin_update_rows(cx).into_iter()).find(|r| r.key == key) else {
            return;
        };
        if row.state.installs() {
            self.start_plugin_update(row, cx);
        } else if row.state == PluginState::Review {
            self.open_plugins(window, cx);
            self.ensure_plugins(cx)
                .update(cx, |view, cx| view.show_updates(cx));
            // Comes back as the review the screen asks.
            state::install(key.to_owned(), None, None, false, cx);
        }
    }

    /// Updates every plugin in the chip that asks for nothing new.
    pub(super) fn update_plugins(&mut self, cx: &mut Context<Self>) {
        for row in self.plugin_update_rows(cx) {
            if row.state.installs() {
                self.start_plugin_update(row, cx);
            }
        }
    }

    fn start_plugin_update(&mut self, row: PluginRow, cx: &mut Context<Self>) {
        let key = row.key.clone();
        self.plugin_updates.started.insert(key.clone(), row);
        state::install(key, None, None, false, cx);
    }

    /// Hides the chip's plugins until a newer version of them is out.
    pub(super) fn dismiss_plugin_updates(&mut self, cx: &mut Context<Self>) {
        for row in self.plugin_update_rows(cx) {
            self.plugin_updates.dismissed.insert(row.mark());
        }
        self.plugin_updates.updated.clear();
        self.harness_updates_changed(cx);
    }

    pub(super) fn refresh_plugins_menu(&mut self, cx: &mut Context<Self>) {
        let Some(open) = (self.menu.as_ref()).filter(|m| m.target == MenuTarget::Plugins) else {
            return;
        };
        let menu = open.menu.clone();
        let items = self.plugins_menu(cx);
        menu.update(cx, |menu, cx| menu.replace_items(items, cx));
        cx.notify();
    }

    pub(super) fn plugins_menu(&self, cx: &mut App) -> Vec<MenuItem> {
        let off = crate::plugins::off_here();
        let mut plugins: Vec<(String, String, String)> = (cx
            .try_global::<crate::plugins::Plugins>())
        .map_or(&[][..], |p| &p.list)
        .iter()
        .map(|p| {
            let state = if attention(p).is_some() {
                "Needs attention".into()
            } else if p.active() && off.contains(p.key()) {
                "Off here".into()
            } else if p.active() {
                p.manifest().map_or_else(String::new, |m| m.version.clone())
            } else {
                "Off".into()
            };
            (p.key().to_owned(), name_of(p.key(), cx), state)
        })
        .collect();
        plugins.sort_by_cached_key(|(_, name, _)| name.to_lowercase());
        let state = match plugins.len() {
            0 => "None installed".into(),
            n => format!("{n} installed"),
        };
        let mut items = vec![
            MenuItem::Heading("Plugins".into(), state.into()),
            MenuItem::Separator,
        ];
        let statuses = crate::plugin_workers::status_rows(cx);
        if !statuses.is_empty() {
            for status in statuses {
                let mut row =
                    MenuAction::new(format!("status:{}/{}", status.key, status.id), status.text)
                        .icon("package")
                        .icon_color(code_shell::tone_color(status.tone))
                        .value(status.plugin);
                if !status.tooltip.is_empty() {
                    row = row.description(status.tooltip);
                }
                items.push(row.into());
            }
            items.push(MenuItem::Separator);
        }
        let more = plugins.len().saturating_sub(LISTED);
        for (key, name, state) in plugins.into_iter().take(LISTED) {
            let mut action = MenuAction::new(format!("plugin:{key}"), name)
                .icon("package")
                .value(state);
            if let Some(file) = state::icon_file(&key, cx) {
                action = action.icon_file(file);
            }
            items.push(action.into());
        }
        if more > 0 {
            items.push(
                MenuAction::new("installed", format!("{more} more…"))
                    .icon("package")
                    .into(),
            );
        }
        if !matches!(items.last(), Some(MenuItem::Separator)) {
            items.push(MenuItem::Separator);
        }
        items.push(
            MenuAction::new("browse", "Browse plugins")
                .icon("search")
                .into(),
        );
        items
    }

    pub(super) fn run_plugins_menu(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status = (action.strip_prefix("status:")).and_then(|row| row.split_once('/'));
        // A status item without a command leads to its plugin.
        let key = match status {
            Some((key, id)) if crate::plugin_workers::run_status(key, id, cx) => return,
            Some((key, _)) => Some(key),
            None => action.strip_prefix("plugin:"),
        };
        if let Some(key) = key {
            self.open_plugins(window, cx);
            self.ensure_plugins(cx)
                .update(cx, |view, cx| view.show_settings(key, cx));
        } else if action == "installed" {
            self.open_installed_plugins(window, cx);
        } else if action == "browse" {
            self.open_plugins(window, cx);
            self.ensure_plugins(cx)
                .update(cx, |view, cx| view.show_discover(cx));
        }
    }

    pub(super) fn plugins_button_menu() -> Vec<MenuItem> {
        vec![
            MenuAction::new("remove", "Remove from footer")
                .icon("x")
                .into(),
            MenuItem::Note("Settings → Plugins brings it back.".into()),
        ]
    }

    pub(super) fn run_plugins_button_menu(&mut self, action: &str, cx: &mut Context<Self>) {
        if action == "remove" {
            self.workspace.preferences.footer_plugins = false;
            self.apply_preferences(cx);
            self.persist(cx);
            self.sync_settings(cx);
            self.invalidate_chrome(cx);
            cx.notify();
        }
    }

    pub(super) fn plugins_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let open =
            self.menu_open(&MenuTarget::Plugins) || self.menu_open(&MenuTarget::PluginsButton);
        let classic = self.workspace.boxy_layout();
        div()
            .id("footer-plugins")
            .debug_selector(|| "footer-plugins".into())
            .role(Role::Button)
            .aria_label("Plugins")
            .aria_expanded(open)
            .relative()
            .h(px(20.))
            .px(px(if classic { 6. } else { 8. }))
            .map(|d| {
                if classic {
                    d.rounded_md()
                } else {
                    d.rounded_full()
                }
            })
            .mr(px(terminal_dock::FOOTER_GAP))
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap()
            .text_size(px(11.))
            .cursor_pointer()
            .text_color(content(if open { 1. } else { 0.55 }))
            .when(open, |d| d.bg(content(0.08)))
            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
            .child(self.plugins_anchor.probe())
            .child(icon("package", 12.).text_color(content(0.55)))
            .child("Plugins")
            .child(icon("chevron-down", 12.).text_color(content(0.45)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    let anchor = Anchor::Slot(this.plugins_anchor.clone());
                    this.open_menu(MenuTarget::PluginsButton, anchor, window, cx);
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                if this.menu_open(&MenuTarget::Plugins) {
                    this.close_menu(cx);
                } else {
                    let anchor = Anchor::Slot(this.plugins_anchor.clone());
                    this.open_menu(MenuTarget::Plugins, anchor, window, cx);
                }
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::window;
    use gpui::{TestAppContext, VisualTestContext};
    use socode_core::plugin_catalog::Update;

    fn update(key: &str, new_access: &[&str]) -> Update {
        Update {
            key: key.into(),
            name: key.into(),
            installed: "1.0.0".into(),
            release: serde_json::from_value(serde_json::json!({
                "version": "1.2.0", "contentHash": "a".repeat(64), "execution": "script",
                "capabilities": [], "fingerprint": "spf1-test", "minimumSocode": "0.1.0",
                "publishedAt": "2026-12-20T10:00:00Z",
                "commit": "a5b040936ba90c723330eb162aa2cd6488fc6fa0",
            }))
            .unwrap(),
            new_access: new_access.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn ids(items: &[MenuItem]) -> Vec<String> {
        (items.iter())
            .filter_map(|i| match i {
                MenuItem::Action(a) => Some(a.id.to_string()),
                _ => None,
            })
            .collect()
    }

    /// A shell whose store has one plain update and one that asks for more.
    fn with_updates(cx: &mut TestAppContext) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            crate::popover::bind(cx);
            cx.set_global(Store::default());
        });
        let (window, _, _) = window(cx);
        cx.run_until_parked();
        cx.update(|cx| {
            cx.global_mut::<Store>().updates = vec![
                update("acme.issues", &[]),
                update("acme.deploy", &["Runs programs"]),
            ];
        });
        cx.run_until_parked();
        window
    }

    #[gpui::test]
    fn plugin_updates_wait_in_the_updates_chip(cx: &mut TestAppContext) {
        let window = with_updates(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let chip = visual.debug_bounds("footer-harness-updates").unwrap();
        visual.simulate_click(chip.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert!(shell.menu_open(&MenuTarget::HarnessUpdates));
                // This computer's own harness updates may wait there too.
                let mut shown = ids(&shell.harness_updates_menu(cx));
                shown.retain(|id| id.starts_with("plugin:"));
                assert_eq!(shown, ["plugin:acme.issues", "plugin:acme.deploy"]);
                // What "Update all" may install; more access is reviewed.
                let rows = shell.plugin_update_rows(cx);
                assert!(rows[0].state.installs());
                assert_eq!(rows[1].state, PluginState::Review);
                shell.close_menu(cx);

                // One the chip started stays until it is dismissed.
                (shell.plugin_updates.started).insert("acme.issues".into(), rows[0].clone());
                let store = cx.global_mut::<Store>();
                store.busy.insert("acme.issues".into(), Busy::Updating);
            })
            .unwrap();
        visual.run_until_parked();
        let state = |visual: &mut VisualTestContext| {
            window
                .update(visual, |shell, _, cx| {
                    (shell.plugin_update_rows(cx).into_iter())
                        .find(|r| r.key == "acme.issues")
                        .map(|r| r.state)
                })
                .unwrap()
        };
        assert_eq!(state(visual), Some(PluginState::Updating));
        visual.update(|_, cx| {
            let store = cx.global_mut::<Store>();
            store.busy.clear();
            store.updates.retain(|u| u.key != "acme.issues");
        });
        visual.run_until_parked();
        assert_eq!(state(visual), Some(PluginState::Updated));

        window
            .update(visual, |shell, window, cx| {
                shell.run_harness_updates_menu("dismiss", window, cx)
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("footer-harness-updates").is_none());
        // A newer version than the dismissed one shows again.
        visual.update(|_, cx| {
            cx.global_mut::<Store>().updates[0].release.version = "1.3.0".into();
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("footer-harness-updates").is_some());
    }

    #[gpui::test]
    fn the_plugins_button_leads_on_and_can_be_removed(cx: &mut TestAppContext) {
        let window = with_updates(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let button = visual.debug_bounds("footer-plugins").unwrap().center();
        visual.simulate_click(button, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, window, cx| {
                assert!(shell.menu_open(&MenuTarget::Plugins));
                // Updates are the chip's.
                assert_eq!(ids(&shell.plugins_menu(cx)), ["browse"]);
                shell.close_menu(cx);
                shell.run_plugins_menu("browse", window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("plugins").is_some());

        let button = visual.debug_bounds("footer-plugins").unwrap().center();
        visual.simulate_mouse_down(button, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(button, MouseButton::Right, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert!(shell.menu_open(&MenuTarget::PluginsButton));
                shell.close_menu(cx);
                shell.run_plugins_button_menu("remove", cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("footer-plugins").is_none());
        // Updates still show without the button.
        assert!(visual.debug_bounds("footer-harness-updates").is_some());
    }

    /// Status items are rows of the Plugins menu, never a chip of their own.
    #[gpui::test]
    fn status_items_are_listed_in_the_plugins_menu(cx: &mut TestAppContext) {
        let window = with_updates(cx);
        let data = tempfile::tempdir().unwrap();
        cx.update(|cx| crate::plugin_workers::init(data.path().into(), cx));
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let button = visual.debug_bounds("footer-plugins").unwrap().center();
        visual.simulate_click(button, Default::default());
        visual.run_until_parked();
        let status = |visual: &mut VisualTestContext, update: serde_json::Value| {
            visual.update(|_, cx| {
                crate::plugin_workers::update_status("acme.guard", "guard", update, cx)
            });
            visual.run_until_parked();
        };
        // The open menu follows along.
        status(
            visual,
            serde_json::json!({
                "text": "Guard 1", "tone": "warning", "tooltip": "Stopped 1 action",
            }),
        );
        assert!(
            visual
                .debug_bounds("menu-action-status:acme.guard/guard")
                .is_some()
        );
        assert!(visual.debug_bounds("plugins").is_none());
        window
            .update(visual, |shell, _, cx| {
                assert!(crate::code_shell::chips::find("plugins", cx).is_none());
                let items = shell.plugins_menu(cx);
                assert_eq!(ids(&items), ["status:acme.guard/guard", "browse"]);
                let row = (items.iter())
                    .find_map(|i| match i {
                        MenuItem::Action(a) => Some(a),
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(row.label, "Guard 1");
                assert_eq!(row.value.as_deref(), Some("acme.guard"));
                assert_eq!(row.description.as_deref(), Some("Stopped 1 action"));
            })
            .unwrap();
        status(visual, serde_json::json!({ "hidden": true }));
        assert!(
            visual
                .debug_bounds("menu-action-status:acme.guard/guard")
                .is_none()
        );
        // Without a command the row leads to the plugin.
        window
            .update(visual, |shell, window, cx| {
                shell.close_menu(cx);
                shell.run_plugins_menu("status:acme.guard/guard", window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("plugins").is_some());
    }
}
