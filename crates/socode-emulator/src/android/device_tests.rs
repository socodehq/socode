//! End-to-end checks on real AVDs, run by hand one at a time (each boots its
//! AVD; two at once would fight over it):
//!
//! ```text
//! cargo nextest run --manifest-path crates/socode-gpui/Cargo.toml \
//!   -p socode-emulator --all-features --lib --run-ignored only -j 1 \
//!   -E 'test(/android::device_tests::/)'
//! ```
//!
//! Each test needs the AVD it names (Android Studio's Device Manager) and the
//! SDK in `~/Library/Android/sdk` or `ANDROID_HOME`. A test boots the AVD
//! by name when it is not running and shuts it down at the end; an AVD that
//! was already running is left running. They are split by area so each stays
//! under nextest's 120 s limit; `SOCODE_EMULATOR_PROBE=1` logs the stream
//! start.

use super::backend::{AndroidBackend, AndroidConfig};
use super::scrcpy::server::AudioSource;
use super::scrcpy::session::AudioStatus;
use super::sdk::AndroidEnv;
use crate::contract::{
    AxNode, Button, DeviceId, DeviceState, EmulatorBackend, FormFactor, InputEvent, LogQuery,
    Orientation, Phase, StopScope, TouchPoint, PIXEL_FORMAT_NV12_FULL,
};
use crate::error::ErrorCode;
use std::time::{Duration, Instant};

fn backend() -> AndroidBackend {
    let data_dir = std::env::temp_dir().join(format!("socode-android-it-{}", std::process::id()));
    AndroidBackend::new(AndroidConfig {
        env: AndroidEnv::from_process(),
        data_dir: Some(data_dir),
    })
}

fn wait_until<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn walk<'a>(nodes: &'a [AxNode], out: &mut Vec<&'a AxNode>) {
    for node in nodes {
        out.push(node);
        walk(&node.children, out);
    }
}

fn flat(nodes: &[AxNode]) -> Vec<AxNode> {
    let mut out = Vec::new();
    walk(nodes, &mut out);
    out.into_iter().cloned().collect()
}

fn find(
    backend: &AndroidBackend,
    device: &DeviceId,
    pred: impl Fn(&AxNode) -> bool,
) -> Option<AxNode> {
    match backend.accessibility(device, 500) {
        Ok(tree) => flat(&tree).into_iter().find(|n| pred(n)),
        Err(err) => {
            log("ax error", &err);
            None
        }
    }
}

fn center(node: &AxNode) -> (f64, f64) {
    (
        node.frame.x + node.frame.width / 2.0,
        node.frame.y + node.frame.height / 2.0,
    )
}

fn log(step: &str, detail: impl std::fmt::Display) {
    eprintln!("[android-it] {step}: {detail}");
}

/// Boots `avd` by name (unless it runs), runs `work`, and shuts down what it
/// booted.
fn with_device(avd: &str, work: fn(&AndroidBackend, &DeviceId)) {
    let backend = backend();
    let availability = backend.availability();
    assert!(availability.available, "{availability:?}");
    let listed = backend.list_devices().unwrap();
    assert!(
        listed
            .iter()
            .any(|d| d.id.avd_name() == Some(avd) || d.name == avd),
        "{avd} is not listed: {listed:?}"
    );

    // Boot by AVD name.
    let started = Instant::now();
    let outcome = backend.ensure_booted(avd).expect("boot");
    log(
        "boot",
        format!("{:?} in {:.1} s", outcome, started.elapsed().as_secs_f64()),
    );
    let device = outcome.device.clone();
    assert!(device.0.starts_with("emulator-"));
    assert!(backend.owns(&device.0));
    assert_eq!(
        backend.resolve(avd).unwrap(),
        device,
        "A29: the AVD name maps to its serial"
    );
    let row = backend
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == device)
        .unwrap();
    assert_eq!(row.state, DeviceState::Booted);
    assert_eq!(row.name, avd);
    log("device", format!("{row:?}"));

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        work(&backend, &device);
    }));

    if outcome.booted_by_socode {
        let started = Instant::now();
        backend.shutdown(&device).expect("shutdown");
        log(
            "shutdown",
            format!("{:.1} s", started.elapsed().as_secs_f64()),
        );
        let ids = backend.running_device_ids().unwrap();
        assert!(!ids.contains(&device));
    } else {
        backend.stop_session(&device, StopScope::default());
        log("shutdown", "skipped: the AVD was running before the test");
    }
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

/// Stream, AX, tap, Back, swipe, scroll, stop.
fn screen(backend: &AndroidBackend, device: &DeviceId) {
    let api: u32 = backend
        .exec(device, "getprop ro.build.version.sdk")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    log("api", api);

    // Stream to decoded NV12 frames.
    let started = Instant::now();
    let info = backend.start_session(device).expect("start_session");
    log(
        "stream",
        format!("{info:?} in {:.1} s", started.elapsed().as_secs_f64()),
    );
    assert!(backend.session_alive(&info));
    let again = backend.start_session(device).unwrap();
    assert_eq!(again, info, "a second start reuses the stream");
    let frames = backend.frame_source(device).expect("frame source");
    let frame = frames.latest().expect("a first frame");
    assert_eq!(frame.buffer.pixel_format(), PIXEL_FORMAT_NV12_FULL);
    let session = backend.session(device).unwrap();
    let (vw, vh) = session.video_size().unwrap();
    log(
        "frame",
        format!(
            "buffer {}x{}, video {vw}x{vh}, device {:?}",
            frame.buffer.width(),
            frame.buffer.height(),
            session.device_name
        ),
    );
    assert_eq!((frame.buffer.width(), frame.buffer.height()), (vw, vh));
    let generation = frames.generation();
    assert!(
        frames.wait_newer(generation, Duration::from_secs(3)) > generation,
        "frames keep coming"
    );

    // Home, then Settings.
    backend.button(device, Button::Home).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    // A fresh Settings task starts at its main list (D26 force-stop).
    backend.force_stop(device, "com.android.settings").unwrap();
    // Settings search lives in its own package and task.
    let _ = backend.force_stop(device, "com.google.android.settings.intelligence");
    backend
        .launch(device, "com.android.settings", None, &[])
        .expect("launch Settings");
    let entry = wait_until(Duration::from_secs(30), || {
        find(backend, device, |n| n.label == "Network & internet")
    })
    .expect("Settings shows its list");
    log("ax", format!("{entry:?}"));
    let tree = backend.accessibility_tree(device, 500).unwrap();
    log(
        "ax count",
        format!("{} nodes, screen {:?}", tree.node_count, tree.screen),
    );
    let capped = backend.accessibility_tree(device, 5).unwrap();
    assert!(capped.truncated && capped.node_count == 5);

    // Tap an entry, then Back. A device that just booted is busy; let the
    // launch animation end first.
    std::thread::sleep(Duration::from_millis(1000));
    let (x, y) = center(&entry);
    backend.tap(device, x, y).unwrap();
    let inside = wait_until(Duration::from_secs(15), || {
        find(backend, device, |n| {
            n.label == "Internet" || n.label == "Bluetooth"
        })
    });
    log("tap", format!("{:?}", inside.as_ref().map(|n| &n.label)));
    assert!(inside.is_some(), "the tap opened the entry");
    backend.button(device, Button::Back).unwrap();
    wait_until(Duration::from_secs(5), || {
        find(backend, device, |n| n.label == entry.label)
    })
    .expect("Back returned");

    // Swipe up: the first entry moves up or away.
    let before = find(backend, device, |n| n.label == entry.label).unwrap();
    backend
        .gesture(
            device,
            &[
                TouchPoint::new(Phase::Begin, 0.5, 0.8),
                TouchPoint::new(Phase::Move, 0.5, 0.5),
                TouchPoint::new(Phase::End, 0.5, 0.3),
            ],
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let after = find(backend, device, |n| n.label == entry.label);
    log(
        "swipe",
        format!(
            "{:?} -> {:?}",
            before.frame.y,
            after.as_ref().map(|n| n.frame.y)
        ),
    );
    assert!(after.is_none_or(|n| n.frame.y < before.frame.y - 0.05));

    // Scroll sign (open question 16): a host delta of +200 px (content
    // moves down, showing what is above) must scroll back to the top.
    backend.scroll(device, 0.5, 0.5, 0.0, 200.0).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let top = find(backend, device, |n| n.label == entry.label);
    log(
        "scroll +200",
        format!("{:?}", top.as_ref().map(|n| n.frame.y)),
    );
    assert!(
        top.as_ref()
            .is_some_and(|n| (n.frame.y - before.frame.y).abs() < 0.02),
        "a positive host delta scrolls toward the top"
    );
    backend.scroll(device, 0.5, 0.5, 0.0, -200.0).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let down = find(backend, device, |n| n.label == entry.label);
    log(
        "scroll -200",
        format!("{:?}", down.as_ref().map(|n| n.frame.y)),
    );
    assert!(down.is_none_or(|n| n.frame.y < before.frame.y - 0.05));

    // Stop: the stream ends, the frame source says disconnected.
    backend.stop_session(device, StopScope::default());
    assert!(frames.is_disconnected());
    assert!(!backend.session_alive(&info));
    assert!(backend.frame_source(device).is_none());
}

/// Rotate, deep link, logcat, screenshot, exec, panels.
fn system(backend: &AndroidBackend, device: &DeviceId) {
    backend.start_session(device).expect("start_session");
    let session = backend.session(device).unwrap();
    let frames = backend.frame_source(device).unwrap();
    // Rotate (open question 15): the next session packet is landscape. The
    // phone launcher is portrait-only, so rotate inside Settings.
    backend
        .launch(device, "com.android.settings", None, &[])
        .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let sessions = session.video_sessions();
    backend.rotate(device, Orientation::LandscapeLeft).unwrap();
    let size = session.wait_video_session(sessions, Duration::from_secs(10));
    log("rotate landscape_left", format!("{size:?}"));
    let orientation = backend
        .exec(device, "dumpsys input | grep -m 2 -i SurfaceOrientation; dumpsys window displays | grep -m 1 mCurrentRotation")
        .unwrap();
    log("dumpsys input", orientation.replace('\n', " | "));
    let (w, h) = size.expect("a new session packet after rotation");
    assert!(w > h, "landscape video");
    let frames_size = wait_until(Duration::from_secs(5), || {
        frames.size().filter(|(fw, fh)| fw > fh)
    });
    assert!(frames_size.is_some(), "decoded frames follow the rotation");
    // A tap still maps into the rotated video.
    backend.tap(device, 0.5, 0.5).unwrap();
    let sessions = session.video_sessions();
    backend.rotate(device, Orientation::Portrait).unwrap();
    let size = session
        .wait_video_session(sessions, Duration::from_secs(10))
        .unwrap();
    assert!(size.1 > size.0, "portrait again");
    assert_eq!(backend.user_rotation(device).unwrap(), 0);

    // Deep link.
    let opened = backend.open_url(device, "https://example.com/socode");
    log("open_url", format!("{opened:?}"));
    opened.expect("open_url");
    backend.button(device, Button::Home).unwrap();

    // Logcat.
    let entries = backend
        .logs(
            device,
            &LogQuery {
                lines: 50,
                app: None,
                min_level: None,
                since: None,
            },
        )
        .unwrap();
    log(
        "logcat",
        format!("{} entries, last {:?}", entries.len(), entries.last()),
    );
    assert!(!entries.is_empty() && entries.len() <= 50);
    assert!(entries.iter().any(|e| e.level.is_some() && e.tag.is_some()));
    let recent = backend
        .logs(
            device,
            &LogQuery {
                lines: 2000,
                app: None,
                min_level: Some('W'),
                since: Some(Duration::from_secs(120)),
            },
        )
        .unwrap();
    assert!(recent
        .iter()
        .all(|e| matches!(e.level.as_deref(), Some("W" | "E" | "F") | None)));
    backend
        .launch(device, "com.android.settings", None, &[])
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let app_logs = backend
        .logs(
            device,
            &LogQuery {
                lines: 20,
                app: Some("com.android.settings".into()),
                min_level: None,
                since: None,
            },
        )
        .unwrap();
    log("logcat app", app_logs.len());

    // Screenshot fallback and exec.
    let shot = backend.screenshot(device).unwrap();
    log(
        "screenshot",
        format!("{}x{} {} bytes", shot.width, shot.height, shot.bytes.len()),
    );
    assert_eq!(shot.mime, "image/png");
    let out = backend.exec(device, "printf ok; exit 3").unwrap();
    assert!(
        out.starts_with("ok") && out.contains("[exit status 3]"),
        "{out}"
    );

    // Panels (D25) and list of third-party packages (D26).
    backend
        .panel(device, super::backend::Panel::Notifications)
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    backend
        .panel(device, super::backend::Panel::Collapse)
        .unwrap();
    log(
        "packages",
        format!("{:?}", backend.list_packages(device).unwrap()),
    );
    assert!(backend.input_blocked(device).is_none());

    backend.stop_session(device, StopScope::default());
}

/// Type ASCII and Unicode, paste and key frames into a text field.
fn typing(backend: &AndroidBackend, device: &DeviceId) {
    backend.start_session(device).expect("start_session");
    // Type into the Settings search field: ASCII, then Unicode, then paste.
    // A fresh Settings task starts at its main list, whose search bar opens
    // the search field.
    backend.button(device, Button::Home).unwrap();
    backend.force_stop(device, "com.android.settings").unwrap();
    let _ = backend.force_stop(device, "com.google.android.settings.intelligence");
    backend
        .launch(device, "com.android.settings", None, &[])
        .unwrap();
    let bar = wait_until(Duration::from_secs(30), || {
        find(backend, device, |n| {
            n.label.to_lowercase().contains("search")
                || n.id.as_deref().is_some_and(|id| id.contains("search"))
        })
    })
    .expect("a search bar");
    let (x, y) = center(&bar);
    backend.tap(device, x, y).unwrap();
    let field = wait_until(Duration::from_secs(30), || {
        find(backend, device, |n| n.role == "EditText")
    })
    .expect("a search field");
    let (fx, fy) = center(&field);
    backend.tap(device, fx, fy).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let method = backend.type_text_method(device, "wifi 42").unwrap();
    assert_eq!(method, "inject_text");
    let typed = wait_until(Duration::from_secs(5), || {
        find(backend, device, |n| {
            n.role == "EditText" && n.value.contains("wifi 42")
        })
    });
    log(
        "type ascii",
        format!("{:?}", typed.as_ref().map(|n| &n.value)),
    );
    assert!(typed.is_some());
    let method = backend.type_text_method(device, " café ş 😀").unwrap();
    log("type unicode method", method);
    let typed = wait_until(Duration::from_secs(5), || {
        find(backend, device, |n| {
            n.role == "EditText" && n.value.contains("café ş")
        })
    });
    log(
        "type unicode",
        format!("{:?}", typed.as_ref().map(|n| &n.value)),
    );
    assert!(typed.is_some(), "Unicode reached the field");

    // Paste through the tab's input sink.
    let sink = backend.input_sink(device).expect("input sink");
    sink.send(InputEvent::Paste {
        text: " pasted✓".into(),
    })
    .unwrap();
    let pasted = wait_until(Duration::from_secs(5), || {
        find(backend, device, |n| {
            n.role == "EditText" && n.value.contains("pasted✓")
        })
    });
    log("paste", format!("{:?}", pasted.as_ref().map(|n| &n.value)));
    assert!(pasted.is_some());
    // Key frames through the sink: Backspace (HID 42) removes the check mark.
    sink.send(InputEvent::Key {
        frame: crate::contract::KeyFrame::down(42),
    })
    .unwrap();
    sink.send(InputEvent::Key {
        frame: crate::contract::KeyFrame::up(42),
    })
    .unwrap();
    let erased = wait_until(Duration::from_secs(5), || {
        find(backend, device, |n| {
            n.role == "EditText" && n.value.ends_with("pasted")
        })
    });
    log(
        "backspace",
        format!("{:?}", erased.as_ref().map(|n| &n.value)),
    );
    assert!(erased.is_some());
    sink.send(InputEvent::ReleaseAll).unwrap();
    backend.button(device, Button::Home).unwrap();

    backend.stop_session(device, StopScope::default());
}

/// L7 and R2: form factor, audio off by default, audio on through a
/// transparent restart (same frame source and input sink), PCM that is not
/// silence while a ringtone plays, mute, audio off again, and a second
/// display (an overlay display the test adds and removes).
fn media(backend: &AndroidBackend, device: &DeviceId) {
    let row = backend
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| &d.id == device)
        .unwrap();
    log("form factor", row.form_factor.as_str());
    assert_eq!(row.form_factor, FormFactor::Phone);

    // Audio is off by default: the server is not asked for it.
    let info = backend.start_session(device).expect("start_session");
    let session = backend.session(device).unwrap();
    assert!(!session.options.audio);
    assert_eq!(session.audio_status(), AudioStatus::Off);
    let frames = backend.frame_source(device).unwrap();
    let sink = backend.input_sink(device).unwrap();

    // Muted first, so nothing plays out loud on this Mac.
    backend.set_audio_muted(device, true).unwrap();
    let started = Instant::now();
    backend.set_audio(device, true).expect("audio on");
    log(
        "audio on",
        format!("restart in {:.1} s", started.elapsed().as_secs_f64()),
    );
    let restarted = backend.session(device).unwrap();
    assert!(restarted.options.audio);
    assert_eq!(
        restarted.options.audio_source,
        AudioSource::Playback,
        "Android 13+ captures playback"
    );
    assert!(restarted.scid != session.scid, "a new server");
    assert!(session.is_closed(), "the old stream closed");
    assert!(!frames.is_disconnected(), "the restart is not a disconnect");
    let generation = frames.generation();
    assert!(
        frames.wait_newer(generation, Duration::from_secs(3)) > generation,
        "frames keep coming into the same source"
    );
    assert!(std::sync::Arc::ptr_eq(
        &sink,
        &backend.input_sink(device).unwrap()
    ));
    assert!(backend.session_alive(&backend.start_session(device).unwrap()));
    assert_ne!(info, backend.start_session(device).unwrap());
    let status = wait_until(Duration::from_secs(10), || {
        let status = restarted.audio_status();
        (status != AudioStatus::Starting).then_some(status)
    })
    .expect("the server answers the audio request");
    log("audio status", format!("{status:?}"));
    assert_eq!(status, AudioStatus::Playing);
    let player = restarted.audio_player().expect("a player");
    assert!(player.is_muted());
    log(
        "audio output",
        format!(
            "playing out: {}, error: {:?}",
            player.is_playing_out(),
            player.output_error()
        ),
    );
    // A ringtone through the audio preview player.
    let ringtone = backend
        .exec(device, "ls /product/media/audio/ringtones/ /system/media/audio/ringtones/ 2>/dev/null | grep -m1 '\\.ogg$'")
        .unwrap();
    let ringtone = ringtone.trim();
    log("ringtone", ringtone);
    let dir = if backend
        .exec(
            device,
            &format!("ls /product/media/audio/ringtones/{ringtone}"),
        )
        .is_ok_and(|out| !out.contains("No such file"))
    {
        "/product/media/audio/ringtones"
    } else {
        "/system/media/audio/ringtones"
    };
    player.take_peak();
    let before = player.stats();
    backend
        .exec(
            device,
            &format!(
                "am start -a android.intent.action.VIEW -t audio/ogg -d file://{dir}/{ringtone}"
            ),
        )
        .unwrap();
    let peak = wait_until(Duration::from_secs(20), || {
        let peak = player.take_peak();
        (peak > 1000).then_some(peak)
    });
    let after = player.stats();
    log(
        "audio stats",
        format!("{before:?} -> {after:?}, peak {peak:?}"),
    );
    assert!(
        after.frames_received > before.frames_received + 4_800,
        "PCM keeps arriving"
    );
    assert!(peak.is_some(), "the ringtone is not silence");
    if player.is_playing_out() {
        assert!(
            after.frames_played > before.frames_played,
            "the output pulls"
        );
    }
    let audio = backend.audio(device).unwrap();
    assert!(audio.enabled && audio.muted);
    backend.set_audio_muted(device, false).unwrap();
    assert!(!player.is_muted(), "mute needs no restart");
    backend.set_audio_muted(device, true).unwrap();
    let _ = backend.exec(device, "input keyevent 4");
    let _ = backend.force_stop(device, "com.google.android.apps.youtube.music");

    // Audio off again.
    backend.set_audio(device, false).unwrap();
    let off = backend.session(device).unwrap();
    assert!(!off.options.audio);
    assert_eq!(off.audio_status(), AudioStatus::Off);
    assert!(restarted.is_closed());
    assert!(player.is_muted());

    // Displays: the main one, then an overlay display.
    let displays = backend.displays(device).expect("displays");
    log("displays", format!("{displays:?}"));
    assert_eq!(displays[0].id, 0);
    assert!(displays[0].size.is_some());
    assert_eq!(
        backend.set_display(device, 4242).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    backend
        .exec(
            device,
            "settings put global overlay_display_devices 720x480/142",
        )
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let overlay = wait_until(Duration::from_secs(10), || {
            backend
                .displays(device)
                .ok()?
                .into_iter()
                .find(|d| d.id != 0)
        })
        .expect("the overlay display is listed");
        log("overlay", format!("{overlay:?}"));
        let before = off.video_sessions();
        backend
            .set_display(device, overlay.id)
            .expect("switch display");
        assert_eq!(backend.display_id(device).unwrap(), overlay.id);
        let on_overlay = backend.session(device).unwrap();
        assert_eq!(on_overlay.options.display_id, overlay.id);
        let size = on_overlay.video_size().unwrap();
        log("overlay video", format!("{size:?} (was session {before})"));
        assert_eq!(size, (720, 480));
        let frame = frames.latest().unwrap();
        assert_eq!((frame.buffer.width(), frame.buffer.height()), size);
        // Input goes to that display.
        backend.tap(device, 0.5, 0.5).expect("tap on the overlay");
        backend.set_display(device, 0).unwrap();
        let main = backend.session(device).unwrap().video_size().unwrap();
        log("main video", format!("{main:?}"));
        assert!(main.1 > main.0, "the phone's portrait screen again");
    }));
    let _ = backend.exec(device, "settings delete global overlay_display_devices");
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
    backend.stop_session(device, StopScope::default());
    assert_eq!(
        backend.display_id(device).unwrap(),
        0,
        "choices end with the session"
    );
}

#[test]
#[ignore = "needs the Pixel_4_XL_API_33 AVD"]
fn pixel_4_xl_api_33_media() {
    with_device("Pixel_4_XL_API_33", media);
}

#[test]
#[ignore = "needs the diavo_api36 AVD"]
fn diavo_api36_media() {
    with_device("diavo_api36", media);
}

#[test]
#[ignore = "needs the Pixel_4_XL_API_33 AVD"]
fn pixel_4_xl_api_33_screen() {
    with_device("Pixel_4_XL_API_33", screen);
}

#[test]
#[ignore = "needs the Pixel_4_XL_API_33 AVD"]
fn pixel_4_xl_api_33_system() {
    with_device("Pixel_4_XL_API_33", system);
}

#[test]
#[ignore = "needs the Pixel_4_XL_API_33 AVD"]
fn pixel_4_xl_api_33_typing() {
    with_device("Pixel_4_XL_API_33", typing);
}

#[test]
#[ignore = "needs the diavo_api36 AVD"]
fn diavo_api36_screen() {
    with_device("diavo_api36", screen);
}

#[test]
#[ignore = "needs the diavo_api36 AVD"]
fn diavo_api36_system() {
    with_device("diavo_api36", system);
}

#[test]
#[ignore = "needs the diavo_api36 AVD"]
fn diavo_api36_typing() {
    with_device("diavo_api36", typing);
}

/// Two parallel boots of one AVD launch it once (A3).
#[test]
#[ignore = "needs the Pixel_4_XL_API_33 AVD, not running"]
fn concurrent_boots_share_one_launch() {
    let backend = std::sync::Arc::new(backend());
    let threads: Vec<_> = (0..3)
        .map(|_| {
            let backend = backend.clone();
            std::thread::spawn(move || backend.ensure_booted("avd:Pixel_4_XL_API_33"))
        })
        .collect();
    let outcomes: Vec<_> = threads
        .into_iter()
        .map(|t| t.join().unwrap().expect("boot"))
        .collect();
    assert!(outcomes.windows(2).all(|w| w[0].device == w[1].device));
    let running = backend.running_device_ids().unwrap();
    assert_eq!(
        running
            .iter()
            .filter(|id| id.0.starts_with("emulator-"))
            .count(),
        1
    );
    if outcomes[0].booted_by_socode {
        backend.shutdown(&outcomes[0].device).unwrap();
    }
}

/// L2 and L3 (R5): a recording through the backend action lands in the
/// folder as a playable file and leaves nothing on the device; the log
/// stream's command line runs and prints logcat lines.
fn recording_and_log_stream(backend: &AndroidBackend, device: &DeviceId) {
    use crate::contract::DeviceAction;
    let folder = std::env::temp_dir().join(format!("socode-r5-rec-{}", std::process::id()));
    let path = folder.join(".socode/recordings/android.mp4");
    backend
        .action(device, &DeviceAction::StartRecording { path: path.clone() })
        .expect("start recording");
    assert!(backend.recording(device).is_some());
    std::thread::sleep(Duration::from_secs(4));
    let done = backend
        .action(device, &DeviceAction::StopRecording)
        .expect("stop recording");
    log("recording", &done);
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    assert!(size > 1000, "{size} bytes");
    assert!(backend.recording(device).is_none());
    let left = backend
        .adb()
        .unwrap()
        .shell(
            &device.0,
            "ls /sdcard/ | grep socode-recording",
            Duration::from_secs(10),
        )
        .unwrap();
    assert!(
        left.stdout_text().trim().is_empty(),
        "{}",
        left.stdout_text()
    );

    let stream = backend
        .action(device, &DeviceAction::LogStream { pid: None })
        .unwrap();
    let argv: Vec<String> = serde_json::from_value(stream["argv"].clone()).unwrap();
    let mut child = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut buf = [0u8; 4096];
    let n = std::io::Read::read(&mut out, &mut buf).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(n > 0, "logcat printed nothing");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
#[ignore = "needs the diavo_api36 AVD"]
fn diavo_api36_recording() {
    with_device("diavo_api36", recording_and_log_stream);
}

#[test]
#[ignore = "needs the Pixel_4_XL_API_33 AVD"]
fn pixel_4_xl_api_33_recording() {
    with_device("Pixel_4_XL_API_33", recording_and_log_stream);
}

/// L2: past screenrecord's 3-minute limit the recording goes on in a
/// second file (about 3.5 minutes; run it with `cargo test`, it outlasts
/// nextest's limit).
#[test]
#[ignore = "needs the diavo_api36 AVD; takes 4 minutes"]
fn diavo_api36_recording_segments() {
    with_device("diavo_api36", |backend, device| {
        use crate::contract::DeviceAction;
        let folder = std::env::temp_dir().join(format!("socode-r5-seg-{}", std::process::id()));
        let path = folder.join("long.mp4");
        backend
            .action(device, &DeviceAction::StartRecording { path: path.clone() })
            .unwrap();
        std::thread::sleep(Duration::from_secs(195));
        assert_eq!(backend.recording(device).map(|r| r.segments), Some(2));
        let done = backend
            .action(device, &DeviceAction::StopRecording)
            .unwrap();
        log("segments", &done);
        let paths = done["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 2, "{done}");
        for path in paths {
            let size = std::fs::metadata(path.as_str().unwrap()).unwrap().len();
            assert!(size > 1000, "{path}: {size} bytes");
        }
        let _ = std::fs::remove_dir_all(&folder);
    });
}
