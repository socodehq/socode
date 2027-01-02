//! Pieces the Plugins screen's pages share: a plugin's icon, its author, its
//! button and its access lines.

use gpui::{AnyElement, App, Context, FontWeight, ObjectFit, SharedString, div, prelude::*, px};
use socode_core::plugins::Plugin;
use socode_core::plugins::socode_plugins::Manifest;
use socode_core::plugins::socode_plugins::capabilities::Capability;
use socode_core::plugins::socode_plugins::catalog::types::Shelf;
use socode_core::plugins::socode_plugins::catalog::{Added, Release, Risk, Summary};

use super::state::{self, Busy, Standing, Store};
use super::style::{Ink, Look, button, capability_color, fact, glyph, level};
use super::{Place, PluginsView, Sheet, current_theme};

/// "12 minutes ago".
pub(super) fn ago(at: i64) -> String {
    let minutes = (chrono::Utc::now().timestamp() - at).max(0) / 60;
    let several =
        |count: i64, unit: &str| format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
    match minutes {
        0 => "just now".into(),
        1..=59 => several(minutes, "minute"),
        60..=1439 => several(minutes / 60, "hour"),
        _ => several(minutes / 1440, "day"),
    }
}

/// "Dec 24, 2026" from the catalog's RFC 3339 time.
pub(super) fn day(time: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(time)
        .map_or_else(|_| time.to_owned(), |t| t.format("%b %-d, %Y").to_string())
}

pub(super) fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The name SOCode shows for `key`, from the catalog or its manifest.
pub(crate) fn name_of(key: &str, cx: &App) -> String {
    (cx.try_global::<Store>())
        .and_then(|s| Some(s.summary(key)?.name.clone()))
        .or_else(|| Some(state::installed(key, cx)?.manifest()?.name.clone()))
        .unwrap_or_else(|| key.to_owned())
}

/// An author's name, with a check when the reviewers verified them.
pub(super) fn publisher(name: impl Into<SharedString>, verified: bool, ink: &Ink) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(12.5))
        .text_color(ink.muted)
        .whitespace_nowrap()
        .child(name.into())
        .when(verified, |d| {
            d.child(glyph("check-circle", 13., ink.accent))
        })
}

/// SOCode's own plugins. Only the shelf says so: anyone can take a name that
/// looks like SOCode's.
pub(super) fn official(summary: &Summary) -> bool {
    summary.shelf == Shelf::Official
}

/// Who made `summary`, on one line: SOCode's signature or the author's name.
pub(super) fn author(summary: &Summary, ink: &Ink) -> gpui::Div {
    if official(summary) {
        signature(ink.muted, ink.text)
    } else {
        publisher(
            format!("Author: {}", summary.publisher.name),
            summary.publisher.verified,
            ink,
        )
    }
}

/// SOCode's bare mark, `width` wide.
pub(super) fn mark(width: f32, color: gpui::Hsla) -> gpui::Svg {
    gpui::svg()
        .path("store-mark.svg")
        .w(px(width))
        .h(px((width * 0.5476).round()))
        .flex_shrink_0()
        .text_color(color)
}

/// The yellow check beside SOCode's name.
pub(super) fn check(side: f32) -> gpui::Img {
    crate::image_memory::image("store-check.svg")
        .size(px(side))
        .flex_shrink_0()
}

/// SOCode as the author, on one line.
pub(super) fn signature(label: gpui::Hsla, name: gpui::Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.5))
        .text_color(label)
        .whitespace_nowrap()
        .child("Author:")
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(name)
                .child("SOCode"),
        )
        .child(check(14.))
}

/// The signature on a plugin's page.
pub(super) fn big_signature(ink: &Ink) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .whitespace_nowrap()
        .child(mark(38., ink.text))
        .child(
            div()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("SOCode"),
        )
        .child(check(17.))
        .child(div().text_color(ink.muted).child("Official"))
}

/// The website's light over the top of SOCode's own places. It is drawn
/// first, under the rest. The picture is transparent and fades out by itself,
/// so it suits light and dark themes.
pub(super) fn beam(height: f32, radius: f32) -> gpui::Img {
    crate::image_memory::image("store-light.webp")
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(height))
        .rounded(px(radius))
        .object_fit(ObjectFit::Cover)
}

pub(super) fn publisher_of(key: &str, ink: &Ink, cx: &App) -> gpui::Div {
    let summary = cx.try_global::<Store>().and_then(|s| s.summary(key));
    match summary {
        Some(s) => author(s, ink),
        None => {
            let author = state::installed(key, cx)
                .and_then(|p| p.manifest())
                .and_then(|m| Some(format!("Author: {}", m.author.as_ref()?.name)));
            publisher(author.unwrap_or_else(|| "Your plugin".into()), false, ink)
        }
    }
}

pub(super) fn risk_fact(risk: Risk, ink: &Ink) -> gpui::Div {
    let level = level(risk, ink);
    fact(
        level.icon,
        level.label,
        if level.loud { level.color } else { ink.faint },
    )
}

/// One line of access: what it can do and why the author needs it.
pub(super) struct Access {
    pub title: String,
    pub note: String,
    pub color: gpui::Hsla,
}

pub(super) fn access(capabilities: &[Capability], ink: &Ink) -> Vec<Access> {
    capabilities
        .iter()
        .map(|c| {
            let server = (!c.host_settings.is_empty())
                .then(|| "the server you enter in its settings".to_owned());
            let scopes: Vec<&str> = (c.paths.iter())
                .chain(&c.hosts)
                .chain(&c.programs)
                .chain(&c.plugins)
                .chain(&server)
                .map(String::as_str)
                .collect();
            let title = if scopes.is_empty() {
                c.kind.consent_text().to_owned()
            } else {
                format!("{}: {}", c.kind.consent_text(), scopes.join(", "))
            };
            Access {
                title,
                note: c.reason.clone().unwrap_or_default(),
                color: capability_color(c.kind, ink),
            }
        })
        .collect()
}

/// What an installed plugin may do, with the variables it is given.
pub(super) fn manifest_access(manifest: &Manifest, ink: &Ink) -> Vec<Access> {
    let mut list = access(&manifest.capabilities, ink);
    if !manifest.env.is_empty() {
        list.push(Access {
            title: format!(
                "Receives the environment variables {}",
                manifest.env.join(", ")
            ),
            note: String::new(),
            color: ink.orange,
        });
    }
    list
}

pub(super) fn access_rows(list: Vec<Access>, ink: &Ink) -> Vec<AnyElement> {
    if list.is_empty() {
        return vec![
            div()
                .py(px(10.))
                .text_color(ink.muted)
                .child("It asks for no access.")
                .into_any_element(),
        ];
    }
    let ink = *ink;
    list.into_iter()
        .enumerate()
        .map(|(ix, line)| {
            div()
                .py(px(12.))
                .flex()
                .items_start()
                .gap(px(13.))
                .when(ix > 0, |d| d.border_t_1().border_color(ink.line))
                .child(
                    div()
                        .mt(px(6.))
                        .size(px(8.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(line.color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(line.title))
                        .when(!line.note.is_empty(), |d| {
                            d.child(div().text_color(ink.muted).child(line.note))
                        }),
                )
                .into_any_element()
        })
        .collect()
}

/// "It adds": one line per contribution, the first `max`.
pub(super) fn adds_lines(added: &[Added], max: usize, ink: &Ink) -> Vec<AnyElement> {
    let mut lines: Vec<AnyElement> = added
        .iter()
        .take(max)
        .map(|a| {
            div()
                .flex()
                .gap(px(6.))
                .child(div().min_w_0().truncate().child(a.title.clone()))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(ink.muted)
                        .child(a.kind.to_lowercase()),
                )
                .into_any_element()
        })
        .collect();
    if added.len() > max {
        lines.push(
            div()
                .text_color(ink.muted)
                .child(format!("and {} more", added.len() - max))
                .into_any_element(),
        );
    }
    lines
}

/// The risk of installing `release`. The catalog's badge also counts the
/// programs a plugin adds, so it is never made smaller.
pub(super) fn release_risk(summary: Option<&Summary>, release: &Release) -> Risk {
    let own = Risk::of_access(release.execution, &release.capabilities);
    summary.map_or(own, |s| own.max(s.risk))
}

/// The plugin's first theme: its id in SOCode and its title.
pub(super) fn first_theme(plugin: &Plugin) -> Option<(String, String)> {
    let theme = plugin.manifest()?.contributes.themes.first()?;
    Some((
        format!("plugin:{}/{}", plugin.key(), theme.id),
        theme.title.clone(),
    ))
}

impl PluginsView {
    /// A plugin's icon: the catalog's, else the one in its folder.
    pub(super) fn icon(&self, key: &str, side: f32, ink: &Ink, cx: &mut App) -> AnyElement {
        let radius = px((side * 0.24).round());
        let file = state::icon_file(key, cx);
        let tile = div()
            .size(px(side))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius)
            .overflow_hidden();
        match file {
            Some(path) => tile
                .child(
                    if side > 60. {
                        crate::image_memory::preview(path)
                    } else {
                        crate::image_memory::thumbnail(path)
                    }
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
                )
                .into_any_element(),
            None => tile
                .border_1()
                .border_color(ink.edge)
                .bg(ink.raised)
                .child(glyph("package", side * 0.45, ink.muted))
                .into_any_element(),
        }
    }

    /// The one button a plugin offers now. `big` is its page's, which goes
    /// on to use the plugin once it is installed.
    pub(super) fn action(
        &self,
        key: &str,
        big: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plugin = state::installed(key, cx);
        let store = cx.global::<Store>();
        let id = SharedString::from(format!(
            "plugin-action-{}{key}",
            if big { "page-" } else { "" }
        ));
        let primary = if big { Look::Primary } else { Look::Plain };
        let owned = key.to_owned();
        let selector = format!("plugin-action-{key}");
        let quiet = |label: String| {
            button(id.clone(), label, Look::Plain, big, false, ink).into_any_element()
        };
        let standing = store.standing(key, plugin);
        let install = |label: &'static str, look: Look| {
            button(id.clone(), label, look, big, true, ink)
                .debug_selector(move || selector.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    // The card under it opens the page.
                    cx.stop_propagation();
                    this.install(owned.clone(), None, window, cx);
                }))
                .into_any_element()
        };
        match standing {
            Standing::Busy(busy) => quiet(
                match busy {
                    Busy::Installing => "Installing…",
                    Busy::Updating => "Updating…",
                }
                .into(),
            ),
            Standing::Killed(_) => quiet("Stopped by SOCode".into()),
            Standing::NeedsSocode(version) => quiet(format!("Needs SOCode {version}")),
            Standing::NotForThisMac => quiet("Not for this Mac".into()),
            Standing::Update { asks, .. } => {
                install(if asks { "Review update" } else { "Update" }, Look::Primary)
            }
            Standing::Available => install("Install", primary),
            Standing::Installed if !big => div()
                .h(px(30.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(6.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink.green)
                .child(glyph("check-2", 15., ink.green))
                .child("Installed")
                .into_any_element(),
            Standing::Installed => self.use_button(key, id, ink, cx),
        }
    }

    /// The page's button of an installed plugin: what one does with it.
    fn use_button(
        &self,
        key: &str,
        id: SharedString,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owned = key.to_owned();
        let Some(plugin) = state::installed(key, cx) else {
            return div().into_any_element();
        };
        if !plugin.active() {
            return button(
                id,
                "Turn on",
                Look::Primary,
                true,
                plugin.error().is_none(),
                ink,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.turn_on(&owned, window, cx);
            }))
            .into_any_element();
        }
        if let Some((project, name)) =
            super::installed::off_in_project(key).filter(|(project, _)| {
                socode_core::plugin_scope::projects_without(key).contains(project)
            })
        {
            return button(
                id,
                format!("Turn on in {name}"),
                Look::Primary,
                true,
                true,
                ink,
            )
            .debug_selector(|| "plugin-turn-on-here".into())
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::plugins::set_off_in(owned.clone(), project.clone(), false, cx)
            }))
            .into_any_element();
        }
        if let Some((theme, title)) = first_theme(plugin) {
            let used = current_theme(cx) == theme;
            return button(
                id,
                if used { "In use" } else { "Use theme" },
                Look::Primary,
                true,
                !used,
                ink,
            )
            .debug_selector(|| "plugin-use-theme".into())
            .when(!used, |b| {
                b.on_click(cx.listener(move |this, _, window, cx| {
                    this.use_theme(theme.clone(), &title, window, cx)
                }))
            })
            .into_any_element();
        }
        let new_file = plugin
            .manifest()
            .and_then(|m| m.contributes.new_files.first())
            .map(|f| (format!("{key}/{}", f.id), f.title.clone()));
        if let Some((file, title)) = new_file {
            return button(id, title, Look::Primary, true, true, ink)
                .on_click(cx.listener(move |_, _, window, cx| {
                    let file = file.clone();
                    window.defer(cx, move |window, cx| {
                        crate::code_shell::with_shell(window, cx, |shell, window, cx| {
                            shell.new_plugin_file(&file, window, cx)
                        });
                    });
                }))
                .into_any_element();
        }
        button(id, "Settings", Look::Plain, true, true, ink)
            .on_click(cx.listener(move |this, _, _, cx| this.show_settings(&owned, cx)))
            .into_any_element()
    }

    /// Turns an installed plugin on: at once when it runs no code or was
    /// approved as it is, else after the user has read what it may do.
    pub(super) fn turn_on(&mut self, key: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(plugin) = state::installed(key, cx) else {
            return;
        };
        let runs_code = plugin.manifest().is_some_and(|m| m.execution.runs_code());
        if runs_code && !plugin.reviewed {
            return self.open_sheet(Sheet::TurnOn(key.to_owned()), window, cx);
        }
        if let Some(fingerprint) = plugin.fingerprint().map(str::to_owned) {
            crate::plugins::approve(key.to_owned(), fingerprint, cx);
        }
    }

    pub(super) fn open_plugin(&mut self, key: String, cx: &mut Context<Self>) {
        self.go(Place::Plugin(key), cx);
    }

    /// The `⋯` button of a plugin.
    pub(super) fn more_button(
        &mut self,
        key: &str,
        big: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = self.slot(&format!("more-{key}"));
        let owned = key.to_owned();
        let label = format!("More actions for {}", name_of(key, cx));
        let selector = format!("plugin-more-{key}");
        super::style::square(
            SharedString::from(format!("plugin-more-{key}")),
            label,
            "more-horizontal",
            big,
            big,
            ink,
        )
        .debug_selector(move || selector.clone())
        .relative()
        .child(slot.probe())
        .on_click(cx.listener(move |this, _, window, cx| {
            let items = this.more_items(&owned, cx);
            this.toggle_menu(
                super::MenuFor::More(owned.clone()),
                slot.clone(),
                "Plugin actions",
                items,
                window,
                cx,
            );
        }))
        .into_any_element()
    }

    /// A drop-down: its current choice and an arrow.
    pub(super) fn choice(
        &mut self,
        what: super::MenuFor,
        label: &'static str,
        value: String,
        items: impl Fn() -> Vec<crate::popover::MenuItem> + 'static,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = format!("{what:?}");
        let slot = self.slot(&name);
        button(
            SharedString::from(name),
            value.clone(),
            Look::Plain,
            false,
            true,
            ink,
        )
        .aria_label(format!("{label}: {value}"))
        .relative()
        .child(slot.probe())
        .child(glyph("chevron-down", 13., ink.muted))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_menu(what.clone(), slot.clone(), label, items(), window, cx)
        }))
        .into_any_element()
    }
}
