//! One scrcpy session on a device: deploy, the two sockets, and the threads
//! around them ("scrcpy deploy (v5.1)" and H4, H7 in task.md).
//!
//! Threads per session:
//! - video reader: reads the video socket into the demuxer and pushes
//!   packets onto the decode queue; it never waits on decode (H7), since the
//!   v5.1 server quits after a 10 s send timeout;
//! - decoder: VideoToolbox, publishing into the session's [`FrameSource`];
//! - control reader: clipboard messages and paste acknowledgements;
//! - audio reader (only with audio on, L7): raw PCM into an [`AudioPlayer`];
//! - server output: a tail of `adb shell`'s output for errors, and the
//!   "Ignore touch event" count (F8).

use super::audio::{AudioCodec, AudioDemuxer, AudioEvent};
use super::control::{self, DeviceMessage, DeviceMessageParser};
use super::demux::{Codec, VideoDemuxer, VideoEvent};
use super::server::{self, StreamOptions};
use crate::android::adb::Adb;
use crate::android::avd::last_lines;
use crate::audio::{AudioPlayer, JitterConfig};
use crate::contract::{Callbacks, FrameSource, PixelBuffer, Subscription};
use crate::error::{EmulatorError, ErrorCode};
use crate::video::{PacketQueue, Push};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Video socket: 100 tries, 100 ms apart, 2 s each for the first byte.
const CONNECT_TRIES: u32 = 100;
const CONNECT_PAUSE: Duration = Duration::from_millis(100);
const FIRST_BYTE_WAIT: Duration = Duration::from_secs(2);
/// The device meta and the first decoded frame (B10).
pub const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a paste waits for `ACK_CLIPBOARD`.
pub const PASTE_ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// Stop: close the sockets, wait this long for `adb shell`, then SIGTERM.
const STOP_WAIT: Duration = Duration::from_secs(1);
const SERVER_TAIL: usize = 64 << 10;
/// "Ignore touch event" lines before input counts as blocked (F8).
const IGNORED_TOUCH_LIMIT: u32 = 3;

fn failed(message: impl Into<String>) -> EmulatorError {
    EmulatorError::new(ErrorCode::HelperFailed, message)
}

#[derive(Default)]
struct VideoSize {
    size: Option<(u32, u32)>,
    /// Bumped on every session packet.
    sessions: u64,
}

/// Where a session's device audio stands (L7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioStatus {
    /// The stream did not ask for audio.
    Off,
    /// Asked for; the server has not answered yet (it answers once the
    /// capture starts).
    Starting,
    /// Raw PCM is arriving.
    Playing,
    /// The device turned it down or the audio stream ended; video goes on.
    Unavailable(String),
}

struct AudioState {
    status: AudioStatus,
    player: Option<Arc<AudioPlayer>>,
    muted: bool,
}

#[derive(Default)]
struct Clipboard {
    next_sequence: u64,
    acked: u64,
}

/// What survives the session's threads.
struct Shared {
    closed: AtomicBool,
    failure: Mutex<Option<String>>,
    size: Mutex<VideoSize>,
    size_changed: Condvar,
    clipboard: Mutex<Clipboard>,
    clipboard_changed: Condvar,
    device_clipboard: Callbacks<dyn Fn(&str) + Send + Sync>,
    ignored_touches: AtomicU32,
    server_tail: Mutex<VecDeque<u8>>,
    frames: FrameSource,
    /// Whether decoded frames go to `frames` (a stream started to replace
    /// another keeps its frames until it takes over).
    live: AtomicBool,
    /// The newest frame decoded while not live.
    pending: Mutex<Option<PixelBuffer>>,
    /// Frames decoded by this session.
    decoded: Mutex<u64>,
    decoded_changed: Condvar,
    queue: PacketQueue,
    control: Mutex<Option<TcpStream>>,
    audio: Mutex<AudioState>,
    audio_socket: Mutex<Option<TcpStream>>,
    /// L9: no tab draws the stream; packets are dropped before decoding.
    paused: AtomicBool,
}

impl Shared {
    fn fail(&self, why: String) {
        {
            let mut failure = self.failure.lock().unwrap_or_else(|e| e.into_inner());
            if failure.is_none() {
                *failure = Some(why);
            }
        }
        if self.live.load(Ordering::Acquire) {
            self.frames.set_disconnected(true);
        }
        self.queue.close();
        self.size_changed.notify_all();
        self.clipboard_changed.notify_all();
        self.decoded_changed.notify_all();
        self.stop_audio(None);
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn note_decoded(&self, frame: PixelBuffer) {
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if self.live.load(Ordering::Acquire) {
                drop(pending);
                self.frames.publish(frame);
            } else {
                *pending = Some(frame);
            }
        }
        *self.decoded.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.decoded_changed.notify_all();
    }

    fn audio(&self) -> std::sync::MutexGuard<'_, AudioState> {
        self.audio.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ends audio playback; `why` marks it unavailable (else it keeps its
    /// status).
    fn stop_audio(&self, why: Option<String>) {
        let player = {
            let mut audio = self.audio();
            if let Some(why) = why {
                if audio.status != AudioStatus::Off {
                    audio.status = AudioStatus::Unavailable(why);
                }
            }
            audio.player.take()
        };
        if let Some(socket) = self
            .audio_socket
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = socket.shutdown(Shutdown::Both);
        }
        drop(player);
    }

    fn server_tail(&self) -> String {
        let tail = self.server_tail.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&tail.iter().copied().collect::<Vec<_>>()).into_owned()
    }

    fn send(&self, bytes: &[u8]) -> Result<(), EmulatorError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(failed("The Android screen stream is closed."));
        }
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        let socket = control
            .as_mut()
            .ok_or_else(|| failed("The Android control socket is closed."))?;
        socket.write_all(bytes).map_err(|err| {
            failed(format!(
                "Sending input to the Android device failed: {err}."
            ))
        })
    }
}

/// A live scrcpy session.
pub struct ScrcpySession {
    pub serial: String,
    /// What this stream asked the server for.
    pub options: StreamOptions,
    pub scid: u32,
    pub local_port: u16,
    pub socket_name: String,
    pub device_name: String,
    adb: Adb,
    shared: Arc<Shared>,
    video: TcpStream,
    server: Mutex<Option<Child>>,
    forward_removed: AtomicBool,
}

impl std::fmt::Debug for ScrcpySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrcpySession")
            .field("serial", &self.serial)
            .field("scid", &server::scid_hex(self.scid))
            .field("local_port", &self.local_port)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

fn keep_tail(mut pipe: impl Read, shared: Arc<Shared>) {
    let mut chunk = [0u8; 4096];
    let mut line = Vec::new();
    loop {
        let n = match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        {
            let mut tail = shared.server_tail.lock().unwrap_or_else(|e| e.into_inner());
            tail.extend(&chunk[..n]);
            while tail.len() > SERVER_TAIL {
                tail.pop_front();
            }
        }
        for &byte in &chunk[..n] {
            if byte == b'\n' {
                if String::from_utf8_lossy(&line).contains("Ignore touch event") {
                    shared.ignored_touches.fetch_add(1, Ordering::AcqRel);
                }
                line.clear();
            } else if line.len() < 1024 {
                line.push(byte);
            }
        }
    }
}

/// Connects the video socket: adb accepts TCP before the server listens,
/// so a connection counts only once the dummy byte arrives.
fn connect_video(port: u16, server_alive: impl Fn() -> bool) -> Result<TcpStream, EmulatorError> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut last_error = String::new();
    for _ in 0..CONNECT_TRIES {
        if !server_alive() {
            return Err(failed(
                "scrcpy-server exited before its video socket opened",
            ));
        }
        match TcpStream::connect_timeout(&addr, FIRST_BYTE_WAIT) {
            Ok(mut socket) => {
                let _ = socket.set_read_timeout(Some(FIRST_BYTE_WAIT));
                let mut byte = [0u8; 1];
                match socket.read(&mut byte) {
                    Ok(1) if byte[0] == 0 => return Ok(socket),
                    Ok(1) => {
                        return Err(failed(format!(
                            "scrcpy-server sent {:#04x} where the dummy byte belongs",
                            byte[0]
                        )))
                    }
                    Ok(_) => last_error = "the connection closed".into(),
                    Err(err) => last_error = err.to_string(),
                }
            }
            Err(err) => last_error = err.to_string(),
        }
        std::thread::sleep(CONNECT_PAUSE);
    }
    Err(failed(format!(
        "The scrcpy video socket did not open ({last_error})"
    )))
}

/// How a session starts beyond its [`StreamOptions`].
#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    pub stream: StreamOptions,
    /// Publish into this source (a restarted stream keeps the tab's
    /// source); a new one when `None`.
    pub frames: Option<FrameSource>,
    /// Hold decoded frames until [`ScrcpySession::go_live`] instead of
    /// publishing them at once (a replacement for a running stream).
    pub standby: bool,
    /// Start the audio muted.
    pub audio_muted: bool,
}

impl ScrcpySession {
    /// Deploys the jar, starts the server and connects both sockets; waits
    /// for the device meta, the first session packet and the first decoded
    /// frame (10 s). Video only, main display.
    pub fn start(
        adb: &Adb,
        serial: &str,
        jar_cache: &Path,
    ) -> Result<Arc<ScrcpySession>, EmulatorError> {
        Self::start_with(adb, serial, jar_cache, StartOptions::default())
    }

    /// [`start`](Self::start) with audio, another display, or a given frame
    /// source. With audio the server is asked for raw PCM and a third socket
    /// (video, audio, control) carries it; a device that cannot capture
    /// audio still streams video ([`audio_status`](Self::audio_status)
    /// says why).
    pub fn start_with(
        adb: &Adb,
        serial: &str,
        jar_cache: &Path,
        start: StartOptions,
    ) -> Result<Arc<ScrcpySession>, EmulatorError> {
        let options = start.stream;
        let started = Instant::now();
        let step = |what: &str| {
            let elapsed = started.elapsed();
            crate::android::probe(|| {
                format!("{serial}: {what} after {:.2} s", elapsed.as_secs_f64())
            });
        };
        let jar = server::ensure_cached(jar_cache)?;
        let scid = server::new_scid();
        let device_jar = server::device_jar_path(scid);
        let socket_name = server::socket_name(scid);

        let push = adb.on(
            serial,
            &["push", &jar.to_string_lossy(), &device_jar],
            Duration::from_secs(60),
        )?;
        if !push.success() {
            return Err(push.failure("adb push scrcpy-server"));
        }
        step("pushed the jar");
        let forward = adb.on(
            serial,
            &["forward", "tcp:0", &format!("localabstract:{socket_name}")],
            Duration::from_secs(15),
        )?;
        let local_port: u16 = forward
            .stdout_text()
            .trim()
            .parse()
            .ok()
            .filter(|_| forward.success())
            .ok_or_else(|| forward.failure("adb forward"))?;

        let remove_forward = |adb: &Adb| {
            let _ = adb.on(
                serial,
                &["forward", "--remove", &format!("tcp:{local_port}")],
                Duration::from_secs(10),
            );
        };

        let mut cmd = Command::new(adb.path());
        cmd.args([
            "-s",
            serial,
            "shell",
            &server::server_command(scid, &options),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                remove_forward(adb);
                return Err(failed(format!("Could not start scrcpy-server: {err}.")));
            }
        };

        let shared = Arc::new(Shared {
            closed: AtomicBool::new(false),
            failure: Mutex::new(None),
            size: Mutex::new(VideoSize::default()),
            size_changed: Condvar::new(),
            clipboard: Mutex::new(Clipboard::default()),
            clipboard_changed: Condvar::new(),
            device_clipboard: Callbacks::default(),
            ignored_touches: AtomicU32::new(0),
            server_tail: Mutex::new(VecDeque::new()),
            frames: start.frames.clone().unwrap_or_default(),
            live: AtomicBool::new(!start.standby),
            pending: Mutex::new(None),
            decoded: Mutex::new(0),
            decoded_changed: Condvar::new(),
            queue: PacketQueue::new(),
            control: Mutex::new(None),
            audio: Mutex::new(AudioState {
                status: if options.audio {
                    AudioStatus::Starting
                } else {
                    AudioStatus::Off
                },
                player: None,
                muted: start.audio_muted,
            }),
            audio_socket: Mutex::new(None),
            paused: AtomicBool::new(false),
        });
        if let Some(pipe) = child.stdout.take() {
            let shared = shared.clone();
            std::thread::spawn(move || keep_tail(pipe, shared));
        }
        if let Some(pipe) = child.stderr.take() {
            let shared = shared.clone();
            std::thread::spawn(move || keep_tail(pipe, shared));
        }
        let child = Arc::new(Mutex::new(Some(child)));
        let alive = {
            let child = child.clone();
            move || {
                let mut guard = child.lock().unwrap_or_else(|e| e.into_inner());
                match guard.as_mut() {
                    Some(child) => matches!(child.try_wait(), Ok(None)),
                    None => false,
                }
            }
        };
        let fail_start = |why: String, shared: &Shared, child: &Mutex<Option<Child>>| {
            if let Some(mut child) = child.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            remove_forward(adb);
            // Give the output readers a moment to catch the server's last words.
            std::thread::sleep(Duration::from_millis(100));
            let tail = last_lines(&shared.server_tail(), 3);
            if tail.is_empty() {
                failed(format!("{why}."))
            } else {
                failed(format!("{why}: {tail}"))
            }
        };

        step("started the server");
        let video = match connect_video(local_port, &alive) {
            Ok(socket) => socket,
            Err(err) => return Err(fail_start(err.message, &shared, &child)),
        };
        // The server accepts video, audio, control in that order.
        let audio_socket = if options.audio {
            match TcpStream::connect_timeout(
                &SocketAddr::from(([127, 0, 0, 1], local_port)),
                Duration::from_secs(2),
            ) {
                Ok(socket) => Some(socket),
                Err(err) => {
                    return Err(fail_start(
                        format!("The scrcpy audio socket did not open ({err})"),
                        &shared,
                        &child,
                    ))
                }
            }
        } else {
            None
        };
        let control_socket = match TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], local_port)),
            Duration::from_secs(2),
        ) {
            Ok(socket) => socket,
            Err(err) => {
                return Err(fail_start(
                    format!("The scrcpy control socket did not open ({err})"),
                    &shared,
                    &child,
                ))
            }
        };
        let _ = control_socket.set_nodelay(true);
        step("connected both sockets");
        // H4: the connections survive without the forward, and a crash leaks
        // no forward.
        remove_forward(adb);

        // The device meta follows once the control socket is accepted.
        let mut demuxer = VideoDemuxer::new(false);
        let mut events = Vec::new();
        let _ = video.set_read_timeout(Some(FIRST_FRAME_TIMEOUT));
        let meta = {
            let mut reader = &video;
            let mut buf = [0u8; 68];
            let deadline = Instant::now() + FIRST_FRAME_TIMEOUT;
            loop {
                if let Some(VideoEvent::Meta { device_name, codec }) = events
                    .iter()
                    .find(|e| matches!(e, VideoEvent::Meta { .. }))
                    .cloned()
                {
                    break Ok((device_name, codec));
                }
                if Instant::now() >= deadline {
                    break Err("scrcpy-server sent no device meta within 10 s".to_string());
                }
                match reader.read(&mut buf) {
                    Ok(0) => break Err("scrcpy-server closed the video socket".to_string()),
                    Ok(n) => {
                        if let Err(why) = demuxer.feed(&buf[..n], &mut events) {
                            break Err(format!("The video stream is out of step ({why})"));
                        }
                    }
                    Err(err) => break Err(format!("Reading the device meta failed ({err})")),
                }
            }
        };
        let (device_name, codec) = match meta {
            Ok(meta) => meta,
            Err(why) => return Err(fail_start(why, &shared, &child)),
        };
        match codec {
            Codec::H264 => {}
            Codec::ConfigError => {
                return Err(fail_start(
                    "The device's video encoder could not be configured".into(),
                    &shared,
                    &child,
                ))
            }
            Codec::Disabled => {
                return Err(fail_start(
                    "The device disabled the video stream".into(),
                    &shared,
                    &child,
                ))
            }
        }
        events.retain(|e| !matches!(e, VideoEvent::Meta { .. }));
        step("read the device meta");
        let _ = video.set_read_timeout(None);
        *shared.control.lock().unwrap_or_else(|e| e.into_inner()) = control_socket.try_clone().ok();

        let session = Arc::new(ScrcpySession {
            serial: serial.to_string(),
            options,
            scid,
            local_port,
            socket_name,
            device_name,
            adb: adb.clone(),
            shared: shared.clone(),
            video: video.try_clone().map_err(|err| failed(format!("{err}")))?,
            server: Mutex::new(child.lock().unwrap_or_else(|e| e.into_inner()).take()),
            forward_removed: AtomicBool::new(true),
        });

        Self::spawn_video_reader(&shared, video, demuxer, events)?;
        Self::spawn_control_reader(&shared, control_socket)?;
        if let Some(socket) = audio_socket {
            *shared
                .audio_socket
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = socket.try_clone().ok();
            Self::spawn_audio_reader(&shared, socket)?;
        }
        Self::spawn_decoder(&shared)?;

        if let Err(err) = session.wait_first_frame(FIRST_FRAME_TIMEOUT) {
            step(&format!("failed: {}", err.message));
            session.close();
            return Err(err);
        }
        step("decoded the first frame");
        Ok(session)
    }

    fn spawn_video_reader(
        shared: &Arc<Shared>,
        mut video: TcpStream,
        mut demuxer: VideoDemuxer,
        pending: Vec<VideoEvent>,
    ) -> Result<(), EmulatorError> {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-video".into())
            .spawn(move || {
                let handle = |events: &mut Vec<VideoEvent>, shared: &Shared| {
                    for event in events.drain(..) {
                        match event {
                            VideoEvent::Session { width, height } => {
                                let mut size =
                                    shared.size.lock().unwrap_or_else(|e| e.into_inner());
                                size.size = Some((width, height));
                                size.sessions += 1;
                                shared.size_changed.notify_all();
                            }
                            // L9: nothing is decoded while paused; the
                            // resume asks for a key frame.
                            VideoEvent::Packet(packet)
                                if shared.paused.load(Ordering::Acquire) && !packet.config => {}
                            VideoEvent::Packet(packet) => {
                                if shared.queue.push(packet) == Push::Overflow {
                                    let _ = shared.send(&control::reset_video());
                                }
                            }
                            VideoEvent::Meta { .. } => {}
                        }
                    }
                };
                let mut events = pending;
                handle(&mut events, &shared);
                let mut buf = vec![0u8; 256 << 10];
                loop {
                    match video.read(&mut buf) {
                        Ok(0) => {
                            if !shared.closed.load(Ordering::Acquire) {
                                shared.fail("scrcpy-server closed the video stream".into());
                            }
                            return;
                        }
                        Ok(n) => {
                            if let Err(why) = demuxer.feed(&buf[..n], &mut events) {
                                shared.fail(format!("The video stream is out of step ({why})"));
                                return;
                            }
                            handle(&mut events, &shared);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(err) => {
                            if !shared.closed.load(Ordering::Acquire) {
                                shared.fail(format!("Reading the video stream failed ({err})"));
                            }
                            return;
                        }
                    }
                }
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    fn spawn_control_reader(
        shared: &Arc<Shared>,
        mut socket: TcpStream,
    ) -> Result<(), EmulatorError> {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-control".into())
            .spawn(move || {
                let mut parser = DeviceMessageParser::new();
                let mut buf = [0u8; 16 << 10];
                loop {
                    let n = match socket.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let messages = match parser.feed(&buf[..n]) {
                        Ok(messages) => messages,
                        Err(why) => {
                            shared.fail(format!("The control stream is out of step ({why})"));
                            return;
                        }
                    };
                    for message in messages {
                        match message {
                            DeviceMessage::AckClipboard(sequence) => {
                                let mut clip =
                                    shared.clipboard.lock().unwrap_or_else(|e| e.into_inner());
                                clip.acked = clip.acked.max(sequence);
                                shared.clipboard_changed.notify_all();
                            }
                            DeviceMessage::Clipboard(text) => {
                                for callback in shared.device_clipboard.snapshot() {
                                    callback(&text);
                                }
                            }
                            DeviceMessage::UhidOutput { .. } => {}
                        }
                    }
                }
                // The server stops when control closes; so does the session.
                if !shared.closed.load(Ordering::Acquire) {
                    shared.fail("scrcpy-server closed the control socket".into());
                }
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    #[cfg(target_os = "macos")]
    fn spawn_decoder(shared: &Arc<Shared>) -> Result<(), EmulatorError> {
        use crate::video::{pipeline, DecodeLoop, VtDecoder};
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-decode".into())
            .spawn(move || {
                let mut decode = DecodeLoop::new(VtDecoder::new());
                pipeline::run(
                    &shared.queue,
                    &mut decode,
                    |frame| shared.note_decoded(frame),
                    || {
                        let _ = shared.send(&control::reset_video());
                    },
                    |why| shared.fail(why),
                );
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    #[cfg(not(target_os = "macos"))]
    fn spawn_decoder(_shared: &Arc<Shared>) -> Result<(), EmulatorError> {
        Err(EmulatorError::new(
            ErrorCode::SetupMissing,
            "The Android screen needs macOS (VideoToolbox).",
        ))
    }

    fn spawn_audio_reader(
        shared: &Arc<Shared>,
        mut socket: TcpStream,
    ) -> Result<(), EmulatorError> {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("socode-scrcpy-audio".into())
            .spawn(move || {
                let mut demuxer = AudioDemuxer::new();
                let mut events = Vec::new();
                let mut player: Option<Arc<AudioPlayer>> = None;
                // Raw blocks are at most 4096 bytes.
                let mut buf = vec![0u8; 64 << 10];
                loop {
                    let n = match socket.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    if let Err(why) = demuxer.feed(&buf[..n], &mut events) {
                        // Unread audio would stall the server (10 s send
                        // timeout), so a desync ends the whole stream.
                        shared.fail(format!("The audio stream is out of step ({why})"));
                        return;
                    }
                    for event in events.drain(..) {
                        match event {
                            AudioEvent::Codec(AudioCodec::Raw) => {
                                let mut audio = shared.audio();
                                let created = Arc::new(AudioPlayer::new(
                                    JitterConfig::default(),
                                    audio.muted,
                                ));
                                if let Some(why) = created.output_error() {
                                    crate::android::probe(|| format!("audio output: {why}"));
                                }
                                audio.player = Some(created.clone());
                                audio.status = AudioStatus::Playing;
                                player = Some(created);
                            }
                            AudioEvent::Codec(codec) => {
                                // Give the server's log a moment to say why.
                                std::thread::sleep(Duration::from_millis(100));
                                let tail = last_lines(&shared.server_tail(), 2);
                                let why = match codec {
                                    AudioCodec::ConfigError => {
                                        "The device could not configure audio capture"
                                    }
                                    _ => {
                                        "The device did not start audio capture (it needs Android 11 or newer, and on Android 11 an unlocked screen)"
                                    }
                                };
                                let why = if tail.is_empty() {
                                    format!("{why}.")
                                } else {
                                    format!("{why}: {tail}")
                                };
                                shared.audio().status = AudioStatus::Unavailable(why);
                                // Nothing more comes; keep the socket open,
                                // the server never writes to it again.
                                return;
                            }
                            AudioEvent::Pcm { data, .. } => {
                                if let Some(player) = &player {
                                    player.push(&data);
                                }
                            }
                        }
                    }
                }
                if !shared.closed.load(Ordering::Acquire) {
                    shared.stop_audio(Some("The device's audio stream ended.".into()));
                }
            })
            .map(|_| ())
            .map_err(|err| failed(format!("Thread spawn failed: {err}.")))
    }

    fn wait_first_frame(&self, timeout: Duration) -> Result<(), EmulatorError> {
        let deadline = Instant::now() + timeout;
        let mut decoded = self
            .shared
            .decoded
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        loop {
            if *decoded > 0 {
                return Ok(());
            }
            if let Some(why) = self.failure() {
                drop(decoded);
                return Err(self.with_tail(why));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                drop(decoded);
                return Err(self.with_tail(
                    "No video frame was decoded within 10 s of starting the stream".into(),
                ));
            }
            decoded = self
                .shared
                .decoded_changed
                .wait_timeout(decoded, left.min(Duration::from_millis(200)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// A standby stream takes over its frame source: its newest frame shows
    /// at once and later ones follow.
    pub fn go_live(&self) {
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.shared.live.store(true, Ordering::Release);
        if let Some(frame) = pending.take() {
            self.shared.frames.publish(frame);
        }
    }

    /// Closes a stream another one replaces: it stops publishing first, so
    /// the shared frame source is never marked disconnected.
    pub fn retire(&self) {
        {
            let _pending = self
                .shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.shared.live.store(false, Ordering::Release);
        }
        self.close();
    }

    /// L9: stops decoding (`true`) or resumes (`false`). A resume drops
    /// what is queued, waits for a key frame and asks the server for one
    /// (`RESET_VIDEO`), so the picture is current at once. Audio and
    /// control go on either way.
    pub fn set_paused(&self, paused: bool) {
        if self.shared.paused.swap(paused, Ordering::AcqRel) == paused {
            return;
        }
        self.shared.queue.resync();
        if !paused {
            let _ = self.shared.send(&control::reset_video());
        }
    }

    /// Whether decoding is paused (L9).
    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Acquire)
    }

    /// Where the device audio stands.
    pub fn audio_status(&self) -> AudioStatus {
        self.shared.audio().status.clone()
    }

    /// The player while audio is arriving.
    pub fn audio_player(&self) -> Option<Arc<AudioPlayer>> {
        self.shared.audio().player.clone()
    }

    /// Mutes or unmutes the Mac's playback (the device keeps sending).
    pub fn set_audio_muted(&self, muted: bool) {
        let mut audio = self.shared.audio();
        audio.muted = muted;
        if let Some(player) = &audio.player {
            player.set_muted(muted);
        }
    }

    pub fn audio_muted(&self) -> bool {
        self.shared.audio().muted
    }

    fn with_tail(&self, why: String) -> EmulatorError {
        let tail = last_lines(&self.shared.server_tail(), 3);
        if tail.is_empty() {
            failed(format!("{why}."))
        } else {
            failed(format!("{why}: {tail}"))
        }
    }

    /// Why the session ended, once it did.
    pub fn failure(&self) -> Option<String> {
        self.shared
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire) || self.failure().is_some()
    }

    pub fn frames(&self) -> FrameSource {
        self.shared.frames.clone()
    }

    /// The current video size (what touch positions must carry).
    pub fn video_size(&self) -> Option<(u32, u32)> {
        self.shared
            .size
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .size
    }

    /// How many session packets arrived (grows on rotation).
    pub fn video_sessions(&self) -> u64 {
        self.shared
            .size
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
    }

    /// Waits until a session packet newer than `after` arrives.
    pub fn wait_video_session(&self, after: u64, timeout: Duration) -> Option<(u32, u32)> {
        let deadline = Instant::now() + timeout;
        let mut size = self.shared.size.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if size.sessions > after {
                return size.size;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.shared.closed.load(Ordering::Acquire) {
                return None;
            }
            size = self
                .shared
                .size_changed
                .wait_timeout(size, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// The server repeatedly dropped touches sized for another video size.
    pub fn touches_ignored(&self) -> bool {
        self.shared.ignored_touches.load(Ordering::Acquire) >= IGNORED_TOUCH_LIMIT
    }

    /// Sends one control message.
    pub fn send(&self, bytes: &[u8]) -> Result<(), EmulatorError> {
        if let Some(why) = self.failure() {
            return Err(failed(format!("The Android screen stream ended: {why}.")));
        }
        self.shared.send(bytes)
    }

    /// `SET_CLIPBOARD` with paste, waiting up to 2 s for the device's
    /// acknowledgement; answers whether it came.
    pub fn paste(&self, text: &str) -> Result<bool, EmulatorError> {
        let sequence = {
            let mut clip = self
                .shared
                .clipboard
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            clip.next_sequence += 1;
            clip.next_sequence
        };
        self.send(&control::set_clipboard(sequence, true, text)?)?;
        let deadline = Instant::now() + PASTE_ACK_TIMEOUT;
        let mut clip = self
            .shared
            .clipboard
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        loop {
            if clip.acked >= sequence {
                return Ok(true);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.is_closed() {
                return Ok(false);
            }
            clip = self
                .shared
                .clipboard_changed
                .wait_timeout(clip, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Calls `callback` with the device's clipboard text whenever it sends
    /// it (after `GET_CLIPBOARD`, C14).
    pub fn on_device_clipboard(
        &self,
        callback: impl Fn(&str) + Send + Sync + 'static,
    ) -> Subscription {
        self.shared.device_clipboard.add(Arc::new(callback))
    }

    /// Closes the sockets, waits up to 1 s for `adb shell`, then SIGTERMs
    /// it. Idempotent; never touches forwards it does not own.
    pub fn close(&self) {
        if self.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.video.shutdown(Shutdown::Both);
        if let Some(control) = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = control.shutdown(Shutdown::Both);
        }
        self.shared.stop_audio(None);
        self.shared.queue.close();
        if self.shared.live.load(Ordering::Acquire) {
            self.shared.frames.set_disconnected(true);
        }
        self.shared.size_changed.notify_all();
        self.shared.clipboard_changed.notify_all();
        self.shared.decoded_changed.notify_all();
        if !self.forward_removed.swap(true, Ordering::AcqRel) {
            let _ = self.adb.on(
                &self.serial,
                &["forward", "--remove", &format!("tcp:{}", self.local_port)],
                Duration::from_secs(10),
            );
        }
        if let Some(mut child) = self.server.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let deadline = Instant::now() + STOP_WAIT;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() >= deadline => {
                        #[cfg(unix)]
                        // SAFETY: our own child, not yet reaped.
                        unsafe {
                            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
                        }
                        #[cfg(not(unix))]
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    }
}

impl Drop for ScrcpySession {
    fn drop(&mut self) {
        self.close();
    }
}
