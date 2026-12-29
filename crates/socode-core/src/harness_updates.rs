//! Launch-only harness update detection. All I/O runs on a worker; installation
//! occurs only when the user chooses Update. Nothing is persisted.
use crate::{
    catalog, cli,
    provider::{self, Kind},
};
use std::{
    cmp::Ordering,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering as AtomicOrdering},
    time::Duration,
};

static CLAIMED: AtomicBool = AtomicBool::new(false);
pub fn claim_launch_check() -> bool {
    !CLAIMED.swap(true, AtomicOrdering::SeqCst)
}
#[derive(Clone, Debug)]
pub struct Update {
    pub harness: Kind,
    pub installed: String,
    pub latest: String,
}
/// Where a harness's latest version comes from. Neither kind installs anything.
enum Feed {
    /// The npm registry's `latest`, or a plain-text version.
    Url(String),
    /// The CLI's own check and what its line naming a newer version says: it
    /// alone knows the release its channel and kind of install would get.
    Check(&'static [&'static str], &'static str),
}
fn feed(kind: Kind) -> Option<Feed> {
    let npm = |package: &str| Feed::Url(format!("https://registry.npmjs.org/{package}/latest"));
    Some(match kind {
        Kind::Claude => npm("@anthropic-ai/claude-code"),
        Kind::Codex => npm("@openai/codex"),
        Kind::OpenCode => npm("opencode-ai"),
        Kind::Pi => npm("@earendil-works/pi-coding-agent"),
        // The file fx's own updater reads.
        Kind::Fx => Feed::Url("https://releases.fx.sh/latest.txt".into()),
        Kind::Omp => Feed::Check(&["update", "--check"], "New version available"),
        Kind::Hermes => Feed::Check(&["update", "--check"], "release available"),
        _ => return None,
    })
}
fn updater(kind: Kind) -> Option<&'static [&'static str]> {
    Some(match kind {
        Kind::Claude | Kind::Codex | Kind::Omp | Kind::Hermes => &["update"],
        Kind::OpenCode | Kind::Fx => &["upgrade"],
        Kind::Pi => &["update", "--self"],
        _ => return None,
    })
}
fn run(kind: Kind, args: &[&str], timeout: Duration) -> Result<String, String> {
    let path = provider::resolve(kind).ok_or("CLI could not be resolved")?;
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    cli::output(&path, &args, &cwd(), timeout)
}
pub fn parse_version(text: &str) -> Option<String> {
    regex::Regex::new(r"\d+\.\d+\.\d+")
        .ok()?
        .find(text)
        .map(|m| m.as_str().to_owned())
}
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts = |s: &str| {
        s.split('.')
            .map(|n| n.parse::<u64>().unwrap_or(0))
            .take(3)
            .collect::<Vec<_>>()
    };
    parts(a).cmp(&parts(b))
}
fn cwd() -> PathBuf {
    crate::accounts::home().unwrap_or_else(|| PathBuf::from("/"))
}
fn installed(kind: Kind) -> Result<String, String> {
    let output = run(kind, &["--version"], Duration::from_secs(10))?;
    parse_version(&output).ok_or("CLI returned no version".into())
}
/// The version a feed's answer names: npm's JSON or plain text.
fn published(text: &str) -> Option<String> {
    let json = serde_json::from_str::<serde_json::Value>(text).ok();
    parse_version(
        json.as_ref()
            .and_then(|body| body["version"].as_str())
            .unwrap_or(text),
    )
}
/// The newer version a CLI's check offers, on its line that says `marker`.
fn offered(output: &str, marker: &str) -> Option<String> {
    let line = output.lines().find(|line| line.contains(marker))?;
    parse_version(line)
}
fn latest_version(kind: Kind, installed: &str) -> Result<String, String> {
    match feed(kind).ok_or("No update feed for harness")? {
        Feed::Url(url) => {
            let text = ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(10))
                .build()
                .get(&url)
                .set("User-Agent", "SOCode")
                .set("Accept", "application/json")
                .call()
                .map_err(|e| e.to_string())?
                .into_string()
                .map_err(|e| e.to_string())?;
            published(&text).ok_or("Update feed returned no version".into())
        }
        Feed::Check(args, marker) => {
            let output = run(kind, args, Duration::from_secs(30))?;
            Ok(offered(&output, marker).unwrap_or_else(|| installed.to_owned()))
        }
    }
}
/// Hidden and unresolved providers are excluded; failures are only logged.
pub fn find_updates(hidden: &[String]) -> Vec<Update> {
    std::thread::scope(|scope| {
        let jobs = Kind::ALL
            .into_iter()
            .filter(|k| feed(*k).is_some() && !hidden.iter().any(|id| id == k.id()))
            .map(|harness| {
                scope.spawn(move || {
                    provider::resolve(harness)?;
                    let versions = installed(harness)
                        .and_then(|v| latest_version(harness, &v).map(|latest| (v, latest)));
                    let (installed, latest) = versions
                        .inspect_err(|error| {
                            eprintln!("{} update check failed: {error}", harness.label())
                        })
                        .ok()?;
                    (compare_versions(&latest, &installed).is_gt()).then_some(Update {
                        harness,
                        installed,
                        latest,
                    })
                })
            })
            .collect::<Vec<_>>();
        jobs.into_iter()
            .filter_map(|job| job.join().ok().flatten())
            .collect()
    })
}
/// Use exactly the resolved CLI's own updater, then verify its actual version
/// before reporting success (exit status alone is insufficient).
pub fn run_update(update: &Update) -> Result<String, String> {
    let args = updater(update.harness).ok_or("No updater for harness")?;
    // Hermes first lets its gateways' running turns finish, for up to half an hour.
    let minutes = if update.harness == Kind::Hermes {
        40
    } else {
        5
    };
    run(update.harness, args, Duration::from_secs(minutes * 60)).map_err(|error| {
        error
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("Update failed")
            .to_owned()
    })?;
    let version = installed(update.harness).unwrap_or_else(|_| update.installed.clone());
    if compare_versions(&version, &update.latest).is_lt() {
        return Err(format!("Still on {version} after updating."));
    }
    catalog::invalidate_all(update.harness);
    // Claude reloads its catalog lazily for the account in use. Probing the
    // default account here would start a cold CLI on an account that may not
    // be in use, and that start may refresh (and rotate) its OAuth token.
    if update.harness != Kind::Claude {
        // The update itself went through; the picker reloads the list later.
        if let Err(error) = catalog::models(update.harness) {
            eprintln!("{} models after update: {error}", update.harness.label());
        }
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_cli_output() {
        for (text, version) in [
            ("2.1.358 (Claude Code)", Some("2.1.358")),
            ("v1.2.3", Some("1.2.3")),
            ("codex-cli 0.98.0\n", Some("0.98.0")),
            ("command not found", None),
            ("2.1", None),
            ("", None),
        ] {
            assert_eq!(parse_version(text).as_deref(), version, "{text}");
        }
    }

    #[test]
    fn feeds_answer_json_or_plain_text() {
        let npm = r#"{"name":"@anthropic-ai/claude-code","version":"2.1.358"}"#;
        assert_eq!(published(npm).as_deref(), Some("2.1.358"));
        assert_eq!(published("v0.0.21\n").as_deref(), Some("0.0.21"));
        assert_eq!(published(r#"{"error":"not_found"}"#), None);
    }

    #[test]
    fn a_cli_check_offers_only_the_version_it_names() {
        let hermes = "release available";
        for (output, version) in [
            (
                "→ Update channel: stable\n→ Selected release available: stable v1.1.2 (d8778557d325)\n  Run `hermes update` to install it.",
                Some("1.1.2"),
            ),
            (
                "→ Update channel: stable\n✓ Up to date with the latest release (stable v1.1.2 (d8778557d325)).",
                None,
            ),
            ("⚕ Update available: 12 commits behind origin/main.", None),
        ] {
            assert_eq!(offered(output, hermes).as_deref(), version, "{output}");
        }
        let omp = "New version available";
        assert_eq!(
            offered(
                "Current version: 19.8.15\nNew version available: 19.8.16",
                omp
            )
            .as_deref(),
            Some("19.8.16")
        );
        assert_eq!(
            offered("Current version: 19.8.16\n✓ Already up to date", omp),
            None
        );
    }

    #[test]
    fn every_harness_checked_can_be_updated() {
        for kind in Kind::ALL {
            assert_eq!(
                feed(kind).is_some(),
                updater(kind).is_some(),
                "{}",
                kind.id()
            );
        }
    }

    #[test]
    fn versions_compare_by_number() {
        for (a, b, order) in [
            ("2.1.352", "2.1.354", Ordering::Less),
            ("2.1.9", "2.1.10", Ordering::Less),
            ("2.2.0", "2.1.358", Ordering::Greater),
            ("2.1.358", "2.1.358", Ordering::Equal),
        ] {
            assert_eq!(compare_versions(a, b), order, "{a} {b}");
        }
    }
}
