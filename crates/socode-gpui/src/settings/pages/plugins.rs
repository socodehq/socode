//! Settings → Plugins only leads to the Plugins screen (`plugin_store`),
//! where plugins are found, set up, updated and removed.
use crate::{
    plugins::Plugins,
    settings::{
        SettingsEvent, SettingsView,
        widgets::{note, primary_button},
    },
};
use gpui::{AnyElement, Context, div, prelude::*, px};

impl SettingsView {
    pub(super) fn plugins_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count = (cx.try_global::<Plugins>()).map_or(0, |p| p.active().count());
        let on = match count {
            0 => "No plugin is on.".to_owned(),
            1 => "1 plugin is on.".to_owned(),
            count => format!("{count} plugins are on."),
        };
        let open = div()
            .px_4()
            .py(px(14.))
            .flex()
            .child(
                primary_button("settings-open-plugins", "Open Plugins", false)
                    .debug_selector(|| "settings-open-plugins".into())
                    .child("Open Plugins")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::OpenPlugins))),
            )
            .into_any_element();
        let shown = self.prefs.footer_plugins;
        let footer = self.row(
            Some("plugins-footer"),
            false,
            "Show Plugins in the footer",
            Some("A button with your plugins. Right-click it to remove it.".into()),
            vec![self.toggle(
                "plugins-footer",
                "Show Plugins in the footer",
                shown,
                false,
                cx,
                |this, on, cx| this.update(cx, |p| p.footer_plugins = on),
            )],
        );
        vec![self.group(
            Some("plugins-installed"),
            true,
            "Plugins",
            Some("Find, set up, update and remove plugins on the Plugins screen. It is also in the command palette and the View menu.".into()),
            None,
            vec![note(on), open, footer],
        )]
    }
}
