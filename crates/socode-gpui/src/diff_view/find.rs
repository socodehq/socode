//! Find in a diff: plain text, whatever its case, over the lines of every
//! file, collapsed ones included.

use super::*;
use gpui::Entity;
use regex::RegexBuilder;

pub(super) const FIND_CONTEXT: &str = "DiffFind";

/// A match: its file, its row in that file's body, the lane and its columns.
/// `block` and `line` name the line itself, which keeps its place when the
/// rows are numbered anew (split, whole file).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct Found {
    pub file: usize,
    pub row: usize,
    pub side: usize,
    pub start: usize,
    pub end: usize,
    pub block: usize,
    pub line: usize,
}

pub(super) struct Find {
    pub field: Entity<Input>,
    pub open: bool,
    /// In the order the rows show them.
    pub matches: Vec<Found>,
    pub current: usize,
    _subscriptions: [Subscription; 2],
}

impl Find {
    pub(super) fn new(cx: &mut Context<DiffView>) -> Self {
        let field = cx.new(|cx| Input::field("Find", "Find", content(0.35), cx));
        let subscriptions = [
            cx.subscribe(&field, |this, _, _: &input::Changed, cx| {
                this.search(cx);
                this.show_found(cx);
            }),
            cx.subscribe(&field, |this, _, _: &input::Submitted, cx| {
                this.step_find(false, cx)
            }),
        ];
        Self {
            field,
            open: false,
            matches: Vec::new(),
            current: 0,
            _subscriptions: subscriptions,
        }
    }
}

impl DiffView {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = true;
        let query = self.find.field.read(cx).content.len();
        (self.find.field).update(cx, |field, cx| field.select_range(0..query, cx));
        window.focus(&self.find.field.focus_handle(cx), cx);
        self.search(cx);
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.matches.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Finds the matches again, keeping the current one where it was.
    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        if !self.find.open {
            return;
        }
        let query = self.find.field.read(cx).content.to_string();
        let previous = self.find.matches.get(self.find.current).copied();
        self.find.matches = self.find_matches(&query);
        let at = |m: &Found| (m.file, m.block, m.line, m.start);
        self.find.current = previous
            .and_then(|p| {
                let matches = &self.find.matches;
                (matches.iter().position(|m| at(m) == at(&p)))
                    .or_else(|| matches.iter().position(|m| at(m) >= at(&p)))
            })
            .unwrap_or(0);
        cx.notify();
    }

    fn find_matches(&self, query: &str) -> Vec<Found> {
        if query.is_empty() {
            return Vec::new();
        }
        let Ok(pattern) = RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (file, f) in self.files.iter().enumerate() {
            let Some(body) = self.bodies.get(&f.id) else {
                continue;
            };
            for (row, r) in body.rows.iter().enumerate() {
                let (block, sides) = match r.kind {
                    RowKind::Line { block, line, .. } => (block, [Some(line), None]),
                    RowKind::Pair { block, left, right } => (block, [left, right]),
                    _ => continue,
                };
                for (side, index) in sides.into_iter().enumerate() {
                    let Some((index, line)) =
                        index.and_then(|l| Some((l, body.blocks.get(block)?.lines().get(l)?)))
                    else {
                        continue;
                    };
                    let text: &str = line.text.as_ref();
                    out.extend(pattern.find_iter(text).map(|m| Found {
                        file,
                        row,
                        side,
                        start: columns_of(&text[..m.start()]),
                        end: columns_of(&text[..m.end()]),
                        block,
                        line: index,
                    }));
                }
            }
        }
        out
    }

    pub(super) fn step_find(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let count = self.find.matches.len();
        if count == 0 {
            return;
        }
        self.find.current = (self.find.current + if backwards { count - 1 } else { 1 }) % count;
        self.show_found(cx);
    }

    /// Opens the current match's file and scrolls the match into view.
    pub(super) fn show_found(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.find.matches.get(self.find.current).map(|m| m.file) else {
            return;
        };
        if self.open.insert(self.files[file].id.clone()) {
            self.rebuild(cx);
        }
        let Some(found) = self.find.matches.get(self.find.current).copied() else {
            return;
        };
        let ix = self.file_rows[found.file] + 1 + found.row;
        let height = self.viewport.get().map_or(300., |b| b.size.height.as_f32());
        let top = self.top_px();
        // The pinned file header covers the top of the list.
        if self.offsets[ix] < top + FILE_HEADER || self.offsets[ix + 1] > top + height {
            self.scroll_to_px(self.offsets[ix] - height / 2.);
        }
        let width = self.char_width.get().unwrap_or(7.5);
        let (left, right) = (found.start as f32 * width, found.end as f32 * width + 24.);
        let lane = self.lane_width();
        if lane > 0. && (left < self.scroll_x || right > self.scroll_x + lane) {
            self.scroll_x = left - lane / 3.;
            self.clamp_scroll_x();
        }
        self.pending = None;
        cx.notify();
    }

    /// The matches in row `ix`'s lane `side`, as columns, and whether each
    /// is the current one.
    pub(super) fn found_in(
        &self,
        ix: usize,
        file: usize,
        side: usize,
    ) -> Vec<(usize, usize, bool)> {
        let Some(row) = (self.file_rows.get(file)).and_then(|&start| ix.checked_sub(start + 1))
        else {
            return Vec::new();
        };
        let key = (file, row, side);
        let matches = &self.find.matches;
        let first = matches.partition_point(|m| (m.file, m.row, m.side) < key);
        (matches[first..].iter())
            .take_while(|m| (m.file, m.row, m.side) == key)
            .enumerate()
            .map(|(i, m)| (m.start, m.end, first + i == self.find.current))
            .collect()
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.find.open {
            return None;
        }
        let empty = self.find.field.read(cx).content.is_empty();
        let count = self.find.matches.len();
        let bad = !empty && count == 0;
        let status = if empty {
            String::new()
        } else if bad {
            "No results".into()
        } else {
            format!("{} of {count}", self.find.current + 1)
        };
        let alert: Hsla = rgb(0xf87171).into();
        Some(
            div()
                .id("diff-find-bar")
                .debug_selector(|| "diff-find-bar".into())
                .key_context(FIND_CONTEXT)
                .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.step_find(true, cx)))
                .on_action(
                    cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)),
                )
                .h(px(34.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .border_b_1()
                .border_color(stroke())
                // The diff below takes the keyboard on a press; the bar keeps it.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .h(px(26.))
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .items_center()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(if bad {
                            alert.opacity(0.55)
                        } else {
                            content(0.1)
                        })
                        .bg(content(0.06))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                window.focus(&this.find.field.focus_handle(cx), cx)
                            }),
                        )
                        .child(div().flex_1().min_w_0().child(self.find.field.clone()))
                        .child(
                            div()
                                .debug_selector(|| "diff-find-status".into())
                                .text_size(px(11.))
                                .text_color(if bad { alert } else { content(0.45) })
                                .child(status),
                        ),
                )
                .child(
                    icon_button_enabled(
                        "diff-find-previous",
                        "Previous Match (⇧↩)",
                        "chevron-up",
                        count > 0,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(true, cx))),
                )
                .child(
                    icon_button_enabled(
                        "diff-find-next",
                        "Next Match (↩)",
                        "chevron-down",
                        count > 0,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(false, cx))),
                )
                .child(
                    icon_button("diff-find-close", "Close (Esc)", "x")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                )
                .into_any_element(),
        )
    }
}
