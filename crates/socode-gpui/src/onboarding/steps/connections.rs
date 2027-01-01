//! Connections: the services issues and pull requests come from, connected
//! at once, and notifications.
use super::super::controls::*;
use super::super::{Form, OnboardingView, discover};
use crate::input::{Input, Submitted};
use crate::settings::widgets::switch_control;
use crate::theme::*;
use gpui::{AnyElement, Context, Focusable, FontWeight, Window, div, prelude::*, px};
use socode_core::inbox;
use std::collections::HashSet;

/// A field of a service's form: what `inbox::Service::connect` calls it, its
/// hint and what it starts with.
type FieldSpec = (&'static str, &'static str, &'static str);

/// A service with an own form; GitHub signs in through its CLI.
struct Spec {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    fields: &'static [FieldSpec],
    /// Where a token is made.
    token: &'static str,
}

const SERVICES: [Spec; 5] = [
    Spec {
        id: "gitlab",
        name: "GitLab",
        about: "Merge requests, also from your own server.",
        fields: &[
            ("url", "Server", "https://gitlab.com"),
            ("token", "Access token", ""),
        ],
        token: "https://gitlab.com/-/user_settings/personal_access_tokens",
    },
    Spec {
        id: "azuredevops",
        name: "Azure DevOps",
        about: "Pull requests and work items.",
        fields: &[
            ("url", "Organization URL", "https://dev.azure.com/"),
            ("token", "Access token", ""),
        ],
        token: "https://learn.microsoft.com/azure/devops/organizations/accounts/use-personal-access-tokens-to-authenticate",
    },
    Spec {
        id: "linear",
        name: "Linear",
        about: "Issues and sprints.",
        fields: &[("token", "API key", "")],
        token: "https://linear.app/settings/account/security",
    },
    Spec {
        id: "jira",
        name: "Jira",
        about: "Issues and sprints.",
        fields: &[
            ("url", "Site, such as acme.atlassian.net", ""),
            ("email", "Email", ""),
            ("token", "API token", ""),
        ],
        token: "https://id.atlassian.com/manage-profile/security/api-tokens",
    },
    Spec {
        id: "monday",
        name: "monday.com",
        about: "Boards and sprints.",
        fields: &[("token", "API token", "")],
        token: "https://developer.monday.com/api-reference/docs/authentication",
    },
];

impl OnboardingView {
    /// The ids and names of the services that are connected.
    pub(in crate::onboarding) fn connected_names(&self) -> Vec<(&'static str, &'static str)> {
        let github = matches!(self.github, Some(Some(Some(_)))).then_some(("github", "GitHub"));
        github
            .into_iter()
            .chain(
                (SERVICES.iter())
                    .filter(|s| self.connected.contains(s.id))
                    .map(|s| (s.id, s.name)),
            )
            .collect()
    }

    fn inbox_service(&self) -> Option<inbox::Service> {
        Some(inbox::Service {
            data_dir: self.data_dir.clone()?,
            cwd: self.home.clone(),
        })
    }

    /// Looks up which services are signed in to.
    pub(in crate::onboarding) fn refresh_connections(&mut self, cx: &mut Context<Self>) {
        self.look(
            discover::github,
            |this, github, _| this.github = Some(github),
            cx,
        );
        let Some(service) = self.inbox_service() else {
            return;
        };
        self.look(
            move || {
                (SERVICES.iter())
                    .map(|s| s.id)
                    .filter(|id| service.status(id).is_ok_and(|status| status.connected))
                    .collect::<HashSet<_>>()
            },
            |this, connected, _| this.connected = connected,
            cx,
        );
    }

    fn toggle_form(&mut self, spec: &'static Spec, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.form.as_ref().is_some_and(|f| f.service == spec.id);
        self.form = None;
        cx.notify();
        if open {
            return;
        }
        let mut submits = Vec::new();
        let fields: Vec<_> = (spec.fields.iter())
            .map(|&(key, hint, start)| {
                let input = cx.new(|cx| {
                    let mut input = Input::field(hint, hint, content(0.45), cx);
                    input.set_secret(key == "token");
                    if !start.is_empty() {
                        input.set_text(start.into(), cx);
                    }
                    input
                });
                submits.push(cx.subscribe(&input, |this, _, _: &Submitted, cx| this.connect(cx)));
                (key, input)
            })
            .collect();
        if let Some((_, first)) = fields.first() {
            window.focus(&first.focus_handle(cx), cx);
        }
        self.form = Some(Form {
            service: spec.id,
            fields,
            busy: false,
            error: None,
            _submits: submits,
        });
    }

    /// Signs in with what the open form holds, at once: the service says
    /// whether it takes the token.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let service = self.inbox_service();
        let Some(form) = &mut self.form else {
            return;
        };
        if form.busy {
            return;
        }
        let value = |key: &str| {
            (form.fields.iter())
                .find(|(field, _)| *field == key)
                .map(|(_, input)| input.read(cx).content.trim().to_owned())
                .unwrap_or_default()
        };
        let (url, email, token) = (value("url"), value("email"), value("token"));
        let empty = (form.fields.iter()).any(|(_, input)| input.read(cx).content.trim().is_empty());
        let (Some(service), false) = (service, empty) else {
            form.error = Some("Fill in every field first.".into());
            cx.notify();
            return;
        };
        form.busy = true;
        form.error = None;
        let id = form.service;
        self.look(
            move || service.connect(id, url, email, token),
            move |this, outcome, _| {
                let error = match outcome {
                    Ok(status) if status.connected => {
                        this.connected.insert(id);
                        None
                    }
                    Ok(_) => Some("It did not accept this token.".to_owned()),
                    Err(error) => Some(error),
                };
                match (&mut this.form, error) {
                    (Some(form), error @ Some(_)) if form.service == id => {
                        form.busy = false;
                        form.error = error;
                    }
                    (Some(form), None) if form.service == id => this.form = None,
                    _ => {}
                }
            },
            cx,
        );
        cx.notify();
    }

    fn form_area(&self, form: &Form, spec: &Spec, cx: &mut Context<Self>) -> AnyElement {
        let token = spec.token;
        div()
            .debug_selector(|| "onboard-form".into())
            .pl(px(58.))
            .pr(px(14.))
            .pt(px(2.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(form.fields.iter().map(|(_, input)| field(input, 34.)))
                    .child(
                        button("onboard-token", "Get a token", Look::Quiet, 34.)
                            .text_size(px(12.))
                            .child(icon("external-link", 13.))
                            .on_click(move |_, _, cx| cx.open_url(token)),
                    )
                    .child(
                        button(
                            "onboard-connect",
                            if form.busy {
                                "Connecting…"
                            } else {
                                "Connect"
                            },
                            Look::Primary,
                            34.,
                        )
                        .text_size(px(12.))
                        .when(form.busy, |d| d.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                    ),
            )
            .children(
                (form.error.clone()).map(|error| small(error).mt(px(8.)).text_color(warn_color())),
            )
            .into_any_element()
    }

    pub(in crate::onboarding) fn connections_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let row = |first: bool| {
            div()
                .min_h(px(58.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(14.))
                .when(!first, |d| d.border_t_1().border_color(line()))
        };
        let good = |text: String| small(text).flex_shrink_0().text_color(ok_color());
        let plain = |text: &'static str| small(text).flex_shrink_0();
        let mut services = card().child(
            row(true)
                .child(service_tile("github", 30.))
                .child(named("GitHub", "Pull requests, reviews and issues."))
                .child(match &self.github {
                    None => plain("Checking…"),
                    Some(None) => plain("Install GitHub CLI, then run gh auth login"),
                    Some(Some(None)) => plain("Run gh auth login in a terminal to sign in"),
                    Some(Some(Some(login))) if login.is_empty() => {
                        good("Signed in with GitHub CLI".into())
                    }
                    Some(Some(Some(login))) => {
                        good(format!("Signed in as {login} with GitHub CLI"))
                    }
                }),
        );
        for spec in &SERVICES {
            let form = self.form.as_ref().filter(|f| f.service == spec.id);
            let line = row(false)
                .child(service_tile(spec.id, 30.))
                .child(named(spec.name, spec.about));
            services = services.child(if self.connected.contains(spec.id) {
                line.child(good("Connected".into()))
            } else {
                line.child(
                    button(
                        format!("onboard-service-{}", spec.id),
                        if form.is_some() { "Cancel" } else { "Connect" },
                        Look::Filled,
                        30.,
                    )
                    .font_weight(FontWeight::MEDIUM)
                    .aria_label(format!("Connect {}", spec.name))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_form(spec, window, cx)),
                    ),
                )
            });
            if let Some(form) = form {
                services = services.child(self.form_area(form, spec, cx));
            }
        }
        let weak = cx.weak_entity();
        const TELL: &str = "Tell me when an agent finishes or needs me";
        let title = |text: &'static str| section(text).mt(px(26.)).mb(px(8.));
        div()
            .id("onboard-connections")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(36.))
            .pt(px(40.))
            .pb(px(28.))
            .child(heading(
                "Connections",
                "Connect the services you use. You can do this later in Settings.",
            ))
            .child(title("Issues and pull requests"))
            .child(services)
            .child(title("Notifications"))
            .child(
                card().child(
                    row(true)
                        .child(named(TELL, "macOS asks for your permission once."))
                        .child(switch_control(
                            "onboard-notifications",
                            "onboard-notifications".into(),
                            TELL,
                            self.draft.notifications,
                            false,
                            move |on, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.draft.notifications = on;
                                    cx.notify();
                                });
                            },
                        )),
                ),
            )
            .into_any_element()
    }
}
