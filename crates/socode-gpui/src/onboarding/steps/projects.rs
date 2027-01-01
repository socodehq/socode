//! Projects: the folders found on the left, what goes into the sidebar on
//! the right.
use super::super::controls::*;
use super::super::{Guarded, INNER_RADIUS, OnboardingView, discover, now};
use crate::theme::*;
use gpui::{
    AnyElement, Context, FontWeight, PathPromptOptions, Role, SharedString, div, prelude::*, px,
};

/// Where the folders the user picked by hand are listed.
const ADDED: &str = "Added by you";

impl OnboardingView {
    fn add_folders(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add project".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picker.await {
                let _ = this.update(cx, |this, cx| {
                    for path in paths {
                        let candidate = discover::candidate(&path, ADDED.into());
                        let path = candidate.path.clone();
                        this.draft.offer(vec![candidate]);
                        this.draft.tick_project(&path, true);
                    }
                    this.filter
                        .update(cx, |input, cx| input.set_text(String::new(), cx));
                    this.scan_chosen(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn look_in_guarded(&mut self, cx: &mut Context<Self>) {
        self.guarded = Guarded::Looking;
        let home = self.home.clone();
        self.look(
            move || discover::guarded(&home),
            |this, found, _| {
                this.guarded = Guarded::Looked;
                this.draft.offer(found);
            },
            cx,
        );
        cx.notify();
    }

    fn set_project(&mut self, path: &str, on: bool, cx: &mut Context<Self>) {
        self.draft.tick_project(path, on);
        self.scan_chosen(cx);
        cx.notify();
    }

    pub(in crate::onboarding) fn projects_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let filter = self.filter.read(cx).content.trim().to_lowercase();
        let now = now();
        // By where they were found, in the order those places came up; what
        // the user added is first.
        let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
        for (ix, c) in self.draft.candidates.iter().enumerate() {
            if !filter.is_empty()
                && !c.name.to_lowercase().contains(&filter)
                && !c.path.to_lowercase().contains(&filter)
            {
                continue;
            }
            match groups.iter_mut().find(|(note, _)| *note == c.note) {
                Some((_, rows)) => rows.push(ix),
                None => groups.push((&c.note, vec![ix])),
            }
        }
        groups.sort_by_key(|(note, _)| *note != ADDED);
        let mut rows = Vec::new();
        for (note, group) in &groups {
            rows.push(group_name(note.to_string()).into_any_element());
            for &ix in group {
                rows.push(self.project_row(ix, now, cx));
            }
        }
        let none = rows.is_empty();
        let guarded = self.guarded;
        let looking = guarded == Guarded::Looking;
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(24.))
                    .pt(px(40.))
                    .flex()
                    .flex_col()
                    .child(
                        heading("Projects", "Tick the folders you want in the sidebar.")
                            .px(px(12.)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(px(20.))
                            .px(px(12.))
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(36.))
                                    .px(px(12.))
                                    .rounded(px(9.))
                                    .bg(fill())
                                    .flex()
                                    .items_center()
                                    .gap(px(9.))
                                    .child(icon("search", 15.))
                                    .child(div().flex_1().min_w_0().child(self.filter.clone())),
                            )
                            .child(
                                button("onboard-add-folder", "Add a folder…", Look::Filled, 36.)
                                    .on_click(cx.listener(|this, _, _, cx| this.add_folders(cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("onboard-projects")
                            .flex_1()
                            .min_h_0()
                            .mt(px(6.))
                            .pb(px(16.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows)
                            .when(none, |d| {
                                d.child(div().px(px(12.)).py(px(18.)).text_color(second()).child(
                                    if filter.is_empty() {
                                        "No repositories found in the usual folders. Add yours."
                                    } else {
                                        "No project with that name. Add its folder instead."
                                    },
                                ))
                            })
                            .when(
                                guarded != Guarded::Looked && filter.is_empty() && self.discover,
                                |d| {
                                    let text = if looking {
                                        "Looking…"
                                    } else {
                                        "Also look in Documents and Desktop"
                                    };
                                    d.child(
                                        div().pt(px(12.)).pl(px(12.)).flex().child(
                                            button("onboard-guarded", text, Look::Filled, 34.)
                                                .when(looking, |d| d.opacity(0.6).cursor_default())
                                                .when(!looking, |d| {
                                                    d.on_click(cx.listener(|this, _, _, cx| {
                                                        this.look_in_guarded(cx)
                                                    }))
                                                }),
                                        ),
                                    )
                                },
                            ),
                    ),
            )
            .child(self.chosen_projects(cx))
            .into_any_element()
    }

    fn project_row(&self, ix: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.draft.candidates[ix];
        let on = c.on();
        let (path, target) = (c.path.clone(), c.path.clone());
        let weak = cx.weak_entity();
        list_row(SharedString::from(format!("onboard-project-{ix}")), false)
            .debug_selector(move || format!("onboard-project-{ix}"))
            .tooltip(tip(c.path.clone()))
            .child(check(
                format!("onboard-project-check-{ix}"),
                format!("Add {} to the sidebar", c.name),
                on,
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_project(&target, !on, cx));
                },
            ))
            .child(tech(c.techs.first(), 18.))
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(gpui::relative(0.55))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(c.name.clone()),
            )
            .child(
                small(if c.from.is_empty() {
                    String::new()
                } else {
                    format!("from {}", c.from.join(", "))
                })
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .children(
                c.changed
                    .map(|at| small(discover::ago(at, now)).flex_shrink_0()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_project(&path, !on, cx)))
            .into_any_element()
    }

    /// The right pane: what the sidebar will hold.
    fn chosen_projects(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.draft.chosen();
        div()
            .w(px(340.))
            .flex_shrink_0()
            .h_full()
            .px(px(20.))
            .pt(px(44.))
            .pb(px(20.))
            .bg(self.paint.panel)
            .rounded_tr(px(INNER_RADIUS))
            .border_l_1()
            .border_color(line())
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.))
                    .flex()
                    .justify_between()
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("In your sidebar")
                    .when(!chosen.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(third())
                                .child(chosen.len().to_string()),
                        )
                    }),
            )
            .when(chosen.is_empty(), |d| {
                d.child(
                    small("No projects yet. You can also add them later from the sidebar.")
                        .mt(px(8.))
                        .px(px(10.)),
                )
            })
            .child(
                div()
                    .id("onboard-chosen")
                    .flex_1()
                    .min_h_0()
                    .mt(px(14.))
                    .overflow_y_scroll()
                    .track_scroll(&self.side_scroll)
                    .children(chosen.iter().enumerate().map(|(ix, c)| {
                        let path = c.path.clone();
                        let label = format!("Remove {}", c.name);
                        div()
                            .id(SharedString::from(format!("onboard-chosen-{ix}")))
                            .h(px(36.))
                            .pl(px(10.))
                            .pr(px(4.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(11.))
                            .hover(|s| s.bg(hover()))
                            .child(tech(c.techs.first(), 17.))
                            .child(div().flex_1().min_w_0().truncate().child(c.name.clone()))
                            .child(
                                div()
                                    .id(SharedString::from(format!("onboard-remove-{ix}")))
                                    .debug_selector(move || format!("onboard-remove-{ix}"))
                                    .role(Role::Button)
                                    .aria_label(label.clone())
                                    .tooltip(tip(label))
                                    .size(px(28.))
                                    .rounded(px(7.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(fill()))
                                    .child(icon("cancel-01", 13.))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_project(&path, false, cx)
                                    })),
                            )
                    })),
            )
            .into_any_element()
    }
}
