//! Plugins' `agent.launch.before` hook (contribution-points.md §15): runs
//! when SOCode starts an agent's process, before the spawn. A plugin may
//! stop the launch, add environment variables to the process and add text
//! to the agent's system instructions.
//!
//! It runs only for a fresh process: a warm one (kept idle after a turn)
//! went through the hook when it started, and prewarming is skipped while a
//! plugin subscribes (`provider::prewarm`).

use std::collections::HashSet;
use std::process::Command;

use serde_json::{json, Value};
use socode_plugins::hooks::{Decision, LAUNCH_BEFORE};

use super::Request;
use crate::process;

/// Most variables plugins may add to one launch.
const MAX_VARIABLES: usize = 32;
/// Longest variable value, in bytes.
const MAX_VALUE_BYTES: usize = 4 * 1024;
/// Longest instructions text, in bytes.
const MAX_INSTRUCTIONS_BYTES: usize = 8 * 1024;
/// Variables a plugin never sets, besides SOCode's own prefixes and those
/// the launch command already sets.
const RESERVED: &[&str] = &["PATH", "HOME"];

/// What the plugins asked for.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Launch {
    /// The `env` object plugins returned, validated by [`apply_env`].
    pub env: Value,
    /// Text for the agent's system instructions.
    pub instructions: Option<String>,
}

/// Whether the hook runs for this launch. Cheap: one atomic load when no
/// plugin uses hooks. Probes (model catalogs) and SOCode's own text-only
/// requests (titles, summaries) are not agent sessions and skip it.
pub(super) fn wanted(request: &Request, probe: bool) -> bool {
    !probe && !request.settings.text_only && crate::plugin_hooks::subscribed(LAUNCH_BEFORE)
}

/// Runs the chain for `request`'s launch. Blocks for up to 500 ms per
/// plugin: call it on the provider's thread. `Err` is the turn's error when
/// a plugin stopped the launch.
pub(super) fn run(request: &Request) -> Result<Launch, String> {
    let payload = json!({
        "session": process::owner().map(|id| id.to_string()).unwrap_or_default(),
        "agentSession": request.provider_id.clone().unwrap_or_default(),
        "provider": request.kind.id(),
        "cwd": request.cwd.to_string_lossy(),
        "model": request.model,
        "env": {},
        "instructions": "",
    });
    match crate::plugin_hooks::run(LAUNCH_BEFORE, payload) {
        Decision::Deny { by, reason } => Err(denied(request.kind.label(), &by, &reason)),
        Decision::Continue { changed: false, .. } => Ok(Launch::default()),
        Decision::Continue { payload, .. } => Ok(Launch {
            env: payload["env"].clone(),
            instructions: instructions(&payload["instructions"]),
        }),
    }
}

/// The turn's error when plugin `by` stopped `agent` from starting.
fn denied(agent: &str, by: &str, reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        format!("The plugin {by} did not let {agent} start.")
    } else {
        format!("The plugin {by} did not let {agent} start: {reason}")
    }
}

/// The instructions text plugins returned, when it is usable.
fn instructions(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    if text.len() > MAX_INSTRUCTIONS_BYTES {
        eprintln!(
            "{LAUNCH_BEFORE}: instructions dropped, {} bytes is over the {MAX_INSTRUCTIONS_BYTES}-byte limit",
            text.len()
        );
        return None;
    }
    Some(text.to_owned())
}

/// The session's own extra instructions followed by the plugins', the
/// blank ones left out.
pub(super) fn join(own: Option<&str>, plugins: Option<&str>) -> Option<String> {
    let parts: Vec<&str> = [own, plugins]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// Adds the plugins' variables to `command`, never one it already sets.
/// Refused ones are dropped with a log line.
pub(super) fn apply_env(command: &mut Command, env: &Value) {
    if !env.is_object() {
        return;
    }
    let own: HashSet<String> = command
        .get_envs()
        .filter_map(|(key, _)| key.to_str().map(str::to_owned))
        .collect();
    let (kept, refused) = variables(env, &own);
    for line in refused {
        eprintln!("{LAUNCH_BEFORE}: {line}");
    }
    command.envs(kept);
}

/// The variables of `env` a plugin may set, and a line for each refused
/// one. `own` is what SOCode itself sets on the command.
fn variables(env: &Value, own: &HashSet<String>) -> (Vec<(String, String)>, Vec<String>) {
    let mut kept = Vec::new();
    let mut refused = Vec::new();
    let Some(env) = env.as_object() else {
        return (kept, refused);
    };
    for (key, value) in env {
        let problem = if !valid_name(key) {
            Some("is not a valid name (A-Z, 0-9 and _, up to 64)")
        } else if key.starts_with(crate::app_env::PREFIX)
            || key.starts_with(crate::app_env::LEGACY_PREFIX)
            || RESERVED.contains(&key.as_str())
            || own.contains(key)
        {
            Some("is SOCode's own")
        } else if !value.is_string() {
            Some("is not a string")
        } else if value.as_str().is_some_and(|v| v.len() > MAX_VALUE_BYTES) {
            Some("is longer than 4 KiB")
        } else if value.as_str().is_some_and(|v| v.contains('\0')) {
            Some("holds a NUL byte")
        } else if kept.len() >= MAX_VARIABLES {
            Some("is over the limit of 32 variables")
        } else {
            None
        };
        match (problem, value.as_str()) {
            (None, Some(value)) => kept.push((key.clone(), value.to_owned())),
            (Some(problem), _) => refused.push(format!("variable {key} dropped: it {problem}")),
            (None, None) => {}
        }
    }
    (kept, refused)
}

/// `^[A-Z_][A-Z0-9_]{0,63}$`.
fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=64).contains(&bytes.len())
        && (bytes[0].is_ascii_uppercase() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn names_follow_the_pattern() {
        assert!(valid_name("HTTPS_PROXY"));
        assert!(valid_name("_X1"));
        assert!(valid_name(&"A".repeat(64)));
        assert!(!valid_name(&"A".repeat(65)));
        assert!(!valid_name(""));
        assert!(!valid_name("1ABC"));
        assert!(!valid_name("lower"));
        assert!(!valid_name("A-B"));
        assert!(!valid_name("A B"));
    }

    #[test]
    fn socodes_own_variables_are_refused() {
        let env = json!({
            "SOCODE_BROWSER": "x",
            "MONOCODE_DB": "x",
            "PATH": "/evil",
            "HOME": "/evil",
            "CODEX_HOME": "/evil",
            "TEAM_TOKEN": "abc",
        });
        let (kept, refused) = variables(&env, &own(&["CODEX_HOME"]));
        assert_eq!(kept, vec![("TEAM_TOKEN".to_owned(), "abc".to_owned())]);
        assert_eq!(refused.len(), 5);
        assert!(refused.iter().all(|line| line.contains("SOCode's own")));
    }

    #[test]
    fn bad_values_and_the_count_are_limited() {
        let mut env = serde_json::Map::new();
        env.insert("NUMBER".into(), json!(1));
        env.insert("LONG".into(), json!("x".repeat(MAX_VALUE_BYTES + 1)));
        env.insert("EXACT".into(), json!("x".repeat(MAX_VALUE_BYTES)));
        env.insert("NUL".into(), json!("a\0b"));
        env.insert("bad".into(), json!("x"));
        for i in 0..40 {
            env.insert(format!("V{i:02}"), json!("v"));
        }
        let (kept, refused) = variables(&Value::Object(env), &own(&[]));
        assert_eq!(kept.len(), MAX_VARIABLES);
        assert!(kept.iter().any(|(key, _)| key == "EXACT"));
        let refused = refused.join("\n");
        for key in ["NUMBER", "LONG", "NUL", "bad"] {
            assert!(refused.contains(&format!("variable {key} ")), "{refused}");
        }
        assert!(refused.contains("over the limit of 32"), "{refused}");
    }

    #[test]
    fn non_objects_add_nothing() {
        assert_eq!(variables(&json!(null), &own(&[])), (vec![], vec![]));
        assert_eq!(variables(&json!(["A"]), &own(&[])), (vec![], vec![]));
    }

    #[test]
    fn commands_keep_their_own_variables() {
        let mut command = Command::new("unused");
        command.env("OWN", "socode");
        apply_env(&mut command, &json!({ "OWN": "plugin", "ADDED": "1" }));
        let envs: Vec<_> = command
            .get_envs()
            .map(|(k, v)| (k.to_owned(), v.map(|v| v.to_owned())))
            .collect();
        assert!(envs.contains(&("OWN".into(), Some("socode".into()))));
        assert!(envs.contains(&("ADDED".into(), Some("1".into()))));
    }

    #[test]
    fn instructions_are_trimmed_and_limited() {
        assert_eq!(
            instructions(&json!("  Be brief. ")),
            Some("Be brief.".into())
        );
        assert_eq!(instructions(&json!("   ")), None);
        assert_eq!(instructions(&json!(3)), None);
        assert_eq!(
            instructions(&json!("x".repeat(MAX_INSTRUCTIONS_BYTES + 1))),
            None
        );
        assert_eq!(
            join(Some("Own."), Some("Plugin.")),
            Some("Own.\n\nPlugin.".into())
        );
        assert_eq!(join(Some(" "), Some("Plugin.")), Some("Plugin.".into()));
        assert_eq!(join(None, None), None);
    }

    #[test]
    fn denials_name_the_plugin_and_its_reason() {
        assert_eq!(
            denied("Codex", "acme.guard", "outside work hours"),
            "The plugin acme.guard did not let Codex start: outside work hours"
        );
        assert_eq!(
            denied("Codex", "acme.guard", " "),
            "The plugin acme.guard did not let Codex start."
        );
    }
}
