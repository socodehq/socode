//! Merging a pull request with `gh`, the ways its repository allows.
//! Synchronous: run it off the main thread.

use std::path::Path;

use serde::Deserialize;
use serde_json::json;

use super::pull_overview::{checkout_host, repo_slug};
use super::pull_request::{gh_host, gh_host_output, graphql_strict};
use super::{expand_home, gh_failure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Create a merge commit",
            Self::Squash => "Squash and merge",
            Self::Rebase => "Rebase and merge",
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::Merge => "--merge",
            Self::Squash => "--squash",
            Self::Rebase => "--rebase",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeSetup {
    /// The ones the repository allows, the viewer's default first.
    pub methods: Vec<MergeMethod>,
    /// The GitHub login used for this repository.
    pub account: Option<String>,
}

/// How `repo` (`owner/name` on the checkout's GitHub host) can be merged
/// into, and as whom.
pub fn merge_setup(cwd: &str, repo: &str) -> Result<MergeSetup, String> {
    let root = expand_home(Path::new(cwd));
    let host = checkout_host(&root)?;
    let repo = repo_slug(repo)?;
    let fields =
        "mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed,viewerDefaultMergeMethod";
    let json = gh_host(&root, &host, &["repo", "view", &repo, "--json", fields])?;
    let viewer = graphql_strict(&root, &host, "query { viewer { login } }", json!({}));
    Ok(MergeSetup {
        methods: parse_methods(&json)?,
        account: viewer
            .ok()
            .and_then(|data| Some(data.pointer("/viewer/login")?.as_str()?.to_owned())),
    })
}

/// Merge pull request `number` of `repo` if its head is still `head_sha`.
pub fn merge_pull(
    cwd: &str,
    repo: &str,
    number: i64,
    method: MergeMethod,
    head_sha: &str,
) -> Result<(), String> {
    if number <= 0 {
        return Err("GitHub pull request number must be positive".into());
    }
    let head_sha = head_sha.trim();
    if head_sha.is_empty() {
        return Err("Pull request is missing head commit".into());
    }
    let repo = repo_slug(repo)?;
    let root = expand_home(Path::new(cwd));
    let host = checkout_host(&root)?;
    let args = merge_args(number, &repo, method, head_sha);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // Not `gh_host`: a merge that worked prints nothing.
    let (output, _, applied) = gh_host_output(&root, &host, &args)?;
    if output.status.success() {
        return Ok(());
    }
    Err(crate::github_auth::sanitize_optional_error(
        applied.as_ref(),
        gh_failure(&output, &args),
    ))
}

fn merge_args(number: i64, repo: &str, method: MergeMethod, head_sha: &str) -> Vec<String> {
    [
        "pr",
        "merge",
        &number.to_string(),
        "--repo",
        repo,
        method.flag(),
        "--match-head-commit",
        head_sha,
    ]
    .map(str::to_owned)
    .to_vec()
}

fn parse_methods(json: &str) -> Result<Vec<MergeMethod>, String> {
    let view: View = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let default = match view.viewer_default_merge_method.as_str() {
        "MERGE" => Some(MergeMethod::Merge),
        "SQUASH" => Some(MergeMethod::Squash),
        "REBASE" => Some(MergeMethod::Rebase),
        _ => None,
    };
    let mut methods: Vec<MergeMethod> = [
        (MergeMethod::Merge, view.merge_commit_allowed),
        (MergeMethod::Squash, view.squash_merge_allowed),
        (MergeMethod::Rebase, view.rebase_merge_allowed),
    ]
    .into_iter()
    .filter_map(|(method, allowed)| allowed.then_some(method))
    .collect();
    methods.sort_by_key(|method| Some(*method) != default);
    Ok(methods)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    merge_commit_allowed: bool,
    squash_merge_allowed: bool,
    rebase_merge_allowed: bool,
    #[serde(default)]
    viewer_default_merge_method: String,
}

#[cfg(test)]
mod tests {
    use super::MergeMethod::{Merge, Rebase, Squash};
    use super::*;

    #[test]
    fn a_merge_names_the_head_it_was_asked_for() {
        assert_eq!(
            merge_args(7, "acme/widgets", Squash, "0123abcd"),
            [
                "pr",
                "merge",
                "7",
                "--repo",
                "acme/widgets",
                "--squash",
                "--match-head-commit",
                "0123abcd",
            ]
        );
        for (method, flag) in [
            (Merge, "--merge"),
            (Squash, "--squash"),
            (Rebase, "--rebase"),
        ] {
            let args = merge_args(7, "acme/widgets", method, "0123abcd");
            let flags: Vec<&str> = (args.iter().map(String::as_str))
                .filter(|arg| arg.starts_with('-'))
                .collect();
            assert_eq!(flags, ["--repo", flag, "--match-head-commit"]);
        }
    }

    #[test]
    fn a_merge_without_a_head_commit_is_refused() {
        assert!(merge_pull("/nowhere", "acme/widgets", 7, Merge, " ").is_err());
    }

    #[test]
    fn only_allowed_methods_the_default_first() {
        let methods = |merge: bool, squash: bool, rebase: bool, default: &str| {
            let view = json!({
                "mergeCommitAllowed": merge,
                "squashMergeAllowed": squash,
                "rebaseMergeAllowed": rebase,
                "viewerDefaultMergeMethod": default,
            });
            parse_methods(&view.to_string()).unwrap()
        };
        assert_eq!(methods(true, true, true, "REBASE"), [Rebase, Merge, Squash]);
        assert_eq!(methods(true, true, false, "SQUASH"), [Squash, Merge]);
        assert_eq!(methods(false, true, false, "MERGE"), [Squash]);
        assert!(parse_methods("{}").is_err());
    }
}
