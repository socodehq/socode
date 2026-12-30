//! The size at which Claude Code compacts a conversation by itself: what its
//! own settings say, and what a chat chooses instead (`--autocompact`).
use crate::harness_updates;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// The smallest size Claude Code takes.
const MINIMUM: u64 = 100_000;
const OFFERED: [u64; 4] = [1_000_000, 500_000, 400_000, 300_000];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoCompact {
    #[default]
    Auto,
    Tokens(u64),
}
impl AutoCompact {
    /// The value of `--autocompact`.
    pub fn argument(self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::Tokens(tokens) => tokens.to_string(),
        }
    }
}

/// Why a chat cannot choose its own size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixed {
    /// Auto-compact is turned off.
    Off,
    /// `CLAUDE_CODE_AUTO_COMPACT_WINDOW` is set; it beats `--autocompact`.
    Environment,
    /// This Claude Code does not know `--autocompact` yet.
    Version,
}

/// The first Claude Code that knows `--autocompact`.
pub const SINCE: &str = "2.1.221";

/// Whether this Claude Code takes `--autocompact`, as far as its path says:
/// the native installer and Homebrew keep each version under its number.
pub fn supported(binary: &Path) -> bool {
    let path = std::fs::canonicalize(binary).unwrap_or_else(|_| binary.into());
    path.iter()
        .rev()
        .take(2)
        .filter_map(|name| harness_updates::exact_version(name.to_str()?))
        .all(|version| harness_updates::compare_versions(&version, SINCE).is_ge())
}

/// What Claude Code's own settings say for a model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Configured {
    pub size: AutoCompact,
    pub fixed: Option<Fixed>,
}

/// Reads the settings files and environment. `home` is Claude's config
/// folder; `models` are the names the chat's model goes by.
pub fn configured(binary: Option<&Path>, home: &Path, cwd: &Path, models: &[String]) -> Configured {
    let files: Vec<Value> = crate::skills::managed_settings_root()
        .map(|root| root.join("managed-settings.json"))
        .into_iter()
        .chain([
            cwd.join(".claude/settings.local.json"),
            cwd.join(".claude/settings.json"),
            home.join("settings.json"),
        ])
        .filter_map(|path| serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok())
        .collect();
    let mut configured = resolve(&files, |key| std::env::var(key).ok(), models);
    if configured.fixed.is_none() && binary.is_some_and(|binary| !supported(binary)) {
        configured.fixed = Some(Fixed::Version);
    }
    configured
}

/// `files` come highest first.
fn resolve(files: &[Value], env: impl Fn(&str) -> Option<String>, models: &[String]) -> Configured {
    let variable = |key: &str| {
        files
            .iter()
            .find_map(|file| file["env"][key].as_str().map(str::to_owned))
            .or_else(|| env(key))
    };
    let forced =
        variable("CLAUDE_CODE_AUTO_COMPACT_WINDOW").and_then(|value| variable_tokens(&value));
    let off = files
        .iter()
        .find_map(|file| file["autoCompactEnabled"].as_bool())
        == Some(false)
        || ["DISABLE_AUTO_COMPACT", "DISABLE_COMPACT"]
            .into_iter()
            .any(|key| variable(key).is_some_and(|value| truthy(&value)));
    Configured {
        size: forced
            .map(AutoCompact::Tokens)
            .or_else(|| files.iter().find_map(|file| file_size(file, models)))
            .unwrap_or_default(),
        fixed: if off {
            Some(Fixed::Off)
        } else {
            forced.map(|_| Fixed::Environment)
        },
    }
}

fn file_size(file: &Value, models: &[String]) -> Option<AutoCompact> {
    let tokens = |size: &Value| {
        size.as_u64()
            .filter(|tokens| *tokens >= MINIMUM)
            .map(AutoCompact::Tokens)
    };
    file["modelSettings"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| models.iter().any(|name| model_key(name) == model_key(key)))
        .find_map(|(_, settings)| {
            let size = &settings["autoCompactWindow"];
            if *size == "auto" {
                Some(AutoCompact::Auto)
            } else {
                tokens(size)
            }
        })
        // A top-level "auto" is as good as unset: a lower file still counts.
        .or_else(|| tokens(&file["autoCompactWindow"]))
}

/// A model's name without its context suffix and release date.
fn model_key(name: &str) -> String {
    let name = name.to_lowercase();
    let name = name.strip_suffix("[1m]").unwrap_or(&name);
    let base = name.rsplit_once('-').and_then(|(base, date)| {
        (date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit())).then_some(base)
    });
    base.unwrap_or(name).to_owned()
}

/// Reads "300000", "300k" or "1M"; a size below the minimum becomes it.
fn variable_tokens(value: &str) -> Option<u64> {
    let value = value.trim().to_lowercase();
    let (number, unit) = if let Some(number) = value.strip_suffix('k') {
        (number, 1_000.)
    } else if let Some(number) = value.strip_suffix('m') {
        (number, 1_000_000.)
    } else {
        (value.as_str(), 1.)
    };
    let number: f64 = number.parse().ok()?;
    (number.is_finite() && number > 0.).then(|| ((number * unit) as u64).max(MINIMUM))
}

fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// The size that applies: the chat's own choice, unless fixed, else Claude's
/// setting.
pub fn selected(chat: Option<AutoCompact>, configured: Configured) -> AutoCompact {
    chat.filter(|_| configured.fixed.is_none())
        .unwrap_or(configured.size)
}

/// The limit in tokens: the selected size capped at the model's window; the
/// window for Auto and when Off; `None` when neither is known.
pub fn limit(selected: AutoCompact, fixed: Option<Fixed>, window: Option<u64>) -> Option<u64> {
    match selected {
        AutoCompact::Tokens(tokens) if fixed != Some(Fixed::Off) => {
            Some(window.map_or(tokens, |window| tokens.min(window)))
        }
        _ => window,
    }
}

/// Sizes to offer, largest first: the usual ones and the selected one, none
/// above the model's window. With an unknown window nothing above the
/// selected size is offered.
pub fn choices(selected: AutoCompact, window: Option<u64>) -> Vec<u64> {
    let own = match selected {
        AutoCompact::Auto => None,
        AutoCompact::Tokens(tokens) => Some(window.map_or(tokens, |window| tokens.min(window))),
    };
    let most = window.or(own).unwrap_or(0);
    let mut sizes: Vec<u64> = OFFERED
        .into_iter()
        .filter(|size| *size <= most)
        .chain(own)
        .collect();
    sizes.sort_unstable_by_key(|size| std::cmp::Reverse(*size));
    sizes.dedup();
    sizes
}

/// Whether picking `size` would compact at once; `buffer` is what Claude
/// keeps free below the limit.
pub fn would_compact(size: u64, used: u64, buffer: u64) -> bool {
    used >= size.saturating_sub(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::slice::from_ref;
    use AutoCompact::{Auto, Tokens};

    const VARIABLE: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";

    fn models() -> Vec<String> {
        vec!["claude-opus-5-5[1m]".into()]
    }
    fn size(files: &[Value]) -> AutoCompact {
        resolve(files, |_| None, &models()).size
    }
    fn for_model(size: Value) -> Value {
        json!({"modelSettings": {"claude-opus-5-5": {"autoCompactWindow": size}}})
    }

    #[test]
    fn the_highest_file_that_sets_a_size_wins() {
        assert_eq!(size(&[]), Auto);
        assert_eq!(
            size(&[json!({}), json!({"autoCompactWindow": 400000})]),
            Tokens(400_000)
        );
        // Even over a lower file's size for this very model.
        assert_eq!(
            size(&[
                json!({"autoCompactWindow": 300000}),
                for_model(json!(500000))
            ]),
            Tokens(300_000)
        );
    }

    #[test]
    fn inside_a_file_the_model_beats_every_model() {
        let mut file = for_model(json!(500000));
        file["autoCompactWindow"] = json!(300000);
        assert_eq!(size(from_ref(&file)), Tokens(500_000));
        let other = vec!["claude-sonnet-5".to_owned()];
        assert_eq!(resolve(&[file], |_| None, &other).size, Tokens(300_000));
    }

    #[test]
    fn auto_counts_for_a_model_and_is_unset_for_every_model() {
        let lower = json!({"autoCompactWindow": 400000});
        assert_eq!(size(&[for_model(json!("auto")), lower.clone()]), Auto);
        assert_eq!(
            size(&[json!({"autoCompactWindow": "auto"}), lower]),
            Tokens(400_000)
        );
    }

    #[test]
    fn sizes_below_the_minimum_are_ignored() {
        let mut file = for_model(json!(5000));
        file["autoCompactWindow"] = json!(300000);
        assert_eq!(size(&[file]), Tokens(300_000));
        assert_eq!(
            size(&[
                json!({"autoCompactWindow": 99999}),
                json!({"autoCompactWindow": 100000})
            ]),
            Tokens(100_000)
        );
    }

    #[test]
    fn a_model_matches_without_its_suffix_and_date() {
        for name in [
            "claude-opus-5-5",
            "Claude-Opus-5-5[1M]",
            "claude-opus-5-5-20260101",
            "claude-opus-5-5-20260101[1m]",
        ] {
            assert_eq!(model_key(name), "claude-opus-5-5");
        }
        assert_ne!(model_key("claude-opus-5"), model_key("claude-opus-5-5"));
    }

    #[test]
    fn the_variable_beats_the_files_and_an_env_block_beats_the_shell() {
        let shell =
            |value: &'static str| move |key: &str| (key == VARIABLE).then(|| value.to_owned());
        let forced = |tokens| Configured {
            size: Tokens(tokens),
            fixed: Some(Fixed::Environment),
        };
        let file = json!({"autoCompactWindow": 400000});
        for (value, tokens) in [
            ("300000", 300_000),
            ("300k", 300_000),
            (" 300K ", 300_000),
            ("0.5m", 500_000),
            ("1M", 1_000_000),
            ("200", 100_000),
        ] {
            assert_eq!(
                resolve(from_ref(&file), shell(value), &models()),
                forced(tokens),
                "{value}"
            );
        }
        for value in ["", "abc", "0"] {
            assert_eq!(
                resolve(from_ref(&file), shell(value), &models()),
                Configured {
                    size: Tokens(400_000),
                    fixed: None
                },
                "{value}"
            );
        }
        let block = |value: &str| json!({"env": {VARIABLE: value}});
        assert_eq!(
            resolve(&[block("500k")], shell("300k"), &models()),
            forced(500_000)
        );
        // A block's unusable value still hides the shell's.
        assert_eq!(
            resolve(&[block("abc")], shell("300k"), &models()),
            Configured::default()
        );
    }

    #[test]
    fn auto_compact_can_be_off() {
        let off = |files: &[Value], variable: Option<(&'static str, &'static str)>| {
            let env = |key: &str| {
                variable
                    .filter(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_owned())
            };
            resolve(files, env, &models()).fixed == Some(Fixed::Off)
        };
        assert!(off(&[json!({"autoCompactEnabled": false})], None));
        assert!(!off(
            &[
                json!({"autoCompactEnabled": true}),
                json!({"autoCompactEnabled": false})
            ],
            None
        ));
        assert!(off(&[], Some(("DISABLE_AUTO_COMPACT", "1"))));
        assert!(off(&[], Some(("DISABLE_COMPACT", "yes"))));
        assert!(!off(&[], Some(("DISABLE_AUTO_COMPACT", "0"))));
        assert!(off(
            &[json!({"env": {"DISABLE_AUTO_COMPACT": "1", VARIABLE: "300k"}})],
            None
        ));
    }

    #[test]
    fn settings_files_are_read_and_broken_ones_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let (home, cwd) = (dir.path().join("home"), dir.path().join("project"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(cwd.join(".claude")).unwrap();
        let model = vec!["socode-test-model".to_owned()];
        let file = |size: u64| {
            json!({"modelSettings": {"socode-test-model": {"autoCompactWindow": size}}}).to_string()
        };
        let read = || configured(None, &home, &cwd, &model);
        std::fs::write(home.join("settings.json"), file(400_000)).unwrap();
        assert_eq!(read().size, Tokens(400_000));
        std::fs::write(cwd.join(".claude/settings.json"), file(500_000)).unwrap();
        assert_eq!(read().size, Tokens(500_000));
        std::fs::write(cwd.join(".claude/settings.local.json"), "{").unwrap();
        assert_eq!(read().size, Tokens(500_000));
        std::fs::write(cwd.join(".claude/settings.local.json"), file(300_000)).unwrap();
        assert_eq!(read().size, Tokens(300_000));
        let old = Path::new("/claude/versions/2.1.220");
        let fixed = configured(Some(old), &home, &cwd, &model);
        assert_eq!(
            (fixed.size, fixed.fixed),
            (Tokens(300_000), Some(Fixed::Version))
        );
    }

    #[test]
    fn a_version_in_the_path_tells_whether_the_flag_is_known() {
        for (path, known) in [
            ("/home/.local/share/claude/versions/2.1.220", false),
            ("/home/.local/share/claude/versions/2.1.221", true),
            ("/home/.local/share/claude/versions/2.2.0", true),
            ("/opt/Caskroom/claude-code/2.0.9/claude", false),
            ("/opt/Caskroom/claude-code/2.1.358/claude", true),
            ("/node/v1.2.3/lib/node_modules/claude-code/cli.js", true),
            ("/usr/local/bin/claude", true),
        ] {
            assert_eq!(supported(Path::new(path)), known, "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_version_is_read_behind_the_installers_link() {
        let dir = tempfile::tempdir().unwrap();
        let (binary, link) = (dir.path().join("2.1.220"), dir.path().join("claude"));
        std::fs::write(&binary, "").unwrap();
        std::os::unix::fs::symlink(&binary, &link).unwrap();
        assert!(!supported(&link));
    }

    #[test]
    fn a_chat_choice_beats_the_settings_unless_the_size_is_fixed() {
        let mut configured = Configured {
            size: Tokens(400_000),
            fixed: None,
        };
        assert_eq!(selected(None, configured), Tokens(400_000));
        assert_eq!(selected(Some(Auto), configured), Auto);
        assert_eq!(selected(Some(Tokens(300_000)), configured), Tokens(300_000));
        for fixed in [Fixed::Environment, Fixed::Off, Fixed::Version] {
            configured.fixed = Some(fixed);
            assert_eq!(selected(Some(Tokens(300_000)), configured), Tokens(400_000));
        }
    }

    #[test]
    fn the_limit_is_the_selected_size_within_the_window() {
        let window = Some(1_000_000);
        assert_eq!(limit(Tokens(400_000), None, window), Some(400_000));
        assert_eq!(limit(Tokens(400_000), None, Some(200_000)), Some(200_000));
        assert_eq!(limit(Tokens(400_000), None, None), Some(400_000));
        assert_eq!(limit(Auto, None, window), window);
        assert_eq!(limit(Auto, None, None), None);
        assert_eq!(limit(Tokens(400_000), Some(Fixed::Off), window), window);
        assert_eq!(
            limit(Tokens(400_000), Some(Fixed::Environment), window),
            Some(400_000)
        );
    }

    #[test]
    fn only_sizes_the_window_allows_are_offered() {
        let long = Some(1_000_000);
        assert_eq!(choices(Auto, long), OFFERED);
        assert_eq!(choices(Tokens(400_000), long), OFFERED);
        assert_eq!(
            choices(Tokens(250_000), long),
            [1_000_000, 500_000, 400_000, 300_000, 250_000]
        );
        assert!(choices(Auto, Some(200_000)).is_empty());
        assert_eq!(choices(Tokens(400_000), Some(200_000)), [200_000]);
        assert!(choices(Auto, None).is_empty());
        assert_eq!(choices(Tokens(400_000), None), [400_000, 300_000]);
    }

    #[test]
    fn a_size_compacts_at_once_when_its_free_part_is_used() {
        assert!(!would_compact(400_000, 365_000, 0));
        assert!(would_compact(400_000, 365_000, 40_000));
        assert!(would_compact(300_000, 365_000, 0));
        assert!(would_compact(300_000, 300_000, 0));
        assert!(would_compact(10, 0, 20));
    }

    #[test]
    fn the_flag_names_the_size() {
        assert_eq!(Auto.argument(), "auto");
        assert_eq!(Tokens(300_000).argument(), "300000");
    }
}
