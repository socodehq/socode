//! The app's side of `socode-sim-helper`: spawning it, its control channel,
//! and the Mach receiver that feeds the session's [`FrameSource`].
//!
//! P3's iOS backend builds on this; P1's `sim_preview` example drives it.

use super::helper_ipc::{
    codes, read_frame, write_json, Command, Event, HelperMessage, Request, Response, WireError,
    PROTOCOL_VERSION,
};
use crate::contract::{Callbacks, FrameSource, Subscription};
use crate::error::{EmulatorError, ErrorCode};
use crate::mach::{rendezvous_name, Receiver, ReceiverStats, Rendezvous};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command as Process, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The helper's executable name.
pub const HELPER_NAME: &str = "socode-sim-helper";
/// stderr lines kept per session for error messages.
pub const STDERR_LINES: usize = 200;

/// Where the helper is: `SOCODE_SIM_HELPER`, else beside the running
/// executable (the app bundle's `Contents/MacOS`, where
/// `scripts/bundle-macos.sh` puts it, or Cargo's target directory, where
/// `scripts/build.sh` and `cargo build --bin socode-sim-helper` put it),
/// else up to five directories up (Cargo puts examples in
/// `target/<profile>/examples` and test binaries in `target/<profile>/deps`
/// or `target/<profile>/build/<crate>/<hash>/out`).
pub fn find_helper() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SOCODE_SIM_HELPER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(6)
        .map(|dir| dir.join(HELPER_NAME))
        .find(|p| p.is_file())
}

type Pending = Arc<Mutex<HashMap<u64, mpsc::Sender<Response>>>>;

/// A running helper for one simulator.
pub struct HelperProcess {
    pid: u32,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Pending,
    next_id: AtomicU64,
    frames: FrameSource,
    receiver: Option<Receiver>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    events: Callbacks<dyn Fn(&Event) + Send + Sync>,
    exited: Arc<AtomicBool>,
}

fn helper_failed(message: impl Into<String>) -> EmulatorError {
    EmulatorError::new(ErrorCode::HelperFailed, message)
}

/// A helper error code as an emulator error.
pub fn wire_error(error: WireError) -> EmulatorError {
    let code = match error.code.as_str() {
        codes::PRIVATE_API_UNAVAILABLE => ErrorCode::SetupMissing,
        codes::DEVICE_NOT_FOUND => ErrorCode::DeviceNotFound,
        codes::DEVICE_NOT_BOOTED => ErrorCode::NotReady,
        codes::UNSUPPORTED => ErrorCode::Unsupported,
        codes::AX_UNAVAILABLE => ErrorCode::NotReady,
        codes::BAD_REQUEST => ErrorCode::InvalidArgument,
        _ => ErrorCode::HelperFailed,
    };
    EmulatorError::new(code, error.to_string())
}

impl HelperProcess {
    /// Checks in a rendezvous name, starts `helper serve` for `udid`, and
    /// starts receiving its frames.
    pub fn spawn(helper: &Path, udid: &str) -> Result<Self, EmulatorError> {
        Self::spawn_with_frames(helper, udid, FrameSource::new())
    }

    /// [`spawn`](Self::spawn) into an existing frame source: a restarted
    /// helper (F5) keeps feeding the tab that already shows the session.
    pub fn spawn_with_frames(
        helper: &Path,
        udid: &str,
        frames: FrameSource,
    ) -> Result<Self, EmulatorError> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let name = rendezvous_name(std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let rendezvous = Rendezvous::check_in(&name).map_err(helper_failed)?;
        let mut child = Process::new(helper)
            .args([
                "serve",
                "--udid",
                udid,
                "--rendezvous",
                &name,
                "--protocol",
                &PROTOCOL_VERSION.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| helper_failed(format!("{} could not start: {e}", helper.display())))?;
        let pid = child.id();
        let receiver = rendezvous.start(pid as i32, frames.clone());

        let stderr: Arc<Mutex<VecDeque<String>>> = Arc::default();
        if let Some(err) = child.stderr.take() {
            let ring = stderr.clone();
            std::thread::Builder::new()
                .name("socode-sim-helper-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        if std::env::var_os("SOCODE_SIM_HELPER_LOG").is_some() {
                            eprintln!("[helper] {line}");
                        }
                        let mut ring = ring.lock().unwrap_or_else(|e| e.into_inner());
                        if ring.len() == STDERR_LINES {
                            ring.pop_front();
                        }
                        ring.push_back(line);
                    }
                })
                .map_err(|e| helper_failed(e.to_string()))?;
        }

        let pending: Pending = Arc::default();
        let events: Callbacks<dyn Fn(&Event) + Send + Sync> = Callbacks::default();
        let exited = Arc::new(AtomicBool::new(false));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| helper_failed("the helper has no stdout"))?;
        {
            let pending = pending.clone();
            let events = events.clone();
            let frames = frames.clone();
            let exited = exited.clone();
            std::thread::Builder::new()
                .name("socode-sim-helper-control".into())
                .spawn(move || {
                    let mut stdout = BufReader::new(stdout);
                    while let Ok(Some(frame)) = read_frame(&mut stdout) {
                        match HelperMessage::parse(&frame) {
                            Ok(HelperMessage::Response(response)) => {
                                let waiter = pending
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&response.id);
                                if let Some(waiter) = waiter {
                                    let _ = waiter.send(response);
                                }
                            }
                            Ok(HelperMessage::Event(event)) => {
                                for callback in events.snapshot() {
                                    callback(&event);
                                }
                            }
                            Err(error) => {
                                eprintln!("socode-emulator: unreadable helper message: {error}");
                            }
                        }
                    }
                    // The helper is gone: fail what waits, keep the last frame.
                    exited.store(true, Ordering::Release);
                    pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    frames.set_disconnected(true);
                })
                .map_err(|e| helper_failed(e.to_string()))?;
        }
        let stdin = child.stdin.take();
        Ok(HelperProcess {
            pid,
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            frames,
            receiver: Some(receiver),
            stderr,
            events,
            exited,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The session's frames: the simulator's own IOSurface, redrawn in
    /// place; `disconnected` once the helper dies.
    pub fn frames(&self) -> FrameSource {
        self.frames.clone()
    }

    pub fn receiver_stats(&self) -> ReceiverStats {
        self.receiver
            .as_ref()
            .map(Receiver::stats)
            .unwrap_or_default()
    }

    /// The helper's last stderr lines.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Calls `callback` on the control thread for every helper event.
    pub fn on_event(&self, callback: impl Fn(&Event) + Send + Sync + 'static) -> Subscription {
        self.events.add(Arc::new(callback))
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    fn gone_error(&self) -> EmulatorError {
        let tail = self.stderr_tail();
        let tail = tail[tail.len().saturating_sub(5)..].join("\n");
        helper_failed(if tail.is_empty() {
            "The simulator helper stopped.".to_string()
        } else {
            format!("The simulator helper stopped:\n{tail}")
        })
    }

    /// Sends a command and waits for its answer.
    pub fn request(&self, command: Command, timeout: Duration) -> Result<Value, EmulatorError> {
        if self.has_exited() {
            return Err(self.gone_error());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        {
            let mut stdin = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
            let Some(stdin) = stdin.as_mut() else {
                return Err(self.gone_error());
            };
            if write_json(stdin, &Request { id, command }).is_err() {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                return Err(self.gone_error());
            }
        }
        match rx.recv_timeout(timeout) {
            Ok(response) => response.into_result().map_err(wire_error),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(EmulatorError::new(
                    ErrorCode::Timeout,
                    format!(
                        "The simulator helper did not answer within {} s.",
                        timeout.as_secs_f32()
                    ),
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(self.gone_error()),
        }
    }

    /// Sends SIGKILL (tests and the "helper died" check).
    pub fn kill(&self) {
        let _ = self.child.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }

    /// Another helper took over this one's frame source (a repair): its
    /// end must not mark the stream disconnected.
    pub fn retire(&self) {
        if let Some(receiver) = &self.receiver {
            receiver.retire();
        }
    }

    /// Stops the helper (A5): `shutdown_helper`, close stdin, SIGTERM after
    /// 2 s, SIGKILL after 5 s.
    pub fn shutdown(&self) {
        if !self.has_exited() {
            let _ = self.request(Command::ShutdownHelper, Duration::from_secs(2));
        }
        self.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        let mut termed = false;
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            let waited = started.elapsed();
            if waited > Duration::from_secs(5) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            if waited > Duration::from_secs(2) && !termed {
                termed = true;
                // SAFETY: signalling our own child.
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for HelperProcess {
    fn drop(&mut self) {
        self.shutdown();
        // The receiver goes last, after the helper stopped sending.
        self.receiver.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_errors_map_to_emulator_codes() {
        let error = wire_error(WireError::new(codes::DEVICE_NOT_BOOTED, "not booted"));
        assert_eq!(error.code, ErrorCode::NotReady);
        let error = wire_error(WireError {
            code: codes::PRIVATE_API_UNAVAILABLE.into(),
            message: "changed".into(),
            missing: vec!["IndigoHIDMessageForButton".into()],
        });
        assert_eq!(error.code, ErrorCode::SetupMissing);
        assert!(error.to_string().contains("IndigoHIDMessageForButton"));
        assert_eq!(
            wire_error(WireError::new("weird", "x")).code,
            ErrorCode::HelperFailed
        );
    }

    /// Needs a booted iOS simulator: `SOCODE_TEST_SIM_UDID=<udid> cargo
    /// nextest run -p socode-emulator --run-ignored all helper_session`
    /// after building `socode-sim-helper`.
    #[test]
    #[ignore = "needs a booted iOS simulator (SOCODE_TEST_SIM_UDID)"]
    fn helper_session_on_a_booted_simulator() {
        let udid = std::env::var("SOCODE_TEST_SIM_UDID").expect("SOCODE_TEST_SIM_UDID");
        let helper = find_helper()
            .or_else(|| {
                let target =
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../socode-gpui/target/debug");
                Some(target.join(HELPER_NAME)).filter(|p| p.is_file())
            })
            .expect("build socode-sim-helper first");
        let process = HelperProcess::spawn(&helper, &udid).unwrap();
        let hello = process
            .request(Command::Hello, Duration::from_secs(10))
            .unwrap();
        assert_eq!(hello["protocol"], PROTOCOL_VERSION);
        let capture = process
            .request(Command::StartCapture, Duration::from_secs(10))
            .unwrap();
        assert!(capture["width"].as_u64().unwrap() > 0);
        let frames = process.frames();
        frames.wait_newer(0, Duration::from_secs(5));
        let frame = frames.latest().expect("a first frame");
        assert!(frame.buffer.width() > 0);
        let pong = process
            .request(Command::Ping, Duration::from_secs(5))
            .unwrap();
        assert_eq!(pong["pong"], true);
        process.kill();
        let seen = frames.generation();
        frames.wait_newer(seen, Duration::from_secs(5));
        assert!(frames.is_disconnected());
        assert!(frames.latest().is_some(), "the last frame stays");
    }
}
