//! Whether the user's GitHub account starred SOCode, and giving the star,
//! both through the GitHub CLI. SOCode never sees the token. Call only from
//! workers.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// The page the star is given on by hand.
pub const PAGE: &str = "https://github.com/socodehq/socode";
const ENDPOINT: &str = "user/starred/socodehq/socode";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Star {
    Given,
    NotGiven,
    /// No GitHub CLI, or no account in it that may say.
    NoAccount,
    /// GitHub did not answer, so nothing is known.
    Unknown,
}

/// Asks GitHub whether the CLI's active account starred SOCode.
pub fn check() -> Star {
    check_with(crate::scm::resolve_gui_binary("gh"))
}

/// Stars SOCode as the CLI's active account.
pub fn give() -> Result<(), String> {
    give_with(crate::scm::resolve_gui_binary("gh"))
}

fn check_with(gh: Option<PathBuf>) -> Star {
    let Some(gh) = gh else {
        return Star::NoAccount;
    };
    match call(&gh, "GET") {
        Ok(()) => Star::Given,
        Err(error) => not_starred(&error),
    }
}

fn give_with(gh: Option<PathBuf>) -> Result<(), String> {
    call(&gh.ok_or("GitHub CLI not found")?, "PUT")
}

fn call(gh: &Path, method: &str) -> Result<(), String> {
    let args = ["api", "--hostname", "github.com", "--method", method];
    let args: Vec<String> = (args.into_iter().chain([ENDPOINT]))
        .map(str::to_owned)
        .collect();
    crate::cli::output(gh, &args, &std::env::temp_dir(), TIMEOUT).map(|_| ())
}

/// What a failed check means: GitHub answers 404 for "not starred".
fn not_starred(error: &str) -> Star {
    if error.contains("HTTP 404") {
        Star::NotGiven
    } else if ["HTTP 401", "HTTP 403", "gh auth login"]
        .iter()
        .any(|sign| error.contains(sign))
    {
        Star::NoAccount
    } else {
        Star::Unknown
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake_gh(dir: &Path, body: &str) -> Option<PathBuf> {
        let path = dir.join("gh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Some(path)
    }

    #[test]
    fn reads_the_star_from_what_the_cli_answers() {
        let dir = tempfile::tempdir().unwrap();
        let check = |body: &str| check_with(fake_gh(dir.path(), body));
        assert_eq!(check("exit 0"), Star::Given);
        assert_eq!(
            check("echo 'gh: Not Found (HTTP 404)' >&2; exit 1"),
            Star::NotGiven
        );
        assert_eq!(
            check("echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1"),
            Star::NoAccount
        );
        assert_eq!(
            check("echo 'To get started, please run: gh auth login' >&2; exit 4"),
            Star::NoAccount
        );
        assert_eq!(
            check("echo 'error connecting to api.github.com' >&2; exit 1"),
            Star::Unknown
        );
        assert_eq!(check_with(None), Star::NoAccount);
    }

    #[test]
    fn gives_the_star_to_socode_only() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args");
        let gh = fake_gh(dir.path(), &format!("echo \"$@\" > '{}'", log.display()));
        give_with(gh).unwrap();
        assert_eq!(
            std::fs::read_to_string(log).unwrap().trim(),
            "api --hostname github.com --method PUT user/starred/socodehq/socode"
        );
        assert!(give_with(fake_gh(dir.path(), "exit 1")).is_err());
        assert!(give_with(None).is_err());
    }
}
