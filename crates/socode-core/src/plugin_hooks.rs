//! Running plugin hooks (contribution-points.md §15, protocol.md §5).
//!
//! The app keeps the list of running workers that serve each hook here
//! ([`set_subscribers`]); whoever is about to do something a hook watches
//! (send a prompt, run a tool, save a file, type into a terminal) asks
//! [`subscribed`] first and, only when someone listens, [`run`]s the chain
//! off the main thread. The decision logic is `socode_plugins::hooks`.
//!
//! Claude Code runs `agent.tool.before` through its own hook mechanism: a
//! `PreToolUse` command hook runs `<socode> plugin-hook <hook> --data-dir
//! <dir>` ([`claude_hook_command`]), which asks the running app through the
//! development door (`hook.run`).

use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use serde_json::{json, Value};
use socode_plugins::capabilities::{Capability, Kind};
use socode_plugins::contributions::HookFailure;
use socode_plugins::hooks::{self, Decision, Outcome};
use socode_plugins::protocol::ErrorCode;

use crate::plugin_worker::Worker;

/// The subcommand Claude Code's command hook runs.
pub const SUBCOMMAND: &str = "plugin-hook";
/// How long Claude Code lets the command hook run, in seconds: room for
/// several plugins' 500 ms each and the app's door.
const CLAUDE_TIMEOUT_SECONDS: u64 = 30;
/// Longest hook input read from Claude Code.
const MAX_STDIN_BYTES: u64 = 4 * 1024 * 1024;

/// One plugin that answers a hook.
#[derive(Clone)]
pub struct Subscriber {
    pub key: String,
    pub worker: Worker,
    pub on_error: HookFailure,
}

static SUBSCRIBERS: LazyLock<RwLock<HashMap<String, Vec<Subscriber>>>> =
    LazyLock::new(Default::default);
/// Whether any hook has a subscriber: the fast path for everyone.
static ANY: AtomicBool = AtomicBool::new(false);
/// Hears of each missed deadline, with the plugin's key.
type OnMissed = Box<dyn Fn(&str) + Send>;
static ON_MISSED: Mutex<Option<OnMissed>> = Mutex::new(None);
/// SOCode's conversation id for each agent session id the app has seen.
static SESSIONS: LazyLock<RwLock<HashMap<String, i64>>> = LazyLock::new(Default::default);

/// Records that the agent's own session `agent` belongs to SOCode's
/// conversation `conversation`, so hook payloads name the conversation as
/// `agents.sessions` and `agents.transcript` do.
pub fn link_session(agent: &str, conversation: i64) {
    if agent.is_empty() {
        return;
    }
    if let Ok(mut sessions) = SESSIONS.write() {
        // Bounded: the oldest links are not worth keeping past this.
        if sessions.len() >= 4096 {
            sessions.clear();
        }
        sessions.insert(agent.to_owned(), conversation);
    }
}

/// Payloads carry SOCode's conversation as `session` and the agent's own
/// session id as `agentSession`. A payload built where only the agent's id
/// is known (`session` set, `agentSession` missing) is turned into that
/// shape here.
fn name_conversation(mut payload: Value) -> Value {
    let Some(object) = payload.as_object_mut() else {
        return payload;
    };
    if object.contains_key("agentSession") {
        return payload;
    }
    let agent = object
        .get("session")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if agent.is_empty() {
        return payload;
    }
    let conversation = SESSIONS.read().ok().and_then(|s| s.get(&agent).copied());
    object.insert("agentSession".into(), Value::String(agent));
    object.insert(
        "session".into(),
        conversation.map_or(Value::String(String::new()), |id| {
            Value::String(id.to_string())
        }),
    );
    payload
}

/// The capability a plugin needs to receive `hook`.
pub fn capability(hook: &str) -> Kind {
    match hook {
        hooks::SAVE_BEFORE => Kind::EditorWrite,
        hooks::TERMINAL_SEND => Kind::TerminalSend,
        hooks::WORKTREE_CREATE_BEFORE | hooks::WORKTREE_CREATE_AFTER => Kind::WorkspaceWorktrees,
        _ => Kind::AgentHooks,
    }
}

/// Whether `granted` lets a plugin receive `hook`.
pub fn may_hook(hook: &str, granted: &[Capability]) -> bool {
    let needed = capability(hook);
    granted.iter().any(|c| c.kind == needed)
}

/// Replaces every hook's subscribers (hook name → plugins). Each list is
/// kept in plugin-key order, the order the chain asks them in.
pub fn set_subscribers(mut subscribers: HashMap<String, Vec<Subscriber>>) {
    subscribers.retain(|_, list| !list.is_empty());
    for list in subscribers.values_mut() {
        list.sort_by(|a, b| a.key.cmp(&b.key));
        list.dedup_by(|a, b| a.key == b.key);
    }
    let any = !subscribers.is_empty();
    if let Ok(mut current) = SUBSCRIBERS.write() {
        *current = subscribers;
    }
    ANY.store(any, Ordering::SeqCst);
}

/// Whether any plugin listens to `hook`. Cheap; when it is `false` callers
/// skip all hook work.
pub fn subscribed(hook: &str) -> bool {
    ANY.load(Ordering::SeqCst)
        && SUBSCRIBERS
            .read()
            .is_ok_and(|s| s.get(hook).is_some_and(|l| !l.is_empty()))
}

/// Calls `listener` whenever a plugin misses a hook's deadline.
pub fn on_missed(listener: impl Fn(&str) + Send + 'static) {
    if let Ok(mut current) = ON_MISSED.lock() {
        *current = Some(Box::new(listener));
    }
}

fn missed(key: &str) {
    crate::plugin_stats::missed_deadline(key, std::time::Instant::now());
    if let Some(listener) = ON_MISSED.lock().ok().as_deref().and_then(Option::as_ref) {
        listener(key);
    }
}

/// Runs `hook`'s chain on `payload`, without the plugins that are off in the
/// project the payload is about. Blocks for up to the hook's deadline
/// per plugin: call it off the main thread. With no subscribers it
/// continues with the payload unchanged.
pub fn run(hook: &str, payload: Value) -> Decision {
    run_for(hook, payload, None, None)
}

/// [`run`] with only `plugin`'s hook when one is named (`plugin dev hook`),
/// wherever it is. `project` is the folder the agent session belongs to,
/// when the payload's `cwd` may have left it.
pub fn run_for(
    hook: &str,
    payload: Value,
    plugin: Option<&str>,
    project: Option<&str>,
) -> Decision {
    let off = off_for(&payload, project);
    let subscribers: Vec<Subscriber> = SUBSCRIBERS
        .read()
        .ok()
        .and_then(|s| s.get(hook).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| match plugin {
            Some(key) => s.key == key,
            None => !off.contains(&s.key),
        })
        .collect();
    let payload = name_conversation(payload);
    let workers: HashMap<String, Worker> = subscribers
        .iter()
        .map(|s| (s.key.clone(), s.worker.clone()))
        .collect();
    let plugins: Vec<(String, HookFailure)> = subscribers
        .into_iter()
        .map(|s| (s.key, s.on_error))
        .collect();
    let deadline = hooks::deadline(hook);
    chain(
        hook,
        payload,
        &plugins,
        |key, payload| {
            let Some(worker) = workers.get(key).filter(|w| w.alive()) else {
                return Outcome::Failed("the plugin is not running".into());
            };
            let params = json!({
                "hook": hook,
                "payload": payload,
                "deadlineMs": deadline.as_millis() as u64,
            });
            match worker.request("hook.run", params, deadline) {
                Ok(answer) => Outcome::Answered(answer),
                Err(error) => {
                    if error.code == ErrorCode::Timeout {
                        missed(key);
                        Outcome::Failed(format!("no answer within {} ms", deadline.as_millis()))
                    } else {
                        Outcome::Failed(error.message)
                    }
                }
            }
        },
        |key, line| {
            if let Some(worker) = workers.get(key) {
                worker.note(line);
            }
        },
    )
}

/// The plugins a hook skips: those off in the session's `project`, or else in
/// the place the payload names.
fn off_for(payload: &Value, project: Option<&str>) -> Arc<BTreeSet<String>> {
    project
        .filter(|p| !p.is_empty())
        .or_else(|| crate::plugin_scope::place(payload))
        .map(crate::plugin_scope::off_at)
        .unwrap_or_default()
}

/// [`hooks::run_chain`], with each failure written by `note` to the
/// failing plugin's log.
fn chain(
    hook: &str,
    payload: Value,
    plugins: &[(String, HookFailure)],
    ask: impl FnMut(&str, &Value) -> Outcome,
    mut note: impl FnMut(&str, &str),
) -> Decision {
    if plugins.is_empty() {
        return Decision::Continue {
            payload,
            changed: false,
        };
    }
    let (decision, failures) = hooks::run_chain(hook, payload, plugins, ask);
    for (key, line) in failures {
        note(&key, &line);
    }
    decision
}

/// The development door's answer to `hook.run` for `decision`.
pub fn door_answer(decision: &Decision) -> Value {
    match decision {
        Decision::Continue { payload, changed } => json!({
            "ok": true,
            "decision": "continue",
            "changed": changed,
            "payload": payload,
        }),
        Decision::Deny { by, reason } => json!({
            "ok": true,
            "decision": "deny",
            "by": by,
            "reason": reason,
        }),
    }
}

// ---- Claude Code's command hook ----------------------------------------------

/// Claude Code's settings `hooks` object running `agent.tool.before`
/// through `executable`, for an app whose data folder is `data_dir`.
/// `agent.tool.after` is not here: the app sees every finished tool call
/// itself, for every provider.
pub fn claude_settings_hooks(executable: &Path, data_dir: &Path) -> Value {
    let command = format!(
        "{} {SUBCOMMAND} {} --data-dir {}",
        shell_quote(&executable.to_string_lossy()),
        hooks::TOOL_BEFORE,
        shell_quote(&data_dir.to_string_lossy()),
    );
    json!({
        "PreToolUse": [{
            "matcher": "*",
            "hooks": [{
                "type": "command",
                "command": command,
                "timeout": CLAUDE_TIMEOUT_SECONDS,
            }],
        }],
    })
}

/// `text` as one POSIX shell word.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// `socode plugin-hook <hook> --data-dir <dir>`: reads Claude Code's hook
/// input from stdin, asks the app running on `data_dir`, and prints Claude
/// Code's hook output. Never blocks the agent because of SOCode: when the
/// app is not running, or anything fails, it prints nothing (the call goes
/// through Claude's normal permission flow).
pub fn claude_hook_command(hook: &str, data_dir: &Path) {
    let mut input = String::new();
    if std::io::stdin()
        .take(MAX_STDIN_BYTES)
        .read_to_string(&mut input)
        .is_err()
    {
        return;
    }
    let Ok(input) = serde_json::from_str::<Value>(&input) else {
        return;
    };
    let Some(payload) = claude_payload(hook, &input) else {
        return;
    };
    let mut answer = Value::Null;
    let asked = crate::plugin_dev::request(
        data_dir,
        "hook.run",
        json!({
            "hook": hook,
            "payload": payload,
            // Where the session started: its `cwd` follows the agent's `cd`,
            // which must not choose the plugins that watch it.
            "project": std::env::var("CLAUDE_PROJECT_DIR").unwrap_or_default(),
        }),
        |line| {
            answer = line;
            false
        },
    );
    if asked.is_err() {
        return;
    }
    if let Some(output) = claude_output(hook, &payload, &answer) {
        println!("{output}");
    }
}

/// The hook payload for Claude Code's hook input, or `None` for a hook
/// this command does not run.
fn claude_payload(hook: &str, input: &Value) -> Option<Value> {
    if hook != hooks::TOOL_BEFORE {
        return None;
    }
    let tool_input = match &input["tool_input"] {
        Value::Object(_) => input["tool_input"].clone(),
        _ => json!({}),
    };
    Some(json!({
        "session": input["session_id"].as_str().unwrap_or_default(),
        "provider": "claude",
        "cwd": input["cwd"].as_str().unwrap_or_default(),
        "tool": input["tool_name"].as_str().unwrap_or_default(),
        "input": tool_input,
    }))
}

/// Claude Code's hook output for the app's answer: a deny, a changed
/// input, or nothing (the permission flow stays as it was).
fn claude_output(hook: &str, payload: &Value, answer: &Value) -> Option<Value> {
    if answer["ok"] != true || hook != hooks::TOOL_BEFORE {
        return None;
    }
    match answer["decision"].as_str() {
        Some("deny") => {
            let by = answer["by"].as_str().unwrap_or("a SOCode plugin");
            let reason = answer["reason"].as_str().unwrap_or_default();
            Some(json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": format!("Blocked by the SOCode plugin {by}: {reason}"),
                }
            }))
        }
        Some("continue") => {
            let input = &answer["payload"]["input"];
            (input.is_object() && *input != payload["input"]).then(|| {
                // No `permissionDecision`: Claude asks or allows as it
                // would have, now judging the changed input.
                json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "updatedInput": input,
                    }
                })
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn payloads_name_the_conversation_and_the_agent_session() {
        link_session("claude-abc", 42);
        let named = name_conversation(serde_json::json!({ "session": "claude-abc", "text": "x" }));
        assert_eq!(named["session"], "42");
        assert_eq!(named["agentSession"], "claude-abc");
        let unknown = name_conversation(serde_json::json!({ "session": "other" }));
        assert_eq!(unknown["session"], "");
        assert_eq!(unknown["agentSession"], "other");
        let given = serde_json::json!({ "session": "7", "agentSession": "a" });
        assert_eq!(name_conversation(given.clone()), given);
    }

    use super::*;

    #[test]
    fn an_agent_cannot_leave_a_guard_behind_with_cd() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.join(".git")).unwrap();
            path.canonicalize().unwrap().to_string_lossy().into_owned()
        };
        let (guarded, open) = (folder("guarded"), folder("open"));
        let own = [(open.clone(), ["a.guard".to_owned()].into())].into();
        crate::plugin_scope::publish(own, &[]);
        let skipped = |cwd: &str, project: Option<&str>| {
            off_for(&json!({ "cwd": cwd }), project).contains("a.guard")
        };
        assert!(skipped(&open, None));
        assert!(!skipped(&guarded, None));
        // The session belongs to the guarded project wherever it goes.
        assert!(!skipped(&open, Some(&guarded)));
        assert!(skipped(&guarded, Some(&open)));
        crate::plugin_scope::publish(Default::default(), &[]);
    }

    #[test]
    fn no_subscribers_continue_unchanged() {
        let payload = json!({ "text": "hello" });
        let mut asked = false;
        let decision = chain(
            hooks::PROMPT_BEFORE,
            payload.clone(),
            &[],
            |_, _| {
                asked = true;
                Outcome::Failed("never".into())
            },
            |_, _| {},
        );
        assert!(!asked);
        assert_eq!(
            decision,
            Decision::Continue {
                payload,
                changed: false
            }
        );
        // Nobody registered this hook in this process.
        assert!(!subscribed("editor.save.before.none"));
        assert!(matches!(
            run("editor.save.before.none", json!({ "text": "x" })),
            Decision::Continue { changed: false, .. }
        ));
    }

    #[test]
    fn failures_are_noted_for_the_failing_plugin() {
        let plugins = vec![
            ("a.slow".to_owned(), HookFailure::Pass),
            ("b.fine".to_owned(), HookFailure::Pass),
        ];
        let mut notes = Vec::new();
        let decision = chain(
            hooks::TERMINAL_SEND,
            json!({ "text": "ls" }),
            &plugins,
            |key, _| match key {
                "a.slow" => Outcome::Failed("no answer within 200 ms".into()),
                _ => Outcome::Answered(json!({ "changes": { "text": "ls -la" } })),
            },
            |key, line| notes.push((key.to_owned(), line.to_owned())),
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, "a.slow");
        assert!(notes[0].1.contains("terminal.send"), "{}", notes[0].1);
        assert_eq!(
            decision,
            Decision::Continue {
                payload: json!({ "text": "ls -la" }),
                changed: true
            }
        );
    }

    #[test]
    fn capabilities_follow_the_hook() {
        assert_eq!(capability(hooks::PROMPT_BEFORE), Kind::AgentHooks);
        assert_eq!(capability(hooks::TOOL_AFTER), Kind::AgentHooks);
        assert_eq!(capability(hooks::SAVE_BEFORE), Kind::EditorWrite);
        assert_eq!(capability(hooks::TERMINAL_SEND), Kind::TerminalSend);
        assert!(may_hook(
            hooks::TOOL_BEFORE,
            &[Capability::new(Kind::AgentHooks)]
        ));
        assert!(!may_hook(
            hooks::SAVE_BEFORE,
            &[Capability::new(Kind::AgentHooks)]
        ));
    }

    #[test]
    fn claude_gets_a_deny_a_changed_input_or_nothing() {
        let input = json!({
            "session_id": "s1",
            "cwd": "/p",
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": "rm -rf /" },
        });
        let payload = claude_payload(hooks::TOOL_BEFORE, &input).unwrap();
        assert_eq!(payload["tool"], "Bash");
        assert_eq!(payload["provider"], "claude");
        assert!(claude_payload(hooks::TOOL_AFTER, &input).is_none());

        let deny = door_answer(&Decision::Deny {
            by: "acme.guard".into(),
            reason: "too dangerous".into(),
        });
        let output = claude_output(hooks::TOOL_BEFORE, &payload, &deny).unwrap();
        assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(output["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("too dangerous"));

        let mut changed = payload.clone();
        changed["input"]["command"] = "ls".into();
        let answer = door_answer(&Decision::Continue {
            payload: changed,
            changed: true,
        });
        let output = claude_output(hooks::TOOL_BEFORE, &payload, &answer).unwrap();
        assert_eq!(
            output["hookSpecificOutput"]["updatedInput"]["command"],
            "ls"
        );
        assert!(output["hookSpecificOutput"]
            .get("permissionDecision")
            .is_none());

        let same = door_answer(&Decision::Continue {
            payload: payload.clone(),
            changed: false,
        });
        assert!(claude_output(hooks::TOOL_BEFORE, &payload, &same).is_none());
        assert!(claude_output(hooks::TOOL_BEFORE, &payload, &json!({ "ok": false })).is_none());
    }

    #[test]
    fn claude_settings_quote_paths_with_spaces() {
        let hooks = claude_settings_hooks(
            Path::new("/Applications/SOCode.app/Contents/MacOS/socode-gpui"),
            Path::new("/Users/a/Library/Application Support/SOCode"),
        );
        let entry = &hooks["PreToolUse"][0];
        assert_eq!(entry["matcher"], "*");
        assert_eq!(
            entry["hooks"][0]["command"],
            "'/Applications/SOCode.app/Contents/MacOS/socode-gpui' plugin-hook agent.tool.before \
             --data-dir '/Users/a/Library/Application Support/SOCode'"
        );
        assert!(hooks.get("PostToolUse").is_none());
    }
}
