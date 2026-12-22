//! `socode-sim-helper`'s commands: `serve` (one device session) and
//! `probe` (A12 step 3).
//!
//! The session part follows serve-sim 0.1.47's helper (`dist/serve-sim.js`
//! and `Sources/SimNative/sim-module.swift`, Apache-2.0,
//! github.com/EvanBacon/serve-sim); modified for SOCode: frames go over
//! Mach instead of an HTTP stream and commands come as length-prefixed JSON
//! on stdin, accessibility runs on its own thread so a slow walk never
//! holds up input, the helper exits when the app or the device goes away
//! (A8, A15), and every private API a command needs is checked at start
//! (F6).

use super::accessibility::{Accessibility, AxError};
use super::capture::{Capture, CaptureError, CaptureEvent};
use super::chrome::{self, ChromeInput};
use super::device_hub_keyboard::{self as hub_keys, DeviceHubKeyboard, MacSystem};
use super::frameworks::{self, Loaded};
use super::helper_ipc::{
    codes, exit, fourcc, read_frame, write_json, CaptureInfo, Command, DeviceInfo, Event, Hello,
    Request, Response, WireError, XcodeInfo, PROTOCOL_VERSION,
};
use super::hid::{self, Hid, TouchPhase};
use super::objc::{self, send};
use crate::contract::{Phase, TouchPoint};
use crate::mach::{HelperLink, SendError};
use block2::{ManualBlockEncoding, RcBlock};
use dispatch2::DispatchQueue;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::runtime::Bool;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::{c_void, CStr};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage: socode-sim-helper <command>

commands:
  serve --udid <UDID> --rendezvous <name> [--protocol 1]
          capture the simulator and accept commands on stdin
  probe   print the Xcode version and any missing private APIs as JSON

SOCode starts this helper; `probe` is the only command meant for people.";

/// The helper's `main`.
pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(&args)
}

/// Runs a helper command line (without the program name).
pub fn run(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("probe") => {
            let report = frameworks::probe();
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
            );
            if report.missing.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(exit::PRIVATE_API_UNAVAILABLE)
            }
        }
        Some("serve") => match ServeArgs::parse(&args[1..]) {
            Ok(serve_args) => serve(serve_args),
            Err(error) => {
                eprintln!("socode-sim-helper: {error}\n\n{USAGE}");
                ExitCode::from(exit::BAD_ARGUMENTS)
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(exit::BAD_ARGUMENTS)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ServeArgs {
    pub udid: String,
    pub rendezvous: String,
}

impl ServeArgs {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut udid = None;
        let mut rendezvous = None;
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = || {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value"))
            };
            match arg.as_str() {
                "--udid" => udid = Some(value()?),
                "--rendezvous" => rendezvous = Some(value()?),
                "--protocol" => {
                    let version = value()?;
                    if version != PROTOCOL_VERSION.to_string() {
                        return Err(format!(
                            "protocol {version} is not supported (this helper speaks {PROTOCOL_VERSION})"
                        ));
                    }
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(ServeArgs {
            udid: udid.ok_or("--udid is required")?,
            rendezvous: rendezvous.ok_or("--rendezvous is required")?,
        })
    }
}

type Out = Arc<Mutex<std::io::Stdout>>;

fn send_out(out: &Out, value: &impl serde::Serialize) {
    let mut stdout = out.lock().unwrap_or_else(|e| e.into_inner());
    if write_json(&mut *stdout, value).is_err() {
        // The app closed our stdout: it is gone.
        std::process::exit(exit::OK as i32);
    }
}

/// The device, shared with the watcher and accessibility threads.
#[derive(Clone)]
struct DeviceRef(Retained<AnyObject>);
// SAFETY: a CoreSimulator SimDevice, whose methods are thread-safe.
unsafe impl Send for DeviceRef {}
// SAFETY: as above.
unsafe impl Sync for DeviceRef {}

/// How long the device may be not booted before the helper says
/// `device_gone` and exits (A15).
const GONE_GRACE: Duration = Duration::from_secs(5);
/// A gesture's end comes at least this long after its last move (Orca).
const GESTURE_END_DELAY: Duration = Duration::from_millis(50);
/// Chrome buttons are held this long (serve-sim).
const HID_BUTTON_HOLD: Duration = Duration::from_millis(50);

struct Session {
    loaded: &'static Loaded,
    device: DeviceRef,
    udid: String,
    link: Arc<HelperLink>,
    out: Out,
    capture: Option<Capture>,
    hid: Option<Hid>,
    /// Feature → the private APIs it misses (checked at start).
    unavailable: HashMap<&'static str, Vec<String>>,
    /// Keys down now, oldest first (C9).
    pressed: Vec<u16>,
    /// The live single-finger touch, to end it on `cancel_input`.
    touching: Option<(f64, f64, u32)>,
    chrome: Option<Vec<ChromeInput>>,
    ax: mpsc::Sender<(u64, Command)>,
    /// The Device Hub keyboard route (F1), made at the first key; `None`
    /// inside when this Xcode has no Device Hub or the route is off.
    keyboard_route: Option<Option<DeviceHubKeyboard<MacSystem>>>,
    /// L9: frame-ready messages are held back while set; the newest frame's
    /// generation is kept so a resume can announce it.
    frames_paused: Arc<AtomicBool>,
    last_frame: Arc<AtomicU64>,
    /// The captured screen's size, `width << 32 | height` (L5: an iPhone
    /// Duo's touches go to the panel shown).
    screen_size: Arc<AtomicU64>,
}

// SAFETY: the session lives on the command thread only.
unsafe impl Send for Session {}

fn serve(args: ServeArgs) -> ExitCode {
    watch_parent();
    let loaded = match frameworks::load() {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("socode-sim-helper: {error}");
            return ExitCode::from(exit::PRIVATE_API_UNAVAILABLE);
        }
    };
    let missing = frameworks::check(loaded);
    if !missing.is_empty() {
        for error in &missing {
            eprintln!("socode-sim-helper: private API unavailable: {error}");
        }
        return ExitCode::from(exit::PRIVATE_API_UNAVAILABLE);
    }
    let mut unavailable = HashMap::new();
    for (feature, missing) in frameworks::check_features(loaded) {
        for error in &missing {
            eprintln!("socode-sim-helper: {feature} is unavailable: {error}");
        }
        unavailable.insert(feature, missing.into_iter().map(|e| e.name).collect());
    }
    let device = match autoreleasepool(|_| frameworks::find_device(loaded, &args.udid)) {
        Ok(Some(device)) => DeviceRef(device),
        Ok(None) => {
            eprintln!("socode-sim-helper: no simulator with UDID {}", args.udid);
            return ExitCode::from(exit::DEVICE_NOT_FOUND);
        }
        Err(error) => {
            eprintln!("socode-sim-helper: {error}");
            return ExitCode::from(exit::PRIVATE_API_UNAVAILABLE);
        }
    };
    let link = match HelperLink::look_up(&args.rendezvous) {
        Ok(link) => Arc::new(link),
        Err(error) => {
            eprintln!("socode-sim-helper: {error}");
            return ExitCode::from(exit::BAD_ARGUMENTS);
        }
    };
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    watch_device(
        device.clone(),
        args.udid.clone(),
        out.clone(),
        !unavailable.contains_key(frameworks::FEATURE_DEVICE_STATE),
    );
    let ax = start_accessibility(
        device.clone(),
        out.clone(),
        unavailable.get(frameworks::FEATURE_ACCESSIBILITY).cloned(),
    );
    let session = Session {
        loaded,
        device,
        udid: args.udid,
        link,
        out,
        capture: None,
        hid: None,
        unavailable,
        pressed: Vec::new(),
        touching: None,
        chrome: None,
        ax,
        keyboard_route: None,
        frames_paused: Arc::default(),
        last_frame: Arc::default(),
        screen_size: Arc::default(),
    };
    // Commands run on their own thread; the main thread keeps a run loop
    // for anything CoreSimulator schedules on the main queue.
    std::thread::Builder::new()
        .name("socode-sim-helper-commands".into())
        .spawn(move || command_loop(session))
        .expect("spawning the command thread");
    extern "C" {
        fn CFRunLoopRun();
    }
    // SAFETY: runs the main thread's run loop until the process exits.
    unsafe { CFRunLoopRun() };
    ExitCode::SUCCESS
}

/// A8: exits when the app that started us exits, even if it could not
/// close our stdin (kqueue `EVFILT_PROC` / `NOTE_EXIT` on the parent).
fn watch_parent() {
    // SAFETY: plain process calls.
    let parent = unsafe { libc::getppid() };
    if parent <= 1 {
        eprintln!("socode-sim-helper: started without a parent app; exiting");
        std::process::exit(exit::OK as i32);
    }
    std::thread::Builder::new()
        .name("socode-sim-helper-parent".into())
        .spawn(move || {
            // SAFETY: a new kqueue and one event filter on the parent pid.
            unsafe {
                let queue = libc::kqueue();
                if queue < 0 {
                    return;
                }
                let mut change: libc::kevent = std::mem::zeroed();
                change.ident = parent as usize;
                change.filter = libc::EVFILT_PROC;
                change.flags = libc::EV_ADD | libc::EV_ONESHOT;
                change.fflags = libc::NOTE_EXIT;
                let mut event: libc::kevent = std::mem::zeroed();
                let registered =
                    libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null());
                if registered < 0 {
                    // The parent is already gone (ESRCH).
                    std::process::exit(exit::OK as i32);
                }
                loop {
                    let n =
                        libc::kevent(queue, std::ptr::null(), 0, &mut event, 1, std::ptr::null());
                    if n > 0 && event.filter == libc::EVFILT_PROC {
                        std::process::exit(exit::OK as i32);
                    }
                    if n < 0
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        return;
                    }
                }
            }
        })
        .expect("spawning the parent watcher");
}

/// `void (^)(NSDictionary *)`
struct NotificationBlockEncoding;
// SAFETY: one object argument, no result.
unsafe impl ManualBlockEncoding for NotificationBlockEncoding {
    type Arguments = (*mut AnyObject,);
    type Return = ();
    const ENCODING_CSTR: &'static CStr = c"v16@?0@8";
}

/// A15, A28: reads the device's state once a second, and at once when
/// CoreSimulator notifies a change (`registerNotificationHandlerOnQueue:`);
/// after [`GONE_GRACE`] without `Booted` it says `device_gone` and exits.
fn watch_device(device: DeviceRef, udid: String, out: Out, notifications: bool) {
    let wake: Arc<(Mutex<bool>, Condvar)> = Arc::default();
    if notifications {
        let signal = wake.clone();
        let handler = RcBlock::with_encoding::<_, _, _, NotificationBlockEncoding>(
            move |_info: *mut AnyObject| {
                let (lock, cv) = &*signal;
                *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                cv.notify_all();
            },
        );
        let queue = DispatchQueue::new("dev.socode.sim-helper.device-state", None);
        let registered: Result<u64, _> = autoreleasepool(|_| {
            send!(
                objc::ptr(&device.0),
                c"registerNotificationHandlerOnQueue:handler:",
                "Q@:@@?",
                fn(*mut AnyObject, *const c_void) -> u64,
                (
                    &*queue as *const DispatchQueue as *mut AnyObject,
                    RcBlock::as_ptr(&handler) as *const c_void
                )
            )
        });
        match registered {
            // The handler and its queue live as long as the process.
            Ok(_) => {
                std::mem::forget(handler);
                std::mem::forget(queue);
            }
            Err(error) => eprintln!("socode-sim-helper: no state notifications: {error}"),
        }
    }
    std::thread::Builder::new()
        .name("socode-sim-helper-device".into())
        .spawn(move || {
            // Moves the whole `DeviceRef` (not just its field) into the thread.
            let device = device;
            let mut not_booted_since: Option<Instant> = None;
            loop {
                let state =
                    autoreleasepool(|_| frameworks::device_string(&device.0, c"stateString"));
                if state.as_deref() == Some("Booted") {
                    not_booted_since = None;
                } else {
                    let since = *not_booted_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= GONE_GRACE {
                        eprintln!(
                            "socode-sim-helper: the simulator is {} ; exiting",
                            state.as_deref().unwrap_or("gone")
                        );
                        send_out(&out, &Event::DeviceGone { udid: udid.clone() });
                        std::process::exit(exit::OK as i32);
                    }
                }
                let (lock, cv) = &*wake;
                let mut woken = lock.lock().unwrap_or_else(|e| e.into_inner());
                if !*woken {
                    woken = cv
                        .wait_timeout(woken, Duration::from_secs(1))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
                *woken = false;
            }
        })
        .expect("spawning the device watcher");
}

fn unavailable_error(feature: &str, missing: &[String]) -> WireError {
    WireError {
        code: codes::PRIVATE_API_UNAVAILABLE.into(),
        message: format!("{feature} needs private simulator APIs this Xcode changed"),
        missing: missing.to_vec(),
    }
}

/// Accessibility runs on its own thread: a walk can take seconds, and
/// input must not wait behind it. It answers on stdout itself.
fn start_accessibility(
    device: DeviceRef,
    out: Out,
    missing: Option<Vec<String>>,
) -> mpsc::Sender<(u64, Command)> {
    let (tx, rx) = mpsc::channel::<(u64, Command)>();
    std::thread::Builder::new()
        .name("socode-sim-helper-ax".into())
        .spawn(move || {
            // Moves the whole `DeviceRef` (not just its field) into the thread.
            let device = device;
            let mut ax: Option<Accessibility> = None;
            for (id, command) in rx {
                let answer = autoreleasepool(|_| -> Result<Value, WireError> {
                    if let Some(missing) = &missing {
                        return Err(unavailable_error("The accessibility tree", missing));
                    }
                    if ax.is_none() {
                        ax = Some(Accessibility::new().map_err(|e| WireError {
                            code: codes::PRIVATE_API_UNAVAILABLE.into(),
                            message: e.to_string(),
                            missing: vec![e.name],
                        })?);
                    }
                    let ax = ax.as_ref().expect("set above");
                    let result = match command {
                        Command::AxTree { max_nodes } => {
                            ax.tree(&device.0, max_nodes).and_then(|walk| {
                                serde_json::to_value(walk)
                                    .map_err(|e| AxError::Unavailable(e.to_string()))
                            })
                        }
                        Command::AxFrontmost => ax.frontmost(&device.0).and_then(|app| {
                            serde_json::to_value(app)
                                .map_err(|e| AxError::Unavailable(e.to_string()))
                        }),
                        _ => return Err(failed("not an accessibility command")),
                    };
                    result.map_err(|e| match e {
                        AxError::Api(api) => WireError {
                            code: codes::PRIVATE_API_UNAVAILABLE.into(),
                            message: api.to_string(),
                            missing: vec![api.name],
                        },
                        AxError::Unavailable(why) => WireError::new(codes::AX_UNAVAILABLE, why),
                    })
                });
                let response = match answer {
                    Ok(result) => Response::ok(id, result),
                    Err(error) => Response::err(id, error),
                };
                send_out(&out, &response);
            }
        })
        .expect("spawning the accessibility thread");
    tx
}

fn command_loop(mut session: Session) {
    let mut stdin = std::io::stdin().lock();
    loop {
        let frame = match read_frame(&mut stdin) {
            Ok(Some(frame)) => frame,
            // stdin closed: the app is gone or asked us to stop.
            Ok(None) => finish(&mut session),
            Err(error) => {
                eprintln!("socode-sim-helper: reading a command failed: {error}");
                finish(&mut session);
            }
        };
        let request: Request = match serde_json::from_slice(&frame) {
            Ok(request) => request,
            Err(error) => {
                let id = serde_json::from_slice::<Value>(&frame)
                    .ok()
                    .and_then(|v| v.get("id").and_then(Value::as_u64))
                    .unwrap_or(0);
                send_out(
                    &session.out,
                    &Response::err(id, WireError::new(codes::BAD_REQUEST, error.to_string())),
                );
                continue;
            }
        };
        let id = request.id;
        if matches!(
            request.command,
            Command::AxTree { .. } | Command::AxFrontmost
        ) {
            let _ = session.ax.send((id, request.command));
            continue;
        }
        let shutdown = matches!(request.command, Command::ShutdownHelper);
        let answer = autoreleasepool(|_| handle(&mut session, request.command));
        let response = match answer {
            Ok(result) => Response::ok(id, result),
            Err(error) => Response::err(id, error),
        };
        send_out(&session.out, &response);
        if shutdown {
            finish(&mut session);
        }
    }
}

fn finish(session: &mut Session) -> ! {
    let _ = cancel_input(session);
    session.capture = None;
    session.hid = None;
    std::process::exit(exit::OK as i32);
}

fn failed(message: impl Into<String>) -> WireError {
    WireError::new(codes::FAILED, message)
}

fn bad_request(message: impl Into<String>) -> WireError {
    WireError::new(codes::BAD_REQUEST, message)
}

fn hid_phase(phase: super::helper_ipc::TouchPhase) -> TouchPhase {
    match phase {
        super::helper_ipc::TouchPhase::Begin => TouchPhase::Begin,
        super::helper_ipc::TouchPhase::Move => TouchPhase::Move,
        super::helper_ipc::TouchPhase::End => TouchPhase::End,
    }
}

fn need(session: &Session, feature: &str, what: &str) -> Result<(), WireError> {
    match session.unavailable.get(feature) {
        Some(missing) => Err(unavailable_error(what, missing)),
        None => Ok(()),
    }
}

fn handle(session: &mut Session, command: Command) -> Result<Value, WireError> {
    match command {
        Command::Hello => {
            let (version, build) = frameworks::xcode_version(&session.loaded.developer_dir);
            let hello = Hello {
                protocol: PROTOCOL_VERSION,
                helper_version: env!("CARGO_PKG_VERSION").into(),
                xcode: XcodeInfo {
                    version,
                    build,
                    developer_dir: session.loaded.developer_dir.display().to_string(),
                },
                device: DeviceInfo {
                    udid: session.udid.clone(),
                    name: frameworks::device_string(&session.device.0, c"name"),
                    runtime: frameworks::runtime_name(&session.device.0),
                    state: frameworks::device_string(&session.device.0, c"stateString"),
                },
            };
            let mut value = serde_json::to_value(hello).map_err(|e| failed(e.to_string()))?;
            if !session.unavailable.is_empty() {
                value["unavailable_features"] = json!(session.unavailable);
            }
            Ok(value)
        }
        Command::StartCapture => start_capture(session),
        Command::StopCapture => {
            session.capture = None;
            Ok(json!({}))
        }
        Command::Touch { phase, x, y, edge } => {
            let edge = u32::from(edge.unwrap_or(0));
            touch(session, hid_phase(phase), x, y, edge)?;
            Ok(json!({}))
        }
        Command::MultiTouch {
            phase,
            x1,
            y1,
            x2,
            y2,
        } => {
            hid(session)?
                .multi_touch(hid_phase(phase), (x1, y1), (x2, y2))
                .map_err(failed)?;
            Ok(json!({}))
        }
        Command::Tap { x, y, hold_ms } => {
            touch(session, TouchPhase::Begin, x, y, 0)?;
            std::thread::sleep(Duration::from_millis(hold_ms.min(10_000)));
            touch(session, TouchPhase::End, x, y, 0)?;
            Ok(json!({}))
        }
        Command::Gesture {
            points,
            interval_ms,
        } => {
            gesture(
                session,
                &points,
                Duration::from_millis(interval_ms.clamp(1, 1_000)),
            )?;
            Ok(json!({}))
        }
        Command::Keys {
            frames,
            interval_ms,
        } => {
            need(session, frameworks::FEATURE_KEYBOARD, "Typing")?;
            let interval = Duration::from_millis(interval_ms.clamp(1, 1_000));
            let mut routed = 0usize;
            for (index, frame) in frames.iter().enumerate() {
                if index > 0 {
                    std::thread::sleep(interval);
                }
                if key_through_device_hub(session, frame.down, frame.usage) {
                    routed += 1;
                } else {
                    hid(session)?
                        .key(u32::from(frame.usage), frame.down)
                        .map_err(failed)?;
                }
                if frame.down {
                    if !session.pressed.contains(&frame.usage) {
                        session.pressed.push(frame.usage);
                    }
                } else {
                    session.pressed.retain(|u| *u != frame.usage);
                }
            }
            let mut answer = json!({"sent": frames.len()});
            if routed > 0 {
                answer["device_hub"] = json!(routed);
            }
            Ok(answer)
        }
        Command::CancelInput => cancel_input(session),
        Command::Button { name } => button(session, &name),
        Command::Rotate { orientation } => {
            let code = hid::orientation_code(&orientation)
                .ok_or_else(|| bad_request(format!("unknown orientation {orientation}")))?;
            hid::rotate(&session.device.0, code).map_err(failed)?;
            Ok(json!({"applied": true}))
        }
        Command::MemoryWarning => {
            need(
                session,
                frameworks::FEATURE_MEMORY_WARNING,
                "Simulating a memory warning",
            )?;
            send!(
                objc::ptr(&session.device.0),
                c"simulateMemoryWarning",
                "v@:",
                fn() -> (),
                ()
            )
            .map_err(|e| failed(e.to_string()))?;
            Ok(json!({}))
        }
        Command::ToggleSoftwareKeyboard => {
            press(
                hid(session)?,
                hid::BUTTON_SOFTWARE_KEYBOARD,
                Duration::from_millis(40),
            )?;
            Ok(json!({}))
        }
        Command::DeviceHubState => {
            need(
                session,
                frameworks::FEATURE_DEVICE_HUB_STATE,
                "Reading the Device Hub flag",
            )?;
            let state = darwin_state(&session.device.0)?;
            Ok(json!({"active": state != 0, "state": state}))
        }
        Command::SetDeviceHubState { active } => {
            need(
                session,
                frameworks::FEATURE_DEVICE_HUB_STATE,
                "Changing the Device Hub flag",
            )?;
            set_darwin_state(&session.device.0, u64::from(active))?;
            Ok(json!({}))
        }
        Command::AxTree { .. } | Command::AxFrontmost => {
            Err(failed("accessibility commands run on their own thread"))
        }
        Command::PauseFrames { paused } => {
            let was = session.frames_paused.swap(paused, Ordering::AcqRel);
            if was && !paused {
                // Resume at once: the surface was drawn in place meanwhile.
                let generation = session.last_frame.load(Ordering::Acquire);
                if session.capture.is_some() {
                    session
                        .link
                        .send_frame_ready(generation)
                        .map_err(|e| failed(e.to_string()))?;
                }
            }
            Ok(json!({"paused": paused}))
        }
        Command::Ping => Ok(json!({"pong": true})),
        Command::ShutdownHelper => Ok(json!({})),
    }
}

fn hid_name() -> objc2::rc::Retained<AnyObject> {
    objc::ns_string(crate::ios::simctl::DEVICE_HUB_KEY).expect("an NSString")
}

/// `-[SimDevice darwinNotificationGetState:name:error:]` for the Device Hub
/// flag (open question 11).
fn darwin_state(device: &AnyObject) -> Result<u64, WireError> {
    let name = hid_name();
    let mut state: u64 = 0;
    let mut error: *mut AnyObject = std::ptr::null_mut();
    let ok: Bool = send!(
        objc::ptr(device),
        c"darwinNotificationGetState:name:error:",
        "B@:^Q@^@",
        fn(*mut u64, *mut AnyObject, *mut *mut AnyObject) -> Bool,
        (&mut state, objc::ptr(&name), &mut error)
    )
    .map_err(|e| failed(e.to_string()))?;
    if ok.as_bool() {
        Ok(state)
    } else {
        Err(failed(objc::error_text(error)))
    }
}

fn set_darwin_state(device: &AnyObject, state: u64) -> Result<(), WireError> {
    let name = hid_name();
    let mut error: *mut AnyObject = std::ptr::null_mut();
    let ok: Bool = send!(
        objc::ptr(device),
        c"darwinNotificationSetState:name:error:",
        "B@:Q@^@",
        fn(u64, *mut AnyObject, *mut *mut AnyObject) -> Bool,
        (state, objc::ptr(&name), &mut error)
    )
    .map_err(|e| failed(e.to_string()))?;
    if ok.as_bool() {
        Ok(())
    } else {
        Err(failed(objc::error_text(error)))
    }
}

fn hid(session: &mut Session) -> Result<&Hid, WireError> {
    if session.hid.is_none() {
        let hid = Hid::new(session.loaded, &session.device.0).map_err(|e| WireError {
            code: codes::PRIVATE_API_UNAVAILABLE.into(),
            message: e.to_string(),
            missing: vec![e.name],
        })?;
        session.hid = Some(hid);
    }
    let size = session.screen_size.load(Ordering::Acquire);
    let hid = session.hid.as_ref().expect("set above");
    if size != 0 {
        hid.set_screen((size >> 32) as u32, size as u32);
    }
    Ok(hid)
}

fn touch(
    session: &mut Session,
    phase: TouchPhase,
    x: f64,
    y: f64,
    edge: u32,
) -> Result<(), WireError> {
    if std::env::var_os("SOCODE_SIM_HELPER_TRACE").is_some() {
        eprintln!("socode-sim-helper: touch {phase:?} ({x:.4}, {y:.4}) edge {edge}");
    }
    hid(session)?.touch(phase, x, y, edge).map_err(failed)?;
    session.touching = match phase {
        TouchPhase::End => None,
        _ => Some((x, y, edge)),
    };
    Ok(())
}

/// One finger along `points`, `interval` apart; the end at least
/// [`GESTURE_END_DELAY`] after the last move.
fn gesture(
    session: &mut Session,
    points: &[TouchPoint],
    interval: Duration,
) -> Result<(), WireError> {
    if points.len() < 2 {
        return Err(bad_request("a gesture needs at least two points"));
    }
    for (index, point) in points.iter().enumerate() {
        if index > 0 {
            std::thread::sleep(if point.phase == Phase::End {
                interval.max(GESTURE_END_DELAY)
            } else {
                interval
            });
        }
        let phase = match point.phase {
            Phase::Begin => TouchPhase::Begin,
            Phase::Move => TouchPhase::Move,
            Phase::End => TouchPhase::End,
        };
        touch(
            session,
            phase,
            point.x,
            point.y,
            u32::from(point.edge.unwrap_or(0)),
        )?;
    }
    // A gesture that did not end is ended where it stopped.
    if let Some((x, y, edge)) = session.touching {
        std::thread::sleep(GESTURE_END_DELAY);
        touch(session, TouchPhase::End, x, y, edge)?;
    }
    Ok(())
}

/// C9: releases every pressed key (newest first) and ends a live touch.
fn cancel_input(session: &mut Session) -> Result<Value, WireError> {
    let pressed = std::mem::take(&mut session.pressed);
    let touching = session.touching.take();
    if pressed.is_empty() && touching.is_none() {
        return Ok(json!({"released": 0}));
    }
    for frame in crate::keyboard::release_frames(&pressed) {
        if !key_through_device_hub(session, false, frame.usage) {
            let _ = hid(session)?.key(u32::from(frame.usage), false);
        }
    }
    let hid = hid(session)?;
    if let Some((x, y, edge)) = touching {
        let _ = hid.touch(TouchPhase::End, x, y, edge);
    }
    Ok(json!({"released": pressed.len() + usize::from(touching.is_some())}))
}

/// The Device Hub keyboard route of Xcode 27 and later (F1): made once,
/// when `DeviceHub.app` exists and the runtime's name is known.
fn make_keyboard_route(session: &Session) -> Option<DeviceHubKeyboard<MacSystem>> {
    if hub_keys::disabled_by(std::env::var(hub_keys::ENV_DISABLE).ok().as_deref()) {
        return None;
    }
    let developer_dir = &session.loaded.developer_dir;
    let (version, _) = frameworks::xcode_version(developer_dir);
    if hub_keys::xcode_major(version.as_deref(), None) < hub_keys::MIN_XCODE_MAJOR {
        return None;
    }
    let app = hub_keys::device_hub_app(developer_dir).filter(|app| app.exists())?;
    let name = frameworks::device_string(&session.device.0, c"name")?;
    let runtime = frameworks::runtime_name(&session.device.0).filter(|r| !r.is_empty())?;
    Some(DeviceHubKeyboard::new(
        MacSystem::new(&app),
        &name,
        &runtime,
    ))
}

/// Sends a key through Device Hub when its route takes it; false means
/// Indigo sends it.
fn key_through_device_hub(session: &mut Session, down: bool, usage: u16) -> bool {
    if session.keyboard_route.is_none() {
        session.keyboard_route = Some(make_keyboard_route(session));
    }
    let Some(Some(route)) = session.keyboard_route.as_mut() else {
        return false;
    };
    let before = route.unavailable().map(str::to_string);
    let sent = route.send(down, u32::from(usage));
    if !sent && route.unavailable().map(str::to_string) != before {
        if let Some(reason) = route.unavailable() {
            eprintln!("socode-sim-helper: Device Hub keyboard unavailable: {reason}; using Indigo");
        }
    }
    sent
}

fn press(hid: &Hid, source: i32, hold: Duration) -> Result<(), WireError> {
    hid.button(source, true).map_err(failed)?;
    std::thread::sleep(hold);
    hid.button(source, false).map_err(failed)
}

/// The chrome's buttons for this device type (C12), read once.
fn chrome_inputs(session: &mut Session) -> &[ChromeInput] {
    if session.chrome.is_none() {
        let bundle = (|| {
            let device_type: *mut AnyObject = send!(
                objc::ptr(&session.device.0),
                c"deviceType",
                "@@:",
                fn() -> *mut AnyObject,
                ()
            )
            .ok()?;
            // SAFETY: a valid object or null.
            (!device_type.is_null())
                .then(|| frameworks::device_string(unsafe { &*device_type }, c"bundlePath"))
                .flatten()
        })();
        let inputs = match bundle {
            Some(bundle) => {
                chrome::inputs_for_device_type(std::path::Path::new(&bundle), super::plist::read)
            }
            None => chrome::default_inputs(),
        };
        session.chrome = Some(inputs);
    }
    session.chrome.as_deref().unwrap_or_default()
}

fn button(session: &mut Session, name: &str) -> Result<Value, WireError> {
    match name {
        // Round 2 (R1): a device with a home button (its chrome lists one)
        // gets the Indigo home press, a Face ID device the home gesture;
        // both close an open app switcher, which relaunching SpringBoard
        // does not. (The Indigo press only looked dropped while Device Hub
        // held the simulator's input.) SpringBoard's relaunch stays the
        // fallback without a HID client.
        "home" => {
            let has_button = chrome::find(chrome_inputs(session), "home").is_some();
            let available = hid(session).map(|_| ());
            match available {
                Ok(()) if has_button => {
                    press(hid(session)?, hid::BUTTON_HOME, Duration::from_millis(40))?
                }
                Ok(()) => swipe_home(session)?,
                Err(error) => {
                    eprintln!(
                        "socode-sim-helper: home without HID ({}); relaunching SpringBoard",
                        error.message
                    );
                    relaunch_springboard(session)?;
                }
            }
        }
        "swipe_home" => swipe_home(session)?,
        "app_switcher" => {
            let hid = hid(session)?;
            press(hid, hid::BUTTON_HOME, Duration::from_millis(40))?;
            std::thread::sleep(Duration::from_millis(150));
            press(hid, hid::BUTTON_HOME, Duration::from_millis(40))?;
        }
        "lock" => press(hid(session)?, hid::BUTTON_LOCK, Duration::from_millis(40))?,
        "side_button" => press(hid(session)?, hid::BUTTON_SIDE, Duration::from_millis(40))?,
        "siri" => press(hid(session)?, hid::BUTTON_SIRI, Duration::from_millis(300))?,
        "software_keyboard" => press(
            hid(session)?,
            hid::BUTTON_SOFTWARE_KEYBOARD,
            Duration::from_millis(40),
        )?,
        other => {
            need(
                session,
                frameworks::FEATURE_HARDWARE_BUTTONS,
                "Hardware buttons",
            )?;
            let Some(input) = chrome::find(chrome_inputs(session), other).cloned() else {
                return Err(WireError::new(
                    codes::UNSUPPORTED,
                    format!("this simulator has no {other} button"),
                ));
            };
            let hid = hid(session)?;
            hid.hid_button(input.usage_page, input.usage, true)
                .map_err(failed)?;
            std::thread::sleep(HID_BUTTON_HOLD);
            hid.hid_button(input.usage_page, input.usage, false)
                .map_err(failed)?;
        }
    }
    Ok(json!({}))
}

/// The home-indicator swipe, along the screen's orientation.
fn swipe_home(session: &mut Session) -> Result<(), WireError> {
    let orientation = session.capture.as_ref().and_then(Capture::orientation);
    let steps = hid::swipe_home_steps(orientation);
    for (index, step) in steps.iter().enumerate() {
        if index > 0 {
            std::thread::sleep(Duration::from_millis(16));
        }
        touch(session, step.phase, step.x, step.y, step.edge)?;
    }
    Ok(())
}

fn relaunch_springboard(session: &Session) -> Result<(), WireError> {
    let status = std::process::Command::new("/usr/bin/xcrun")
        .args(["simctl", "launch", &session.udid, "com.apple.springboard"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| failed(e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(failed(format!(
            "simctl launch SpringBoard failed: {status}"
        )))
    }
}

fn send_config(out: &Out, (width, height, orientation): (u32, u32, u32)) {
    send_out(
        out,
        &Event::Config {
            width,
            height,
            orientation,
        },
    );
}

fn start_capture(session: &mut Session) -> Result<Value, WireError> {
    if session.capture.is_none() {
        let link = session.link.clone();
        let out = session.out.clone();
        let paused = session.frames_paused.clone();
        let last_frame = session.last_frame.clone();
        let screen_size = session.screen_size.clone();
        let mut logged = false;
        let mut config = (0u32, 0u32, 0u32);
        let sink = Box::new(move |event: &CaptureEvent<'_>| {
            let result = match event {
                CaptureEvent::Surface {
                    surface,
                    generation,
                } => {
                    if !logged {
                        logged = true;
                        eprintln!(
                            "socode-sim-helper: first frame: {} ({} bytes per row)",
                            fourcc(surface.pixel_format()),
                            surface.bytes_per_row()
                        );
                    }
                    let result = link.send_surface(surface, *generation).map(|_| ());
                    config.0 = surface.width() as u32;
                    config.1 = surface.height() as u32;
                    screen_size.store(
                        (u64::from(config.0) << 32) | u64::from(config.1),
                        Ordering::Release,
                    );
                    send_config(&out, config);
                    result
                }
                CaptureEvent::Frame { generation } => {
                    last_frame.store(*generation, Ordering::Release);
                    if paused.load(Ordering::Acquire) {
                        Ok(())
                    } else {
                        link.send_frame_ready(*generation).map(|_| ())
                    }
                }
                CaptureEvent::Properties { orientation, .. } => {
                    if let Some(orientation) = orientation {
                        config.2 = *orientation;
                        send_config(&out, config);
                    }
                    Ok(())
                }
            };
            match result {
                Ok(()) => {}
                Err(SendError::AppGone) => std::process::exit(exit::OK as i32),
                Err(error) => {
                    eprintln!("socode-sim-helper: sending a frame failed: {error}");
                    send_out(
                        &out,
                        &Event::CaptureError {
                            code: codes::FAILED.into(),
                            message: error.to_string(),
                        },
                    );
                }
            }
        });
        let capture =
            Capture::start(session.loaded, &session.device.0, sink).map_err(|e| match e {
                CaptureError::Api(api) => WireError {
                    code: codes::PRIVATE_API_UNAVAILABLE.into(),
                    message: api.to_string(),
                    missing: vec![api.name],
                },
                CaptureError::NotBooted(state) => WireError::new(
                    codes::DEVICE_NOT_BOOTED,
                    format!("Simulator {} is not booted (state: {state}).", session.udid),
                ),
                CaptureError::FramebufferMissing(why) => {
                    WireError::new(codes::FRAMEBUFFER_MISSING, why)
                }
            })?;
        session.capture = Some(capture);
    }
    // Open the HID client now: the guest can drop the first message sent
    // right after the client connects, which would lose a first tap.
    if let Err(error) = hid(session) {
        eprintln!("socode-sim-helper: touch input is unavailable: {error}");
    }
    let capture = session.capture.as_ref().expect("set above");
    let Some(info) = capture.wait_first(Duration::from_secs(5)) else {
        session.capture = None;
        return Err(WireError::new(
            codes::FRAMEBUFFER_MISSING,
            "No framebuffer arrived within 5 s.",
        ));
    };
    let info = capture.current().unwrap_or(info);
    serde_json::to_value(CaptureInfo {
        width: info.width,
        height: info.height,
        scale: None,
        orientation: capture.orientation(),
        pixel_format: fourcc(info.pixel_format),
        bytes_per_row: info.bytes_per_row,
    })
    .map_err(|e| failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_serve_arguments() {
        assert_eq!(
            ServeArgs::parse(&strings(&[
                "--udid",
                "U",
                "--rendezvous",
                "N",
                "--protocol",
                "1"
            ])),
            Ok(ServeArgs {
                udid: "U".into(),
                rendezvous: "N".into()
            })
        );
        assert!(ServeArgs::parse(&strings(&["--udid", "U"])).is_err());
        assert!(ServeArgs::parse(&strings(&["--udid"])).is_err());
        assert!(ServeArgs::parse(&strings(&[
            "--udid",
            "U",
            "--rendezvous",
            "N",
            "--protocol",
            "2"
        ]))
        .is_err());
        assert!(ServeArgs::parse(&strings(&["--bogus"])).is_err());
    }
}
