//! Pidfiles of the iOS helpers SOCode started (A8):
//! `<data dir>/emulator/helpers/<udid>.json` = `{pid, app_pid, started_at}`.
//!
//! The helper exits by itself when the app dies (it watches its parent), so
//! a leftover is rare; at startup the hub still stops any listed helper
//! whose app is gone, but only when the process with that pid is our helper
//! (its executable, read with `proc_pidpath`) for that UDID (its command
//! line), since pids are reused.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The helper binary's name, which a leftover's command line must contain.
pub const HELPER_NAME: &str = "socode-sim-helper";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperPidfile {
    pub pid: u32,
    pub app_pid: u32,
    /// RFC 3339.
    pub started_at: String,
}

/// `<data dir>/emulator/helpers`.
pub fn helpers_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("emulator").join("helpers")
}

/// A UDID or serial as a file name: anything but letters, digits, `-`, `_`
/// and `.` becomes `_`.
fn file_name(device: &str) -> String {
    let safe: String = device
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{}.json", safe.trim_start_matches('.'))
}

/// Records that `pid` is the helper of `device`, started by this app.
pub fn write(dir: &Path, device: &str, pid: u32, started_at: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let record = HelperPidfile {
        pid,
        app_pid: std::process::id(),
        started_at: started_at.to_string(),
    };
    let json = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
    let path = dir.join(file_name(device));
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, json)?;
    std::fs::rename(temporary, path)
}

/// Forgets `device`'s helper (it was stopped).
pub fn remove(dir: &Path, device: &str) {
    let _ = std::fs::remove_file(dir.join(file_name(device)));
}

/// What the sweep needs from the system; tests give their own.
pub trait Processes {
    /// Whether a process with this pid exists.
    fn alive(&self, pid: u32) -> bool;
    /// Its command line, if it can be read.
    fn command(&self, pid: u32) -> Option<String>;
    /// The file name of its executable (`proc_pidpath`), if it can be read;
    /// unlike the command line, a process cannot fake it.
    fn executable(&self, pid: u32) -> Option<String> {
        let _ = pid;
        None
    }
    /// Sends SIGTERM.
    fn terminate(&self, pid: u32);
}

/// The running system.
pub struct System;

impl Processes for System {
    fn alive(&self, pid: u32) -> bool {
        if pid == 0 || pid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: signal 0 only checks that the process exists.
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn command(&self, pid: u32) -> Option<String> {
        let output = std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|command| !command.is_empty())
    }

    #[cfg(target_os = "macos")]
    fn executable(&self, pid: u32) -> Option<String> {
        crate::command::executable_name(pid)
    }

    fn terminate(&self, pid: u32) {
        if pid == 0 || pid > i32::MAX as u32 {
            return;
        }
        // SAFETY: a plain SIGTERM to a pid checked to be our helper.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// Stops helpers left by an app run that is gone, and removes their
/// pidfiles. Pidfiles of a live app (another SOCode running on the same
/// data) are left alone. Returns the pids stopped.
pub fn sweep(dir: &Path, processes: &dyn Processes) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut stopped = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(device) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".json"))
            .map(str::to_string)
        else {
            if path.extension().is_some_and(|e| e == "tmp") {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        };
        let record = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<HelperPidfile>(&bytes).ok());
        let Some(record) = record else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        // This run's own helpers, and those of another SOCode still running.
        if record.app_pid == std::process::id() || processes.alive(record.app_pid) {
            continue;
        }
        // The executable's own path when it can be read, else the command
        // line, must be our helper; the command line names the device.
        let ours = processes.alive(record.pid)
            && processes.command(record.pid).is_some_and(|command| {
                command.contains(&device)
                    && match processes.executable(record.pid) {
                        Some(name) => name == HELPER_NAME,
                        None => command.contains(HELPER_NAME),
                    }
            });
        if ours {
            processes.terminate(record.pid);
            stopped.push(record.pid);
        }
        let _ = std::fs::remove_file(&path);
    }
    stopped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct FakeProcesses {
        alive: Vec<u32>,
        commands: HashMap<u32, String>,
        executables: HashMap<u32, String>,
        terminated: RefCell<Vec<u32>>,
    }

    impl Processes for FakeProcesses {
        fn alive(&self, pid: u32) -> bool {
            self.alive.contains(&pid)
        }
        fn command(&self, pid: u32) -> Option<String> {
            self.commands.get(&pid).cloned()
        }
        fn executable(&self, pid: u32) -> Option<String> {
            self.executables.get(&pid).cloned()
        }
        fn terminate(&self, pid: u32) {
            self.terminated.borrow_mut().push(pid);
        }
    }

    fn put(dir: &Path, device: &str, pid: u32, app_pid: u32) {
        std::fs::create_dir_all(dir).unwrap();
        let record = HelperPidfile {
            pid,
            app_pid,
            started_at: "2026-12-19T00:00:00Z".into(),
        };
        std::fs::write(
            dir.join(file_name(device)),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn the_sweep_stops_only_our_helpers_of_dead_apps() {
        let root =
            std::env::temp_dir().join(format!("socode-emulator-pidfiles-{}", std::process::id()));
        let dir = helpers_dir(&root);
        let _ = std::fs::remove_dir_all(&root);
        let udid = "FA4E0000-0000-4000-8000-000000000001";
        // A dead app's helper, still running: stopped.
        put(&dir, udid, 500, 90);
        // A dead app's pid now taken by something else: left alone.
        put(&dir, "OTHER-UDID", 501, 91);
        // A live app's helper: kept, pidfile too.
        put(&dir, "LIVE-UDID", 502, 92);
        std::fs::write(dir.join("broken.json"), b"{").unwrap();
        let processes = FakeProcesses {
            alive: vec![500, 501, 502, 92],
            commands: HashMap::from([
                (
                    500,
                    format!("/Apps/SOCode.app/Contents/MacOS/{HELPER_NAME} serve {udid}"),
                ),
                (501, "/usr/bin/vim notes.txt".to_string()),
                (502, format!("{HELPER_NAME} serve LIVE-UDID")),
            ]),
            executables: HashMap::new(),
            terminated: RefCell::new(Vec::new()),
        };
        assert_eq!(sweep(&dir, &processes), vec![500]);
        assert_eq!(*processes.terminated.borrow(), vec![500]);
        let left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["LIVE-UDID.json".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_executable_wins_over_a_command_line_that_names_the_helper() {
        let root =
            std::env::temp_dir().join(format!("socode-emulator-pidfiles-x-{}", std::process::id()));
        let dir = helpers_dir(&root);
        let _ = std::fs::remove_dir_all(&root);
        let udid = "FA4E0000-0000-4000-8000-000000000002";
        put(&dir, udid, 600, 93);
        put(&dir, "REAL-UDID", 601, 94);
        let processes = FakeProcesses {
            alive: vec![600, 601],
            commands: HashMap::from([
                (600, format!("/bin/sh -c 'sleep 9; {HELPER_NAME} {udid}'")),
                (601, format!("{HELPER_NAME} serve --udid REAL-UDID")),
            ]),
            executables: HashMap::from([(600, "sh".to_string()), (601, HELPER_NAME.to_string())]),
            terminated: RefCell::new(Vec::new()),
        };
        assert_eq!(sweep(&dir, &processes), vec![601]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn written_pidfiles_name_this_app_and_are_removed() {
        let root =
            std::env::temp_dir().join(format!("socode-emulator-pidfiles-w-{}", std::process::id()));
        let dir = helpers_dir(&root);
        write(&dir, "../A B", 42, "t").unwrap();
        let path = dir.join("_A_B.json");
        let record: HelperPidfile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(record.pid, 42);
        assert_eq!(record.app_pid, std::process::id());
        // This app's own pidfiles are never swept.
        assert!(sweep(&dir, &System).is_empty());
        assert!(path.exists());
        remove(&dir, "../A B");
        assert!(!path.exists());
        assert!(System.alive(std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
