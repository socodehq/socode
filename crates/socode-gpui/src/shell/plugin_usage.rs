//! `agents.usage` and `agents.limits` (docs/native/plugins/host-api.md §3),
//! served for `shell/plugin_agents.rs`. Usage sums the turn receipts SOCode
//! saves with a conversation's settings, read off the main thread; limits
//! answer from the accounts center's cache the usage view reads, so a plugin
//! asking often costs the providers at most one read a minute each. Nothing
//! here runs unless a plugin calls.

use crate::accounts::{Cached, Key};
use crate::plugin_api::Request;
use crate::runtime::{Database, locked};
use gpui::App;
use serde_json::{Value, json};
use socode_core::agent::{Settings, TurnMetrics};
use socode_core::plugins::socode_plugins::protocol::ErrorCode;
use socode_core::provider::Kind;
use socode_core::transcript::Row;
use socode_core::usage::{Snapshot, Window};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The providers SOCode reads plan limits for (`usage::fetch_for`).
const LIMIT_KINDS: [Kind; 6] = [
    Kind::Claude,
    Kind::Codex,
    Kind::OpenCode,
    Kind::Pi,
    Kind::Antigravity,
    Kind::Devin,
];
/// Plugins cause at most one read of a provider's limits per this long.
const PLUGIN_FETCH_GAP: Duration = Duration::from_secs(60);
/// How long `agents.limits` waits for reads in flight before answering.
const LIMITS_WAIT: Duration = Duration::from_secs(30);
const LIMITS_POLL: Duration = Duration::from_millis(250);

/// When plugins last made the accounts center read each provider.
#[derive(Default)]
struct PluginFetches(HashMap<Kind, Instant>);
impl gpui::Global for PluginFetches {}

/// `agents.usage` for a session the caller checked plugins see: its saved
/// turn receipts, context use and messages, read off the main thread.
pub(super) fn usage(request: Request, id: i64, provider: String, store: Database, cx: &App) {
    cx.background_executor()
        .spawn(async move {
            let read = (|| {
                let db = locked(&store)?;
                Ok::<_, String>((db.agent_settings(id)?, db.context_usage(id)?, db.load(id)?))
            })();
            match read {
                Ok((settings, context, transcript)) => request.ok(usage_json(
                    id,
                    &provider,
                    settings.as_ref(),
                    context,
                    &transcript.rows,
                )),
                Err(error) => request.fail(ErrorCode::ActionFailed, error),
            }
        })
        .detach();
}

/// The `AgentsUsageResult` of a conversation. Numbers no turn reported are
/// 0; SOCode keeps no cost, so `costUsd` is left out.
fn usage_json(
    id: i64,
    provider: &str,
    settings: Option<&Settings>,
    context: Option<socode_core::context::Usage>,
    rows: &[Row],
) -> Value {
    let (messages, prompts) = count_messages(rows);
    let receipts = settings.map(|settings| &settings.turns);
    let totals = receipts.map(sum_metrics).unwrap_or_default();
    // A turn is a provider run; steers that joined one are not turns. Older
    // conversations kept no receipts: their prompts count instead.
    let turns = receipts
        .map(|turns| {
            turns
                .values()
                .filter(|turn| turn.joined_turn.is_none())
                .count()
        })
        .filter(|count| *count > 0)
        .unwrap_or(prompts);
    let model = receipts
        .and_then(|turns| turns.iter().max_by_key(|(index, _)| **index))
        .and_then(|(_, turn)| {
            turn.model_id
                .clone()
                .filter(|model| !model.is_empty())
                .or_else(|| Some(turn.model.clone()).filter(|model| !model.is_empty()))
        })
        .or_else(|| settings.and_then(|settings| settings.model.clone()));
    let mut result = json!({
        "session": id.to_string(),
        "provider": provider,
        "messages": messages,
        "turns": turns,
        "inputTokens": totals.input_tokens,
        "outputTokens": totals.output_tokens,
        "cacheReadTokens": totals.cache_read_tokens,
        "cacheWriteTokens": totals.cache_write_tokens,
    });
    if let Some(model) = model {
        result["model"] = json!(model);
    }
    if let Some(context) = context {
        if context.used > 0 {
            result["contextUsed"] = json!(context.used);
        }
        if let Some(window) = context.window.filter(|window| *window > 0) {
            result["contextWindow"] = json!(window);
        }
    }
    result
}

/// Every turn's reported tokens, added up.
fn sum_metrics(turns: &HashMap<usize, socode_core::agent::TurnInfo>) -> TurnMetrics {
    turns.values().filter_map(|turn| turn.metrics).fold(
        TurnMetrics::default(),
        |mut total, metrics| {
            total.input_tokens += metrics.input_tokens;
            total.output_tokens += metrics.output_tokens;
            total.cache_read_tokens += metrics.cache_read_tokens;
            total.cache_write_tokens += metrics.cache_write_tokens;
            total
        },
    )
}

/// The user's and the agent's messages, joined as `agents.transcript` joins
/// rows, and how many of them are the user's.
fn count_messages(rows: &[Row]) -> (usize, usize) {
    let mut messages = 0;
    let mut prompts = 0;
    let mut last: Option<&str> = None;
    for row in rows {
        if !row.first && last == Some(row.role.as_str()) {
            continue;
        }
        last = Some(row.role.as_str());
        match row.role.as_str() {
            "user" => {
                messages += 1;
                prompts += 1;
            }
            "assistant" => messages += 1,
            _ => {}
        }
    }
    (messages, prompts)
}

/// `agents.limits`: the plan limits of `provider`, or of every provider
/// SOCode reads them for and the user is signed in to, as the usage view
/// shows them for the account selected in `project`. The accounts center's
/// cache answers; a provider not read lately is read once (at most once a
/// minute because of plugins) and the answer waits for it.
pub(super) fn limits(request: Request, project: &str, cx: &mut App) {
    let (kinds, all) = match request.params.get("provider").cloned() {
        None | Some(Value::Null) => (LIMIT_KINDS.to_vec(), true),
        Some(Value::String(id)) => match Kind::parse(&id) {
            Some(kind) => (vec![kind], false),
            None => {
                return request.fail(
                    ErrorCode::InvalidParams,
                    format!("Unknown provider \"{id}\"; agents.providers lists them"),
                );
            }
        },
        Some(_) => {
            return request.fail(ErrorCode::InvalidParams, "\"provider\" must be a string");
        }
    };
    let Some(center) = crate::accounts::get(cx) else {
        let providers: Vec<Value> = kinds
            .iter()
            .map(|kind| error_entry(*kind, "Usage is not available yet"))
            .collect();
        return request.ok(json!({ "providers": providers }));
    };
    let keys: Vec<(Kind, Key)> = kinds
        .into_iter()
        .map(|kind| {
            let profile = center.read(cx).selected(kind, project);
            (kind, Key::new(kind, profile, None))
        })
        .collect();
    for (kind, key) in &keys {
        if !LIMIT_KINDS.contains(kind) {
            continue;
        }
        let due = cx
            .try_global::<PluginFetches>()
            .and_then(|fetches| fetches.0.get(kind))
            .is_none_or(|at| at.elapsed() >= PLUGIN_FETCH_GAP);
        if !due {
            continue;
        }
        // Not forced: a snapshot the app read lately is kept.
        let started = center.update(cx, |center, cx| {
            let before = center.usage.get(key).is_some_and(|state| state.fetching);
            center.refresh(key.clone(), false, cx);
            !before && center.usage.get(key).is_some_and(|state| state.fetching)
        });
        if started {
            cx.default_global::<PluginFetches>()
                .0
                .insert(*kind, Instant::now());
        }
    }
    let pending: Vec<Key> = keys.iter().map(|(_, key)| key.clone()).collect();
    let waiting = move |cx: &App| {
        crate::accounts::get(cx).is_some_and(|center| {
            let center = center.read(cx);
            pending
                .iter()
                .any(|key| center.usage.get(key).is_some_and(|state| state.fetching))
        })
    };
    let answer = move |cx: &App| {
        let center = center.read(cx);
        let providers: Vec<Value> = keys
            .iter()
            .filter_map(|(kind, key)| {
                let state = center.usage.get(key);
                // Left out unasked: providers the user is not signed in to
                // or that keep no limits for the account.
                if all
                    && state
                        .and_then(|state| state.error.as_ref())
                        .is_some_and(|error| error.unavailable)
                    && state.is_none_or(|state| state.snapshot.is_none())
                {
                    return None;
                }
                Some(provider_limits(*kind, state))
            })
            .collect();
        json!({ "providers": providers })
    };
    if !waiting(&*cx) {
        return request.ok(answer(&*cx));
    }
    let started = Instant::now();
    cx.spawn(async move |cx| {
        while started.elapsed() < LIMITS_WAIT && cx.update(|cx| waiting(&*cx)) {
            cx.background_executor().timer(LIMITS_POLL).await;
        }
        let result = cx.update(|cx| answer(&*cx));
        request.ok(result);
    })
    .detach();
}

fn error_entry(kind: Kind, error: &str) -> Value {
    json!({ "provider": kind.id(), "windows": [], "error": error })
}

/// One `ProviderLimits`: the cached snapshot's windows (a stale one kept
/// after a failed read included), else why there is none.
fn provider_limits(kind: Kind, state: Option<&Cached>) -> Value {
    if !LIMIT_KINDS.contains(&kind) {
        return error_entry(
            kind,
            &format!("SOCode does not read plan limits for {}", kind.label()),
        );
    }
    let Some(state) = state else {
        return error_entry(kind, "Usage has not been read yet");
    };
    match &state.snapshot {
        Some(snapshot) => snapshot_limits(kind, snapshot),
        None => match &state.error {
            Some(error) => error_entry(kind, &error.message),
            None if state.fetching => error_entry(kind, "Still reading usage; ask again shortly"),
            None => error_entry(kind, "Usage has not been read yet"),
        },
    }
}

fn snapshot_limits(kind: Kind, snapshot: &Snapshot) -> Value {
    let mut windows: Vec<Value> = snapshot
        .windows
        .iter()
        .map(|window| window_json(window_name(window.minutes), window))
        .collect();
    windows.extend(snapshot.scoped.iter().map(|scoped| {
        window_json(
            format!("{} ({})", window_name(scoped.window.minutes), scoped.label),
            &scoped.window,
        )
    }));
    let mut entry = json!({ "provider": kind.id(), "windows": windows });
    let credits = snapshot
        .credits
        .as_ref()
        .map(|credits| credits.summary())
        .or_else(|| {
            snapshot
                .extra_usage_balance
                .map(|balance| format!("${balance:.2} extra usage balance"))
        });
    if let Some(credits) = credits {
        entry["credits"] = json!(credits);
    }
    entry
}

fn window_json(label: String, window: &Window) -> Value {
    let mut value = json!({ "label": label, "usedPercent": window.used_percent });
    if let Some(at) = window.resets_at {
        // Snapshots keep Unix milliseconds; plugins get seconds.
        value["resetsAt"] = json!(at.div_euclid(1000));
    }
    value
}

/// A window's name from its length, as people say it.
fn window_name(minutes: u64) -> String {
    match minutes {
        1_440 => "Daily".into(),
        10_080 => "Weekly".into(),
        43_200 => "Monthly".into(),
        60 => "1 hour".into(),
        n if n % 60 == 0 => format!("{} hours", n / 60),
        n => format!("{n} minutes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_core::agent::TurnInfo;
    use socode_core::usage::{Credits, FetchError, ScopedLimit};

    fn row(role: &str, text: &str, first: bool) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first,
            sent_at: None,
        }
    }

    fn turn(input: u64, output: u64, joined: Option<usize>) -> TurnInfo {
        TurnInfo {
            joined_turn: joined,
            model: "Model".into(),
            model_id: Some("model-1".into()),
            metrics: Some(TurnMetrics {
                input_tokens: input,
                output_tokens: output,
                cache_read_tokens: 1,
                cache_write_tokens: 2,
                cache_hit_percent: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn messages_join_continued_rows_and_skip_tools() {
        let rows = [
            row("user", "hi", true),
            row("assistant", "a", true),
            row("assistant", "b", false),
            row("tool", "{}", true),
            row("thinking", "...", true),
            row("assistant", "c", true),
            row("user", "again", true),
        ];
        assert_eq!(count_messages(&rows), (4, 2));
    }

    #[test]
    fn usage_sums_every_receipt_and_counts_runs_as_turns() {
        let mut settings = Settings::default();
        settings.turns.insert(0, turn(10, 5, None));
        settings.turns.insert(2, turn(0, 0, Some(0)));
        settings.turns.insert(4, turn(7, 3, None));
        settings.turns.get_mut(&4).unwrap().model_id = Some("model-2".into());
        let rows = [row("user", "hi", true), row("assistant", "a", true)];
        let context = socode_core::context::Usage {
            used: 1200,
            window: Some(200_000),
        };
        let usage = usage_json(42, "claude", Some(&settings), Some(context), &rows);
        assert_eq!(usage["session"], "42");
        assert_eq!(usage["provider"], "claude");
        assert_eq!(usage["model"], "model-2");
        assert_eq!(usage["messages"], 2);
        assert_eq!(usage["turns"], 2);
        assert_eq!(usage["inputTokens"], 17);
        assert_eq!(usage["outputTokens"], 8);
        assert_eq!(usage["cacheReadTokens"], 3);
        assert_eq!(usage["cacheWriteTokens"], 6);
        assert_eq!(usage["contextUsed"], 1200);
        assert_eq!(usage["contextWindow"], 200_000);
        assert!(usage.get("costUsd").is_none());
    }

    #[test]
    fn usage_without_receipts_counts_prompts_and_reports_zeros() {
        let rows = [
            row("user", "one", true),
            row("assistant", "a", true),
            row("user", "two", true),
        ];
        let usage = usage_json(7, "codex", None, None, &rows);
        assert_eq!(usage["turns"], 2);
        assert_eq!(usage["messages"], 3);
        assert_eq!(usage["inputTokens"], 0);
        assert!(usage.get("model").is_none());
        assert!(usage.get("contextUsed").is_none());
        assert!(usage.get("contextWindow").is_none());
    }

    #[test]
    fn limits_map_windows_scoped_limits_and_credits() {
        let snapshot = Snapshot {
            windows: vec![
                Window {
                    used_percent: 40.,
                    minutes: 300,
                    resets_at: Some(1_700_000_000_500),
                },
                Window {
                    used_percent: 10.,
                    minutes: 10_080,
                    resets_at: None,
                },
            ],
            scoped: vec![ScopedLimit {
                label: "Opus".into(),
                window: Window {
                    used_percent: 5.,
                    minutes: 10_080,
                    resets_at: None,
                },
            }],
            credits: Some(Credits {
                enabled: true,
                used: 3.,
                limit: Some(10.),
                currency: "USD".into(),
                out_of_credits: false,
            }),
            ..Default::default()
        };
        let state = Cached {
            snapshot: Some(snapshot),
            ..Default::default()
        };
        let entry = provider_limits(Kind::Claude, Some(&state));
        assert_eq!(entry["provider"], "claude");
        assert_eq!(entry["windows"][0]["label"], "5 hours");
        assert_eq!(entry["windows"][0]["usedPercent"], 40.);
        assert_eq!(entry["windows"][0]["resetsAt"], 1_700_000_000);
        assert_eq!(entry["windows"][1]["label"], "Weekly");
        assert!(entry["windows"][1].get("resetsAt").is_none());
        assert_eq!(entry["windows"][2]["label"], "Weekly (Opus)");
        assert_eq!(entry["credits"], "$3.00 of $10.00");
        assert!(entry.get("error").is_none());
    }

    #[test]
    fn limits_say_why_nothing_was_read() {
        let failed = Cached {
            error: Some(FetchError {
                message: "Sign in with codex login, then refresh usage.".into(),
                unavailable: true,
                label: None,
            }),
            ..Default::default()
        };
        let entry = provider_limits(Kind::Codex, Some(&failed));
        assert_eq!(
            entry["error"],
            "Sign in with codex login, then refresh usage."
        );
        assert_eq!(entry["windows"], json!([]));
        assert!(
            provider_limits(Kind::Cursor, None)["error"]
                .as_str()
                .unwrap()
                .contains("does not read plan limits")
        );
        assert_eq!(
            provider_limits(Kind::Claude, None)["error"],
            "Usage has not been read yet"
        );
    }

    #[test]
    fn window_names_read_as_people_say_them() {
        assert_eq!(window_name(300), "5 hours");
        assert_eq!(window_name(1_440), "Daily");
        assert_eq!(window_name(43_200), "Monthly");
        assert_eq!(window_name(90), "90 minutes");
    }
}
