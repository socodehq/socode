//! Messages the agent holds but has not read yet. They wait under the turn
//! that is still working, dimmed, and join the conversation once read.
use super::*;

/// A message sent mid-turn that the agent reads after its current step.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WaitingMessage {
    pub id: String,
    pub text: SharedString,
    pub attachments: Vec<std::path::PathBuf>,
    /// The agent has it, so it can be asked to give it back.
    pub can_take_back: bool,
}

/// Lines a waiting bubble shows; the whole text follows once it is read.
const LINES: usize = 6;

impl TranscriptView {
    pub(crate) fn set_waiting(&mut self, waiting: Vec<WaitingMessage>, cx: &mut Context<Self>) {
        if self.waiting == waiting {
            return;
        }
        if self.visible && !cx.reduce_motion() {
            let now = Instant::now();
            for message in &waiting {
                if !self.waiting.iter().any(|old| old.id == message.id) {
                    self.pending_entrances.insert(message.id.clone(), now);
                }
            }
            self.follow.until = Some(now + std::time::Duration::from_millis(1200));
        }
        self.waiting = waiting;
        self.list
            .remeasure_items(self.footer_ix()..self.footer_ix() + 1);
        cx.notify();
    }
    #[cfg(test)]
    pub(crate) fn waiting_texts(&self) -> Vec<String> {
        self.waiting.iter().map(|m| m.text.to_string()).collect()
    }
    /// Whether a prompt that just arrived is one that waited here while the
    /// person scrolled away. It must not pull them back down.
    pub(super) fn read_out_of_sight(&self) -> bool {
        !self.waiting.is_empty() && !self.list.is_following_tail()
    }
    pub(super) fn waiting_height(&mut self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let Some(mut stack) = self.waiting_stack(cx) else {
            return 0.;
        };
        f32::from(
            stack
                .layout_as_root(
                    size(
                        AvailableSpace::Definite(self.viewport.size.width),
                        AvailableSpace::MinContent,
                    ),
                    window,
                    cx,
                )
                .height,
        )
    }
    pub(super) fn waiting_stack(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.waiting.is_empty() {
            return None;
        }
        let messages = self.waiting.clone();
        let agent = socode_core::provider::Kind::parse(&self.provider)
            .map_or("The agent", |kind| kind.label());
        let caption = format!(
            "{agent} reads {} after the current step",
            if messages.len() == 1 { "this" } else { "these" }
        );
        let bubbles: Vec<_> = messages
            .iter()
            .map(|message| self.waiting_bubble(message, cx))
            .collect();
        Some(
            div()
                .id("waiting-messages")
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(COLUMN))
                        .min_w_0()
                        .pl(px(56.))
                        .pr(px(COLUMN_PAD))
                        .pt_3()
                        .pb_2()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(6.))
                        .children(bubbles)
                        .child(
                            div()
                                .id("waiting-caption")
                                .role(Role::Status)
                                .aria_label(caption.clone())
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .px_1()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(content(0.5))
                                .child(icon("clock", 12.))
                                .child(caption),
                        ),
                )
                .into_any_element(),
        )
    }
    fn waiting_bubble(
        &mut self,
        message: &WaitingMessage,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (mut opacity, mut rise) = (1., 0.);
        if let Some(born) = self.pending_entrances.get(&message.id)
            && !cx.reduce_motion()
        {
            let elapsed = born.elapsed().as_secs_f32();
            opacity = crate::reveal::bezier((elapsed / 0.36).min(1.), 0.22, 1., 0.36, 1.);
            rise = 16. * (1. - opacity);
        }
        let files = attachments::Attachment::from_paths(&message.attachments);
        let numbered = attachments::numbers_images(&files, &message.text);
        let files = (!files.is_empty())
            .then(|| self.attachment_row(&files, &format!("waiting-{}", message.id), numbered, cx));
        let id = message.id.clone();
        div()
            .id(SharedString::from(format!("waiting-{}", message.id)))
            .role(Role::Group)
            .aria_label(format!("Waiting message: {}", message.text))
            .relative()
            .top(px(rise))
            .opacity(opacity)
            .max_w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .when(message.can_take_back, |d| {
                d.child(
                    crate::theme::icon_button(
                        "take-back-message",
                        "Take back and edit",
                        "pencil-edit",
                    )
                    .flex_shrink_0()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ResponseRequest::TakeBack { id: id.clone() })
                    })),
                )
            })
            .child(
                div()
                    .max_w(px(576.))
                    .min_w_0()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(content(0.08))
                    .bg(crate::theme::draft_bubble_fill())
                    .px_3()
                    .py_2()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(content(0.65))
                    .children(files.map(|files| {
                        div()
                            .when(!message.text.is_empty(), |d| d.mb_2())
                            .child(files)
                    }))
                    .when(!message.text.is_empty(), |d| {
                        d.child(div().line_clamp(LINES).child(message.text.clone()))
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, point};

    fn row(role: &str, text: &str) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
        }
    }
    fn waiting(text: &str) -> WaitingMessage {
        WaitingMessage {
            id: text.into(),
            text: text.to_owned().into(),
            attachments: Vec::new(),
            can_take_back: true,
        }
    }
    fn open(cx: &mut TestAppContext, answer: &str) -> gpui::WindowHandle<TranscriptView> {
        let rows = vec![row("user", "Question"), row("assistant", answer)];
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(900.), px(600.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut view = TranscriptView::new();
                        view.streaming(true, cx);
                        view.patch(0, rows, cx);
                        view
                    })
                },
            )
            .unwrap()
        })
    }

    /// Draws `messages` and returns the chat's footer and scrollable heights.
    fn drawn(
        window: gpui::WindowHandle<TranscriptView>,
        cx: &mut VisualTestContext,
        messages: &[&str],
    ) -> (f32, f32) {
        let messages = messages.iter().map(|text| waiting(text)).collect();
        window
            .update(cx, |view, _, cx| view.set_waiting(messages, cx))
            .unwrap();
        for _ in 0..3 {
            cx.refresh().unwrap();
            cx.run_until_parked();
        }
        window
            .update(cx, |view, _, _| {
                let footer = view.list.bounds_for_item(view.footer_ix()).unwrap();
                (
                    f32::from(footer.size.height),
                    f32::from(view.list.max_offset_for_scrollbar().y),
                )
            })
            .unwrap()
    }

    #[gpui::test]
    fn waiting_messages_use_blank_space_before_they_grow_the_chat(cx: &mut TestAppContext) {
        let window = open(cx, "Short");
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let blank = drawn(window, cx, &[]);
        assert_eq!(drawn(window, cx, &["One", "Two"]), blank);

        window
            .update(cx, |view, _, cx| {
                let answer = "A long answer.\n\n".repeat(80);
                view.patch(1, vec![row("assistant", &answer)], cx)
            })
            .unwrap();
        let (none, _) = drawn(window, cx, &[]);
        assert_eq!(none, BOTTOM_INSET);
        let (one, _) = drawn(window, cx, &["One"]);
        assert!(one > none + 40., "a bubble and its caption: {one}");
        let (two, _) = drawn(window, cx, &["One", "Two"]);
        assert!(two > one + 30., "{one} -> {two}");
        assert_eq!(drawn(window, cx, &[]).0, none);
    }

    #[gpui::test]
    fn a_message_read_while_scrolled_away_leaves_the_view_alone(cx: &mut TestAppContext) {
        for (scrolled, anchor) in [(true, 0), (false, 2)] {
            let window = open(cx, &"A long answer.\n\n".repeat(80));
            let cx = &mut VisualTestContext::from_window(window.into(), cx);
            drawn(window, cx, &["Next"]);
            window
                .update(cx, |view, _, cx| {
                    if scrolled {
                        view.list.scroll_by(px(-300.));
                        view.list.pause_following_tail();
                    }
                    view.patch(2, vec![row("user", "Next"), row("assistant", "")], cx);
                    assert_eq!(view.anchor_turn, Some(anchor));
                    assert_eq!(view.list.is_following_tail(), !scrolled);
                })
                .unwrap();
        }
    }
}
