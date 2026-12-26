//! A plugin's page: what it is, what it looks like, what it adds, what it
//! may do and what changed (marketplace.md §9.2).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, ObjectFit, Role, SharedString, Window, div, prelude::*, px,
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use socode_core::plugins::socode_plugins::catalog::types::Shelf;
use socode_core::plugins::socode_plugins::catalog::{Compatibility, PluginEntry, Summary, adds};

use super::discover::empty_state;
use super::parts::{
    access, access_rows, author, beam, big_signature, capital, check, day, mark, official,
    release_risk, risk_fact,
};
use super::ratings::rating_fact;
use super::state::{self, Standing, Store};
use super::style::{
    Ink, Look, art, button, bytes, callout, cover_art, fact, fade, glyph, level, list, rounded,
};
use super::{Documents, MAX_WIDTH, Place, PluginsView, Sheet, Tab, offered};
use crate::image_lightbox;
use crate::inbox::document::{DocumentElement, InboxDocument};

const ASIDE: f32 = 272.;
const ASIDE_GAP: f32 = 48.;
/// Longer lines are hard to read.
const TEXT_WIDTH: f32 = 660.;

/// A page's Markdown without its first title (the page has one) and without
/// pictures: a README must not make SOCode ask another server for anything.
pub(super) fn page_text(text: &str) -> String {
    let mut cuts: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut image: Option<(usize, String)> = None;
    let mut first = true;
    for (event, range) in Parser::new_ext(text, Options::all()).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. })
                if first && level == pulldown_cmark::HeadingLevel::H1 =>
            {
                cuts.push((range, String::new()));
            }
            Event::Start(Tag::Image { .. }) if image.is_none() => {
                image = Some((range.start, String::new()));
            }
            Event::Text(words) if image.is_some() => {
                if let Some((_, alt)) = &mut image {
                    alt.push_str(&words);
                }
            }
            Event::End(TagEnd::Image) => {
                if let Some((start, alt)) = image.take() {
                    cuts.push((start..range.end, alt));
                }
            }
            _ => {}
        }
        first = false;
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, with) in cuts {
        // A picture in the title went with it.
        if range.start < at {
            continue;
        }
        out.push_str(&text[at..range.start]);
        out.push_str(&with);
        at = range.end;
    }
    out.push_str(&text[at..]);
    out.trim_start().to_owned()
}

impl PluginsView {
    /// The page's texts, parsed once per version of the catalog.
    fn documents(&mut self, entry: &PluginEntry, cx: &mut Context<Self>) -> &Documents {
        let same = self
            .documents
            .as_ref()
            .is_some_and(|d| d.key == entry.key && d.serial == entry.serial);
        if !same {
            let mut document = |text: &str| {
                cx.new(|cx| InboxDocument::new(page_text(text), Default::default(), cx))
            };
            self.documents = Some(Documents {
                key: entry.key.clone(),
                serial: entry.serial,
                readme: document(&entry.readme),
                changelog: document(&entry.changelog),
            });
        }
        self.documents.as_ref().expect("made above")
    }

    pub(super) fn back(&self, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let place = match self.place {
            Place::Monitor => Place::Installed,
            _ => self.from.clone(),
        };
        let label = match place {
            Place::Installed => "Installed",
            Place::Updates => "Updates",
            Place::Monitor => "Plugin monitor",
            _ => "All plugins",
        };
        let ink = *ink;
        div()
            .min_w_0()
            .child(
                div()
                    .id("plugins-back")
                    .debug_selector(|| "plugins-back".into())
                    .role(Role::Button)
                    .aria_label(format!("Back to {label}"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .text_color(ink.muted)
                    .hover(move |s| s.text_color(ink.text))
                    .child(glyph("arrow-left-2", 16., ink.muted))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.go(place.clone(), cx))),
            )
            .into_any_element()
    }

    pub(super) fn plugin_page(
        &mut self,
        key: &str,
        ink: &Ink,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        state::open_entry(key, cx);
        let (width, narrow) = self.measure(MAX_WIDTH);
        let store = cx.try_global::<Store>();
        let summary = store.and_then(|s| s.summary(key)).cloned();
        let entry = store.and_then(|s| s.entries.get(key)).cloned();
        let failed = store.and_then(|s| s.entry_errors.get(key)).cloned();
        let loading = store.is_some_and(|s| s.checking || s.checked_at.is_none());
        let mut content = div().w(px(width)).pb(px(72.)).flex().flex_col();
        let Some(summary) = summary else {
            let (title, text) = if loading && state::has_catalog() {
                ("Loading…", "")
            } else {
                (
                    "This plugin is not in the store",
                    "The link may be old, or the plugin was taken out.",
                )
            };
            return frame(content.child(empty_state(title, text, ink)), None, ink);
        };
        let cover = cover_art(|k| summary.contributes.contains_key(k));
        content = content
            .child(self.head(&summary, narrow, ink, cx))
            .children(self.notes(&summary, entry.as_deref(), ink, cx));
        content = match (entry, failed) {
            (Some(entry), _) => content
                .children(self.gallery(&entry, cover, narrow, ink, cx))
                .child(self.tabs(summary.shelf != Shelf::Private, ink, cx))
                .child(self.columns(&summary, &entry, width, narrow, ink, cx)),
            (None, Some(error)) => {
                let retry = key.to_owned();
                content.child(
                    empty_state("This page could not be loaded", error, ink).child(
                        button("plugin-retry", "Try again", Look::Plain, false, true, ink)
                            .on_click(move |_, _, cx| state::retry_entry(&retry, cx)),
                    ),
                )
            }
            (None, None) => content.child(empty_state("Loading…", "", ink)),
        };
        frame(content, Some(cover), ink)
    }

    fn head(&mut self, s: &Summary, narrow: bool, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let stopped = matches!(
            cx.global::<Store>()
                .standing(&s.key, state::installed(&s.key, cx)),
            Standing::Killed(_)
        );
        div()
            .pt(px(44.))
            .pb(px(34.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(if narrow { 16. } else { 24. }))
            .child(self.icon(&s.key, 92., ink, cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.))
                    .child(
                        div()
                            .id("plugin-title")
                            .role(Role::Heading)
                            .aria_label(s.name.clone())
                            .text_size(px(36.))
                            .line_height(px(42.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(s.name.clone()),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .mb(px(11.))
                            .text_size(px(16.))
                            .line_height(px(23.))
                            .text_color(ink.muted)
                            .child(s.tagline.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(16.))
                            .child(if official(s) {
                                big_signature(ink)
                            } else {
                                author(s, ink)
                            })
                            .when(s.installs > 0, |d| {
                                d.child(fact(
                                    "arrow-down-circle",
                                    match s.active {
                                        0 => format!("{} installs", rounded(s.installs)),
                                        on => format!(
                                            "{} installs, {} active",
                                            rounded(s.installs),
                                            rounded(on)
                                        ),
                                    },
                                    ink.muted,
                                ))
                            })
                            .when_some(s.rating.filter(|r| r.count > 0), |d, rating| {
                                let hover = ink.text;
                                d.child(
                                    rating_fact(rating, ink.muted)
                                        .id("plugin-head-rating")
                                        .role(Role::Link)
                                        .aria_label("Ratings")
                                        .cursor_pointer()
                                        .hover(move |d| d.text_color(hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.tab = Tab::Ratings;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(risk_fact(s.risk, ink)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .when(!stopped, |d| d.child(self.action(&s.key, true, ink, cx)))
                    .child(self.more_button(&s.key, true, ink, cx)),
            )
            .into_any_element()
    }

    /// What stands in the way: a stop, an update, a needed SOCode, an error.
    fn notes(
        &self,
        s: &Summary,
        entry: Option<&PluginEntry>,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let store = cx.global::<Store>();
        let plugin = state::installed(&s.key, cx);
        let mut notes = Vec::new();
        let note = |body: gpui::Div| div().mb(px(20.)).child(body).into_any_element();
        match store.standing(&s.key, plugin) {
            Standing::Killed(reason) => {
                let key = s.key.clone();
                let actions = plugin.map(|_| {
                    button(
                        "plugin-stopped-remove",
                        "Uninstall",
                        Look::Danger,
                        false,
                        true,
                        ink,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_sheet(Sheet::Uninstall(key.clone()), window, cx)
                    }))
                    .into_any_element()
                });
                notes.push(note(callout(
                    ink.red,
                    "alert-circle",
                    "SOCode stopped this plugin",
                    reason,
                    actions.into_iter().collect(),
                    ink,
                )));
            }
            Standing::NeedsSocode(needed) => {
                let mut actions = Vec::new();
                let mut text = format!("You have {}.", state::host());
                if let Some(entry) = entry
                    && let Compatibility::NeedsNewerSocode {
                        fallback: Some(release),
                        ..
                    } = offered(entry, None, store)
                {
                    text = format!("{text} Version {} still works with it.", release.version);
                    let (key, version) = (s.key.clone(), release.version.clone());
                    actions.push(
                        button(
                            "plugin-fallback",
                            format!("Install {version}"),
                            Look::Plain,
                            false,
                            true,
                            ink,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.install(key.clone(), Some(version.clone()), window, cx)
                        }))
                        .into_any_element(),
                    );
                }
                actions.push(
                    button(
                        "plugin-update-app",
                        "Update SOCode",
                        Look::Primary,
                        false,
                        true,
                        ink,
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::app_update::CheckForUpdates), cx)
                    })
                    .into_any_element(),
                );
                notes.push(note(callout(
                    ink.amber,
                    "alert-circle",
                    format!("Version {} needs SOCode {needed}", s.version),
                    text,
                    actions,
                    ink,
                )));
            }
            Standing::NotForThisMac => notes.push(note(callout(
                ink.muted,
                "alert-circle",
                "Not for this Mac",
                "The author has not published a version for this kind of Mac.",
                Vec::new(),
                ink,
            ))),
            Standing::Update { version, asks } => {
                let have = store.update(&s.key).map(|u| u.installed.clone());
                let rest = if asks {
                    "The new version asks for more access, so it waits for your review."
                } else {
                    "It asks for nothing new."
                };
                notes.push(note(callout(
                    ink.accent,
                    "package",
                    format!("Version {version} is available"),
                    format!("You have {}. {rest}", have.unwrap_or_default()),
                    Vec::new(),
                    ink,
                )));
            }
            _ => {
                let problem = plugin.and_then(|p| p.error().or_else(|| p.waiting.clone()));
                if let Some(problem) = problem {
                    notes.push(note(callout(
                        ink.red,
                        "alert-circle",
                        "It is not running",
                        problem,
                        Vec::new(),
                        ink,
                    )));
                }
            }
        }
        if let Some(error) = store.failures.get(&s.key) {
            notes.push(note(callout(
                ink.red,
                "alert-circle",
                "It was not installed",
                error.clone(),
                Vec::new(),
                ink,
            )));
        }
        notes
    }

    fn gallery(
        &self,
        entry: &PluginEntry,
        cover: &'static str,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if entry.images.is_empty() {
            return None;
        }
        let several = entry.images.len() > 1;
        let height = if several { 330. } else { 390. };
        // A click opens them full screen, as pictures in a chat do; the ones
        // still on their way are left out.
        let mut items = Vec::new();
        let files: Vec<_> = (entry.images.iter())
            .map(|image| {
                let file = state::picture(&image.url, cx)?;
                let caption = image.caption.as_ref().unwrap_or(&image.alt);
                items.push(image_lightbox::Item {
                    source: image_lightbox::Source::Path(file.clone()),
                    alt: caption.clone().into(),
                });
                Some((items.len() - 1, file))
            })
            .collect();
        let items: Arc<[image_lightbox::Item]> = items.into();
        let pictures: Vec<AnyElement> = (entry.images.iter().zip(files).enumerate())
            .map(|(ix, (image, file))| {
                let caption = (image.caption.clone()).unwrap_or_else(|| image.alt.clone());
                let open = file.as_ref().map(|(index, _)| image_lightbox::Open {
                    items: items.clone(),
                    index: *index,
                });
                let label = format!("Open {} full screen", image.alt);
                div()
                    .min_w_0()
                    .child(
                        div()
                            .id(("plugin-picture", ix))
                            .debug_selector(move || format!("plugin-picture-{ix}"))
                            .when_some(open, |d, open| {
                                d.role(Role::Button)
                                    .focusable()
                                    .aria_label(label)
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        window.dispatch_action(Box::new(open.clone()), cx)
                                    })
                            })
                            .relative()
                            .h(px(height))
                            .rounded(px(16.))
                            .overflow_hidden()
                            .child(art(cover).rounded(px(16.)))
                            .when_some(file, |d, (_, path)| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .p(px(28.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            crate::image_memory::image(path)
                                                .size_full()
                                                .rounded(px(11.))
                                                .object_fit(ObjectFit::Contain),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(px(16.))
                                    .border_1()
                                    .border_color(gpui::rgba(0xffffff24)),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .text_size(px(12.))
                            .text_color(ink.faint)
                            .child(caption),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .grid()
                .grid_cols(if several && !narrow { 2 } else { 1 })
                .gap(px(14.))
                .children(pictures)
                .into_any_element(),
        )
    }

    fn tabs(&self, rated: bool, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let ink = *ink;
        div()
            .mt(px(34.))
            .mb(px(26.))
            .flex()
            .gap(px(24.))
            .border_b_1()
            .border_color(ink.line)
            .children(
                [
                    ("overview", "Overview", Tab::Overview),
                    ("adds", "What it adds", Tab::Adds),
                    ("access", "Access", Tab::Access),
                    ("changelog", "Changelog", Tab::Changelog),
                    ("ratings", "Ratings", Tab::Ratings),
                ]
                .into_iter()
                .filter(|(.., tab)| rated || *tab != Tab::Ratings)
                .map(|(id, label, tab)| {
                    let on = self.tab == tab;
                    div()
                        .id(id)
                        .debug_selector(move || format!("plugin-tab-{id}"))
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(on)
                        .py(px(10.))
                        .border_b_2()
                        .border_color(if on {
                            ink.text
                        } else {
                            gpui::transparent_black()
                        })
                        .cursor_pointer()
                        .text_size(px(14.))
                        .text_color(if on { ink.text } else { ink.muted })
                        .when(!on, |d| d.hover(move |s| s.text_color(ink.text)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tab = tab;
                            cx.notify();
                        }))
                }),
            )
            .into_any_element()
    }

    fn columns(
        &mut self,
        summary: &Summary,
        entry: &Rc<PluginEntry>,
        width: f32,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = if narrow {
            width
        } else {
            width - ASIDE - ASIDE_GAP
        };
        let text_width = px(column.min(TEXT_WIDTH));
        let body = match self.tab {
            Tab::Overview => {
                let readme = self.documents(entry, cx).readme.clone();
                DocumentElement::new(readme, text_width, None).into_any_element()
            }
            Tab::Changelog => {
                let changelog = self.documents(entry, cx).changelog.clone();
                DocumentElement::new(changelog, text_width, None).into_any_element()
            }
            Tab::Adds => adds_list(entry, ink),
            Tab::Access => access_list(summary, entry, ink),
            Tab::Ratings => self.ratings(&summary.key, ink, cx),
        };
        div()
            .flex()
            .when(narrow, |d| d.flex_col().gap(px(36.)))
            .when(!narrow, |d| d.gap(px(ASIDE_GAP)))
            .child(div().w(px(column)).min_w_0().child(body))
            .child(
                div()
                    .when(!narrow, |d| d.w(px(ASIDE)).flex_shrink_0())
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(self.author_card(summary, entry, ink, cx))
                    .child(self.facts(summary, entry, ink, cx)),
            )
            .into_any_element()
    }

    /// Who made it: SOCode's own card, or the developer's name and pages.
    fn author_card(
        &self,
        s: &Summary,
        entry: &PluginEntry,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own = official(s);
        let login = s.publisher.login.clone();
        let (count, installs) = (cx.global::<Store>().index.iter())
            .filter(|x| x.publisher.login == login)
            .fold((0, 0), |(n, sum), x| (n + 1, sum + x.installs));
        let role = |text: &'static str| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(ink.muted)
                .child(text)
        };
        let (name, role, text) = if own {
            (
                "SOCode".to_owned(),
                role("Official developer"),
                "The team behind SOCode builds, signs and looks after this plugin.",
            )
        } else {
            (
                s.publisher.name.clone(),
                role(if s.publisher.verified {
                    "Verified developer"
                } else {
                    "Community developer"
                }),
                if s.shelf == Shelf::Community {
                    "SOCode reviewed this plugin before it was listed."
                } else {
                    "This plugin comes from a private catalog."
                },
            )
        };
        let picture = if own {
            mark(58., ink.text).into_any_element()
        } else {
            let first = name.chars().next().unwrap_or('?').to_uppercase();
            div()
                .size(px(46.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(ink.tint(ink.accent, 0.2))
                .text_size(px(19.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink.accent)
                .child(first.to_string())
                .into_any_element()
        };
        let site = if own {
            Some("https://socode.dev".to_owned())
        } else {
            (entry.homepage.clone()).filter(|url| url.starts_with("https://"))
        };
        let github = format!(
            "https://github.com/{}",
            if own { "socodehq" } else { login.as_str() }
        );
        let number = |value: String, what: &'static str| {
            div()
                .flex_1()
                .child(
                    div()
                        .text_size(px(16.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value),
                )
                .child(div().text_size(px(12.)).text_color(ink.muted).child(what))
        };
        panel(ink)
            .debug_selector(|| "plugin-author".into())
            .when(own, |d| {
                // Room for the light, with the name under the mark.
                d.relative()
                    .overflow_hidden()
                    .pt(px(if ink.art { 84. } else { 20. }))
                    .when(ink.art, |d| d.child(beam(210., 14.)))
            })
            .child(
                div()
                    .flex()
                    .map(|d| if own { d.flex_col() } else { d.items_center() })
                    .gap(px(12.))
                    .child(picture)
                    .child(
                        div()
                            .when(!own, |d| d.flex_1())
                            .min_w_0()
                            .child(
                                div()
                                    .mb(px(if own { 0. } else { 3. }))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(16.))
                                            .line_height(px(22.))
                                            .font_weight(FontWeight::BOLD)
                                            .child(name.clone()),
                                    )
                                    .when(own, |d| d.child(check(16.)))
                                    .when(!own && s.publisher.verified, |d| {
                                        d.child(glyph("check-circle", 15., ink.accent))
                                    }),
                            )
                            .child(div().flex().child(role)),
                    ),
            )
            .child(div().mt(px(12.)).text_color(ink.muted).child(text))
            .child(
                div()
                    .mt(px(14.))
                    .py(px(10.))
                    .flex()
                    .gap(px(12.))
                    .border_t_1()
                    .border_b_1()
                    .border_color(ink.line)
                    .child(number(
                        count.to_string(),
                        if count == 1 { "plugin" } else { "plugins" },
                    ))
                    .when(installs > 0, |d| {
                        d.child(number(rounded(installs), "installs"))
                    }),
            )
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .when_some(site, |d, url| {
                        let label = if own { "socode.dev" } else { "Website" };
                        d.child(
                            link("plugin-author-site", "globe", label, ink)
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
                    .when(s.shelf != Shelf::Private, |d| {
                        d.child(
                            link("plugin-author-github", "inbox-github", "GitHub", ink)
                                .on_click(move |_, _, cx| cx.open_url(&github)),
                        )
                    })
                    .when(count > 1, |d| {
                        d.child(
                            link(
                                "plugin-author-more",
                                "package",
                                format!("All plugins by {name}"),
                                ink,
                            )
                            .debug_selector(|| "plugin-author-more".into())
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.show_author(login.clone(), cx),
                            )),
                        )
                    }),
            )
            .into_any_element()
    }

    fn show_author(&mut self, login: String, cx: &mut Context<Self>) {
        self.go(Place::Discover, cx);
        self.clear_search(cx);
        self.author = Some(login);
    }

    fn facts(
        &self,
        s: &Summary,
        entry: &PluginEntry,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = vec![
            ("Version", s.version.clone()),
            ("Updated", day(&s.updated_at)),
            ("Download", bytes(s.size.download)),
            ("Installed size", bytes(s.size.installed)),
            ("Works with", format!("SOCode {}+", s.minimum_socode)),
        ];
        if let Some(license) = &entry.license {
            rows.push(("License", license.clone()));
        }
        if !s.categories.is_empty() {
            let names: Vec<String> = s.categories.iter().map(|c| capital(c)).collect();
            rows.push(("Category", names.join(", ")));
        }
        rows.push(("Price", "Free".into()));
        let ink = *ink;
        let source = state::source_url(entry);
        let key = s.key.clone();
        panel(&ink)
            .debug_selector(|| "plugin-facts".into())
            .children(rows.into_iter().map(|(name, value)| {
                div()
                    .py(px(8.))
                    .flex()
                    .justify_between()
                    .gap(px(14.))
                    .border_b_1()
                    .border_color(ink.line)
                    .child(div().flex_shrink_0().text_color(ink.faint).child(name))
                    .child(div().min_w_0().text_right().child(value))
            }))
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .when_some(source, |d, url| {
                        d.child(
                            link(
                                "plugin-source",
                                "source-code",
                                "Source at the reviewed commit",
                                &ink,
                            )
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
                    .child(
                        link("plugin-report", "alert-circle", "Report a problem", &ink)
                            .on_click(cx.listener(move |this, _, _, cx| this.report(&key, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// A card of the side column.
fn panel(ink: &Ink) -> gpui::Div {
    div()
        .p(px(16.))
        .rounded(px(14.))
        .border_1()
        .border_color(ink.line)
        .bg(ink.card)
}

fn link(
    id: &'static str,
    icon: &'static str,
    label: impl Into<SharedString>,
    ink: &Ink,
) -> gpui::Stateful<gpui::Div> {
    let (label, ink) = (label.into(), *ink);
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .text_color(ink.muted)
        .hover(move |s| s.text_color(ink.text))
        .child(glyph(icon, 14., ink.muted))
        .child(label)
}

/// The page under its backdrop.
fn frame(content: gpui::Div, cover: Option<&'static str>, ink: &Ink) -> AnyElement {
    const HEIGHT: f32 = 430.;
    div()
        .relative()
        .w_full()
        .flex()
        .justify_center()
        .when_some(cover.filter(|_| ink.art), |d, cover| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(HEIGHT))
                    .overflow_hidden()
                    .child(art(cover).opacity(if ink.light { 0.28 } else { 0.5 }))
                    .child(fade(ink.page.opacity(0.35), ink.page)),
            )
        })
        .child(content)
        .into_any_element()
}

fn adds_list(entry: &PluginEntry, ink: &Ink) -> AnyElement {
    let added = adds(&entry.contributions);
    if added.is_empty() {
        return div()
            .text_color(ink.muted)
            .child("Its author lists nothing here.")
            .into_any_element();
    }
    list(ink)
        .children(added.into_iter().enumerate().map(|(ix, a)| {
            div()
                .px(px(16.))
                .py(px(13.))
                .flex()
                .items_center()
                .gap(px(14.))
                .when(ix > 0, |d| d.border_t_1().border_color(ink.line))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(ink.muted)
                                .child(a.kind),
                        )
                        .child(div().font_weight(FontWeight::MEDIUM).child(a.title)),
                )
                .child(
                    div()
                        .max_w(px(240.))
                        .text_right()
                        .text_size(px(12.5))
                        .text_color(ink.muted)
                        .child(SharedString::from(a.note)),
                )
        }))
        .into_any_element()
}

/// The access of the newest release.
fn access_list(summary: &Summary, entry: &PluginEntry, ink: &Ink) -> AnyElement {
    let Some(release) = entry.releases.first() else {
        return div().into_any_element();
    };
    let level = level(release_risk(Some(summary), release), ink);
    let mut lines = access(&release.capabilities, ink);
    if !release.requires.is_empty() {
        lines.push(super::parts::Access {
            title: format!("Needs these plugins: {}", release.requires.join(", ")),
            note: String::new(),
            color: ink.accent,
        });
    }
    div()
        .child(callout(
            level.color,
            level.icon,
            level.label,
            level.text,
            Vec::new(),
            ink,
        ))
        .child(div().mt(px(8.)).children(access_rows(lines, ink)))
        .into_any_element()
}
