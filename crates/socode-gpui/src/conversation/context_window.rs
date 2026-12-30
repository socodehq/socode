//! The composer's context gauge and the Context window it opens.
use super::*;
use crate::context_meter;
use gpui::{Hsla, relative};
use socode_core::{
    auto_compact::{self, AutoCompact, Configured, Fixed},
    context::{self, Category, CategoryKind, Entry, Report},
    provider,
    tool::{ToolCall, ToolState},
};

#[derive(Default)]
pub(super) struct State {
    hovered: bool,
    pub(super) open: bool,
    /// The open menu of auto-compact sizes.
    sizes: Option<(Entity<Menu>, Subscription)>,
    size_anchor: AnchorSlot,
    /// Memory files, custom agents, skills.
    expanded: [bool; 3],
    configured: Configured,
    /// A report is being read.
    reading: bool,
    pub(super) report: Option<Snapshot>,
    compacted_at: Option<u64>,
    /// Replacing it drops an older read.
    _task: Option<gpui::Task<()>>,
}

impl State {
    /// What Escape closes: the menu of sizes, then the window.
    pub(super) fn dismiss(&mut self) -> bool {
        self.sizes.take().is_some() || std::mem::take(&mut self.open)
    }
}

/// What a report is true for.
#[derive(Clone, PartialEq)]
pub(super) struct Key {
    provider: String,
    model: Option<String>,
    /// The context option of a model with a longer window.
    context: Option<String>,
    account: String,
    auto_compact: Option<AutoCompact>,
}

pub(super) struct Snapshot {
    key: Key,
    /// The transcript's use when the report was asked for.
    used: Option<u64>,
    report: Report,
}

#[derive(Clone, Copy)]
pub(super) struct Level {
    used: Option<u64>,
    limit: Option<u64>,
    pub(super) ratio: Option<f32>,
}

/// The report whose limit and threshold still hold.
fn limit_report<'a>(snapshot: Option<&'a Snapshot>, key: &Key) -> Option<&'a Report> {
    snapshot
        .filter(|snapshot| snapshot.key == *key)
        .map(|snapshot| &snapshot.report)
}

/// The report whose use and breakdown also hold.
fn current_report<'a>(
    snapshot: Option<&'a Snapshot>,
    key: &Key,
    used: Option<u64>,
) -> Option<&'a Report> {
    limit_report(snapshot.filter(|snapshot| snapshot.used == used), key)
}

fn level(used: Option<u64>, limit: Option<u64>, key: &Key, snapshot: Option<&Snapshot>) -> Level {
    let limit = limit_report(snapshot, key)
        .map(|report| report.limit)
        .filter(|limit| *limit > 0)
        .or(limit);
    let used = current_report(snapshot, key, used)
        .map(|report| report.used)
        .or(used);
    Level {
        used,
        limit,
        ratio: used.and_then(|used| context::share(used, limit)),
    }
}

/// The breakdown's rows: what is used, largest first, then what is kept free,
/// then what is not loaded.
fn rows(report: Option<&Report>) -> Vec<&Category> {
    let mut rows: Vec<_> = report
        .into_iter()
        .flat_map(|report| &report.categories)
        .collect();
    rows.sort_by_key(|category| {
        let rank = match category.kind {
            CategoryKind::Used => 0,
            CategoryKind::Buffer => 1,
            CategoryKind::Free => 2,
            CategoryKind::Deferred => 3,
        };
        (rank, std::cmp::Reverse(category.tokens))
    });
    rows
}

fn swatch(category: &Category) -> Hsla {
    match category.kind {
        CategoryKind::Free => content(0.08),
        CategoryKind::Buffer | CategoryKind::Deferred => content(0.22),
        CategoryKind::Used => {
            let id = category
                .id
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase();
            let hue = match id.as_str() {
                "messages" => 0x3b82f6,
                "systemtools" => 0xf97316,
                "memoryfiles" => 0x10b981,
                "mcptools" => 0x8b5cf6,
                "skills" => 0xd99a06,
                "customagents" => 0xec4899,
                "systemprompt" => 0x06a5c4,
                _ => return content(0.45),
            };
            gpui::rgb(hue).into()
        }
    }
}

/// The bar's colours and widths, as shares of the track. Above the limit they
/// are scaled down to fill it exactly.
fn segments(report: Option<&Report>, level: Level) -> Vec<(Hsla, f32)> {
    let Some(limit) = level.limit.filter(|limit| *limit > 0) else {
        return Vec::new();
    };
    let mut parts = rows(report);
    parts.retain(|category| match category.kind {
        CategoryKind::Used => true,
        // Past the limit nothing is kept free.
        CategoryKind::Buffer => level.ratio.is_some_and(|ratio| ratio < 1.),
        _ => false,
    });
    if !matches!(parts.first(), Some(category) if category.kind == CategoryKind::Used) {
        return level
            .ratio
            .map(|ratio| (context_meter::tint(ratio), ratio.min(1.)))
            .into_iter()
            .collect();
    }
    let total: u64 = parts.iter().map(|category| category.tokens).sum();
    let whole = total.max(limit) as f64;
    parts
        .into_iter()
        .map(|category| (swatch(category), (category.tokens as f64 / whole) as f32))
        .collect()
}

/// When the newest finished compaction in `rows` happened.
fn compacted_at(rows: &[socode_core::transcript::Row]) -> Option<u64> {
    rows.iter()
        .rev()
        .filter(|row| row.role == "tool" && row.text.contains("contextCompaction"))
        .find_map(|row| {
            let tool: ToolCall = serde_json::from_str(&row.text).ok()?;
            (tool.is_compaction() && matches!(tool.state, ToolState::Completed))
                .then(|| row.sent_at.or_else(|| tool.compacted_at()))
        })
        .flatten()
}

fn compacted_label(at: u64, now: u64) -> String {
    let age = socode_core::time::relative(at, now);
    if age == "now" {
        "Compacted just now".into()
    } else if age.starts_with(|c: char| c.is_ascii_digit()) {
        format!("Compacted {age} ago")
    } else {
        // Past a week it is a date.
        format!("Compacted {age}")
    }
}

fn size_label(size: AutoCompact) -> String {
    match size {
        AutoCompact::Auto => "Auto".into(),
        AutoCompact::Tokens(tokens) => context::format_tokens(tokens),
    }
}

fn size_id(size: AutoCompact) -> String {
    match size {
        AutoCompact::Auto => "auto".into(),
        AutoCompact::Tokens(tokens) => tokens.to_string(),
    }
}

impl Conversation {
    fn context_key(&self) -> Key {
        Key {
            provider: self.summary.provider.clone(),
            model: self.model.clone(),
            context: self.settings.model_settings.get("context").cloned(),
            account: self.settings.account.id.clone(),
            auto_compact: self.settings.auto_compact,
        }
    }

    fn context_model_window(&self) -> Option<u64> {
        self.context
            .and_then(|context| context.window)
            .filter(|window| *window > 0)
            .or_else(|| {
                self.settings
                    .model_settings
                    .get("context")
                    .is_some_and(|size| size == "1m")
                    .then_some(1_000_000)
            })
    }

    /// The one source for the gauge, its tooltip and the window.
    pub(super) fn context_level(&self) -> Level {
        let window = self.context_model_window();
        let limit = if Kind::from_id(&self.summary.provider) == Kind::Claude {
            let configured = self.context_window.configured;
            auto_compact::limit(
                auto_compact::selected(self.settings.auto_compact, configured),
                configured.fixed,
                window,
            )
        } else {
            window
        };
        level(
            self.context.map(|context| context.used),
            limit,
            &self.context_key(),
            self.context_window.report.as_ref(),
        )
    }

    /// Read Claude Code's settings and ask the chat's idle agent what fills
    /// its context. `full` asks for the breakdown, starting the agent if
    /// there is none.
    pub(super) fn refresh_context(&mut self, full: bool, cx: &mut Context<Self>) {
        self.read_context(Some(full), cx);
    }

    /// Only the settings: nothing is started or asked.
    pub(super) fn read_context_settings(&mut self, cx: &mut Context<Self>) {
        self.read_context(None, cx);
    }

    fn read_context(&mut self, ask: Option<bool>, cx: &mut Context<Self>) {
        self.context_window.compacted_at = compacted_at(self.transcript.read(cx).history_rows());
        self.context_window.reading = false;
        self.context_window._task = None;
        // Tests neither read this machine's settings nor start a CLI.
        if cfg!(test) || Kind::from_id(&self.summary.provider) != Kind::Claude {
            return;
        }
        self.attach_account(cx);
        let home = self.settings.account.home(Kind::Claude).ok();
        let cwd = std::path::PathBuf::from(self.execution_cwd());
        let models: Vec<String> = [
            self.model.clone(),
            self.resolved_model.clone(),
            self.model_info()
                .and_then(|model| model.alias_target.clone()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let ask = ask.filter(|_| !self.busy && self.history_ready());
        self.context_window.reading = ask.is_some();
        let owner = self.summary.id;
        let configured = cx.background_executor().spawn(async move {
            let binary = provider::resolve(Kind::Claude);
            home.map(|home| auto_compact::configured(binary.as_deref(), &home, &cwd, &models))
        });
        self.context_window._task = Some(cx.spawn(async move |this, cx| {
            let configured = configured.await;
            let warm = this
                .update(cx, |this, cx| {
                    if let Some(configured) = configured {
                        this.context_window.configured = configured;
                        cx.notify();
                    }
                    (ask == Some(true) && !this.busy)
                        .then(|| this.prewarm_process(cx))
                        .flatten()
                })
                .ok()
                .flatten();
            let Some(full) = ask else {
                return;
            };
            if let Some(warm) = warm {
                warm.await;
            }
            // A turn may have started meanwhile; its process is not asked.
            let Ok(Some((key, used, settings))) = this.update(cx, |this, cx| {
                if this.busy {
                    this.context_window.reading = false;
                    cx.notify();
                    return None;
                }
                Some((
                    this.context_key(),
                    this.context.map(|context| context.used),
                    this.turn_settings(cx),
                ))
            }) else {
                return;
            };
            let report = cx
                .background_executor()
                .spawn(async move { provider::context_report(owner, &settings, full) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.context_window.reading = false;
                if let Some(report) = report
                    && this.context_key() == key
                {
                    this.context_window.report = Some(Snapshot { key, used, report });
                    if let Some((menu, _)) = &this.context_window.sizes {
                        let items = this.size_items();
                        menu.update(cx, |menu, cx| menu.replace_items(items, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn toggle_context_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_window.open {
            self.close_context_window(window, cx);
            return;
        }
        self.menu = None;
        self.mono_ui.models = None;
        self.completion
            .update(cx, |completion, cx| completion.dismiss(cx));
        self.git_picker = None;
        self.git_events = None;
        self.context_window.open = true;
        self.refresh_context(true, cx);
        cx.notify();
    }

    pub(super) fn close_context_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_window.open = false;
        self.context_window.sizes = None;
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn pick_auto_compact(&mut self, size: AutoCompact, cx: &mut Context<Self>) {
        self.settings.auto_compact = Some(size);
        self.save_settings(cx);
        self.refresh_context(true, cx);
        cx.notify();
    }

    /// The meter under the composer; `id` also names it for tests.
    pub(super) fn context_gauge(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let level = self.context_level();
        let ratio = level.ratio;
        let open = self.context_window.open;
        let headline = match (ratio, level.used) {
            (Some(ratio), _) => format!("{:.0}% context used", ratio * 100.),
            (None, Some(_)) => "Context used".into(),
            (None, None) => "No context used yet".into(),
        };
        let detail = level.used.map(|used| match level.limit {
            Some(limit) => format!(
                "{} / {} tokens",
                context::format_tokens(used),
                context::format_tokens(limit)
            ),
            None => format!("{} tokens", context::format_tokens(used)),
        });
        let label = format!(
            "{headline}{}",
            detail
                .as_ref()
                .map(|detail| format!(", {detail}"))
                .unwrap_or_default()
        );
        let meter = div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Button)
            .aria_label(label)
            .aria_expanded(open)
            .cursor_pointer()
            .rounded_full()
            .child(self.context_anchor.probe())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.context_window.hovered = *hovered;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_context_window(window, cx)))
            .child(context_meter::bar(id, ratio.unwrap_or(0.)))
            .when(self.context_window.hovered && !open, |d| {
                d.child(
                    popover("context-tooltip", Anchor::Slot(self.context_anchor.clone()))
                        .side(Side::Top)
                        .align(Align::End)
                        .max_width(240.)
                        .padding(10.)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(content(1.))
                                .child(headline)
                                .when_some(detail, |d, detail| {
                                    d.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(content(0.5))
                                            .child(detail),
                                    )
                                })
                                .when_some(ratio.and_then(context_meter::advice), |d, advice| {
                                    d.child(
                                        div()
                                            .pt(px(4.))
                                            .text_size(px(11.))
                                            .text_color(context_meter::tint(ratio.unwrap_or(0.)))
                                            .child(advice),
                                    )
                                }),
                        ),
                )
            });
        div()
            .flex_shrink_0()
            .child(meter)
            .when(open, |d| {
                d.child(self.context_popover(level, cx)).children(
                    self.context_window.sizes.as_ref().map(|(menu, _)| {
                        let anchor = Anchor::Slot(self.context_window.size_anchor.clone());
                        menu_popover(menu, anchor, cx)
                            .align(Align::End)
                            .priority(41)
                    }),
                )
            })
            .into_any_element()
    }

    fn context_popover(&self, level: Level, cx: &mut Context<Self>) -> AnyElement {
        let claude = Kind::from_id(&self.summary.provider) == Kind::Claude;
        let key = self.context_key();
        let snapshot = self.context_window.report.as_ref();
        let report = current_report(snapshot, &key, self.context.map(|context| context.used));
        let limits = limit_report(snapshot, &key);
        let headline = match (level.ratio, level.used) {
            (Some(ratio), _) => format!("{:.0}% used", ratio * 100.),
            (None, Some(_)) => "Context used".into(),
            (None, None) => "No context used yet".into(),
        };
        let amount = level.used.map(|used| match level.limit {
            Some(limit) => format!(
                "{} / {}",
                context::format_tokens(used),
                context::format_tokens(limit)
            ),
            None => context::format_tokens(used),
        });
        let categories = rows(report);
        let missing = (claude && categories.is_empty()).then_some(if self.context_window.reading {
            "Reading the breakdown…"
        } else if self.busy {
            "The breakdown returns when this turn ends."
        } else {
            "No breakdown is available right now."
        });
        let categories: Vec<_> = categories
            .into_iter()
            .map(|category| {
                let percent = level
                    .limit
                    .filter(|limit| *limit > 0 && !matches!(category.kind, CategoryKind::Deferred))
                    .map_or_else(
                        || "—".into(),
                        |limit| format!("{:.1}%", category.tokens as f64 / limit as f64 * 100.),
                    );
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(8.))
                            .rounded(px(2.))
                            .bg(swatch(category)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(category.name.clone()),
                    )
                    .child(
                        div()
                            .text_color(content(0.55))
                            .child(context::format_tokens(category.tokens)),
                    )
                    .child(div().w(px(44.)).text_right().child(percent))
            })
            .collect();
        let lists: Vec<_> = report
            .into_iter()
            .flat_map(|report| {
                [
                    ("Memory files", &report.memory_files),
                    ("Custom agents", &report.agents),
                    ("Skills", &report.skills),
                ]
            })
            .enumerate()
            .filter(|(_, (_, entries))| !entries.is_empty())
            .map(|(ix, (name, entries))| self.context_list(ix, name, entries, cx))
            .collect();
        let until: Option<String> = limits
            .and_then(|report| report.threshold)
            .zip(level.used)
            .map(|(threshold, used)| {
                if used >= threshold {
                    "Compacts on the next message".into()
                } else {
                    format!(
                        "{} until auto-compact",
                        context::format_tokens(threshold - used)
                    )
                }
            });
        let compact = provider::supports_compact(Kind::from_id(&self.summary.provider))
            .then(|| self.compact_button(cx));
        let segments = segments(report, level);
        let this = cx.entity().downgrade();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(content(1.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Context"),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(8.))
                    .child(headline)
                    .children(amount.map(|amount| div().text_color(content(0.55)).child(amount))),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(content(0.1))
                    .flex()
                    .gap(px(1.))
                    .children(segments.into_iter().map(|(color, width)| {
                        div().h_full().w(relative(width)).rounded(px(2.)).bg(color)
                    })),
            )
            .when(claude, |d| {
                d.child(self.auto_compact_section(level, limits, cx))
            })
            .when(!categories.is_empty(), |d| {
                d.child(div().flex().flex_col().gap(px(4.)).children(categories))
            })
            .when(!lists.is_empty(), |d| {
                d.child(div().flex().flex_col().children(lists))
            })
            .children(missing.map(|missing| {
                div()
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .child(missing)
            }));
        let compacted = self
            .context_window
            .compacted_at
            .map(|at| compacted_label(at, socode_core::time::now_ms()));
        let footer = (until.is_some() || compact.is_some() || compacted.is_some()).then(|| {
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .border_t_1()
                .border_color(content(0.08))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(content(1.))
                .child(
                    div()
                        .min_w_0()
                        .children(until.map(|until| div().text_color(content(0.7)).child(until)))
                        .children(compacted.map(|compacted| {
                            div()
                                .text_size(px(11.))
                                .text_color(content(0.45))
                                .child(compacted)
                        })),
                )
                .children(compact)
        });
        popover("context-window", Anchor::Slot(self.context_anchor.clone()))
            .side(Side::Top)
            .align(Align::End)
            .width(340.)
            .max_height(560.)
            .when_some(self.context_window.sizes.as_ref(), |p, (menu, _)| {
                p.ignore(menu.read(cx).surface_region())
            })
            .on_dismiss(move |window, cx| {
                let _ = this.update(cx, |this, cx| this.close_context_window(window, cx));
            })
            .child(
                div()
                    .debug_selector(|| "context-window".into())
                    .id("context-window")
                    .role(Role::Dialog)
                    .aria_label("Context window")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("context-window-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .children(footer),
            )
            .into_any_element()
    }

    fn auto_compact_section(
        &self,
        level: Level,
        limits: Option<&Report>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let configured = self.context_window.configured;
        let selected = self.selected_size();
        let off = matches!(configured.fixed, Some(Fixed::Off))
            || limits.is_some_and(|report| report.threshold.is_none());
        let environment = matches!(configured.fixed, Some(Fixed::Environment));
        let version = matches!(configured.fixed, Some(Fixed::Version));
        let pickable = !off && configured.fixed.is_none();
        let value: String = if off {
            "Off".into()
        } else if environment {
            level
                .limit
                .map_or_else(|| "Auto".into(), context::format_tokens)
        } else {
            size_label(selected)
        };
        // The last report is from an agent with another size.
        let waiting = (self.context_window.report.as_ref())
            .is_some_and(|snapshot| snapshot.key.auto_compact != self.settings.auto_compact);
        let note: String = if off {
            "Auto-compact is turned off in Claude Code.".into()
        } else if environment {
            "Set by CLAUDE_CODE_AUTO_COMPACT_WINDOW.".into()
        } else if version {
            format!(
                "Choosing a size needs Claude Code {} or later.",
                auto_compact::SINCE
            )
        } else if waiting && self.busy {
            format!("The running turn keeps its size; {value} applies from the next message.")
        } else if waiting {
            format!("{value} applies from the next message, when the agent restarts.")
        } else {
            "For this chat only. A new size restarts the agent before the next message.".into()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Auto-compact at")
                    .child(
                        div()
                            .id("context-auto-compact")
                            .debug_selector(|| "context-auto-compact".into())
                            .h(px(24.))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(value.clone())
                            .when(pickable, |d| {
                                d.px(px(8.))
                                    .role(Role::Button)
                                    .aria_label(format!("Auto-compact at {value}"))
                                    .aria_expanded(self.context_window.sizes.is_some())
                                    .cursor_pointer()
                                    .bg(content(0.06))
                                    .hover(|s| s.bg(content(0.1)))
                                    .child(icon("chevron-down", 12.))
                                    .child(self.context_window.size_anchor.probe())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_size_menu(window, cx)
                                    }))
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .child(note),
            )
            .into_any_element()
    }

    fn selected_size(&self) -> AutoCompact {
        match auto_compact::selected(self.settings.auto_compact, self.context_window.configured) {
            // A size above the model's window is offered, and ticked, as the window.
            size @ AutoCompact::Tokens(_) => {
                auto_compact::limit(size, None, self.context_model_window())
                    .map_or(size, AutoCompact::Tokens)
            }
            size => size,
        }
    }

    fn size_items(&self) -> Vec<MenuItem> {
        let selected = self.selected_size();
        let used = self.context_level().used.unwrap_or(0);
        // What Claude Code keeps free below the limit before it compacts.
        let buffer = limit_report(self.context_window.report.as_ref(), &self.context_key())
            .and_then(|report| Some(report.limit.saturating_sub(report.threshold?)))
            .unwrap_or(0);
        std::iter::once(AutoCompact::Auto)
            .chain(
                auto_compact::choices(selected, self.context_model_window())
                    .into_iter()
                    .map(AutoCompact::Tokens),
            )
            .map(|size| {
                let now = size != selected
                    && matches!(size, AutoCompact::Tokens(tokens)
                        if auto_compact::would_compact(tokens, used, buffer));
                let action = MenuAction::new(size_id(size), size_label(size))
                    .checked(size == selected)
                    .disabled(now);
                if now {
                    action.value("Would compact now").into()
                } else {
                    action.into()
                }
            })
            .collect()
    }

    fn toggle_size_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((menu, _)) = &self.context_window.sizes {
            menu.update(cx, |menu, cx| menu.finish(MenuEvent::Dismissed, window, cx));
            return;
        }
        let items = self.size_items();
        let selected = size_id(self.selected_size());
        let menu = cx.new(|cx| {
            let mut menu = Menu::new("Auto-compact at", items, window, cx).select_value(&selected);
            menu.set_value_max_width(120., cx);
            menu
        });
        let events = cx.subscribe(&menu, |this, _, event: &MenuEvent, cx| {
            this.context_window.sizes = None;
            if let MenuEvent::Picked(id, _) = event {
                let size = id.parse().map_or(AutoCompact::Auto, AutoCompact::Tokens);
                this.pick_auto_compact(size, cx);
            }
            cx.notify();
        });
        self.context_window.sizes = Some((menu, events));
        cx.notify();
    }

    fn context_list(
        &self,
        ix: usize,
        name: &'static str,
        entries: &[Entry],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.context_window.expanded[ix];
        let header = div()
            .id(("context-list", ix))
            .role(Role::Button)
            .aria_label(format!("{name}, {}", entries.len()))
            .aria_expanded(expanded)
            .cursor_pointer()
            .h(px(24.))
            .rounded_md()
            .flex()
            .items_center()
            .gap(px(4.))
            .hover(|s| s.bg(content(0.06)))
            .child(icon(
                if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.,
            ))
            .child(div().flex_1().child(name))
            .child(
                div()
                    .text_color(content(0.55))
                    .child(entries.len().to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.context_window.expanded[ix] = !this.context_window.expanded[ix];
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .child(header)
            .when(expanded, |d| {
                d.children(entries.iter().enumerate().map(|(row, entry)| {
                    div()
                        .id(SharedString::from(format!("context-entry-{ix}-{row}")))
                        .flex()
                        .gap(px(8.))
                        .py(px(2.))
                        .pl(px(16.))
                        .text_color(content(0.55))
                        .tooltip(tip(entry.name.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                // A path's end names the file.
                                .map(|d| {
                                    if ix == 0 {
                                        d.text_ellipsis_start()
                                    } else {
                                        d.text_ellipsis()
                                    }
                                })
                                .child(entry.name.clone()),
                        )
                        .child(context::format_tokens(entry.tokens))
                }))
            })
            .into_any_element()
    }

    fn compact_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let blocked = if self.busy {
            Some("Wait for the current turn to finish")
        } else if self.summary.provider_id.is_none() {
            Some("Send a message before compacting this chat")
        } else {
            None
        };
        div()
            .id("context-compact")
            .debug_selector(|| "context-compact".into())
            .role(Role::Button)
            .aria_label("Compact session")
            .flex_shrink_0()
            .h(px(24.))
            .px(px(10.))
            .rounded_md()
            .flex()
            .items_center()
            .bg(content(0.1))
            .child("Compact session")
            .map(|d| match blocked {
                Some(why) => d.opacity(0.4).aria_description(why).tooltip(tip(why)),
                None => d
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.15)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_context_window(window, cx);
                        this.compact_context(cx);
                    })),
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};
    use socode_core::store::Store;
    use std::sync::Mutex;

    fn key() -> Key {
        Key {
            provider: "claude".into(),
            model: Some("claude-opus-5-5".into()),
            context: None,
            account: "default".into(),
            auto_compact: None,
        }
    }

    fn category(id: &str, tokens: u64, kind: CategoryKind) -> Category {
        Category {
            id: id.into(),
            name: id.into(),
            tokens,
            kind,
        }
    }

    fn snapshot(used: u64, limit: u64) -> Snapshot {
        Snapshot {
            key: key(),
            used: Some(used),
            report: Report {
                used,
                limit,
                categories: vec![category("messages", used, CategoryKind::Used)],
                ..Default::default()
            },
        }
    }

    fn close(value: Option<f32>, expected: f32) -> bool {
        value.is_some_and(|value| (value - expected).abs() < 0.001)
    }

    #[test]
    fn the_percentage_is_against_the_selected_limit_and_may_pass_it() {
        let under = level(Some(365_000), Some(400_000), &key(), None);
        assert!(close(under.ratio, 0.9125));
        let over = level(Some(452_000), Some(400_000), &key(), None);
        assert!(close(over.ratio, 1.13));
        let bar = segments(None, over);
        assert_eq!(bar.len(), 1);
        assert_eq!(bar[0].1, 1.);
    }

    #[test]
    fn without_a_limit_only_the_use_is_known() {
        let level = level(Some(365_000), None, &key(), None);
        assert_eq!(level.used, Some(365_000));
        assert_eq!(level.limit, None);
        assert_eq!(level.ratio, None);
        assert!(segments(None, level).is_empty());
    }

    #[test]
    fn without_a_breakdown_the_bar_is_one_segment_and_there_are_no_rows() {
        let level = level(Some(100_000), Some(400_000), &key(), None);
        for report in [None, Some(&Report::default())] {
            let bar = segments(report, level);
            assert_eq!(bar.len(), 1);
            assert!(close(Some(bar[0].1), 0.25));
            assert!(rows(report).is_empty());
        }
    }

    #[test]
    fn segments_never_exceed_the_track() {
        let report = Report {
            categories: vec![
                category("messages", 420_000, CategoryKind::Used),
                category("system-tools", 30_000, CategoryKind::Used),
                category("tools-later", 90_000, CategoryKind::Deferred),
                category("buffer", 33_000, CategoryKind::Buffer),
                category("free", 0, CategoryKind::Free),
            ],
            ..Default::default()
        };
        let level = level(Some(450_000), Some(400_000), &key(), None);
        let bar = segments(Some(&report), level);
        assert_eq!(bar.len(), 2);
        assert!(close(Some(bar.iter().map(|(_, width)| width).sum()), 1.));
        let ids: Vec<_> = rows(Some(&report)).iter().map(|row| &row.id).collect();
        assert_eq!(
            ids,
            ["messages", "system-tools", "buffer", "free", "tools-later"]
        );
    }

    #[test]
    fn a_report_for_another_model_or_size_is_ignored() {
        let held = snapshot(200_000, 500_000);
        let used = Some(200_000);
        let same = level(used, Some(400_000), &key(), Some(&held));
        assert_eq!(same.limit, Some(500_000));
        let model = Key {
            model: Some("claude-sonnet-5-6".into()),
            ..key()
        };
        let size = Key {
            auto_compact: Some(AutoCompact::Tokens(400_000)),
            ..key()
        };
        for other in [model, size] {
            let level = level(used, Some(400_000), &other, Some(&held));
            assert_eq!(level.limit, Some(400_000));
            assert!(current_report(Some(&held), &other, used).is_none());
        }
    }

    #[test]
    fn a_stale_breakdown_is_not_shown_but_its_limit_holds() {
        let held = snapshot(200_000, 500_000);
        assert!(current_report(Some(&held), &key(), Some(250_000)).is_none());
        let level = level(Some(250_000), Some(400_000), &key(), Some(&held));
        assert_eq!(level.used, Some(250_000));
        assert_eq!(level.limit, Some(500_000));
    }

    #[test]
    fn the_newest_finished_compaction_is_dated() {
        let row = |at: u64, state: ToolState| {
            let mut tool = ToolCall::new(&format!("native-compaction-{at}-1"), "contextCompaction");
            tool.state = state;
            socode_core::transcript::Row {
                role: "tool".into(),
                text: serde_json::to_string(&tool).unwrap(),
                first: true,
                sent_at: None,
            }
        };
        let mut rows = vec![
            row(1_000, ToolState::Completed),
            row(2_000, ToolState::Completed),
            row(3_000, ToolState::Failed),
        ];
        assert_eq!(compacted_at(&rows), Some(2_000));
        rows[1].sent_at = Some(2_500);
        assert_eq!(compacted_at(&rows), Some(2_500));
        assert_eq!(compacted_at(&rows[2..]), None);
        assert_eq!(compacted_label(1_000, 1_000), "Compacted just now");
        assert_eq!(compacted_label(1_000, 301_000), "Compacted 5m ago");
    }

    fn open(
        provider: &str,
        cx: &mut TestAppContext,
    ) -> (WindowHandle<Conversation>, Arc<Mutex<Store>>) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create(provider, "/missing/context-window").unwrap();
        let store = Arc::new(Mutex::new(store));
        let held = store.clone();
        let window = cx.update(|cx| {
            cx.set_reduce_motion(true);
            input::bind(cx);
            crate::popover::bind(cx);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, held, cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view.context = Some(context::Usage {
                        used: 365_000,
                        window: Some(1_000_000),
                    });
                    view
                })
            })
            .unwrap()
        });
        (window, store)
    }

    fn click(visual: &mut VisualTestContext, selector: &'static str) {
        visual.run_until_parked();
        let bounds = visual.debug_bounds(selector).unwrap();
        visual.simulate_click(bounds.center(), Default::default());
        visual.run_until_parked();
    }

    #[gpui::test]
    fn a_picked_size_is_saved_and_moves_the_gauge(cx: &mut TestAppContext) {
        let (window, store) = open("claude", cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        click(visual, "context-meter");
        let placed = visual.debug_bounds("context-window").unwrap();
        click(visual, "context-auto-compact");
        assert_eq!(visual.debug_bounds("context-window"), Some(placed));
        click(visual, "menu-action-300000");
        assert!(visual.debug_bounds("menu-action-300000").is_some());
        window
            .update(visual, |view, _, _| {
                assert_eq!(view.settings.auto_compact, None);
            })
            .unwrap();
        click(visual, "menu-action-400000");
        assert!(visual.debug_bounds("menu-action-400000").is_none());
        assert!(visual.debug_bounds("context-window").is_some());
        let id = window
            .update(visual, |view, _, _| {
                assert_eq!(
                    view.settings.auto_compact,
                    Some(AutoCompact::Tokens(400_000))
                );
                let level = view.context_level();
                assert_eq!(level.used, Some(365_000));
                assert_eq!(level.limit, Some(400_000));
                view.summary.id
            })
            .unwrap();
        let saved = locked(&store).unwrap().agent_settings(id).unwrap().unwrap();
        assert_eq!(saved.auto_compact, Some(AutoCompact::Tokens(400_000)));
        click(visual, "context-meter");
        assert!(visual.debug_bounds("context-window").is_none());
    }

    #[gpui::test]
    fn the_size_menu_closes_before_the_window(cx: &mut TestAppContext) {
        let (window, _) = open("claude", cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |view, _, _| {
                view.settings.auto_compact = Some(AutoCompact::Tokens(500_000));
                view.busy = true;
            })
            .unwrap();
        let shown = |visual: &mut VisualTestContext| {
            visual.run_until_parked();
            (
                visual.debug_bounds("menu-action-500000").is_some(),
                visual.debug_bounds("context-window").is_some(),
            )
        };
        click(visual, "context-meter");
        click(visual, "context-auto-compact");
        assert_eq!(shown(visual), (true, true));
        click(visual, "context-auto-compact");
        assert_eq!(shown(visual), (false, true));

        click(visual, "context-auto-compact");
        let title = visual.debug_bounds("context-window").unwrap().origin;
        visual.simulate_click(title + gpui::point(px(20.), px(20.)), Default::default());
        assert_eq!(shown(visual), (false, true));

        click(visual, "context-auto-compact");
        visual.simulate_keystrokes("escape");
        assert_eq!(shown(visual), (false, true));

        click(visual, "context-auto-compact");
        visual.simulate_keystrokes("up enter");
        assert_eq!(shown(visual), (false, true));
        window
            .update(visual, |view, _, cx| {
                assert_eq!(
                    view.settings.auto_compact,
                    Some(AutoCompact::Tokens(1_000_000))
                );
                view.stop_by_user(cx);
                assert!(view.busy && !view.stopping);
            })
            .unwrap();
        assert_eq!(shown(visual), (false, false));
    }

    #[gpui::test]
    fn another_agent_offers_no_auto_compact(cx: &mut TestAppContext) {
        let (window, _) = open("codex", cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        click(visual, "context-meter");
        assert!(visual.debug_bounds("context-window").is_some());
        assert!(visual.debug_bounds("context-auto-compact").is_none());
        // What Escape reaches.
        window
            .update(visual, |view, _, cx| view.stop_by_user(cx))
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("context-window").is_none());
    }
}
