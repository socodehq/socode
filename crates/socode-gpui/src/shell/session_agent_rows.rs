//! The activity panel's rows for what Claude Code keeps for a chat: its memory of
//! the project, and Remote Control.
use super::session_menu::{menu_row, pressable, row_tip};
use super::*;
use crate::conversation::remote_control::{AMBER, EMERALD, RemoteControlState};
use crate::theme::{icon, is_light};
use gpui::Task;
use socode_core::{
    accounts::Profile,
    claude_memory::{self, Memory},
    git::Snapshot,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const MEMORY_AGE: Duration = Duration::from_secs(30);
const MEMORY_LABEL: &str = "Claude Code's memory for this project";

#[cfg(test)]
thread_local! {
    /// Stands in for the default account's `~/.claude`, which tests never read.
    pub(super) static CLAUDE_HOME: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// What Claude Code's memory folder for a chat's project held when last
/// listed. This is the agent's memory, not the footer's memory meter.
pub(super) struct AgentMemory {
    /// The Claude home and project roots it was looked for under.
    inputs: (PathBuf, Vec<String>),
    asked: Instant,
    pub(super) found: Option<Memory>,
    /// Dropped, and so given up, when a newer lookup replaces it.
    _lookup: Task<()>,
}

pub(super) fn agent_home(kind: Kind, account: &Profile, cx: &App) -> Option<PathBuf> {
    #[cfg(test)]
    if account.id == socode_core::accounts::DEFAULT {
        return CLAUDE_HOME.with_borrow(|home| home.clone().filter(|_| kind == Kind::Claude));
    }
    let profile = match crate::accounts::get(cx) {
        Some(center) => Profile::new(&account.id, &center.read(cx).root),
        None => account.clone(),
    };
    profile.home(kind).ok()
}

/// Claude Code keeps one memory for a repository and its worktrees, under
/// the main checkout.
fn memory_roots(snapshot: Option<&Snapshot>, cwd: &str) -> Vec<String> {
    let main = snapshot.and_then(|snapshot| snapshot.worktrees.iter().find(|tree| tree.main));
    (main.map(|tree| tree.path.clone()).into_iter())
        .chain([cwd.to_owned()])
        .collect()
}

pub(super) fn notes_text(notes: usize) -> String {
    match notes {
        0 => "Index only".into(),
        1 => "1 note".into(),
        _ => format!("{notes} notes"),
    }
}

/// A Remote Control row's tooltip: its state, and what it is for or why it
/// failed. Never the session's link.
fn remote_tip(state: RemoteControlState, label: &str, error: Option<&str>) -> (String, String) {
    match error.filter(|_| state == RemoteControlState::Failed) {
        Some(error) => ("Remote Control could not start".into(), error.to_owned()),
        None => (
            label.to_owned(),
            "Continue this chat from your phone or browser".into(),
        ),
    }
}

fn note_name(path: &std::path::Path) -> Option<String> {
    Some(path.file_name()?.to_string_lossy().into_owned())
}

impl Shell {
    fn agent_memory_inputs(&self, host: i64, cx: &App) -> Option<(PathBuf, Vec<String>)> {
        let conversation = self.sessions.get(&host)?.read(cx);
        let summary = &conversation.summary;
        if Kind::from_id(&summary.provider) != Kind::Claude {
            return None;
        }
        let home = agent_home(Kind::Claude, &conversation.settings.account, cx)?;
        let snapshot = crate::git_cache::get(self.session_working_copy(host, cx));
        Some((home, memory_roots(snapshot.as_ref(), &summary.cwd)))
    }

    /// Lists the chat's memory folder off the UI thread, unless that was
    /// done a moment ago.
    fn refresh_agent_memory(
        &mut self,
        host: i64,
        inputs: (PathBuf, Vec<String>),
        cx: &mut Context<Self>,
    ) {
        let cached = (self.agent_memory.get(&host)).filter(|memory| memory.inputs == inputs);
        if cached.is_some_and(|memory| memory.asked.elapsed() < MEMORY_AGE) {
            return;
        }
        let found = cached.and_then(|memory| memory.found.clone());
        let (home, roots) = inputs.clone();
        let look = cx.background_executor().spawn(async move {
            let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
            claude_memory::find(&home, &roots)
        });
        let lookup = cx.spawn(async move |this, cx| {
            let found = look.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(memory) = this.agent_memory.get_mut(&host)
                    && memory.found != found
                {
                    memory.found = found;
                    cx.notify();
                }
            });
        });
        self.agent_memory.insert(
            host,
            AgentMemory {
                inputs,
                asked: Instant::now(),
                found,
                _lookup: lookup,
            },
        );
    }

    pub(super) fn agent_memory_row(
        &mut self,
        host: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let inputs = self.agent_memory_inputs(host, cx)?;
        self.refresh_agent_memory(host, inputs, cx);
        let index = (self.agent_memory.get(&host)?.found.as_ref()?.index.as_ref())
            .map(|path| path.display().to_string());
        let row = menu_row(
            ("session-menu-memory", host as usize),
            format!("session-menu-memory-{host}"),
            icon("brain", 16.),
            "Agent memory",
        );
        let notes = notes_text(self.agent_notes(host).len());
        let hint = ("Agent memory", notes.as_str());
        let row = match index {
            Some(path) => pressable(row, MEMORY_LABEL.to_owned(), false)
                .tooltip(row_tip(hint.0, hint.1))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu_file(host, path.clone(), window, cx)
                })),
            None => self.row_with_menu(
                row,
                MEMORY_LABEL.to_owned(),
                hint,
                MenuTarget::SessionMemory(host),
                cx,
            ),
        };
        Some(row.into_any_element())
    }

    pub(super) fn agent_memory_found(&self, host: i64) -> Option<&Memory> {
        self.agent_memory.get(&host)?.found.as_ref()
    }

    fn agent_notes(&self, host: i64) -> &[PathBuf] {
        self.agent_memory_found(host)
            .map(|memory| memory.notes.as_slice())
            .unwrap_or_default()
    }

    pub(super) fn session_memory_menu(
        &self,
        host: i64,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let items = (self.agent_notes(host).iter())
            .filter_map(|path| note_name(path))
            .map(|name| MenuAction::new(name.clone(), name).into())
            .collect();
        (MEMORY_LABEL.into(), items, 228., MenuStyle::Explorer)
    }

    pub(super) fn run_session_memory_menu(
        &mut self,
        host: i64,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = (self.agent_notes(host).iter())
            .find(|path| note_name(path).as_deref() == Some(action))
            .map(|path| path.display().to_string());
        if let Some(path) = note {
            self.open_menu_file(host, path, window, cx);
        }
    }
}

impl Shell {
    /// Only reads the state: nothing but a click on the switch changes it.
    pub(super) fn remote_control_row(
        &self,
        host: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.sessions.get(&host)?;
        let conversation = view.read(cx);
        let state = conversation.remote_control_state()?;
        let on = conversation.remote_control_on();
        let label = conversation.remote_control_label();
        let (title, detail) = remote_tip(state, &label, conversation.remote_control_error());
        let linked =
            state == RemoteControlState::On && conversation.remote_control_link().is_some();
        let (waiting, live) = if is_light() {
            (0xb45309, 0x047857)
        } else {
            (AMBER, EMERALD)
        };
        let dot = |color| {
            div()
                .size(px(8.))
                .flex_shrink_0()
                .rounded_full()
                .bg(rgb(color))
                .into_any_element()
        };
        let mark = match state {
            RemoteControlState::Off => None,
            RemoteControlState::Waiting | RemoteControlState::Connecting => Some(dot(waiting)),
            RemoteControlState::On => Some(dot(live)),
            RemoteControlState::Failed => Some(
                icon("alert-circle", 14.)
                    .text_color(rgb(waiting))
                    .into_any_element(),
            ),
        };
        let target = view.downgrade();
        let switch = crate::settings::widgets::switch_control(
            ("session-menu-remote-switch", host as usize),
            format!("session-menu-remote-switch-{host}"),
            "Remote Control",
            on,
            false,
            move |on, _, cx| {
                let _ = target.update(cx, |view, cx| view.switch_remote_control(on, cx));
            },
        );
        let row = menu_row(
            ("session-menu-remote", host as usize),
            format!("session-menu-remote-{host}"),
            icon("monitor", 16.),
            "Remote Control",
        );
        let row = if linked {
            let target = MenuTarget::SessionRemote(host);
            self.row_with_menu(row, label.to_string(), (&title, &detail), target, cx)
        } else {
            row.tooltip(row_tip(&title, &detail))
        };
        Some(
            row.children(mark)
                .child(
                    div()
                        .flex_shrink_0()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(switch),
                )
                .into_any_element(),
        )
    }

    fn remote_link(&self, host: i64, cx: &App) -> Option<String> {
        let link = self.sessions.get(&host)?.read(cx).remote_control_link()?;
        Some(link.to_owned())
    }

    pub(super) fn session_remote_menu(
        &self,
        host: i64,
        cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let mut items = Vec::new();
        if self.remote_link(host, cx).is_some() {
            items.push(
                MenuAction::new("open", "Open in browser")
                    .icon("external-link")
                    .into(),
            );
            items.push(MenuAction::new("copy", "Copy link").icon("copy").into());
        }
        ("Remote Control".into(), items, 228., MenuStyle::Explorer)
    }

    pub(super) fn run_session_remote_menu(
        &mut self,
        host: i64,
        action: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.remote_link(host, cx) else {
            return;
        };
        self.menu_chose(host, cx);
        match action {
            "open" => cx.open_url(&link),
            "copy" => cx.write_to_clipboard(ClipboardItem::new_string(link)),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "session_agent_rows_tests.rs"]
mod tests;
