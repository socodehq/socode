//! Installed and Updates (marketplace.md §9.4): every plugin on this Mac
//! with its switch and settings, what waits for the user, and the newer
//! versions the store has.

use gpui::{
    AnyElement, Context, FontWeight, PathPromptOptions, Role, SharedString, Window, div,
    prelude::*, px,
};
use socode_core::plugin_scope;
use socode_core::plugins::socode_plugins::catalog::Risk;
use socode_core::plugins::socode_plugins::consent::State;
use socode_core::plugins::{Plugin, has_project_parts};

use super::discover::{empty_state, section};
use super::parts::{ago, author, capital, name_of, risk_fact};
use super::state::{self, Store, stopped_reason};
use super::style::{Ink, Look, button, callout, list, square};
use super::{MAX_WIDTH, MenuFor, Place, PluginsView, current_theme};
use crate::plugins::{self, Plugins};
use crate::popover::{MenuAction, MenuItem};
use crate::settings::widgets::switch_control;

/// Why a plugin waits for the user, when it does.
pub(crate) fn attention(plugin: &Plugin) -> Option<String> {
    if let Some(reason) = stopped_reason(plugin) {
        return Some(format!("Stopped by SOCode. {reason}"));
    }
    if let Some(error) = plugin.error() {
        return Some(error);
    }
    if plugin.state == State::Pending {
        return Some("Off until you approve what it can do.".into());
    }
    plugin.waiting.clone()
}

/// The focused project and its name, when `plugin` can be turned off in it: it
/// is on, and adds more than themes, which belong to the whole app.
pub(super) fn switchable(plugin: &Plugin) -> Option<(String, String)> {
    (plugin.active() && plugin.manifest().is_some_and(has_project_parts))
        .then(plugins::project_here)
        .flatten()
}

/// The focused project and its name, when `key` is off in it.
pub(crate) fn off_in_project(key: &str) -> Option<(String, String)> {
    (plugins::off_here().contains(key))
        .then(plugins::project_here)
        .flatten()
}

/// Asks for a plugin folder, then installs it or adds it as a development
/// folder.
fn pick_folder(dev: bool, cx: &mut gpui::App) {
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(if dev {
            "Add folder".into()
        } else {
            "Install".into()
        }),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = picker.await else {
            return;
        };
        let Some(folder) = paths.into_iter().next() else {
            return;
        };
        cx.update(|cx| {
            if dev {
                plugins::add_dev_folder(folder, cx)
            } else {
                plugins::install_folder(folder, cx)
            }
        });
    })
    .detach();
}

/// The line between a list's rows.
fn row(first: bool, ink: &Ink) -> gpui::Div {
    div()
        .px(px(16.))
        .py(px(13.))
        .flex()
        .items_center()
        .gap(px(14.))
        .when(!first, |d| d.border_t_1().border_color(ink.line))
}

fn heading(text: &'static str) -> gpui::Div {
    div()
        .mt(px(28.))
        .mb(px(10.))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

pub(super) fn big_section(title: &'static str, note: String, ink: &Ink) -> gpui::Div {
    section(title, note, ink).mt(px(38.)).mb_0()
}

impl PluginsView {
    /// A screen of lists under a quieter backdrop.
    pub(super) fn list_page(&self, content: gpui::Div, ink: &Ink) -> AnyElement {
        div()
            .relative()
            .w_full()
            .flex()
            .justify_center()
            .children(self.hero(0.55, ink))
            .child(content)
            .into_any_element()
    }

    pub(super) fn installed(
        &mut self,
        ink: &Ink,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, _) = self.measure(MAX_WIDTH);
        let (all, errors, loading) = match cx.try_global::<Plugins>() {
            Some(p) => (
                p.list.clone(),
                (p.error.iter().chain(&p.problems).cloned()).collect::<Vec<_>>(),
                p.loading,
            ),
            None => Default::default(),
        };
        let (mut waiting, mut rows): (Vec<Plugin>, Vec<Plugin>) =
            all.into_iter().partition(|p| attention(p).is_some());
        for plugins in [&mut waiting, &mut rows] {
            plugins.sort_by_cached_key(|p| name_of(p.key(), cx).to_lowercase());
        }
        let count = waiting.len() + rows.len();
        let count = format!("{count} {}", if count == 1 { "plugin" } else { "plugins" });
        let mut content = div().w(px(width)).pb(px(72.)).flex().flex_col().child(
            big_section("Installed", count, ink)
                .child(
                    button("plugins-monitor", "Monitor", Look::Plain, false, true, ink)
                        .debug_selector(|| "plugins-monitor".into())
                        .tooltip(crate::theme::tip("What each plugin uses, and problems"))
                        .on_click(cx.listener(|this, _, _, cx| this.go(Place::Monitor, cx))),
                )
                .child(
                    square(
                        "plugins-reload",
                        "Reload plugins",
                        "refresh-cw",
                        false,
                        false,
                        ink,
                    )
                    .on_click(|_, _, cx| plugins::reload(cx)),
                )
                .child(
                    button(
                        "plugins-install-folder",
                        "Install from folder…",
                        Look::Plain,
                        false,
                        true,
                        ink,
                    )
                    .on_click(|_, _, cx| pick_folder(false, cx)),
                )
                .child(
                    button(
                        "plugins-add-dev",
                        "Add development folder…",
                        Look::Plain,
                        false,
                        true,
                        ink,
                    )
                    .on_click(|_, _, cx| pick_folder(true, cx)),
                ),
        );
        if let Some(note) = self.held_note(ink, cx) {
            content = content.child(note);
        }
        for error in errors {
            content = content.child(div().mt(px(16.)).child(callout(
                ink.red,
                "alert-circle",
                "Something went wrong",
                error,
                Vec::new(),
                ink,
            )));
        }
        if !waiting.is_empty() {
            let rows: Vec<AnyElement> = waiting
                .iter()
                .enumerate()
                .map(|(ix, p)| self.waiting_row(ix, p, ink, cx))
                .collect();
            content = content
                .child(heading("Needs your attention"))
                .child(list(ink).children(rows));
        }
        if rows.is_empty() {
            if waiting.is_empty() {
                content = content.child(if loading {
                    empty_state("Loading plugins…", "", ink)
                } else {
                    empty_state("No plugins yet", "Themes are a good start.", ink).child(
                        button(
                            "plugins-browse",
                            "Browse plugins",
                            Look::Primary,
                            false,
                            true,
                            ink,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.go(Place::Discover, cx))),
                    )
                });
            }
        } else {
            let mut lines = Vec::new();
            for (ix, plugin) in rows.iter().enumerate() {
                lines.push(self.installed_row(ix, plugin, ink, cx));
                if self.expanded.as_deref() == Some(plugin.key()) {
                    lines.push(self.details(plugin, ink, cx));
                }
            }
            content = content
                .child(heading("Your plugins"))
                .child(list(ink).children(lines));
        }
        if state::has_catalog() || cfg!(test) {
            let auto = cx.try_global::<Store>().is_some_and(|s| s.auto_update);
            content = content.child(
                div().mt(px(28.)).child(
                    list(ink).child(
                        row(true, ink)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child("Update plugins automatically"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(ink.muted)
                                            .child("Updates that ask for more access always wait for your review."),
                                    ),
                            )
                            .child(switch_control(
                                "plugins-auto-update",
                                "plugins-auto-update".into(),
                                "Update plugins automatically",
                                auto,
                                false,
                                |on, _, cx| state::set_auto_update(on, cx),
                            )),
                    )
                    .children(
                        cx.has_global::<Store>()
                            .then(|| self.account_row(ink, cx))
                            .flatten()
                            .map(|account| row(false, ink).child(account.w_full())),
                    ),
                ),
            );
        }
        self.list_page(content, ink)
    }

    /// The name of a plugin in a list, opening its page when it has one.
    fn row_name(&self, plugin: &Plugin, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let key = plugin.key().to_owned();
        let name = name_of(&key, cx);
        let listed = (cx.try_global::<Store>()).is_some_and(|s| s.summary(&key).is_some());
        let accent = ink.accent;
        div()
            .id(SharedString::from(format!("plugin-name-{key}")))
            .truncate()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(name.clone())
            .when(listed, |d| {
                d.role(Role::Link)
                    .aria_label(name)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(accent))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_plugin(key.clone(), cx)))
            })
            .into_any_element()
    }

    fn waiting_row(
        &mut self,
        ix: usize,
        plugin: &Plugin,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = plugin.key().to_owned();
        let broken = plugin.error().is_some();
        let review = plugin.state == State::Pending && !broken;
        let mut text = attention(plugin).unwrap_or_default();
        if plugin.dev_folder().is_some() {
            text.push_str(" Development folder.");
        }
        let (on, selector) = (key.clone(), format!("plugin-review-{key}"));
        let code = plugin.manifest().is_some_and(|m| m.execution.runs_code());
        row(ix == 0, ink)
            .child(self.icon(&key, 44., ink, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.row_name(plugin, ink, cx))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(if broken { ink.red } else { ink.muted })
                            .child(text),
                    ),
            )
            .when(review, |d| {
                let label = if code { "Review access" } else { "Turn on" };
                d.child(
                    button(
                        SharedString::from(selector.clone()),
                        label,
                        Look::Primary,
                        false,
                        true,
                        ink,
                    )
                    .debug_selector(move || selector.clone())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.turn_on(&on, window, cx)),
                    ),
                )
            })
            .child(self.more_button(&key, false, ink, cx))
            .into_any_element()
    }

    fn installed_row(
        &mut self,
        ix: usize,
        plugin: &Plugin,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = plugin.key().to_owned();
        let name = name_of(&key, cx);
        let on = plugin.state == State::Approved;
        let mut facts = Vec::new();
        if !on {
            facts.push("Off".to_owned());
        } else if plugin.held {
            facts.push("Off for now".to_owned());
        } else if let Some((_, project)) = off_in_project(&key) {
            facts.push(format!("Off in {project}"));
        }
        if let Some(m) = plugin.manifest() {
            facts.push(m.version.clone());
        }
        if plugin.dev_folder().is_some() {
            facts.push("development folder".into());
        }
        let maker = (cx.try_global::<Store>())
            .filter(|_| plugin.dev_folder().is_none())
            .and_then(|s| s.summary(&key))
            .map(|s| author(s, ink));
        let update = (cx.try_global::<Store>())
            .and_then(|s| s.update(&key))
            .map(|u| u.release.version.clone());
        let risk = plugin.manifest().map(Risk::of);
        let open = self.expanded.as_deref() == Some(key.as_str());
        let (expand, switch) = (key.clone(), key.clone());
        let this = cx.weak_entity();
        let settings = format!("plugin-settings-{key}");
        row(ix == 0, ink)
            .debug_selector({
                let selector = format!("plugin-row-{key}");
                move || selector.clone()
            })
            .child(self.icon(&key, 44., ink, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.row_name(plugin, ink, cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.5))
                            .text_color(ink.muted)
                            .child(facts.join(", "))
                            .children(maker)
                            .when_some(update, |d, version| {
                                d.child(
                                    div()
                                        .text_color(ink.accent)
                                        .child(format!("{version} available")),
                                )
                            }),
                    ),
            )
            .children(risk.map(|risk| risk_fact(risk, ink).text_size(px(12.))))
            .child(
                square(
                    SharedString::from(settings.clone()),
                    format!("Settings of {name}"),
                    "sliders",
                    false,
                    false,
                    ink,
                )
                .debug_selector(move || settings.clone())
                .aria_expanded(open)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.expanded = if this.expanded.as_deref() == Some(expand.as_str()) {
                        None
                    } else {
                        Some(expand.clone())
                    };
                    cx.notify();
                })),
            )
            .child(self.more_button(&key, false, ink, cx))
            .child(switch_control(
                SharedString::from(format!("plugin-switch-{key}")),
                format!("plugin-switch-{key}"),
                format!("Turn {name} {}", if on { "off" } else { "on" }),
                on,
                false,
                move |on, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if on {
                            this.turn_on(&switch, window, cx);
                        } else {
                            plugins::disable(switch.clone(), cx);
                        }
                    });
                },
            ))
            .into_any_element()
    }

    /// What opens under an installed plugin: its themes, how it updates, the
    /// settings it declares and how its program is doing.
    fn details(&mut self, plugin: &Plugin, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let key = plugin.key().to_owned();
        let mut body = div()
            .pl(px(74.))
            .pr(px(16.))
            .pt(px(14.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .border_t_1()
            .border_color(ink.line);
        let line = |title: String, note: String, control: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .when(!note.is_empty(), |d| {
                            d.child(div().text_size(px(12.5)).text_color(ink.muted).child(note))
                        }),
                )
                .child(control)
        };
        if plugin.active()
            && let Some(m) = plugin.manifest()
        {
            for theme in &m.contributes.themes {
                let id = format!("plugin:{key}/{}", theme.id);
                let used = current_theme(cx) == id;
                let title = theme.title.clone();
                let selector = format!("plugin-theme-{key}-{}", theme.id);
                body = body.child(line(
                    title.clone(),
                    "Theme".into(),
                    button(
                        SharedString::from(selector.clone()),
                        if used { "In use" } else { "Use theme" },
                        Look::Plain,
                        false,
                        !used,
                        ink,
                    )
                    .debug_selector(move || selector.clone())
                    .when(!used, |b| {
                        b.on_click(cx.listener(move |this, _, window, cx| {
                            this.use_theme(id.clone(), &title, window, cx)
                        }))
                    })
                    .into_any_element(),
                ));
            }
        }
        if let Some((project, name)) = switchable(plugin) {
            let own = plugin_scope::projects_without(&key);
            let off = off_in_project(&key).is_some();
            // Off by the user's own switch, or because it needs one that is.
            let needs = off && !own.contains(&project);
            let mut note = match (off, needs) {
                (_, true) => "It needs a plugin that is off in this project.".to_owned(),
                (true, _) => "Off here. It keeps working in your other projects.".into(),
                (false, _) => "Turn it off for this project only.".into(),
            };
            let others: Vec<String> = (own.iter())
                .filter(|path| **path != project)
                .map(|path| crate::open_projects::project_name(path))
                .collect();
            if !others.is_empty() {
                note.push_str(&format!(" Also off in {}.", others.join(", ")));
            }
            let title = format!("Use in {name}");
            let switch = key.clone();
            body = body.child(line(
                title.clone(),
                note,
                switch_control(
                    SharedString::from(format!("plugin-here-{key}")),
                    format!("plugin-here-{key}"),
                    title,
                    !off,
                    needs,
                    move |on, _, cx| plugins::set_off_in(switch.clone(), project.clone(), !on, cx),
                ),
            ));
        }
        let listed = (cx.try_global::<Store>()).is_some_and(|s| s.summary(&key).is_some());
        if listed && plugin.dev_folder().is_none() {
            let own = cx.global::<Store>().own_auto_update.get(&key).copied();
            let value = match own {
                None => "Same as all plugins",
                Some(true) => "On",
                Some(false) => "Off",
            };
            let choice = self.choice(
                MenuFor::Policy(key.clone()),
                "Update automatically",
                value.into(),
                move || {
                    vec![
                        MenuAction::new("same", "Same as all plugins")
                            .checked(own.is_none())
                            .into(),
                        MenuAction::new("on", "On")
                            .checked(own == Some(true))
                            .into(),
                        MenuAction::new("off", "Off")
                            .checked(own == Some(false))
                            .into(),
                    ] as Vec<MenuItem>
                },
                ink,
                cx,
            );
            body = body.child(line(
                "Update automatically".into(),
                "New access still waits for your review.".into(),
                choice,
            ));
        }
        if plugin.state == State::Approved
            && plugin.error().is_none()
            && let Some(m) = plugin.manifest()
            && !m.contributes.settings.is_empty()
        {
            body = body.child(self.plugin_settings(&key, &m.contributes.settings, ink, cx));
        }
        if plugin.active() {
            for panel in crate::plugin_views::surfaces::settings::panel_lines(&key, cx) {
                body = body.child(line(panel.title, panel.note, panel.control));
            }
        }
        if plugin.active()
            && let Some(modes) = crate::plugin_views::surfaces::settings::card(&key, cx)
        {
            body = body.child(modes);
        }
        if plugin.active() && plugin.manifest().is_some_and(plugins::runs_worker) {
            body = body.child(program_line(&key, ink, cx));
        }
        let tier = plugin
            .manifest()
            .map(|m| capital(m.execution.as_str()))
            .unwrap_or_default();
        body.child(div().text_size(px(12.)).text_color(ink.faint).child(
            match plugin.dev_folder() {
                Some(folder) => format!("{key} · {tier} · {}", folder.display()),
                None => format!("{key} · {tier}"),
            },
        ))
        .into_any_element()
    }

    pub(super) fn updates(
        &mut self,
        ink: &Ink,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, _) = self.measure(MAX_WIDTH);
        let Some(store) = cx.try_global::<Store>() else {
            return div().into_any_element();
        };
        let checking = store.checking;
        let when = match (checking, store.checked_at) {
            (true, _) => "Checking…".to_owned(),
            (_, Some(at)) => format!("Checked {}", ago(at)),
            _ => "Not checked yet".into(),
        };
        let updates = store.updates.clone();
        let quiet = !state::quiet_updates(store, |_| true).is_empty();
        let failures = store.failures.clone();
        let mut content = div().w(px(width)).pb(px(72.)).flex().flex_col().child(
            big_section("Updates", when, ink)
                .child(
                    button(
                        "plugins-check",
                        "Check now",
                        Look::Plain,
                        false,
                        !checking,
                        ink,
                    )
                    .when(!checking, |b| {
                        b.on_click(|_, _, cx| state::refresh(true, cx))
                    }),
                )
                .when(quiet, |d| {
                    d.child(
                        button(
                            "plugins-update-all",
                            "Update all",
                            Look::Primary,
                            false,
                            true,
                            ink,
                        )
                        .debug_selector(|| "plugins-update-all".into())
                        .on_click(|_, _, cx| state::update_all(cx)),
                    )
                }),
        );
        if updates.is_empty() {
            content = content.child(empty_state(
                "Everything is up to date",
                "SOCode checks every 6 hours.",
                ink,
            ));
            return self.list_page(content, ink);
        }
        let rows: Vec<AnyElement> = updates
            .iter()
            .enumerate()
            .map(|(ix, update)| {
                let key = update.key.clone();
                state::open_entry(&key, cx);
                let news = (cx.global::<Store>().entries.get(&key))
                    .and_then(|e| what_is_new(&e.changelog, &update.release.version));
                let name = state::installed(&key, cx).cloned();
                row(ix == 0, ink)
                    .debug_selector({
                        let selector = format!("plugin-update-{key}");
                        move || selector.clone()
                    })
                    .child(self.icon(&key, 44., ink, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .gap(px(10.))
                                    .children(name.map(|p| self.row_name(&p, ink, cx)))
                                    .child(div().flex_shrink_0().text_color(ink.muted).child(
                                        format!(
                                            "{} → {}",
                                            update.installed, update.release.version
                                        ),
                                    )),
                            )
                            .children(news.map(|news| div().mt(px(3.)).line_clamp(3).child(news)))
                            .when(!update.new_access.is_empty(), |d| {
                                d.child(div().mt(px(3.)).text_color(ink.amber).child(format!(
                                    "Asks for more access: {}",
                                    update.new_access.join("; ")
                                )))
                            })
                            .children(failures.get(&key).map(|error| {
                                div()
                                    .mt(px(3.))
                                    .text_color(ink.red)
                                    .child(format!("It was not updated: {error}"))
                            })),
                    )
                    .child(self.action(&key, false, ink, cx))
                    .into_any_element()
            })
            .collect();
        content = content.child(div().mt(px(22.)).child(list(ink).children(rows)));
        self.list_page(content, ink)
    }
}

/// How a plugin's program is doing. A native one's use is as last measured:
/// the next repaint shows newer numbers.
fn program_line(key: &str, ink: &Ink, cx: &gpui::App) -> AnyElement {
    let failure = (cx.try_global::<crate::plugin_workers::Workers>())
        .and_then(|w| w.failures.get(key).cloned());
    let running = crate::plugin_workers::running(key, cx);
    let text = match (running, &failure) {
        (true, _) => match socode_core::plugin_limits::usage(key) {
            Some(usage) => format!(
                "Its program is running · {} MiB · {}% CPU{}",
                usage.memory_mib,
                usage.cpu_percent,
                if usage.throttled {
                    " · low priority"
                } else {
                    ""
                }
            ),
            None => "Its program is running.".into(),
        },
        (false, Some(failure)) => failure.clone(),
        (false, None) => "Its program starts when you use it.".into(),
    };
    div()
        .text_size(px(12.5))
        .text_color(if !running && failure.is_some() {
            ink.red
        } else {
            ink.muted
        })
        .child(text)
        .into_any_element()
}

/// The changelog's words about `version`, as plain text.
pub(super) fn what_is_new(changelog: &str, version: &str) -> Option<String> {
    let mut words = Vec::new();
    let mut inside = false;
    for line in changelog.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if inside {
                break;
            }
            let title = title.trim_start_matches(['[', 'v']);
            inside = title.strip_prefix(version).is_some_and(|rest| {
                !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            });
        } else if inside {
            let line = line.trim().trim_start_matches(['-', '*', '#', ' ']);
            if !line.is_empty() {
                words.push(line.replace(['`', '*'], ""));
            }
        }
    }
    (!words.is_empty()).then(|| words.join(" "))
}
