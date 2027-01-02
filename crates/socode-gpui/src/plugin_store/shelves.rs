//! SOCode's own shelf on Discover, divided into the catalog's collections
//! (marketplace.md §9.2): rows in one panel, a wide card for a collection's
//! only plugin, and pictures for themes.

use gpui::{AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px};
use socode_core::plugins::socode_plugins::catalog::{Collection, Summary};

use super::PluginsView;
use super::discover::count;
use super::ratings::rating_fact;
use super::state::{self, Store};
use super::style::{Ink, Look, art, button, cover_art, fact, rounded};

const THEMES: &str = "themes";
/// Themes drawn before "See all": two rows of four.
const THEMES_SHOWN: usize = 8;
const GAP: f32 = 14.;

#[derive(Debug, PartialEq)]
pub(super) struct Group {
    pub id: String,
    pub title: String,
    pub note: String,
    pub plugins: Vec<Summary>,
}

/// Every plugin of `list` once, in its order: in the first collection that
/// names it, or under "More". A theme no collection names joins the themes.
/// The first collection is the covers'; without others there are no groups.
pub(super) fn groups(list: &[Summary], collections: &[Collection]) -> Vec<Group> {
    let mut groups: Vec<Group> = (collections.iter().skip(1))
        .map(|c| Group {
            id: c.id.clone(),
            title: c.title.clone(),
            note: c.description.clone(),
            plugins: Vec::new(),
        })
        .collect();
    if groups.is_empty() {
        return groups;
    }
    let mut more = Vec::new();
    for plugin in list {
        let named = (collections.iter().skip(1)).position(|c| c.plugins.contains(&plugin.key));
        let place = named.or_else(|| {
            (plugin.categories.iter().any(|c| c == THEMES))
                .then(|| groups.iter().position(|g| g.id == THEMES))
                .flatten()
        });
        match place {
            Some(ix) => groups[ix].plugins.push(plugin.clone()),
            None => more.push(plugin.clone()),
        }
    }
    groups.push(Group {
        id: "more".into(),
        title: "More".into(),
        note: "Everything else we make.".into(),
        plugins: more,
    });
    groups.retain(|g| !g.plugins.is_empty());
    groups
}

/// A theme's name without the words its collection already says.
pub(super) fn theme_name(name: &str) -> &str {
    let short = name.strip_suffix(" for SOCode").unwrap_or(name);
    match short.strip_suffix(" Theme") {
        Some(shorter) if short != name => shorter,
        _ => short,
    }
}

impl PluginsView {
    /// The groups under each other, `width` wide.
    pub(super) fn groups(
        &mut self,
        groups: Vec<Group>,
        width: f32,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(34.))
            .children((groups.iter()).map(|group| self.group(group, width, narrow, ink, cx)))
            .into_any_element()
    }

    fn group(
        &mut self,
        group: &Group,
        width: f32,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plugins = &group.plugins;
        let themes = group.id == THEMES;
        let folds = themes && plugins.len() > THEMES_SHOWN;
        let end = if folds {
            let label = match self.all_themes {
                true => "Show fewer".to_owned(),
                false => format!("See all {}", plugins.len()),
            };
            button("plugins-all-themes", label, Look::Quiet, false, true, ink)
                .debug_selector(|| "plugins-all-themes".into())
                // Its words, not its padding, end where the pictures do.
                .mr(px(-GAP))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.all_themes = !this.all_themes;
                    cx.notify();
                }))
                .into_any_element()
        } else {
            div()
                .flex_shrink_0()
                .text_size(px(12.))
                .text_color(ink.faint)
                .child(count(plugins.len()))
                .into_any_element()
        };
        let body = if themes {
            let shown = match folds && !self.all_themes {
                true => &plugins[..THEMES_SHOWN],
                false => plugins,
            };
            let columns = if narrow { 2 } else { 4 };
            let tile = (width - GAP * (columns - 1) as f32) / columns as f32;
            div()
                .grid()
                .grid_cols(columns)
                .gap_x(px(GAP))
                .gap_y(px(18.))
                .children(shown.iter().map(|s| self.theme_tile(s, tile, ink, cx)))
                .into_any_element()
        } else if let [only] = &plugins[..] {
            self.wide(only, width, narrow, ink, cx)
        } else {
            let columns: usize = if narrow { 1 } else { 2 };
            let line = ink.line;
            let cell = |ix: usize| {
                div()
                    .min_w_0()
                    .when(ix >= columns, |d| d.border_t_1().border_color(line))
            };
            div()
                .grid()
                .grid_cols(columns as u16)
                .rounded(px(14.))
                .border_1()
                .border_color(ink.line)
                .bg(ink.tint(ink.text, 0.035))
                .children(
                    plugins
                        .iter()
                        .enumerate()
                        .map(|(ix, s)| cell(ix).child(self.row(s, ink, cx))),
                )
                // The line over the last row goes on over its empty half.
                .children((plugins.len()..plugins.len().next_multiple_of(columns)).map(cell))
                .into_any_element()
        };
        let selector = format!("plugins-group-{}", group.id);
        div()
            .debug_selector(move || selector.clone())
            .child(
                div()
                    .mb(px(12.))
                    .px(px(4.))
                    .flex()
                    .items_end()
                    .gap(px(GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(group.title.clone()),
                            )
                            .child(div().text_color(ink.muted).child(group.note.clone())),
                    )
                    .child(end),
            )
            .child(body)
            .into_any_element()
    }

    /// What opens `s`'s page: every kind of card starts with this.
    fn leads(&self, s: &Summary, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let open = s.key.clone();
        let selector = format!("plugin-card-{}", s.key);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Link)
            .aria_label(s.name.clone())
            .min_w_0()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_plugin(open.clone(), cx)))
    }

    fn row(&mut self, s: &Summary, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        let hover = ink.tint(ink.text, 0.065);
        self.leads(s, cx)
            .min_h(px(80.))
            .px(px(16.))
            .py(px(13.))
            .flex()
            .items_center()
            .gap(px(14.))
            .rounded(px(13.))
            .hover(move |d| d.bg(hover))
            .child(self.icon(&s.key, 44., ink, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(name(s.name.clone(), 14.))
                    .child(
                        div()
                            .line_clamp(2)
                            .text_color(ink.muted)
                            .child(s.tagline.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .items_end()
                    .gap(px(5.))
                    .child(self.action(&s.key, false, ink, cx))
                    .children(facts(s, ink)),
            )
            .into_any_element()
    }

    /// A collection's only plugin, with its picture: a row would look lost.
    fn wide(
        &mut self,
        s: &Summary,
        width: f32,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = if narrow { width } else { (width / 2.).floor() } - 2.;
        let edge = ink.edge;
        let picture = self
            .first_picture(s, ink, cx)
            .w(px(side))
            .h(px((side * 9. / 16.).round()));
        self.leads(s, cx)
            .flex()
            .when(narrow, |d| d.flex_col_reverse())
            .rounded(px(14.))
            .border_1()
            .border_color(ink.line)
            .bg(ink.tint(ink.text, 0.035))
            .hover(move |d| d.border_color(edge))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p(px(22.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(self.icon(&s.key, 48., ink, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(name(s.name.clone(), 16.))
                            .child(div().text_color(ink.muted).child(s.tagline.clone()))
                            .child(
                                div()
                                    .mt(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(GAP))
                                    .child(self.action(&s.key, false, ink, cx))
                                    .children(facts(s, ink)),
                            ),
                    ),
            )
            .child(picture)
            .into_any_element()
    }

    fn theme_tile(
        &mut self,
        s: &Summary,
        width: f32,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = self
            .first_picture(s, ink, cx)
            .w_full()
            .h(px((width * 10. / 16.).round()))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(ink.edge),
            );
        self.leads(s, cx)
            .child(picture)
            .child(
                div()
                    .mt(px(8.))
                    .pl(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(name(theme_name(&s.name).to_owned(), 14.).flex_1().min_w_0())
                    .child(self.action(&s.key, false, ink, cx)),
            )
            .into_any_element()
    }

    /// A box with the plugin's first picture, or with its icon on a backdrop
    /// when it has none.
    fn first_picture(&self, s: &Summary, ink: &Ink, cx: &mut Context<Self>) -> gpui::Div {
        const RADIUS: f32 = 12.;
        state::open_entry(&s.key, cx);
        let image = (cx.global::<Store>().entries.get(&s.key)).map(|e| e.images.first().cloned());
        let path = (image.as_ref())
            .and_then(Option::as_ref)
            .and_then(|i| state::picture(&i.url, cx));
        let frame = div()
            .relative()
            .flex_shrink_0()
            .rounded(px(RADIUS))
            .overflow_hidden();
        match path {
            Some(path) => frame.child(
                crate::image_memory::preview(path)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(px(RADIUS))
                    .object_fit(gpui::ObjectFit::Cover),
            ),
            None => frame
                .child(art(cover_art(|k| s.contributes.contains_key(k))).rounded(px(RADIUS)))
                .when(image == Some(None), |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(self.icon(&s.key, 48., ink, cx)),
                    )
                }),
        }
    }
}

fn name(text: String, size: f32) -> gpui::Div {
    div()
        .truncate()
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// Installs and the rating, when there is either.
pub(super) fn facts(s: &Summary, ink: &Ink) -> Option<gpui::Div> {
    let rating = s.rating.filter(|r| r.count > 0);
    (s.installs > 0 || rating.is_some()).then(|| {
        div()
            .flex()
            .gap(px(12.))
            .text_size(px(12.))
            .when(s.installs > 0, |d| {
                d.child(fact("arrow-down-circle", rounded(s.installs), ink.faint))
            })
            .children(rating.map(|r| rating_fact(r, ink.faint)))
    })
}
