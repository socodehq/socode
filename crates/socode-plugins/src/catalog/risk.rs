//! The one-line risk level beside the source badge (marketplace.md §7.2).
//! Computed from the manifest, so the app, the website and the catalog
//! build all say the same thing for the same release.

use serde::{Deserialize, Serialize};

use crate::capabilities::{Capability, Kind};
use crate::{Manifest, Tier};

/// Ordered from least to most access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Risk {
    /// `data`: themes, keybindings, aliases, templates.
    ColorsOnly,
    /// `web`: sealed pages with no network.
    Sealed,
    /// `script` with none of the kinds below.
    Limited,
    /// `script` with `net`.
    Network,
    /// `script` that runs programs, changes files, steers agents, reads
    /// transcripts, writes to databases or controls the browser.
    Sensitive,
    /// `native`, or anything that starts MCP or language servers (they run
    /// as the user's own programs).
    FullAccess,
}

/// Kinds that make a `script` plugin sensitive.
pub const SENSITIVE: &[Kind] = &[
    Kind::ProcessRun,
    Kind::FsWrite,
    Kind::WorkspaceWrite,
    Kind::WorkspaceWorktrees,
    Kind::TerminalSend,
    Kind::AgentLaunch,
    Kind::AgentHooks,
    Kind::AgentTools,
    Kind::AgentTranscripts,
    Kind::AgentControl,
    Kind::DbWrite,
    Kind::BrowserControl,
    Kind::EditorWrite,
    Kind::RunControl,
];

impl Risk {
    pub fn of(manifest: &Manifest) -> Self {
        if !manifest.contributes.mcp_servers.is_empty()
            || !manifest.contributes.language_servers.is_empty()
        {
            return Risk::FullAccess;
        }
        Self::of_access(manifest.execution, &manifest.capabilities)
    }

    /// The badge from what a catalog release lists. Programs a plugin adds
    /// (MCP and language servers) are not in there: only [`Self::of`] and
    /// the catalog's own badge count them.
    pub fn of_access(execution: Tier, capabilities: &[Capability]) -> Self {
        let has = |kind: Kind| capabilities.iter().any(|c| c.kind == kind);
        match execution {
            Tier::Data => Risk::ColorsOnly,
            Tier::Web => Risk::Sealed,
            Tier::Native => Risk::FullAccess,
            Tier::Script => {
                if SENSITIVE.iter().any(|kind| has(*kind)) {
                    Risk::Sensitive
                } else if has(Kind::Net) {
                    Risk::Network
                } else {
                    Risk::Limited
                }
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Risk::ColorsOnly => "colors-only",
            Risk::Sealed => "sealed",
            Risk::Limited => "limited",
            Risk::Network => "network",
            Risk::Sensitive => "sensitive",
            Risk::FullAccess => "full-access",
        }
    }

    /// The badge text.
    pub fn label(self) -> &'static str {
        match self {
            Risk::ColorsOnly => "Colors only",
            Risk::Sealed => "Sealed",
            Risk::Limited => "Limited",
            Risk::Network => "Network",
            Risk::Sensitive => "Sensitive",
            Risk::FullAccess => "Full access",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(execution: &str, capabilities: &str, contributes: &str) -> Manifest {
        let main = match execution {
            "script" => r#""pluginApi":1,"main":"main.js","#,
            "native" => r#""pluginApi":1,"main":"bin/x","#,
            _ => "",
        };
        Manifest::parse(&format!(
            r#"{{"manifestVersion":1,"id":"p","name":"P","version":"1.0.0",
            "engines":{{"socode":">=0.1.0"}},"execution":"{execution}",{main}
            "capabilities":[{capabilities}],"contributes":{{{contributes}}}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn levels_follow_the_table() {
        assert_eq!(Risk::of(&manifest("data", "", "")), Risk::ColorsOnly);
        assert_eq!(Risk::of(&manifest("web", "", "")), Risk::Sealed);
        assert_eq!(Risk::of(&manifest("script", "", "")), Risk::Limited);
        assert_eq!(
            Risk::of(&manifest("script", r#"{"kind":"clipboard:read"}"#, "")),
            Risk::Limited
        );
        assert_eq!(
            Risk::of(&manifest(
                "script",
                r#"{"kind":"net","hosts":["api.linear.app"]}"#,
                ""
            )),
            Risk::Network
        );
        assert_eq!(
            Risk::of(&manifest(
                "script",
                r#"{"kind":"net","hosts":["a.com"]},{"kind":"agent:hooks"}"#,
                ""
            )),
            Risk::Sensitive
        );
        for kind in SENSITIVE {
            let capability = match kind.scope() {
                crate::capabilities::Scope::Paths => {
                    format!(r#"{{"kind":"{}","paths":["${{project}}"]}}"#, kind.name())
                }
                crate::capabilities::Scope::Programs => {
                    format!(r#"{{"kind":"{}","programs":["git"]}}"#, kind.name())
                }
                _ => format!(r#"{{"kind":"{}"}}"#, kind.name()),
            };
            assert_eq!(
                Risk::of(&manifest("script", &capability, "")),
                Risk::Sensitive,
                "{}",
                kind.name()
            );
        }
        assert_eq!(Risk::of(&manifest("native", "", "")), Risk::FullAccess);
        assert_eq!(
            Risk::of(&manifest(
                "script",
                "",
                r#""mcpServers":[{"name":"x","command":"x"}]"#
            )),
            Risk::FullAccess
        );
    }

    #[test]
    fn serde_names() {
        assert_eq!(
            serde_json::to_string(&Risk::FullAccess).unwrap(),
            "\"full-access\""
        );
        for risk in [
            Risk::ColorsOnly,
            Risk::Sealed,
            Risk::Limited,
            Risk::Network,
            Risk::Sensitive,
            Risk::FullAccess,
        ] {
            let json = serde_json::to_string(&risk).unwrap();
            assert_eq!(json, format!("\"{}\"", risk.as_str()));
            assert_eq!(serde_json::from_str::<Risk>(&json).unwrap(), risk);
        }
        assert!(Risk::Limited < Risk::Network && Risk::Sensitive < Risk::FullAccess);
    }
}
