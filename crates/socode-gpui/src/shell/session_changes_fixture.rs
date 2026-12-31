//! Made-up totals and pull requests for pictures of the activity panel:
//! `SOCODE_MENU_FIXTURE` in a `selftest` build. Nothing is asked of `git` or
//! `gh`, and a merge is refused.
use super::session_changes::ChangesHost;
use super::session_pulls::MergeHost;
use socode_core::scm::{BranchTotals, Checks, MergeMethod, MergeSetup, Mergeable, PullOverview};

pub(super) struct Sample;

/// `create` shows a branch without a pull request yet.
pub(super) fn on() -> bool {
    std::env::var_os("SOCODE_MENU_FIXTURE").is_some()
}

fn pull(number: i64, title: &str, lines: (i64, i64), checks: (usize, usize)) -> PullOverview {
    let url = format!("https://github.com/acme/widgets/pull/{number}");
    PullOverview {
        repo: "acme/widgets".into(),
        host: "github.com".into(),
        number,
        title: title.into(),
        state: "open".into(),
        draft: false,
        additions: lines.0,
        deletions: lines.1,
        base: "main".into(),
        head: "feature/sample".into(),
        head_sha: "0123456789abcdef0123456789abcdef01234567".into(),
        checks: Checks {
            passed: checks.0,
            failed: checks.1,
            pending: 0,
            url: Some(format!("{url}/checks")),
        },
        mergeable: if checks.1 == 0 {
            Mergeable::Yes
        } else {
            Mergeable::No
        },
        url,
    }
}

impl ChangesHost for Sample {
    fn totals(&self, _: &str) -> Result<BranchTotals, String> {
        Ok(BranchTotals {
            base: Some("main".into()),
            files: 7,
            additions: 412,
            deletions: 96,
        })
    }
    fn branch_pulls(&self, _: &str) -> Result<Vec<PullOverview>, String> {
        if std::env::var_os("SOCODE_MENU_FIXTURE").is_some_and(|kind| kind == "create") {
            return Ok(Vec::new());
        }
        Ok(vec![
            pull(128, "Retry deliveries that failed", (364, 71), (4, 1)),
            pull(127, "Sample alerts: group by source", (48, 25), (5, 0)),
        ])
    }
    fn pull(&self, _: &str, _: Option<&str>, number: i64) -> Result<PullOverview, String> {
        (self.branch_pulls("")?.into_iter())
            .find(|pull| pull.number == number)
            .ok_or_else(|| "No such sample".into())
    }
}

impl MergeHost for Sample {
    fn setup(&self, _: &str, _: &str) -> Result<MergeSetup, String> {
        Ok(MergeSetup {
            methods: vec![MergeMethod::Squash, MergeMethod::Merge],
            account: Some("octo-dev".into()),
        })
    }
    fn merge(&self, _: &str, _: &str, _: i64, _: MergeMethod, _: &str) -> Result<(), String> {
        Err("This is a sample: nothing was merged.".into())
    }
}
