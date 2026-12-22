//! What round 2 added to the emulator tab (task.md "Round 2", R5): screen
//! recording (L2), the log stream terminal (L3), Android device audio and
//! displays (L7), the simulator's accessibility settings (L6), the
//! simulated camera (L1), iPhone Duo poses (L5) and physical iPhones (L4).
//!
//! Everything reaches the device through the hub's `device_action`, off the
//! main thread; the tab keeps what it last read in [`Extras`]. The rules
//! that need no GPUI (labels, the camera's file kind, the nearest pose, the
//! accessibility menu) are plain functions with tests.

use super::{EmulatorView, EmulatorViewEvent};
use crate::popover::{MenuAction, MenuItem};
use gpui::{Context, Task};
use serde_json::Value;
use socode_emulator::contract::{
    AudioChange, CameraAction, CameraFeed, DeviceAction, DeviceId, DeviceKind, Platform,
    RecordingState,
};
use socode_emulator::hub_api::EmulatorHubApi;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Android audio as the tab shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AudioView {
    pub enabled: bool,
    pub muted: bool,
    /// `off`, `starting`, `playing` or `unavailable`.
    pub status: String,
    /// Why audio is unavailable (Android 10, a locked Android 11, ...).
    pub reason: Option<String>,
}

impl AudioView {
    fn from_json(value: &Value) -> Self {
        AudioView {
            enabled: value["enabled"].as_bool().unwrap_or(false),
            muted: value["muted"].as_bool().unwrap_or(false),
            status: value["status"].as_str().unwrap_or("off").to_string(),
            reason: value["reason"]
                .as_str()
                .or(value["output_error"].as_str())
                .map(str::to_string),
        }
    }
}

/// An iPhone Duo's presets `(name, hinge degrees)` and its hinge angle.
pub(super) type DuoPoses = (Vec<(String, f64)>, Option<f64>);

/// The round-2 state of the device on screen.
#[derive(Default)]
pub(super) struct Extras {
    /// The device these belong to.
    pub device: Option<DeviceId>,
    pub recording: Option<RecordingState>,
    /// A start or stop is running.
    pub record_busy: bool,
    pub audio: Option<AudioView>,
    /// `(id, label)`; more than one shows the display menu.
    pub displays: Vec<(u32, String)>,
    pub display_id: u32,
    /// The simulator's accessibility settings, key to value.
    pub ax: Option<serde_json::Map<String, Value>>,
    /// The poses of an iPhone Duo, with the hinge angle; `None` on any
    /// other device.
    pub duo: Option<DuoPoses>,
    /// The app a simulated camera runs in.
    pub camera: Option<String>,
    /// A physical iPhone without a cable: why there is no screen.
    pub screen_note: Option<String>,
    /// Ticks the recording's clock once a second.
    pub tick: Option<Task<()>>,
    pub tasks: Vec<Task<()>>,
}

/// What the user chose for a device's audio, by platform and name, kept
/// for the app's run: the backend forgets it when the session stops, and
/// the tab turns it on again after a re-attach.
fn audio_choices() -> &'static Mutex<HashMap<String, (bool, bool)>> {
    static CHOICES: OnceLock<Mutex<HashMap<String, (bool, bool)>>> = OnceLock::new();
    CHOICES.get_or_init(Mutex::default)
}

/// "Recording 01:05" (minutes and seconds; hours count on in minutes).
pub(super) fn recording_label(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    format!("Recording {:02}:{:02}", secs / 60, secs % 60)
}

/// A movie file by its extension, else an image.
pub(super) fn camera_feed_for(path: &Path) -> CameraFeed {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ["mov", "mp4", "m4v", "avi", "mkv", "webm"].contains(&ext.as_str()) {
        CameraFeed::Video(path.to_path_buf())
    } else {
        CameraFeed::Image(path.to_path_buf())
    }
}

/// The preset closest to `angle` (within 5 degrees), for the check mark.
pub(super) fn nearest_pose(poses: &[(String, f64)], angle: Option<f64>) -> Option<&str> {
    let angle = angle?;
    poses
        .iter()
        .filter(|(_, degrees)| (degrees - angle).abs() <= 5.)
        .min_by(|a, b| (a.1 - angle).abs().total_cmp(&(b.1 - angle).abs()))
        .map(|(name, _)| name.as_str())
}

/// The switches of the accessibility menu: `(key, label)`.
pub(super) const AX_SWITCHES: [(&str, &str); 5] = [
    ("reduce-motion", "Reduce Motion"),
    ("button-shapes", "Button Shapes"),
    ("reduce-transparency", "Reduce Transparency"),
    ("voiceover", "VoiceOver"),
    ("grayscale", "Grayscale"),
];

/// The accessibility submenu: a check per switch that is on, the colour
/// filters and the Liquid Glass look. Ids are `ax:<key>=<value to set>`.
pub(super) fn ax_items(settings: &serde_json::Map<String, Value>) -> Vec<MenuAction> {
    let value = |key: &str| settings.get(key).and_then(Value::as_str).unwrap_or("");
    let mut items: Vec<MenuAction> = AX_SWITCHES
        .iter()
        .map(|(key, label)| {
            let on = value(key) == "on";
            MenuAction::new(
                format!("ax:{key}={}", if on { "off" } else { "on" }),
                *label,
            )
            .checked(on)
        })
        .collect();
    for (filter, label) in [
        ("red-green", "Color Filter: Red/Green"),
        ("green-red", "Color Filter: Green/Red"),
        ("blue-yellow", "Color Filter: Blue/Yellow"),
    ] {
        let on = value("color-filter") == filter;
        let set = if on { "none" } else { filter };
        items.push(MenuAction::new(format!("ax:color-filter={set}"), label).checked(on));
    }
    let tinted = value("liquid-glass") == "tinted";
    items.push(
        MenuAction::new(
            format!(
                "ax:liquid-glass={}",
                if tinted { "clear" } else { "tinted" }
            ),
            "Tinted Liquid Glass",
        )
        .checked(tinted),
    );
    items
}

/// `ax:<key>=<value>` back into its parts.
pub(super) fn parse_ax_id(id: &str) -> Option<(String, String)> {
    let (key, value) = id.strip_prefix("ax:")?.split_once('=')?;
    Some((key.to_string(), value.to_string()))
}

impl EmulatorView {
    fn hub_api(&self) -> std::sync::Arc<socode_emulator::hub::EmulatorHub> {
        self.hub.clone()
    }

    /// The device on screen and what it is, when the session is live.
    fn extras_device(&self) -> Option<(DeviceId, Platform, DeviceKind)> {
        let session = self.session.as_ref()?;
        Some((session.device.clone(), session.platform, session.kind))
    }

    /// A physical iPhone: no input, rotation, buttons, recording or logs.
    pub(super) fn physical_ios(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.kind == DeviceKind::Physical && s.platform == Platform::Ios)
    }

    /// A new device on screen: read what it offers, off the main thread,
    /// and turn audio on again if the user had it on.
    pub(super) fn load_extras(&mut self, cx: &mut Context<Self>) {
        let Some((device, platform, kind)) = self.extras_device() else {
            self.extras = Extras::default();
            return;
        };
        if self.extras.device.as_ref() == Some(&device) {
            return;
        }
        self.extras = Extras {
            device: Some(device.clone()),
            ..Extras::default()
        };
        self.extras.recording = self.hub.recording(&device);
        self.extras.screen_note = self.hub.screen_note(&device);
        self.follow_recording(cx);
        let hub = self.hub_api();
        let name = self
            .session
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_default();
        let key = format!("{}:{name}", platform.as_str());
        let task = cx.spawn(async move |this, cx| {
            let asked = device.clone();
            let (audio, displays, ax, duo, camera) = cx
                .background_executor()
                .spawn(async move {
                    let act = |action: DeviceAction| hub.device_action(&asked, &action).ok();
                    match (platform, kind) {
                        (Platform::Android, _) => {
                            let choice = audio_choices()
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(&key)
                                .copied();
                            let change = match choice {
                                Some((enabled, muted)) if enabled => AudioChange {
                                    enabled: Some(true),
                                    muted: Some(muted),
                                    source: None,
                                },
                                _ => AudioChange::default(),
                            };
                            let audio = act(DeviceAction::Audio(change));
                            let displays = act(DeviceAction::Displays);
                            (audio, displays, None, None, None)
                        }
                        (Platform::Ios, DeviceKind::Physical) => (None, None, None, None, None),
                        (Platform::Ios, _) => {
                            let duo = act(DeviceAction::Pose {
                                name: None,
                                hinge_degrees: None,
                            });
                            let camera = act(DeviceAction::Camera(CameraAction::Status));
                            let ax = act(DeviceAction::AccessibilitySettings { change: None });
                            (None, None, ax, duo, camera)
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.extras.device.as_ref() != Some(&device) {
                    return;
                }
                if let Some(audio) = audio {
                    this.extras.audio = Some(AudioView::from_json(&audio));
                }
                if let Some(displays) = displays {
                    this.apply_displays(&displays);
                }
                if let Some(ax) = ax {
                    this.extras.ax = ax["settings"].as_object().cloned();
                }
                if let Some(duo) = duo {
                    this.apply_pose(&duo);
                }
                if let Some(camera) = camera {
                    this.extras.camera = camera["camera"]["bundle_id"].as_str().map(Into::into);
                }
                cx.notify();
            });
        });
        self.extras.tasks.push(task);
    }

    fn apply_displays(&mut self, value: &Value) {
        self.extras.display_id = value["display_id"].as_u64().unwrap_or(0) as u32;
        self.extras.displays = value["displays"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|d| {
                        let id = d["id"].as_u64()? as u32;
                        let mut label =
                            d["name"].as_str().map(str::to_string).unwrap_or_else(|| {
                                if id == 0 {
                                    "Main display".to_string()
                                } else {
                                    format!("Display {id}")
                                }
                            });
                        if let (Some(w), Some(h)) = (d["width"].as_u64(), d["height"].as_u64()) {
                            label.push_str(&format!(" ({w}\u{d7}{h})"));
                        }
                        Some((id, label))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    fn apply_pose(&mut self, value: &Value) {
        let poses = value["poses"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|p| {
                        Some((
                            p["name"].as_str()?.to_string(),
                            p["hinge_degrees"].as_f64()?,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.extras.duo = Some((poses, value["hinge_degrees"].as_f64()));
    }

    /// Runs `action` on the device off the main thread, then `done` with
    /// its answer on the view; an error shows in the notice line.
    fn run_action(
        &mut self,
        action: DeviceAction,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        let Some(device) = self.extras.device.clone() else {
            return;
        };
        let hub = self.hub_api();
        let task = cx.spawn(async move |this, cx| {
            let asked = device.clone();
            let result = cx
                .background_executor()
                .spawn(async move { hub.device_action(&asked, &action) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.extras.device.as_ref() != Some(&device) {
                    return;
                }
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(error) => {
                        this.extras.record_busy = false;
                        this.error = Some(error.message);
                    }
                }
                cx.notify();
            });
        });
        self.extras.tasks.push(task);
    }

    // ---- L2: recording ------------------------------------------------------

    /// The toolbar's record button: start, or stop a running recording.
    pub(super) fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        if self.extras.record_busy || self.physical_ios() {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        self.extras.record_busy = true;
        self.error = None;
        cx.notify();
        if self.extras.recording.is_some() {
            self.run_action(DeviceAction::StopRecording, cx, |this, value, cx| {
                this.extras.record_busy = false;
                this.extras.recording = None;
                this.extras.tick = None;
                let paths: Vec<String> = value["paths"]
                    .as_array()
                    .map(|p| {
                        p.iter()
                            .filter_map(|p| p.as_str().map(Into::into))
                            .collect()
                    })
                    .unwrap_or_default();
                this.last_recording = paths.first().map(PathBuf::from);
                cx.notify();
            });
        } else {
            let path = socode_emulator::recording::recording_path(
                &self.worktree,
                &session.name,
                &socode_emulator::hub::prefs::now_rfc3339(),
            );
            self.run_action(DeviceAction::StartRecording { path }, cx, |this, _, cx| {
                this.extras.record_busy = false;
                this.extras.recording = this
                    .extras
                    .device
                    .as_ref()
                    .and_then(|d| this.hub.recording(d));
                this.last_recording = None;
                this.follow_recording(cx);
            });
        }
    }

    /// While a recording runs, its clock ticks once a second (an agent's
    /// recording shows too).
    pub(super) fn follow_recording(&mut self, cx: &mut Context<Self>) {
        if self.extras.recording.is_none() || self.extras.tick.is_some() {
            return;
        }
        self.extras.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let more = this
                    .update(cx, |this, cx| {
                        let state = this
                            .extras
                            .device
                            .as_ref()
                            .and_then(|d| this.hub.recording(d));
                        let more = state.is_some();
                        this.extras.recording = state;
                        if !more {
                            this.extras.tick = None;
                        }
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
    }

    /// An agent may have started a recording: look again (session events).
    pub(super) fn refresh_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(device) = &self.extras.device {
            self.extras.recording = self.hub.recording(device);
            self.follow_recording(cx);
        }
    }

    // ---- L3: log stream -----------------------------------------------------

    /// "Open Log Stream": a terminal tab in the device's worktree running
    /// `log stream` or `logcat`; `frontmost` keeps the app in front only.
    pub(super) fn open_log_stream(&mut self, frontmost: bool, cx: &mut Context<Self>) {
        let Some(device) = self.extras.device.clone() else {
            return;
        };
        let hub = self.hub_api();
        let worktree = self.worktree.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let pid = if frontmost {
                        let front = hub.device_action(&device, &DeviceAction::FrontmostApp)?;
                        let pid = front["pid"].as_u64().map(|p| p as u32);
                        if pid.is_none() {
                            return Err(socode_emulator::EmulatorError::new(
                                socode_emulator::ErrorCode::NotReady,
                                "No app is in front; open the app first.",
                            ));
                        }
                        let app = front["app"].as_str().unwrap_or_default().to_string();
                        pid.map(|pid| (pid, app))
                    } else {
                        None
                    };
                    let stream = hub.device_action(
                        &device,
                        &DeviceAction::LogStream {
                            pid: pid.as_ref().map(|(pid, _)| *pid),
                        },
                    )?;
                    Ok::<_, socode_emulator::EmulatorError>((stream, pid))
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((stream, pid)) => {
                    let argv: Vec<String> = stream["argv"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|w| w.as_str().map(Into::into))
                                .collect()
                        })
                        .unwrap_or_default();
                    if argv.is_empty() {
                        return;
                    }
                    let mut title = stream["title"].as_str().unwrap_or("Log").to_string();
                    if let Some((_, app)) = &pid
                        && !app.is_empty()
                    {
                        title = format!("{title} \u{b7} {app}");
                    }
                    this.log_streams += 1;
                    cx.emit(EmulatorViewEvent::OpenTerminal {
                        cwd: worktree,
                        command: socode_emulator::recording::shell_line(&argv),
                        title,
                    });
                }
                Err(error) => {
                    this.error = Some(error.message);
                    cx.notify();
                }
            });
        });
        self.extras.tasks.push(task);
    }

    // ---- L7: Android audio and displays -------------------------------------

    /// The audio toggle: device audio on the Mac, on or off.
    pub(super) fn toggle_audio(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.extras.audio.as_ref().is_some_and(|a| a.enabled);
        self.change_audio(
            AudioChange {
                enabled: Some(enabled),
                ..AudioChange::default()
            },
            cx,
        );
    }

    /// The mute toggle.
    pub(super) fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let muted = !self.extras.audio.as_ref().is_some_and(|a| a.muted);
        self.change_audio(
            AudioChange {
                muted: Some(muted),
                ..AudioChange::default()
            },
            cx,
        );
    }

    fn change_audio(&mut self, change: AudioChange, cx: &mut Context<Self>) {
        let key = self
            .session
            .as_ref()
            .map(|s| format!("{}:{}", s.platform.as_str(), s.name));
        // Shown at once; the answer corrects it.
        if let Some(audio) = &mut self.extras.audio {
            if let Some(enabled) = change.enabled {
                audio.enabled = enabled;
                audio.status = if enabled { "starting" } else { "off" }.into();
                audio.reason = None;
            }
            if let Some(muted) = change.muted {
                audio.muted = muted;
            }
        }
        cx.notify();
        self.run_action(DeviceAction::Audio(change), cx, move |this, value, cx| {
            let audio = AudioView::from_json(&value);
            if let Some(key) = key {
                audio_choices()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, (audio.enabled, audio.muted));
            }
            let starting = audio.status == "starting";
            this.extras.audio = Some(audio);
            if starting {
                this.recheck_audio(cx);
            }
        });
    }

    /// Audio says "starting" until the device answers: look again shortly.
    fn recheck_audio(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.run_action(
                    DeviceAction::Audio(AudioChange::default()),
                    cx,
                    |this, value, _| this.extras.audio = Some(AudioView::from_json(&value)),
                );
            });
        });
        self.extras.tasks.push(task);
    }

    /// The display menu's choice: show and drive another display.
    pub(super) fn choose_display(&mut self, id: u32, cx: &mut Context<Self>) {
        if self.extras.display_id == id {
            return;
        }
        self.run_action(DeviceAction::SetDisplay(id), cx, move |this, _, _| {
            this.extras.display_id = id;
        });
    }

    // ---- L6, L1, L5: simulator settings, camera, poses ------------------------

    pub(super) fn set_ax(&mut self, key: String, value: String, cx: &mut Context<Self>) {
        self.run_action(
            DeviceAction::AccessibilitySettings {
                change: Some((key, value)),
            },
            cx,
            |this, value, _| this.extras.ax = value["settings"].as_object().cloned(),
        );
    }

    pub(super) fn set_pose(&mut self, name: String, cx: &mut Context<Self>) {
        self.run_action(
            DeviceAction::Pose {
                name: Some(name),
                hinge_degrees: None,
            },
            cx,
            |this, value, _| this.apply_pose(&value),
        );
    }

    /// The simulated camera in the app in front: the test pattern, or a
    /// file the user picks.
    pub(super) fn start_camera(&mut self, pick_file: bool, cx: &mut Context<Self>) {
        if !pick_file {
            self.inject_camera(CameraFeed::TestPattern, cx);
            return;
        }
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Show in Camera".into()),
        });
        let task = cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.inject_camera(camera_feed_for(&path), cx);
            });
        });
        self.extras.tasks.push(task);
    }

    fn inject_camera(&mut self, feed: CameraFeed, cx: &mut Context<Self>) {
        // A running injection changes its feed without a relaunch.
        if self.extras.camera.is_some() {
            self.run_action(
                DeviceAction::Camera(CameraAction::SetFeed(feed)),
                cx,
                |_, _, _| {},
            );
            return;
        }
        let Some(device) = self.extras.device.clone() else {
            return;
        };
        let hub = self.hub_api();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let front = hub.device_action(&device, &DeviceAction::FrontmostApp)?;
                    let app = front["app"]
                        .as_str()
                        .filter(|app| *app != "com.apple.springboard")
                        .ok_or_else(|| {
                            socode_emulator::EmulatorError::new(
                                socode_emulator::ErrorCode::NotReady,
                                "Open the app that uses the camera first.",
                            )
                        })?
                        .to_string();
                    hub.device_action(
                        &device,
                        &DeviceAction::Camera(CameraAction::Inject { app, feed }),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(value) => {
                        this.extras.camera = value["camera"]["bundle_id"].as_str().map(Into::into)
                    }
                    Err(error) => this.error = Some(error.message),
                }
                cx.notify();
            });
        });
        self.extras.tasks.push(task);
    }

    pub(super) fn stop_camera(&mut self, cx: &mut Context<Self>) {
        self.run_action(
            DeviceAction::Camera(CameraAction::Stop { relaunch: true }),
            cx,
            |this, _, _| this.extras.camera = None,
        );
    }

    // ---- The overflow menu -------------------------------------------------

    /// The round-2 rows of the overflow menu.
    pub(super) fn extras_menu_items(&self) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = Vec::new();
        let Some((_, platform, kind)) = self.extras_device() else {
            return items;
        };
        if platform == Platform::Ios && kind == DeviceKind::Physical {
            return items;
        }
        let recording = self.extras.recording.is_some();
        items.push(
            MenuAction::new(
                "record",
                if recording {
                    "Stop Recording"
                } else {
                    "Start Recording"
                },
            )
            .icon(if recording { "square" } else { "circle-dot" })
            .disabled(self.extras.record_busy)
            .into(),
        );
        items.push(
            MenuAction::new("log-stream", "Open Log Stream")
                .icon("terminal")
                .into(),
        );
        items.push(MenuAction::new("log-stream-app", "Open Log Stream for Frontmost App").into());
        match platform {
            Platform::Android => {
                if self.extras.displays.len() > 1 {
                    let displays = self
                        .extras
                        .displays
                        .iter()
                        .map(|(id, label)| {
                            MenuAction::new(format!("display:{id}"), label.clone())
                                .checked(*id == self.extras.display_id)
                        })
                        .collect();
                    items.push(
                        MenuAction::new("displays", "Display")
                            .submenu(displays)
                            .into(),
                    );
                }
            }
            Platform::Ios => {
                if let Some(ax) = &self.extras.ax {
                    items.push(
                        MenuAction::new("accessibility", "Accessibility")
                            .submenu(ax_items(ax))
                            .into(),
                    );
                }
                let mut camera = vec![
                    MenuAction::new("camera:pattern", "Test Pattern"),
                    MenuAction::new("camera:file", "Image or Movie\u{2026}"),
                ];
                if self.extras.camera.is_some() {
                    camera.push(MenuAction::new("camera:stop", "Stop Simulated Camera"));
                }
                items.push(
                    MenuAction::new("camera", "Simulated Camera")
                        .submenu(camera)
                        .into(),
                );
                if let Some((poses, angle)) = &self.extras.duo {
                    let current = nearest_pose(poses, *angle);
                    let rows = poses
                        .iter()
                        .map(|(name, _)| {
                            let mut label = name.clone();
                            if let Some(first) = label.get_mut(..1) {
                                first.make_ascii_uppercase();
                            }
                            MenuAction::new(format!("pose:{name}"), label)
                                .checked(current == Some(name.as_str()))
                        })
                        .collect();
                    items.push(MenuAction::new("poses", "Pose").submenu(rows).into());
                }
            }
        }
        items.push(MenuItem::Separator);
        items
    }

    /// A round-2 menu row was picked; false when `id` is not one.
    pub(super) fn extras_menu_choice(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            "record" => self.toggle_recording(cx),
            "log-stream" => self.open_log_stream(false, cx),
            "log-stream-app" => self.open_log_stream(true, cx),
            "camera:pattern" => self.start_camera(false, cx),
            "camera:file" => self.start_camera(true, cx),
            "camera:stop" => self.stop_camera(cx),
            _ => {
                if let Some(id) = id.strip_prefix("display:").and_then(|d| d.parse().ok()) {
                    self.choose_display(id, cx);
                } else if let Some((key, value)) = parse_ax_id(id) {
                    self.set_ax(key, value, cx);
                } else if let Some(pose) = id.strip_prefix("pose:") {
                    self.set_pose(pose.to_string(), cx);
                } else {
                    return false;
                }
            }
        }
        true
    }

    /// For the self-test: what the round-2 state shows.
    #[cfg(feature = "selftest")]
    pub(crate) fn extras_probe(&self) -> Value {
        serde_json::json!({
            "physical": self.physical_ios(),
            "recording": self.extras.recording.as_ref().map(|r| serde_json::json!({
                "path": r.path, "elapsed": r.elapsed.as_secs(),
            })),
            "last_recording": self.last_recording,
            "audio": self.extras.audio.as_ref().map(|a| serde_json::json!({
                "enabled": a.enabled, "muted": a.muted, "status": a.status, "reason": a.reason,
            })),
            "displays": self.extras.displays,
            "display_id": self.extras.display_id,
            "ax": self.extras.ax,
            "duo": self.extras.duo.is_some(),
            "camera": self.extras.camera,
            "screen_note": self.extras.screen_note,
            "log_streams": self.log_streams,
            "menu": self.extras_menu_items().iter().filter_map(|item| match item {
                MenuItem::Action(action) => Some(action.label.to_string()),
                _ => None,
            }).collect::<Vec<_>>(),
        })
    }

    /// For the self-test: run a round-2 menu row as if picked.
    #[cfg(feature = "selftest")]
    pub(crate) fn pick_extra(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.extras_menu_choice(id, cx)
    }

    /// For the self-test: the toolbar's audio and mute toggles.
    #[cfg(feature = "selftest")]
    pub(crate) fn press_audio(&mut self, mute: bool, cx: &mut Context<Self>) {
        if mute {
            self.toggle_mute(cx);
        } else {
            self.toggle_audio(cx);
        }
    }

    /// For the self-test: read displays and audio again.
    #[cfg(feature = "selftest")]
    pub(crate) fn reload_extras(&mut self, cx: &mut Context<Self>) {
        self.extras.device = None;
        self.load_extras(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_clock() {
        assert_eq!(recording_label(Duration::from_secs(0)), "Recording 00:00");
        assert_eq!(recording_label(Duration::from_secs(65)), "Recording 01:05");
        assert_eq!(
            recording_label(Duration::from_secs(3725)),
            "Recording 62:05"
        );
    }

    #[test]
    fn a_camera_file_is_a_movie_or_an_image() {
        assert_eq!(
            camera_feed_for(Path::new("/p/clip.MOV")),
            CameraFeed::Video("/p/clip.MOV".into())
        );
        assert_eq!(
            camera_feed_for(Path::new("/p/face.png")),
            CameraFeed::Image("/p/face.png".into())
        );
    }

    #[test]
    fn the_nearest_pose_is_checked() {
        let poses = vec![("closed".to_string(), 0.), ("tent".to_string(), 80.)];
        assert_eq!(nearest_pose(&poses, Some(78.)), Some("tent"));
        assert_eq!(nearest_pose(&poses, Some(40.)), None);
        assert_eq!(nearest_pose(&poses, None), None);
    }

    #[test]
    fn the_accessibility_menu_turns_each_setting() {
        let settings: serde_json::Map<String, Value> = serde_json::from_value(serde_json::json!({
            "reduce-motion": "on", "voiceover": "off", "color-filter": "red-green",
            "liquid-glass": "clear",
        }))
        .unwrap();
        let items = ax_items(&settings);
        let ids: Vec<String> = items.iter().map(|i| i.id.to_string()).collect();
        assert!(ids.contains(&"ax:reduce-motion=off".to_string()));
        assert!(ids.contains(&"ax:voiceover=on".to_string()));
        assert!(ids.contains(&"ax:color-filter=none".to_string()));
        assert!(ids.contains(&"ax:color-filter=blue-yellow".to_string()));
        assert!(ids.contains(&"ax:liquid-glass=tinted".to_string()));
        assert_eq!(
            parse_ax_id("ax:color-filter=blue-yellow"),
            Some(("color-filter".into(), "blue-yellow".into()))
        );
        assert_eq!(parse_ax_id("display:2"), None);
    }

    #[test]
    fn audio_answers_read_into_the_view() {
        let audio = AudioView::from_json(&serde_json::json!({
            "enabled": true, "muted": false, "status": "unavailable", "reason": "Android 10",
        }));
        assert!(audio.enabled && !audio.muted);
        assert_eq!(audio.reason.as_deref(), Some("Android 10"));
    }
}
