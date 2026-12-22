//! Screen recordings (L2 in task.md, round 2): one per device at a time,
//! written into the project (`<worktree>/.socode/recordings/`), stopped by
//! the tool, the tab, or when the device's session stops (detach, shut
//! down, quit).
//!
//! The platform part is an [`ActiveRecording`]: iOS runs `xcrun simctl io
//! <udid> recordVideo` and stops it with SIGINT, which finalizes the file;
//! Android runs `adb shell screenrecord` in segments of at most three
//! minutes (its own limit), pulls each into the project and deletes it on
//! the device. [`Recordings`] keeps the running ones per device.

use crate::contract::RecordingState;
use crate::error::{EmulatorError, ErrorCode};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where recordings go, inside the project.
pub const FOLDER: &str = ".socode/recordings";
/// Android's `screenrecord` stops by itself after this (its maximum).
pub const ANDROID_SEGMENT: Duration = Duration::from_secs(180);
/// A stop waits this long for the file to be finalized.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(20);

/// A recording the platform runs.
pub trait ActiveRecording: Send {
    /// Files written so far (Android segments), the first one included.
    fn segments(&self) -> u32 {
        1
    }
    /// Stops and finalizes; answers every file written.
    fn stop(self: Box<Self>) -> Result<Vec<PathBuf>, EmulatorError>;
}

struct Entry {
    path: PathBuf,
    started: Instant,
    active: Box<dyn ActiveRecording>,
}

/// What a stop answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoppedRecording {
    /// The first file.
    pub path: PathBuf,
    /// Every file, in order (Android writes one per 3 minutes).
    pub paths: Vec<PathBuf>,
    pub duration_s: u64,
}

/// The running recordings, by device id.
#[derive(Default)]
pub struct Recordings {
    active: Mutex<HashMap<String, Entry>>,
}

impl Recordings {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts recording `device` into `path` with `start`, unless it already
    /// records. The folder is made first (with a `.gitignore`, so a project
    /// under git does not pick the movies up).
    pub fn start(
        &self,
        device: &str,
        path: &Path,
        start: impl FnOnce(&Path) -> Result<Box<dyn ActiveRecording>, EmulatorError>,
    ) -> Result<RecordingState, EmulatorError> {
        if let Some(entry) = self.lock().get(device) {
            return Err(EmulatorError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "The device is already recording into {}; stop that recording first.",
                    entry.path.display()
                ),
            ));
        }
        prepare_folder(path)?;
        let active = start(path)?;
        let mut map = self.lock();
        if map.contains_key(device) {
            drop(map);
            let _ = active.stop();
            return Err(EmulatorError::new(
                ErrorCode::InvalidArgument,
                "The device started another recording meanwhile.",
            ));
        }
        map.insert(
            device.to_string(),
            Entry {
                path: path.to_path_buf(),
                started: Instant::now(),
                active,
            },
        );
        Ok(RecordingState {
            path: path.to_path_buf(),
            elapsed: Duration::ZERO,
            segments: 1,
        })
    }

    /// The recording of `device`, if any.
    pub fn state(&self, device: &str) -> Option<RecordingState> {
        self.lock().get(device).map(|entry| RecordingState {
            path: entry.path.clone(),
            elapsed: entry.started.elapsed(),
            segments: entry.active.segments(),
        })
    }

    /// Stops `device`'s recording and answers its files.
    pub fn stop(&self, device: &str) -> Result<StoppedRecording, EmulatorError> {
        let entry = self.lock().remove(device).ok_or_else(|| {
            EmulatorError::new(ErrorCode::NotReady, "The device is not recording.")
        })?;
        let duration_s = entry.started.elapsed().as_secs();
        let paths = entry.active.stop()?;
        Ok(StoppedRecording {
            path: paths.first().cloned().unwrap_or(entry.path),
            paths,
            duration_s,
        })
    }

    /// Stops `device`'s recording if one runs (a session ending); errors go
    /// to the log.
    pub fn stop_quietly(&self, device: &str) {
        if self.lock().contains_key(device) {
            if let Err(error) = self.stop(device) {
                eprintln!("emulator: stopping the recording of {device} failed: {error}");
            }
        }
    }
}

/// Makes the recording's folder, with a `.gitignore` that ignores
/// everything in it.
fn prepare_folder(path: &Path) -> Result<(), EmulatorError> {
    let Some(folder) = path.parent() else {
        return Err(EmulatorError::invalid_argument(
            "A recording needs a folder to go into.",
        ));
    };
    std::fs::create_dir_all(folder).map_err(|e| {
        EmulatorError::new(
            ErrorCode::CommandFailed,
            format!("Could not make {}: {e}.", folder.display()),
        )
    })?;
    let ignore = folder.join(".gitignore");
    if !ignore.exists() {
        let _ = std::fs::write(&ignore, "*\n");
    }
    Ok(())
}

/// `<worktree>/.socode/recordings/<device>-<stamp>.mp4`, where `stamp` is
/// `YYYYMMDD-HHMMSS` (UTC) and `device` the device's name made safe for a
/// file name.
pub fn recording_path(worktree: &Path, device_name: &str, rfc3339: &str) -> PathBuf {
    let stamp: String = rfc3339
        .chars()
        .filter(char::is_ascii_digit)
        .take(14)
        .collect();
    let stamp = if stamp.len() == 14 {
        format!("{}-{}", &stamp[..8], &stamp[8..])
    } else {
        stamp
    };
    worktree
        .join(FOLDER)
        .join(format!("{}-{stamp}.mp4", file_safe(device_name)))
}

/// A name for a file: letters, digits, `-` and `_`; anything else becomes
/// `-`, runs of them one; never empty.
pub fn file_safe(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "device".to_string()
    } else {
        out
    }
}

/// The file of segment `index` (1-based): the path itself for the first,
/// `<stem>-<index>.mp4` after.
pub fn segment_path(path: &Path, index: u32) -> PathBuf {
    if index <= 1 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("{stem}-{index}.mp4"))
}

/// Whether `path` lies inside `folder` (both made absolute and, where they
/// exist, canonical; no `..` escapes).
pub fn is_inside(path: &Path, folder: &Path) -> bool {
    let canonical = |p: &Path| -> Option<PathBuf> {
        if let Ok(real) = std::fs::canonicalize(p) {
            return Some(real);
        }
        // A file not made yet: its parent must exist.
        let parent = std::fs::canonicalize(p.parent()?).ok()?;
        Some(parent.join(p.file_name()?))
    };
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    match (canonical(path), canonical(folder)) {
        (Some(path), Some(folder)) => path.starts_with(&folder) && path != folder,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Command lines

/// `xcrun simctl io <udid> recordVideo --codec=h264 --force <file>`'s
/// arguments after `xcrun`.
pub fn simctl_record_args(udid: &str, path: &Path) -> Vec<String> {
    vec![
        "simctl".into(),
        "io".into(),
        udid.into(),
        "recordVideo".into(),
        "--codec=h264".into(),
        "--force".into(),
        path.to_string_lossy().into_owned(),
    ]
}

/// Where segment `index` is written on an Android device.
pub fn android_remote_path(token: &str, index: u32) -> String {
    format!("/sdcard/socode-recording-{token}-{index}.mp4")
}

/// The `adb shell` line that records one segment.
pub fn screenrecord_line(remote: &str) -> String {
    format!(
        "screenrecord --time-limit {} {remote}",
        ANDROID_SEGMENT.as_secs()
    )
}

/// The `adb shell` line that stops the segment writing `remote`: SIGINT
/// makes `screenrecord` finish the file.
pub fn screenrecord_stop_line(remote: &str) -> String {
    format!("pkill -INT -f {remote}")
}

/// L3: `xcrun simctl spawn <udid> log stream --style compact`, keeping one
/// process's lines with `pid`; arguments after the `xcrun` path.
pub fn ios_log_stream_args(udid: &str, pid: Option<u32>) -> Vec<String> {
    let mut args: Vec<String> = [
        "simctl", "spawn", udid, "log", "stream", "--style", "compact",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    if let Some(pid) = pid {
        args.push("--predicate".into());
        args.push(format!("processIdentifier == {pid}"));
    }
    args
}

/// L3: `adb -s <serial> logcat -v threadtime`, keeping one process's lines
/// with `pid`; arguments after the `adb` path.
pub fn android_log_stream_args(serial: &str, pid: Option<u32>) -> Vec<String> {
    let mut args: Vec<String> = ["-s", serial, "logcat", "-v", "threadtime"]
        .into_iter()
        .map(String::from)
        .collect();
    if let Some(pid) = pid {
        args.push(format!("--pid={pid}"));
    }
    args
}

/// A command line a shell runs as written: each word single-quoted when it
/// needs it.
pub fn shell_line(argv: &[String]) -> String {
    argv.iter()
        .map(|word| {
            let plain = !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
            if plain {
                word.clone()
            } else {
                format!("'{}'", word.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// iOS: simctl io recordVideo

/// A running `simctl io recordVideo`.
#[cfg(unix)]
pub struct SimctlRecording {
    child: std::process::Child,
    path: PathBuf,
}

#[cfg(unix)]
impl SimctlRecording {
    /// Starts recording; fails when simctl ends within the first second
    /// (no booted device, a folder it cannot write).
    pub fn start(xcrun: &Path, udid: &str, path: &Path) -> Result<Self, EmulatorError> {
        use std::process::{Command, Stdio};
        let mut child = Command::new(xcrun)
            .args(simctl_record_args(udid, path))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                EmulatorError::new(
                    ErrorCode::CommandFailed,
                    format!("Could not start simctl recordVideo: {e}."),
                )
            })?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                let mut text = String::new();
                if let Some(mut err) = child.stderr.take() {
                    use std::io::Read;
                    let _ = err.read_to_string(&mut text);
                }
                return Err(EmulatorError::new(
                    ErrorCode::CommandFailed,
                    format!(
                        "simctl recordVideo ended at once ({status}): {}",
                        text.trim()
                    ),
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Drain what it prints, so it never blocks on a full pipe.
        if let Some(err) = child.stderr.take() {
            let _ = std::thread::Builder::new()
                .name("socode-record-stderr".into())
                .spawn(move || {
                    use std::io::Read;
                    let mut err = err;
                    let mut sink = [0u8; 4096];
                    while matches!(err.read(&mut sink), Ok(n) if n > 0) {}
                });
        }
        Ok(SimctlRecording {
            child,
            path: path.to_path_buf(),
        })
    }
}

#[cfg(unix)]
impl ActiveRecording for SimctlRecording {
    fn stop(mut self: Box<Self>) -> Result<Vec<PathBuf>, EmulatorError> {
        // SAFETY: signalling our own child.
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGINT);
        }
        let deadline = Instant::now() + STOP_TIMEOUT;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    return Err(EmulatorError::new(
                        ErrorCode::Timeout,
                        "simctl did not finish the recording in time.",
                    ));
                }
            }
        }
        finished_file(&self.path).map(|path| vec![path])
    }
}

/// The written file, or why there is none.
fn finished_file(path: &Path) -> Result<PathBuf, EmulatorError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > 0 => Ok(path.to_path_buf()),
        _ => Err(EmulatorError::new(
            ErrorCode::CommandFailed,
            format!("The recording wrote no file at {}.", path.display()),
        )),
    }
}

// ---------------------------------------------------------------------------
// Android: adb shell screenrecord, in segments

/// How a segmented recording reaches the device; the real one runs adb,
/// tests give their own.
pub trait SegmentRunner: Send + Sync + 'static {
    /// Starts recording one segment into `remote`; the handle ends when the
    /// segment ends (its time limit or a stop).
    fn start(&self, remote: &str) -> Result<Box<dyn SegmentHandle>, EmulatorError>;
    /// Asks the segment writing `remote` to finish its file now.
    fn interrupt(&self, remote: &str);
    /// Copies `remote` to `local`, then deletes it on the device.
    fn pull(&self, remote: &str, local: &Path) -> Result<(), EmulatorError>;
}

/// One running segment.
pub trait SegmentHandle: Send {
    /// Whether it ended (by itself or after an interrupt).
    fn finished(&mut self) -> bool;
    /// Ends it the hard way (after an interrupt that was not heard).
    fn kill(&mut self);
}

struct SegmentShared {
    stop: bool,
    segments: u32,
    error: Option<EmulatorError>,
}

/// A recording made of `screenrecord` segments, chained by a thread of its
/// own; each finished segment is pulled into the project at the end.
pub struct SegmentedRecording {
    shared: std::sync::Arc<(Mutex<SegmentShared>, std::sync::Condvar)>,
    thread: Option<std::thread::JoinHandle<Vec<(String, PathBuf)>>>,
    runner: std::sync::Arc<dyn SegmentRunner>,
}

impl SegmentedRecording {
    /// Starts the first segment at once (its error is the caller's) and
    /// chains the next ones while no stop came.
    pub fn start(
        runner: std::sync::Arc<dyn SegmentRunner>,
        token: &str,
        path: &Path,
    ) -> Result<Self, EmulatorError> {
        let first_remote = android_remote_path(token, 1);
        let first = runner.start(&first_remote)?;
        let shared = std::sync::Arc::new((
            Mutex::new(SegmentShared {
                stop: false,
                segments: 1,
                error: None,
            }),
            std::sync::Condvar::new(),
        ));
        let thread = {
            let shared = shared.clone();
            let runner = runner.clone();
            let token = token.to_string();
            let path = path.to_path_buf();
            std::thread::Builder::new()
                .name("socode-screenrecord".into())
                .spawn(move || chain_segments(&*runner, &shared, &token, &path, first))
                .map_err(|e| {
                    EmulatorError::new(ErrorCode::CommandFailed, format!("No thread: {e}."))
                })?
        };
        Ok(SegmentedRecording {
            shared,
            thread: Some(thread),
            runner,
        })
    }
}

fn chain_segments(
    runner: &dyn SegmentRunner,
    shared: &(Mutex<SegmentShared>, std::sync::Condvar),
    token: &str,
    path: &Path,
    first: Box<dyn SegmentHandle>,
) -> Vec<(String, PathBuf)> {
    let (state, changed) = shared;
    let mut done = Vec::new();
    let mut index = 1;
    let mut handle = first;
    loop {
        let remote = android_remote_path(token, index);
        // Wait for the segment to end or a stop.
        let mut stopping = false;
        loop {
            if handle.finished() {
                break;
            }
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.stop && !stopping {
                drop(guard);
                stopping = true;
                runner.interrupt(&remote);
                let deadline = Instant::now() + STOP_TIMEOUT;
                while !handle.finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if !handle.finished() {
                    handle.kill();
                }
                break;
            }
            let _ = changed
                .wait_timeout(guard, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
        }
        done.push((remote, segment_path(path, index)));
        let stop = state.lock().unwrap_or_else(|e| e.into_inner()).stop;
        if stop || stopping {
            return done;
        }
        index += 1;
        match runner.start(&android_remote_path(token, index)) {
            Ok(next) => {
                state.lock().unwrap_or_else(|e| e.into_inner()).segments = index;
                handle = next;
            }
            Err(error) => {
                state.lock().unwrap_or_else(|e| e.into_inner()).error = Some(error);
                return done;
            }
        }
    }
}

impl ActiveRecording for SegmentedRecording {
    fn segments(&self) -> u32 {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .segments
    }

    fn stop(mut self: Box<Self>) -> Result<Vec<PathBuf>, EmulatorError> {
        {
            let (state, changed) = &*self.shared;
            state.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
            changed.notify_all();
        }
        let segments = self
            .thread
            .take()
            .and_then(|t| t.join().ok())
            .unwrap_or_default();
        let mut paths = Vec::new();
        let mut first_error = None;
        for (remote, local) in segments {
            match self
                .runner
                .pull(&remote, &local)
                .and_then(|_| finished_file(&local))
            {
                Ok(path) => paths.push(path),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        let chain_error = self
            .shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .take();
        if paths.is_empty() {
            return Err(first_error.or(chain_error).unwrap_or_else(|| {
                EmulatorError::new(ErrorCode::CommandFailed, "The recording wrote no file.")
            }));
        }
        if let Some(error) = chain_error {
            eprintln!("emulator: a recording segment did not start: {error}");
        }
        Ok(paths)
    }
}

/// [`SegmentRunner`] over adb.
pub struct AdbSegments {
    pub adb: PathBuf,
    pub serial: String,
}

struct AdbSegment(std::process::Child);

impl SegmentHandle for AdbSegment {
    fn finished(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }

    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl AdbSegments {
    fn adb(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.adb);
        command.args(["-s", &self.serial]);
        command
    }

    fn shell(
        &self,
        line: &str,
        timeout: Duration,
    ) -> Result<crate::command::Output, EmulatorError> {
        let mut command = self.adb();
        command.args(["shell", line]);
        crate::command::run_command(command, timeout, 64 * 1024)
    }
}

impl SegmentRunner for AdbSegments {
    fn start(&self, remote: &str) -> Result<Box<dyn SegmentHandle>, EmulatorError> {
        use std::process::Stdio;
        let mut command = self.adb();
        command
            .args(["shell", &screenrecord_line(remote)])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| {
            EmulatorError::new(
                ErrorCode::CommandFailed,
                format!("Could not start adb screenrecord: {e}."),
            )
        })?;
        // screenrecord fails at once on a device that cannot record.
        let deadline = Instant::now() + Duration::from_millis(700);
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                let mut text = String::new();
                if let Some(mut err) = child.stderr.take() {
                    use std::io::Read;
                    let _ = err.read_to_string(&mut text);
                }
                return Err(EmulatorError::new(
                    ErrorCode::CommandFailed,
                    format!("screenrecord ended at once ({status}): {}", text.trim()),
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(err) = child.stderr.take() {
            let _ = std::thread::Builder::new()
                .name("socode-screenrecord-stderr".into())
                .spawn(move || {
                    use std::io::Read;
                    let mut err = err;
                    let mut sink = [0u8; 4096];
                    while matches!(err.read(&mut sink), Ok(n) if n > 0) {}
                });
        }
        Ok(Box::new(AdbSegment(child)))
    }

    fn interrupt(&self, remote: &str) {
        let _ = self.shell(&screenrecord_stop_line(remote), Duration::from_secs(10));
    }

    fn pull(&self, remote: &str, local: &Path) -> Result<(), EmulatorError> {
        // screenrecord writes the file's index last; give it a moment.
        std::thread::sleep(Duration::from_millis(300));
        let mut command = self.adb();
        command.args(["pull", remote, &local.to_string_lossy()]);
        let output = crate::command::run_command(command, Duration::from_secs(120), 64 * 1024)?;
        let _ = self.shell(&format!("rm -f {remote}"), Duration::from_secs(10));
        if output.success() {
            Ok(())
        } else {
            Err(output.failure("adb pull"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;

    #[test]
    fn recording_paths_are_named_by_device_and_time() {
        let path = recording_path(
            Path::new("/work/app"),
            "iPhone 17 Pro (iOS 27.0)",
            "2026-12-20T15:30:12Z",
        );
        assert_eq!(
            path,
            Path::new("/work/app/.socode/recordings/iPhone-17-Pro-iOS-27-0-20261220-153012.mp4")
        );
        assert_eq!(file_safe("  //  "), "device");
        assert_eq!(file_safe("emulator-5554"), "emulator-5554");
        assert_eq!(segment_path(&path, 1), path);
        assert_eq!(
            segment_path(Path::new("/a/b/x-1.mp4"), 3),
            Path::new("/a/b/x-1-3.mp4")
        );
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            simctl_record_args("UDID", Path::new("/p/a b.mp4")),
            [
                "simctl",
                "io",
                "UDID",
                "recordVideo",
                "--codec=h264",
                "--force",
                "/p/a b.mp4"
            ]
        );
        let remote = android_remote_path("abc", 2);
        assert_eq!(remote, "/sdcard/socode-recording-abc-2.mp4");
        assert_eq!(
            screenrecord_line(&remote),
            "screenrecord --time-limit 180 /sdcard/socode-recording-abc-2.mp4"
        );
        assert_eq!(
            screenrecord_stop_line(&remote),
            "pkill -INT -f /sdcard/socode-recording-abc-2.mp4"
        );
        assert_eq!(
            ios_log_stream_args("U", None),
            ["simctl", "spawn", "U", "log", "stream", "--style", "compact"]
        );
        assert_eq!(
            ios_log_stream_args("U", Some(42)).last().unwrap(),
            "processIdentifier == 42"
        );
        assert_eq!(
            android_log_stream_args("emulator-5554", Some(7)),
            [
                "-s",
                "emulator-5554",
                "logcat",
                "-v",
                "threadtime",
                "--pid=7"
            ]
        );
        let line = shell_line(&[
            "/usr/bin/xcrun".into(),
            "--predicate".into(),
            "processIdentifier == 42".into(),
            "it's".into(),
        ]);
        assert_eq!(
            line,
            "/usr/bin/xcrun --predicate 'processIdentifier == 42' 'it'\\''s'"
        );
    }

    #[test]
    fn paths_must_stay_inside_the_folder() {
        let dir = std::env::temp_dir().join(format!("socode-rec-inside-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert!(is_inside(&dir.join("sub/a.png"), &dir));
        assert!(is_inside(&dir.join("new.png"), &dir));
        assert!(!is_inside(&dir.join("../x.png"), &dir));
        assert!(!is_inside(Path::new("relative.png"), &dir));
        assert!(!is_inside(Path::new("/etc/hosts"), &dir));
        assert!(!is_inside(&dir, &dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    struct Fake {
        stopped: Arc<AtomicBool>,
        file: PathBuf,
    }

    impl ActiveRecording for Fake {
        fn stop(self: Box<Self>) -> Result<Vec<PathBuf>, EmulatorError> {
            self.stopped.store(true, Ordering::SeqCst);
            Ok(vec![self.file.clone()])
        }
    }

    #[test]
    fn one_recording_per_device_and_its_folder_ignores_itself() {
        let dir = std::env::temp_dir().join(format!("socode-rec-reg-{}", std::process::id()));
        let path = dir.join(FOLDER).join("a.mp4");
        let recordings = Recordings::default();
        let stopped = Arc::new(AtomicBool::new(false));
        let make = |stopped: Arc<AtomicBool>| {
            let file = path.clone();
            move |_: &Path| -> Result<Box<dyn ActiveRecording>, EmulatorError> {
                Ok(Box::new(Fake { stopped, file }))
            }
        };
        let state = recordings.start("d", &path, make(stopped.clone())).unwrap();
        assert_eq!(state.path, path);
        assert_eq!(
            std::fs::read_to_string(dir.join(FOLDER).join(".gitignore")).unwrap(),
            "*\n"
        );
        assert!(recordings.state("d").is_some());
        let again = recordings.start("d", &path, make(Arc::default()));
        assert_eq!(again.unwrap_err().code, ErrorCode::InvalidArgument);
        let done = recordings.stop("d").unwrap();
        assert!(stopped.load(Ordering::SeqCst));
        assert_eq!(done.paths, vec![path.clone()]);
        assert!(recordings.state("d").is_none());
        assert_eq!(recordings.stop("d").unwrap_err().code, ErrorCode::NotReady);
        recordings.stop_quietly("d");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Segments that end after `limit` polls, or when interrupted.
    struct FakeRunner {
        started: Mutex<Vec<String>>,
        interrupted: Mutex<Vec<String>>,
        limit: u32,
        live: Arc<AtomicU32>,
    }

    struct FakeSegment {
        polls: u32,
        limit: u32,
        interrupted: Arc<AtomicBool>,
    }

    impl SegmentHandle for FakeSegment {
        fn finished(&mut self) -> bool {
            self.polls += 1;
            self.interrupted.load(Ordering::SeqCst) || self.polls > self.limit
        }
        fn kill(&mut self) {}
    }

    static INTERRUPT: AtomicBool = AtomicBool::new(false);

    impl SegmentRunner for FakeRunner {
        fn start(&self, remote: &str) -> Result<Box<dyn SegmentHandle>, EmulatorError> {
            self.started.lock().unwrap().push(remote.to_string());
            self.live.fetch_add(1, Ordering::SeqCst);
            let interrupted = Arc::new(AtomicBool::new(false));
            let flag = interrupted.clone();
            std::thread::spawn(move || {
                while !INTERRUPT.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                flag.store(true, Ordering::SeqCst);
            });
            Ok(Box::new(FakeSegment {
                polls: 0,
                limit: self.limit,
                interrupted,
            }))
        }
        fn interrupt(&self, remote: &str) {
            self.interrupted.lock().unwrap().push(remote.to_string());
            INTERRUPT.store(true, Ordering::SeqCst);
        }
        fn pull(&self, _remote: &str, local: &Path) -> Result<(), EmulatorError> {
            std::fs::write(local, b"mp4")
                .map_err(|e| EmulatorError::invalid_argument(e.to_string()))
        }
    }

    #[test]
    fn android_segments_chain_until_stopped_and_are_pulled_in_order() {
        let dir = std::env::temp_dir().join(format!("socode-rec-seg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rec.mp4");
        let runner = Arc::new(FakeRunner {
            started: Mutex::default(),
            interrupted: Mutex::default(),
            // Each segment ends by itself after about 3 polls (300 ms).
            limit: 3,
            live: Arc::default(),
        });
        let recording = Box::new(SegmentedRecording::start(runner.clone(), "t", &path).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while recording.segments() < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(recording.segments() >= 3);
        let paths = recording.stop().unwrap();
        assert!(paths.len() >= 3);
        assert_eq!(paths[0], path);
        assert_eq!(paths[1], dir.join("rec-2.mp4"));
        let started = runner.started.lock().unwrap().clone();
        assert_eq!(started[0], "/sdcard/socode-recording-t-1.mp4");
        assert_eq!(started.len(), paths.len());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
