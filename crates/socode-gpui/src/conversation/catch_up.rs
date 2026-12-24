//! Brings a chat level with its Claude Code session after the conversation
//! went on outside the app (`socode_core::store::ClaudeChat`): when the chat is
//! opened, while it is on screen, when the window comes back to the front, and
//! before a turn.
use super::*;
use socode_core::store::{ClaudeChat, Unseen};
use socode_core::transcript::Row;

/// How often the file of a chat on screen is looked at.
const FOLLOW: std::time::Duration = std::time::Duration::from_secs(2);
/// How often it is looked for while there is none.
const FIND: std::time::Duration = std::time::Duration::from_secs(15);

/// The Claude Code session a chat continues; `None` for a chat that is not
/// kept level with one: a Mono's, and one shared by Remote Control, whose
/// turns from elsewhere arrive through its own process.
pub(crate) fn claude_chat(
    summary: &Session,
    settings: &Settings,
    store: &Database,
) -> Option<ClaudeChat> {
    if summary.provider != Kind::Claude.id()
        || settings.mono.is_some()
        || settings.remote_control.is_some()
        || settings.pending_provider_switch.is_some()
        || settings.worktree_removed
    {
        return None;
    }
    let mut account = settings.account.clone();
    if account.root.is_none() && account.id != socode_core::accounts::DEFAULT {
        account.root = locked(store)
            .ok()
            .and_then(|s| s.data_dir().map(Path::to_path_buf));
    }
    Some(ClaudeChat {
        id: summary.id,
        session: summary.provider_id.clone()?,
        account,
        folder: (settings.worktree_cwd.clone()).unwrap_or_else(|| summary.cwd.clone()),
    })
}

fn unseen(chat: &ClaudeChat, store: &Database, unsettled: bool) -> Option<Unseen> {
    let place = locked(store).ok()?.claude_place(chat.id).ok()?;
    chat.unseen(place, unsettled)
}

/// Saves `unseen` after the `shown` rows of the chat's loaded history and
/// returns the rows to show; none when they could not be saved.
fn add(chat: &ClaudeChat, store: &Database, shown: usize, unseen: Unseen) -> Vec<Row> {
    let added = locked(store).and_then(|mut s| s.add_unseen(chat.id, shown, &unseen));
    if added != Ok(true) {
        return Vec::new();
    }
    if unseen.messages {
        // An idle process answers from what it read when it started.
        socode_core::provider::forget_session(
            Kind::Claude,
            &chat.session,
            &chat.account.id,
            Path::new(&chat.folder),
        );
    }
    unseen.rows
}

/// Adds to the chat what was said in its session elsewhere, after the
/// `shown` rows its history loaded with, and returns those rows. `unsettled`
/// is for a turn about to start (`ClaudeChat::unseen`). It reads files: off
/// the UI thread.
pub(crate) fn catch_up(
    chat: &ClaudeChat,
    store: &Database,
    shown: usize,
    unsettled: bool,
) -> Vec<Row> {
    unseen(chat, store, unsettled).map_or_else(Vec::new, |unseen| add(chat, store, shown, unseen))
}

impl Conversation {
    fn can_catch_up(&self) -> bool {
        self.history_ready()
            && !self.busy
            && !self.stopping
            && !self.editing_last_turn.pending()
            // Rows the store does not have would be written over.
            && !self.status.contains("Saving failed")
    }

    /// Looks for turns said elsewhere, for a chat on screen. The history
    /// counts as loading only while there are some to add: sending waits for
    /// it then, as it does for the history itself. False when it cannot look
    /// now.
    pub(crate) fn catch_up(&mut self, cx: &mut Context<Self>) -> bool {
        if self.catching_up.is_some() || !self.can_catch_up() {
            return false;
        }
        let Some(chat) = claude_chat(&self.summary, &self.settings, &self.store) else {
            return false;
        };
        let store = self.store.clone();
        let look = cx.background_executor().spawn({
            let (chat, store) = (chat.clone(), store.clone());
            async move { unseen(&chat, &store, false) }
        });
        self.catching_up = Some(cx.spawn(async move |this, cx| {
            let found = look.await;
            let add = this.update(cx, |this, cx| {
                // A turn may have started meanwhile; it looks for itself.
                let unseen = found.filter(|_| {
                    this.can_catch_up()
                        && this.summary.provider_id.as_deref() == Some(&chat.session)
                });
                let Some(unseen) = unseen else {
                    this.catching_up = None;
                    return None;
                };
                this.loading = true;
                let shown = this.transcript.read(cx).source_rows().len();
                let work = cx
                    .background_executor()
                    .spawn(async move { add(&chat, &store, shown, unseen) });
                Some((shown, work))
            });
            let Ok(Some((shown, work))) = add else {
                return;
            };
            let rows = work.await;
            let _ = this.update(cx, |this, cx| {
                this.catching_up = None;
                this.loading = false;
                if !rows.is_empty() {
                    this.transcript
                        .update(cx, |view, cx| view.patch(shown, rows, cx));
                    this.summary.updated_at = socode_core::time::now_ms();
                    this.summary.has_messages = true;
                    cx.emit(SessionChanged);
                    cx.notify();
                }
                this.run_history_actions(cx);
                this.pump_follow_ups(cx);
            });
        }));
        true
    }

    /// Keeps a chat on screen level with its session while it goes on
    /// elsewhere: looks again whenever the session's file has grown.
    pub(crate) fn follow_session(&mut self, shown: bool, cx: &mut Context<Self>) {
        if !shown || self.summary.provider != Kind::Claude.id() {
            self.following = None;
            return;
        }
        if self.following.is_some() {
            return;
        }
        self.following = Some(cx.spawn(async move |this, cx| {
            // The file, whose it is, and its length when it was last read.
            let mut known: Option<(ClaudeChat, std::path::PathBuf)> = None;
            let mut read = None;
            let mut wait = FOLLOW;
            loop {
                cx.background_executor().timer(wait).await;
                wait = FOLLOW;
                let Ok(chat) = this.update(cx, |this, _| {
                    (this.catching_up.is_none() && this.can_catch_up())
                        .then(|| claude_chat(&this.summary, &this.settings, &this.store))
                        .flatten()
                }) else {
                    return;
                };
                let Some(chat) = chat else {
                    continue;
                };
                let file = known.take().filter(|(of, _)| *of == chat);
                let look = cx.background_executor().spawn(async move {
                    let file = match file {
                        Some((_, file)) => file,
                        None => chat.file()?,
                    };
                    let length = std::fs::metadata(&file).ok()?.len();
                    Some((chat, file, length))
                });
                let Some((chat, file, length)) = look.await else {
                    wait = FIND;
                    continue;
                };
                let now = Some((chat.session.clone(), length));
                known = Some((chat, file));
                if read != now && matches!(this.update(cx, |this, cx| this.catch_up(cx)), Ok(true))
                {
                    read = now;
                }
            }
        }));
    }
}
