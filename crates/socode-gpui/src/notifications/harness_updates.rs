//! Native counterpart of HarnessUpdateNotice.tsx. The footer shows a small
//! chip while updates wait; its menu lists them (`shell/harness_footer.rs`).
//! One card in the notification stack also asks about each of them.
use crate::{
    app_update::{card_frame, primary_button, quiet_button},
    theme::*,
};
use gpui::{
    AnyElement, Context, Div, EventEmitter, FontWeight, Hsla, Render, Role, SharedString, Window,
    div, prelude::*, px, rgb,
};
use socode_core::{
    harness_updates::{self, Update},
    provider::Kind,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) const MODELS_HINT: &str = "New models often need the latest version.";
pub(crate) const MODELS_REFRESHED: &str = "Model picker refreshed with the new version’s models.";
pub(crate) const NO_NEWER: &str = "No newer version for this install";

type Updater = fn(&Update) -> Result<Option<String>, String>;

pub(crate) enum HarnessUpdatesEvent {
    Changed,
    Updated(Kind),
    /// The updater could not deliver this version to the install.
    Unavailable(Kind, String),
}
enum RowState {
    Updating,
    Updated(String),
    Unavailable,
    Failed(String),
}
pub(crate) struct HarnessUpdates {
    updates: Vec<Update>,
    rows: HashMap<Kind, RowState>,
    checking: bool,
    generation: u64,
    /// Closed in the card; the footer keeps these updates.
    put_off: HashSet<Kind>,
    /// By harness id, the version not to offer again.
    unavailable: BTreeMap<String, String>,
    updater: Updater,
}
impl EventEmitter<HarnessUpdatesEvent> for HarnessUpdates {}
impl HarnessUpdates {
    pub(crate) fn new(
        check: bool,
        hidden: Vec<String>,
        unavailable: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::idle(unavailable);
        // Tests must not see the agents of the machine they run on.
        if check && !cfg!(test) && harness_updates::claim_launch_check() {
            this.check_now(hidden, cx);
        }
        this
    }
    fn idle(unavailable: BTreeMap<String, String>) -> Self {
        Self {
            updates: Vec::new(),
            rows: HashMap::new(),
            checking: false,
            generation: 0,
            put_off: HashSet::new(),
            unavailable,
            updater: harness_updates::run_update,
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
            let _ = this.update(cx, |this, cx| this.finish_check(generation, updates, cx));
        })
        .detach();
    }
    fn finish_check(&mut self, generation: u64, mut updates: Vec<Update>, cx: &mut Context<Self>) {
        if self.generation != generation {
            return;
        }
        updates.retain(|u| self.unavailable.get(u.harness.id()) != Some(&u.latest));
        self.checking = false;
        self.updates = updates;
        self.rows.clear();
        self.put_off.clear();
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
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
    #[cfg(test)]
    pub(crate) fn set_updates(&mut self, updates: Vec<Update>, cx: &mut Context<Self>) {
        self.generation += 1;
        self.checking = false;
        self.updates = updates;
        self.rows.clear();
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }
    fn start(&mut self, targets: Vec<Update>, cx: &mut Context<Self>) {
        for update in targets {
            let kind = update.harness;
            if !self.waits(kind) {
                continue;
            }
            self.rows.insert(kind, RowState::Updating);
            // A check still running would forget this update when it returns.
            self.generation += 1;
            self.checking = false;
            // An update started from the footer reports in the card too.
            self.put_off.remove(&kind);
            let updater = self.updater;
            let latest = update.latest.clone();
            let work = cx
                .background_executor()
                .spawn(async move { updater(&update) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let state = match result {
                        Ok(Some(version)) => {
                            cx.emit(HarnessUpdatesEvent::Updated(kind));
                            RowState::Updated(version)
                        }
                        Ok(None) => {
                            this.unavailable.insert(kind.id().into(), latest.clone());
                            cx.emit(HarnessUpdatesEvent::Unavailable(kind, latest));
                            RowState::Unavailable
                        }
                        Err(error) => {
                            log::warn!("{} update failed: {error}", kind.label());
                            RowState::Failed(error)
                        }
                    };
                    this.rows.insert(kind, state);
                    // A card closed meanwhile comes back with the result.
                    this.put_off.remove(&kind);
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
    Unavailable,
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
                    Some(RowState::Unavailable) => RowView::Unavailable,
                    Some(RowState::Failed(e)) => RowView::Failed(e.clone()),
                };
                (u.clone(), view)
            })
            .collect()
    }
    pub(crate) fn is_busy(&self) -> bool {
        self.busy()
    }
    fn waits(&self, kind: Kind) -> bool {
        matches!(self.rows.get(&kind), None | Some(RowState::Failed(_)))
    }
    fn pending(&self) -> Vec<Update> {
        self.updates
            .iter()
            .filter(|u| self.waits(u.harness))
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
    fn card_rows(&self) -> Vec<(Update, RowView)> {
        let mut rows = self.rows();
        rows.retain(|(update, _)| !self.put_off.contains(&update.harness));
        rows
    }
    pub(crate) fn card_visible(&self) -> bool {
        !self.card_rows().is_empty()
    }
    /// What the card says went wrong, one per harness.
    pub(crate) fn card_errors(&self) -> Vec<String> {
        (self.card_rows().into_iter())
            .filter_map(|(update, row)| match row {
                RowView::Failed(error) => Some(format!("{}: {error}", update.harness.label())),
                _ => None,
            })
            .collect()
    }
    fn put_off(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.put_off.insert(kind);
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }
}

fn header(glyph: &'static str, tint: Hsla, title: String) -> Div {
    div()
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
}

fn line(text: impl Into<SharedString>, alpha: f32) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(content(alpha))
        .child(text.into())
}

fn later(kind: Kind, cx: &mut Context<HarnessUpdates>) -> impl IntoElement + use<> {
    quiet_button(format!("harness-update-{}-later", kind.id()), "Later")
        .on_click(cx.listener(move |this, _, _, cx| this.put_off(kind, cx)))
}

fn accept(
    kind: Kind,
    label: &'static str,
    cx: &mut Context<HarnessUpdates>,
) -> impl IntoElement + use<> {
    primary_button(format!("harness-update-{}-accept", kind.id()), label)
        .on_click(cx.listener(move |this, _, _, cx| this.update_one(kind.id(), cx)))
}

fn close(kind: Kind, cx: &mut Context<HarnessUpdates>) -> impl IntoElement + use<> {
    let id = SharedString::from(format!("harness-update-{}-close", kind.id()));
    icon_button("harness-update-close", "Dismiss", "close")
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .on_click(cx.listener(move |this, _, _, cx| this.put_off(kind, cx)))
}

/// What an update may be held up by.
fn waits_for(kind: Kind) -> Option<&'static str> {
    (kind == Kind::Hermes).then_some("Waits for running turns to finish")
}

/// The card for a single harness.
fn single(update: Update, row: RowView, tint: Hsla, cx: &mut Context<HarnessUpdates>) -> Div {
    let kind = update.harness;
    let name = kind.label();
    let (glyph, title) = match &row {
        RowView::Pending => ("sparkles", format!("{name} update available")),
        RowView::Updating => ("refresh-cw", format!("Updating {name}…")),
        RowView::Updated(version) => ("check-circle", format!("{name} updated to {version}")),
        RowView::Unavailable => ("check-circle", format!("No newer {name} for this install")),
        RowView::Failed(_) => ("alert-circle", format!("{name} update failed")),
    };
    let header = header(glyph, tint, title);
    let buttons = div()
        .pt(px(4.))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(6.));
    let body = div().flex().flex_col().gap_2();
    match row {
        RowView::Pending => body
            .child(header)
            .child(line(versions(&update), 0.8))
            .child(line(MODELS_HINT, 0.6))
            .child(
                buttons
                    .child(later(kind, cx))
                    .child(accept(kind, "Update", cx)),
            ),
        RowView::Updating => body.child(header.child(close(kind, cx))).children(
            waits_for(kind).map(|note| line(format!("{note}, up to half an hour."), 0.6)),
        ),
        RowView::Updated(_) => body
            .child(header.child(close(kind, cx)))
            .child(line(MODELS_REFRESHED, 0.7)),
        RowView::Unavailable => body.child(header.child(close(kind, cx))).child(line(
            format!(
                "Its updater kept {}. {} will not be offered again.",
                update.installed, update.latest
            ),
            0.7,
        )),
        RowView::Failed(error) => body
            .child(header.child(close(kind, cx)))
            .child(line(error, 1.).text_color(error_text()))
            .child(buttons.child(accept(kind, "Retry", cx))),
    }
}

/// The glyph and title over several harnesses.
fn summary(rows: &[(Update, RowView)]) -> (&'static str, String) {
    let count = |test: fn(&RowView) -> bool| rows.iter().filter(|(_, row)| test(row)).count();
    let pending = count(|row| matches!(row, RowView::Pending));
    let failed = count(|row| matches!(row, RowView::Failed(_)));
    let updating = count(|row| matches!(row, RowView::Updating));
    let updated = count(|row| matches!(row, RowView::Updated(_)));
    let s = |n: usize| if n == 1 { "" } else { "s" };
    match (pending, failed, updating) {
        (0, 0, 0) if updated > 0 => ("check-circle", "Agents updated".into()),
        (0, 0, 0) => ("check-circle", "No newer agent versions".into()),
        (0, 0, n) => ("refresh-cw", format!("Updating {n} agent{}…", s(n))),
        (0, n, _) => ("alert-circle", format!("{n} agent update{} failed", s(n))),
        (n, 0, _) => ("sparkles", format!("{n} agent update{} available", s(n))),
        (n, failed, _) => (
            "alert-circle",
            format!("{n} agent update{} available, {failed} failed", s(n)),
        ),
    }
}

/// The card for several harnesses, one compact row each.
fn several(rows: Vec<(Update, RowView)>, tint: Hsla, cx: &mut Context<HarnessUpdates>) -> Div {
    let (glyph, title) = summary(&rows);
    let hint = if (rows.iter()).any(|(_, row)| matches!(row, RowView::Updated(_))) {
        MODELS_REFRESHED
    } else {
        MODELS_HINT
    };
    let rows: Vec<AnyElement> = (rows.into_iter())
        .map(|(update, row)| {
            let kind = update.harness;
            let controls = div().flex().flex_shrink_0().items_center().gap(px(6.));
            let failed = matches!(row, RowView::Failed(_));
            let (detail, controls) = match row {
                RowView::Pending => (
                    versions(&update),
                    controls
                        .child(later(kind, cx))
                        .child(accept(kind, "Update", cx)),
                ),
                RowView::Updating => (
                    match waits_for(kind) {
                        Some(note) => format!("Updating… {note}."),
                        None => "Updating…".into(),
                    },
                    controls.child(close(kind, cx)),
                ),
                RowView::Updated(version) => (
                    format!("Updated to {version}"),
                    controls.child(close(kind, cx)),
                ),
                RowView::Unavailable => (NO_NEWER.into(), controls.child(close(kind, cx))),
                RowView::Failed(error) => (
                    error,
                    controls
                        .child(close(kind, cx))
                        .child(accept(kind, "Retry", cx)),
                ),
            };
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(provider_icon(kind.id(), 16.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            line(kind.label(), 1.)
                                .font_weight(FontWeight::MEDIUM)
                                .truncate(),
                        )
                        .child(line(detail, 0.6).when(failed, |d| d.text_color(error_text()))),
                )
                .child(controls)
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(header(glyph, tint, title))
        .child(
            div()
                .id("harness-update-rows")
                .max_h(px(320.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(rows),
        )
        .child(line(hint, 0.6))
}

fn versions(update: &Update) -> String {
    format!("{} → {}", update.installed, update.latest)
}

impl Render for HarnessUpdates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = self.card_rows();
        let failed = (rows.iter()).any(|(_, row)| matches!(row, RowView::Failed(_)));
        let tint: Hsla = if failed {
            rgb(0xf43f5e).into()
        } else {
            accent_color()
        };
        let body = match rows.len() {
            0 => return div().into_any_element(),
            1 => {
                let (update, row) = rows.remove(0);
                single(update, row, tint, cx)
            }
            _ => several(rows, tint, cx),
        };
        card_frame(tint)
            .id("harness-updates")
            .debug_selector(|| "harness-updates".into())
            .role(if failed { Role::Alert } else { Role::Status })
            .child(body.px(px(14.)).py_3())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, TestAppContext};
    use std::{cell::RefCell, rc::Rc};

    const SEVERAL: [Kind; 3] = [Kind::Codex, Kind::Claude, Kind::Pi];

    fn offer(harness: Kind) -> Update {
        Update {
            harness,
            installed: "2.1.352".into(),
            latest: "2.1.358".into(),
        }
    }

    fn fails(_: &Update) -> Result<Option<String>, String> {
        Err("Offline.".into())
    }
    fn succeeds(update: &Update) -> Result<Option<String>, String> {
        Ok(Some(update.latest.clone()))
    }
    fn keeps_the_version(_: &Update) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// Never with the real updater.
    fn waiting(kinds: &[Kind], cx: &mut TestAppContext) -> Entity<HarnessUpdates> {
        cx.new(|_| HarnessUpdates {
            updates: kinds.iter().map(|kind| offer(*kind)).collect(),
            updater: fails,
            ..HarnessUpdates::idle(BTreeMap::new())
        })
    }

    fn kinds(rows: Vec<(Update, RowView)>) -> Vec<Kind> {
        rows.into_iter().map(|(update, _)| update.harness).collect()
    }

    fn pending(this: &HarnessUpdates) -> Vec<Kind> {
        let mut rows = this.card_rows();
        rows.retain(|(_, row)| matches!(row, RowView::Pending));
        kinds(rows)
    }

    #[gpui::test]
    fn later_leaves_a_claude_update_in_the_footer(cx: &mut TestAppContext) {
        let harness = waiting(&[Kind::Claude], cx);
        harness.update(cx, |this, cx| {
            assert!(this.card_visible());
            this.put_off(Kind::Claude, cx);
            assert!(!this.card_visible());
            assert!(this.is_visible());
        });
    }

    #[gpui::test]
    fn every_harness_has_a_card(cx: &mut TestAppContext) {
        for kind in Kind::ALL {
            let harness = waiting(&[kind], cx);
            harness.read_with(cx, |this, _| assert!(this.card_visible(), "{kind:?}"));
        }
        let harness = waiting(&SEVERAL, cx);
        harness.read_with(cx, |this, _| assert_eq!(kinds(this.card_rows()), SEVERAL));
    }

    #[gpui::test]
    fn later_puts_off_one_harness(cx: &mut TestAppContext) {
        let harness = waiting(&SEVERAL, cx);
        harness.update(cx, |this, cx| {
            this.put_off(Kind::Claude, cx);
            assert_eq!(kinds(this.card_rows()), [Kind::Codex, Kind::Pi]);
            this.put_off(Kind::Codex, cx);
            this.put_off(Kind::Pi, cx);
            assert!(!this.card_visible());
            assert!(this.is_visible());
            assert_eq!(kinds(this.rows()), SEVERAL);
        });
    }

    #[gpui::test]
    fn a_failed_update_keeps_the_card(cx: &mut TestAppContext) {
        let harness = waiting(&SEVERAL, cx);
        harness.update(cx, |this, cx| {
            assert!(this.card_errors().is_empty());
            this.rows
                .insert(Kind::Claude, RowState::Failed("Offline.".into()));
            assert_eq!(this.card_errors(), ["Claude Code: Offline."]);
            assert_eq!(kinds(this.card_rows()), SEVERAL);
            assert_eq!(pending(this), [Kind::Codex, Kind::Pi]);
            this.put_off(Kind::Claude, cx);
            assert!(this.card_errors().is_empty());
            assert!(this.card_visible());
        });
    }

    #[gpui::test]
    fn an_update_under_way_leaves_the_others_waiting(cx: &mut TestAppContext) {
        let harness = waiting(&SEVERAL, cx);
        harness.update(cx, |this, _| {
            this.rows.insert(Kind::Codex, RowState::Updating);
            assert_eq!(kinds(this.card_rows()), SEVERAL);
            assert_eq!(pending(this), [Kind::Claude, Kind::Pi]);
            assert_eq!(this.pending_count(), 2);
        });
    }

    #[gpui::test]
    fn a_version_the_updater_cannot_deliver_is_not_offered_again(cx: &mut TestAppContext) {
        let harness = waiting(&[Kind::Claude], cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&harness, move |_, event: &HarnessUpdatesEvent, _| {
                if let HarnessUpdatesEvent::Unavailable(kind, latest) = event {
                    seen.borrow_mut().push((*kind, latest.clone()));
                }
            })
            .detach()
        });
        harness.update(cx, |this, cx| {
            this.updater = keeps_the_version;
            this.update_one("claude", cx);
        });
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [(Kind::Claude, "2.1.358".to_owned())]);
        harness.update(cx, |this, cx| {
            assert!(matches!(this.card_rows()[0].1, RowView::Unavailable));
            assert!(this.card_errors().is_empty());
            assert_eq!(this.pending_count(), 0);

            this.finish_check(this.generation, vec![offer(Kind::Claude)], cx);
            assert!(!this.is_visible());
            let newer = Update {
                latest: "2.1.359".into(),
                ..offer(Kind::Claude)
            };
            this.finish_check(this.generation, vec![newer], cx);
            assert!(this.card_visible());
        });

        let stored = BTreeMap::from([("claude".to_owned(), "2.1.358".to_owned())]);
        let harness = cx.new(|_| HarnessUpdates::idle(stored));
        harness.update(cx, |this, cx| {
            let found = vec![offer(Kind::Claude), offer(Kind::Codex)];
            this.finish_check(this.generation, found, cx);
            assert_eq!(kinds(this.rows()), [Kind::Codex]);
        });
    }

    #[gpui::test]
    fn a_closed_update_goes_on_and_its_result_comes_back(cx: &mut TestAppContext) {
        for updater in [fails as Updater, succeeds as Updater] {
            let harness = waiting(&[Kind::Hermes], cx);
            harness.update(cx, |this, cx| {
                this.updater = updater;
                this.update_one("hermes", cx);
                this.put_off(Kind::Hermes, cx);
                assert!(!this.card_visible());
                assert!(this.is_visible());
                assert!(this.is_busy());
                assert!(matches!(this.rows()[0].1, RowView::Updating));
            });
            cx.run_until_parked();
            harness.read_with(cx, |this, _| match updater(&offer(Kind::Hermes)) {
                Ok(_) => assert!(matches!(this.card_rows()[0].1, RowView::Updated(_))),
                Err(_) => assert_eq!(this.card_errors(), ["Hermes Agent: Offline."]),
            });
        }
    }

    #[gpui::test]
    fn a_check_in_flight_does_not_forget_an_update(cx: &mut TestAppContext) {
        let harness = waiting(&[Kind::Claude], cx);
        harness.update(cx, |this, cx| {
            this.updater = succeeds;
            this.checking = true;
            let check = this.generation;
            this.update_one("claude", cx);
            this.finish_check(check, Vec::new(), cx);
            assert!(matches!(this.card_rows()[0].1, RowView::Updating));
        });
        cx.run_until_parked();
        harness.read_with(cx, |this, _| {
            assert!(matches!(this.card_rows()[0].1, RowView::Updated(_)));
        });
    }

    #[test]
    fn the_title_counts_what_waits_for_the_user() {
        let updated = || RowView::Updated("2.1.358".into());
        let failed = || RowView::Failed("Offline.".into());
        use RowView::{Pending, Unavailable, Updating};
        for (rows, glyph, title) in [
            (
                vec![Pending, Updating, updated(), failed()],
                "alert-circle",
                "1 agent update available, 1 failed",
            ),
            (
                vec![Pending, Pending, failed()],
                "alert-circle",
                "2 agent updates available, 1 failed",
            ),
            (
                vec![Pending, Updating],
                "sparkles",
                "1 agent update available",
            ),
            (
                vec![Pending, Pending],
                "sparkles",
                "2 agent updates available",
            ),
            (
                vec![failed(), Updating],
                "alert-circle",
                "1 agent update failed",
            ),
            (
                vec![failed(), failed()],
                "alert-circle",
                "2 agent updates failed",
            ),
            (vec![Updating, updated()], "refresh-cw", "Updating 1 agent…"),
            (vec![Updating, Updating], "refresh-cw", "Updating 2 agents…"),
            (
                vec![updated(), Unavailable],
                "check-circle",
                "Agents updated",
            ),
            (
                vec![Unavailable, Unavailable],
                "check-circle",
                "No newer agent versions",
            ),
        ] {
            let rows: Vec<_> = (rows.into_iter())
                .map(|row| (offer(Kind::Claude), row))
                .collect();
            assert_eq!(summary(&rows), (glyph, title.to_owned()));
        }
    }
}
