//! Running a tool (`adb`, `emulator`, `xcrun simctl`, the helper's `probe`)
//! with a time limit and an output cap, shared by both platforms.

use crate::error::{EmulatorError, ErrorCode};
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The default output cap of a command, per stream.
pub const DEFAULT_OUTPUT_CAP: usize = 16 << 20;
/// How much output an `emulator_command_failed` error carries.
pub const ERROR_TAIL: usize = 4 << 10;

/// What a finished command printed. A nonzero exit is data for the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// The exit code; `None` when a signal ended the process.
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Output went past the cap and the rest was dropped.
    pub truncated: bool,
}

impl Output {
    pub fn success(&self) -> bool {
        self.status == Some(0)
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// stdout then stderr, as one text.
    pub fn text(&self) -> String {
        let mut text = self.stdout_text();
        let err = self.stderr_text();
        if !err.trim().is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&err);
        }
        text
    }

    /// The `emulator_command_failed` error for this output, with the last
    /// 4 KiB of what it printed.
    pub fn failure(&self, what: &str) -> EmulatorError {
        let text = self.text();
        let tail = tail_chars(text.trim(), ERROR_TAIL);
        let status = match self.status {
            Some(code) => format!("exit status {code}"),
            None => "a signal".to_string(),
        };
        let message = if tail.is_empty() {
            format!("{what} failed ({status}).")
        } else {
            format!("{what} failed ({status}): {tail}")
        };
        EmulatorError::new(ErrorCode::CommandFailed, message)
    }
}

/// The last `max` bytes of `text`, cut at a character boundary.
pub fn tail_chars(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Collects a pipe into a buffer of at most `cap` bytes, draining the rest.
fn collect(mut pipe: impl Read, cap: usize, sink: Arc<Mutex<(Vec<u8>, bool)>>) {
    let mut chunk = [0u8; 16 << 10];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
                let room = cap.saturating_sub(sink.0.len());
                if n > room {
                    sink.1 = true;
                }
                let keep = n.min(room);
                sink.0.extend_from_slice(&chunk[..keep]);
            }
        }
    }
}

/// Runs `program args…` with stdin closed, kills it after `timeout`
/// (`emulator_timeout`), and keeps at most `cap` bytes of each stream. A
/// program that cannot start answers `emulator_setup_missing`.
pub fn run<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    timeout: Duration,
    cap: usize,
) -> Result<Output, EmulatorError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    run_command(cmd, timeout, cap)
}

/// [`run`] for a prepared command (its stdio is replaced).
pub fn run_command(
    mut cmd: Command,
    timeout: Duration,
    cap: usize,
) -> Result<Output, EmulatorError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.spawn().map_err(|err| {
        let code = if err.kind() == std::io::ErrorKind::NotFound {
            ErrorCode::SetupMissing
        } else {
            ErrorCode::CommandFailed
        };
        EmulatorError::new(code, format!("Could not run {program}: {err}."))
    })?;
    let out = Arc::new(Mutex::new((Vec::new(), false)));
    let err = Arc::new(Mutex::new((Vec::new(), false)));
    let readers = [
        child.stdout.take().map(|pipe| {
            let sink = out.clone();
            std::thread::spawn(move || collect(pipe, cap, sink))
        }),
        child.stderr.take().map(|pipe| {
            let sink = err.clone();
            std::thread::spawn(move || collect(pipe, cap, sink))
        }),
    ];
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(EmulatorError::new(
                    ErrorCode::CommandFailed,
                    format!("Waiting for {program} failed: {e}."),
                ));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(EmulatorError::new(
                ErrorCode::Timeout,
                format!(
                    "{program} did not finish within {} s.",
                    timeout.as_secs_f32().ceil() as u64
                ),
            ));
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    // A grandchild may hold the pipes open (an `adb` that starts its server);
    // read what arrived and leave the readers behind after a short wait.
    for reader in readers.into_iter().flatten() {
        let start = Instant::now();
        while !reader.is_finished() && start.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(2));
        }
        if reader.is_finished() {
            let _ = reader.join();
        }
    }
    let (stdout, out_cut) = std::mem::take(&mut *out.lock().unwrap_or_else(|e| e.into_inner()));
    let (stderr, err_cut) = std::mem::take(&mut *err.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(Output {
        status: status.code(),
        stdout,
        stderr,
        truncated: out_cut || err_cut,
    })
}

/// The file name of `pid`'s executable (`proc_pidpath`).
#[cfg(target_os = "macos")]
pub fn executable_name(pid: u32) -> Option<String> {
    let mut buffer = vec![0u8; 4 * 1024];
    // SAFETY: a buffer of the size given.
    let len =
        unsafe { libc::proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if len <= 0 {
        return None;
    }
    let path = String::from_utf8_lossy(&buffer[..len as usize]).into_owned();
    Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn run_caps_output_and_times_out() {
        let out = run(
            Path::new("/bin/sh"),
            &["-c", "yes | head -c 5000; exit 3"],
            Duration::from_secs(60),
            1000,
        )
        .unwrap();
        assert_eq!(out.status, Some(3));
        assert_eq!(out.stdout.len(), 1000);
        assert!(out.truncated);
        let err = run(
            Path::new("/bin/sh"),
            &["-c", "sleep 5"],
            Duration::from_millis(100),
            1000,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Timeout);
        let err = run(
            Path::new("/nonexistent/adb"),
            &["version"],
            Duration::from_secs(60),
            10,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::SetupMissing);
    }

    #[test]
    fn failure_carries_the_tail() {
        let out = Output {
            status: Some(1),
            stdout: b"Performing Streamed Install\n".to_vec(),
            stderr: b"adb: failed to install: Failure [INSTALL_FAILED_OLDER_SDK]\n".to_vec(),
            truncated: false,
        };
        let err = out.failure("adb install");
        assert_eq!(err.code, ErrorCode::CommandFailed);
        assert!(err.message.contains("INSTALL_FAILED_OLDER_SDK"));
        assert!(err
            .message
            .starts_with("adb install failed (exit status 1)"));
        assert_eq!(tail_chars("aşb", 2), "b");
    }
}
