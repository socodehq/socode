//! The device picker (B4, B12): a search field over a list grouped by
//! platform (iOS, then Android) and form factor (iPhone / iPad; Phones /
//! Tablets / Physical devices). When not searching, a "Recent" section on
//! top repeats up to three running or recently used devices. Each platform
//! folds its unavailable devices into an "Unavailable (N)" row. A row reads
//! "<name>" over "iOS 27.0" or "Android 16 · API 36" (the build in its
//! tooltip), with the first 8 characters of the id when two devices share a
//! name (Orca's `emulator-device-picker-groups.ts`), and a status on the
//! right. Up and Down move a highlight over the rows, Enter picks, Escape
//! closes. [`picker_model`] is the whole list without GPUI.

use super::{EmulatorView, copy, frame};
use crate::input::{self, Changed, Input};
use crate::popover::{Anchor, Side, popover};
use crate::theme::{self, content};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, Hsla, ScrollHandle, Subscription, Window,
    div, prelude::*, px, rgb,
};
use socode_emulator::contract::{Device, DeviceKind, DeviceState, Platform};
use socode_emulator::hub_api::{DeviceEntry, DeviceList, EmulatorHubApi, PlatformSetup};
use std::collections::HashMap;

/// At most this many devices in "Recent".
const RECENT_MAX: usize = 3;
/// "Recent" only pays for its repeated rows in a list longer than this.
const RECENT_FROM: usize = 5;
const WIDTH: f32 = 380.;
const MAX_HEIGHT: f32 = 560.;
const SEARCH_HEIGHT: f32 = 44.;
const ROW_HEIGHT: f32 = 46.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FormFactor {
    Phone,
    Tablet,
}

/// A platform's sub-group, in the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    IPhone,
    IPad,
    Phones,
    Tablets,
    Physical,
}

impl Group {
    pub(super) fn title(self) -> &'static str {
        match self {
            Group::IPhone => "iPhone",
            Group::IPad => "iPad",
            Group::Phones => "Phones",
            Group::Tablets => "Tablets",
            Group::Physical => "Physical devices",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Running,
    Starting,
    Stopped,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeviceRow {
    /// What the attach asks for: the device's id.
    pub id: String,
    pub name: String,
    /// "iOS 27.0", "Android 16 · API 36" (with the id's start for twins), or
    /// why an unavailable device cannot start.
    pub detail: String,
    /// The build, or the whole reason of an unavailable device.
    pub tooltip: Option<String>,
    pub form: FormFactor,
    pub status: Status,
    /// The device on screen: checked wherever it is listed.
    pub current: bool,
    pub enabled: bool,
}

/// One line of the list, in order; only enabled rows take the highlight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Line {
    /// "Recent" (no platform) or a platform with its count of available
    /// devices (none when there are none).
    Header {
        platform: Option<Platform>,
        title: String,
        count: Option<usize>,
    },
    Subheader(Group),
    Row(DeviceRow),
    /// A platform without devices: what is missing, or where they come from.
    Note(String),
    /// A platform's unavailable devices, listed below it when `open`.
    Unavailable {
        platform: Platform,
        count: usize,
        open: bool,
    },
    NoMatch,
}

impl Line {
    pub(super) fn selectable(&self) -> bool {
        matches!(self, Line::Row(row) if row.enabled)
    }
}

/// Phone or tablet as the backend read it from the device type, else by
/// name (B2: /ipad/i, /tablet/i); a device that is not running has no shape
/// yet.
pub(super) fn form_factor(device: &Device) -> FormFactor {
    match frame::frame_kind(&device.name, device.form_factor, None) {
        frame::FrameKind::Tablet => FormFactor::Tablet,
        frame::FrameKind::Phone => FormFactor::Phone,
    }
}

pub(super) fn group_of(device: &Device) -> Group {
    match (device.platform, form_factor(device)) {
        // R4: real iPhones and iPads, beside the simulators.
        (_, _) if device.kind == DeviceKind::Physical => Group::Physical,
        (Platform::Ios, FormFactor::Phone) => Group::IPhone,
        (Platform::Ios, FormFactor::Tablet) => Group::IPad,
        (Platform::Android, FormFactor::Phone) => Group::Phones,
        (Platform::Android, FormFactor::Tablet) => Group::Tablets,
    }
}

fn status(state: DeviceState) -> Status {
    match state {
        DeviceState::Booted => Status::Running,
        DeviceState::Booting => Status::Starting,
        DeviceState::Shutdown => Status::Stopped,
        DeviceState::Unavailable => Status::Unavailable,
    }
}

fn running(device: &Device) -> bool {
    matches!(device.state, DeviceState::Booted | DeviceState::Booting)
}

/// Every word of `query` is in the device's name, id, OS, platform, form
/// factor ("iphone", "ipad", "phone", "tablet", "physical"), state or why
/// it is unavailable.
fn matches(entry: &DeviceEntry, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let device = &entry.device;
    let group = group_of(device);
    let form = match form_factor(device) {
        FormFactor::Phone => "phone",
        FormFactor::Tablet => "tablet",
    };
    let haystack = format!(
        "{} {} {} {} {} {form} {} {}",
        device.name,
        device.id,
        copy::description(device),
        device.platform.label(),
        group.title(),
        copy::state_word(device.state),
        device.unavailable_reason.as_deref().unwrap_or(""),
    )
    .to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

fn row(entry: &DeviceEntry, current: Option<&str>, twins: &HashMap<&str, usize>) -> DeviceRow {
    let device = &entry.device;
    let (mut detail, build) = copy::os_and_build(device);
    if twins.get(device.name.as_str()).copied().unwrap_or(0) > 1 {
        let short: String = device.id.as_str().chars().take(8).collect();
        detail.push_str(&format!(" \u{b7} {short}"));
    }
    let mut tooltip = build.map(|b| format!("Build {b}"));
    if !device.is_available() {
        let reason = device
            .unavailable_reason
            .clone()
            .unwrap_or_else(|| copy::RUNTIME_UNAVAILABLE.to_string());
        detail = reason.clone();
        tooltip = Some(reason);
    }
    DeviceRow {
        id: device.id.0.clone(),
        name: device.name.clone(),
        detail,
        tooltip,
        form: form_factor(device),
        status: status(device.state),
        current: current == Some(device.id.as_str()) || entry.attached_here,
        enabled: device.is_available(),
    }
}

/// The picker's lines for `devices`, `current` being the device on screen.
/// `opened` lists the platforms whose unavailable devices the user opened;
/// a search opens them all and hides "Recent".
pub(super) fn picker_model(
    devices: &[DeviceEntry],
    setup: &[PlatformSetup],
    current: Option<&str>,
    query: &str,
    opened: &[Platform],
) -> Vec<Line> {
    let query = query.trim();
    let searching = !query.is_empty();
    let mut twins: HashMap<&str, usize> = HashMap::new();
    for entry in devices {
        *twins.entry(entry.device.name.as_str()).or_default() += 1;
    }
    let shown: Vec<&DeviceEntry> = devices.iter().filter(|e| matches(e, query)).collect();
    let mut lines = Vec::new();

    let available = devices.iter().filter(|e| e.device.is_available()).count();
    if !searching && available > RECENT_FROM {
        let is_current = |e: &DeviceEntry| current == Some(e.device.id.as_str()) || e.attached_here;
        let mut recent: Vec<&DeviceEntry> = shown
            .iter()
            .copied()
            .filter(|e| e.device.is_available())
            .filter(|e| is_current(e) || running(&e.device) || e.device.last_used_at.is_some())
            .collect();
        recent.sort_by(|a, b| {
            (!is_current(a), !running(&a.device))
                .cmp(&(!is_current(b), !running(&b.device)))
                .then_with(|| b.device.last_used_at.cmp(&a.device.last_used_at))
                .then_with(|| {
                    a.device
                        .name
                        .to_lowercase()
                        .cmp(&b.device.name.to_lowercase())
                })
        });
        recent.truncate(RECENT_MAX);
        if !recent.is_empty() {
            lines.push(Line::Header {
                platform: None,
                title: copy::RECENT.into(),
                count: None,
            });
            lines.extend(recent.iter().map(|e| Line::Row(row(e, current, &twins))));
        }
    }

    for platform in Platform::ALL {
        let ours: Vec<&DeviceEntry> = shown
            .iter()
            .copied()
            .filter(|e| e.device.platform == platform)
            .collect();
        let listed_any = devices.iter().any(|e| e.device.platform == platform);
        if ours.is_empty() && (searching || listed_any) {
            continue;
        }
        let (mut usable, unusable): (Vec<&DeviceEntry>, Vec<&DeviceEntry>) =
            ours.into_iter().partition(|e| e.device.is_available());
        lines.push(Line::Header {
            platform: Some(platform),
            title: platform.label().into(),
            count: (!usable.is_empty()).then_some(usable.len()),
        });
        if !listed_any {
            let setup = setup.iter().find(|s| s.platform == platform);
            lines.push(Line::Note(copy::platform_note(platform, setup)));
            continue;
        }
        usable.sort_by(|a, b| {
            (group_of(&a.device), !running(&a.device))
                .cmp(&(group_of(&b.device), !running(&b.device)))
                .then_with(|| {
                    a.device
                        .name
                        .to_lowercase()
                        .cmp(&b.device.name.to_lowercase())
                })
                .then_with(|| a.device.id.cmp(&b.device.id))
        });
        let mut group = None;
        for entry in usable {
            let this = group_of(&entry.device);
            if group != Some(this) {
                lines.push(Line::Subheader(this));
                group = Some(this);
            }
            lines.push(Line::Row(row(entry, current, &twins)));
        }
        if !unusable.is_empty() {
            let open = searching || opened.contains(&platform);
            lines.push(Line::Unavailable {
                platform,
                count: unusable.len(),
                open,
            });
            if open {
                let mut unusable = unusable;
                unusable.sort_by_key(|e| e.device.name.to_lowercase());
                lines.extend(unusable.iter().map(|e| Line::Row(row(e, current, &twins))));
            }
        }
    }
    if searching && lines.is_empty() && !devices.is_empty() {
        lines.push(Line::NoMatch);
    }
    lines
}

/// The highlight after one step of `delta` rows from `from` (the first row
/// when nothing is highlighted), skipping headers and disabled rows; it
/// stays put at either end.
pub(super) fn step_highlight(lines: &[Line], from: Option<usize>, delta: isize) -> Option<usize> {
    let selectable: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].selectable())
        .collect();
    let Some(from) = from.filter(|&f| lines.get(f).is_some_and(Line::selectable)) else {
        return selectable.first().copied();
    };
    let at = selectable.iter().position(|&i| i == from)?;
    let to = at.saturating_add_signed(delta).min(selectable.len() - 1);
    selectable.get(to).copied()
}

/// The highlighted line: `wanted` while it is a row to pick, else the first.
pub(super) fn highlighted(lines: &[Line], wanted: Option<usize>) -> Option<usize> {
    wanted
        .filter(|&w| lines.get(w).is_some_and(Line::selectable))
        .or_else(|| step_highlight(lines, None, 0))
}

/// The open picker's state.
pub(super) struct Picker {
    search: Entity<Input>,
    opened: Vec<Platform>,
    highlight: Option<usize>,
    scroll: ScrollHandle,
    _changed: Subscription,
}

fn green() -> Hsla {
    rgb(0x22c55e).into()
}

fn amber() -> Hsla {
    rgb(0xf59e0b).into()
}

impl EmulatorView {
    pub(super) fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        self.open_picker_in(window, cx);
    }

    /// Opens the picker without a window at hand (after a selection request):
    /// the search field takes the keyboard when it is drawn.
    pub(super) fn open_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return;
        }
        let search =
            cx.new(|cx| Input::field("Search devices", copy::SEARCH, theme::content(0.4), cx));
        let changed = cx.subscribe(&search, |this, _, _: &Changed, cx| {
            if let Some(picker) = &mut this.picker {
                picker.highlight = None;
                picker.scroll.scroll_to_item(0);
            }
            cx.notify();
        });
        self.picker = Some(Picker {
            search,
            opened: Vec::new(),
            highlight: None,
            scroll: ScrollHandle::new(),
            _changed: changed,
        });
        self.load_devices(cx);
        cx.notify();
    }

    pub(super) fn open_picker_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(cx);
        if let Some(picker) = &self.picker {
            let focus = picker.search.focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// Lists the devices on a background thread (simctl, adb).
    pub(super) fn load_devices(&mut self, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let worktree = self.worktree.clone();
        self.devices_loading = true;
        self.devices_task = Some(cx.spawn(async move |this, cx| {
            let listed = cx
                .background_executor()
                .spawn(async move { hub.list_devices(&worktree, None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.devices_loading = false;
                match listed {
                    Ok(list) => this.devices = Some(list),
                    Err(_) => {
                        this.devices = Some(DeviceList {
                            devices: Vec::new(),
                            setup: Vec::new(),
                        });
                        this.error = Some(copy::LIST_FAILED.into());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn pick(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        let current = self.session.as_ref().map(|s| s.device.0.clone());
        if current.as_deref() == Some(id.as_str())
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.state != socode_emulator::hub_api::SessionState::Disconnected)
        {
            cx.notify();
            return;
        }
        self.attach(Some(id), cx);
    }

    /// The open picker's lines, as drawn.
    fn picker_lines(&self, cx: &gpui::App) -> Vec<Line> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let Some(list) = &self.devices else {
            return Vec::new();
        };
        let query = picker.search.read(cx).content.to_string();
        let current = self.session.as_ref().map(|s| s.device.0.as_str());
        picker_model(&list.devices, &list.setup, current, &query, &picker.opened)
    }

    fn step_picker(&mut self, delta: isize, cx: &mut Context<Self>) {
        let lines = self.picker_lines(cx);
        let Some(picker) = &mut self.picker else {
            return;
        };
        let from = highlighted(&lines, picker.highlight);
        let to = if from.is_some() {
            step_highlight(&lines, from, delta)
        } else {
            None
        };
        if let Some(to) = to {
            picker.highlight = Some(to);
            picker.scroll.scroll_to_item(to);
        }
        cx.notify();
    }

    fn pick_highlighted(&mut self, cx: &mut Context<Self>) {
        let lines = self.picker_lines(cx);
        let wanted = self.picker.as_ref().and_then(|p| p.highlight);
        if let Some(Line::Row(row)) = highlighted(&lines, wanted).map(|i| &lines[i]) {
            self.pick(row.id.clone(), cx);
        }
    }

    fn close_picker(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        cx.notify();
    }

    /// For the self-test: what the open picker lists and highlights.
    #[cfg(feature = "selftest")]
    pub(crate) fn picker_probe(&self, cx: &gpui::App) -> serde_json::Value {
        let lines = self.picker_lines(cx);
        let wanted = self.picker.as_ref().and_then(|p| p.highlight);
        let at = highlighted(&lines, wanted);
        let text: Vec<String> = lines
            .iter()
            .map(|line| match line {
                Line::Header { title, .. } => format!("# {title}"),
                Line::Subheader(group) => format!("## {}", group.title()),
                Line::Row(row) => row.name.clone(),
                Line::Note(note) => format!("note: {note}"),
                Line::Unavailable { count, open, .. } => {
                    format!("{} ({count}) open={open}", copy::UNAVAILABLE)
                }
                Line::NoMatch => copy::NO_MATCH.into(),
            })
            .collect();
        serde_json::json!({
            "lines": text,
            "highlight": at.and_then(|i| match &lines[i] {
                Line::Row(row) => Some(row.name.clone()),
                _ => None,
            }),
        })
    }

    pub(super) fn picker_popover(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let lines = self.picker_lines(cx);
        let highlight = highlighted(&lines, picker.highlight);
        let scroll = picker.scroll.clone();
        let mut list = div()
            .id("emulator-picker-list")
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .min_h_0()
            .max_h(px(MAX_HEIGHT - SEARCH_HEIGHT - 2.))
            .overflow_y_scroll()
            .px(px(6.))
            .pb(px(6.));
        let message = |text: String| {
            div()
                .px(px(10.))
                .py(px(10.))
                .text_size(px(12.))
                .text_color(content(0.5))
                .child(text)
        };
        if self.devices.is_none() {
            list = list.child(message(copy::LOOKING.into()));
        }
        for (ix, line) in lines.into_iter().enumerate() {
            let element = match line {
                Line::Header {
                    platform,
                    title,
                    count,
                } => {
                    let icon = match platform {
                        Some(Platform::Ios) => "platform-ios",
                        Some(Platform::Android) => "platform-android",
                        None => "clock",
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(10.))
                        .pt(px(if ix == 0 { 8. } else { 14. }))
                        .pb(px(4.))
                        .child(theme::icon(icon, 14.).text_color(content(0.7)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(content(0.85))
                                .child(title),
                        )
                        .when_some(count, |d, count| {
                            d.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(content(0.4))
                                    .child(count.to_string()),
                            )
                        })
                        .into_any_element()
                }
                Line::Subheader(group) => div()
                    .px(px(10.))
                    .pt(px(6.))
                    .pb(px(2.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.42))
                    .child(group.title())
                    .into_any_element(),
                Line::Note(note) => div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(content(0.45))
                    .child(note)
                    .into_any_element(),
                Line::NoMatch => message(copy::NO_MATCH.into()).into_any_element(),
                Line::Unavailable {
                    platform,
                    count,
                    open,
                } => div()
                    .id(("emulator-picker-unavailable", platform as usize))
                    .role(gpui::Role::Button)
                    .aria_label(format!(
                        "{} {} devices",
                        copy::UNAVAILABLE,
                        platform.label()
                    ))
                    .mt(px(2.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.06)))
                    .text_size(px(11.5))
                    .text_color(content(0.5))
                    .child(
                        theme::icon(
                            if open {
                                "chevron-down-2"
                            } else {
                                "chevron-right"
                            },
                            11.,
                        )
                        .text_color(content(0.45)),
                    )
                    .child(format!("{} ({count})", copy::UNAVAILABLE))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(picker) = &mut this.picker {
                            if let Some(i) = picker.opened.iter().position(|p| *p == platform) {
                                picker.opened.remove(i);
                            } else {
                                picker.opened.push(platform);
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
                Line::Row(row) => self.picker_row(ix, row, highlight == Some(ix), cx),
            };
            list = list.child(element);
        }
        let search = picker.search.clone();
        Some(
            popover(
                "emulator-device-picker",
                Anchor::Slot(self.picker_anchor.clone()),
            )
            .side(Side::Bottom)
            .width(WIDTH)
            .max_height(MAX_HEIGHT)
            .opaque()
            .on_dismiss({
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.picker = None;
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .id("emulator-picker")
                    .key_context("EmulatorPicker")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                        this.step_picker(-1, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                        this.step_picker(1, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                        this.pick_highlighted(cx);
                        cx.stop_propagation();
                    }))
                    .on_action(cx.listener(|this, _: &crate::popover::Cancel, _, cx| {
                        this.close_picker(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .h(px(SEARCH_HEIGHT))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .border_b_1()
                            .border_color(content(0.08))
                            .child(theme::icon("search", 14.).text_color(content(0.45)))
                            .child(div().flex_1().min_w_0().child(search)),
                    )
                    .child(div().h(px(4.)).flex_shrink_0())
                    .child(list),
            )
            .into_any_element(),
        )
    }

    fn picker_row(
        &self,
        ix: usize,
        row: DeviceRow,
        highlighted: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id.clone();
        let enabled = row.enabled;
        let icon = match row.form {
            FormFactor::Phone => "smart-phone",
            FormFactor::Tablet => "device-tablet",
        };
        let state = match row.status {
            Status::Running => Some((green(), "Running")),
            Status::Starting => Some((amber(), "Starting")),
            Status::Stopped | Status::Unavailable => None,
        };
        let tooltip = row.tooltip.clone();
        div()
            .id(("emulator-picker-row", ix))
            .role(gpui::Role::Button)
            .aria_label(row.name.clone())
            .h(px(ROW_HEIGHT))
            .flex_shrink_0()
            .px(px(8.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .when(highlighted, |d| d.bg(content(0.08)))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(content(0.06)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(id.clone(), cx);
                    }))
            })
            .when(!enabled, |d| d.opacity(0.55))
            .when_some(tooltip, |d, tip| d.tooltip(theme::tip(tip)))
            .child(
                div()
                    .size(px(30.))
                    .flex_shrink_0()
                    .rounded(px(8.))
                    .bg(content(0.06))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(theme::icon(icon, 17.).text_color(content(0.75))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(content(0.92))
                            .child(row.name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(content(0.5))
                            .child(row.detail),
                    ),
            )
            .when_some(state, |d, (color, word)| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .text_color(content(0.6))
                        .child(div().size(px(7.)).rounded_full().bg(color))
                        .child(word),
                )
            })
            // The check's place is kept on every row, so statuses line up.
            .child(
                div()
                    .id(("emulator-picker-current", ix))
                    .size(px(16.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(row.current, |d| {
                        d.tooltip(theme::tip(copy::CURRENT_DEVICE))
                            .child(theme::icon("check-2", 14.).text_color(content(0.85)))
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_emulator::contract::{DeviceId, SetupProblem, SetupProblemKind};

    fn device(platform: Platform, id: &str, name: &str, kind: DeviceKind) -> DeviceEntry {
        DeviceEntry {
            device: Device {
                platform,
                id: DeviceId::new(id),
                name: name.into(),
                kind,
                state: DeviceState::Shutdown,
                unavailable_reason: None,
                os_version: Some(match platform {
                    Platform::Ios => "iOS 27.0 (24A434)".into(),
                    Platform::Android => "16".into(),
                }),
                api_level: (platform == Platform::Android).then_some(36),
                runtime_id: None,
                last_used_at: None,
                form_factor: Default::default(),
            },
            attached_here: false,
            attached_elsewhere: 0,
        }
    }

    fn ios(id: &str, name: &str) -> DeviceEntry {
        device(Platform::Ios, id, name, DeviceKind::Simulator)
    }

    fn android(id: &str, name: &str, kind: DeviceKind) -> DeviceEntry {
        device(Platform::Android, id, name, kind)
    }

    fn with(mut e: DeviceEntry, f: impl FnOnce(&mut Device)) -> DeviceEntry {
        f(&mut e.device);
        e
    }

    fn unavailable(e: DeviceEntry, reason: &str) -> DeviceEntry {
        with(e, |d| {
            d.state = DeviceState::Unavailable;
            d.unavailable_reason = Some(reason.into());
        })
    }

    fn mix() -> Vec<DeviceEntry> {
        vec![
            ios("AAAAAAAA-1", "iPhone 18 Pro"),
            with(ios("BBBBBBBB-2", "iPhone 18 Pro"), |d| {
                d.state = DeviceState::Booted
            }),
            ios("CCCCCCCC-3", "iPad Air"),
            with(ios("DDDDDDDD-4", "iPhone SE"), |d| {
                d.last_used_at = Some("2026-12-18T00:00:00Z".into())
            }),
            unavailable(ios("EEEEEEEE-5", "iPhone 11"), "iOS 17.0 is not installed."),
            android("avd:Pixel_9", "Pixel 9", DeviceKind::Avd),
            android("avd:Pixel_Tablet", "Pixel Tablet", DeviceKind::Avd),
            with(
                android("emulator-5554", "Medium_Phone", DeviceKind::Emulator),
                |d| d.state = DeviceState::Booting,
            ),
            with(android("R5CX", "Galaxy S24", DeviceKind::Physical), |d| {
                d.state = DeviceState::Booted
            }),
            unavailable(
                android("9A28", "Pixel 7", DeviceKind::Physical),
                "Unauthorized: allow USB debugging on the device.",
            ),
        ]
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line {
                Line::Header { title, count, .. } => match count {
                    Some(n) => format!("# {title} {n}"),
                    None => format!("# {title}"),
                },
                Line::Subheader(g) => format!("## {}", g.title()),
                Line::Row(r) => r.name.clone(),
                Line::Note(n) => format!("note {n}"),
                Line::Unavailable { count, open, .. } => format!("unavailable {count} {open}"),
                Line::NoMatch => "no match".into(),
            })
            .collect()
    }

    fn rows(lines: &[Line]) -> Vec<&DeviceRow> {
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Row(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn devices_split_by_platform_and_form_factor() {
        let lines = picker_model(&mix(), &[], None, "", &[]);
        assert_eq!(
            texts(&lines),
            [
                "# Recent",
                "Galaxy S24",
                "iPhone 18 Pro",
                "Medium_Phone",
                "# iOS 4",
                "## iPhone",
                "iPhone 18 Pro",
                "iPhone 18 Pro",
                "iPhone SE",
                "## iPad",
                "iPad Air",
                "unavailable 1 false",
                "# Android 4",
                "## Phones",
                "Medium_Phone",
                "Pixel 9",
                "## Tablets",
                "Pixel Tablet",
                "## Physical devices",
                "Galaxy S24",
                "unavailable 1 false",
            ]
        );
        // Running first inside a group: the booted twin leads.
        let ios_rows: Vec<_> = rows(&lines)[3..6].iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ios_rows, ["BBBBBBBB-2", "AAAAAAAA-1", "DDDDDDDD-4"]);
    }

    #[test]
    fn form_factors_and_groups() {
        let tablet = android("avd:t", "Medium Tablet", DeviceKind::Avd);
        assert_eq!(form_factor(&tablet.device), FormFactor::Tablet);
        assert_eq!(group_of(&tablet.device), Group::Tablets);
        let ipad = ios("x", "iPad Pro 13-inch (M5)");
        assert_eq!(group_of(&ipad.device), Group::IPad);
        let physical_tablet = android("s", "Galaxy Tab S9 Tablet", DeviceKind::Physical);
        assert_eq!(group_of(&physical_tablet.device), Group::Physical);
        assert_eq!(form_factor(&physical_tablet.device), FormFactor::Tablet);
        // R4: a real iPhone is listed under iOS, as a physical device.
        let iphone = with(ios("00008140-001A2B3C4D5E6F70", "Test iPhone"), |d| {
            d.kind = DeviceKind::Physical
        });
        assert_eq!(group_of(&iphone.device), Group::Physical);
        assert_eq!(
            group_of(&android("e", "Pixel_9", DeviceKind::Emulator).device),
            Group::Phones
        );
        // The backend's form factor wins over the name.
        use socode_emulator::contract::FormFactor as Kind;
        let big = with(ios("y", "Big Screen"), |d| d.form_factor = Kind::Tablet);
        assert_eq!(group_of(&big.device), Group::IPad);
        let odd = with(ios("z", "iPad lookalike"), |d| d.form_factor = Kind::Phone);
        assert_eq!(group_of(&odd.device), Group::IPhone);
        let wide = with(android("avd:w", "Custom_AVD", DeviceKind::Avd), |d| {
            d.form_factor = Kind::Tablet
        });
        assert_eq!(group_of(&wide.device), Group::Tablets);
    }

    #[test]
    fn rows_describe_the_device_and_tell_twins_apart() {
        let lines = picker_model(&mix(), &[], Some("BBBBBBBB-2"), "", &[]);
        let all = rows(&lines);
        let twin = all.iter().find(|r| r.id == "AAAAAAAA-1").unwrap();
        assert_eq!(twin.detail, "iOS 27.0 \u{b7} AAAAAAAA");
        assert_eq!(twin.tooltip.as_deref(), Some("Build 24A434"));
        assert_eq!(twin.status, Status::Stopped);
        let pixel = all.iter().find(|r| r.id == "avd:Pixel_9").unwrap();
        assert_eq!(pixel.detail, "Android 16 \u{b7} API 36");
        // The current device is checked in Recent and in its group.
        let checked: Vec<_> = all.iter().filter(|r| r.current).collect();
        assert_eq!(checked.len(), 2);
        assert!(checked.iter().all(|r| r.id == "BBBBBBBB-2"));
        assert_eq!(checked[0].status, Status::Running);
    }

    #[test]
    fn recent_takes_the_current_then_running_then_last_used() {
        let mut list = mix();
        for e in &mut list {
            if e.device.state != DeviceState::Unavailable {
                e.device.state = DeviceState::Shutdown;
            }
        }
        list[0].device.last_used_at = Some("2026-12-19T00:00:00Z".into());
        list[6].device.last_used_at = Some("2026-12-01T00:00:00Z".into());
        list[5].device.state = DeviceState::Booted;
        let lines = picker_model(&list, &[], Some("CCCCCCCC-3"), "", &[]);
        let recent: Vec<_> = rows(&lines)[..3].iter().map(|r| r.id.as_str()).collect();
        assert_eq!(recent, ["CCCCCCCC-3", "avd:Pixel_9", "AAAAAAAA-1"]);
        // A short list does not repeat its devices.
        let short = picker_model(&list[..4], &[], None, "", &[]);
        assert!(!texts(&short).contains(&"# Recent".to_string()));
    }

    #[test]
    fn unavailable_devices_fold_per_platform_and_open() {
        let lines = picker_model(&mix(), &[], None, "", &[Platform::Android]);
        let names = texts(&lines);
        assert_eq!(names.last().map(String::as_str), Some("Pixel 7"));
        assert!(names.contains(&"unavailable 1 false".to_string()));
        assert!(names.contains(&"unavailable 1 true".to_string()));
        let pixel7 = *rows(&lines).last().unwrap();
        assert!(!pixel7.enabled);
        assert_eq!(pixel7.status, Status::Unavailable);
        assert_eq!(
            pixel7.detail,
            "Unauthorized: allow USB debugging on the device."
        );
        assert_eq!(pixel7.tooltip.as_deref(), Some(pixel7.detail.as_str()));
        assert!(
            !lines
                .iter()
                .any(|l| matches!(l, Line::Row(r) if r.name == "iPhone 11"))
        );
    }

    #[test]
    fn search_runs_across_groups_and_opens_unavailable() {
        let texts_for = |q: &str| texts(&picker_model(&mix(), &[], None, q, &[]));
        assert_eq!(
            texts_for("tablet"),
            [
                "# iOS 1",
                "## iPad",
                "iPad Air",
                "# Android 1",
                "## Tablets",
                "Pixel Tablet"
            ]
        );
        assert_eq!(texts_for("IPAD"), ["# iOS 1", "## iPad", "iPad Air"]);
        assert_eq!(
            texts_for("android physical"),
            [
                "# Android 1",
                "## Physical devices",
                "Galaxy S24",
                "unavailable 1 true",
                "Pixel 7"
            ]
        );
        assert_eq!(
            texts_for("iphone 11"),
            ["# iOS", "unavailable 1 true", "iPhone 11"]
        );
        assert_eq!(
            texts_for("api 36 running"),
            ["# Android 1", "## Physical devices", "Galaxy S24"]
        );
        assert_eq!(
            texts_for("unauthorized"),
            ["# Android", "unavailable 1 true", "Pixel 7"]
        );
        assert_eq!(texts_for("blackberry"), ["no match"]);
    }

    #[test]
    fn platforms_without_devices_point_to_the_settings() {
        let only_ios = &mix()[..3];
        let setup = [PlatformSetup {
            platform: Platform::Android,
            ok: false,
            problem: Some(SetupProblem::new(SetupProblemKind::AndroidSdk, "no sdk")),
            list_error: None,
        }];
        let lines = picker_model(only_ios, &setup, None, "", &[]);
        assert_eq!(
            texts(&lines)[texts(&lines).len() - 2..],
            [
                "# Android".to_string(),
                "note No Android SDK found. See Settings \u{2192} Mobile Emulator.".to_string()
            ]
        );
        // A search does not list the empty platform.
        let found = picker_model(only_ios, &setup, None, "ipad", &[]);
        assert!(!texts(&found).iter().any(|t| t.starts_with("# Android")));
        // Nothing listed at all: both platforms say why.
        let empty = texts(&picker_model(&[], &setup, None, "", &[]));
        assert_eq!(empty.len(), 4);
        assert!(empty[1].contains("Xcode"));
    }

    #[test]
    fn the_highlight_skips_headers_and_disabled_rows() {
        let lines = picker_model(&mix(), &[], None, "iphone", &[]);
        // "# iOS", "## iPhone", 3 rows, "unavailable", the disabled iPhone 11.
        let first = highlighted(&lines, None).unwrap();
        assert_eq!(first, 2);
        let mut at = Some(first);
        let mut seen = Vec::new();
        for _ in 0..6 {
            at = step_highlight(&lines, at, 1);
            seen.push(at.unwrap());
        }
        assert_eq!(seen, [3, 4, 4, 4, 4, 4]);
        assert_eq!(step_highlight(&lines, Some(4), -1), Some(3));
        assert_eq!(step_highlight(&lines, Some(2), -1), Some(2));
        // A highlight on a line that is no longer a row falls back to the first.
        assert_eq!(highlighted(&lines, Some(0)), Some(2));
        assert_eq!(highlighted(&lines, Some(99)), Some(2));
        assert!(highlighted(&[Line::NoMatch], None).is_none());
        // Across sections: from the last iOS row down into Android.
        let all = picker_model(&mix(), &[], None, "", &[]);
        let ipad = all
            .iter()
            .position(|l| matches!(l, Line::Row(r) if r.name == "iPad Air"))
            .unwrap();
        let next = step_highlight(&all, Some(ipad), 1).unwrap();
        assert!(matches!(&all[next], Line::Row(r) if r.name == "Medium_Phone"));
    }
}
