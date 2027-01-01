//! The Plugins screen's dialogs. Nothing that runs code is installed,
//! turned on or given more access without one of these naming exactly what
//! it may do; the button approves the fingerprint of what is written there.

use gpui::{AnyElement, App, Context, FontWeight, Role, SharedString, Window, div, prelude::*, px};
use socode_core::plugins::socode_plugins::catalog::{Compatibility, Host, Risk, adds};

use super::parts::{
    Access, access, access_rows, adds_lines, day, manifest_access, name_of, publisher_of,
    release_risk,
};
use super::state::{self, Store};
use super::style::{Ink, Look, button, bytes, callout, glyph, level};
use super::{PluginsView, Sheet, offered};

const WIDTH: f32 = 500.;
const ADDS: usize = 8;

/// A dialog's text and its button.
pub(super) struct Parts {
    pub(super) title: String,
    pub(super) body: Vec<AnyElement>,
    /// Left of the buttons: what it costs.
    pub(super) note: String,
    /// "Close" when there is nothing to decide.
    pub(super) cancel: &'static str,
    pub(super) confirm: Option<AnyElement>,
}

impl Parts {
    pub(super) fn new(title: impl Into<String>, body: Vec<AnyElement>) -> Self {
        Self {
            title: title.into(),
            body,
            note: String::new(),
            cancel: "Cancel",
            confirm: None,
        }
    }
}

pub(super) fn muted(text: impl Into<SharedString>, ink: &Ink) -> AnyElement {
    div()
        .text_color(ink.muted)
        .child(text.into())
        .into_any_element()
}

fn label(text: &'static str, ink: &Ink) -> AnyElement {
    div()
        .mt(px(12.))
        .mb(px(4.))
        .text_color(ink.faint)
        .child(text)
        .into_any_element()
}

/// A risk level, then every line of access.
fn access_body(risk: Risk, lines: Vec<Access>, ink: &Ink) -> Vec<AnyElement> {
    let level = level(risk, ink);
    let mut body = vec![
        callout(
            level.color,
            level.icon,
            level.label,
            level.text,
            Vec::new(),
            ink,
        )
        .into_any_element(),
    ];
    if !lines.is_empty() {
        body.push(
            div()
                .mt(px(6.))
                .children(access_rows(lines, ink))
                .into_any_element(),
        );
    }
    body
}

/// What installing a plugin means: its access, drawn, and the version and
/// access fingerprint a yes approves. No release while that is loading, or
/// when none runs here; the body says which.
pub(crate) struct Offer {
    pub(crate) title: String,
    pub(crate) body: Vec<AnyElement>,
    pub(crate) note: String,
    pub(crate) release: Option<(String, String)>,
}

/// [`Offer`] of the newest version of `key` that runs here.
pub(crate) fn offer(key: &str, cx: &mut App) -> Offer {
    offer_with(key, None, &Ink::now(), cx)
}

fn offer_with(key: &str, version: Option<String>, ink: &Ink, cx: &mut App) -> Offer {
    state::open_entry(key, cx);
    let name = name_of(key, cx);
    let refused = |title: String, text: String| Offer {
        title,
        body: vec![muted(text, ink)],
        note: String::new(),
        release: None,
    };
    let install = format!("Install {name}?");
    let store = cx.global::<Store>();
    let Some(entry) = store.entries.get(key) else {
        let text = store
            .entry_errors
            .get(key)
            .cloned()
            .unwrap_or_else(|| "Loading what it may do…".into());
        return refused(install, text);
    };
    let release = match offered(entry, version.as_deref(), store) {
        Compatibility::Ok(release) => release,
        Compatibility::NeedsNewerSocode {
            fallback: Some(release),
            ..
        } => release,
        Compatibility::NeedsNewerSocode { needed, .. } => {
            return refused(install, format!("It needs SOCode {needed}."));
        }
        Compatibility::Killed { reason } => {
            return refused("SOCode stopped this plugin".into(), reason.to_owned());
        }
        Compatibility::NotForThisMac | Compatibility::NeedsPluginUpdate => {
            return refused(install, "Its author has no version that runs here.".into());
        }
    };
    let summary = store.summary(key);
    let mut body = access_body(
        release_risk(summary, release),
        access(&release.capabilities, ink),
        ink,
    );
    if !release.requires.is_empty() {
        body.push(
            div()
                .mt(px(8.))
                .child(format!(
                    "It works with these plugins, which you install yourself: {}",
                    release.requires.join(", ")
                ))
                .into_any_element(),
        );
    }
    // The catalog describes what the newest version adds.
    let newest = entry.releases.first().map(|r| &r.version) == Some(&release.version);
    let added = adds(&entry.contributions);
    if newest && !added.is_empty() {
        body.push(label("It adds", ink));
        body.extend(adds_lines(&added, ADDS, ink));
    }
    let size = release.size.or(summary.map(|s| s.size));
    Offer {
        title: if newest {
            install
        } else {
            format!("Install {name} {}?", release.version)
        },
        body,
        note: size.map_or_else(String::new, |s| format!("{} download", bytes(s.download))),
        release: Some((release.version.clone(), release.fingerprint.clone())),
    }
}

impl PluginsView {
    /// The open dialog over the whole window.
    pub(super) fn sheet_layer(
        &mut self,
        ink: &Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = (cx.try_global::<Store>())
            .and_then(|s| s.review.as_ref())
            .map(|r| (r.key.clone(), r.version.clone(), r.lines.clone()));
        let (key, parts) = match (review, self.sheet.clone()) {
            (Some((key, version, lines)), _) => {
                let parts = self.review_sheet(&key, &version, lines, ink, cx);
                (key, parts)
            }
            (None, Some(sheet)) => {
                let key = match &sheet {
                    Sheet::Install { key, .. }
                    | Sheet::TurnOn(key)
                    | Sheet::Access(key)
                    | Sheet::Versions(key)
                    | Sheet::Logs(key)
                    | Sheet::Uninstall(key)
                    | Sheet::Rate(key)
                    | Sheet::Report(key, _) => key.clone(),
                    Sheet::DeleteAccount => String::new(),
                };
                let parts = match sheet {
                    Sheet::Install { version, .. } => self.install_sheet(&key, version, ink, cx),
                    Sheet::TurnOn(_) => self.turn_on_sheet(&key, ink, cx),
                    Sheet::Access(_) => self.access_sheet(&key, ink, cx),
                    Sheet::Versions(_) => self.versions_sheet(&key, ink, cx),
                    Sheet::Logs(_) => self.logs_sheet(&key, ink, cx),
                    Sheet::Uninstall(_) => self.uninstall_sheet(&key, ink, cx),
                    Sheet::Rate(_) => self.rate_sheet(&key, ink, cx),
                    Sheet::Report(_, id) => self.report_sheet(&key, id, ink, cx),
                    Sheet::DeleteAccount => self.delete_account_sheet(ink, cx),
                };
                (key, parts)
            }
            (None, None) => return None,
        };
        // A review arrives by itself, after its download.
        // A field in the dialog keeps the focus.
        if !self.sheet_focus.contains_focused(window, cx) {
            window.focus(&self.sheet_focus, cx);
        }
        let height = f32::from(window.viewport_size().height);
        let card = div()
            .id("plugin-sheet")
            .debug_selector(|| "plugin-sheet".into())
            .role(Role::Dialog)
            .aria_label(parts.title.clone())
            .track_focus(&self.sheet_focus)
            // The window binds Escape to this action.
            .on_action(
                cx.listener(|this, _: &crate::shell::DismissMenu, window, cx| {
                    cx.stop_propagation();
                    this.close_sheet(window, cx);
                }),
            )
            .occlude()
            .w(px(WIDTH))
            .max_w_full()
            .max_h(px((height - 60.).max(200.)))
            .flex()
            .flex_col()
            .rounded(px(18.))
            .border_1()
            .border_color(ink.edge)
            .bg(ink.card)
            .shadow_xl()
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(ink.text)
            .child(
                div()
                    .px(px(24.))
                    .pt(px(24.))
                    .pb(px(16.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(16.))
                    .map(|d| match key.is_empty() {
                        true => d.child(glyph("inbox-github", 32., ink.muted)),
                        false => d.child(self.icon(&key, 44., ink, cx)),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(parts.title),
                            )
                            .when(!key.is_empty(), |d| d.child(publisher_of(&key, ink, cx))),
                    ),
            )
            .child(
                div()
                    .id("plugin-sheet-body")
                    .min_h_0()
                    .px(px(24.))
                    .pb(px(18.))
                    .overflow_y_scroll()
                    .children(parts.body),
            )
            .child(
                div()
                    .px(px(24.))
                    .py(px(14.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(ink.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(ink.muted)
                            .child(parts.note),
                    )
                    .child(
                        button(
                            "plugin-sheet-cancel",
                            parts.cancel,
                            Look::Plain,
                            false,
                            true,
                            ink,
                        )
                        .debug_selector(|| "plugin-sheet-cancel".into())
                        .on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx))),
                    )
                    .children(parts.confirm),
            );
        let layer = div()
            .absolute()
            .inset_0()
            .child(crate::modal::scrim("plugin-sheet-scrim"))
            .child(
                div()
                    .id("plugin-sheet-outside")
                    .absolute()
                    .inset_0()
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx)))
                    .child(crate::modal::enter(
                        "plugin-sheet-enter",
                        div()
                            .id("plugin-sheet-hold")
                            .max_w_full()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(card),
                    )),
            );
        Some(crate::modal::window_overlay(window, layer).into_any_element())
    }

    fn install_sheet(
        &mut self,
        key: &str,
        version: Option<String>,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Parts {
        let offer = offer_with(key, version, ink, cx);
        let confirm = offer.release.map(|(version, fingerprint)| {
            let key = key.to_owned();
            button(
                "plugin-sheet-install",
                "Install",
                Look::Primary,
                false,
                true,
                ink,
            )
            .debug_selector(|| "plugin-sheet-confirm".into())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_sheet(window, cx);
                state::install(
                    key.clone(),
                    Some(version.clone()),
                    Some(fingerprint.clone()),
                    false,
                    cx,
                );
            }))
            .into_any_element()
        });
        Parts {
            note: offer.note,
            confirm,
            ..Parts::new(offer.title, offer.body)
        }
    }

    fn review_sheet(
        &mut self,
        key: &str,
        version: &str,
        lines: Vec<String>,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> Parts {
        let lines = lines
            .into_iter()
            .map(|title| Access {
                title,
                note: String::new(),
                color: ink.amber,
            })
            .collect();
        let body = vec![
            div()
                .child("This version asks for access you have not approved yet.")
                .into_any_element(),
            div().children(access_rows(lines, ink)).into_any_element(),
            muted("What you approved before stays the same.", ink),
        ];
        Parts {
            confirm: Some(
                button(
                    "plugin-sheet-allow",
                    "Allow and update",
                    Look::Primary,
                    false,
                    true,
                    ink,
                )
                .debug_selector(|| "plugin-sheet-confirm".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    state::allow_review(cx);
                    this.close_sheet(window, cx);
                }))
                .into_any_element(),
            ),
            ..Parts::new(format!("Update {} to {version}?", name_of(key, cx)), body)
        }
    }

    /// The access of what is installed, from its manifest.
    fn installed_access(&self, key: &str, ink: &Ink, cx: &App) -> Vec<AnyElement> {
        let Some(manifest) = state::installed(key, cx).and_then(|p| p.manifest()) else {
            return vec![muted("It is not installed any more.", ink)];
        };
        let mut body = access_body(Risk::of(manifest), manifest_access(manifest, ink), ink);
        let contributes = serde_json::to_value(&manifest.contributes).unwrap_or_default();
        let added = adds(&contributes);
        if !added.is_empty() {
            body.push(label("It adds", ink));
            body.extend(adds_lines(&added, ADDS, ink));
        }
        body
    }

    fn turn_on_sheet(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        let body = self.installed_access(key, ink, cx);
        let title = format!("Turn on {}?", name_of(key, cx));
        let fingerprint = state::installed(key, cx)
            .and_then(|p| p.fingerprint())
            .map(str::to_owned);
        let key = key.to_owned();
        Parts {
            confirm: fingerprint.map(|fingerprint| {
                button(
                    "plugin-sheet-turn-on",
                    "Allow and turn on",
                    Look::Primary,
                    false,
                    true,
                    ink,
                )
                .debug_selector(|| "plugin-sheet-confirm".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    crate::plugins::approve(key.clone(), fingerprint.clone(), cx);
                    this.close_sheet(window, cx);
                }))
                .into_any_element()
            }),
            ..Parts::new(title, body)
        }
    }

    fn access_sheet(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        Parts {
            cancel: "Close",
            ..Parts::new(
                format!("What {} may do", name_of(key, cx)),
                self.installed_access(key, ink, cx),
            )
        }
    }

    fn versions_sheet(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        state::open_entry(key, cx);
        let have = state::installed(key, cx)
            .and_then(|p| p.manifest())
            .map(|m| m.version.clone());
        let store = cx.global::<Store>();
        let Some(entry) = store.entries.get(key).cloned() else {
            return Parts::new("Install another version", vec![muted("Loading…", ink)]);
        };
        let host = Host::current();
        let ink = *ink;
        let body = entry
            .releases
            .iter()
            .enumerate()
            .map(|(ix, release)| {
                let here = have.as_deref() == Some(release.version.as_str());
                let stopped = store.stopped_release(key, &release.content_hash).is_some();
                let runs = host.can_run(release);
                let state = if here {
                    "Installed".to_owned()
                } else if stopped {
                    "Stopped by SOCode".into()
                } else if !release.runs_on(&host.version) {
                    format!("Needs SOCode {}", release.minimum_socode)
                } else if !runs {
                    "Does not run here".into()
                } else if ix == 0 {
                    "Newest".into()
                } else {
                    String::new()
                };
                let enabled = !here && !stopped && runs;
                let (key, version) = (key.to_owned(), release.version.clone());
                div()
                    .id(SharedString::from(format!("plugin-version-{version}")))
                    .role(Role::Button)
                    .aria_label(format!("Version {version}"))
                    .py(px(10.))
                    .px(px(8.))
                    .mx(px(-8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(8.))
                    .when(!enabled, |d| d.text_color(ink.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(version.clone()))
                            .child(
                                div()
                                    .text_color(ink.muted)
                                    .child(day(&release.published_at)),
                            ),
                    )
                    .child(div().text_color(ink.muted).child(state))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(ink.text.opacity(0.06)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_sheet(window, cx);
                                this.install(key.clone(), Some(version.clone()), window, cx);
                            }))
                    })
                    .into_any_element()
            })
            .collect();
        Parts::new("Install another version", body)
    }

    fn logs_sheet(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        let lines = crate::plugin_workers::log(key, cx);
        let failure = (cx.try_global::<crate::plugin_workers::Workers>())
            .and_then(|w| w.failures.get(key).cloned());
        let mut body = Vec::new();
        if let Some(failure) = failure {
            body.push(
                div()
                    .mb(px(8.))
                    .text_color(ink.red)
                    .child(failure)
                    .into_any_element(),
            );
        }
        if lines.is_empty() {
            body.push(muted("It has written nothing since it started.", ink));
        } else {
            body.push(
                div()
                    .font_family(crate::fonts::mono())
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(ink.muted)
                    .children(lines.into_iter().map(|line| div().child(line)))
                    .into_any_element(),
            );
        }
        Parts {
            cancel: "Close",
            ..Parts::new(format!("{} logs", name_of(key, cx)), body)
        }
    }

    fn uninstall_sheet(&mut self, key: &str, ink: &Ink, cx: &mut Context<Self>) -> Parts {
        let name = name_of(key, cx);
        let body = vec![
            div()
                .flex()
                .gap(px(10.))
                .child(glyph("trash", 16., ink.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child("Its files, settings and saved secrets are removed from this Mac. You can install it again at any time."),
                )
                .into_any_element(),
        ];
        let (key, title) = (key.to_owned(), format!("Uninstall {name}?"));
        Parts {
            confirm: Some(
                button(
                    "plugin-sheet-uninstall",
                    "Uninstall",
                    Look::Danger,
                    false,
                    true,
                    ink,
                )
                .debug_selector(|| "plugin-sheet-confirm".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    crate::plugins::uninstall(key.clone(), cx);
                    this.close_sheet(window, cx);
                    this.toast(format!("{name} is uninstalled"), None, cx);
                }))
                .into_any_element(),
            ),
            ..Parts::new(title, body)
        }
    }
}
