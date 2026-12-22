//! Finding the Android SDK, `adb` and `emulator` (A12, A13; "SDK discovery
//! and adb" in task.md).
//!
//! Candidate roots in order: the Settings path, `ANDROID_HOME`,
//! `ANDROID_SDK_ROOT`, `~/Library/Android/sdk`. The first root with both
//! `platform-tools/adb` and `emulator/emulator` wins, else the first with
//! adb, else `adb` on the search path. A Dock-launched app does not inherit
//! shell variables, so the app passes the login shell's `ANDROID_*` values in
//! [`AndroidEnv::vars`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The variables SDK discovery and the AVD folder read; the app takes them
/// from the user's login shell (`socode-core`'s `login_shell_vars`).
pub const ANDROID_VARS: [&str; 5] = [
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_USER_HOME",
    "ANDROID_EMULATOR_HOME",
    "ANDROID_AVD_HOME",
];

/// Where SDK discovery looks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AndroidEnv {
    /// The `android_sdk_path` preference, validated on save.
    pub settings_sdk: Option<PathBuf>,
    /// `ANDROID_*` variables (login shell first, then the process's own).
    pub vars: HashMap<String, String>,
    /// The PATH to search for `adb` when no SDK root has it.
    pub search_path: Option<String>,
    /// The user's home folder.
    pub home: Option<PathBuf>,
}

impl AndroidEnv {
    /// The process's own environment (what a terminal-launched app or a test
    /// sees).
    pub fn from_process() -> Self {
        let vars = ANDROID_VARS
            .iter()
            .filter_map(|key| {
                std::env::var(key)
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| (key.to_string(), value))
            })
            .collect();
        AndroidEnv {
            settings_sdk: None,
            vars,
            search_path: std::env::var("PATH").ok(),
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }

    fn var(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    }

    /// The AVD folder: `ANDROID_AVD_HOME`, else `<user home>/avd` where the
    /// user home is `ANDROID_USER_HOME`, `ANDROID_EMULATOR_HOME` or
    /// `~/.android`.
    pub fn avd_home(&self) -> Option<PathBuf> {
        if let Some(dir) = self.var("ANDROID_AVD_HOME") {
            return Some(PathBuf::from(dir));
        }
        let user_home = self
            .var("ANDROID_USER_HOME")
            .or_else(|| self.var("ANDROID_EMULATOR_HOME"))
            .map(PathBuf::from)
            .or_else(|| self.home.as_ref().map(|home| home.join(".android")))?;
        Some(user_home.join("avd"))
    }
}

/// Where `adb` came from (A12's setup rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdbSource {
    Settings,
    AndroidHome,
    AndroidSdkRoot,
    Default,
    Path,
}

/// What discovery found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SdkTools {
    /// The SDK folder, when one was found.
    pub root: Option<PathBuf>,
    pub adb: Option<PathBuf>,
    pub adb_source: Option<AdbSource>,
    /// `<root>/emulator/emulator`, when the emulator package is installed.
    pub emulator: Option<PathBuf>,
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn adb_in(root: &Path) -> PathBuf {
    root.join("platform-tools").join("adb")
}

fn emulator_in(root: &Path) -> PathBuf {
    root.join("emulator").join("emulator")
}

/// Whether `root` is usable as the Settings SDK path (A13: `platform-tools/adb`
/// must exist). Answers the sentence to show under the field otherwise.
pub fn validate_sdk_path(root: &Path) -> Result<(), String> {
    if !root.is_dir() {
        return Err(format!("{} is not a folder.", root.display()));
    }
    if !is_executable(&adb_in(root)) {
        return Err(format!(
            "{} has no platform-tools/adb. Install Android SDK Platform-Tools in Android Studio's SDK Manager.",
            root.display()
        ));
    }
    Ok(())
}

/// Finds the SDK and its tools; runs on every availability check (A13).
pub fn discover(env: &AndroidEnv) -> SdkTools {
    let mut candidates: Vec<(PathBuf, AdbSource)> = Vec::new();
    if let Some(dir) = &env.settings_sdk {
        candidates.push((dir.clone(), AdbSource::Settings));
    }
    if let Some(dir) = env.var("ANDROID_HOME") {
        candidates.push((PathBuf::from(dir), AdbSource::AndroidHome));
    }
    if let Some(dir) = env.var("ANDROID_SDK_ROOT") {
        candidates.push((PathBuf::from(dir), AdbSource::AndroidSdkRoot));
    }
    if let Some(home) = &env.home {
        candidates.push((home.join("Library/Android/sdk"), AdbSource::Default));
    }
    // The Settings path is the user's explicit choice: no silent fallback
    // past it when it has adb.
    let with_adb: Vec<&(PathBuf, AdbSource)> = candidates
        .iter()
        .filter(|(root, _)| is_executable(&adb_in(root)))
        .collect();
    let complete = with_adb
        .iter()
        .find(|(root, _)| is_executable(&emulator_in(root)));
    if let Some((root, source)) = complete.or(with_adb.first()).copied() {
        let emulator = emulator_in(root);
        return SdkTools {
            root: Some(root.clone()),
            adb: Some(adb_in(root)),
            adb_source: Some(*source),
            emulator: is_executable(&emulator).then_some(emulator),
        };
    }
    let path_adb = env.search_path.as_deref().and_then(|path| {
        std::env::split_paths(path)
            .map(|dir| dir.join("adb"))
            .find(|candidate| is_executable(candidate))
    });
    // An SDK root without adb may still hold the emulator package.
    let root = candidates
        .iter()
        .map(|(root, _)| root)
        .find(|root| is_executable(&emulator_in(root)))
        .cloned();
    SdkTools {
        emulator: root.as_deref().map(emulator_in),
        root,
        adb_source: path_adb.as_ref().map(|_| AdbSource::Path),
        adb: path_adb,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_sdk(dir: &Path, adb: bool, emulator: bool) {
        use std::os::unix::fs::PermissionsExt;
        let make = |rel: &str| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        if adb {
            make("platform-tools/adb");
        }
        if emulator {
            make("emulator/emulator");
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("socode-android-sdk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovery_prefers_a_complete_sdk_then_adb_then_path() {
        let base = temp_dir("order");
        let only_adb = base.join("only-adb");
        let complete = base.join("complete");
        let path_dir = base.join("bin");
        fake_sdk(&only_adb, true, false);
        fake_sdk(&complete, true, true);
        std::fs::create_dir_all(&path_dir).unwrap();
        fake_sdk(&base.join("pathsdk"), true, false);
        let mut env = AndroidEnv {
            settings_sdk: None,
            vars: HashMap::from([
                ("ANDROID_HOME".into(), only_adb.display().to_string()),
                ("ANDROID_SDK_ROOT".into(), complete.display().to_string()),
            ]),
            search_path: Some(base.join("pathsdk/platform-tools").display().to_string()),
            home: Some(base.join("nohome")),
        };
        let tools = discover(&env);
        assert_eq!(tools.root.as_deref(), Some(complete.as_path()));
        assert_eq!(tools.adb_source, Some(AdbSource::AndroidSdkRoot));
        assert!(tools.emulator.is_some());

        env.vars.remove("ANDROID_SDK_ROOT");
        let tools = discover(&env);
        assert_eq!(tools.root.as_deref(), Some(only_adb.as_path()));
        assert_eq!(tools.adb_source, Some(AdbSource::AndroidHome));
        assert_eq!(tools.emulator, None);

        env.vars.clear();
        let tools = discover(&env);
        assert_eq!(tools.adb_source, Some(AdbSource::Path));
        assert_eq!(
            tools.adb.as_deref(),
            Some(base.join("pathsdk/platform-tools/adb").as_path())
        );
        assert_eq!(tools.root, None);

        env.settings_sdk = Some(only_adb.clone());
        assert_eq!(discover(&env).adb_source, Some(AdbSource::Settings));
        assert!(validate_sdk_path(&only_adb).is_ok());
        assert!(validate_sdk_path(&path_dir).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn avd_home_follows_the_variables() {
        let mut env = AndroidEnv {
            home: Some(PathBuf::from("/Users/a")),
            ..AndroidEnv::default()
        };
        assert_eq!(env.avd_home(), Some(PathBuf::from("/Users/a/.android/avd")));
        env.vars.insert("ANDROID_EMULATOR_HOME".into(), "/e".into());
        assert_eq!(env.avd_home(), Some(PathBuf::from("/e/avd")));
        env.vars.insert("ANDROID_USER_HOME".into(), "/u".into());
        assert_eq!(env.avd_home(), Some(PathBuf::from("/u/avd")));
        env.vars.insert("ANDROID_AVD_HOME".into(), "/avds".into());
        assert_eq!(env.avd_home(), Some(PathBuf::from("/avds")));
    }
}
