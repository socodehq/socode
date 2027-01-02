//! The host API's spec table (docs/native/plugins/host-api.md): every method
//! a worker may call, with the capability it needs, the tiers that may call
//! it and whether it changes something. The gate every call passes reads
//! this table; docs and SDK typings are to be generated from it.

use serde_json::Value;

use crate::Tier;
use crate::capabilities::{Capability, Kind};
use crate::protocol::{ErrorCode, WireError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Method {
    pub name: &'static str,
    /// `None`: no capability (the method acts on what the plugin declared).
    pub capability: Option<Kind>,
    /// A narrower capability that is enough for it too.
    pub or: Option<Kind>,
    /// Lowest tier that may call it (`script` covers `native` too).
    pub min_tier: Tier,
    pub mutation: bool,
    /// The SOCode version that first serves it.
    pub since: &'static str,
}

const fn method(
    name: &'static str,
    capability: Option<Kind>,
    mutation: bool,
    since: &'static str,
) -> Method {
    Method {
        name,
        capability,
        or: None,
        min_tier: Tier::Script,
        mutation,
        since,
    }
}

impl Method {
    /// `kind` is enough as well.
    const fn or(mut self, kind: Kind) -> Method {
        self.or = Some(kind);
        self
    }

    /// The capabilities of which one is needed, the narrowest first; empty
    /// when it needs none.
    pub fn capabilities(&self) -> impl Iterator<Item = Kind> + use<> {
        self.or.into_iter().chain(self.capability)
    }
}

/// API 1 as served today. Methods in host-api.md that are not here answer
/// `unknown_method` until they land.
///
/// The `since` values were derived from the release tags on 2026-12-20 (the
/// first tag whose table had the method). A new method gets the version of
/// the next release.
pub const METHODS: &[Method] = &[
    method(
        "workspace.readContext",
        Some(Kind::WorkspaceRead),
        false,
        "0.1.0",
    ),
    method(
        "notifications.show",
        Some(Kind::NotificationsShow),
        false,
        "0.1.0",
    ),
    method("clipboard.write", Some(Kind::ClipboardWrite), true, "0.1.0"),
    method("storage.get", Some(Kind::Storage), false, "0.1.0"),
    method("storage.set", Some(Kind::Storage), true, "0.1.0"),
    method("storage.delete", Some(Kind::Storage), true, "0.1.0"),
    method("storage.keys", Some(Kind::Storage), false, "0.1.0"),
    method("settings.get", Some(Kind::Settings), false, "0.1.0"),
    method("statusItem.update", None, true, "0.1.0"),
    method("fs.stat", Some(Kind::FsRead), false, "0.1.0"),
    method("fs.readDir", Some(Kind::FsRead), false, "0.1.0"),
    method("fs.readText", Some(Kind::FsRead), false, "0.1.0"),
    method("fs.readBytes", Some(Kind::FsRead), false, "0.1.0"),
    method("fs.writeText", Some(Kind::FsWrite), true, "0.1.0"),
    method("fs.writeBytes", Some(Kind::FsWrite), true, "0.1.0"),
    method("fs.rename", Some(Kind::FsWrite), true, "0.1.0"),
    method("fs.delete", Some(Kind::FsWrite), true, "0.1.0"),
    method("net.fetch", Some(Kind::Net), true, "0.1.0"),
    method("process.run", Some(Kind::ProcessRun), true, "0.1.0"),
    method("secrets.get", Some(Kind::Secrets), false, "0.1.0"),
    method("secrets.set", Some(Kind::Secrets), true, "0.1.0"),
    method("secrets.delete", Some(Kind::Secrets), true, "0.1.0"),
    // Served by the app's UI side (`socode-gpui` `plugin_api`).
    method("project.list", Some(Kind::WorkspaceRead), false, "0.1.0"),
    method(
        "workspace.openFile",
        Some(Kind::WorkspaceWrite),
        true,
        "0.1.0",
    ),
    method(
        "workspace.reveal",
        Some(Kind::WorkspaceWrite),
        true,
        "0.1.0",
    ),
    method("workspace.openUrl", Some(Kind::BrowserOpen), true, "0.1.0"),
    method("terminal.open", Some(Kind::TerminalOpen), true, "0.1.0"),
    // `terminal:open` (own terminals) or `terminal:read` (all): the
    // handler decides.
    method("terminal.list", None, false, "0.1.0"),
    // `terminal:open` for its own terminals, `terminal:send` for others.
    method("terminal.send", None, true, "0.1.0"),
    method("terminal.read", Some(Kind::TerminalRead), false, "0.1.0"),
    method("terminal.focus", Some(Kind::TerminalOpen), true, "0.1.0"),
    method("terminal.close", Some(Kind::TerminalOpen), true, "0.1.0"),
    method("run.list", Some(Kind::RunRead), false, "0.1.0"),
    method("run.output", Some(Kind::RunRead), false, "0.1.0"),
    method("run.start", Some(Kind::RunControl), true, "0.1.0"),
    method("run.stop", Some(Kind::RunControl), true, "0.1.0"),
    method("code.diagnostics", Some(Kind::CodeRead), false, "0.1.0"),
    method("code.symbols", Some(Kind::CodeRead), false, "0.1.0"),
    method("code.definition", Some(Kind::CodeRead), false, "0.1.0"),
    method("code.references", Some(Kind::CodeRead), false, "0.1.0"),
    method("code.hover", Some(Kind::CodeRead), false, "0.1.0"),
    method("editor.documents", Some(Kind::EditorRead), false, "0.1.0"),
    method("editor.read", Some(Kind::EditorRead), false, "0.1.0"),
    method("editor.edit", Some(Kind::EditorWrite), true, "0.1.0"),
    method("editor.decorate", Some(Kind::EditorWrite), true, "0.1.0"),
    method("agents.providers", Some(Kind::AgentRead), false, "0.1.0"),
    method("agents.sessions", Some(Kind::AgentRead), false, "0.1.0"),
    method("agents.launch", Some(Kind::AgentLaunch), true, "0.1.0"),
    method("agents.send", Some(Kind::AgentLaunch), true, "0.1.0"),
    // Views (P3): streams feed `LogView`, `Table` and `Terminal`; dialogs
    // and confirms are modal over the view that asks.
    method("stream.open", None, false, "0.1.0"),
    method("ui.dialog", None, false, "0.1.0"),
    method("ui.confirm", None, false, "0.1.0"),
    // The project's browser tabs (`browser:read` to look, `browser:control`
    // to act).
    method("browser.tabs", Some(Kind::BrowserRead), false, "0.1.16"),
    method("browser.read", Some(Kind::BrowserRead), false, "0.1.16"),
    method("browser.snapshot", Some(Kind::BrowserRead), false, "0.1.16"),
    method("browser.goto", Some(Kind::BrowserControl), true, "0.1.16"),
    method("browser.click", Some(Kind::BrowserControl), true, "0.1.16"),
    method("browser.fill", Some(Kind::BrowserControl), true, "0.1.16"),
    method("browser.press", Some(Kind::BrowserControl), true, "0.1.16"),
    method("browser.eval", Some(Kind::BrowserControl), true, "0.1.16"),
    // Database connections: reads, and writes the user approves.
    method("db.sources", Some(Kind::DbRead), false, "0.1.16"),
    method("db.query", Some(Kind::DbRead), false, "0.1.16"),
    method("db.execute", Some(Kind::DbWrite), true, "0.1.16"),
    // The app's theme and appearance settings.
    method("app.themes", None, false, "0.1.16"),
    method("app.theme.get", None, false, "0.1.16"),
    method("app.theme.set", Some(Kind::AppSettings), true, "0.1.16"),
    method("app.settings.get", Some(Kind::AppSettings), false, "0.1.16"),
    method("app.settings.set", Some(Kind::AppSettings), true, "0.1.16"),
    // Agent conversations' contents.
    method(
        "agents.transcript",
        Some(Kind::AgentTranscripts),
        false,
        "0.1.16",
    ),
    // Steering conversations, and one-off questions to a model.
    method("agents.stop", Some(Kind::AgentControl), true, "0.1.16"),
    method("agents.archive", Some(Kind::AgentControl), true, "0.1.16"),
    method("agents.focus", Some(Kind::AgentControl), true, "0.1.16").or(Kind::AgentOpen),
    method("agents.ask", Some(Kind::AgentLaunch), true, "0.1.16"),
    // Token use per conversation, and the providers' plan limits.
    method("agents.usage", Some(Kind::AgentRead), false, "0.1.16"),
    method("agents.limits", Some(Kind::AgentRead), false, "0.1.16"),
    // Worktrees and what changed in a checkout.
    method(
        "workspace.worktrees",
        Some(Kind::WorkspaceRead),
        false,
        "0.1.16",
    ),
    method(
        "workspace.createWorktree",
        Some(Kind::WorkspaceWorktrees),
        true,
        "0.1.16",
    ),
    method(
        "workspace.mergeWorktree",
        Some(Kind::WorkspaceWorktrees),
        true,
        "0.1.16",
    ),
    method(
        "workspace.removeWorktree",
        Some(Kind::WorkspaceWorktrees),
        true,
        "0.1.16",
    ),
    method("git.diff", Some(Kind::WorkspaceRead), false, "0.1.16"),
    // Other plugins' services; the handler checks the `plugins` scope.
    method("plugins.list", None, false, "0.1.16"),
    method("plugins.call", Some(Kind::PluginsCall), true, "0.1.16"),
    // A message to one of the plugin's own HTML panels.
    method("panel.post", None, false, "0.1.16"),
    // WebSockets: `net.receive` waits until messages arrive.
    method("net.connect", Some(Kind::Net), true, "0.1.29"),
    method("net.send", Some(Kind::Net), true, "0.1.29"),
    method("net.receive", Some(Kind::Net), false, "0.1.29"),
    method("net.close", Some(Kind::Net), true, "0.1.29"),
];

/// Namespaces whose methods the app's UI side serves (on its main thread).
pub const UI_NAMESPACES: &[&str] = &[
    "stream.",
    "ui.",
    "project.",
    "workspace.",
    "terminal.",
    "run.",
    "code.",
    "editor.",
    "agents.",
    "browser.",
    "db.",
    "app.",
    "plugins.",
    "panel.",
    "git.",
];

/// Whether the app's UI side serves `method` (everything else is served
/// by `plugin_host` itself).
pub fn served_by_ui(method: &str) -> bool {
    method != "workspace.readContext" && UI_NAMESPACES.iter().any(|ns| method.starts_with(ns))
}

pub fn find(name: &str) -> Option<&'static Method> {
    METHODS.iter().find(|m| m.name == name)
}

/// The names served, for `init` (so `host.has` needs no round trip).
pub fn names() -> Vec<&'static str> {
    METHODS.iter().map(|m| m.name).collect()
}

/// Gate 1–4 of every call: the method exists, the tier may call it, and the
/// capability is granted. Params, scopes and the side effect are the
/// handler's.
pub fn gate(name: &str, tier: Tier, granted: &[Capability]) -> Result<&'static Method, WireError> {
    let Some(method) = find(name) else {
        return Err(WireError::new(
            ErrorCode::UnknownMethod,
            format!("SOCode does not serve \"{name}\""),
        ));
    };
    if tier < method.min_tier {
        return Err(WireError::new(
            ErrorCode::NotPermitted,
            format!("\"{name}\" is not available to {} plugins", tier.as_str()),
        ));
    }
    if let Some(kind) = method.capability
        && !granted
            .iter()
            .any(|c| c.kind == kind || Some(c.kind) == method.or)
    {
        return Err(WireError::new(
            ErrorCode::CapabilityDenied,
            format!(
                "\"{name}\" needs the {} capability",
                method.or.unwrap_or(kind).name()
            ),
        ));
    }
    Ok(method)
}

/// The capability an event needs (host-api.md §4): `Some(None)` for one
/// anyone may receive, `None` for an event API 1 does not have.
pub fn event_capability(event: &str) -> Option<Option<Kind>> {
    Some(match event {
        "workspace.changed" | "project.added" | "project.removed" => Some(Kind::WorkspaceRead),
        "editor.opened" | "editor.saved" | "editor.closed" => Some(Kind::EditorRead),
        "code.diagnosticsChanged" => Some(Kind::CodeRead),
        "run.started" | "run.finished" => Some(Kind::RunRead),
        "agent.statusChanged" | "agent.turnFinished" => Some(Kind::AgentRead),
        "worktree.created" | "worktree.removed" => Some(Kind::WorkspaceRead),
        "theme.changed" => None,
        _ => return None,
    })
}

/// The SOCode version that first delivers each event. Derived from the
/// release tags on 2026-12-20 (the first tag whose `EVENTS` had it); a new
/// event gets the version of the next release.
pub const EVENT_SINCE: &[(&str, &str)] = &[
    ("workspace.changed", "0.1.0"),
    ("project.added", "0.1.0"),
    ("project.removed", "0.1.0"),
    ("editor.opened", "0.1.0"),
    ("editor.saved", "0.1.0"),
    ("editor.closed", "0.1.0"),
    ("code.diagnosticsChanged", "0.1.0"),
    ("run.started", "0.1.0"),
    ("run.finished", "0.1.0"),
    ("agent.statusChanged", "0.1.0"),
    ("agent.turnFinished", "0.1.16"),
    ("worktree.created", "0.1.16"),
    ("worktree.removed", "0.1.16"),
    ("theme.changed", "0.1.0"),
];

/// The SOCode version that first delivers `event`, `None` for an event API 1
/// does not have.
pub fn event_since(event: &str) -> Option<&'static str> {
    EVENT_SINCE
        .iter()
        .find(|(name, _)| *name == event)
        .map(|(_, since)| *since)
}

/// Whether a plugin granted `granted` may receive `event`.
pub fn may_receive(event: &str, granted: &[Capability]) -> bool {
    match event_capability(event) {
        Some(Some(kind)) => granted.iter().any(|c| c.kind == kind),
        Some(None) => true,
        None => false,
    }
}

/// A required string parameter.
pub fn param_str<'a>(params: &'a Value, name: &str) -> Result<&'a str, WireError> {
    params.get(name).and_then(Value::as_str).ok_or_else(|| {
        WireError::new(
            ErrorCode::InvalidParams,
            format!("\"{name}\" must be a string"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_checks_method_tier_and_capability() {
        let storage = [Capability::new(Kind::Storage)];
        assert!(gate("storage.get", Tier::Native, &storage).is_ok());
        assert_eq!(
            gate("storage.get", Tier::Native, &[]).unwrap_err().code,
            ErrorCode::CapabilityDenied
        );
        assert_eq!(
            gate("storage.get", Tier::Web, &storage).unwrap_err().code,
            ErrorCode::NotPermitted
        );
        assert_eq!(
            gate("made.up", Tier::Native, &storage).unwrap_err().code,
            ErrorCode::UnknownMethod
        );
        assert!(gate("statusItem.update", Tier::Script, &[]).is_ok());
    }

    #[test]
    fn opening_a_conversation_needs_no_control_over_it() {
        let open = [Capability::new(Kind::AgentOpen)];
        let control = [Capability::new(Kind::AgentControl)];
        assert!(gate("agents.focus", Tier::Script, &open).is_ok());
        assert!(gate("agents.focus", Tier::Script, &control).is_ok());
        let denied = gate("agents.focus", Tier::Script, &[]).unwrap_err();
        assert!(denied.message.contains("agent:open"), "{}", denied.message);
        for method in ["agents.stop", "agents.archive", "agents.send"] {
            let denied = gate(method, Tier::Script, &open).unwrap_err();
            assert_eq!(denied.code, ErrorCode::CapabilityDenied, "{method}");
        }
    }

    #[test]
    fn every_event_has_its_capability() {
        for event in crate::contributions::EVENTS {
            assert!(event_capability(event).is_some(), "{event}");
        }
        let workspace = [Capability::new(Kind::WorkspaceRead)];
        assert!(may_receive("workspace.changed", &workspace));
        assert!(!may_receive("editor.saved", &workspace));
        assert!(may_receive("theme.changed", &[]));
        assert!(!may_receive("made.up", &workspace));
    }

    #[test]
    fn every_event_has_its_since() {
        for event in crate::contributions::EVENTS {
            assert!(event_since(event).is_some(), "{event}");
        }
        assert_eq!(EVENT_SINCE.len(), crate::contributions::EVENTS.len());
        assert_eq!(event_since("agent.turnFinished"), Some("0.1.16"));
        assert_eq!(event_since("made.up"), None);
    }

    #[test]
    fn names_are_unique() {
        let mut names = names();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), METHODS.len());
    }
}
