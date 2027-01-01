//! Review: what was chosen, a row for each step, with what is left to do and
//! what happens next beside it.
use super::super::controls::*;
use super::super::migrate::App as Other;
use super::super::model::{Change, EVERYWHERE, Step, capitalized, listed, theme_label};
use super::super::{INNER_RADIUS, OnboardingView, Probe};
use super::setup::missing_text;
use crate::theme::*;
use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, div, prelude::*, px};
use socode_core::provider::Kind;

fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// Marks standing side by side.
fn marks(marks: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .gap(px(4.))
        .children(marks.into_iter().take(6))
}

impl OnboardingView {
    /// What `step` was given, or what it means that it was given nothing.
    fn outcome(&self, step: Step) -> Result<String, &'static str> {
        let some = |names: Vec<String>, none| {
            if names.is_empty() {
                Err(none)
            } else {
                Ok(listed(&names, 4))
            }
        };
        match step {
            Step::Migrate => some(
                (self.draft.migrating().iter())
                    .map(|s| s.app.name().to_owned())
                    .collect(),
                "Nothing to bring over",
            ),
            Step::Appearance => {
                let look = &self.draft.appearance;
                let mode = match look.mode.as_str() {
                    "system" => "follows macOS",
                    mode => mode,
                };
                Ok(format!(
                    "{}, {mode}, {}%",
                    theme_label(&look.theme),
                    look.scale
                ))
            }
            Step::Layout => Ok(if self.draft.default_layout() {
                "Default layout"
            } else {
                "Your own layout"
            }
            .into()),
            Step::Agents => {
                let ready = match self.draft.idle_agents {
                    0 => "none kept ready".to_owned(),
                    n => format!("{n} kept ready"),
                };
                Ok(match &self.draft.default_agent {
                    Some(id) => format!("{} by default, {ready}", Kind::from_id(id).label()),
                    None => capitalized(&ready),
                })
            }
            Step::Projects => some(
                (self.draft.chosen().iter())
                    .map(|c| c.name.clone())
                    .collect(),
                "No projects yet",
            ),
            Step::Setup => {
                let databases: usize = (self.draft.setups_used())
                    .map(|(_, s)| s.new_databases().count())
                    .sum();
                let offered = self.draft.collections_offered().count();
                let collections = offered - self.draft.collections_left();
                let actions = self.draft.setup_count() - databases;
                some(
                    [
                        (actions, "action"),
                        (databases, "database"),
                        (collections, "API collection"),
                    ]
                    .into_iter()
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, noun)| plural(n, noun))
                    .collect(),
                    "Nothing to set up",
                )
            }
            Step::Connections => {
                let names = self.connected_names();
                let notifications = if names.is_empty() {
                    "Notifications"
                } else {
                    "notifications"
                };
                some(
                    (names.iter())
                        .map(|(_, name)| name.to_string())
                        .chain(self.draft.notifications.then(|| notifications.into()))
                        .collect(),
                    "Nothing connected",
                )
            }
            Step::Plugins => some(
                (self.draft.plugins.iter())
                    .map(|p| p.name.clone())
                    .collect(),
                "No plugins",
            ),
            Step::Welcome | Step::Review => Err(""),
        }
    }

    fn review_marks(&self, step: Step, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match step {
            Step::Migrate => (self.draft.migrating().iter())
                .map(|s| self.app_mark(s, 26.))
                .collect(),
            Step::Agents => (self.draft.default_agent.iter())
                .map(|id| agent_tile(id, 26.).into_any_element())
                .collect(),
            Step::Connections => (self.connected_names().iter())
                .map(|(id, _)| service_tile(id, 26.).into_any_element())
                .collect(),
            Step::Plugins => (self.draft.plugins.iter())
                .map(|p| self.plugin_icon(&p.key, 26., cx))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A re-run's row: only what changes is said, since only that is saved.
    fn changed(&self, step: Step, changes: &[Change]) -> Result<String, &'static str> {
        let lines: Vec<String> = (changes.iter())
            .filter(|change| change.step() == step)
            .map(|change| change.line())
            .collect();
        match lines.as_slice() {
            [] => Err("No changes"),
            [line] => Ok(line.clone()),
            [line, rest @ ..] => Ok(format!("{line}, and {} more", rest.len())),
        }
    }

    pub(in crate::onboarding) fn review_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let again = self.mode.again();
        let changes = self.changes();
        let steps: Vec<Step> = (self.steps().into_iter())
            .filter(|s| !matches!(s, Step::Welcome | Step::Review))
            .collect();
        let mut rows = card().mt(px(22.)).bg(self.paint.solid);
        for (n, step) in steps.into_iter().enumerate() {
            let outcome = if again {
                self.changed(step, &changes)
            } else {
                self.outcome(step)
            };
            let all: Vec<String> = (changes.iter())
                .filter(|change| again && change.step() == step)
                .map(|change| change.line())
                .collect();
            let shown = if outcome.is_ok() {
                self.review_marks(step, cx)
            } else {
                Vec::new()
            };
            let (text, quiet) = match outcome {
                Ok(text) => (text, false),
                Err(text) => (text.to_owned(), true),
            };
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("onboard-review-{}", step.id())))
                    .debug_selector(move || format!("onboard-review-{}", step.id()))
                    .role(Role::Button)
                    .aria_label(format!("{}: {text}. Change", step.label()))
                    .h(px(60.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hover()))
                    .when(n == 0, |d| d.rounded_t(px(11.)))
                    .when(step == Step::Plugins, |d| d.rounded_b(px(11.)))
                    .when(n > 0, |d| d.border_t_1().border_color(line()))
                    .when(all.len() > 1, |d| d.tooltip(tip(all.join("\n"))))
                    .child(icon(step.icon(), 16.).text_color(second()))
                    .child(div().flex_1().min_w_0().child(small(step.label())).child(
                        div().truncate().child(text).map(|d| {
                            if quiet {
                                d.text_color(third())
                            } else {
                                d.font_weight(FontWeight::MEDIUM)
                            }
                        }),
                    ))
                    .child(marks(shown))
                    .child(small("Change"))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(step, cx))),
            );
        }
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .id("onboard-review")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(36.))
                    .pt(px(40.))
                    .pb(px(24.))
                    .child(heading(
                        "Review",
                        if again {
                            "Only your changes are saved. Everything else stays as it is."
                        } else {
                            "SOCode makes these changes when you open it."
                        },
                    ))
                    .child(rows),
            )
            .child(self.review_side(&changes, cx))
            .into_any_element()
    }

    /// The databases that cannot be used yet: project, place in it, what to
    /// do and where.
    fn unfinished(&self) -> Vec<(String, Option<usize>, String, String)> {
        let mut left = Vec::new();
        for (project, setup) in self.draft.setups_used() {
            let about = if project == EVERYWHERE {
                "All projects".to_owned()
            } else {
                crate::workspace::project_name(project)
            };
            for (ix, pick) in setup.new_databases() {
                let name = &pick.found.source.name;
                let text = if pick.found.missing.is_empty() {
                    match self.probes.get(&(project.to_owned(), ix)) {
                        Some(Probe::Failed(_)) => format!("{name} cannot connect"),
                        _ => continue,
                    }
                } else {
                    format!(
                        "{name}: {}",
                        missing_text(&pick.found.missing).to_lowercase()
                    )
                };
                left.push((project.to_owned(), Some(ix), text, about.clone()));
            }
        }
        let collections = self.draft.collections_left();
        if collections > 0 {
            let (have, them) = if collections == 1 {
                ("has", "it")
            } else {
                ("have", "them")
            };
            left.push((
                (self.draft.chosen().first()).map_or(String::new(), |c| c.path.clone()),
                None,
                format!(
                    "{} {have} no project",
                    plural(collections, "API collection")
                ),
                format!("Tick a project for {them} in Project setup."),
            ));
        }
        left
    }

    fn review_side(&self, changes: &[Change], cx: &mut Context<Self>) -> AnyElement {
        let title = |text: &'static str| {
            div()
                .px(px(12.))
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let point = |glyph: &'static str, name: String, about: String| {
            div()
                .px(px(12.))
                .py(px(9.))
                .rounded(px(10.))
                .flex()
                .items_start()
                .gap(px(11.))
                .child(icon(glyph, 16.).mt(px(1.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(name))
                        .child(small(about)),
                )
        };
        let unfinished = self.unfinished();
        let mut next = Vec::new();
        let private: Vec<&str> = (changes.iter())
            .filter_map(|change| match change {
                Change::ImportBrowser(pick) if pick.passwords || pick.cookies => {
                    Some(Other::Browser(pick.browser).name())
                }
                _ => None,
            })
            .collect();
        if !private.is_empty() {
            next.push(point(
                "key",
                format!("macOS asks to read your {} data", listed(&private, 3)),
                "Choose Allow to bring over passwords and cookies.".into(),
            ));
        }
        if !self.mode.again() && self.draft.notifications {
            next.push(point(
                "key",
                "macOS asks about notifications".into(),
                "Choose Allow to hear from your agents.".into(),
            ));
        }
        let sessions = (changes.iter()).any(|change| match change {
            Change::ImportMonocode(pick) => pick.sessions,
            Change::ImportTool(pick) => pick.sessions,
            _ => false,
        });
        if sessions {
            next.push(point(
                "clock",
                "Sessions arrive in the background".into(),
                "You can start working right away.".into(),
            ));
        }
        if !self.draft.migrating().is_empty() {
            next.push(point(
                "copy-01",
                "Your other apps stay as they are".into(),
                "SOCode copies from them and changes nothing.".into(),
            ));
        }
        if next.is_empty() {
            next.push(point(
                "check-circle",
                if self.mode.again() {
                    "Your changes apply right away"
                } else {
                    "SOCode opens right away"
                }
                .into(),
                "You can change all of this later in Settings.".into(),
            ));
        }
        div()
            .id("onboard-review-side")
            .w(px(340.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.side_scroll)
            .px(px(20.))
            .pt(px(44.))
            .pb(px(24.))
            .bg(self.paint.panel)
            .rounded_tr(px(INNER_RADIUS))
            .border_l_1()
            .border_color(line())
            .when(!unfinished.is_empty(), |d| {
                d.child(title("Still to do"))
                    .child(small("You can also do these later.").mt(px(3.)).px(px(12.)))
                    .child(div().mt(px(12.)).mb(px(30.)).children(
                        (unfinished.into_iter().enumerate()).map(
                            |(n, (project, ix, name, about))| {
                                point("alert-circle", name.clone(), about)
                                    .id(SharedString::from(format!("onboard-todo-{n}")))
                                    .debug_selector(move || format!("onboard-todo-{n}"))
                                    .role(Role::Button)
                                    .aria_label(name)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(hover()))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.shown_project = Some(project.clone());
                                        this.go(Step::Setup, cx);
                                        this.fix = None;
                                        if let Some(ix) = ix {
                                            this.toggle_fix(&project, ix, window, cx);
                                        }
                                    }))
                            },
                        ),
                    ))
            })
            .child(title("What happens next"))
            .child(div().mt(px(12.)).children(next))
            .into_any_element()
    }
}
