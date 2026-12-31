//! The mobile emulator tab (task.md, "UI: the emulator tab, input,
//! settings"): a live iOS Simulator or Android screen drawn by GPUI's
//! `surface()` inside a device frame, with a toolbar, a device picker, and
//! the user's mouse, wheel, keyboard and paste reaching the device.
//!
//! One [`EmulatorView`] exists per scope (project and worktree); the shell
//! keeps it while its pane moves between groups or into a window of its own
//! (`window.rs`, B15), so the stream never restarts for a move. The view
//! talks only to the hub (`socode_emulator::hub::EmulatorHub`): it attaches,
//! shuts down, reads the session and sends input; the hub owns lifecycles.
//!
//! The geometry, gesture, wheel, paste and keyboard rules live in GPUI-free
//! modules with their own tests: [`frame`], [`gesture`], [`wheel`],
//! [`paste`], [`keys`]; [`copy`] holds what the tab says.

pub(crate) mod availability;
pub(crate) mod copy;
mod extras;
pub(crate) mod frame;
pub(crate) mod gesture;
pub(crate) mod keys;
pub(crate) mod paste;
mod picker;
mod toolbar;
pub(crate) mod wheel;
pub(crate) mod window;

use crate::theme::{self, content};
use frame::{FrameKind, FrameLayout, Rect, Turn};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, DispatchPhase, Entity, EventEmitter,
    FocusHandle, Focusable, KeyBinding, KeyContext, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, NoAction, ObjectFit, Pixels, ScrollDelta, ScrollWheelEvent,
    SharedString, Subscription, SurfaceRotation, Task, TouchPhase, Window, actions, canvas, div,
    prelude::*, px,
};
use socode_emulator::contract::{
    Button, DeviceId, FormFactor, FrameSource, InputEvent, InputSink, Orientation, Platform,
    TouchPoint,
};
use socode_emulator::hub::EmulatorHub;
use socode_emulator::hub_api::{
    AttachOrigin, AttachOutcome, AttachRequest, DeviceList, EmulatorHubApi, HubEvent,
    SelectionRequired, SessionState, SessionView, ShutdownMode,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

actions!(emulator, [EmulatorPaste]);

/// The screen's key context; `capturing` is added while typing goes to
/// the device.
pub(crate) const KEY_CONTEXT: &str = "EmulatorScreen";

/// Open question 24: GPUI matches key bindings before a focused element
/// sees the key, so the workspace's bare keys (Tab moves focus, Escape
/// dismisses menus) would never reach a captured screen. These bindings
/// shadow them while the screen captures the keyboard (deeper contexts
/// win), and ⌘V pastes into the device.
pub(crate) fn bind_keys(cx: &mut App) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let capturing = Some("EmulatorScreen && capturing");
    cx.bind_keys([
        KeyBinding::new("tab", NoAction, capturing),
        KeyBinding::new("shift-tab", NoAction, capturing),
        KeyBinding::new("escape", NoAction, capturing),
        KeyBinding::new("enter", NoAction, capturing),
        KeyBinding::new("space", NoAction, capturing),
        KeyBinding::new(&format!("{modifier}-v"), EmulatorPaste, Some(KEY_CONTEXT)),
        // The device picker's search field: Escape closes the picker before
        // the workspace's Escape sees it.
        KeyBinding::new("escape", crate::popover::Cancel, Some("EmulatorPicker")),
    ]);
}

/// Frames are drawn at most this often (B1: 60 Hz).
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// B9: a view not drawn for this long stops following its frames.
const PARK_AFTER: Duration = Duration::from_millis(500);
/// B10: a live stream must show its first frame within this.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);

/// What the shell hears from a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EmulatorViewEvent {
    /// The label or the device changed: save them with the pane.
    Changed,
    /// "Move to Separate Window" (B15).
    MoveToWindow,
    /// "Move Back to Pane" (B15).
    MoveToPane,
    /// L3: open a terminal tab in `cwd` running `command` (the device's
    /// log stream).
    OpenTerminal {
        cwd: PathBuf,
        command: String,
        title: String,
    },
}

impl EventEmitter<EmulatorViewEvent> for EmulatorView {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Attaching,
    ShuttingDown,
}

/// How often the tab asks about Device Hub while the user interacts (C10).
const DEVICE_HUB_RECHECK: Duration = Duration::from_secs(5);

/// The notice's Repair Input flow (D20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Repair {
    Idle,
    /// The confirmation sentence and its buttons are shown.
    Confirming,
    Running,
}

/// Whether the view attaches by itself when it is first drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutoAttach {
    Pending,
    Done,
    /// After an explicit shutdown, a selection request or an attach error.
    Suppressed,
}

/// The frames and input channel of the session on screen.
struct Stream {
    device: DeviceId,
    platform: Platform,
    frames: FrameSource,
    input: Option<Arc<dyn InputSink>>,
    /// Following the frames; `None` while parked (B9).
    following: Option<(socode_emulator::contract::Subscription, Task<()>)>,
    last_notify: Option<Instant>,
    first_frame: Option<Task<()>>,
}

pub(crate) struct EmulatorView {
    worktree: PathBuf,
    hub: Arc<EmulatorHub>,
    /// The device to reattach when first shown (a reopened or restored tab).
    saved_device: Option<String>,
    /// The label the pane had, shown until a session names the device.
    saved_label: Option<String>,
    session: Option<SessionView>,
    busy: Option<Busy>,
    error: Option<String>,
    selection: Option<SelectionRequired>,
    /// Only the newest attach may change the view.
    request: u64,
    auto: AutoAttach,
    stream: Option<Stream>,
    stream_error: Option<&'static str>,
    /// The orientation the user turned the frame to (the Rotate toggle).
    visual: Orientation,
    rotate_epoch: u64,
    pointer: gesture::PointerTracker,
    pointer_device: Option<DeviceId>,
    /// The body's origin when the press began: its moves and end are
    /// mapped against it, so a layout change mid-press (the capture hint
    /// appearing on the first click) cannot turn a tap into a drag.
    pointer_origin: Option<gpui::Point<Pixels>>,
    wheel: wheel::WheelGesture,
    wheel_task: Option<Task<()>>,
    /// Trackpad momentum after a lift arrives as `Moved`: ignored until the
    /// next touch starts (open question 25).
    wheel_lifted: bool,
    keys: keys::KeyCapture,
    paste: Option<Task<()>>,
    focus: FocusHandle,
    devices: Option<DeviceList>,
    devices_loading: bool,
    devices_task: Option<Task<()>>,
    picker: Option<picker::Picker>,
    menu: Option<(Entity<crate::popover::Menu>, Subscription)>,
    /// The body's bounds in the window, measured while drawing.
    body: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The screen's content rectangle in the window, for pointer events.
    screen: Option<Rect>,
    picker_anchor: crate::popover::AnchorSlot,
    menu_anchor: crate::popover::AnchorSlot,
    /// Shown in a window of its own (B15): the menu offers the way back.
    in_window: bool,
    last_paint: Cell<Instant>,
    control_tick: Option<Task<()>>,
    /// C10: why Device Hub blocks input, from the last check.
    device_hub: Option<String>,
    device_hub_checked: Option<Instant>,
    device_hub_task: Option<Task<()>>,
    repair: Repair,
    repair_task: Option<Task<()>>,
    /// Wheel events sent to Android as wheel scrolls (the self-test reads it).
    android_wheel: u32,
    /// Round 2: recording, audio, displays, settings, camera, poses.
    extras: extras::Extras,
    /// The last recording the tab stopped (the self-test reads it).
    last_recording: Option<PathBuf>,
    /// Log stream terminals asked for (the self-test reads it).
    log_streams: u32,
    _hub_events: (socode_emulator::contract::Subscription, Task<()>),
    _blur: Option<Subscription>,
}

impl Focusable for EmulatorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for EmulatorView {
    fn drop(&mut self) {
        // C9: nothing stays pressed on the device after the tab goes.
        if let Some(input) = self.stream.as_ref().and_then(|s| s.input.clone()) {
            let _ = input.send(InputEvent::ReleaseAll);
        }
        // L9: nothing draws its device any more.
        if self.stream.is_some() {
            self.hub.stream_viewed(&self.worktree, None);
        }
    }
}

impl EmulatorView {
    pub(crate) fn new(
        worktree: PathBuf,
        hub: Arc<EmulatorHub>,
        saved_device: Option<String>,
        saved_label: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (send, events) = async_channel::unbounded::<HubEvent>();
        let subscription = hub.subscribe(Box::new(move |event| {
            let _ = send.try_send(event.clone());
        }));
        let pump = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| this.hub_event(&event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            worktree,
            hub,
            saved_device,
            saved_label,
            session: None,
            busy: None,
            error: None,
            selection: None,
            request: 0,
            auto: AutoAttach::Pending,
            stream: None,
            stream_error: None,
            visual: Orientation::Portrait,
            rotate_epoch: 0,
            pointer: gesture::PointerTracker::new(),
            pointer_device: None,
            pointer_origin: None,
            wheel: wheel::WheelGesture::new(),
            wheel_task: None,
            wheel_lifted: false,
            keys: keys::KeyCapture::default(),
            paste: None,
            focus: cx.focus_handle(),
            devices: None,
            devices_loading: false,
            devices_task: None,
            picker: None,
            menu: None,
            body: Rc::new(Cell::new(None)),
            screen: None,
            picker_anchor: Default::default(),
            menu_anchor: Default::default(),
            in_window: false,
            last_paint: Cell::new(Instant::now()),
            control_tick: None,
            device_hub: None,
            device_hub_checked: None,
            device_hub_task: None,
            repair: Repair::Idle,
            repair_task: None,
            android_wheel: 0,
            extras: extras::Extras::default(),
            last_recording: None,
            log_streams: 0,
            _hub_events: (subscription, pump),
            _blur: None,
        };
        view.refresh_session(cx);
        view
    }

    /// The view moved into a window of its own or back into a pane: its
    /// menus close and its focus listener follows it to the new window.
    pub(crate) fn set_in_window(&mut self, in_window: bool, cx: &mut Context<Self>) {
        if self.in_window != in_window {
            self.in_window = in_window;
            self._blur = None;
            self.picker = None;
            self.menu = None;
            cx.notify();
        }
    }

    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
    }

    /// The device on screen or the one saved with the pane.
    pub(crate) fn device(&self) -> Option<String> {
        (self.session.as_ref().map(|s| s.device.0.clone())).or_else(|| self.saved_device.clone())
    }

    /// B11: the tab's label follows the state.
    pub(crate) fn title(&self) -> String {
        match self.busy {
            Some(Busy::Attaching) => return copy::STARTING.into(),
            Some(Busy::ShuttingDown) => return copy::SHUTTING_DOWN.into(),
            None => {}
        }
        if let Some(session) = &self.session {
            if session.state == SessionState::Starting {
                return copy::STARTING.into();
            }
            return session.name.clone();
        }
        self.saved_label
            .clone()
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| copy::TITLE.into())
    }

    /// What the device is doing, for the activity panel's row.
    pub(crate) fn state_text(&self) -> &'static str {
        match (self.busy, self.session.as_ref().map(|s| s.state)) {
            (Some(Busy::ShuttingDown), _) => copy::SHUTTING_DOWN,
            (Some(Busy::Attaching), _) | (_, Some(SessionState::Starting)) => copy::STARTING,
            (_, Some(SessionState::Live)) => copy::CONNECTED,
            (_, Some(SessionState::Disconnected)) => copy::DISCONNECTED,
            _ => copy::NOT_CONNECTED,
        }
    }

    /// The device name for the window title and the palette.
    pub(crate) fn device_name(&self) -> Option<String> {
        (self.session.as_ref().map(|s| s.name.clone()))
            .or_else(|| self.saved_label.clone())
            .filter(|name| !name.is_empty() && name != copy::TITLE)
    }

    /// The natural size of the frame for a separate window: the screen
    /// about 720 points tall, plus the toolbar.
    pub(crate) fn window_size(&self) -> (f32, f32) {
        let aspect = self.geometry().aspect();
        let (w, h) = frame::natural_pane_size(aspect, self.frame_kind(), 720.);
        (w.max(320.), h + toolbar::HEIGHT)
    }

    /// For the self-test: the screen's rectangle in the window, the
    /// session, whether the picker is open and the keyboard captured.
    #[cfg(feature = "selftest")]
    pub(crate) fn probe(&self) -> serde_json::Value {
        let screen = (self.body.get().zip(self.screen)).map(|(body, screen)| {
            [
                f32::from(body.origin.x) + screen.x,
                f32::from(body.origin.y) + screen.y,
                screen.w,
                screen.h,
            ]
        });
        serde_json::json!({
            "screen": screen,
            "session": self.session.as_ref().map(|s| serde_json::json!({
                "device": s.device.0,
                "name": s.name,
                "state": s.state,
                "orientation": s.orientation,
                "user_control": s.user_control.map(|d| d.as_secs_f32()),
                "agent_active": s.agent_active,
            })),
            "busy": self.busy.map(|b| format!("{b:?}")),
            "error": self.error,
            "selection": self.selection,
            "picker": self.picker.is_some(),
            "devices": self.devices.as_ref().map(|d| d.devices.len()),
            "capturing": self.keys.is_capturing(),
            "frame": self.stream.as_ref().and_then(|s| s.frames.size()),
            "following": self.stream.as_ref().is_some_and(|s| s.following.is_some()),
            "turn": format!("{:?}", self.geometry().turn),
            "visual": self.visual,
            "title": self.title(),
            "in_window": self.in_window,
            "device_hub": self.device_hub,
            "repair": format!("{:?}", self.repair),
            "android_wheel": self.android_wheel,
            "interactive": self.interactive(),
            "disconnected": self.stream.as_ref().map(|s| s.frames.is_disconnected()),
            "generation": self.stream.as_ref().map(|s| s.frames.generation()),
            "extras": self.extras_probe(),
            "body": self.body.get().map(|b| [
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ]),
            "notice": self.device_hub.is_some() || self.error.is_some(),
        })
    }

    /// For the self-test: a toolbar or menu button.
    #[cfg(feature = "selftest")]
    pub(crate) fn press_button(&mut self, button: Button, cx: &mut Context<Self>) {
        self.press(button, cx);
    }

    /// For the self-test: the toolbar's Shut down.
    #[cfg(feature = "selftest")]
    pub(crate) fn press_shut_down(&mut self, cx: &mut Context<Self>) {
        self.shut_down(cx);
    }

    /// For the self-test: the notice's Repair Input, then its confirmation.
    #[cfg(feature = "selftest")]
    pub(crate) fn press_repair(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        self.repair_input(confirmed, cx);
    }

    /// For the self-test: ask about Device Hub now.
    #[cfg(feature = "selftest")]
    pub(crate) fn recheck_device_hub(&mut self, cx: &mut Context<Self>) {
        self.check_device_hub(true, cx);
    }

    /// For the self-test: open the device picker as the toolbar does.
    #[cfg(feature = "selftest")]
    pub(crate) fn open_device_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_none() {
            self.open_picker_in(window, cx);
        }
    }

    /// For the self-test: pick a device as the picker's row does.
    #[cfg(feature = "selftest")]
    pub(crate) fn pick_device(&mut self, id: &str, cx: &mut Context<Self>) {
        self.attach(Some(id.to_string()), cx);
    }

    /// For the self-test: the overflow menu as the toolbar opens it.
    #[cfg(feature = "selftest")]
    pub(crate) fn open_overflow_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu(window, cx);
    }

    /// For the self-test: close the overflow menu.
    #[cfg(feature = "selftest")]
    pub(crate) fn close_overflow_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    /// For the self-test: the toolbar's Rotate.
    #[cfg(feature = "selftest")]
    pub(crate) fn press_rotate(&mut self, cx: &mut Context<Self>) {
        self.rotate(cx);
    }

    // ---- Session and stream -------------------------------------------------

    fn hub_event(&mut self, event: &HubEvent, cx: &mut Context<Self>) {
        match event {
            HubEvent::SessionChanged { worktree, .. } if *worktree == self.worktree => {
                self.refresh_session(cx);
            }
            HubEvent::AttachStarted { worktree, .. } if *worktree == self.worktree => {
                // An agent's attach: the tab shows it connecting.
                if self.busy.is_none() {
                    self.busy = Some(Busy::Attaching);
                    self.error = None;
                    cx.emit(EmulatorViewEvent::Changed);
                    cx.notify();
                }
            }
            HubEvent::AttachFailed { worktree, error } if *worktree == self.worktree => {
                if error.code != socode_emulator::ErrorCode::AttachSuperseded {
                    self.busy = None;
                    self.error = Some(copy::attach_error(error));
                    self.auto = AutoAttach::Suppressed;
                    cx.emit(EmulatorViewEvent::Changed);
                    cx.notify();
                }
            }
            HubEvent::ControlChanged { device }
                if self.session.as_ref().is_some_and(|s| &s.device == device) =>
            {
                self.refresh_session(cx);
            }
            HubEvent::DevicesChanged if self.picker.is_some() => self.load_devices(cx),
            _ => {}
        }
    }

    /// Reads the worktree's session from the hub and follows its stream.
    pub(crate) fn refresh_session(&mut self, cx: &mut Context<Self>) {
        let session = self.hub.session_for(&self.worktree);
        let device_changed =
            session.as_ref().map(|s| &s.device) != self.session.as_ref().map(|s| &s.device);
        if device_changed {
            // A new device starts upright (Orca resets on a device change).
            self.visual = Orientation::Portrait;
            self.rotate_epoch += 1;
            self.cancel_input(cx);
        }
        if let Some(session) = &session {
            if session.state != SessionState::Starting && self.busy == Some(Busy::Attaching) {
                self.busy = None;
            }
            if session.state == SessionState::Live {
                self.auto = AutoAttach::Done;
                self.selection = None;
                if self.saved_device.as_deref() != Some(session.device.as_str())
                    || self.saved_label.as_deref() != Some(session.name.as_str())
                {
                    self.saved_device = Some(session.device.0.clone());
                    self.saved_label = Some(session.name.clone());
                }
            }
        }
        self.session = session;
        self.bind_stream(cx);
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.state != SessionState::Starting)
        {
            self.load_extras(cx);
            self.refresh_recording(cx);
        } else if self.session.is_none() {
            self.extras = extras::Extras::default();
        }
        self.schedule_control_tick(cx);
        cx.emit(EmulatorViewEvent::Changed);
        cx.notify();
    }

    /// Follows the frames of the live session's device; lets go of them
    /// when the session ends or changes.
    fn bind_stream(&mut self, cx: &mut Context<Self>) {
        let live = self
            .session
            .as_ref()
            .filter(|s| s.state != SessionState::Starting)
            .map(|s| (s.device.clone(), s.platform));
        match (&self.stream, live) {
            (Some(stream), Some((device, _))) if stream.device == device => {
                // Same device: the input channel may have come back.
                if stream.input.is_none() {
                    let input = self.hub.input_sink(&device);
                    if let Some(stream) = &mut self.stream {
                        stream.input = input;
                    }
                }
            }
            (_, Some((device, platform))) => {
                self.release_stream();
                let Some(frames) = self.hub.frame_source(&device) else {
                    return;
                };
                let input = self.hub.input_sink(&device);
                self.stream_error = None;
                let mut stream = Stream {
                    device,
                    platform,
                    frames,
                    input,
                    following: None,
                    last_notify: None,
                    first_frame: None,
                };
                if stream.frames.latest().is_none() {
                    let frames = stream.frames.clone();
                    stream.first_frame = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(FIRST_FRAME_TIMEOUT).await;
                        if frames.latest().is_none() {
                            let _ = this.update(cx, |this, cx| {
                                this.stream_error = Some(copy::NO_FRAMES);
                                cx.notify();
                            });
                        }
                    }));
                }
                self.stream = Some(stream);
                self.follow_frames(cx);
                self.check_device_hub(true, cx);
            }
            (Some(_), None) => self.release_stream(),
            (None, None) => {}
        }
    }

    fn release_stream(&mut self) {
        if let Some(stream) = self.stream.take() {
            if let Some(input) = stream.input {
                let _ = input.send(InputEvent::ReleaseAll);
            }
            self.hub.stream_viewed(&self.worktree, None);
        }
        self.device_hub = None;
        self.device_hub_checked = None;
        self.device_hub_task = None;
        self.repair = Repair::Idle;
        self.pointer = gesture::PointerTracker::new();
        self.wheel = wheel::WheelGesture::new();
        self.wheel_task = None;
    }

    /// Repaints on every new frame, at most 60 times a second; the channel
    /// of one coalesces the producer's signals.
    fn follow_frames(&mut self, cx: &mut Context<Self>) {
        let Some(stream) = &mut self.stream else {
            return;
        };
        if stream.following.is_some() {
            return;
        }
        let (wake, woken) = async_channel::bounded::<()>(1);
        let subscription = stream.frames.on_change(move || {
            let _ = wake.try_send(());
        });
        let task = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                let follow = this
                    .update(cx, |this, cx| this.frame_tick(cx))
                    .unwrap_or(false);
                if !follow {
                    break;
                }
                cx.background_executor().timer(FRAME_INTERVAL).await;
            }
        });
        stream.following = Some((subscription, task));
        // L9: drawn again, so the device's stream resumes.
        self.hub.stream_viewed(&self.worktree, Some(&stream.device));
    }

    /// One frame signal: repaint, or park when nothing drew the view for a
    /// while (B9: a hidden tab or a minimized window).
    fn frame_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(stream) = &mut self.stream else {
            return false;
        };
        let now = Instant::now();
        if let Some(notified) = stream.last_notify
            && self.last_paint.get() < notified
            && now.duration_since(notified) > PARK_AFTER
        {
            // Dropping the subscription ends this loop's channel too.
            if let Some((subscription, _task)) = stream.following.take() {
                drop(subscription);
            }
            // L9: nothing draws the device now: its stream pauses.
            self.hub.stream_viewed(&self.worktree, None);
            return false;
        }
        if stream.frames.latest().is_some() {
            stream.first_frame = None;
            self.stream_error = None;
        }
        // The first notify nothing painted after is kept: a steady stream
        // (Android repeats frames every 100 ms) would otherwise move it on
        // every tick and the view would never park.
        let painted = stream
            .last_notify
            .is_none_or(|notified| self.last_paint.get() >= notified);
        if painted {
            stream.last_notify = Some(now);
        }
        cx.notify();
        true
    }

    /// While the user holds control the countdown ticks every second.
    fn schedule_control_tick(&mut self, cx: &mut Context<Self>) {
        let holding = self
            .session
            .as_ref()
            .is_some_and(|s| s.user_control.is_some() || s.agent_active);
        if !holding {
            self.control_tick = None;
            return;
        }
        if self.control_tick.is_some() {
            return;
        }
        self.control_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let more = this
                    .update(cx, |this, cx| {
                        this.control_tick = None;
                        let before = this.session.clone();
                        this.session = this.hub.session_for(&this.worktree);
                        if this.session != before {
                            cx.notify();
                        }
                        let more = this
                            .session
                            .as_ref()
                            .is_some_and(|s| s.user_control.is_some() || s.agent_active);
                        if !more {
                            cx.notify();
                        }
                        more
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
    }

    // ---- Attach, shut down, buttons -----------------------------------------

    fn enabled(&self) -> bool {
        self.hub.enabled() && !self.hub.backends().is_empty()
    }

    /// Attaches the worktree to `device` (the opening preference when
    /// `None`), the user's way (A10, A24).
    pub(crate) fn attach(&mut self, device: Option<String>, cx: &mut Context<Self>) {
        if !self.hub.enabled() {
            self.error = Some(copy::DISABLED.into());
            cx.notify();
            return;
        }
        self.request += 1;
        let request = self.request;
        self.busy = Some(Busy::Attaching);
        self.error = None;
        self.selection = None;
        self.stream_error = None;
        self.picker = None;
        cx.emit(EmulatorViewEvent::Changed);
        cx.notify();
        let hub = self.hub.clone();
        let attach = AttachRequest {
            worktree: self.worktree.clone(),
            device,
            platform: None,
            origin: AttachOrigin::User,
            session: None,
            show: true,
        };
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { hub.attach(attach) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.request != request {
                    return;
                }
                this.busy = None;
                match outcome {
                    Ok(AttachOutcome::Attached(attached)) => {
                        this.saved_device = Some(attached.device.0.clone());
                        this.saved_label = Some(attached.name.clone());
                        this.auto = AutoAttach::Done;
                    }
                    Ok(AttachOutcome::SelectionRequired { reason }) => {
                        this.selection = Some(reason);
                        this.auto = AutoAttach::Suppressed;
                        this.open_picker(cx);
                    }
                    Err(error) => {
                        if error.code != socode_emulator::ErrorCode::AttachSuperseded {
                            this.error = Some(copy::attach_error(&error));
                            this.auto = AutoAttach::Suppressed;
                        }
                    }
                }
                this.refresh_session(cx);
            });
        })
        .detach();
    }

    /// The device this view shows, for the Memory panel: its id (a
    /// simulator's UDID or an Android serial), its name and whether it is iOS.
    pub(crate) fn memory_device(&self) -> Option<(String, String, bool)> {
        let session = self.hub.session_for(&self.worktree)?;
        Some((
            session.device.to_string(),
            session.name.clone(),
            session.platform == Platform::Ios,
        ))
    }

    /// Shut down, as the toolbar's button does; for the Memory panel.
    pub(crate) fn shut_down_from_memory(&mut self, cx: &mut Context<Self>) {
        self.shut_down(cx);
    }

    /// The toolbar's Shut down button: stop the stream and power the device
    /// off (`ShutdownMode::Force`).
    fn shut_down(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() || self.busy.is_some() {
            return;
        }
        self.request += 1;
        self.busy = Some(Busy::ShuttingDown);
        self.auto = AutoAttach::Suppressed;
        self.cancel_input(cx);
        cx.emit(EmulatorViewEvent::Changed);
        cx.notify();
        let hub = self.hub.clone();
        let worktree = self.worktree.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { hub.shutdown(&worktree, ShutdownMode::Force) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if result.is_err() {
                    this.error = Some(copy::SHUTDOWN_FAILED.into());
                }
                this.refresh_session(cx);
            });
        })
        .detach();
    }

    /// The first time the view is drawn: reattach the saved device, or open
    /// what the opening preference says; a session an agent started is
    /// simply shown.
    fn auto_attach(&mut self, cx: &mut Context<Self>) {
        if self.auto != AutoAttach::Pending {
            return;
        }
        self.auto = AutoAttach::Done;
        if !self.enabled() {
            return;
        }
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.state != SessionState::Disconnected)
        {
            return;
        }
        let device = self.saved_device.clone();
        self.attach(device, cx);
    }

    fn live(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.state == SessionState::Live)
            && self.busy.is_none()
    }

    /// Input reaches the device: live, not busy, a frame on screen and no
    /// stream error.
    fn interactive(&self) -> bool {
        self.live()
            && !self.physical_ios()
            && self.stream_error.is_none()
            && self.stream.as_ref().is_some_and(|s| {
                s.input.is_some() && !s.frames.is_disconnected() && s.frames.latest().is_some()
            })
    }

    fn send(&self, event: InputEvent) {
        if let Some(input) = self.stream.as_ref().and_then(|s| s.input.as_ref())
            && let Err(error) = input.send(event)
        {
            log::warn!("emulator: input not sent: {error}");
        }
    }

    /// C7: the user works the screen; while an agent drives the device the
    /// user takes control. C10: it also checks Device Hub (at most every
    /// 5 s).
    fn user_input(&mut self, cx: &mut Context<Self>) {
        if let Some(stream) = &self.stream {
            self.hub.user_input(&stream.device);
        }
        self.check_device_hub(false, cx);
    }

    /// C10: asks whether Xcode's Device Hub holds the simulator's input,
    /// off the main thread; on attach (`force`) and on interaction at most
    /// every [`DEVICE_HUB_RECHECK`].
    fn check_device_hub(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(stream) = &self.stream else {
            return;
        };
        if stream.platform != Platform::Ios {
            return;
        }
        let recent = self
            .device_hub_checked
            .is_some_and(|at| at.elapsed() < DEVICE_HUB_RECHECK);
        if !force && (recent || self.device_hub_task.is_some()) {
            return;
        }
        self.device_hub_checked = Some(Instant::now());
        let hub = self.hub.clone();
        let device = stream.device.clone();
        self.device_hub_task = Some(cx.spawn(async move |this, cx| {
            let asked = device.clone();
            let blocked = cx
                .background_executor()
                .spawn(async move { hub.input_blocked(&asked) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.device_hub_task = None;
                let same = this.stream.as_ref().is_some_and(|s| s.device == device);
                if same && this.device_hub != blocked {
                    this.device_hub = blocked;
                    if this.device_hub.is_none() {
                        this.repair = Repair::Idle;
                    }
                    cx.notify();
                }
            });
        }));
    }

    /// D20 from the tab: the notice's "Repair Input" asks first, then
    /// clears Device Hub's hold and checks again.
    pub(super) fn repair_input(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        let Some(device) = self.stream.as_ref().map(|s| s.device.clone()) else {
            return;
        };
        if !confirmed {
            self.repair = Repair::Confirming;
            cx.notify();
            return;
        }
        self.repair = Repair::Running;
        cx.notify();
        let hub = self.hub.clone();
        self.repair_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    hub.device_action(
                        &device,
                        &socode_emulator::contract::DeviceAction::RepairInput,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.repair = Repair::Idle;
                this.repair_task = None;
                if let Err(error) = result {
                    this.error = Some(error.message);
                }
                this.check_device_hub(true, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn cancel_repair(&mut self, cx: &mut Context<Self>) {
        if self.repair == Repair::Confirming {
            self.repair = Repair::Idle;
            cx.notify();
        }
    }

    fn press(&mut self, button: Button, cx: &mut Context<Self>) {
        if !self.interactive() {
            return;
        }
        self.user_input(cx);
        self.send(InputEvent::Button { button });
        cx.notify();
    }

    /// The toolbar's Rotate: portrait and landscape left in turn. The frame
    /// turns only once the device did, and only if nothing reset meanwhile.
    fn rotate(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone().filter(|_| self.live()) else {
            return;
        };
        let next = match self.current_orientation() {
            Orientation::Portrait | Orientation::PortraitUpsideDown => Orientation::LandscapeLeft,
            _ => Orientation::Portrait,
        };
        self.cancel_input(cx);
        self.user_input(cx);
        let epoch = self.rotate_epoch;
        let hub = self.hub.clone();
        let worktree = self.worktree.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let target = hub.target(&worktree, Some(session.device.as_str()), false)?;
                    target.backend.rotate(&target.device, next)?;
                    hub.note_orientation(&target.device, next);
                    Ok::<_, socode_emulator::EmulatorError>(())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) if this.rotate_epoch == epoch => this.visual = next,
                    Ok(()) => {}
                    Err(error) => this.error = Some(error.message),
                }
                this.refresh_session(cx);
            });
        })
        .detach();
    }

    fn give_back_control(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            self.hub.give_back_control(&session.device);
        }
        self.refresh_session(cx);
    }

    // ---- Geometry -----------------------------------------------------------

    fn current_orientation(&self) -> Orientation {
        match &self.session {
            Some(session) if session.orientation != Orientation::Portrait => session.orientation,
            _ => self.visual,
        }
    }

    fn platform(&self) -> Option<Platform> {
        (self.session.as_ref().map(|s| s.platform)).or(self.stream.as_ref().map(|s| s.platform))
    }

    fn stream_size(&self) -> Option<(u32, u32)> {
        (self.stream.as_ref().and_then(|s| s.frames.size()))
            .or_else(|| self.session.as_ref().and_then(|s| s.screen))
    }

    fn geometry(&self) -> frame::VisualGeometry {
        let reported = self.session.as_ref().map(|s| s.orientation);
        // iOS surfaces stay portrait and draw landscape turned inside them;
        // Android frames arrive upright (P1 findings, Q4).
        let turned = self.platform() == Some(Platform::Ios);
        frame::visual_geometry(self.stream_size(), reported, self.visual, turned)
    }

    fn frame_kind(&self) -> FrameKind {
        let name = self.device_name().unwrap_or_default();
        let size = self.stream_size().map(|(w, h)| (w as f32, h as f32));
        let form = self
            .session
            .as_ref()
            .map_or(FormFactor::Unknown, |s| self.hub.form_factor(&s.device));
        frame::frame_kind(&name, form, size)
    }

    fn layout(&self) -> Option<(Bounds<Pixels>, FrameLayout, frame::VisualGeometry)> {
        let body = self.body.get()?;
        let geometry = self.geometry();
        let aspect = self.stream_size().is_some().then(|| geometry.aspect());
        let layout = frame::layout(
            f32::from(body.size.width),
            f32::from(body.size.height),
            aspect,
            self.frame_kind(),
        );
        Some((body, layout, geometry))
    }

    // ---- Pointer, wheel, keyboard, paste -------------------------------------

    fn local(&self, position: gpui::Point<Pixels>) -> Option<(f32, f32)> {
        let body = self.body.get()?;
        Some((
            f32::from(position.x - body.origin.x),
            f32::from(position.y - body.origin.y),
        ))
    }

    /// [`Self::local`] for a press in progress: against its own origin.
    fn press_local(&self, position: gpui::Point<Pixels>) -> Option<(f32, f32)> {
        match self.pointer_origin {
            Some(origin) => Some((
                f32::from(position.x - origin.x),
                f32::from(position.y - origin.y),
            )),
            None => self.local(position),
        }
    }

    fn touch(&self, point: TouchPoint) {
        self.send(InputEvent::Touch {
            fingers: vec![point],
        });
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.picker = None;
        if !self.interactive() {
            return;
        }
        let (Some(point), Some(screen)) = (self.local(event.position), self.screen) else {
            return;
        };
        // A press ends a scroll in flight first.
        self.cancel_wheel();
        let turn = self.geometry().turn;
        let edges = self.platform() == Some(Platform::Ios);
        if let Some(touch) = self.pointer.begin(point, screen, turn, edges) {
            self.keys.start();
            self.user_input(cx);
            self.pointer_device = self.stream.as_ref().map(|s| s.device.clone());
            self.pointer_origin = self.body.get().map(|b| b.origin);
            self.touch(touch);
            cx.notify();
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent) {
        if !self.pointer.is_active() {
            return;
        }
        if let Some(point) = self.press_local(event.position)
            && let Some(touch) = self.pointer.moved(point)
        {
            self.touch(touch);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent) {
        if !self.pointer.is_active() {
            return;
        }
        if let Some(point) = self.press_local(event.position)
            && let Some(touch) = self.pointer.end(point)
        {
            self.touch(touch);
        }
        self.pointer_device = None;
        self.pointer_origin = None;
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        match event.touch_phase {
            TouchPhase::Started => self.wheel_lifted = false,
            TouchPhase::Ended => {
                self.wheel_lifted = true;
                return;
            }
            TouchPhase::Cancelled => {
                self.wheel_lifted = true;
                self.cancel_wheel();
                return;
            }
            TouchPhase::Moved if self.wheel_lifted => return,
            TouchPhase::Moved => {}
        }
        if !self.interactive() || self.pointer.is_active() {
            return;
        }
        let (Some(point), Some(screen)) = (self.local(event.position), self.screen) else {
            return;
        };
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
            ScrollDelta::Lines(lines) => wheel::lines_to_px((lines.x, lines.y)),
        };
        if delta.0 == 0. && delta.1 == 0. {
            return;
        }
        let turn = self.geometry().turn;
        let shown = gesture::normalize_clamped(point, screen);
        let anchor = gesture::to_device(turn, shown.0, shown.1);
        // Android scrolls with real wheel events over scrcpy (GPUI's pixel
        // deltas, unflipped; the backend makes notches of them). The drag
        // below is for iOS, which has no wheel.
        #[cfg(target_os = "macos")]
        if self.platform() == Some(Platform::Android)
            && let Some(android) = crate::shell::emulator_agent::android()
            && let Some(device) = self.stream.as_ref().map(|s| s.device.clone())
        {
            self.user_input(cx);
            self.android_wheel += 1;
            let (dx, dy) = (f64::from(delta.0), f64::from(delta.1));
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = android.scroll(&device, anchor.0, anchor.1, dx, dy) {
                        log::warn!("emulator: scroll not sent: {error}");
                    }
                })
                .detach();
            return;
        }
        let now = wheel_now();
        if !self.wheel.is_active() {
            self.user_input(cx);
        }
        let touches = self
            .wheel
            .scroll(delta, (screen.w, screen.h), turn, anchor, now);
        for touch in touches {
            self.touch(touch);
        }
        self.drive_wheel(cx);
    }

    /// Runs the wheel's 16 ms ticks until it has sent its end.
    fn drive_wheel(&mut self, cx: &mut Context<Self>) {
        if self.wheel_task.is_some() {
            return;
        }
        self.wheel_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, _| {
                        this.wheel
                            .next_tick()
                            .map(|at| at.saturating_sub(wheel_now()))
                    })
                    .ok()
                    .flatten();
                let Some(wait) = wait else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(wait.max(1)))
                    .await;
                let done = this
                    .update(cx, |this, _| {
                        for touch in this.wheel.tick(wheel_now()) {
                            this.touch(touch);
                        }
                        !this.wheel.is_active()
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| this.wheel_task = None);
        }));
    }

    fn cancel_wheel(&mut self) {
        for touch in self.wheel.cancel() {
            self.touch(touch);
        }
        self.wheel_task = None;
    }

    /// C9: a touch, a scroll, keys and a paste in flight all end.
    fn cancel_input(&mut self, cx: &mut Context<Self>) {
        if let Some(touch) = self.pointer.cancel() {
            self.touch(touch);
        }
        self.cancel_wheel();
        if self.paste.take().is_some() || self.keys.is_capturing() {
            self.send(InputEvent::ReleaseAll);
        }
        self.keys.release();
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let input = keys::KeyInput {
            key: &stroke.key,
            key_char: stroke.key_char.as_deref(),
            shift: stroke.modifiers.shift,
            command: stroke.modifiers.platform,
            control: stroke.modifiers.control,
            alt: stroke.modifiers.alt,
        };
        let interactive = self.interactive();
        if !interactive && !self.keys.is_capturing() {
            return;
        }
        match self.keys.key_down(&input, false) {
            keys::KeyOutcome::PassThrough => {}
            keys::KeyOutcome::StartCapture => {
                cx.stop_propagation();
                cx.notify();
            }
            keys::KeyOutcome::ReleaseCapture => {
                self.send(InputEvent::ReleaseAll);
                cx.stop_propagation();
                cx.notify();
            }
            keys::KeyOutcome::Send(frames) => {
                cx.stop_propagation();
                if !interactive {
                    return;
                }
                self.user_input(cx);
                for frame in frames {
                    self.send(InputEvent::Key { frame });
                }
            }
        }
    }

    /// ⌘V on the screen (C5): Android pastes through the device clipboard,
    /// iOS types the text as US keyboard frames, chunk by chunk.
    fn paste(&mut self, _: &EmulatorPaste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if !self.interactive() {
            self.error = Some(paste::PasteError::NotReady.message().into());
            cx.notify();
            return;
        }
        self.user_input(cx);
        self.keys.start();
        if self.platform() == Some(Platform::Android) {
            if text.len() > socode_emulator::keyboard::MAX_TEXT_BYTES {
                self.error = Some(paste::PasteError::TooLarge.message().into());
            } else {
                self.send(InputEvent::Paste { text });
            }
            cx.notify();
            return;
        }
        let plan = match paste::plan_paste(&text) {
            Ok(plan) => plan,
            Err(error) => {
                self.error = Some(error.message().into());
                cx.notify();
                return;
            }
        };
        let input = self.stream.as_ref().and_then(|s| s.input.clone());
        let Some(input) = input else {
            return;
        };
        self.error = None;
        // Dropping the task (another paste, blur, Escape) stops it before
        // its next chunk.
        self.paste = Some(cx.spawn(async move |this, cx| {
            for chunk in plan.chunks {
                let frames = chunk.len();
                for frame in chunk {
                    if input.send(InputEvent::Key { frame }).is_err() {
                        let _ = this.update(cx, |this, cx| {
                            this.error = Some(paste::PasteError::NotReady.message().into());
                            cx.notify();
                        });
                        return;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_millis(paste::chunk_delay_ms(frames)))
                    .await;
            }
            let _ = this.update(cx, |this, _| this.paste = None);
        }));
        cx.notify();
    }

    fn blurred(&mut self, cx: &mut Context<Self>) {
        if self.keys.is_capturing() || self.paste.is_some() || self.pointer.is_active() {
            self.cancel_input(cx);
        }
    }

    /// Copies `text` to the clipboard (example prompts use the same helper).
    pub(crate) fn copy_text(text: &str, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    }

    // ---- Drawing -------------------------------------------------------------

    fn key_context(&self) -> KeyContext {
        let mut context = KeyContext::new_with_defaults();
        context.add(KEY_CONTEXT);
        if self.keys.is_capturing() {
            context.add("capturing");
        }
        context
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let slot = self.body.clone();
        let measured = self.body.get();
        let view = cx.entity().downgrade();
        let probe = canvas(
            move |bounds, window, _| {
                if measured != Some(bounds) {
                    slot.set(Some(bounds));
                    window.refresh();
                }
            },
            move |_, _, window, _| {
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |this, _| this.mouse_move(event));
                    }
                });
                let released = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = released.update(cx, |this, _| this.mouse_up(event));
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let mut body = div()
            .id("emulator-body")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(content(0.04))
            .child(probe);
        // The device frame is laid out from the body's bounds of this very
        // frame, in prepaint: a notice that appears above it (Device Hub's,
        // two lines long) can no longer push the frame past the pane's
        // bottom for a frame (R1's finding).
        let _ = window;
        let entity = cx.entity();
        let frame = canvas(
            move |bounds, window, cx| {
                let mut element = entity.update(cx, |this, cx| {
                    this.body.set(Some(bounds));
                    let (_, layout, geometry) = this.layout()?;
                    Some(this.device_frame(&layout, geometry, window, cx))
                });
                if let Some(element) = &mut element {
                    element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                }
                element
            },
            |_, element, window, cx| {
                if let Some(mut element) = element {
                    element.paint(window, cx);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        body = body.child(frame);
        body.into_any_element()
    }

    fn device_frame(
        &mut self,
        layout: &FrameLayout,
        geometry: frame::VisualGeometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chrome = layout.chrome;
        let screen = layout.screen;
        self.screen = Some(gesture::content_rect(screen, geometry.aspect()));
        let at = |rect: Rect| {
            div()
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px(rect.w))
                .h(px(rect.h))
        };
        let shell = at(layout.shell)
            .rounded(px(chrome.outer_radius))
            .bg(gpui::black())
            .border_1()
            .border_color(theme::black(0.25))
            .shadow(vec![gpui::BoxShadow {
                color: theme::black(0.35),
                offset: gpui::point(px(0.), px(18.)),
                blur_radius: px(48.),
                spread_radius: px(0.),
                inset: false,
            }]);
        let buttons = layout
            .buttons
            .iter()
            .map(|button| at(button.rect).rounded(px(2.)).bg(theme::black(0.8)));
        let frame = self.stream.as_ref().and_then(|s| s.frames.latest());
        let disconnected = self.stream_error.is_some()
            || self
                .stream
                .as_ref()
                .is_some_and(|s| s.frames.is_disconnected())
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.state == SessionState::Disconnected);
        let rotation = match geometry.turn {
            Turn::R0 => SurfaceRotation::R0,
            Turn::R90 => SurfaceRotation::R90,
            Turn::R180 => SurfaceRotation::R180,
            Turn::R270 => SurfaceRotation::R270,
        };
        let capturing = self.keys.is_capturing();
        let label = if capturing {
            copy::SCREEN_CAPTURED
        } else {
            copy::SCREEN
        };
        let mut screen_el = at(screen)
            .id("emulator-screen")
            .role(gpui::Role::Image)
            .aria_label(label)
            .track_focus(&self.focus)
            .key_context(self.key_context())
            .rounded(px(chrome.inner_radius))
            .overflow_hidden()
            .bg(gpui::black())
            .border_1()
            .border_color(theme::white(if capturing { 0.35 } else { 0.1 }))
            .when(self.interactive(), |d| d.cursor_pointer())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.mouse_down(event, window, cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                this.scroll(event, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.key_down(event, cx);
            }))
            .on_action(cx.listener(Self::paste));
        if let Some(frame) = frame {
            screen_el = screen_el.child(
                gpui::surface(frame.buffer.retained())
                    .size_full()
                    .object_fit(ObjectFit::Fill)
                    .corner_radii(px(chrome.inner_radius))
                    .rotation(rotation),
            );
        }
        let placeholder: Option<SharedString> = if self.busy.is_some()
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.state == SessionState::Starting)
        {
            Some(copy::CONNECTING.into())
        } else if let Some(note) = self.extras.screen_note.clone().filter(|_| {
            self.stream
                .as_ref()
                .is_none_or(|s| s.frames.latest().is_none())
        }) {
            // L4: a physical iPhone on the network has no screen.
            Some(note.into())
        } else if disconnected && self.session.is_some() {
            Some(copy::DISCONNECTED.into())
        } else if self.session.is_none() {
            Some(copy::NO_EMULATOR.into())
        } else if self
            .stream
            .as_ref()
            .is_none_or(|s| s.frames.latest().is_none())
        {
            Some(copy::PREVIEW.into())
        } else {
            None
        };
        if let Some(text) = placeholder {
            let has_frame = self
                .stream
                .as_ref()
                .is_some_and(|s| s.frames.latest().is_some());
            let connect = self.session.is_none() && self.busy.is_none() && self.enabled();
            screen_el = screen_el.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .items_center()
                    .justify_center()
                    .px_4()
                    .when(has_frame, |d| d.bg(theme::black(0.55)))
                    .text_size(px(13.))
                    .text_color(theme::white(0.75))
                    .child(div().text_center().child(text))
                    .when(connect, |d| {
                        d.child(
                            crate::settings::widgets::secondary_button(
                                "emulator-screen-connect",
                                "Connect",
                                false,
                                false,
                            )
                            .text_color(theme::white(0.85))
                            .border_color(theme::white(0.25))
                            .child("Connect")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.attach(None, cx);
                            })),
                        )
                    }),
            );
        }
        if capturing {
            let _ = window;
        }
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(shell)
            .children(buttons)
            .child(screen_el)
            .into_any_element()
    }
}

/// The wheel's clock: milliseconds since the first call.
fn wheel_now() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

impl Render for EmulatorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_paint.set(Instant::now());
        if self._blur.is_none() {
            self._blur = Some(cx.on_blur(&self.focus.clone(), window, |this, _, cx| {
                this.blurred(cx);
            }));
        }
        if self.auto == AutoAttach::Pending {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| this.auto_attach(cx));
            })
            .detach();
        }
        // B9: drawn again after parking, so follow the frames again.
        if self.stream.as_ref().is_some_and(|s| s.following.is_none()) {
            if let Some(stream) = &mut self.stream {
                stream.last_notify = None;
            }
            self.follow_frames(cx);
        }
        let toolbar = self.toolbar(window, cx);
        let body = self.body(window, cx);
        div()
            .id("emulator-view")
            .debug_selector(|| "emulator-view".into())
            .role(gpui::Role::Region)
            .aria_label(copy::TITLE)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::pane_fill())
            .child(toolbar)
            .children(self.notice(cx))
            .child(body)
            .children(self.picker_popover(window, cx))
            .children(self.menu_popover(cx))
    }
}
