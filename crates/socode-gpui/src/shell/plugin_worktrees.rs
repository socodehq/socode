//! The shell's half of the plugin worktree methods (`plugin_api::workspace`,
//! docs/native/plugins/host-api.md §3): `workspace.worktrees`,
//! `workspace.createWorktree`, `workspace.mergeWorktree` and
//! `workspace.removeWorktree`. They run the same shell paths as the app's
//! own Worktrees tab and agents' `worktrees.*` calls (`worktree_app.rs`),
//! so conversations move, the rail updates and a worktree that is busy,
//! being merged or being deleted is refused exactly as there. Git runs off
//! the main thread.

use super::worktree_delete::RemoveRequest;
use super::worktree_merge::{MergeReport, MergeRequest, merge_summary};
use super::*;
use crate::plugin_api::Request;
use serde_json::{Value, json};
use socode_core::files::path_key;
use socode_core::plugins::socode_plugins::protocol::ErrorCode;
use socode_core::worktree::{self, CreatedBy, RemoveOptions};
use std::path::Path;

/// The longest branch or base name a plugin may give, in bytes.
const MAX_NAME: usize = 400;

type Failure = (ErrorCode, String);

impl Shell {
    /// Serves the four `workspace.*worktree*` methods in the call's project
    /// (`project`, else the focused one).
    pub(crate) fn plugin_worktrees_call(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = match self.worktree_call_project(&request.params) {
            Ok(project) => project,
            Err((code, message)) => return request.fail(code, message),
        };
        match request.method.as_str() {
            "workspace.worktrees" => {
                cx.background_executor()
                    .spawn(async move { request.ok(worktree_list(&project)) })
                    .detach();
            }
            "workspace.createWorktree" => self.plugin_worktree_create(request, project, cx),
            "workspace.mergeWorktree" => self.plugin_worktree_merge(request, project, window, cx),
            "workspace.removeWorktree" => self.plugin_worktree_remove(request, project, window, cx),
            _ => request.unknown(),
        }
    }

    /// The project a call is about: `project` when given (a project open in
    /// the app), else the focused one.
    fn worktree_call_project(&self, params: &Value) -> Result<String, Failure> {
        match params.get("project") {
            None | Some(Value::Null) if !self.workspace.project.is_empty() => {
                Ok(self.workspace.project.clone())
            }
            None | Some(Value::Null) => Err((ErrorCode::NotFound, "No project is open".into())),
            Some(Value::String(path)) => {
                let key = path_key(path);
                self.workspace
                    .projects
                    .iter()
                    .find(|project| path_key(project) == key)
                    .cloned()
                    .ok_or_else(|| {
                        (
                            ErrorCode::NotFound,
                            format!("\"{path}\" is not a project in SOCode"),
                        )
                    })
            }
            Some(_) => Err((
                ErrorCode::InvalidParams,
                "\"project\" must be a string".into(),
            )),
        }
    }

    /// `workspace.createWorktree { branch, base? }`: a new branch in a new
    /// worktree, made the way the app access bridge's `worktrees.create` does.
    fn plugin_worktree_create(
        &mut self,
        request: Request,
        project: String,
        cx: &mut Context<Self>,
    ) {
        let names = text_param(&request.params, "branch")
            .and_then(|branch| branch.ok_or_else(|| invalid("\"branch\" must be a string")))
            .and_then(|branch| Ok((branch, text_param(&request.params, "base")?)));
        let (branch, base) = match names {
            Ok(names) => names,
            Err((code, message)) => return request.fail(code, message),
        };
        let store = self.store.clone();
        let wanted = branch.clone();
        let work = cx.background_executor().spawn(async move {
            socode_core::worktree_callers::named(
                Path::new(&project),
                &branch,
                base.as_deref(),
                false,
                CreatedBy::Api,
                &store,
            )
        });
        cx.spawn(async move |this, cx| match work.await {
            Ok(tree) => {
                let _ = this.update(cx, |this, cx| this.worktrees_changed_elsewhere(cx));
                request.ok(json!({
                    "path": tree.path,
                    "branch": tree.branch.unwrap_or(wanted),
                    "main": false,
                }));
            }
            Err(error) => request.fail(ErrorCode::ActionFailed, error),
        })
        .detach();
    }

    /// `workspace.mergeWorktree { path? | branch?, delete? }`: the worktree's
    /// branch into the branch it came from, as the chat's merge pill does. A
    /// merge that cannot go through (a conflict, uncommitted changes, a busy
    /// session) changes nothing and answers `merged: false` with the reason.
    fn plugin_worktree_merge(
        &mut self,
        request: Request,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parsed = target_params(&request.params)
            .and_then(|target| Ok((target, flag_param(&request.params, "delete")?)));
        let ((path, branch), delete) = match parsed {
            Ok(parsed) => parsed,
            Err((code, message)) => return request.fail(code, message),
        };
        let find_project = project.clone();
        let found = cx.background_executor().spawn(async move {
            worktree::merge::find(Path::new(&find_project), path.as_deref(), branch.as_deref())
        });
        cx.spawn_in(window, async move |this, cx| {
            let target = match found.await {
                Ok(target) => target.to_string_lossy().into_owned(),
                Err(error) => return request.fail(ErrorCode::NotFound, error),
            };
            // A closed window drops the request: the call fails `unavailable`.
            let _ = this.update_in(cx, |this, window, cx| {
                this.merge_worktree(
                    MergeRequest {
                        project,
                        path: target,
                        delete,
                        force: false,
                        caller: None,
                        done: Some(Box::new(move |_, result, _, _| {
                            request.ok(merge_answer(result))
                        })),
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    /// `workspace.removeWorktree { path? | branch?, force? }`. Losing
    /// uncommitted changes or local files (`force`) needs the user's yes,
    /// asked in a prompt that names the plugin; a no is `not_permitted`.
    fn plugin_worktree_remove(
        &mut self,
        request: Request,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parsed = target_params(&request.params)
            .and_then(|target| Ok((target, flag_param(&request.params, "force")?)));
        let ((path, branch), force) = match parsed {
            Ok(parsed) => parsed,
            Err((code, message)) => return request.fail(code, message),
        };
        let find_project = project.clone();
        let found = cx.background_executor().spawn(async move {
            let target = worktree::merge::find(
                Path::new(&find_project),
                path.as_deref(),
                branch.as_deref(),
            )?;
            // Only a forced delete can lose anything; without `force` the
            // removal itself refuses.
            let preflight = force
                .then(|| worktree::remove::preflight(Path::new(&find_project), &target).ok())
                .flatten();
            Ok::<_, String>((target.to_string_lossy().into_owned(), preflight))
        });
        cx.spawn_in(window, async move |this, cx| {
            let (target, preflight) = match found.await {
                Ok(found) => found,
                Err(error) => return request.fail(ErrorCode::NotFound, error),
            };
            if let Some(preflight) = preflight.filter(|p| p.needs_force()) {
                let asked = this.update_in(cx, |_, window, cx| {
                    let plugin = crate::plugin_views::render::content::plugin_name(&request.key, cx);
                    let branch = if preflight.branch.is_empty() {
                        target.clone()
                    } else {
                        preflight.branch.clone()
                    };
                    window.prompt(
                        gpui::PromptLevel::Warning,
                        &format!(
                            "{plugin} wants to delete the worktree {branch} with uncommitted changes"
                        ),
                        Some(&loss_detail(&preflight)),
                        &["Delete", "Cancel"],
                        cx,
                    )
                });
                let Ok(asked) = asked else { return };
                if asked.await != Ok(0) {
                    return request.fail(
                        ErrorCode::NotPermitted,
                        "The user kept the worktree and its uncommitted changes",
                    );
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.plugin_remove_worktree(request, project, target, force, window, cx)
            });
        })
        .detach();
    }

    fn plugin_remove_worktree(
        &mut self,
        request: Request,
        project: String,
        target: String,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_being_removed(&target) {
            return request.fail(ErrorCode::Conflict, worktree::remove::BEING_REMOVED);
        }
        if self.worktree_merging(&target) {
            return request.fail(ErrorCode::Conflict, "This worktree is being merged.");
        }
        self.remove_worktree_with(
            RemoveRequest {
                cwd: project,
                path: target,
                delete_sessions: false,
                opts: RemoveOptions {
                    force,
                    ..RemoveOptions::default()
                },
                merged_into: None,
                done: Some(Box::new(move |_, result, _, _| match result {
                    Ok(_) => request.ok(json!({})),
                    Err(error) => request.fail(ErrorCode::ActionFailed, error),
                })),
            },
            window,
            cx,
        );
    }
}

/// `workspace.worktrees`' answer for `project`. Blocks on Git. A folder that
/// is not a Git repository is its own only checkout.
fn worktree_list(project: &str) -> Value {
    let worktrees: Vec<Value> = match socode_core::git::snapshot(Path::new(project)) {
        Ok(snapshot) => snapshot
            .worktrees
            .iter()
            .filter(|tree| !tree.missing)
            .map(|tree| worktree_json(&tree.path, tree.branch.as_deref(), tree.main))
            .collect(),
        Err(_) => vec![worktree_json(project, None, true)],
    };
    json!({ "worktrees": worktrees })
}

fn worktree_json(path: &str, branch: Option<&str>, main: bool) -> Value {
    let mut value = json!({ "path": path, "main": main });
    if let Some(branch) = branch {
        value["branch"] = json!(branch);
    }
    value
}

/// `mergeWorktree`'s answer. A merge that went through but whose delete did
/// not still says `merged` (its message starts "Merged …").
fn merge_answer(result: Result<MergeReport, String>) -> Value {
    match result {
        Ok(report) => json!({
            "merged": true,
            "message": merge_summary(&report),
            "deleted": report.removed.is_some(),
        }),
        Err(message) => json!({
            "merged": message.starts_with("Merged "),
            "message": message,
            "deleted": false,
        }),
    }
}

/// What a forced delete would lose, under the prompt's title.
fn loss_detail(preflight: &worktree::Preflight) -> String {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut lost = Vec::new();
    if !preflight.dirty.is_empty() {
        lost.push(count(
            preflight.dirty.len(),
            "uncommitted change",
            "uncommitted changes",
        ));
    }
    if !preflight.at_risk.is_empty() {
        lost.push(count(preflight.at_risk.len(), "local file", "local files"));
    }
    format!(
        "Its {} will be lost. Delete it only if you trust this plugin with your work.",
        lost.join(" and ")
    )
}

fn invalid(message: &str) -> Failure {
    (ErrorCode::InvalidParams, message.to_owned())
}

/// An optional non-empty string param of at most [`MAX_NAME`] bytes.
fn text_param(params: &Value, name: &str) -> Result<Option<String>, Failure> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) if text.trim().len() <= MAX_NAME => {
            Ok(Some(text.trim().to_owned()))
        }
        Some(Value::String(_)) => Err(invalid(&format!(
            "\"{name}\" must be at most {MAX_NAME} bytes"
        ))),
        Some(_) => Err(invalid(&format!("\"{name}\" must be a string"))),
    }
}

fn flag_param(params: &Value, name: &str) -> Result<bool, Failure> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(invalid(&format!("\"{name}\" must be true or false"))),
    }
}

/// The worktree a call names: its `path` or its `branch` (one is needed).
fn target_params(params: &Value) -> Result<(Option<String>, Option<String>), Failure> {
    let path = text_param(params, "path")?;
    let branch = text_param(params, "branch")?;
    if path.is_none() && branch.is_none() {
        return Err(invalid(
            "Name the worktree: give its \"path\" or its \"branch\"",
        ));
    }
    Ok((path, branch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktrees_are_named_by_path_or_branch() {
        assert_eq!(
            target_params(&json!({ "branch": " feature " })),
            Ok((None, Some("feature".into())))
        );
        assert_eq!(
            target_params(&json!({ "path": "/repo/wt" })),
            Ok((Some("/repo/wt".into()), None))
        );
        assert!(target_params(&json!({})).is_err());
        assert!(target_params(&json!({ "branch": "" })).is_err());
        assert!(target_params(&json!({ "branch": 3 })).is_err());
        assert!(target_params(&json!({ "branch": "x".repeat(MAX_NAME + 1) })).is_err());
        assert_eq!(flag_param(&json!({}), "force"), Ok(false));
        assert_eq!(flag_param(&json!({ "force": true }), "force"), Ok(true));
        assert!(flag_param(&json!({ "force": "yes" }), "force").is_err());
    }

    #[test]
    fn a_failed_merge_answers_why_and_a_failed_delete_after_it_still_merged() {
        let conflict = merge_answer(Err("Merging a into main conflicts in x.txt".into()));
        assert_eq!(conflict["merged"], json!(false));
        assert_eq!(conflict["deleted"], json!(false));
        assert_eq!(
            conflict["message"],
            json!("Merging a into main conflicts in x.txt")
        );
        let kept = merge_answer(Err(
            "Merged a into main, but the worktree was not deleted: busy".into(),
        ));
        assert_eq!(kept["merged"], json!(true));
        assert_eq!(kept["deleted"], json!(false));
    }

    #[test]
    fn listed_worktrees_leave_out_a_missing_branch() {
        assert_eq!(
            worktree_json("/repo", None, true),
            json!({ "path": "/repo", "main": true })
        );
        assert_eq!(
            worktree_json("/wt", Some("feature"), false),
            json!({ "path": "/wt", "branch": "feature", "main": false })
        );
    }

    #[test]
    fn the_prompt_says_what_would_be_lost() {
        let preflight = worktree::Preflight {
            dirty: vec!["a.rs".into()],
            at_risk: vec![".env".into(), "debug.log".into()],
            ..Default::default()
        };
        assert!(loss_detail(&preflight).starts_with("Its 1 uncommitted change and 2 local files"));
    }
}
