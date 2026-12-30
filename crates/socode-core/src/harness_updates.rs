//! Launch-only harness update detection. All I/O runs on a worker; installation
//! occurs only when the user chooses Update. Nothing is persisted here; the app
//! remembers the versions an updater could not deliver.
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
/// Where a harness's latest version comes from. No kind installs anything.
enum Feed {
    /// A package on the npm registry.
    Npm(&'static str),
    /// A file that holds only the version.
    Text(&'static str),
    /// The CLI's own check and what its line naming a newer version says: it
    /// alone knows the release its channel and kind of install would get.
    Check(&'static [&'static str], &'static str),
}
fn feed(kind: Kind) -> Option<Feed> {
    Some(match kind {
        Kind::Claude => Feed::Npm("@anthropic-ai/claude-code"),
        Kind::Codex => Feed::Npm("@openai/codex"),
        Kind::OpenCode => Feed::Npm("opencode-ai"),
        Kind::Pi => Feed::Npm("@earendil-works/pi-coding-agent"),
        // The file fx's own updater reads.
        Kind::Fx => Feed::Text("https://releases.fx.sh/latest.txt"),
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
/// `text` when it is a version and nothing else.
pub(crate) fn exact_version(text: &str) -> Option<String> {
    parse_version(text).filter(|version| version == text)
}
fn npm_version(text: &str) -> Option<String> {
    let body: serde_json::Value = serde_json::from_str(text).ok()?;
    exact_version(body["version"].as_str()?)
}
fn text_version(text: &str) -> Option<String> {
    let text = text.trim();
    exact_version(text.strip_prefix('v').unwrap_or(text))
}
fn npm_url(package: &str, tag: &str) -> String {
    format!("https://registry.npmjs.org/{package}/{tag}")
}
/// The npm tag of the release channel `claude update` follows, from the text
/// of Claude Code's user settings.
fn claude_channel(settings: &str) -> &'static str {
    let settings: serde_json::Value = serde_json::from_str(settings).unwrap_or_default();
    match settings["autoUpdatesChannel"].as_str() {
        Some("stable") => "stable",
        _ => "latest",
    }
}
fn claude_settings() -> Option<String> {
    let home = crate::accounts::Profile::default()
        .home(Kind::Claude)
        .ok()?;
    std::fs::read_to_string(home.join("settings.json")).ok()
}
/// The newer version a CLI's check offers, on its line that says `marker`.
fn offered(output: &str, marker: &str) -> Option<String> {
    let line = output.lines().find(|line| line.contains(marker))?;
    parse_version(line)
}
fn fetch(url: &str) -> Result<String, String> {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build()
        .get(url)
        .set("User-Agent", "SOCode")
        .set("Accept", "application/json")
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())
}
fn latest_version(kind: Kind, installed: &str) -> Result<String, String> {
    let version = match feed(kind).ok_or("No update feed for harness")? {
        Feed::Npm(package) => {
            let tag = match kind {
                Kind::Claude => claude_channel(&claude_settings().unwrap_or_default()),
                _ => "latest",
            };
            npm_version(&fetch(&npm_url(package, tag))?)
        }
        Feed::Text(url) => text_version(&fetch(url)?),
        Feed::Check(args, marker) => {
            let output = run(kind, args, Duration::from_secs(30))?;
            Some(offered(&output, marker).unwrap_or_else(|| installed.to_owned()))
        }
    };
    version.ok_or("Update feed returned no version".into())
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
/// `now` when it is newer than `before`.
fn risen(before: &str, now: String) -> Option<String> {
    compare_versions(&now, before).is_gt().then_some(now)
}
/// Use exactly the resolved CLI's own updater, then verify its actual version
/// before reporting success (exit status alone is insufficient). `None`: the
/// updater was content, but this install has no newer version.
pub fn run_update(update: &Update) -> Result<Option<String>, String> {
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
    let Some(version) = risen(&update.installed, installed(update.harness)?) else {
        eprintln!(
            "{} updater kept {}, not {}",
            update.harness.label(),
            update.installed,
            update.latest
        );
        return Ok(None);
    };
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
    Ok(Some(version))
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
    fn npm_answers_with_a_version_string() {
        for (text, version) in [
            (
                r#"{"name":"@anthropic-ai/claude-code","version":"2.1.358"}"#,
                Some("2.1.358"),
            ),
            (r#"{"error":"version 9.9.9 not found"}"#, None),
            (r#"{"version":"1.2.3-beta.1"}"#, None),
            (r#"{"version":"v1.2.3"}"#, None),
            (r#"{"version":123}"#, None),
            (r#""1.2.3""#, None),
            ("1.2.3", None),
            ("<html>1.2.3</html>", None),
            ("", None),
        ] {
            assert_eq!(npm_version(text).as_deref(), version, "{text}");
        }
    }

    #[test]
    fn a_text_feed_holds_only_the_version() {
        for (text, version) in [
            ("v0.0.21\n", Some("0.0.21")),
            ("0.0.21", Some("0.0.21")),
            ("1.2.3-beta.1", None),
            ("version 9.9.9 not found", None),
            ("<html>1.2.3</html>", None),
            ("", None),
        ] {
            assert_eq!(text_version(text).as_deref(), version, "{text}");
        }
    }

    #[test]
    fn claude_follows_its_release_channel() {
        for (settings, tag) in [
            (r#"{"autoUpdatesChannel":"stable"}"#, "stable"),
            (r#"{"autoUpdatesChannel":"latest"}"#, "latest"),
            (r#"{"autoUpdatesChannel":"Stable"}"#, "latest"),
            (r#"{"autoUpdatesChannel":true}"#, "latest"),
            (r#"{"model":"opus"}"#, "latest"),
            (r#"{"autoUpdatesChannel":"stable""#, "latest"),
            ("", "latest"),
        ] {
            assert_eq!(claude_channel(settings), tag, "{settings}");
        }
        assert_eq!(
            npm_url("@anthropic-ai/claude-code", "stable"),
            "https://registry.npmjs.org/@anthropic-ai/claude-code/stable"
        );
    }

    #[test]
    fn an_update_counts_once_the_version_rises() {
        for (now, risen_to) in [
            ("2.1.358", Some("2.1.358")),
            ("2.1.355", Some("2.1.355")),
            ("2.1.352", None),
            ("2.1.351", None),
        ] {
            assert_eq!(risen("2.1.352", now.into()).as_deref(), risen_to, "{now}");
        }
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
