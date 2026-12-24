//! `socode://prompt?text=…`: another app or a website ("Open in SOCode" on
//! the documentation) starts a session with a prompt. The text only ever
//! waits in a new session's composer: sending it takes the user, since any
//! page can make such a link. `socode://plugins/…` is the plugin store's
//! (`plugin_store::links`); every other `socode://` address is the in-app
//! browser's own and is refused here.
use super::Shell;
use crate::modes::AppMode;
use gpui::{App, Context, Global, Window};

/// The prompt that came before a window could show it.
#[derive(Default)]
struct Waiting(Option<String>);
impl Global for Waiting {}

/// In bytes, with every character of the longest prompt escaped.
const MAX_LINK: usize = 64 * 1024;
/// In characters.
const MAX_PROMPT: usize = 4000;

/// The prompt `url` carries. `None` for anything else, and for a prompt that
/// is empty or too long.
pub(crate) fn parse(url: &str) -> Option<String> {
    let url = url.trim();
    if url.len() > MAX_LINK {
        return None;
    }
    let url = url::Url::parse(url).ok()?;
    let plain = url.username().is_empty() && url.password().is_none() && url.port().is_none();
    if url.scheme() != "socode"
        || !url.host_str()?.eq_ignore_ascii_case("prompt")
        || !matches!(url.path(), "" | "/")
        || !plain
    {
        return None;
    }
    let (_, text) = url.query_pairs().find(|(name, _)| name == "text")?;
    let text = visible(&text.replace("\r\n", "\n"));
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= MAX_PROMPT).then(|| text.to_owned())
}

/// `text` without the characters that would not show in the composer, so
/// what the user reads there is all an agent gets.
fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| match c {
            '\n' | '\t' => true,
            // Soft hyphen, zero widths, direction marks and overrides. The
            // joiners (200C, 200D) stay: emoji and some scripts need them.
            '\u{ad}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => false,
            // Tags and the supplementary variation selectors.
            '\u{e0000}'..='\u{e0fff}' => false,
            c => !c.is_control(),
        })
        .collect()
}

/// Keeps `prompt` for the window's next frame; the last one wins.
pub(crate) fn queue(prompt: String, cx: &mut App) {
    cx.default_global::<Waiting>().0 = Some(prompt);
    cx.refresh_windows();
}

/// The prompt that waits, once.
fn take(cx: &mut App) -> Option<String> {
    cx.try_global::<Waiting>()?.0.as_ref()?;
    cx.global_mut::<Waiting>().0.take()
}

impl Shell {
    /// Shows the prompt a link brought, if one waits. While the onboarding
    /// covers the window it keeps waiting.
    pub(super) fn follow_prompt_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.is_some() {
            return;
        }
        let Some(prompt) = take(cx) else {
            return;
        };
        let this = cx.entity();
        window.defer(cx, move |window, cx| {
            this.update(cx, |this, cx| this.start_with_draft(prompt, window, cx));
        });
    }

    /// A new session of the current project with `prompt` unsent in its
    /// composer.
    fn start_with_draft(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.set_mode(AppMode::Dev, window, cx);
        self.next_session_draft = Some(prompt);
        self.new_chat(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::browser_links::open_external;
    use gpui::{AppContext, TestAppContext, WindowHandle};
    use socode_core::store::Store;
    use std::sync::{Arc, Mutex};

    const LINK: &str = "socode://prompt?text=Read+https%3A%2F%2Fsocode.dev%2Fdocs.md%2C+please.";
    const PROMPT: &str = "Read https://socode.dev/docs.md, please.";

    #[test]
    fn only_prompt_links_are_taken() {
        assert_eq!(parse(LINK).as_deref(), Some(PROMPT));
        assert_eq!(
            parse("SOCODE://Prompt/?from=web&text=a%20b%0D%0Ac#x").as_deref(),
            Some("a b\nc")
        );
        for url in [
            "socode://prompt",
            "socode://prompt?text=",
            "socode://prompt?text=%20%0A",
            "socode://prompt?q=hello",
            "socode://prompt/send?text=hello",
            "socode://user@prompt?text=hello",
            "socode://prompt:80?text=hello",
            "socode://prompt.example.com?text=hello",
            "socode://settings?text=hello",
            "socode://plugins/socode/excalidraw?text=hello",
            "socode:prompt?text=hello",
            "https://prompt?text=hello",
            "",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
    }

    #[test]
    fn a_prompt_too_long_is_refused() {
        let link = |n: usize| format!("socode://prompt?text={}", "a".repeat(n));
        assert!(parse(&link(MAX_PROMPT)).is_some());
        assert!(parse(&link(MAX_PROMPT + 1)).is_none());
        assert!(parse(&link(MAX_LINK)).is_none());
    }

    #[test]
    fn characters_that_do_not_show_are_dropped() {
        assert_eq!(
            visible(
                "a\u{200b}b\u{202e}c\u{e0041}d\u{1b}[0m\te\u{feff}\n\u{1f469}\u{200d}\u{1f4bb}"
            ),
            "abcd[0m\te\n\u{1f469}\u{200d}\u{1f4bb}"
        );
    }

    /// The composer of the session in front.
    fn composer(window: WindowHandle<Shell>, cx: &mut TestAppContext) -> String {
        window
            .update(cx, |shell, _, cx| {
                let id = shell.workspace.active.expect("a session is in front");
                let view = shell.sessions.get(&id).expect("it is loaded").read(cx);
                assert!(!view.busy, "nothing was sent");
                view.input.read(cx).content.to_string()
            })
            .unwrap()
    }

    fn follow(url: &str, cx: &mut TestAppContext) {
        cx.update(|cx| open_external(vec![url.to_owned()], cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_link_waits_unsent_in_a_new_session(cx: &mut TestAppContext) {
        let (window, a, b) = crate::shell::tests::window(cx);
        // Over the settings, too.
        window
            .update(cx, |shell, window, cx| {
                shell.open_settings(crate::settings::Section::Appearance, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        follow(LINK, cx);
        assert_eq!(composer(window, cx), PROMPT);
        let first = window
            .update(cx, |shell, _, _| {
                assert!(!shell.settings_in_front());
                shell.workspace.active.unwrap()
            })
            .unwrap();
        assert!(first != a && first != b);
        // Another link leaves that draft alone.
        follow("socode://prompt?text=Second", cx);
        assert_eq!(composer(window, cx), "Second");
        window
            .update(cx, |shell, _, cx| {
                let kept = shell.sessions[&first].read(cx).input.read(cx);
                assert_eq!(kept.content.as_ref(), PROMPT);
            })
            .unwrap();
        // An address of the in-app browser does nothing.
        let sessions = |cx: &mut TestAppContext| {
            window
                .update(cx, |shell, _, _| shell.session_summaries.len())
                .unwrap()
        };
        let before = sessions(cx);
        follow("socode://settings?text=hello", cx);
        assert_eq!(sessions(cx), before);
        assert!(
            cx.update(|cx| crate::shell::browser_links::queued(cx))
                .is_empty()
        );
    }

    #[gpui::test]
    fn a_link_that_starts_the_app_waits_for_its_window(cx: &mut TestAppContext) {
        follow(LINK, cx);
        let store = Arc::new(Mutex::new(
            Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        let mut state = crate::workspace::Workspace::default();
        state.add_project("/work/a");
        let saved = serde_json::to_string(&state).unwrap();
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Shell::new(store, Vec::new(), "/work/a".into(), Some(saved), cx))
            })
            .unwrap()
        });
        cx.refresh().unwrap();
        cx.run_until_parked();
        assert_eq!(composer(window, cx), PROMPT);
    }
}
