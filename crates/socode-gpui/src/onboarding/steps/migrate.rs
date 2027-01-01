//! Migrate: the other apps on this computer on the left, what the one shown
//! has on the right.
use super::super::controls::*;
use super::super::migrate::{App, Holds, Item, RECENT_DAYS, Source};
use super::super::{INNER_RADIUS, OnboardingView};
use crate::theme::*;
use gpui::{AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px};

impl OnboardingView {
    /// The app's own icon once it is drawn, else a mark.
    pub(super) fn app_mark(&self, source: &Source, side: f32) -> AnyElement {
        if let Some(agent) = source.app.agent() {
            return agent_tile(agent, side).into_any_element();
        }
        match self.app_icons.get(source.app.id()) {
            Some(path) => gpui::img(path.clone())
                .size(px(side))
                .flex_shrink_0()
                .into_any_element(),
            None => div()
                .size(px(side))
                .flex_shrink_0()
                .rounded(px(side * 0.27))
                .bg(fill())
                .flex()
                .items_center()
                .justify_center()
                .child(icon(
                    match source.app.group() {
                        "Browsers" => "globe",
                        "API and databases" => "database",
                        _ => "source-code",
                    },
                    side * 0.6,
                ))
                .into_any_element(),
        }
    }

    pub(in crate::onboarding) fn migrate_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sources = self.draft.sources.clone();
        if sources.is_empty() {
            let (title, lead) = if self.found_apps {
                (
                    "Nothing to bring over",
                    "SOCode found no other app it can read on this computer.",
                )
            } else {
                ("Migrate", "Looking for your other apps…")
            };
            return div()
                .size_full()
                .px(px(36.))
                .pt(px(40.))
                .child(heading(title, lead))
                .into_any_element();
        }
        let shown = (sources.iter())
            .position(|s| Some(s.app) == self.shown_app)
            .unwrap_or(0);
        let mut rows = Vec::new();
        let mut group = "";
        for (ix, source) in sources.iter().enumerate() {
            if source.app.group() != group {
                group = source.app.group();
                rows.push(group_name(group).into_any_element());
            }
            rows.push(self.source_row(ix, source, ix == shown, cx));
        }
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .w(px(432.))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .pt(px(40.))
                    .px(px(20.))
                    .child(
                        heading(
                            "Migrate",
                            "Found on this computer. Tick what you want to bring over.",
                        )
                        .px(px(12.)),
                    )
                    .child(
                        div()
                            .id("onboard-apps")
                            .flex_1()
                            .min_h_0()
                            .mt(px(6.))
                            .pb(px(16.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .flex()
                            .flex_col()
                            .children(rows),
                    ),
            )
            .child(
                div()
                    .id("onboard-app-detail")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.side_scroll)
                    .px(px(36.))
                    .pt(px(40.))
                    .pb(px(28.))
                    .bg(self.paint.panel)
                    .rounded_tr(px(INNER_RADIUS))
                    .border_l_1()
                    .border_color(line())
                    .child(self.source_detail(shown, &sources[shown], cx)),
            )
            .into_any_element()
    }

    fn source_row(
        &self,
        ix: usize,
        source: &Source,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = source.app;
        let (chosen, all) = (source.chosen().len(), source.items().len());
        let weak = cx.weak_entity();
        list_row(
            SharedString::from(format!("onboard-app-{}", app.id())),
            shown,
        )
        .debug_selector(move || format!("onboard-app-{}", app.id()))
        .role(Role::Button)
        .aria_label(app.name())
        .child(check(
            format!("onboard-app-check-{}", app.id()),
            format!("Bring over {}", app.name()),
            match chosen {
                0 => Tick::Off,
                n if n == all => Tick::On,
                _ => Tick::Some,
            },
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.draft.tick_source(ix);
                    this.shown_app = Some(app);
                    this.migrated(cx);
                    cx.notify();
                });
            },
        ))
        .child(self.app_mark(source, 22.))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .child(app.name()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .text_size(px(12.))
                .text_color(if chosen > 0 { content(1.) } else { third() })
                .child(source.summary()),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.shown_app = Some(app);
            this.side_scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        }))
        .into_any_element()
    }

    fn source_detail(&self, ix: usize, source: &Source, cx: &mut Context<Self>) -> AnyElement {
        let app = source.app;
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(self.app_mark(source, 40.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(17.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(app.name()),
                    )
                    .child(small(source.place.clone())),
            );
        if let Holds::Browser(profiles) = &source.holds
            && profiles.len() > 1
        {
            let options = (profiles.iter().enumerate())
                .map(|(n, p)| (n.to_string(), p.name.clone().into()))
                .collect();
            head = head.child(div().w(px(170.)).flex_shrink_0().child(self.select(
                "onboard-profile",
                format!("{} profile", app.name()),
                &source.profile.to_string(),
                options,
                30.,
                cx,
                move |this, value, _| {
                    if let (Some(source), Ok(profile)) =
                        (this.draft.sources.get_mut(ix), value.parse())
                    {
                        source.profile = profile;
                    }
                },
            )));
        }
        if app.exports() {
            head = head.child(
                button(
                    "onboard-import-file",
                    "Import from a file…",
                    Look::Quiet,
                    30.,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.pick_export(app, cx))),
            );
        }
        let items = source.items();
        let empty = items.is_empty();
        div()
            .child(head)
            .child(
                div().mt(px(22.)).children(
                    (items.into_iter().enumerate())
                        .map(|(n, (item, count))| self.item_row(ix, source, n, item, count, cx)),
                ),
            )
            .children(
                (self.import_error.as_ref().filter(|(of, _)| *of == app))
                    .map(|(_, error)| small(error.clone()).mt(px(10.)).text_color(warn_color())),
            )
            .when(empty, |d| {
                d.child(small(if app.exports() {
                    format!(
                        "{} keeps its collections in its cloud. Export them there, then import \
                         the files here.",
                        app.name()
                    )
                } else {
                    "This profile has nothing SOCode can bring over.".into()
                }))
            })
            .child(
                div()
                    .mt(px(14.))
                    .pt(px(18.))
                    .when(!empty, |d| d.border_t_1().border_color(line()))
                    .child(
                        div()
                            .mb(px(8.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Does not come over"),
                    )
                    .children(app.leaves().iter().map(|(what, why)| {
                        div()
                            .mt(px(4.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(third())
                            .child(format!("{what}: {why}"))
                    })),
            )
            .into_any_element()
    }

    fn item_row(
        &self,
        ix: usize,
        source: &Source,
        n: usize,
        item: Item,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = source.app;
        let on = source.ticks.contains(&item);
        let coming = source.coming(item);
        let toggle = move |this: &mut Self, cx: &mut Context<Self>| {
            this.draft.tick_item(ix, item, !on);
            this.migrated(cx);
            cx.notify();
        };
        let weak = cx.weak_entity();
        let amount = count.map(|count| match coming {
            Some(coming) if on && coming != count => format!("{coming} of {count}"),
            _ => count.to_string(),
        });
        let mut row = div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(div().mt(px(1.)).child(check(
                format!("onboard-item-{}-{}", app.id(), item.id()),
                format!("{} from {}", item.label(app), app.name()),
                match (on, coming == count) {
                    (false, _) => Tick::Off,
                    (true, false) if item != Item::Sessions => Tick::Some,
                    _ => Tick::On,
                },
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| toggle(this, cx));
                },
            )))
            .child(
                div()
                    .id(SharedString::from(format!("onboard-item-text-{n}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(item.label(app))
                            .children(amount.map(|n| div().text_color(second()).child(n))),
                    )
                    .when(!item.note(app).is_empty(), |d| {
                        d.child(small(item.note(app)).mt(px(2.)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx))),
            );
        if item == Item::Sessions {
            let weak = cx.weak_entity();
            row = row.child(
                segments(
                    "onboard-sessions",
                    "Which sessions",
                    if source.all_sessions { "all" } else { "recent" },
                    &[
                        ("recent", format!("Last {RECENT_DAYS} days").into(), None),
                        ("all", "All".into(), None),
                    ],
                    22.,
                    move |value, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if let Some(source) = this.draft.sources.get_mut(ix) {
                                source.all_sessions = value == "all";
                                source.ticks.insert(Item::Sessions);
                            }
                            cx.notify();
                        });
                    },
                )
                .w(px(170.))
                .flex_shrink_0()
                .p(px(2.))
                .text_size(px(12.)),
            );
        }
        let open = item == Item::Projects && self.open_projects.contains(&app);
        if item == Item::Projects {
            row = row.child(
                button(
                    "onboard-projects-choose",
                    if open { "Hide" } else { "Choose" },
                    Look::Quiet,
                    24.,
                )
                .aria_expanded(open)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open_projects.remove(&app) {
                        this.open_projects.insert(app);
                    }
                    cx.notify();
                })),
            );
        }
        let mut item = div()
            .py(px(12.))
            .when(n > 0, |d| d.border_t_1().border_color(line()))
            .child(row);
        if open {
            item = item.child(
                div()
                    .mt(px(10.))
                    .ml(px(28.))
                    .flex()
                    .flex_wrap()
                    .gap_y(px(8.))
                    .children(source.offered().iter().enumerate().map(|(k, path)| {
                        let on = source.projects.contains(path);
                        let name = crate::workspace::project_name(path);
                        let weak = cx.weak_entity();
                        let target = path.clone();
                        div()
                            .id(SharedString::from(format!("onboard-kid-row-{k}")))
                            .w(gpui::relative(0.5))
                            .pr(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .text_color(second())
                            .tooltip(tip(path.clone()))
                            .child(check(
                                format!("onboard-kid-{k}"),
                                name.clone(),
                                on,
                                move |_, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.draft.tick_project_of(ix, &target, !on);
                                        this.migrated(cx);
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(div().flex_1().min_w_0().truncate().child(name))
                    })),
            );
        }
        item.into_any_element()
    }

    /// What is ticked in Migrate changed: the projects are read, and what
    /// goes through Project setup is put there.
    fn migrated(&mut self, cx: &mut Context<Self>) {
        self.scan_chosen(cx);
        self.bring(cx);
    }

    /// Asks for files the app exported and adds what they hold.
    fn pick_export(&mut self, app: App, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.read_exports(app, paths, cx));
        }));
    }

    pub(in crate::onboarding) fn read_exports(
        &mut self,
        app: App,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.import_error = None;
        self.look(
            move || {
                (paths.into_iter())
                    .map(|path| (socode_core::migrate::read_file(&path), path))
                    .collect::<Vec<_>>()
            },
            move |this, files, cx| {
                let Some(source) = this.draft.sources.iter_mut().find(|s| s.app == app) else {
                    return;
                };
                for (read, path) in files {
                    let name = (path.file_name())
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if let Err(error) = read.and_then(|found| source.add_file(path, found)) {
                        this.import_error = Some((app, format!("{name}: {error}")));
                    }
                }
                this.settle_exports(app);
                this.bring(cx);
            },
            cx,
        );
    }
}
