//! `plugins.*` host methods (docs/native/plugins/host-api.md §3): services
//! one plugin offers others (`contributes.services`,
//! contribution-points.md §20).
//!
//! `plugins.list` needs no capability. `plugins.call` needs `plugins:call`
//! naming the target in its `plugins` scope (the gate checks only the
//! kind; the scope is checked here). The target must be on, declare the
//! service and serve it; its worker gets `service.call { service, input,
//! caller }` and has [`DEADLINE`] to answer. A plugin cannot call itself,
//! and calls made while serving a call form a chain: one that would come
//! back to a plugin already in it, or go deeper than [`MAX_DEPTH`], is
//! refused.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::App;
use serde_json::{Value, json};
use socode_core::plugins::socode_plugins::capabilities::{Capability, Kind};
use socode_core::plugins::socode_plugins::protocol::{ErrorCode, WireError};

use super::Request;

/// How long the target has to answer.
const DEADLINE: Duration = Duration::from_secs(30);
/// Calls in one chain (A calls B, which calls C while serving it, ...).
const MAX_DEPTH: usize = 4;
/// The largest `input`, as JSON (a request frame's limit, protocol.md §9).
const MAX_INPUT: usize = 64 * 1024;
/// The largest `result`, as JSON (a result frame's limit).
const MAX_RESULT: usize = 1024 * 1024;

pub(super) fn call(request: Request, cx: &mut App) {
    match request.method.as_str() {
        "plugins.list" => list(request, cx),
        "plugins.call" => call_service(request, cx),
        _ => request.unknown(),
    }
}

/// Active plugins that offer services, with them.
fn list(request: Request, cx: &mut App) {
    let plugins: Vec<Value> = cx
        .try_global::<crate::plugins::Plugins>()
        .map(|plugins| {
            plugins
                .active()
                .filter(|(_, manifest)| !manifest.contributes.services.is_empty())
                .map(|(key, manifest)| {
                    let services: Vec<Value> = (manifest.contributes.services.iter())
                        .map(|s| json!({ "id": s.id, "description": s.description }))
                        .collect();
                    json!({ "key": key, "name": manifest.name, "services": services })
                })
                .collect()
        })
        .unwrap_or_default();
    request.ok(json!({ "plugins": plugins }));
}

/// Whether `capabilities` let a plugin call `target`'s services.
fn may_call(capabilities: &[Capability], target: &str) -> bool {
    capabilities
        .iter()
        .any(|c| c.kind == Kind::PluginsCall && c.plugins.iter().any(|key| key == target))
}

fn call_service(request: Request, cx: &mut App) {
    let parsed = (|| {
        let plugin = request.str_param("plugin")?;
        let service = request.str_param("service")?;
        let input = request.params.get("input").cloned().unwrap_or(Value::Null);
        Ok::<_, WireError>((plugin, service, input))
    })();
    let (plugin, service, input) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => return request.answer(Err(error)),
    };
    if plugin == request.key {
        return request.fail(
            ErrorCode::NotPermitted,
            "A plugin cannot call its own services",
        );
    }
    if !may_call(&request.granted.capabilities, &plugin) {
        return request.fail(
            ErrorCode::CapabilityDenied,
            format!("Its plugins:call capability does not list {plugin}"),
        );
    }
    let declared = cx
        .try_global::<crate::plugins::Plugins>()
        .and_then(|plugins| {
            plugins
                .active()
                .find(|(key, _)| *key == plugin)
                .map(|(_, manifest)| {
                    manifest
                        .contributes
                        .services
                        .iter()
                        .any(|s| s.id == service)
                })
        });
    match declared {
        None => {
            return request.fail(ErrorCode::NotFound, format!("{plugin} is not on"));
        }
        Some(false) => {
            return request.fail(
                ErrorCode::NotFound,
                format!("{plugin} offers no \"{service}\" service"),
            );
        }
        Some(true) => {}
    }
    if serde_json::to_vec(&input).map_or(0, |bytes| bytes.len()) > MAX_INPUT {
        return request.fail(
            ErrorCode::TooLarge,
            format!("\"input\" is larger than {} KiB", MAX_INPUT / 1024),
        );
    }
    let caller = request.key.clone();
    let in_flight = match InFlight::enter(&caller, &plugin) {
        Ok(in_flight) => in_flight,
        Err(message) => return request.fail(ErrorCode::Conflict, message),
    };
    crate::plugin_workers::ensure(plugin.clone(), cx, move |worker, cx| {
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => return request.fail(ErrorCode::Unavailable, error),
        };
        if !worker.handlers.serves("services", &service) {
            return request.fail(
                ErrorCode::NotFound,
                format!("{plugin} does not serve its \"{service}\" service"),
            );
        }
        let params = json!({ "service": service, "input": input, "caller": caller });
        cx.background_executor()
            .spawn(async move {
                let answer = worker.request("service.call", params, DEADLINE);
                // The call has ended, so the chain no longer holds it.
                drop(in_flight);
                let result = answer.map(|mut answer| {
                    (answer.get_mut("result").map(Value::take)).unwrap_or(Value::Null)
                });
                match result {
                    Ok(result)
                        if serde_json::to_vec(&result).map_or(0, |bytes| bytes.len())
                            > MAX_RESULT =>
                    {
                        request.fail(
                            ErrorCode::TooLarge,
                            format!("{plugin}'s result is larger than 1 MiB"),
                        );
                    }
                    Ok(result) => request.ok(json!({ "result": result })),
                    Err(error) => request.answer(Err(error)),
                }
            })
            .detach();
    });
}

/// A service call between plugins, from the moment it is admitted until
/// its answer: who called whom, and how deep in a chain.
struct Call {
    id: u64,
    caller: String,
    target: String,
    depth: usize,
}

static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());
static NEXT_CALL: AtomicU64 = AtomicU64::new(1);

/// Holds a call in [`CALLS`] while it runs.
struct InFlight(u64);

impl InFlight {
    fn enter(caller: &str, target: &str) -> Result<Self, String> {
        let mut calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        let depth = admit(&calls, caller, target)?;
        let id = NEXT_CALL.fetch_add(1, Ordering::Relaxed);
        calls.push(Call {
            id,
            caller: caller.to_owned(),
            target: target.to_owned(),
            depth,
        });
        Ok(Self(id))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        calls.retain(|call| call.id != self.0);
    }
}

/// The depth of a new call from `caller` to `target`, given the calls
/// running now: one more than the deepest call `caller` is serving. A call
/// back to a plugin earlier in the chain, or past [`MAX_DEPTH`], is refused.
/// Calls are not tagged with the call they serve, so a plugin serving
/// several calls at once counts as in each of their chains.
fn admit(calls: &[Call], caller: &str, target: &str) -> Result<usize, String> {
    let depth = (calls.iter())
        .filter(|call| call.target == caller)
        .map(|call| call.depth)
        .max()
        .unwrap_or(0)
        + 1;
    if depth > MAX_DEPTH {
        return Err(format!(
            "Plugin services may call each other at most {MAX_DEPTH} deep"
        ));
    }
    // Everyone whose call led to `caller`.
    let mut chain: Vec<&str> = vec![caller];
    let mut ix = 0;
    while ix < chain.len() {
        let who = chain[ix];
        for call in calls.iter().filter(|call| call.target == who) {
            if !chain.contains(&call.caller.as_str()) {
                chain.push(&call.caller);
            }
        }
        ix += 1;
    }
    if chain.contains(&target) {
        return Err(format!(
            "{target} is already serving a call that led here; calling it back would loop"
        ));
    }
    Ok(depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(json: &str) -> Capability {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn only_plugins_in_the_scope_may_be_called() {
        let granted = [
            cap(r#"{"kind":"plugins:call","plugins":["acme.base","local.formatter"]}"#),
            cap(r#"{"kind":"clipboard:read"}"#),
        ];
        assert!(may_call(&granted, "acme.base"));
        assert!(may_call(&granted, "local.formatter"));
        assert!(!may_call(&granted, "acme.other"));
        assert!(!may_call(&granted, "acme"));
        assert!(!may_call(
            &[cap(r#"{"kind":"clipboard:read"}"#)],
            "acme.base"
        ));
        assert!(!may_call(&[], "acme.base"));
    }

    fn running(caller: &str, target: &str, depth: usize) -> Call {
        Call {
            id: 0,
            caller: caller.into(),
            target: target.into(),
            depth,
        }
    }

    #[test]
    fn chains_deepen_and_never_loop_back() {
        assert_eq!(admit(&[], "a.a", "a.b"), Ok(1));
        let calls = [running("a.a", "a.b", 1), running("a.b", "a.c", 2)];
        // C, serving B's call, calls D.
        assert_eq!(admit(&calls, "a.c", "a.d"), Ok(3));
        // C calling back to A or B would loop.
        assert!(admit(&calls, "a.c", "a.a").is_err());
        assert!(admit(&calls, "a.c", "a.b").is_err());
        // An unrelated plugin is not in that chain.
        assert_eq!(admit(&calls, "a.x", "a.a"), Ok(1));
        let deep = [
            running("a.a", "a.b", 1),
            running("a.b", "a.c", 2),
            running("a.c", "a.d", 3),
            running("a.d", "a.e", 4),
        ];
        assert!(admit(&deep, "a.e", "a.f").is_err());
    }
}
