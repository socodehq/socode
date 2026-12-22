//! `git.*` host methods (docs/native/plugins/host-api.md §3).
//!
//! `git.diff { checkout, base? }` → `{ files, patch, truncated }`: what
//! changed in a checkout of an open project (the project folder or one of
//! its worktrees), against `HEAD` or the merge base of `base` and `HEAD`
//! (`socode_core::scm::checkout_diff`). Git runs off the main thread.

use std::path::Path;

use gpui::App;
use serde_json::{Value, json};
use socode_core::files::path_key;
use socode_core::plugins::socode_plugins::protocol::{ErrorCode, WireError};

use super::Request;
use super::workspace::focused_shell;
use crate::code_shell::context;

/// The longest `base` a plugin may give, in bytes.
const MAX_BASE: usize = 400;

pub(super) fn call(request: Request, cx: &mut App) {
    match request.method.as_str() {
        "git.diff" => diff(request, cx),
        _ => request.unknown(),
    }
}

fn diff(request: Request, cx: &mut App) {
    let checkout = match request.str_param("checkout") {
        Ok(checkout) => checkout,
        Err(error) => return request.answer(Err(error)),
    };
    let base = match base_param(&request.params) {
        Ok(base) => base,
        Err(error) => return request.answer(Err(error)),
    };
    let projects = open_projects(cx);
    cx.background_executor()
        .spawn(async move {
            if !is_checkout(&checkout, &projects) {
                return request.fail(
                    ErrorCode::CapabilityDenied,
                    format!("{checkout} is not a checkout of one of the user's projects"),
                );
            }
            match socode_core::scm::checkout_diff(Path::new(&checkout), base.as_deref()) {
                Ok(diff) => request.ok(json!(diff)),
                Err(error) => request.fail(ErrorCode::ActionFailed, error),
            }
        })
        .detach();
}

/// An optional branch or commit name.
fn base_param(params: &Value) -> Result<Option<String>, WireError> {
    match params.get("base") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(base)) if base.trim().is_empty() => Ok(None),
        Some(Value::String(base)) if base.trim().len() <= MAX_BASE => {
            Ok(Some(base.trim().to_owned()))
        }
        Some(_) => Err(WireError::new(
            ErrorCode::InvalidParams,
            format!("\"base\" must be a branch or commit name of at most {MAX_BASE} bytes"),
        )),
    }
}

/// The user's open projects (the focused window's, else every window's).
fn open_projects(cx: &App) -> Vec<String> {
    let shell = focused_shell(cx);
    let shell = shell.as_ref().and_then(|window| window.read(cx).ok());
    match shell {
        Some(shell) if !shell.workspace.projects.is_empty() => shell.workspace.projects.clone(),
        _ => context::snapshot(cx).projects.clone(),
    }
}

/// Whether `checkout` is one of `projects` or a worktree of one. Blocks on
/// Git.
fn is_checkout(checkout: &str, projects: &[String]) -> bool {
    let key = path_key(checkout);
    let named = |path: &str| path_key(path) == key;
    projects.iter().any(|project| named(project))
        || projects.iter().any(|project| {
            socode_core::git::snapshot(Path::new(project)).is_ok_and(|snapshot| {
                (snapshot.worktrees.iter()).any(|tree| !tree.missing && named(&tree.path))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_base_is_an_optional_short_name() {
        assert_eq!(base_param(&json!({})).unwrap(), None);
        assert_eq!(base_param(&json!({ "base": "" })).unwrap(), None);
        assert_eq!(
            base_param(&json!({ "base": " main " })).unwrap(),
            Some("main".to_owned())
        );
        assert!(base_param(&json!({ "base": 1 })).is_err());
        assert!(base_param(&json!({ "base": "x".repeat(MAX_BASE + 1) })).is_err());
    }

    #[test]
    fn only_open_projects_count_as_checkouts() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().to_string_lossy().into_owned();
        assert!(is_checkout(&project, std::slice::from_ref(&project)));
        assert!(!is_checkout("/somewhere/else", &[project]));
    }
}
