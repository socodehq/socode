//! Android Virtual Devices: listing, their `.ini` files, and booting one
//! headless (A1, A2, A4, A8, A31).

use super::adb::{Adb, AdbState};
use super::command::{self, DEFAULT_OUTPUT_CAP};
use crate::error::{EmulatorError, ErrorCode};
use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long an AVD may take to boot (Android timeouts).
pub const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
/// How often a boot is polled.
pub const BOOT_POLL: Duration = Duration::from_secs(2);
/// How much of the emulator's output a failed launch keeps.
const OUTPUT_TAIL: usize = 4 << 10;

/// Parses `key=value` lines (`<name>.ini`, `config.ini`); `#` and `;` start
/// comments, keys and values are trimmed, the last value wins.
pub fn parse_ini(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_matches(|c: char| c == '\r' || c.is_whitespace());
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with('[')
        {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                map.insert(key.to_string(), value.trim().to_string());
            }
        }
    }
    map
}

/// The AVD names in `emulator -list-avds`, without the emulator's log lines.
pub fn parse_list_avds(text: &str) -> Vec<String> {
    const LOG_WORDS: [&str; 6] = ["INFO", "WARNING", "ERROR", "DEBUG", "VERBOSE", "PANIC"];
    text.lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("No AVD") {
                return false;
            }
            match line.split_once(|c: char| c.is_whitespace()) {
                Some((word, _)) => !LOG_WORDS.contains(&word),
                None => true,
            }
        })
        .map(|line| line.trim().to_string())
        .collect()
}

/// An AVD name the emulator accepts as one path component.
pub fn valid_avd_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains('\\') && name != "." && name != ".."
}

/// The API level in `target=android-NN`: `android-36.1` is 36, a preview
/// codename (`android-Baklava`) has none.
pub fn api_level_of_target(target: &str) -> Option<u32> {
    let rest = target.trim().strip_prefix("android-")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// What the AVD's files say before it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AvdInfo {
    pub name: String,
    /// `avd.ini.displayname`.
    pub display_name: Option<String>,
    /// `target=` kept as a string (`android-33`, `android-36.1`).
    pub target: Option<String>,
    pub api_level: Option<u32>,
    /// `hw.lcd.width` x `hw.lcd.height`: the frame aspect before boot.
    pub lcd: Option<(u32, u32)>,
    /// `hw.lcd.density` (dpi).
    pub density: Option<u32>,
    /// `hw.device.name` (`pixel_8`, `pixel_tablet`).
    pub device_name: Option<String>,
    /// `skin.name`.
    pub skin_name: Option<String>,
    pub path: Option<PathBuf>,
    /// `image.sysdir.1`.
    pub sysdir: Option<String>,
}

/// Reads `<avd home>/<name>.ini` and the `config.ini` it points to. Missing
/// files leave fields empty.
pub fn read_avd(avd_home: &Path, name: &str) -> AvdInfo {
    let mut info = AvdInfo {
        name: name.to_string(),
        ..AvdInfo::default()
    };
    if !valid_avd_name(name) {
        return info;
    }
    let ini = std::fs::read_to_string(avd_home.join(format!("{name}.ini")))
        .map(|text| parse_ini(&text))
        .unwrap_or_default();
    info.target = ini.get("target").cloned();
    info.api_level = info.target.as_deref().and_then(api_level_of_target);
    let path = ini
        .get("path")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .or_else(|| {
            ini.get("path.rel")
                .map(|rel| avd_home.parent().unwrap_or(avd_home).join(rel))
        })
        .unwrap_or_else(|| avd_home.join(format!("{name}.avd")));
    let config = std::fs::read_to_string(path.join("config.ini"))
        .map(|text| parse_ini(&text))
        .unwrap_or_default();
    info.display_name = config
        .get("avd.ini.displayname")
        .filter(|name| !name.is_empty())
        .cloned();
    info.sysdir = config.get("image.sysdir.1").cloned();
    let lcd = |key: &str| config.get(key).and_then(|v| v.parse::<u32>().ok());
    info.lcd = lcd("hw.lcd.width").zip(lcd("hw.lcd.height"));
    info.density = lcd("hw.lcd.density").filter(|d| *d > 0);
    let text = |key: &str| config.get(key).filter(|v| !v.is_empty()).cloned();
    info.device_name = text("hw.device.name");
    info.skin_name = text("skin.name");
    if info.api_level.is_none() {
        // Newer AVDs may carry the level only in the system image path
        // (`system-images/android-36/...`).
        info.api_level = info.sysdir.as_deref().and_then(|dir| {
            dir.split(['/', '\\'])
                .find(|part| part.starts_with("android-"))
                .and_then(api_level_of_target)
        });
    }
    info.path = Some(path);
    info
}

/// `emulator -list-avds`.
pub fn list_avds(emulator: &Path) -> Result<Vec<String>, EmulatorError> {
    let out = command::run(
        emulator,
        &["-list-avds"],
        Duration::from_secs(15),
        DEFAULT_OUTPUT_CAP,
    )?;
    if !out.success() {
        return Err(out.failure("emulator -list-avds"));
    }
    Ok(parse_list_avds(&out.stdout_text()))
}

/// The last non-empty lines of a launch's output, for an error.
pub fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(count)..].join(" / ")
}

/// A launched emulator process.
pub struct LaunchedEmulator {
    pub pid: u32,
    /// The exit status once it ended (`Some(None)` for a signal).
    exit: Arc<Mutex<Option<Option<i32>>>>,
    tail: Arc<Mutex<VecDeque<u8>>>,
}

impl LaunchedEmulator {
    /// `None` while running; `Some(code)` after it exited (`None` code for a
    /// signal).
    pub fn exit_status(&self) -> Option<Option<i32>> {
        *self.exit.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn output_tail(&self) -> String {
        let tail = self.tail.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&tail.iter().copied().collect::<Vec<_>>()).into_owned()
    }

    /// Only a nonzero exit or a signal is a failed launch; a clean exit can be
    /// a launcher handing off.
    pub fn failed(&self) -> bool {
        matches!(self.exit_status(), Some(code) if code != Some(0))
    }
}

fn keep_tail(mut pipe: impl Read, tail: Arc<Mutex<VecDeque<u8>>>) {
    let mut chunk = [0u8; 4096];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
                tail.extend(&chunk[..n]);
                while tail.len() > OUTPUT_TAIL {
                    tail.pop_front();
                }
            }
        }
    }
}

/// The arguments of a headless boot.
pub fn launch_args(name: &str) -> Vec<String> {
    ["-avd", name, "-no-window", "-no-boot-anim"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Starts `emulator -avd <name> -no-window -no-boot-anim` in its own process
/// group, keeping a 4 KiB tail of its output.
pub fn launch(emulator: &Path, name: &str) -> Result<LaunchedEmulator, EmulatorError> {
    let mut cmd = Command::new(emulator);
    cmd.args(launch_args(name))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|err| {
        EmulatorError::new(
            ErrorCode::SetupMissing,
            format!(
                "Could not start the Android emulator ({}): {err}.",
                emulator.display()
            ),
        )
    })?;
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(pipe) = child.stdout.take() {
        let tail = tail.clone();
        std::thread::spawn(move || keep_tail(pipe, tail));
    }
    if let Some(pipe) = child.stderr.take() {
        let tail = tail.clone();
        std::thread::spawn(move || keep_tail(pipe, tail));
    }
    let exit = Arc::new(Mutex::new(None));
    let pid = child.id();
    {
        let exit = exit.clone();
        std::thread::Builder::new()
            .name("socode-avd-wait".into())
            .spawn(move || {
                let status = child.wait().ok().map(|status| status.code());
                *exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(status.flatten());
            })
            .map_err(|err| {
                EmulatorError::new(
                    ErrorCode::CommandFailed,
                    format!("Thread spawn failed: {err}."),
                )
            })?;
    }
    Ok(LaunchedEmulator { pid, exit, tail })
}

/// Waits until an emulator running `name` has `sys.boot_completed=1`
/// (A4): polls every 2 s until `timeout`; after a failed launch it gives up
/// only after two polls and a successful listing without a match (another
/// instance may hold the AVD lock and still come up).
pub fn wait_for_boot(
    adb: &Adb,
    name: &str,
    launched: Option<&LaunchedEmulator>,
    timeout: Duration,
) -> Result<String, EmulatorError> {
    let start = Instant::now();
    let mut polls = 0u32;
    loop {
        polls += 1;
        let listing = adb.devices();
        let mut matched_any = false;
        if let Ok(devices) = &listing {
            for device in devices.iter().filter(|d| d.is_emulator()) {
                if adb.avd_name(&device.serial).as_deref() != Some(name) {
                    continue;
                }
                matched_any = true;
                if device.state == AdbState::Device
                    && adb
                        .getprop_one(&device.serial, "sys.boot_completed")
                        .as_deref()
                        == Some("1")
                {
                    return Ok(device.serial.clone());
                }
            }
        }
        if let Some(launched) = launched {
            if launched.failed() && polls >= 2 && listing.is_ok() && !matched_any {
                let detail = last_lines(&launched.output_tail(), 3);
                return Err(EmulatorError::new(
                    ErrorCode::CommandFailed,
                    if detail.is_empty() {
                        format!("The Android emulator could not start {name}.")
                    } else {
                        format!("The Android emulator could not start {name}: {detail}")
                    },
                ));
            }
        }
        if start.elapsed() >= timeout {
            return Err(EmulatorError::new(
                ErrorCode::BootTimeout,
                format!(
                    "{name} did not finish booting within {} s; retry emulator_attach.",
                    timeout.as_secs()
                ),
            ));
        }
        std::thread::sleep(BOOT_POLL.min(timeout.saturating_sub(start.elapsed())));
    }
}

/// A record of an emulator SOCode launched, kept in app data so a later run
/// can offer to stop headless emulators left behind by a crash (A8).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LaunchRecord {
    pub pid: u32,
    pub avd: String,
    pub app_pid: u32,
    /// Seconds since the Unix epoch.
    pub started_at: u64,
}

/// `<data dir>/emulator/android/<avd>.json`.
pub fn record_path(data_dir: &Path, avd: &str) -> PathBuf {
    data_dir
        .join("emulator")
        .join("android")
        .join(format!("{avd}.json"))
}

pub fn write_record(data_dir: &Path, record: &LaunchRecord) {
    let path = record_path(data_dir, &record.avd);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_vec_pretty(record) {
        let _ = std::fs::write(path, json);
    }
}

pub fn remove_record(data_dir: &Path, avd: &str) {
    let _ = std::fs::remove_file(record_path(data_dir, avd));
}

/// Records of emulators launched by an app process that is no longer alive.
pub fn orphaned_records(data_dir: &Path) -> Vec<LaunchRecord> {
    let dir = data_dir.join("emulator").join("android");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<LaunchRecord>(&bytes).ok())
        .filter(|record| !process_alive(record.app_pid) && process_alive(record.pid))
        .collect()
}

pub fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks that the process exists.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_files_parse_with_spaces_comments_and_crlf() {
        let ini = parse_ini(
            "avd.ini.encoding=UTF-8\r\npath=/Users/a/.android/avd/Pixel_4_XL_API_33.avd\r\npath.rel=avd/Pixel_4_XL_API_33.avd\r\ntarget=android-33\r\n",
        );
        assert_eq!(ini["target"], "android-33");
        assert_eq!(ini["path.rel"], "avd/Pixel_4_XL_API_33.avd");
        let config = parse_ini(
            "# comment\n; other\n[section]\nhw.lcd.width = 1440\nhw.lcd.height=3040\navd.ini.displayname=Pixel 4 XL API 33\nimage.sysdir.1 = system-images/android-33/google_apis/arm64-v8a/\nempty=\nnovalue\n",
        );
        assert_eq!(config["hw.lcd.width"], "1440");
        assert_eq!(config["hw.lcd.height"], "3040");
        assert_eq!(config["avd.ini.displayname"], "Pixel 4 XL API 33");
        assert_eq!(config["empty"], "");
        assert!(!config.contains_key("novalue"));
    }

    #[test]
    fn list_avds_drops_log_lines() {
        let text = "INFO    | Storing crashdata in: /tmp/android-a/emu-crash-35.1.db\nWARNING | something\nPixel_4_XL_API_33\r\navd_35_playsotre\n\ndiavo_api36\nERROR   | bad\n";
        assert_eq!(
            parse_list_avds(text),
            vec!["Pixel_4_XL_API_33", "avd_35_playsotre", "diavo_api36"]
        );
        assert!(parse_list_avds("No AVDs found\n").is_empty());
    }

    #[test]
    fn names_targets_and_tails() {
        assert!(valid_avd_name("Pixel_9"));
        assert!(!valid_avd_name("../x"));
        assert!(!valid_avd_name(r"a\b"));
        assert!(!valid_avd_name(""));
        assert_eq!(api_level_of_target("android-33"), Some(33));
        assert_eq!(api_level_of_target("android-36.1"), Some(36));
        assert_eq!(api_level_of_target("android-Baklava"), None);
        assert_eq!(api_level_of_target("Google Inc.:Google APIs:33"), None);
        assert_eq!(last_lines("a\n\nb\nc\n \nd\n", 3), "b / c / d");
        assert_eq!(
            launch_args("x"),
            vec!["-avd", "x", "-no-window", "-no-boot-anim"]
        );
    }

    #[test]
    fn read_avd_follows_the_ini_path() {
        let home = std::env::temp_dir().join(format!("socode-avd-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let avd_dir = home.join("Test_API_36.avd");
        std::fs::create_dir_all(&avd_dir).unwrap();
        std::fs::write(
            home.join("Test_API_36.ini"),
            format!("path={}\ntarget=android-36.1\n", avd_dir.display()),
        )
        .unwrap();
        std::fs::write(
            avd_dir.join("config.ini"),
            "hw.lcd.width=1080\nhw.lcd.height=2400\navd.ini.displayname=Test API 36\n",
        )
        .unwrap();
        let info = read_avd(&home, "Test_API_36");
        assert_eq!(info.api_level, Some(36));
        assert_eq!(info.target.as_deref(), Some("android-36.1"));
        assert_eq!(info.lcd, Some((1080, 2400)));
        assert_eq!(info.display_name.as_deref(), Some("Test API 36"));
        let missing = read_avd(&home, "Nope");
        assert_eq!(missing.api_level, None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn launch_records_round_trip() {
        let dir = std::env::temp_dir().join(format!("socode-avd-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let record = LaunchRecord {
            pid: std::process::id(),
            avd: "X".into(),
            app_pid: u32::MAX - 1,
            started_at: 1,
        };
        write_record(&dir, &record);
        assert_eq!(orphaned_records(&dir), vec![record]);
        remove_record(&dir, "X");
        assert!(orphaned_records(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
