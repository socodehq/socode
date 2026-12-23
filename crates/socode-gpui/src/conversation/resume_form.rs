//! The field above the composer's recent prompts: a session that began
//! outside the app (a terminal, another editor), by its id. The shell looks
//! for it and opens it (`shell/resume_session.rs`).
use super::*;
use crate::input::{self, Input};

/// The composer asks for the provider's own session `id`.
pub(crate) struct ResumeSession {
    pub(crate) id: String,
    /// Where to say why the session cannot be opened.
    pub(crate) form: gpui::WeakEntity<ResumeForm>,
}
impl EventEmitter<ResumeSession> for Conversation {}

/// A session id as the providers write it: a UUID, in lower case. `None`
/// for anything else.
fn parse_session_id(text: &str) -> Option<String> {
    let id = text.trim().to_ascii_lowercase();
    let parts: Vec<&str> = id.split('-').collect();
    (parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_hexdigit())))
    .then_some(id)
}

pub(crate) struct ResumeForm {
    chat: gpui::WeakEntity<Conversation>,
    pub(crate) input: Entity<Input>,
    pub(crate) error: Option<SharedString>,
    _events: Vec<Subscription>,
}
impl ResumeForm {
    pub(super) fn new(chat: gpui::WeakEntity<Conversation>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| Input::field("Session ID", "Session ID", content(0.35), cx));
        let events = vec![
            cx.subscribe(&input, |this, _, _: &input::Submitted, cx| this.submit(cx)),
            cx.subscribe(&input, |this, _, _: &input::Changed, cx| {
                if this.error.take().is_some() {
                    cx.notify();
                }
            }),
        ];
        Self {
            chat,
            input,
            error: None,
            _events: events,
        }
    }
    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = parse_session_id(&self.input.read(cx).content) else {
            self.refuse(
                "Enter a session ID such as 123e4567-e89b-42d3-a456-426614174000.",
                cx,
            );
            return;
        };
        let form = cx.weak_entity();
        let _ = self
            .chat
            .update(cx, |_, cx| cx.emit(ResumeSession { id, form }));
    }
    pub(crate) fn refuse(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }
}
impl Render for ResumeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_1()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .debug_selector(|| "resume-session-field".into())
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(7.))
                            .border_1()
                            .border_color(content(0.12))
                            .bg(content(0.04))
                            .child(div().flex_1().min_w_0().child(self.input.clone())),
                    )
                    .child(
                        crate::modal::primary_button("resume-confirm", "Resume")
                            .debug_selector(|| "resume-confirm".into())
                            .flex_shrink_0()
                            .h(px(28.))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .id("resume-session-error")
                    .debug_selector(|| "resume-session-error".into())
                    .role(Role::Alert)
                    .px(px(2.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(gpui::rgb(0xf87171))
                    .child(error)
            }))
    }
}

impl Conversation {
    /// The session asked for is open: its menu has nothing left to say.
    pub(crate) fn close_history_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu_is(ComposerMenu::History) {
            self.menu = None;
            cx.notify();
        }
    }
    /// Opens the recent prompts and returns the field above them.
    #[cfg(test)]
    pub(crate) fn open_resume_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ResumeForm> {
        if !self.menu_is(ComposerMenu::History) {
            self.toggle_menu(ComposerMenu::History, window, cx);
        }
        self.resume_form(cx).expect("the field is there")
    }
    /// The field above the recent prompts, while they are open.
    pub(crate) fn resume_form(&self, cx: &gpui::App) -> Option<Entity<ResumeForm>> {
        let menu = self.menu.as_ref()?.menu.read(cx);
        match menu.items().first()? {
            MenuItem::Custom(view, _) => view.clone().downcast().ok(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_uuid_is_a_session_id() {
        const ID: &str = "123e4567-e89b-42d3-a456-426614174000";
        assert_eq!(parse_session_id(&format!("  {ID}\n")).as_deref(), Some(ID));
        assert_eq!(
            parse_session_id(&ID.to_uppercase()).as_deref(),
            Some(ID),
            "any letter case is the same id"
        );
        for malformed in [
            "",
            "   ",
            "123e4567",
            "123e4567-e89b-42d3-a456-42661417400",
            "123e4567-e89b-42d3-a456-42661417400g",
            "123e4567e89b42d3a456426614174000",
            "--resume 123e4567-e89b-42d3-a456-426614174000",
        ] {
            assert_eq!(parse_session_id(malformed), None, "{malformed:?}");
        }
    }
}
