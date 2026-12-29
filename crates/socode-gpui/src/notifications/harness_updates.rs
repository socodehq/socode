//! Native counterpart of HarnessUpdateNotice.tsx. The footer shows a small
//! chip while updates wait; its menu lists them (`shell/harness_footer.rs`).
//! A Claude Code update also asks with a card in the notification stack.
use crate::{
    app_update::{card_frame, primary_button, quiet_button},
    theme::*,
};
use gpui::{
    Context, EventEmitter, FontWeight, Hsla, Render, Role, Window, div, prelude::*, px, rgb,
};
use socode_core::{
    harness_updates::{self, Update},
    provider::Kind,
};
use std::collections::HashMap;

pub(crate) const MODELS_HINT: &str = "New models often need the latest version.";
pub(crate) const MODELS_REFRESHED: &str = "Model picker refreshed with the new version’s models.";

pub(crate) enum HarnessUpdatesEvent {
    Changed,
    Updated(Kind),
}
#[derive(Clone)]
enum RowState {
    Updating,
    Updated(String),
    Failed(String),
}
pub(crate) struct HarnessUpdates {
    updates: Vec<Update>,
    rows: HashMap<Kind, RowState>,
    checking: bool,
    generation: u64,
    /// The card was closed; the footer keeps the update.
    put_off: bool,
}
impl EventEmitter<HarnessUpdatesEvent> for HarnessUpdates {}
impl HarnessUpdates {
    pub(crate) fn new(check: bool, hidden: Vec<String>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::with_updates(Vec::new());
        if check && harness_updates::claim_launch_check() {
            this.check_now(hidden, cx);
        }
        this
    }
    fn with_updates(updates: Vec<Update>) -> Self {
        Self {
            updates,
            rows: HashMap::new(),
            checking: false,
            generation: 0,
            put_off: false,
        }
    }
    pub(crate) fn is_visible(&self) -> bool {
        !self.updates.is_empty()
    }
    fn busy(&self) -> bool {
        self.rows.values().any(|s| matches!(s, RowState::Updating))
    }
    /// Explicit refresh is permitted after the launch claim or a dismissal.
    pub(crate) fn check_now(&mut self, hidden: Vec<String>, cx: &mut Context<Self>) {
        if self.checking || self.busy() {
            return;
        }
        self.checking = true;
        self.generation += 1;
        let generation = self.generation;
        let work = cx
            .background_executor()
            .spawn(async move { harness_updates::find_updates(&hidden) });
        cx.spawn(async move |this, cx| {
            let updates = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.checking = false;
                this.updates = updates;
                this.rows.clear();
                this.put_off = false;
                cx.emit(HarnessUpdatesEvent::Changed);
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.generation += 1;
        self.checking = false;
        self.updates.clear();
        self.rows.clear();
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }
    fn start(&mut self, targets: Vec<Update>, cx: &mut Context<Self>) {
        for update in targets {
            let kind = update.harness;
            if matches!(
                self.rows.get(&kind),
                Some(RowState::Updating | RowState::Updated(_))
            ) {
                continue;
            }
            self.rows.insert(kind, RowState::Updating);
            // A check still running would forget this update when it returns.
            self.generation += 1;
            self.checking = false;
            // An update started from the footer reports in the card too.
            self.put_off &= kind != Kind::Claude;
            let work = cx
                .background_executor()
                .spawn(async move { harness_updates::run_update(&update) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let state = match result {
                        Ok(version) => {
                            cx.emit(HarnessUpdatesEvent::Updated(kind));
                            RowState::Updated(version)
                        }
                        Err(error) => {
                            log::warn!("{} update failed: {error}", kind.label());
                            RowState::Failed(error)
                        }
                    };
                    this.rows.insert(kind, state);
                    cx.emit(HarnessUpdatesEvent::Changed);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }
}
/// One harness row as the footer's menu and the card show it.
pub(crate) enum RowView {
    Pending,
    Updating,
    Updated(String),
    Failed(String),
}
impl HarnessUpdates {
    pub(crate) fn rows(&self) -> Vec<(Update, RowView)> {
        self.updates
            .iter()
            .map(|u| {
                let view = match self.rows.get(&u.harness) {
                    None => RowView::Pending,
                    Some(RowState::Updating) => RowView::Updating,
                    Some(RowState::Updated(v)) => RowView::Updated(v.clone()),
                    Some(RowState::Failed(e)) => RowView::Failed(e.clone()),
                };
                (u.clone(), view)
            })
            .collect()
    }
    pub(crate) fn is_busy(&self) -> bool {
        self.busy()
    }
    fn pending(&self) -> Vec<Update> {
        self.updates
            .iter()
            .filter(|u| {
                !matches!(
                    self.rows.get(&u.harness),
                    Some(RowState::Updating | RowState::Updated(_))
                )
            })
            .cloned()
            .collect()
    }
    pub(crate) fn pending_count(&self) -> usize {
        self.pending().len()
    }
    /// Starts one harness's update, by its id.
    pub(crate) fn update_one(&mut self, id: &str, cx: &mut Context<Self>) {
        let targets: Vec<Update> = self
            .pending()
            .into_iter()
            .filter(|u| u.harness.id() == id)
            .collect();
        self.start(targets, cx);
    }
    pub(crate) fn update_all(&mut self, cx: &mut Context<Self>) {
        let targets = self.pending();
        self.start(targets, cx);
    }
}

impl HarnessUpdates {
    fn card(&self) -> Option<(Update, RowView)> {
        if self.put_off {
            return None;
        }
        (self.rows().into_iter()).find(|(update, _)| update.harness == Kind::Claude)
    }
    pub(crate) fn card_visible(&self) -> bool {
        self.card().is_some()
    }
    /// What the card says went wrong, while it shows.
    pub(crate) fn card_error(&self) -> Option<String> {
        match self.card()?.1 {
            RowView::Failed(error) => Some(error),
            _ => None,
        }
    }
    fn put_off(&mut self, cx: &mut Context<Self>) {
        self.put_off = true;
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }
}

impl Render for HarnessUpdates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((update, row)) = self.card() else {
            return div().into_any_element();
        };
        let name = update.harness.label();
        let (glyph, title) = match &row {
            RowView::Pending => ("sparkles", format!("{name} update available")),
            RowView::Updating => ("refresh-cw", format!("Updating {name}…")),
            RowView::Updated(version) => ("check-circle", format!("{name} updated to {version}")),
            RowView::Failed(_) => ("alert-circle", format!("{name} update failed")),
        };
        let failed = matches!(row, RowView::Failed(_));
        let tint: Hsla = if failed {
            rgb(0xf43f5e).into()
        } else {
            accent_color()
        };
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon(glyph, 16.).text_color(tint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .when(matches!(row, RowView::Updated(_)) || failed, |d| {
                d.child(
                    icon_button("claude-update-close", "Dismiss", "close")
                        .debug_selector(|| "claude-update-close".into())
                        .on_click(cx.listener(|this, _, _, cx| this.put_off(cx))),
                )
            });
        let line = |text: String, alpha: f32| {
            div()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(content(alpha))
                .child(text)
        };
        let buttons =
            |accept: &'static str, cx: &mut Context<Self>| {
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .when(!failed, |d| {
                        d.child(
                            quiet_button("claude-update-later", "Later")
                                .on_click(cx.listener(|this, _, _, cx| this.put_off(cx))),
                        )
                    })
                    .child(primary_button("claude-update-accept", accept).on_click(
                        cx.listener(|this, _, _, cx| this.update_one(Kind::Claude.id(), cx)),
                    ))
            };
        let body = div()
            .px(px(14.))
            .py_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(header);
        let body = match row {
            RowView::Pending => body
                .child(line(
                    format!("{} → {}", update.installed, update.latest),
                    0.8,
                ))
                .child(line(MODELS_HINT.into(), 0.6))
                .child(buttons("Update", cx)),
            RowView::Updating => body,
            RowView::Updated(_) => body.child(line(MODELS_REFRESHED.into(), 0.7)),
            RowView::Failed(error) => body.child(line(error, 0.8)).child(buttons("Retry", cx)),
        };
        card_frame(tint)
            .id("claude-update")
            .debug_selector(|| "claude-update".into())
            .role(if failed { Role::Alert } else { Role::Status })
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, TestAppContext};

    fn waiting(kinds: &[Kind], cx: &mut TestAppContext) -> Entity<HarnessUpdates> {
        let updates = kinds
            .iter()
            .map(|harness| Update {
                harness: *harness,
                installed: "2.1.352".into(),
                latest: "2.1.358".into(),
            })
            .collect();
        cx.new(|_| HarnessUpdates::with_updates(updates))
    }

    #[gpui::test]
    fn later_leaves_a_claude_update_in_the_footer(cx: &mut TestAppContext) {
        let harness = waiting(&[Kind::Claude], cx);
        harness.update(cx, |this, cx| {
            assert!(this.card_visible());
            this.put_off(cx);
            assert!(!this.card_visible());
            assert!(this.is_visible());
        });
    }

    #[gpui::test]
    fn other_harnesses_have_no_card(cx: &mut TestAppContext) {
        let harness = waiting(&[Kind::Codex], cx);
        harness.read_with(cx, |this, _| {
            assert!(this.is_visible());
            assert!(!this.card_visible());
        });
    }

    #[gpui::test]
    fn a_failed_update_keeps_the_card(cx: &mut TestAppContext) {
        let harness = waiting(&[Kind::Claude], cx);
        harness.update(cx, |this, _| {
            assert_eq!(this.card_error(), None);
            this.rows
                .insert(Kind::Claude, RowState::Failed("Offline.".into()));
            assert!(this.card_visible());
            assert_eq!(this.card_error().as_deref(), Some("Offline."));
        });
    }
}
