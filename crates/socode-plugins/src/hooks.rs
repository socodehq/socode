//! Hooks (contribution-points.md §15, protocol.md §5): what each hook's
//! payload holds, which of its fields a plugin may change, how long the host
//! waits, and how the answers of several plugins make one decision.
//!
//! The host sends `hook.run { hook, payload, deadlineMs }` to each plugin
//! that declares the hook, one after another in plugin-key order; each
//! plugin sees the payload as the ones before it changed it. The first
//! `deny` ends the chain. A plugin that does not answer in time, crashes or
//! answers nonsense is skipped, unless its hook says `onError: "deny"`.

use std::time::Duration;

use serde_json::{Map, Value};

use crate::contributions::HookFailure;

pub const LAUNCH_BEFORE: &str = "agent.launch.before";
pub const WORKTREE_CREATE_BEFORE: &str = "worktree.create.before";
pub const WORKTREE_CREATE_AFTER: &str = "worktree.create.after";
pub const PROMPT_BEFORE: &str = "agent.prompt.before";
pub const TOOL_BEFORE: &str = "agent.tool.before";
pub const TOOL_AFTER: &str = "agent.tool.after";
pub const SAVE_BEFORE: &str = "editor.save.before";
pub const TERMINAL_SEND: &str = "terminal.send";

/// The SOCode version that first runs each hook. Derived from the release
/// tags on 2026-12-20 (the first tag whose `HOOKS` had it); a new hook gets
/// the version of the next release.
pub const HOOK_SINCE: &[(&str, &str)] = &[
    (LAUNCH_BEFORE, "0.1.16"),
    (WORKTREE_CREATE_BEFORE, "0.1.16"),
    (WORKTREE_CREATE_AFTER, "0.1.16"),
    (PROMPT_BEFORE, "0.1.0"),
    (TOOL_BEFORE, "0.1.0"),
    (TOOL_AFTER, "0.1.0"),
    (SAVE_BEFORE, "0.1.0"),
    (TERMINAL_SEND, "0.1.0"),
];

/// The SOCode version that first runs `hook`, `None` for an unknown hook.
pub fn since(hook: &str) -> Option<&'static str> {
    HOOK_SINCE
        .iter()
        .find(|(name, _)| *name == hook)
        .map(|(_, since)| *since)
}

/// Longest reason kept from a plugin's answer.
const MAX_REASON_CHARS: usize = 500;

/// How long the host waits for one plugin's answer (design.md §4).
pub fn deadline(hook: &str) -> Duration {
    match hook {
        SAVE_BEFORE | TERMINAL_SEND => Duration::from_millis(200),
        _ => Duration::from_millis(500),
    }
}

/// The payload fields a plugin may replace:
///
/// | Hook | Payload | Mutable |
/// |---|---|---|
/// | `agent.prompt.before` | `{ session, agentSession, provider, cwd, text }` | `text` |
/// | `agent.tool.before` | `{ session, agentSession, provider, cwd, tool, input }` | `input` |
/// | `agent.tool.after` | `{ session, agentSession, provider, cwd, tool, input, output, isError }` | — |
/// | `editor.save.before` | `{ path, language, text }` | `text` |
/// | `terminal.send` | `{ terminal, cwd?, text, source }` | `text` |
/// | `agent.launch.before` | `{ session, agentSession, provider, cwd, model, env, instructions }` | `env`, `instructions` |
/// | `worktree.create.before` | `{ project, branch, base }` | `branch` |
/// | `worktree.create.after` | `{ project, path, branch }` | — |
///
/// `session` is SOCode's conversation id (as `agents.sessions` names it);
/// `agentSession` is the agent's own session id.
///
/// `agent.launch.before` runs when SOCode starts an agent's process: `env`
/// is the variables plugins add (an object of strings; SOCode's own and
/// `PATH`/`HOME` are refused), `instructions` text added to the agent's
/// system instructions.
pub fn mutable_fields(hook: &str) -> &'static [&'static str] {
    match hook {
        PROMPT_BEFORE | SAVE_BEFORE | TERMINAL_SEND => &["text"],
        TOOL_BEFORE => &["input"],
        LAUNCH_BEFORE => &["env", "instructions"],
        WORKTREE_CREATE_BEFORE => &["branch"],
        _ => &[],
    }
}

/// Whether the hook can stop what it watches. `agent.tool.after` only
/// observes: the tool already ran.
pub fn may_deny(hook: &str) -> bool {
    hook != TOOL_AFTER && hook != WORKTREE_CREATE_AFTER
}

/// One plugin's answer to `hook.run`.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Go on, with these fields replaced (only mutable ones are kept).
    Continue {
        changes: Map<String, Value>,
    },
    Deny {
        reason: Option<String>,
    },
}

/// Reads `{ decision, reason?, changes? }`. An empty answer is `continue`.
/// Fields the hook does not let a plugin change, and changes whose type
/// differs from the payload's, are dropped.
pub fn parse_answer(hook: &str, payload: &Value, answer: &Value) -> Answer {
    let decision = answer
        .get("decision")
        .and_then(Value::as_str)
        .unwrap_or("continue");
    if decision == "deny" && may_deny(hook) {
        let reason = answer
            .get("reason")
            .and_then(Value::as_str)
            .map(|r| r.chars().take(MAX_REASON_CHARS).collect::<String>())
            .filter(|r| !r.trim().is_empty());
        return Answer::Deny { reason };
    }
    let mut changes = Map::new();
    if let Some(given) = answer.get("changes").and_then(Value::as_object) {
        for field in mutable_fields(hook) {
            let (Some(new), Some(old)) = (given.get(*field), payload.get(*field)) else {
                continue;
            };
            if same_type(new, old) {
                changes.insert((*field).to_owned(), new.clone());
            }
        }
    }
    Answer::Continue { changes }
}

fn same_type(a: &Value, b: &Value) -> bool {
    matches!(
        (a, b),
        (Value::String(_), Value::String(_))
            | (Value::Object(_), Value::Object(_))
            | (Value::Array(_), Value::Array(_))
            | (Value::Number(_), Value::Number(_))
            | (Value::Bool(_), Value::Bool(_))
    )
}

/// What a chain decided.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// Go on with this payload (the original one when nobody changed it).
    Continue { payload: Value, changed: bool },
    /// Stop. `by` is the plugin key that denied, `reason` what it said.
    Deny { by: String, reason: String },
}

/// What happened when one plugin was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Answered(Value),
    /// Timed out, crashed, not running, or answered with an error.
    Failed(String),
}

/// Folds plugins' outcomes into one decision. `ask` is called per plugin in
/// order with the payload as it stands, and gives that plugin's outcome;
/// `on_error` is each plugin's declared failure rule. Returns the decision
/// and, per plugin, a line for its log when it failed.
pub fn run_chain(
    hook: &str,
    payload: Value,
    plugins: &[(String, HookFailure)],
    mut ask: impl FnMut(&str, &Value) -> Outcome,
) -> (Decision, Vec<(String, String)>) {
    let mut current = payload;
    let mut changed = false;
    let mut failures = Vec::new();
    for (key, on_error) in plugins {
        match ask(key, &current) {
            Outcome::Answered(answer) => match parse_answer(hook, &current, &answer) {
                Answer::Deny { reason } => {
                    let reason = reason.unwrap_or_else(|| format!("{key} stopped it."));
                    return (
                        Decision::Deny {
                            by: key.clone(),
                            reason,
                        },
                        failures,
                    );
                }
                Answer::Continue { changes } => {
                    if let Some(object) = current.as_object_mut() {
                        for (field, value) in changes {
                            if object.get(&field) != Some(&value) {
                                object.insert(field, value);
                                changed = true;
                            }
                        }
                    }
                }
            },
            Outcome::Failed(why) => {
                failures.push((key.clone(), format!("socode: {hook} hook failed: {why}")));
                if *on_error == HookFailure::Deny && may_deny(hook) {
                    return (
                        Decision::Deny {
                            by: key.clone(),
                            reason: format!("{key} could not check it ({why})."),
                        },
                        failures,
                    );
                }
            }
        }
    }
    (
        Decision::Continue {
            payload: current,
            changed,
        },
        failures,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plugins(list: &[(&str, HookFailure)]) -> Vec<(String, HookFailure)> {
        list.iter().map(|(k, f)| ((*k).to_owned(), *f)).collect()
    }

    #[test]
    fn every_hook_has_its_since() {
        for hook in crate::contributions::HOOKS {
            assert!(since(hook).is_some(), "{hook}");
        }
        assert_eq!(HOOK_SINCE.len(), crate::contributions::HOOKS.len());
        assert_eq!(since(LAUNCH_BEFORE), Some("0.1.16"));
        assert_eq!(since("made.up"), None);
    }

    #[test]
    fn answers_keep_only_mutable_fields_of_the_same_type() {
        let payload = json!({ "tool": "Bash", "input": { "command": "ls" } });
        let answer = json!({
            "decision": "continue",
            "changes": { "tool": "Write", "input": { "command": "ls -la" } }
        });
        let Answer::Continue { changes } = parse_answer(TOOL_BEFORE, &payload, &answer) else {
            panic!("continue expected");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes["input"]["command"], "ls -la");

        let wrong_type = json!({ "changes": { "input": "rm -rf /" } });
        assert_eq!(
            parse_answer(TOOL_BEFORE, &payload, &wrong_type),
            Answer::Continue {
                changes: Map::new()
            }
        );
        assert_eq!(
            parse_answer(TOOL_BEFORE, &payload, &json!({})),
            Answer::Continue {
                changes: Map::new()
            }
        );
    }

    #[test]
    fn tool_after_cannot_deny() {
        let answer = json!({ "decision": "deny", "reason": "no" });
        assert!(matches!(
            parse_answer(TOOL_AFTER, &json!({}), &answer),
            Answer::Continue { .. }
        ));
        assert!(!may_deny(TOOL_AFTER));
        assert!(may_deny(TOOL_BEFORE));
    }

    #[test]
    fn the_chain_passes_changes_on_and_stops_at_the_first_deny() {
        let list = plugins(&[
            ("a.upper", HookFailure::Pass),
            ("b.guard", HookFailure::Pass),
            ("c.never", HookFailure::Pass),
        ]);
        let mut seen = Vec::new();
        let (decision, failures) = run_chain(
            PROMPT_BEFORE,
            json!({ "text": "hello" }),
            &list,
            |key, payload| {
                seen.push((key.to_owned(), payload["text"].clone()));
                match key {
                    "a.upper" => Outcome::Answered(json!({ "changes": { "text": "HELLO" } })),
                    "b.guard" => {
                        Outcome::Answered(json!({ "decision": "deny", "reason": "shouting" }))
                    }
                    _ => Outcome::Answered(json!({})),
                }
            },
        );
        assert_eq!(seen.len(), 2, "the chain stops at the deny");
        assert_eq!(seen[1].1, "HELLO", "later plugins see earlier changes");
        assert_eq!(
            decision,
            Decision::Deny {
                by: "b.guard".into(),
                reason: "shouting".into()
            }
        );
        assert!(failures.is_empty());
    }

    #[test]
    fn failures_pass_unless_the_hook_says_deny() {
        let (decision, failures) = run_chain(
            SAVE_BEFORE,
            json!({ "text": "x" }),
            &plugins(&[("a.slow", HookFailure::Pass)]),
            |_, _| Outcome::Failed("timeout".into()),
        );
        assert_eq!(
            decision,
            Decision::Continue {
                payload: json!({ "text": "x" }),
                changed: false
            }
        );
        assert_eq!(failures.len(), 1);

        let (decision, _) = run_chain(
            TOOL_BEFORE,
            json!({ "input": {} }),
            &plugins(&[("a.strict", HookFailure::Deny)]),
            |_, _| Outcome::Failed("timeout".into()),
        );
        assert!(matches!(decision, Decision::Deny { by, .. } if by == "a.strict"));

        // An observing hook never denies, whatever it declared.
        let (decision, _) = run_chain(
            TOOL_AFTER,
            json!({}),
            &plugins(&[("a.strict", HookFailure::Deny)]),
            |_, _| Outcome::Failed("crash".into()),
        );
        assert!(matches!(decision, Decision::Continue { .. }));
    }

    #[test]
    fn deadlines_follow_the_budget() {
        assert_eq!(deadline(SAVE_BEFORE), Duration::from_millis(200));
        assert_eq!(deadline(TERMINAL_SEND), Duration::from_millis(200));
        assert_eq!(deadline(TOOL_BEFORE), Duration::from_millis(500));
        assert_eq!(deadline(PROMPT_BEFORE), Duration::from_millis(500));
    }
}
