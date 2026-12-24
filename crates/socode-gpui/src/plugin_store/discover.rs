//! Discover: the featured plugins, the themes, then SOCode's own plugins and
//! the community's, with search, categories and an order (marketplace.md
//! §9.2). What a plugin may reach is told on its page and before installing.

use gpui::{
    AnyElement, Context, Focusable, FontWeight, Role, SharedString, Window, div, linear_color_stop,
    linear_gradient, prelude::*, px,
};
use socode_core::plugins::socode_plugins::catalog::{Risk, Summary};

use super::parts::{author, beam, capital, mark, official, signature};
use super::ratings::rating_fact;
use super::state::{self, Store};
use super::style::{Ink, Look, art, button, cover_art, fact, fade, glyph, rounded};
use super::{MAX_WIDTH, MenuFor, PAGE_SIZE, PluginsView};
use crate::popover::{MenuAction, MenuItem};

const HERO_HEIGHT: f32 = 520.;
/// Categories in the order they are offered; others follow by name.
const CATEGORIES: &[&str] = &[
    "agents",
    "editors",
    "themes",
    "languages",
    "data",
    "cloud",
    "productivity",
];
const FEATURED: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sort {
    Installs,
    Trending,
    Rated,
    Updated,
    Name,
}

impl Sort {
    const ALL: [(Sort, &'static str, &'static str); 5] = [
        (Sort::Installs, "installs", "Most installed"),
        (Sort::Trending, "trending", "Trending this week"),
        (Sort::Rated, "rated", "Top rated"),
        (Sort::Updated, "updated", "Recently updated"),
        (Sort::Name, "name", "Name"),
    ];

    pub(super) fn from_id(id: &str) -> Self {
        (Self::ALL.iter())
            .find(|(_, i, _)| *i == id)
            .map_or(Self::Installs, |(s, ..)| *s)
    }

    fn label(self) -> &'static str {
        (Self::ALL.iter())
            .find(|(s, ..)| *s == self)
            .map_or("", |(.., label)| label)
    }
}

/// The plugins that match every word of `query`, in order. A name that
/// starts with the query comes first.
pub(super) fn found<'a>(
    index: &'a [Summary],
    query: &str,
    category: Option<&str>,
    author: Option<&str>,
    sort: Sort,
) -> Vec<&'a Summary> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut list: Vec<&Summary> = index
        .iter()
        .filter(|s| category.is_none_or(|c| s.categories.iter().any(|x| x == c)))
        .filter(|s| author.is_none_or(|a| s.publisher.login == a))
        .filter(|s| {
            if words.is_empty() {
                return true;
            }
            let text = format!(
                "{} {} {} {} {} {}",
                s.name,
                s.tagline,
                s.publisher.name,
                s.key,
                s.categories.join(" "),
                s.keywords.join(" ")
            )
            .to_lowercase();
            words.iter().all(|w| text.contains(w))
        })
        .collect();
    list.sort_by(|a, b| {
        let named = |s: &Summary| !query.is_empty() && s.name.to_lowercase().starts_with(&query);
        let order = match sort {
            Sort::Installs => b.installs.cmp(&a.installs),
            Sort::Trending => b.installs_7d.cmp(&a.installs_7d),
            Sort::Rated => score(b).total_cmp(&score(a)),
            Sort::Updated => b.updated_at.cmp(&a.updated_at),
            Sort::Name => std::cmp::Ordering::Equal,
        };
        (named(b).cmp(&named(a)))
            .then(order)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

/// A rating among the others: as if ten more people had given three stars,
/// so that one person's five stars do not come first. Plugins nobody rated
/// come last.
fn score(summary: &Summary) -> f64 {
    match summary.rating.filter(|r| r.count > 0) {
        Some(r) => (30. + r.average * r.count as f64) / (10. + r.count as f64),
        None => 0.,
    }
}

/// What the top of the screen shows: the reviewers' first collection, or
/// SOCode's own plugins.
fn featured(store: &Store) -> Vec<String> {
    let chosen: Vec<String> = (store.collections.iter())
        .flat_map(|c| &c.plugins)
        .filter(|key| store.summary(key).is_some())
        .take(FEATURED)
        .cloned()
        .collect();
    if !chosen.is_empty() {
        return chosen;
    }
    // Those with a picture to show lead.
    let mut own: Vec<&Summary> = (store.index.iter())
        .filter(|s| official(s) && store.stopped(&s.key).is_none())
        .collect();
    own.sort_by_key(|s| {
        (
            s.risk == Risk::ColorsOnly,
            std::cmp::Reverse(s.size.installed),
        )
    });
    own.iter().take(FEATURED).map(|s| s.key.clone()).collect()
}

fn categories(index: &[Summary]) -> Vec<String> {
    let mut list: Vec<String> = (index.iter())
        .flat_map(|s| s.categories.iter().cloned())
        .filter(|c| c != "other")
        .collect();
    list.sort_by_key(|c| {
        let place = CATEGORIES.iter().position(|x| x == c);
        (place.unwrap_or(CATEGORIES.len()), c.clone())
    });
    list.dedup();
    list
}

impl PluginsView {
    /// The artwork behind the title, fading into the page.
    pub(super) fn hero(&self, strength: f32, ink: &Ink) -> Option<AnyElement> {
        ink.art.then(|| {
            let picture = if ink.light {
                "store-hero-light.webp"
            } else {
                "store-hero-dark.webp"
            };
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(HERO_HEIGHT))
                .overflow_hidden()
                .child(art(picture).opacity(strength))
                .child(fade(ink.page.opacity(0.), ink.page).top(px(HERO_HEIGHT * 0.45)))
                .into_any_element()
        })
    }

    pub(super) fn discover(
        &mut self,
        ink: &Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, narrow) = self.measure(MAX_WIDTH);
        let query = self.query.read(cx).content.to_string();
        let plain = query.trim().is_empty() && self.category.is_none() && self.author.is_none();
        let Some(store) = cx.try_global::<Store>() else {
            return div().into_any_element();
        };
        let empty = store.index.is_empty();
        let waiting = store.checking || store.checked_at.is_none() && store.offline.is_none();
        let error = store.offline.clone();
        let chips = categories(&store.index);
        let tops = if plain { featured(store) } else { Vec::new() };
        let themes: Vec<Summary> = if plain {
            let themes = found(&store.index, "", Some("themes"), None, Sort::Installs);
            if themes.len() >= 3 {
                themes.into_iter().take(3).cloned().collect()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let list = found(
            &store.index,
            &query,
            self.category.as_deref(),
            self.author.as_deref(),
            self.sort,
        );
        let total = list.len();
        // The name is any of the author's plugins'.
        let by = (self.author.as_ref())
            .map(|login| list.first().map_or(login, |s| &s.publisher.name).clone());
        let (own, others): (Vec<Summary>, Vec<Summary>) =
            list.into_iter().cloned().partition(official);

        let mut content = div()
            .w(px(width))
            .pb(px(72.))
            .flex()
            .flex_col()
            .child(self.lead(&query, narrow, ink, window, cx));
        if empty {
            content = content.child(self.nothing_yet(waiting, error, ink));
        } else {
            if !tops.is_empty() {
                content = content.child(self.covers(&tops, width, narrow, ink, cx));
            }
            if !themes.is_empty() {
                content = content
                    .child(
                        section("Themes", "For windows, the editor and terminals.", ink).child(
                            button(
                                "plugins-all-themes",
                                "See all",
                                Look::Quiet,
                                false,
                                true,
                                ink,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.category = Some("themes".into());
                                cx.notify();
                            })),
                        ),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(if narrow { 1 } else { 3 })
                            .gap(px(14.))
                            .children(themes.iter().map(|s| self.theme_card(s, ink, cx))),
                    );
            }
            content = content
                .children((!plain).then(|| self.results_head(&query, total, by, ink)))
                .child(self.controls(chips, plain, ink, cx));
            if total == 0 {
                content = content.child(
                    empty_state(
                        "No plugin matches",
                        "Try another word, or build it yourself: an agent can write a plugin for you.",
                        ink,
                    )
                    .child(
                        button(
                            "plugins-clear",
                            "Clear search and filters",
                            Look::Plain,
                            false,
                            true,
                            ink,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx))),
                    ),
                );
            } else {
                if !own.is_empty() {
                    content = content.child(self.official_shelf(&own, narrow, ink, cx));
                }
                if !others.is_empty() || plain {
                    content = content.child(self.community_shelf(&others, narrow, ink, cx));
                }
            }
        }
        div()
            .relative()
            .w_full()
            .flex()
            .justify_center()
            .children(self.hero(1., ink))
            .child(content)
            .into_any_element()
    }

    pub(super) fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.query
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.category = None;
        self.author = None;
        self.shown = PAGE_SIZE;
        cx.notify();
    }

    fn lead(
        &self,
        query: &str,
        narrow: bool,
        ink: &Ink,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.query.read(cx).focus_handle(cx).is_focused(window);
        div()
            .pt(px(if narrow { 44. } else { 74. }))
            .pb(px(if narrow { 34. } else { 52. }))
            .max_w(px(540.))
            .child(
                div()
                    .id("plugins-title")
                    .role(Role::Heading)
                    .aria_label("Plugins")
                    .text_size(px(if narrow { 38. } else { 50. }))
                    .line_height(px(if narrow { 42. } else { 54. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Plugins"),
            )
            .child(
                div()
                    .mt(px(14.))
                    .mb(px(26.))
                    .max_w(px(420.))
                    .text_size(px(16.))
                    .line_height(px(24.))
                    .text_color(ink.muted)
                    .child("Editors, themes and tools for you and your agents. Each one shows what it can reach before you install it."),
            )
            .child(
                div()
                    .debug_selector(|| "plugins-search".into())
                    .h(px(46.))
                    .w_full()
                    .max_w(px(460.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if focused { ink.accent } else { ink.edge })
                    .bg(ink.card)
                    .shadow_md()
                    .child(glyph("search-01", 16., ink.faint))
                    .child(div().flex_1().min_w_0().child(self.query.clone()))
                    .child(if query.is_empty() {
                        div()
                            .px(px(6.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(ink.edge)
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(ink.faint)
                            .child(if cfg!(target_os = "macos") { "⌘F" } else { "Ctrl+F" })
                            .into_any_element()
                    } else {
                        super::style::square(
                            "plugins-clear-search",
                            "Clear search",
                            "cancel-01",
                            false,
                            false,
                            ink,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.query
                                .update(cx, |input, cx| input.set_text(String::new(), cx));
                            cx.notify();
                        }))
                        .into_any_element()
                    }),
            )
            .into_any_element()
    }

    /// Before the first catalog is here.
    fn nothing_yet(&self, waiting: bool, error: Option<String>, ink: &Ink) -> AnyElement {
        if !state::has_catalog() {
            return empty_state(
                "This build has no plugin store",
                "Plugins you install from a folder are under Installed.",
                ink,
            )
            .into_any_element();
        }
        if waiting {
            return empty_state("Loading plugins…", "", ink).into_any_element();
        }
        empty_state(
            "The plugin store is out of reach",
            error
                .as_deref()
                .unwrap_or("Check your connection and try again."),
            ink,
        )
        .child(
            button("plugins-load", "Try again", Look::Plain, false, true, ink)
                .on_click(|_, _, cx| state::refresh(true, cx)),
        )
        .into_any_element()
    }

    /// The featured plugins: one large picture and two beside it.
    fn covers(
        &mut self,
        keys: &[String],
        width: f32,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const GAP: f32 = 16.;
        const TALL: f32 = 474.;
        if narrow || keys.len() == 1 {
            return div()
                .flex()
                .flex_col()
                .gap(px(GAP))
                .children(keys.iter().enumerate().map(|(ix, key)| {
                    let height = if ix == 0 { 340. } else { 260. };
                    self.cover(key, width, height, ix == 0, ink, cx)
                }))
                .into_any_element();
        }
        let first = ((width - GAP) * 0.6).floor();
        let rest = width - GAP - first;
        let small = if keys.len() == 2 {
            TALL
        } else {
            (TALL - GAP) / 2.
        };
        div()
            .flex()
            .gap(px(GAP))
            .child(self.cover(&keys[0], first, TALL, true, ink, cx))
            .child(
                div().flex().flex_col().gap(px(GAP)).children(
                    keys[1..]
                        .iter()
                        .map(|key| self.cover(key, rest, small, false, ink, cx)),
                ),
            )
            .into_any_element()
    }

    fn cover(
        &mut self,
        key: &str,
        width: f32,
        height: f32,
        first: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const RADIUS: f32 = 16.;
        let Some(summary) = cx.global::<Store>().summary(key).cloned() else {
            return div().into_any_element();
        };
        state::open_entry(key, cx);
        let picture = (cx.global::<Store>().entries.get(key))
            .and_then(|e| e.images.first())
            .map(|i| i.url.clone())
            .and_then(|name| state::picture(&name, cx));
        let (side, top) = if first {
            ((width * 0.09).round(), 38.)
        } else {
            (18., 18.)
        };
        let shade: gpui::Hsla = gpui::rgba(0x03060cf5).into();
        let open = key.to_owned();
        let selector = format!("plugin-cover-{key}");
        // Always light on the dark foot of the picture.
        let mut over = *ink;
        over.solid = gpui::rgb(0xf3f4f6).into();
        over.on_solid = gpui::rgb(0x0a0d13).into();
        over.raised = gpui::rgb(0xf3f4f6).into();
        over.text = gpui::rgb(0x0a0d13).into();
        over.faint = gpui::rgba(0xffffffcc).into();
        over.edge = gpui::rgba(0xffffff33).into();
        over.green = gpui::white();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Link)
            .aria_label(summary.name.clone())
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_shrink_0()
            .rounded(px(RADIUS))
            .overflow_hidden()
            .cursor_pointer()
            .child(art(cover_art(|k| summary.contributes.contains_key(k))).rounded(px(RADIUS)))
            .child(match picture {
                Some(path) => crate::image_memory::image(path)
                    .absolute()
                    .left(px(side))
                    .top(px(top))
                    .w(px(width - 2. * side))
                    .h(px(height - top))
                    .rounded_t(px(11.))
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .absolute()
                    .inset_0()
                    .pb(px(56.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.icon(key, if first { 116. } else { 84. }, ink, cx))
                    .into_any_element(),
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(if first { 170. } else { 140. }))
                    .rounded_b(px(RADIUS))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(shade.opacity(0.), 0.),
                        linear_color_stop(shade, 0.62),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(gpui::rgba(0xffffff24)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(18.))
                    .right(px(18.))
                    .bottom(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(self.icon(key, 44., ink, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui::white())
                                    .child(summary.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_color(gpui::rgba(0xffffffc4))
                                    .child(summary.tagline.clone()),
                            ),
                    )
                    .child(self.action(key, false, &over, cx)),
            )
            .when(official(&summary), |d| {
                d.child(
                    signature(gpui::rgba(0xffffffc4).into(), gpui::white())
                        .absolute()
                        .left(px(9.))
                        .top(px(7.))
                        .h(px(27.))
                        .px(px(9.))
                        .rounded(px(9.))
                        .bg(gpui::rgba(0x05080ecc)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.open_plugin(open.clone(), cx)))
            .into_any_element()
    }

    /// A theme with its picture.
    fn theme_card(&mut self, s: &Summary, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        state::open_entry(&s.key, cx);
        let picture = (cx.global::<Store>().entries.get(&s.key))
            .and_then(|e| e.images.first())
            .map(|i| i.url.clone())
            .and_then(|name| state::picture(&name, cx));
        let open = s.key.clone();
        div()
            .id(SharedString::from(format!("plugin-theme-{}", s.key)))
            .role(Role::Link)
            .aria_label(s.name.clone())
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .h(px(172.))
                    .rounded(px(14.))
                    .overflow_hidden()
                    .child(art("store-blue.webp").rounded(px(14.)))
                    .when_some(picture, |d, path| {
                        d.child(
                            crate::image_memory::preview(path)
                                .absolute()
                                .inset_0()
                                .size_full()
                                .rounded(px(14.))
                                .object_fit(gpui::ObjectFit::Cover),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(14.))
                            .border_1()
                            .border_color(ink.edge),
                    ),
            )
            .child(
                div()
                    .mt(px(11.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.icon(&s.key, 36., ink, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(s.name.clone()),
                            )
                            .child(author(s, ink)),
                    )
                    .child(self.action(&s.key, false, ink, cx)),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_plugin(open.clone(), cx)))
            .into_any_element()
    }

    /// What a search, a category or an author found.
    fn results_head(&self, query: &str, total: usize, by: Option<String>, ink: &Ink) -> AnyElement {
        let title = match (by, &self.category, query.trim()) {
            (_, _, words) if !words.is_empty() => format!("Results for “{words}”"),
            (Some(name), ..) => format!("Plugins by {name}"),
            (_, Some(category), _) => capital(category),
            _ => "Plugins".into(),
        };
        section(title, count(total), ink).mt_0().into_any_element()
    }

    /// The categories, and the order at the end of their row.
    fn controls(
        &mut self,
        list: Vec<String>,
        plain: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sort = self.sort;
        let rated =
            (cx.try_global::<Store>()).is_some_and(|s| s.index.iter().any(|s| s.rating.is_some()));
        let sorts = self.choice(
            MenuFor::Sort,
            "Sort",
            sort.label().into(),
            move || {
                Sort::ALL
                    .iter()
                    .filter(|(s, ..)| rated || *s != Sort::Rated)
                    .map(|(s, id, label)| MenuAction::new(*id, *label).checked(*s == sort).into())
                    .collect::<Vec<MenuItem>>()
            },
            ink,
            cx,
        );
        div()
            .when(plain, |d| d.mt(px(48.)))
            .mb(px(18.))
            .flex()
            .items_start()
            .gap(px(14.))
            .child(div().flex_1().min_w_0().child(self.chips(list, ink, cx)))
            .child(sorts)
            .into_any_element()
    }

    /// SOCode's own plugins, under its light.
    fn official_shelf(
        &mut self,
        list: &[Summary],
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let head = div()
            .px(px(8.))
            .pt(px(if narrow { 16. } else { 26. }))
            .pb(px(if narrow { 24. } else { 34. }))
            .flex()
            .items_center()
            .gap(px(if narrow { 16. } else { 22. }))
            .child(mark(if narrow { 56. } else { 74. }, ink.text))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(24.))
                            .line_height(px(31.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Made by SOCode"),
                    )
                    .child(div().text_color(ink.muted).child(format!(
                        "Built, signed and kept up to date by the team behind SOCode. {}.",
                        count(list.len())
                    ))),
            );
        div()
            .debug_selector(|| "plugins-official".into())
            .relative()
            .overflow_hidden()
            .p(px(if narrow { 14. } else { 20. }))
            .rounded(px(20.))
            .border_1()
            .border_color(ink.edge)
            .bg(ink.card)
            .when(ink.art, |d| d.child(beam(340., 20.)))
            .child(head)
            .child(self.cards(list, narrow, ink, cx))
            .children(self.more_cards("plugins-more-official", list.len(), ink, cx))
            .into_any_element()
    }

    /// Everyone else's plugins, or that there are none yet.
    fn community_shelf(
        &mut self,
        list: &[Summary],
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tile = div()
            .size(px(44.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(11.))
            .border_1()
            .border_color(ink.edge)
            .bg(ink.tint(ink.accent, 0.14))
            .child(glyph("account-user", 21., ink.accent));
        let head = shelf_head(
            tile.into_any_element(),
            div().child("Community"),
            "Made by other developers. SOCode reviews each one before it is listed.",
            list.len(),
            ink,
        );
        let body = if list.is_empty() {
            div()
                .debug_selector(|| "plugins-community-empty".into())
                .px(px(20.))
                .py(px(34.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .rounded(px(14.))
                .border_1()
                .border_dashed()
                .border_color(ink.edge)
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No community plugins yet"),
                )
                .child(
                    div()
                        .text_center()
                        .text_color(ink.muted)
                        .child("The first ones will show up here once they are reviewed."),
                )
                .into_any_element()
        } else {
            self.cards(list, narrow, ink, cx)
        };
        div()
            .debug_selector(|| "plugins-community".into())
            .mt(px(26.))
            .p(px(if narrow { 14. } else { 20. }))
            .rounded(px(20.))
            .border_1()
            .border_color(ink.line)
            .child(head)
            .child(body)
            .children(self.more_cards("plugins-more-community", list.len(), ink, cx))
            .into_any_element()
    }

    fn cards(
        &mut self,
        list: &[Summary],
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .grid()
            .grid_cols(if narrow { 1 } else { 2 })
            .gap(px(14.))
            .children(list.iter().take(self.shown).map(|s| self.card(s, ink, cx)))
            .into_any_element()
    }

    fn more_cards(
        &self,
        id: &'static str,
        total: usize,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (total > self.shown).then(|| {
            div()
                .pt(px(18.))
                .flex()
                .justify_center()
                .child(
                    button(id, "Show more", Look::Plain, false, true, ink).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.shown += PAGE_SIZE;
                            cx.notify();
                        },
                    )),
                )
                .into_any_element()
        })
    }

    fn chips(&self, list: Vec<String>, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let ink = *ink;
        div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .children(
                std::iter::once(None)
                    .chain(list.into_iter().map(Some))
                    .map(|category| {
                        let on = self.category == category;
                        let label = category.as_deref().map_or("All".into(), capital);
                        div()
                            .id(SharedString::from(format!("plugins-category-{label}")))
                            .role(Role::Button)
                            .aria_label(label.clone())
                            .aria_selected(on)
                            .h(px(29.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .text_color(if on { ink.text } else { ink.muted })
                            .when(on, |d| d.bg(ink.raised))
                            .when(!on, |d| d.hover(move |s| s.text_color(ink.text)))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.category = category.clone();
                                this.shown = PAGE_SIZE;
                                cx.notify();
                            }))
                    }),
            )
            .into_any_element()
    }

    fn card(&mut self, s: &Summary, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let ink = *ink;
        let open = s.key.clone();
        let selector = format!("plugin-card-{}", s.key);
        let rating = s.rating.filter(|r| r.count > 0);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Link)
            .aria_label(s.name.clone())
            .min_w_0()
            .p(px(16.))
            .flex()
            .items_start()
            .gap(px(14.))
            .rounded(px(14.))
            .border_1()
            .border_color(ink.line)
            .bg(ink.card)
            .cursor_pointer()
            .hover(move |d| d.border_color(ink.edge).bg(ink.tint(ink.text, 0.05)))
            .child(self.icon(&s.key, 44., &ink, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(s.name.clone()),
                                    )
                                    .child(author(s, &ink)),
                            )
                            .child(self.action(&s.key, false, &ink, cx)),
                    )
                    .child(
                        div()
                            .mt(px(9.))
                            .line_clamp(2)
                            .text_color(ink.muted)
                            .child(s.tagline.clone()),
                    )
                    .when(s.installs > 0 || rating.is_some(), |d| {
                        d.child(
                            div()
                                .mt(px(6.))
                                .flex()
                                .gap(px(12.))
                                .text_size(px(12.))
                                .when(s.installs > 0, |d| {
                                    d.child(fact(
                                        "arrow-down-circle",
                                        rounded(s.installs),
                                        ink.faint,
                                    ))
                                })
                                .children(rating.map(|r| rating_fact(r, ink.faint))),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_plugin(open.clone(), cx)))
            .into_any_element()
    }
}

fn count(total: usize) -> String {
    format!("{total} {}", if total == 1 { "plugin" } else { "plugins" })
}

/// The head of a shelf: its tile, its name, what it holds and how many.
fn shelf_head(
    tile: AnyElement,
    title: gpui::Div,
    note: &'static str,
    total: usize,
    ink: &Ink,
) -> gpui::Div {
    div()
        .mb(px(18.))
        .flex()
        .items_center()
        .gap(px(14.))
        .child(tile)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    title
                        .text_size(px(19.))
                        .line_height(px(26.))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(div().text_color(ink.muted).child(note)),
        )
        .when(total > 0, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_color(ink.muted)
                    .child(count(total)),
            )
        })
}

/// A title and a line under it, with room for controls on the right.
pub(super) fn section(
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    ink: &Ink,
) -> gpui::Div {
    div()
        .mt(px(52.))
        .mb(px(16.))
        .flex()
        .flex_wrap()
        .items_end()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .min_w(px(180.))
                .child(
                    div()
                        .text_size(px(19.))
                        .line_height(px(26.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(div().text_color(ink.muted).child(note.into())),
        )
}

pub(super) fn empty_state(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    ink: &Ink,
) -> gpui::Div {
    div()
        .py(px(64.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(19.))
                .line_height(px(26.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .child(
            div()
                .mb(px(12.))
                .text_center()
                .text_color(ink.muted)
                .child(text.into()),
        )
}
