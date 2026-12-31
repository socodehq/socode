//! The pull requests of a checkout's branch with their size, checks and
//! whether GitHub would merge them, via `gh`.
//! Synchronous: run it off the main thread.

use std::cmp::Reverse;
use std::path::Path;

use serde::Deserialize;

use super::pull_request::{gh_host, github_remotes};
use super::{expand_home, git_head_branch, split_github_repo};
use crate::inbox::{github_pr_check_from_row, GitHubStatusCheckRow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mergeable {
    Yes,
    No,
    /// GitHub is still working it out, or did not say.
    Unknown,
}

/// How many checks ended how; skipped and neutral ones are in no count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checks {
    pub passed: usize,
    pub failed: usize,
    pub pending: usize,
    /// The pull request's checks page.
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullOverview {
    /// `owner/name` of the repository the pull request is in.
    pub repo: String,
    pub host: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub draft: bool,
    pub additions: i64,
    pub deletions: i64,
    pub base: String,
    pub head: String,
    pub head_sha: String,
    pub checks: Checks,
    pub mergeable: Mergeable,
}

const FIELDS: &str = "number,title,url,state,isDraft,additions,deletions,baseRefName,headRefName,\
                      headRefOid,headRepositoryOwner,mergeable,mergeStateStatus,statusCheckRollup";

/// Every pull request whose head is `cwd`'s current branch, open ones first,
/// then newest.
pub fn branch_pulls(cwd: &str) -> Result<Vec<PullOverview>, String> {
    let root = expand_home(Path::new(cwd));
    let Some(branch) = git_head_branch(&root) else {
        return Ok(Vec::new());
    };
    let remotes = github_remotes(&root)?;
    let host = &remotes[0].1.host;
    let repo = checkout_repo(&root, host)?;
    let json = gh_host(
        &root,
        host,
        &[
            "pr", "list", "--repo", &repo, "--head", &branch, "--json", FIELDS, "--limit", "20",
            "--state", "all",
        ],
    )?;
    let (owner, _) = split_github_repo(&repo)?;
    let mut owners: Vec<&str> = vec![owner.as_str()];
    owners.extend(remotes.iter().map(|(_, remote)| remote.owner.as_str()));
    parse_pulls(&json, &repo, host, &owners)
}

/// One pull request by number. `repo` is `owner/name` on the checkout's
/// GitHub host; `None` is `cwd`'s repository.
pub fn pull_overview(cwd: &str, repo: Option<&str>, number: i64) -> Result<PullOverview, String> {
    if number <= 0 {
        return Err("GitHub pull request number must be positive".into());
    }
    let root = expand_home(Path::new(cwd));
    let host = checkout_host(&root)?;
    let repo = match repo {
        Some(repo) => repo_slug(repo)?,
        None => checkout_repo(&root, &host)?,
    };
    let number = number.to_string();
    let args = ["pr", "view", &number, "--repo", &repo, "--json", FIELDS];
    parse_pull(&gh_host(&root, &host, &args)?, &repo, &host)
}

/// The GitHub host of the checkout's main remote.
pub(super) fn checkout_host(root: &Path) -> Result<String, String> {
    Ok(github_remotes(root)?.swap_remove(0).1.host)
}

/// `repo` as a clean `owner/name`.
pub(super) fn repo_slug(repo: &str) -> Result<String, String> {
    let (owner, name) = split_github_repo(repo)?;
    Ok(format!("{owner}/{name}"))
}

fn checkout_repo(root: &Path, host: &str) -> Result<String, String> {
    let args = [
        "repo",
        "view",
        "--json",
        "nameWithOwner",
        "--jq",
        ".nameWithOwner",
    ];
    repo_slug(&gh_host(root, host, &args)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    number: i64,
    title: String,
    url: String,
    state: String,
    is_draft: bool,
    additions: i64,
    deletions: i64,
    base_ref_name: String,
    head_ref_name: String,
    head_ref_oid: String,
    head_repository_owner: Option<Owner>,
    #[serde(default)]
    mergeable: String,
    #[serde(default)]
    merge_state_status: String,
    status_check_rollup: Option<Vec<GitHubStatusCheckRow>>,
}

#[derive(Deserialize)]
struct Owner {
    #[serde(default)]
    login: String,
}

/// The pull requests of a `gh pr list` answer whose head repository belongs
/// to one of `owners`: `--head` takes a branch name only, so forks with a
/// branch of the same name are listed too.
fn parse_pulls(
    json: &str,
    repo: &str,
    host: &str,
    owners: &[&str],
) -> Result<Vec<PullOverview>, String> {
    let rows: Vec<Row> = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let ours = |row: &Row| {
        (row.head_repository_owner.as_ref())
            .is_some_and(|head| owners.iter().any(|o| o.eq_ignore_ascii_case(&head.login)))
    };
    let mut pulls: Vec<PullOverview> = rows
        .into_iter()
        .filter(ours)
        .map(|row| overview(row, repo, host))
        .collect();
    pulls.sort_by_key(|pull| (pull.state != "open", Reverse(pull.number)));
    Ok(pulls)
}

fn parse_pull(json: &str, repo: &str, host: &str) -> Result<PullOverview, String> {
    let row = serde_json::from_str(json).map_err(|error| error.to_string())?;
    Ok(overview(row, repo, host))
}

fn overview(row: Row, repo: &str, host: &str) -> PullOverview {
    PullOverview {
        repo: repo.to_owned(),
        host: host.to_owned(),
        mergeable: mergeable(&row),
        checks: checks(row.status_check_rollup.unwrap_or_default(), &row.url),
        number: row.number,
        title: row.title,
        url: row.url,
        state: row.state.to_lowercase(),
        draft: row.is_draft,
        additions: row.additions,
        deletions: row.deletions,
        base: row.base_ref_name,
        head: row.head_ref_name,
        head_sha: row.head_ref_oid,
    }
}

fn mergeable(row: &Row) -> Mergeable {
    if row.state != "OPEN" || row.is_draft {
        return Mergeable::No;
    }
    match (row.mergeable.as_str(), row.merge_state_status.as_str()) {
        ("CONFLICTING", _) | (_, "BLOCKED" | "BEHIND" | "DIRTY" | "DRAFT") => Mergeable::No,
        ("MERGEABLE", "CLEAN" | "HAS_HOOKS" | "UNSTABLE") => Mergeable::Yes,
        _ => Mergeable::Unknown,
    }
}

fn checks(rollup: Vec<GitHubStatusCheckRow>, pull_url: &str) -> Checks {
    let mut checks = Checks {
        url: Some(format!("{pull_url}/checks")),
        ..Checks::default()
    };
    for row in rollup {
        match github_pr_check_from_row(row).state.as_str() {
            "pass" => checks.passed += 1,
            "fail" | "cancel" => checks.failed += 1,
            "skipping" => {}
            // `EXPECTED` and states the Inbox does not know: not done, as `gh` has it.
            _ => checks.pending += 1,
        }
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const REPO: &str = "acme/widgets";
    const HOST: &str = "github.com";

    /// An open pull request GitHub would merge, with `changes` over it.
    fn row(number: i64, changes: Value) -> Value {
        let mut row = json!({
            "number": number,
            "title": "Add a sample",
            "url": format!("https://github.com/acme/widgets/pull/{number}"),
            "state": "OPEN",
            "isDraft": false,
            "additions": 12,
            "deletions": 3,
            "baseRefName": "main",
            "headRefName": "feature/sample",
            "headRefOid": "0123abcd",
            "headRepositoryOwner": { "id": "1", "login": "acme" },
            "mergeable": "MERGEABLE",
            "mergeStateStatus": "CLEAN",
            "statusCheckRollup": [],
        });
        for (key, value) in changes.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    }

    fn run(status: &str, conclusion: &str) -> Value {
        json!({
            "__typename": "CheckRun",
            "name": "build",
            "status": status,
            "conclusion": conclusion,
        })
    }

    fn context(state: &str) -> Value {
        json!({ "__typename": "StatusContext", "context": "ci", "state": state })
    }

    fn one(changes: Value) -> PullOverview {
        parse_pull(&row(7, changes).to_string(), REPO, HOST).unwrap()
    }

    fn counts(rollup: Value) -> (usize, usize, usize) {
        let checks = one(json!({ "statusCheckRollup": rollup })).checks;
        (checks.passed, checks.failed, checks.pending)
    }

    #[test]
    fn an_open_pull_request_with_a_failing_check() {
        let pull = one(json!({
            "mergeStateStatus": "UNSTABLE",
            "statusCheckRollup": [
                run("COMPLETED", "SUCCESS"),
                run("COMPLETED", "FAILURE"),
                context("SUCCESS"),
            ],
        }));
        assert_eq!(
            pull,
            PullOverview {
                repo: REPO.into(),
                host: HOST.into(),
                number: 7,
                title: "Add a sample".into(),
                url: "https://github.com/acme/widgets/pull/7".into(),
                state: "open".into(),
                draft: false,
                additions: 12,
                deletions: 3,
                base: "main".into(),
                head: "feature/sample".into(),
                head_sha: "0123abcd".into(),
                checks: Checks {
                    passed: 2,
                    failed: 1,
                    pending: 0,
                    url: Some("https://github.com/acme/widgets/pull/7/checks".into()),
                },
                mergeable: Mergeable::Yes,
            }
        );
    }

    #[test]
    fn checks_are_counted_by_how_they_ended() {
        let passing = json!([run("COMPLETED", "SUCCESS"), context("SUCCESS")]);
        assert_eq!(counts(passing), (2, 0, 0));
        let failing = json!([
            run("COMPLETED", "CANCELLED"),
            run("COMPLETED", "TIMED_OUT"),
            run("COMPLETED", "ACTION_REQUIRED"),
            context("ERROR"),
        ]);
        assert_eq!(counts(failing), (0, 4, 0));
        let waiting = json!([
            run("QUEUED", ""),
            run("IN_PROGRESS", ""),
            context("EXPECTED"),
            context("PENDING"),
        ]);
        assert_eq!(counts(waiting), (0, 0, 4));
        let skipped = json!([run("COMPLETED", "SKIPPED"), run("COMPLETED", "NEUTRAL")]);
        assert_eq!(counts(skipped), (0, 0, 0));
        assert_eq!(counts(json!([])), (0, 0, 0));
        assert_eq!(counts(Value::Null), (0, 0, 0));
    }

    #[test]
    fn mergeable_only_when_github_says_so() {
        let merge = |changes| one(changes).mergeable;
        assert_eq!(merge(json!({})), Mergeable::Yes);
        for status in ["HAS_HOOKS", "UNSTABLE"] {
            assert_eq!(merge(json!({ "mergeStateStatus": status })), Mergeable::Yes);
        }
        for status in ["BLOCKED", "BEHIND", "DIRTY", "DRAFT"] {
            assert_eq!(merge(json!({ "mergeStateStatus": status })), Mergeable::No);
        }
        assert_eq!(merge(json!({ "mergeable": "CONFLICTING" })), Mergeable::No);
        for field in ["mergeable", "mergeStateStatus"] {
            assert_eq!(merge(json!({ field: "UNKNOWN" })), Mergeable::Unknown);
            let mut missing = row(7, json!({}));
            missing.as_object_mut().unwrap().remove(field);
            let pull = parse_pull(&missing.to_string(), REPO, HOST).unwrap();
            assert_eq!(pull.mergeable, Mergeable::Unknown);
        }
    }

    #[test]
    fn drafts_and_merged_pull_requests_cannot_be_merged() {
        let draft = one(json!({ "isDraft": true }));
        assert!(draft.draft);
        assert_eq!(draft.mergeable, Mergeable::No);
        let merged = one(json!({ "state": "MERGED", "mergeStateStatus": "UNKNOWN" }));
        assert_eq!(merged.state, "merged");
        assert_eq!(merged.mergeable, Mergeable::No);
    }

    #[test]
    fn open_pull_requests_go_first_then_newer_ones() {
        let rows = json!([
            row(9, json!({ "state": "CLOSED" })),
            row(4, json!({})),
            row(11, json!({ "state": "MERGED" })),
            row(6, json!({})),
        ]);
        let pulls = parse_pulls(&rows.to_string(), REPO, HOST, &["acme"]).unwrap();
        let numbers: Vec<i64> = pulls.iter().map(|pull| pull.number).collect();
        assert_eq!(numbers, [6, 4, 11, 9]);
        assert_eq!(parse_pulls("[]", REPO, HOST, &["acme"]), Ok(Vec::new()));
    }

    #[test]
    fn a_strangers_branch_of_the_same_name_is_left_out() {
        let rows = json!([
            row(1, json!({ "headRepositoryOwner": { "login": "stranger" } })),
            row(2, json!({ "headRepositoryOwner": null })),
            row(
                3,
                json!({ "headRepositoryOwner": { "login": "Sample-Fork" } })
            ),
        ]);
        let owners = ["acme", "sample-fork"];
        let pulls = parse_pulls(&rows.to_string(), REPO, HOST, &owners).unwrap();
        assert_eq!(pulls.len(), 1);
        assert_eq!(pulls[0].number, 3);
    }

    #[test]
    fn malformed_answers_are_errors() {
        assert!(parse_pulls("not json", REPO, HOST, &["acme"]).is_err());
        assert!(parse_pulls("{}", REPO, HOST, &["acme"]).is_err());
        assert!(parse_pull("{}", REPO, HOST).is_err());
    }
}
