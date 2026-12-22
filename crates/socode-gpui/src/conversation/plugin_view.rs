//! What a plugin's `AgentView` reads of a conversation
//! (`plugin_views/render/agent.rs`, docs/native/plugins/ui.md §7.6), and the
//! follow-up it sends. The agent view draws its own compact card from these;
//! the conversation itself is drawn only where the app draws it.
use super::*;
use socode_core::tool::{ToolCall, ToolState};
use socode_core::transcript::Row;

/// What an `AgentView` shows of a conversation's latest turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LatestTurn {
    /// The turn's newest assistant reply, its last `max` bytes at most.
    pub reply: String,
    /// The reply's start was cut off.
    pub cut: bool,
    /// The tool running now: its name and a one-line summary.
    pub tool: Option<(String, String)>,
    /// An error ended the turn.
    pub failed: bool,
}

impl Conversation {
    /// Changes whenever the transcript or the run does: an agent view reads
    /// the latest turn again only then.
    pub(crate) fn plugin_view_mark(&self, cx: &gpui::App) -> (usize, usize, bool) {
        let (rows, bytes) = self.transcript.read(cx).activity_mark();
        (rows, bytes, self.responding())
    }

    /// The latest turn, its reply cut to its last `max` bytes.
    pub(crate) fn plugin_view_turn(&self, max: usize, cx: &gpui::App) -> LatestTurn {
        let cwd = self
            .settings
            .worktree_cwd
            .as_deref()
            .unwrap_or(&self.summary.cwd);
        latest_turn(
            self.transcript.read(cx).source_rows(),
            max,
            self.responding(),
            Some(cwd),
        )
    }

    /// The model as the composer names it.
    pub(crate) fn plugin_view_model(&self) -> SharedString {
        self.model_label()
    }

    /// The approval the conversation asks about first, which its own shelf
    /// shows; answered with [`Conversation::decide_notification_request`].
    pub(crate) fn plugin_view_approval(&self) -> Option<&Approval> {
        self.approvals.front()
    }

    /// A question waits for the user's answer (only the conversation can
    /// take it).
    pub(crate) fn plugin_view_question(&self) -> bool {
        !self.questions.is_empty()
    }

    /// Its history is not in memory (never loaded, or unloaded to save
    /// memory).
    pub(crate) fn plugin_view_history_missing(&self) -> bool {
        !self.history_loaded()
    }

    /// Sends a follow-up typed in an `AgentView` the way `agents.send` does
    /// (`shell/plugin_agents.rs`): not to an archived conversation nor over
    /// an unsent draft; now if the conversation is ready, else once its
    /// history is in.
    pub(crate) fn plugin_view_send(
        &mut self,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.summary.archived {
            return Err("The conversation is archived".into());
        }
        if self.has_saved_draft() {
            return Err("The conversation has an unsent draft; open it to send".into());
        }
        self.load(cx);
        if self.ready_for_external(cx) {
            self.install_transfer(self.settings.clone(), Some(prompt), cx);
            Ok(())
        } else {
            self.mono_external_send(prompt, false, cx)
        }
    }
}

/// The latest turn of `rows` (a store transcript): the newest reply after
/// the last prompt, the tool running now when `running`, and whether an
/// error ended it. Only the reply's tail and the last few tool calls are
/// read, so a long conversation costs no more than a short one.
pub(crate) fn latest_turn(
    rows: &[Row],
    max: usize,
    running: bool,
    cwd: Option<&str>,
) -> LatestTurn {
    let turn = rows
        .iter()
        .rposition(|row| row.first && row.is_prompt())
        .map_or(0, |prompt| prompt + 1);
    let rows = &rows[turn..];
    let (reply, cut) = reply_tail(rows, max);
    let tool = running.then(|| running_tool(rows, cwd)).flatten();
    let failed = !running
        && rows
            .iter()
            .rposition(|row| row.first)
            .is_some_and(|last| rows[last].role == "error");
    LatestTurn {
        reply,
        cut,
        tool,
        failed,
    }
}

/// The start of the message holding row `at`.
fn message_start(rows: &[Row], at: usize) -> usize {
    let mut start = at;
    while start > 0 && !rows[start].first && rows[start - 1].role == rows[at].role {
        start -= 1;
    }
    start
}

/// The newest assistant message's last `max` bytes, cut at a character
/// boundary and, when a line starts soon after, at that line; and whether
/// it was cut. Rows are joined from the end so a long reply is never copied
/// whole.
pub(crate) fn reply_tail(rows: &[Row], max: usize) -> (String, bool) {
    let Some(end) = rows
        .iter()
        .rposition(|row| row.role == "assistant" && !row.text.trim().is_empty())
    else {
        return (String::new(), false);
    };
    let start = message_start(rows, end);
    let mut parts: Vec<&str> = Vec::new();
    let mut bytes = 0;
    for row in rows[start..=end].iter().rev() {
        parts.push(&row.text);
        bytes += row.text.len();
        if bytes > max {
            break;
        }
    }
    let text: String = parts.into_iter().rev().collect();
    let (tail, cut) = cut_front(&text, max);
    (tail.to_owned(), cut)
}

/// `text`'s last `max` bytes: from a character boundary, and from the start
/// of a line when one starts within the first quarter of what is kept, so
/// Markdown reads from a line's start.
pub(crate) fn cut_front(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    if let Some(newline) = text[start..].find('\n')
        && newline < max / 4
    {
        start += newline + 1;
    }
    (&text[start..], true)
}

/// The newest of the turn's last few tool calls still running, as its name
/// and a one-line summary ("Read src/app.rs").
fn running_tool(rows: &[Row], cwd: Option<&str>) -> Option<(String, String)> {
    const LOOK_BACK: usize = 4;
    let mut end = rows.len();
    let mut seen = 0;
    while seen < LOOK_BACK {
        let at = rows[..end]
            .iter()
            .rposition(|row| row.first && row.role == "tool")?;
        let group_end = (at + 1..rows.len())
            .find(|&i| rows[i].first)
            .unwrap_or(rows.len());
        let text: String = rows[at..group_end]
            .iter()
            .map(|row| row.text.as_str())
            .collect();
        if let Ok(call) = serde_json::from_str::<ToolCall>(&text)
            && call.state == ToolState::Running
        {
            let shown = call.presentation_in(cwd);
            let summary = [shown.action, shown.target]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
                .replace('\n', " ");
            return Some((call.name, summary));
        }
        end = at;
        seen += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(role: &str, text: &str, first: bool) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first,
            sent_at: None,
        }
    }

    fn tool(name: &str, state: &str) -> String {
        serde_json::json!({
            "id": "t1",
            "name": name,
            "input": "{\"command\":\"ls\"}",
            "output": "",
            "state": state,
        })
        .to_string()
    }

    #[test]
    fn the_reply_is_the_newest_assistant_message_of_the_turn() {
        let rows = [
            row("user", "first", true),
            row("assistant", "old reply", true),
            row("user", "second", true),
            row("assistant", "new ", true),
            row("assistant", "reply", false),
            row("tool", &tool("Bash", "completed"), true),
        ];
        let turn = latest_turn(&rows, 1024, false, None);
        assert_eq!(turn.reply, "new reply");
        assert!(!turn.cut);
        assert!(!turn.failed);
        assert_eq!(turn.tool, None);
        // A new turn without a reply yet shows none, not the last turn's.
        let mut asked = rows.to_vec();
        asked.push(row("user", "third", true));
        assert_eq!(latest_turn(&asked, 1024, true, None).reply, "");
    }

    #[test]
    fn long_replies_keep_their_tail_from_a_line_start() {
        let last = "b".repeat(36);
        let text = format!("{}\n{last}", "a".repeat(100));
        let (tail, cut) = cut_front(&text, 40);
        assert!(cut);
        assert_eq!(tail, last);
        // No line start near the cut: from a character boundary.
        let (tail, cut) = cut_front("ab\u{15f}cdefgh", 7);
        assert!(cut);
        assert_eq!(tail, "cdefgh");
        assert_eq!(cut_front("short", 10), ("short", false));
        // Rows are joined from the end only as far as needed.
        let rows = [
            row("assistant", &"x".repeat(50), true),
            row("assistant", "yz", false),
        ];
        let (reply, cut) = reply_tail(&rows, 4);
        assert!(cut);
        assert_eq!(reply, "xxyz");
    }

    #[test]
    fn a_running_tool_shows_and_an_error_marks_the_turn_failed() {
        let rows = [
            row("user", "go", true),
            row("tool", &tool("Bash", "running"), true),
        ];
        let turn = latest_turn(&rows, 1024, true, None);
        assert_eq!(turn.tool.as_ref().map(|t| t.0.as_str()), Some("Bash"));
        assert!(!turn.failed);
        // Not running: no tool, whatever the row says.
        assert_eq!(latest_turn(&rows, 1024, false, None).tool, None);
        let failed = [
            row("user", "go", true),
            row("assistant", "trying", true),
            row("error", "Provider exited", true),
        ];
        let turn = latest_turn(&failed, 1024, false, None);
        assert!(turn.failed);
        assert_eq!(turn.reply, "trying");
    }
}
