//! Project setup: the chosen projects on the left, the actions and databases
//! found in the one shown on the right. A ticked database is tried at once.
use super::super::controls::*;
use super::super::model::{DbPick, EVERYWHERE, Setup, Step};
use super::super::{Fix, INNER_RADIUS, OnboardingView, Probe};
use crate::input::{Input, Submitted};
use crate::theme::*;
use gpui::{
    AnyElement, Context, Div, Focusable, FontWeight, Role, SharedString, Window, div, prelude::*,
    px,
};
use socode_core::db::AgentAccess;
use socode_core::project_scan::Missing;

/// What agents may do with a database, as its menu names it.
fn access_text(access: AgentAccess) -> &'static str {
    match access {
        AgentAccess::Off => "Agents: off",
        AgentAccess::Read => "Agents: read",
        AgentAccess::Write => "Agents: write, ask first",
        AgentAccess::WriteUnasked => "Agents: write, never ask",
    }
}

/// "Password missing", "Database, User missing".
pub(super) fn missing_text(missing: &[Missing]) -> String {
    let names: Vec<&str> = missing.iter().map(|m| m.label()).collect();
    format!("{} missing", names.join(", "))
}

impl OnboardingView {
    fn setup_of(&mut self, project: &str) -> Option<&mut Setup> {
        self.draft.setups.get_mut(project)
    }

    /// Tries every ticked database of `project` that has all it needs and
    /// was not tried yet.
    pub(in crate::onboarding) fn try_databases(&mut self, project: &str, cx: &mut Context<Self>) {
        // A test must not reach for servers.
        if !self.discover {
            return;
        }
        let Some(setup) = self.draft.setups.get(project) else {
            return;
        };
        let ready: Vec<usize> = (setup.new_databases())
            .filter(|(_, pick)| pick.found.missing.is_empty())
            .map(|(ix, _)| ix)
            .filter(|ix| !self.probes.contains_key(&(project.to_owned(), *ix)))
            .collect();
        for ix in ready {
            self.try_database(project, ix, cx);
        }
    }

    pub(in crate::onboarding) fn try_database(
        &mut self,
        project: &str,
        ix: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.discover {
            return;
        }
        let Some(pick) = (self.draft.setups.get(project)).and_then(|s| s.databases.get(ix)) else {
            return;
        };
        let (source, password) = (pick.found.source.clone(), pick.found.password.clone());
        let tried = source.clone();
        let key = (project.to_owned(), ix);
        self.probes.insert(key.clone(), Probe::Running);
        let work = socode_core::db::runtime::runtime().spawn(async move {
            let conn = socode_core::db::Connection::connect(&source, password.as_deref())
                .await
                .map_err(|e| e.message)?;
            conn.version().await.map_err(|e| e.message)
        });
        self.tasks.push(cx.spawn(async move |this, cx| {
            let outcome = work.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                let still = (this.draft.setups.get(&key.0))
                    .and_then(|s| s.databases.get(key.1))
                    .is_some_and(|pick| pick.found.source == tried);
                if still {
                    let probe = match outcome {
                        Ok(_) => Probe::Passed,
                        Err(message) => Probe::Failed(message),
                    };
                    this.probes.insert(key, probe);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens what a database needs, or closes it: its missing fields, the
    /// password the server refused, or why it cannot connect.
    pub(crate) fn toggle_fix(
        &mut self,
        project: &str,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = (self.fix.as_ref()).is_some_and(|f| f.project == project && f.index == index);
        self.fix = None;
        cx.notify();
        if open {
            return;
        }
        let Some(pick) = (self.draft.setups.get(project)).and_then(|s| s.databases.get(index))
        else {
            return;
        };
        let mut wanted = pick.found.missing.clone();
        let refused =
            (self.probes.get(&(project.to_owned(), index))).is_some_and(Probe::refused_login);
        if wanted.is_empty() && refused {
            wanted.push(Missing::Password);
        }
        let name = pick.found.source.name.clone();
        let mut submits = Vec::new();
        let fields: Vec<_> = (wanted.into_iter())
            .map(|missing| {
                let input = cx.new(|cx| {
                    let hint = format!("{} for {name}", missing.label());
                    let mut input = Input::field(hint.clone(), hint, content(0.45), cx);
                    input.set_secret(missing == Missing::Password);
                    input
                });
                submits.push(cx.subscribe(&input, |this, _, _: &Submitted, cx| this.apply_fix(cx)));
                (missing, input)
            })
            .collect();
        if let Some((_, first)) = fields.first() {
            window.focus(&first.focus_handle(cx), cx);
        }
        self.fix = Some(Fix {
            project: project.to_owned(),
            index,
            fields,
            _submits: submits,
        });
    }

    /// "Test and save": what was typed fills the source, which is tried
    /// with it.
    pub(crate) fn apply_fix(&mut self, cx: &mut Context<Self>) {
        let Some(fix) = &self.fix else {
            return;
        };
        let typed: Vec<(Missing, String)> = (fix.fields.iter())
            .map(|(missing, input)| (*missing, input.read(cx).content.trim().to_owned()))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        if typed.is_empty() {
            return;
        }
        let (project, index) = (fix.project.clone(), fix.index);
        let Some(pick) = self
            .setup_of(&project)
            .and_then(|s| s.databases.get_mut(index))
        else {
            return;
        };
        for (missing, text) in typed {
            match missing {
                Missing::Database => pick.found.source.database = text,
                Missing::User => pick.found.source.user = text,
                Missing::Password => pick.found.password = Some(text),
            }
            pick.found.missing.retain(|m| *m != missing);
        }
        pick.ticked = true;
        // Fields left empty stay open.
        if pick.found.missing.is_empty() {
            self.fix = None;
            self.try_database(&project, index, cx);
        }
        cx.notify();
    }

    pub(in crate::onboarding) fn setup_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut chosen: Vec<(String, String, Option<String>)> = (self.draft.chosen().into_iter())
            .map(|c| (c.path.clone(), c.name.clone(), c.techs.first().cloned()))
            .collect();
        // What Migrate brings for every project comes first.
        if self.draft.setups.contains_key(EVERYWHERE) {
            chosen.insert(0, (EVERYWHERE.into(), "All projects".into(), None));
        }
        if chosen.is_empty() {
            return div()
                .size_full()
                .px(px(36.))
                .pt(px(40.))
                .child(heading(
                    "Project setup",
                    "You have not chosen any projects, so there is nothing to set up.",
                ))
                .child(
                    div().mt(px(20.)).flex().child(
                        button(
                            "onboard-choose-projects",
                            "Choose projects",
                            Look::Filled,
                            36.,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.go(Step::Projects, cx))),
                    ),
                )
                .into_any_element();
        }
        let shown = (chosen.iter())
            .position(|(path, ..)| Some(path) == self.shown_project.as_ref())
            .or_else(|| chosen.iter().position(|(path, ..)| path != EVERYWHERE))
            .unwrap_or(0);
        let (path, name, techs) = chosen[shown].clone();
        let rows = chosen.iter().enumerate().map(|(ix, (path, name, techs))| {
            let taken = (self.draft.collections_offered())
                .filter(|(app, ix, _)| self.draft.takes(path, app, *ix))
                .count();
            let count = self.draft.setups.get(path).map_or(0, Setup::ticked) + taken;
            let target = path.clone();
            list_row(
                SharedString::from(format!("onboard-setup-{ix}")),
                ix == shown,
            )
            .debug_selector(move || format!("onboard-setup-{ix}"))
            .role(Role::Button)
            .aria_label(name.clone())
            .child(tech(techs.as_ref(), 18.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name.clone()),
            )
            .when(count > 0, |d| d.child(small(count.to_string())))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.shown_project = Some(target.clone());
                this.fix = None;
                this.side_scroll.set_offset(gpui::point(px(0.), px(0.)));
                cx.notify();
            }))
        });
        let list = div()
            .w(px(320.))
            .flex_shrink_0()
            .h_full()
            .px(px(24.))
            .pt(px(40.))
            .flex()
            .flex_col()
            .child(heading("Project setup", "Tick what each project should have.").px(px(12.)))
            .child(
                div()
                    .id("onboard-setup-projects")
                    .flex_1()
                    .min_h_0()
                    .mt(px(20.))
                    .pb(px(16.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            );
        let everywhere = path == EVERYWHERE;
        let place = if everywhere {
            "Connections that name no project. Every project sees them.".into()
        } else {
            self.short_path(&path)
        };
        let setup = self.draft.setups.get(&path).cloned().unwrap_or_default();
        let mut detail = div().child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(tech(techs.as_ref(), 26.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(17.))
                                .line_height(px(22.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(small(place).truncate()),
                ),
        );
        if everywhere {
            detail = detail.child(self.databases(&path, &setup, cx));
        } else if setup.scanned {
            detail = detail
                .child(self.actions(&path, &setup, cx))
                .child(self.databases(&path, &setup, cx))
                .children(self.api_collections(&path, cx));
        } else {
            detail = detail.child(small("Reading its files…").mt(px(24.)));
        }
        div()
            .size_full()
            .flex()
            .child(list)
            .child(
                div()
                    .id("onboard-setup-detail")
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
                    .child(detail),
            )
            .into_any_element()
    }

    /// A path with the home folder as `~`.
    pub(super) fn short_path(&self, path: &str) -> String {
        let home = self.home.to_string_lossy();
        match path.strip_prefix(home.as_ref()) {
            Some(rest) if !home.is_empty() => format!("~{rest}"),
            _ => path.to_owned(),
        }
    }

    /// A section's title, with the button that ticks or clears all of it.
    fn setup_title(
        &self,
        id: &'static str,
        title: &'static str,
        all: Option<bool>,
        cx: &mut Context<Self>,
        set: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
    ) -> Div {
        div()
            .mt(px(28.))
            .mb(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .child(section(title).line_height(px(24.)))
            .when_some(all, |d, all| {
                d.child(
                    button(
                        id,
                        if all { "Clear all" } else { "Select all" },
                        Look::Quiet,
                        24.,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set(this, !all, cx);
                        cx.notify();
                    })),
                )
            })
    }

    fn actions(&self, project: &str, setup: &Setup, cx: &mut Context<Self>) -> Div {
        let open: Vec<bool> = (setup.techs.iter())
            .flat_map(|t| t.actions.iter().map(|a| (a.saved, a.ticked)))
            .chain(setup.groups.iter().map(|g| (g.saved, g.ticked)))
            .filter(|(saved, _)| !saved)
            .map(|(_, ticked)| ticked)
            .collect();
        let target = project.to_owned();
        let title = self.setup_title(
            "onboard-all-actions",
            "Actions",
            (!open.is_empty()).then(|| open.iter().all(|t| *t)),
            cx,
            move |this, on, _| {
                if let Some(setup) = this.setup_of(&target) {
                    for pick in setup.techs.iter_mut().flat_map(|t| &mut t.actions) {
                        pick.ticked = on && !pick.saved;
                    }
                    for pick in &mut setup.groups {
                        pick.ticked = on && !pick.saved;
                    }
                }
            },
        );
        if setup.techs.is_empty() && setup.groups.is_empty() {
            return div().child(title).child(small(
                "No commands found in this project. You can add actions later.",
            ));
        }
        let mut rows = Vec::new();
        for (t, found) in setup.techs.iter().enumerate() {
            for (a, pick) in found.actions.iter().enumerate() {
                let s = &pick.suggestion;
                let folder = if let Some(app) = found.from {
                    format!("from {app}")
                } else if found.folder.is_empty() {
                    String::new()
                } else {
                    format!("{}/", found.folder)
                };
                let (weak, target, ticked) = (cx.weak_entity(), project.to_owned(), pick.ticked);
                rows.push(
                    setup_row(
                        format!("onboard-action-{t}-{a}"),
                        rows.is_empty(),
                        pick.saved,
                        ticked,
                        &s.name,
                        move |cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if let Some(pick) = this
                                    .setup_of(&target)
                                    .and_then(|s| s.techs.get_mut(t)?.actions.get_mut(a))
                                {
                                    pick.ticked = !ticked;
                                }
                                cx.notify();
                            });
                        },
                    )
                    .child(command_name(&s.name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(crate::fonts::mono())
                            .text_size(px(11.5))
                            .text_color(second())
                            .child(s.command.clone()),
                    )
                    .child(small(folder).flex_shrink_0())
                    .child(tech(Some(&found.icon), 14.))
                    .when(pick.saved, |d| d.child(small("Saved")))
                    .into_any_element(),
                );
            }
        }
        for (g, pick) in setup.groups.iter().enumerate() {
            let (weak, target, ticked) = (cx.weak_entity(), project.to_owned(), pick.ticked);
            rows.push(
                setup_row(
                    format!("onboard-group-{g}"),
                    rows.is_empty(),
                    pick.saved,
                    ticked,
                    &pick.group.name,
                    move |cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if let Some(pick) =
                                this.setup_of(&target).and_then(|s| s.groups.get_mut(g))
                            {
                                pick.ticked = !ticked;
                            }
                            cx.notify();
                        });
                    },
                )
                .child(command_name(&pick.group.name))
                .child(
                    small(format!("Runs {}", pick.group.members.join(", then ")))
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .when(pick.saved, |d| d.child(small("Saved")))
                .into_any_element(),
            );
        }
        div().child(title).child(card().children(rows))
    }

    /// The collections ticked in Migrate, each of which goes to the projects
    /// it is ticked in.
    fn api_collections(&self, project: &str, cx: &mut Context<Self>) -> Option<Div> {
        let all: Vec<(&'static str, usize, String, usize)> = (self.draft.collections_offered())
            .map(|(app, ix, one)| (app, ix, one.name.clone(), one.requests))
            .collect();
        if all.is_empty() {
            return None;
        }
        let every = (all.iter()).all(|(app, ix, ..)| self.draft.takes(project, app, *ix));
        let keys: Vec<_> = all.iter().map(|(app, ix, ..)| (*app, *ix)).collect();
        let target = project.to_owned();
        let title = self.setup_title(
            "onboard-all-collections",
            "API collections",
            Some(every),
            cx,
            move |this, on, _| {
                let picks = this.draft.collections.entry(target.clone()).or_default();
                if on {
                    picks.extend(keys.iter().copied());
                } else {
                    picks.clear();
                }
            },
        );
        let rows = (all.into_iter().enumerate()).map(|(n, (app, ix, name, requests))| {
            let on = self.draft.takes(project, app, ix);
            let (weak, target) = (cx.weak_entity(), project.to_owned());
            setup_row(
                format!("onboard-collection-{n}"),
                n == 0,
                false,
                on,
                &name,
                move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        let picks = this.draft.collections.entry(target.clone()).or_default();
                        if !picks.remove(&(app, ix)) {
                            picks.insert((app, ix));
                        }
                        cx.notify();
                    });
                },
            )
            .child(icon("api", 16.).text_color(second()))
            .child(named(
                name.clone(),
                format!("{requests} request{}", if requests == 1 { "" } else { "s" }),
            ))
        });
        Some(
            div()
                .child(title)
                .child(card().children(rows))
                .child(small("A collection goes to every project you tick it in.").mt(px(10.))),
        )
    }

    fn databases(&self, project: &str, setup: &Setup, cx: &mut Context<Self>) -> Div {
        let open: Vec<bool> = (setup.databases.iter())
            .filter(|d| !d.saved)
            .map(|d| d.ticked)
            .collect();
        let target = project.to_owned();
        let title = self.setup_title(
            "onboard-all-databases",
            "Databases",
            (!open.is_empty()).then(|| open.iter().all(|t| *t)),
            cx,
            move |this, on, cx| {
                if let Some(setup) = this.setup_of(&target) {
                    for pick in setup.databases.iter_mut().filter(|d| !d.saved) {
                        pick.ticked = on;
                    }
                }
                this.try_databases(&target, cx);
            },
        );
        if setup.databases.is_empty() {
            return div().child(title).child(small(
                "No databases found in this project. You can add one later.",
            ));
        }
        let mut list = card();
        for (ix, pick) in setup.databases.iter().enumerate() {
            list = list.child(self.database_row(project, ix, pick, cx));
            if let Some(fix) = &self.fix
                && fix.project == project
                && fix.index == ix
            {
                list = list.child(self.fix_area(fix, pick, cx));
            }
        }
        div().child(title).child(list).child(
            small("SOCode tries each database you tick. Passwords are kept in your Keychain.")
                .mt(px(10.)),
        )
    }

    fn database_row(
        &self,
        project: &str,
        ix: usize,
        pick: &DbPick,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let source = &pick.found.source;
        let (weak, target, ticked) = (cx.weak_entity(), project.to_owned(), pick.ticked);
        let row = setup_row(
            format!("onboard-db-{ix}"),
            ix == 0,
            pick.saved,
            ticked,
            &source.name,
            move |cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(pick) = this.setup_of(&target).and_then(|s| s.databases.get_mut(ix))
                    {
                        pick.ticked = !ticked;
                    }
                    if ticked && this.fix.as_ref().is_some_and(|f| f.index == ix) {
                        this.fix = None;
                    }
                    this.try_databases(&target, cx);
                    cx.notify();
                });
            },
        )
        .child(
            icon(
                if source.is_redis() {
                    "redis"
                } else {
                    "database"
                },
                16.,
            )
            .text_color(second()),
        )
        .child(named(
            source.name.clone(),
            format!(
                "{} from {}, {}",
                source.kind.label(),
                pick.found.origin,
                pick.place()
            ),
        ));
        if pick.saved {
            return row.child(small("Saved")).into_any_element();
        }
        if !pick.ticked {
            return row.into_any_element();
        }
        let access = AgentAccess::of(source);
        let target = project.to_owned();
        row.children(self.database_state(project, ix, pick, cx))
            .child(
                div().w(px(172.)).flex_shrink_0().child(
                    self.select(
                        format!("onboard-db-access-{ix}"),
                        format!("What agents may do with {}", source.name),
                        access.key(),
                        AgentAccess::ALL
                            .map(|a| (a.key().to_owned(), access_text(a).into()))
                            .to_vec(),
                        28.,
                        cx,
                        move |this, key, _| {
                            if let Some(access) =
                                AgentAccess::ALL.into_iter().find(|a| a.key() == key)
                                && let Some(pick) =
                                    this.setup_of(&target).and_then(|s| s.databases.get_mut(ix))
                            {
                                access.apply(&mut pick.found.source);
                            }
                        },
                    ),
                ),
            )
            .into_any_element()
    }

    /// Connecting, Connected, or a button that opens what is wrong.
    fn database_state(
        &self,
        project: &str,
        ix: usize,
        pick: &DbPick,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let trouble = if pick.found.missing.is_empty() {
            match self.probes.get(&(project.to_owned(), ix))? {
                Probe::Running => return Some(small("Connecting…").into_any_element()),
                Probe::Passed => {
                    return Some(small("Connected").text_color(ok_color()).into_any_element());
                }
                probe if probe.refused_login() => "Password refused".to_owned(),
                Probe::Failed(_) => "Can't connect".to_owned(),
            }
        } else {
            missing_text(&pick.found.missing)
        };
        let target = project.to_owned();
        Some(
            button(
                format!("onboard-db-trouble-{ix}"),
                trouble,
                Look::Tinted(warn_color()),
                28.,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                // The row's own press would untick the database.
                cx.stop_propagation();
                this.toggle_fix(&target, ix, window, cx)
            }))
            .into_any_element(),
        )
    }

    fn fix_area(&self, fix: &Fix, pick: &DbPick, cx: &mut Context<Self>) -> AnyElement {
        let key = (fix.project.clone(), fix.index);
        let reason = match self.probes.get(&key) {
            Some(Probe::Failed(message)) => Some(message.clone()),
            _ => None,
        };
        let area =
            div()
                .debug_selector(|| "onboard-fix".into())
                .pl(px(42.))
                .pr(px(14.))
                .pt(px(4.))
                .pb(px(14.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(reason.map(|reason| {
                    small(format!("{}: {reason}", pick.place())).text_color(second())
                }));
        if fix.fields.is_empty() {
            return area
                .child(div().flex().child(
                    button("onboard-fix-again", "Try again", Look::Filled, 32.).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.fix = None;
                            this.try_database(&key.0, key.1, cx);
                        }),
                    ),
                ))
                .into_any_element();
        }
        area.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(fix.fields.iter().map(|(missing, input)| {
                    let id = missing.label().to_lowercase();
                    field(input, 32.).debug_selector(move || format!("onboard-fix-{id}"))
                }))
                .child(
                    button("onboard-fix-test", "Test and save", Look::Filled, 32.)
                        .on_click(cx.listener(|this, _, _, cx| this.apply_fix(cx))),
                ),
        )
        .into_any_element()
    }
}

/// An action's name, in a column of its own.
fn command_name(name: &str) -> Div {
    div()
        .w(px(150.))
        .flex_shrink_0()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .child(name.to_owned())
}

/// A row with its check box; a press anywhere on it ticks it.
fn setup_row(
    id: String,
    first: bool,
    saved: bool,
    ticked: bool,
    name: &str,
    toggle: impl Fn(&mut gpui::App) + Clone + 'static,
) -> gpui::Stateful<Div> {
    let selector = id.clone();
    let row = div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || selector.clone())
        .min_h(px(44.))
        .px(px(14.))
        .py(px(6.))
        .flex()
        .items_center()
        .gap(px(12.))
        .when(!first, |d| d.border_t_1().border_color(line()));
    if saved {
        return row.child(kept());
    }
    let press = toggle.clone();
    row.cursor_pointer()
        .hover(|s| s.bg(content(0.03)))
        .child(check(
            format!("{id}-check"),
            format!("Add {name}"),
            ticked,
            move |_, cx| toggle(cx),
        ))
        .on_click(move |_, _, cx| press(cx))
}
