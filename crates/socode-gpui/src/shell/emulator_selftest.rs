//! The emulator tab checked from the inside, with fake devices, in a build
//! nobody is using (task.md P5 "Done"). With `SOCODE_EMULATOR_SELFTEST` set
//! to a file and `SOCODE_EMULATOR_FAKE=1`, a build with the `selftest`
//! feature opens the emulator with ⌘⌥⇧E, picks the fake iPhone, sends a
//! click, a scroll, typing and a paste through the window's own event path,
//! rotates, lets an agent drive and the user take over, moves the view to
//! its own window and back, closes and reopens the tab within the close
//! delay, and opens the settings page. It writes what it found to that file
//! step by step and quits. `SOCODE_EMULATOR_SELFTEST_SHOTS` names a folder
//! for pictures of the window (drawn again off screen: no screen recording
//! permission needed). Run it against a throwaway data directory
//! (`SOCODE_NATIVE_DATA_DIR`).
//!
//! With `SOCODE_EMULATOR_SELFTEST_DEVICE=<device id>` instead of the fake
//! devices (P6), it runs the same tab against a real simulator or AVD (an
//! iOS UDID, or `avd:<name>` for an Android virtual device that is not
//! running): connect, Settings, a click, a scroll, typing and a paste into
//! a search field, Rotate with the device's own orientation, Home, the
//! separate window, on iOS a simulated Device Hub takeover (the guest's
//! flag, then Repair Input), then Shut down. What reached the device is
//! read back from its accessibility tree and the frames.
mod r5;

use super::*;
use crate::emulator::EmulatorView;
use gpui::{
    AnyWindowHandle, AsyncWindowContext, Keystroke, Modifiers, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, ScrollDelta, ScrollWheelEvent, TouchPhase, WeakEntity, point,
};
use serde_json::{Value, json};
use socode_emulator::contract::{AxNode, Button, DeviceId, InputEvent, Phase, Platform};
use socode_emulator::hub_api::EmulatorHubApi;
use socode_emulator::hub_api::fake::FAKE_IPHONE_UDID;
use std::path::PathBuf;
use std::time::Duration;

type Cx = AsyncWindowContext;

struct Driver {
    shell: WeakEntity<Shell>,
    out: PathBuf,
    shots: Option<PathBuf>,
    steps: Vec<Value>,
}

impl Shell {
    pub(super) fn start_emulator_selftest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(out) = std::env::var_os("SOCODE_EMULATOR_SELFTEST") else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let mut driver = Driver {
                shell: this,
                out: PathBuf::from(out),
                shots: std::env::var_os("SOCODE_EMULATOR_SELFTEST_SHOTS").map(PathBuf::from),
                steps: Vec::new(),
            };
            driver.write(false);
            driver.run(cx).await;
            driver.write(true);
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}

impl Driver {
    fn record(&mut self, name: &str, pass: bool, detail: Value) {
        self.steps
            .push(json!({ "name": name, "pass": pass, "detail": detail }));
        self.write(false);
    }

    fn write(&self, finished: bool) {
        let report = json!({ "finished": finished, "steps": self.steps });
        let _ = std::fs::write(
            &self.out,
            serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    }

    async fn pause(&self, cx: &mut Cx, millis: u64) {
        cx.background_executor()
            .timer(Duration::from_millis(millis))
            .await;
    }

    fn shell<R>(
        &self,
        cx: &mut Cx,
        f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
    ) -> Option<R> {
        self.shell.update_in(cx, f).ok()
    }

    /// A picture of `window` (this one when `None`).
    async fn shot(&mut self, cx: &mut Cx, name: &str, window: Option<AnyWindowHandle>) {
        let Some(folder) = self.shots.clone() else {
            return;
        };
        self.pause(cx, 400).await;
        let _ = std::fs::create_dir_all(&folder);
        let path = folder.join(format!("{name}.png"));
        let image = match window {
            None => cx.update(|window, _| window.render_to_image()).ok(),
            Some(handle) => cx
                .update(|_, cx| handle.update(cx, |_, window, _| window.render_to_image()))
                .ok()
                .and_then(Result::ok),
        };
        let saved = match image {
            Some(Ok(image)) => image.save(&path).map_err(|e| e.to_string()),
            Some(Err(error)) => Err(error.to_string()),
            None => Err("no window".into()),
        };
        self.record(
            &format!("picture {name}"),
            saved.is_ok(),
            json!({ "file": path, "error": saved.err() }),
        );
    }

    fn event(&self, cx: &mut Cx, event: PlatformInput) {
        let _ = cx.update(|window, cx| window.dispatch_event(event, cx));
    }

    async fn keys(&self, cx: &mut Cx, keys: &str) {
        for key in keys.split(' ') {
            if let Ok(keystroke) = Keystroke::parse(key) {
                let _ = cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx));
            }
            self.pause(cx, 80).await;
        }
    }

    async fn click(&self, cx: &mut Cx, at: Point<Pixels>, drag_to: Option<Point<Pixels>>) {
        let modifiers = Modifiers::default();
        self.event(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                modifiers,
                pressed_button: None,
            }),
        );
        self.pause(cx, 50).await;
        self.event(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                position: at,
                modifiers,
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }),
        );
        self.pause(cx, 40).await;
        let mut end = at;
        if let Some(to) = drag_to {
            for step in 1..=6 {
                let t = step as f32 / 6.;
                end = point(at.x + (to.x - at.x) * t, at.y + (to.y - at.y) * t);
                self.event(
                    cx,
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: end,
                        modifiers,
                        pressed_button: Some(MouseButton::Left),
                    }),
                );
                self.pause(cx, 20).await;
            }
        }
        self.event(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                position: end,
                modifiers,
                button: MouseButton::Left,
                click_count: 1,
            }),
        );
        self.pause(cx, 100).await;
    }

    /// The emulator pane of this window and its view.
    fn pane(&self, cx: &mut Cx) -> Option<(i64, Entity<EmulatorView>)> {
        self.shell(cx, |shell, _, cx| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            Some((pane, shell.emulator_view(pane, cx)?))
        })
        .flatten()
    }

    fn probe(&self, cx: &mut Cx) -> Value {
        match self.pane(cx) {
            Some((_, view)) => cx
                .update(|_, cx| view.read(cx).probe())
                .unwrap_or(Value::Null),
            None => Value::Null,
        }
    }

    async fn until(&self, cx: &mut Cx, millis: u64, done: impl Fn(&Value) -> bool) -> Value {
        let mut probe = self.probe(cx);
        for _ in 0..millis / 100 {
            if done(&probe) {
                break;
            }
            self.pause(cx, 100).await;
            probe = self.probe(cx);
        }
        probe
    }

    fn inputs(&self) -> Vec<InputEvent> {
        super::emulator_agent::FAKES
            .get()
            .map(|fakes| fakes[0].input_events(&DeviceId::new(FAKE_IPHONE_UDID)))
            .unwrap_or_default()
    }

    fn screen_center(probe: &Value) -> Option<Point<Pixels>> {
        let s = probe["screen"].as_array()?;
        let f = |i: usize| s[i].as_f64().unwrap_or(0.) as f32;
        Some(point(px(f(0) + f(2) / 2.), px(f(1) + f(3) / 2.)))
    }

    fn worktree(&self, cx: &mut Cx) -> Option<PathBuf> {
        let (_, view) = self.pane(cx)?;
        cx.update(|_, cx| view.read(cx).worktree().to_path_buf())
            .ok()
    }

    async fn run(&mut self, cx: &mut Cx) {
        if std::env::var_os("SOCODE_EMULATOR_SELFTEST_R5").is_some() {
            return self.run_r5(cx).await;
        }
        if let Some(device) = std::env::var_os("SOCODE_EMULATOR_SELFTEST_DEVICE") {
            let device = device.to_string_lossy().into_owned();
            return self.run_real(cx, &device).await;
        }
        if std::env::var_os("SOCODE_EMULATOR_SELFTEST_PICKER").is_some() {
            return self.run_picker(cx).await;
        }
        self.pause(cx, 1500).await;
        let _ = cx.update(|window, cx| {
            cx.activate(true);
            window.activate_window();
        });
        self.shell(cx, |shell, _, cx| {
            if shell.onboarding.take().is_some() {
                shell.workspace.preferences.onboarded = true;
            }
            if shell.terminal_owner().is_none() && shell.project_session_for_terminal().is_none() {
                shell.new_chat(cx);
            }
            cx.notify();
        });
        self.pause(cx, 1500).await;

        // B6, B14: ⌘⌥⇧E opens the emulator as a pane right of the chat.
        self.keys(cx, "cmd-alt-shift-e").await;
        self.pause(cx, 600).await;
        let placed = self.shell(cx, |shell, _, _| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            let tab = shell.workspace.tab_of(pane)?;
            let leaves = shell.workspace.layout(tab).leaf_ids();
            Some(json!({ "pane": pane, "leaves": leaves, "active": shell.workspace.active }))
        });
        let placed = placed.flatten().unwrap_or(Value::Null);
        let right = placed["leaves"]
            .as_array()
            .is_some_and(|l| l.len() >= 2 && l.last() == Some(&placed["pane"]));
        self.record(
            "cmd-alt-shift-e opens an emulator pane right of the chat",
            right,
            placed,
        );

        // A10, A24: nothing remembered, so the picker asks.
        let probe = self
            .until(cx, 8000, |p| {
                p["picker"] == true && p["devices"].as_u64() > Some(0)
            })
            .await;
        self.record(
            "first use asks for a device and lists the devices",
            probe["selection"] == "first_use" && probe["devices"].as_u64() == Some(3),
            probe,
        );
        self.shot(cx, "01-picker", None).await;

        // A3: pick the iPhone; it boots and shows live frames.
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx
                .update(|_, cx| view.update(cx, |view, cx| view.pick_device(FAKE_IPHONE_UDID, cx)));
        }
        let probe = self
            .until(cx, 15000, |p| {
                p["session"]["state"] == "live" && p["frame"].is_array() && p["screen"].is_array()
            })
            .await;
        self.record(
            "picking the iPhone connects and shows frames in its frame",
            probe["session"]["state"] == "live" && probe["title"] == "iPhone 17 Pro",
            probe.clone(),
        );
        self.shot(cx, "02-live", None).await;
        let tab_title = self.shell(cx, |shell, _, cx| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            shell.tab_face(pane, cx).map(|f| f.title)
        });
        self.record(
            "the tab is named after the device",
            tab_title.clone().flatten().as_deref() == Some("iPhone 17 Pro"),
            json!(tab_title),
        );

        // C1: a click is one touch, begin then end.
        let before = self.inputs().len();
        if let Some(center) = Self::screen_center(&probe) {
            self.click(cx, center, None).await;
        }
        let touches: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Touch { fingers } => {
                    Some((fingers[0].phase, fingers[0].x, fingers[0].y))
                }
                _ => None,
            })
            .collect();
        let tapped = touches.first().is_some_and(|t| {
            t.0 == Phase::Begin && (t.1 - 0.5).abs() < 0.02 && (t.2 - 0.5).abs() < 0.02
        }) && touches.last().is_some_and(|t| t.0 == Phase::End);
        self.record(
            "a click in the middle is a touch at (0.5, 0.5)",
            tapped,
            json!(format!("{touches:?}")),
        );

        // C1, C2: a drag up from the bottom edge is tagged as the home edge.
        let before = self.inputs().len();
        if let Some(s) = probe["screen"].as_array() {
            let f = |i: usize| s[i].as_f64().unwrap_or(0.) as f32;
            let from = point(px(f(0) + f(2) / 2.), px(f(1) + f(3) * 0.97));
            let to = point(px(f(0) + f(2) / 2.), px(f(1) + f(3) * 0.5));
            self.click(cx, from, Some(to)).await;
        }
        let drag: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Touch { fingers } => Some((fingers[0].phase, fingers[0].edge)),
                _ => None,
            })
            .collect();
        let edged = drag.len() >= 3
            && drag.iter().all(|(_, edge)| *edge == Some(3))
            && drag.iter().any(|(phase, _)| *phase == Phase::Move);
        self.record(
            "a drag from the bottom edge moves with the home edge",
            edged,
            json!(format!("{drag:?}")),
        );

        // C3: a scroll is a slow drag that ends by itself.
        let before = self.inputs().len();
        if let Some(center) = Self::screen_center(&probe) {
            for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Moved] {
                self.event(
                    cx,
                    PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: center,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
                        modifiers: Modifiers::default(),
                        touch_phase: phase,
                    }),
                );
                self.pause(cx, 16).await;
            }
            self.event(
                cx,
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: center,
                    delta: ScrollDelta::Pixels(point(px(0.), px(0.))),
                    modifiers: Modifiers::default(),
                    touch_phase: TouchPhase::Ended,
                }),
            );
            // Momentum after the lift is ignored (open question 25).
            self.event(
                cx,
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: center,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
                    modifiers: Modifiers::default(),
                    touch_phase: TouchPhase::Moved,
                }),
            );
        }
        self.pause(cx, 1500).await;
        let scroll: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Touch { fingers } => Some((fingers[0].phase, fingers[0].y)),
                _ => None,
            })
            .collect();
        let begins = scroll.iter().filter(|(p, _)| *p == Phase::Begin).count();
        let scrolled = begins == 1
            && scroll.last().is_some_and(|(p, _)| *p == Phase::End)
            && scroll
                .first()
                .zip(scroll.last())
                .is_some_and(|(a, b)| b.1 < a.1);
        self.record(
            "a scroll up is one slow upward drag, ended, momentum ignored",
            scrolled,
            json!(format!("{scroll:?}")),
        );

        // C4, C13: Enter starts the capture, letters go as HID frames, Escape
        // releases and is not sent.
        // The clicks above captured the keyboard already: release it first.
        self.keys(cx, "escape").await;
        let before = self.inputs().len();
        self.keys(cx, "enter").await;
        let capturing = self.probe(cx)["capturing"] == true;
        self.keys(cx, "h shift-i tab").await;
        self.keys(cx, "escape").await;
        let after = self.probe(cx);
        let keys: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Key { frame } => Some((frame.usage, frame.down)),
                _ => None,
            })
            .collect();
        let typed = keys
            == vec![
                (11, true),
                (11, false),
                (225, true),
                (12, true),
                (12, false),
                (225, false),
                (43, true),
                (43, false),
            ];
        self.record(
            "Enter captures, h, I and Tab are sent as HID frames, Escape releases",
            capturing && typed && after["capturing"] == false,
            json!({ "keys": format!("{keys:?}"), "capturing": capturing }),
        );

        // C5: ⌘V types the clipboard.
        let before = self.inputs().len();
        let _ = cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("ok".into()));
        });
        self.keys(cx, "enter cmd-v").await;
        self.pause(cx, 300).await;
        self.keys(cx, "escape").await;
        let pasted: Vec<_> = self.inputs()[before..]
            .iter()
            .filter_map(|e| match e {
                InputEvent::Key { frame } if frame.down => Some(frame.usage),
                _ => None,
            })
            .collect();
        self.record(
            "Cmd-V pastes the clipboard as key frames",
            pasted == vec![18, 14],
            json!(pasted),
        );

        // B3: Rotate turns the frame to landscape.
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.press_rotate(cx)));
        }
        let probe = self
            .until(cx, 5000, |p| {
                p["session"]["orientation"] == "landscape_left"
            })
            .await;
        self.record(
            "Rotate turns the device and the frame to landscape",
            probe["turn"] == "R90",
            probe,
        );
        self.shot(cx, "03-landscape", None).await;
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.press_rotate(cx)));
        }
        self.until(cx, 5000, |p| p["session"]["orientation"] == "portrait")
            .await;

        // C7: an agent drives; a click takes control; the agent is refused.
        let worktree = self.worktree(cx);
        let hub = cx.update(|_, cx| Shell::emulator_hub(cx)).ok().flatten();
        if let (Some(hub), Some(worktree)) = (hub.clone(), worktree.clone()) {
            let agent = hub.target(&worktree, None, true).is_ok();
            self.pause(cx, 300).await;
            let probe = self.probe(cx);
            if let Some(center) = Self::screen_center(&probe) {
                self.click(cx, center, None).await;
            }
            let refused = hub.target(&worktree, None, true).err();
            self.pause(cx, 300).await;
            let probe = self.probe(cx);
            self.record(
                "clicking while an agent drives takes control; the agent gets emulator_user_control",
                agent
                    && refused
                        .as_ref()
                        .is_some_and(|e| e.code.as_str() == "emulator_user_control")
                    && probe["session"]["user_control"].is_number(),
                json!({ "refused": refused.map(|e| e.to_string()), "probe": probe }),
            );
            self.shot(cx, "04-user-control", None).await;
            if let Some(device) = probe["session"]["device"].as_str() {
                hub.give_back_control(&DeviceId::new(device));
            }
        }

        // F1, C10, D20: Device Hub holds the input; the tab says so and its
        // Repair Input asks first, then repairs.
        if let Some(fake) = super::emulator_agent::FAKES.get().map(|f| f[0].clone()) {
            fake.set_input_blocked(Some(
                "Xcode's Device Hub has taken over input for this simulator.",
            ));
            if let Some((_, view)) = self.pane(cx) {
                let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.recheck_device_hub(cx)));
            }
            let shown = self.until(cx, 3000, |p| p["device_hub"].is_string()).await;
            self.shot(cx, "07-device-hub", None).await;
            if let Some((_, view)) = self.pane(cx) {
                let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.press_repair(false, cx)));
            }
            let asking = self.probe(cx);
            self.shot(cx, "08-repair-confirm", None).await;
            if let Some((_, view)) = self.pane(cx) {
                let _ = cx.update(|_, cx| view.update(cx, |view, cx| view.press_repair(true, cx)));
            }
            let repaired = self
                .until(cx, 3000, |p| {
                    p["device_hub"].is_null() && p["repair"] == "Idle"
                })
                .await;
            let called = fake
                .calls()
                .iter()
                .any(|c| c.starts_with("action:repair_input"));
            self.record(
                "Device Hub's hold shows a notice; Repair Input confirms, then repairs",
                shown["device_hub"].is_string()
                    && asking["repair"] == "Confirming"
                    && repaired["device_hub"].is_null()
                    && called,
                json!({ "shown": shown["device_hub"], "asking": asking["repair"], "after": repaired["device_hub"], "called": called }),
            );
        }

        // B15: the same view moves to a window of its own and back.
        let pane = self.pane(cx);
        if let Some((pane, view)) = pane.clone() {
            self.shell(cx, |shell, window, cx| {
                shell.move_emulator_to_window(pane, true, window, cx)
            });
            self.pause(cx, 1200).await;
            let moved = self.shell(cx, |shell, _, cx| {
                let same = shell
                    .emulator_views
                    .get(&pane)
                    .is_some_and(|slot| slot.view == view);
                json!({
                    "in_tab": shell.workspace.tab_of(pane).is_some(),
                    "window": shell.emulator_windows.contains_key(&pane),
                    "same_view": same,
                    "probe": view.read(cx).probe(),
                })
            });
            let moved = moved.unwrap_or(Value::Null);
            self.record(
                "Move to Separate Window keeps the live view in a window",
                moved["in_tab"] == false
                    && moved["window"] == true
                    && moved["same_view"] == true
                    && moved["probe"]["session"]["state"] == "live",
                moved,
            );
            let handle = self
                .shell(cx, |shell, _, _| shell.emulator_windows.get(&pane).copied())
                .flatten();
            if let Some(handle) = handle {
                self.shot(cx, "05-window", Some(handle.into())).await;
            }
            self.shell(cx, |shell, window, cx| {
                shell.move_emulator_to_pane(pane, window, cx)
            });
            self.pause(cx, 800).await;
            let back = self.shell(cx, |shell, _, cx| {
                json!({
                    "in_tab": shell.workspace.tab_of(pane).is_some(),
                    "window": shell.emulator_windows.contains_key(&pane),
                    "probe": view.read(cx).probe(),
                })
            });
            let back = back.unwrap_or(Value::Null);
            self.record(
                "Move Back to Pane puts the same live view back in its tab",
                back["in_tab"] == true
                    && back["window"] == false
                    && back["probe"]["session"]["state"] == "live",
                back,
            );
        }

        // B8: closing the tab and reopening it within 1.5 s keeps the device.
        if let (Some((pane, _)), Some(hub), Some(worktree)) = (pane, hub, worktree) {
            self.shell(cx, |shell, window, cx| {
                shell.open_emulator_pane(pane, window, cx);
                shell.finish_close_pane(pane, window, cx);
            });
            // L9: nothing draws the device now, so its stream pauses.
            self.pause(cx, 1000).await;
            let device = DeviceId::new(FAKE_IPHONE_UDID);
            let paused_closed = hub.stream_paused(&device);
            self.keys(cx, "cmd-shift-t").await;
            self.pause(cx, 2500).await;
            let paused_shown = hub.stream_paused(&device);
            self.record(
                "a closed tab pauses its device's stream and reopening resumes it",
                paused_closed && !paused_shown,
                json!({ "closed": paused_closed, "reopened": paused_shown }),
            );
            let kept = hub.session_for(&worktree).is_some();
            let reopened = self
                .shell(cx, |shell, _, _| shell.workspace.emulator_panes.len())
                .unwrap_or(0);
            self.record(
                "a tab reopened within the close delay keeps its device",
                kept && reopened == 1,
                json!({ "kept": kept, "panes": reopened }),
            );
            let pane = self
                .shell(cx, |shell, _, _| {
                    shell.workspace.emulator_panes.keys().next().copied()
                })
                .flatten();
            if let Some(pane) = pane {
                self.shell(cx, |shell, window, cx| {
                    shell.open_emulator_pane(pane, window, cx);
                    shell.finish_close_pane(pane, window, cx);
                });
            }
            self.pause(cx, 2500).await;
            let gone = hub.session_for(&worktree).is_none();
            let booted = hub.booted_by_socode(&DeviceId::new(FAKE_IPHONE_UDID));
            self.record(
                "closing the tab lets the device go after the delay and shuts down what SOCode booted",
                gone && !booted,
                json!({ "session_gone": gone, "still_booted_by_socode": booted }),
            );
        }

        // E1: the settings page.
        self.shell(cx, |shell, window, cx| {
            shell.open_settings(crate::settings::Section::MobileEmulator, window, cx)
        });
        self.pause(cx, 2500).await;
        self.shot(cx, "06-settings", None).await;

        // F3: the emulator open again, then the feature turned off.
        self.shell(cx, |shell, window, cx| shell.new_emulator_pane(window, cx));
        self.pause(cx, 1000).await;
        if self.probe(cx)["session"].is_null() {
            self.view_do(cx, |view, cx| view.pick_device(FAKE_IPHONE_UDID, cx));
        }
        let live = self
            .until(cx, 15000, |p| p["session"]["state"] == "live")
            .await;
        self.record(
            "the emulator opens again for the feature switch",
            live["session"]["state"] == "live",
            live.clone(),
        );
        self.feature_off(cx, live["session"]["state"] == "live")
            .await;
    }

    /// B12: pictures of the device picker (best with
    /// `SOCODE_EMULATOR_FAKE=mix`): on first use, over a live screen, moved
    /// with the arrow keys, searching, and with nothing found.
    async fn run_picker(&mut self, cx: &mut Cx) {
        self.pause(cx, 1500).await;
        let _ = cx.update(|window, cx| {
            cx.activate(true);
            window.activate_window();
        });
        self.shell(cx, |shell, _, cx| {
            if shell.onboarding.take().is_some() {
                shell.workspace.preferences.onboarded = true;
            }
            if shell.terminal_owner().is_none() && shell.project_session_for_terminal().is_none() {
                shell.new_chat(cx);
            }
            cx.notify();
        });
        self.pause(cx, 1500).await;
        self.keys(cx, "cmd-alt-shift-e").await;
        let probe = self
            .until(cx, 8000, |p| {
                p["picker"] == true && p["devices"].as_u64() > Some(0)
            })
            .await;
        self.record(
            "the picker opens on first use",
            probe["picker"] == true,
            probe,
        );
        self.picker_shot(cx, "picker-01-first-use").await;

        if let Some((_, view)) = self.pane(cx) {
            let _ = cx
                .update(|_, cx| view.update(cx, |view, cx| view.pick_device(FAKE_IPHONE_UDID, cx)));
        }
        let live = self
            .until(cx, 15000, |p| p["session"]["state"] == "live")
            .await;
        self.record(
            "the iPhone goes live",
            live["session"]["state"] == "live",
            live,
        );
        self.pause(cx, 800).await;
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| view.open_device_picker(window, cx))
            });
        }
        self.until(cx, 4000, |p| p["picker"] == true).await;
        self.picker_shot(cx, "picker-02-over-live").await;

        self.keys(cx, "down down down").await;
        self.picker_shot(cx, "picker-03-keyboard").await;

        self.keys(cx, "t a b l e t").await;
        self.picker_shot(cx, "picker-04-search-tablet").await;

        self.keys(
            cx,
            "backspace backspace backspace backspace backspace backspace",
        )
        .await;
        self.keys(cx, "u n a u t h").await;
        self.picker_shot(cx, "picker-05-search-unavailable").await;

        self.keys(cx, "cmd-a backspace z z z").await;
        self.picker_shot(cx, "picker-06-no-match").await;

        self.keys(cx, "escape").await;
        let closed = self.until(cx, 2000, |p| p["picker"] == false).await;
        self.record(
            "Escape closes the picker",
            closed["picker"] == false,
            json!({}),
        );
    }

    /// A picture with what the picker lists and highlights.
    async fn picker_shot(&mut self, cx: &mut Cx, name: &str) {
        self.pause(cx, 300).await;
        let listed = match self.pane(cx) {
            Some((_, view)) => cx
                .update(|_, cx| view.read(cx).picker_probe(cx))
                .unwrap_or(Value::Null),
            None => Value::Null,
        };
        self.record(&format!("picker {name}"), true, listed);
        self.shot(cx, name, None).await;
    }

    /// F3: turning the feature off closes every emulator tab, stops the
    /// device's session and makes every tool answer `emulator_disabled`.
    async fn feature_off(&mut self, cx: &mut Cx, had_tab: bool) {
        let hub = cx.update(|_, cx| Shell::emulator_hub(cx)).ok().flatten();
        let worktree = self.worktree(cx);
        self.shell(cx, |shell, _, cx| {
            shell.workspace.preferences.mobile_emulator_enabled = false;
            shell.apply_emulator_preferences(cx);
        });
        self.pause(cx, 1500).await;
        let panes = self
            .shell(cx, |shell, _, _| {
                shell.workspace.emulator_panes.len() + shell.emulator_windows.len()
            })
            .unwrap_or(usize::MAX);
        let mut answers = Vec::new();
        if let (Some(hub), Some(worktree)) = (hub.clone(), worktree.clone()) {
            // Give quit time to stop the session (it shuts down what SOCode booted).
            for _ in 0..100 {
                if hub.session_for(&worktree).is_none() {
                    break;
                }
                self.pause(cx, 100).await;
            }
            let scope = socode_core::emulator_bridge::Scope {
                session: 1,
                worktree: worktree.clone(),
            };
            for tool in socode_emulator::tools::ALL_TOOLS {
                let output =
                    socode_core::emulator_bridge::tools::run(&*hub, &scope, tool, &json!({}));
                let text = match output.content.first() {
                    Some(socode_core::browser::Content::Text(text)) => text.clone(),
                    _ => String::new(),
                };
                answers.push((
                    tool,
                    output.is_error && text.starts_with("emulator_disabled"),
                ));
            }
        }
        let session_gone = match (&hub, &worktree) {
            (Some(hub), Some(worktree)) => hub.session_for(worktree).is_none(),
            _ => false,
        };
        let all_disabled = !answers.is_empty() && answers.iter().all(|(_, off)| *off);
        self.record(
            "turning the feature off closes the emulator and every tool answers emulator_disabled",
            had_tab && panes == 0 && session_gone && all_disabled,
            json!({
                "had_tab": had_tab,
                "emulator_panes_and_windows": panes,
                "session_gone": session_gone,
                "tools": answers.iter().map(|(t, off)| json!({"tool": t, "disabled": off})).collect::<Vec<_>>(),
            }),
        );
    }

    // ---- Real devices (P6) -------------------------------------------------

    /// The hub and this tab's worktree.
    fn hub_and_worktree(
        &self,
        cx: &mut Cx,
    ) -> Option<(Arc<socode_emulator::hub::EmulatorHub>, PathBuf)> {
        let hub = cx.update(|_, cx| Shell::emulator_hub(cx)).ok().flatten()?;
        Some((hub, self.worktree(cx)?))
    }

    /// Runs `f` against the worktree's device off the main thread.
    async fn on_device<R: Send + 'static>(
        &self,
        cx: &mut Cx,
        f: impl FnOnce(&socode_emulator::hub_api::Target) -> R + Send + 'static,
    ) -> Option<R> {
        let (hub, worktree) = self.hub_and_worktree(cx)?;
        cx.background_executor()
            .spawn(async move {
                let target = hub.target(&worktree, None, false).ok()?;
                Some(f(&target))
            })
            .await
    }

    /// The accessibility tree as `(role, text, centre x, centre y)` rows.
    async fn ax(&self, cx: &mut Cx) -> Vec<(String, String, f64, f64)> {
        fn walk(nodes: &[AxNode], out: &mut Vec<(String, String, f64, f64)>) {
            for node in nodes {
                let text = if node.value == node.label {
                    node.label.clone()
                } else {
                    format!("{} {}", node.label, node.value).trim().to_string()
                };
                out.push((
                    node.role.clone(),
                    text,
                    node.frame.x + node.frame.width / 2.,
                    node.frame.y + node.frame.height / 2.,
                ));
                walk(&node.children, out);
            }
        }
        let nodes = self
            .on_device(cx, |t| t.backend.accessibility(&t.device, 500))
            .await
            .and_then(Result::ok)
            .unwrap_or_default();
        let mut rows = Vec::new();
        walk(&nodes, &mut rows);
        rows
    }

    /// The tree once two reads in a row agree (apps lay out again after a
    /// launch), at most ~20 s.
    async fn stable_ax(&self, cx: &mut Cx) -> Vec<(String, String, f64, f64)> {
        let mut last = self.ax(cx).await;
        for _ in 0..8 {
            self.pause(cx, 800).await;
            let next = self.ax(cx).await;
            let settled = !next.is_empty()
                && next.len() == last.len()
                && next
                    .iter()
                    .zip(&last)
                    .all(|(a, b)| a.1 == b.1 && (a.3 - b.3).abs() < 0.005);
            last = next;
            if settled {
                break;
            }
        }
        last
    }

    /// The window point of a normalized screen point (portrait only).
    fn at(probe: &Value, x: f64, y: f64) -> Option<Point<Pixels>> {
        let s = probe["screen"].as_array()?;
        let f = |i: usize| s[i].as_f64().unwrap_or(0.);
        Some(point(
            px((f(0) + f(2) * x) as f32),
            px((f(1) + f(3) * y) as f32),
        ))
    }

    fn view_do(&self, cx: &mut Cx, f: impl FnOnce(&mut EmulatorView, &mut Context<EmulatorView>)) {
        if let Some((_, view)) = self.pane(cx) {
            let _ = cx.update(|_, cx| view.update(cx, f));
        }
    }

    /// Settings in front, from its top: stopped, then launched.
    async fn fresh_settings(&self, cx: &mut Cx, app: &'static str) {
        let _ = self
            .on_device(cx, move |t| {
                let _ = t.backend.action(
                    &t.device,
                    &socode_emulator::contract::DeviceAction::Terminate { app: app.into() },
                );
                t.backend.launch(&t.device, app, None, &[])
            })
            .await;
        self.pause(cx, 3500).await;
    }

    /// Settings from its top, a click on one of its first rows through the
    /// window's event path, and whether that row's screen replaced the list.
    async fn click_settings_row(
        &mut self,
        cx: &mut Cx,
        ios: bool,
        settings: &'static str,
        pictures: bool,
    ) -> (bool, Value) {
        self.fresh_settings(cx, settings).await;
        if pictures {
            self.shot(cx, "real-02-settings", None).await;
        }
        let before = self.stable_ax(cx).await;
        let names: &[&str] = if ios {
            &["General", "Accessibility", "Privacy & Security"]
        } else {
            &["Display", "Battery", "Sound & vibration", "Storage", "Apps"]
        };
        let row = names.iter().find_map(|name| {
            before
                .iter()
                .find(|r| r.1 == *name && (0.15..0.9).contains(&r.3))
                .cloned()
        });
        let probe = self.probe(cx);
        if let Some(target) = row.as_ref().and_then(|r| Self::at(&probe, r.2, r.3)) {
            self.click(cx, target, None).await;
        }
        self.pause(cx, 3000).await;
        let after = self.stable_ax(cx).await;
        // The row's screen replaced the list: its siblings are gone.
        let chosen = row.as_ref().map(|r| r.1.clone()).unwrap_or_default();
        let siblings: Vec<String> = texts(&before)
            .into_iter()
            .filter(|t| names.contains(&t.as_str()) && *t != chosen)
            .collect();
        let kept = texts(&before)
            .iter()
            .filter(|t| texts(&after).contains(t))
            .count();
        let changed = row.is_some()
            && if siblings.is_empty() {
                kept * 2 < texts(&before).len()
            } else {
                siblings.iter().all(|t| !texts(&after).contains(t))
            };
        (
            changed,
            json!({ "row": chosen, "siblings": siblings, "after": sample(&after) }),
        )
    }

    /// F1 without Device Hub (round 2): the guest's flag set as Device Hub
    /// sets it shows the tab's notice, agents' input answers
    /// `emulator_input_blocked`, the confirmed Repair Input clears it and a
    /// click reaches the device again.
    async fn device_hub_takeover(
        &mut self,
        cx: &mut Cx,
        hub: &Arc<socode_emulator::hub::EmulatorHub>,
        worktree: &std::path::Path,
        device: &DeviceId,
    ) {
        let Some(backend) = super::emulator_agent::ios() else {
            return;
        };
        let set = {
            let (backend, device) = (backend.clone(), device.clone());
            cx.background_executor()
                .spawn(async move { backend.set_device_hub_flag(&device, true) })
                .await
        };
        self.view_do(cx, |view, cx| view.recheck_device_hub(cx));
        let probe = self.until(cx, 10000, |p| p["device_hub"].is_string()).await;
        self.record(
            "a Device Hub takeover (the guest's flag) shows the tab's notice",
            set.is_ok() && probe["device_hub"].is_string(),
            json!({ "set": set.err().map(|e| e.to_string()), "notice": probe["device_hub"] }),
        );
        self.shot(cx, "real-09-device-hub", None).await;

        // The user's clicks above hold control (C7): give it back so the
        // agent's call meets Device Hub, not the user.
        hub.give_back_control(device);
        let scope = socode_core::emulator_bridge::Scope {
            session: 1,
            worktree: worktree.to_path_buf(),
        };
        let mut answers = Vec::new();
        for (tool, args) in [
            (
                socode_emulator::tools::EMULATOR_TAP,
                json!({"x": 0.5, "y": 0.5}),
            ),
            (
                socode_emulator::tools::EMULATOR_BUTTON,
                json!({"name": "home"}),
            ),
        ] {
            let (hub, scope) = (hub.clone(), scope.clone());
            let text = cx
                .background_executor()
                .spawn(async move {
                    let output =
                        socode_core::emulator_bridge::tools::run(&*hub, &scope, tool, &args);
                    match output.content.first() {
                        Some(socode_core::browser::Content::Text(text)) => text.clone(),
                        _ => String::new(),
                    }
                })
                .await;
            answers.push((tool, text));
        }
        self.record(
            "agents' input tools answer emulator_input_blocked",
            answers
                .iter()
                .all(|(_, text)| text.starts_with("emulator_input_blocked")),
            json!(answers),
        );

        self.view_do(cx, |view, cx| view.press_repair(false, cx));
        let asking = self.until(cx, 2000, |p| p["repair"] == "Confirming").await;
        self.shot(cx, "real-10-repair-confirm", None).await;
        self.view_do(cx, |view, cx| view.press_repair(true, cx));
        let repaired = self
            .until(cx, 60000, |p| {
                p["repair"] == "Idle" && p["device_hub"].is_null()
            })
            .await;
        let flag = {
            let (backend, device) = (backend.clone(), device.clone());
            cx.background_executor()
                .spawn(async move { backend.device_hub_active(&device) })
                .await
        };
        self.record(
            "the confirmed Repair Input clears the takeover and the notice",
            asking["repair"] == "Confirming"
                && repaired["repair"] == "Idle"
                && repaired["device_hub"].is_null()
                && !flag
                && repaired["error"].is_null(),
            json!({ "asking": asking["repair"], "after": repaired, "flag": flag }),
        );
        self.shot(cx, "real-11-repaired", None).await;
        // backboardd restarted: SpringBoard needs a moment.
        self.pause(cx, 4000).await;
        let (changed, detail) = self
            .click_settings_row(cx, true, "com.apple.Preferences", false)
            .await;
        self.record(
            "after the repair a click reaches the device again",
            changed,
            detail,
        );
    }

    async fn run_real(&mut self, cx: &mut Cx, device: &str) {
        self.pause(cx, 1500).await;
        let _ = cx.update(|window, cx| {
            cx.activate(true);
            window.activate_window();
        });
        self.shell(cx, |shell, _, cx| {
            if shell.onboarding.take().is_some() {
                shell.workspace.preferences.onboarded = true;
            }
            if shell.terminal_owner().is_none() && shell.project_session_for_terminal().is_none() {
                shell.new_chat(cx);
            }
            cx.notify();
        });
        self.pause(cx, 1500).await;
        self.keys(cx, "cmd-alt-shift-e").await;
        let probe = self
            .until(cx, 30000, |p| p["devices"].as_u64() > Some(0))
            .await;
        self.record(
            "the picker lists this Mac's devices",
            probe["devices"].as_u64() > Some(0),
            probe,
        );
        // A switch from another device, the way a user picks one after
        // another (`SOCODE_EMULATOR_SELFTEST_FIRST=<device id>`).
        if let Some(first) = std::env::var_os("SOCODE_EMULATOR_SELFTEST_FIRST") {
            let first = first.to_string_lossy().into_owned();
            let started = std::time::Instant::now();
            self.view_do(cx, move |view, cx| view.pick_device(&first, cx));
            let probe = self
                .until(cx, 240_000, |p| {
                    p["session"]["state"] == "live" && p["interactive"] == true
                })
                .await;
            self.record(
                "connect the first device before switching",
                probe["session"]["state"] == "live" && probe["interactive"] == true,
                json!({ "seconds": started.elapsed().as_secs_f32(), "probe": probe }),
            );
        }
        let started = std::time::Instant::now();
        let id = device.to_string();
        self.view_do(cx, move |view, cx| view.pick_device(&id, cx));
        if let Some(ms) = std::env::var("SOCODE_EMULATOR_SELFTEST_REPICK_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            self.pause(cx, ms).await;
            let id = device.to_string();
            self.view_do(cx, move |view, cx| view.pick_device(&id, cx));
        }
        let probe = self
            .until(cx, 240_000, |p| {
                p["session"]["state"] == "live" && p["interactive"] == true
            })
            .await;
        self.record(
            "connect boots the device and shows its live screen in the tab",
            probe["session"]["state"] == "live" && probe["interactive"] == true,
            json!({ "seconds": started.elapsed().as_secs_f32(), "probe": probe }),
        );
        self.shot(cx, "real-01-live", None).await;
        let Some((hub, worktree)) = self.hub_and_worktree(cx) else {
            return;
        };
        let Some(session) = hub.session_for(&worktree) else {
            return;
        };
        let ios = session.platform == Platform::Ios;
        let settings = if ios {
            "com.apple.Preferences"
        } else {
            "com.android.settings"
        };

        // C1: a click on a Settings row opens it.
        let (changed, detail) = self.click_settings_row(cx, ios, settings, true).await;
        self.record(
            "a click on a Settings row reaches the device and opens it",
            changed,
            detail,
        );
        self.shot(cx, "real-03-clicked", None).await;

        // C3: the wheel scrolls the list (Android: wheel events over scrcpy;
        // iOS: a slow drag).
        self.fresh_settings(cx, settings).await;
        let before = self.stable_ax(cx).await;
        let probe = self.probe(cx);
        let wheel_before = probe["android_wheel"].as_u64().unwrap_or(0);
        if let Some(center) = Self::at(&probe, 0.5, 0.6) {
            let phases: Vec<TouchPhase> = if ios {
                vec![
                    TouchPhase::Started,
                    TouchPhase::Moved,
                    TouchPhase::Moved,
                    TouchPhase::Moved,
                ]
            } else {
                vec![TouchPhase::Moved; 4]
            };
            for phase in phases {
                self.event(
                    cx,
                    PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: center,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                        modifiers: Modifiers::default(),
                        touch_phase: phase,
                    }),
                );
                self.pause(cx, 30).await;
            }
            if ios {
                self.event(
                    cx,
                    PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: center,
                        delta: ScrollDelta::Pixels(point(px(0.), px(0.))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Ended,
                    }),
                );
            }
        }
        self.pause(cx, 3000).await;
        let after = self.stable_ax(cx).await;
        let moved = moved_up(&before, &after);
        let wheel_after = self.probe(cx)["android_wheel"].as_u64().unwrap_or(0);
        self.record(
            if ios {
                "a scroll is a slow drag that scrolls the Settings list"
            } else {
                "a scroll goes to Android as wheel events and scrolls the Settings list"
            },
            moved.is_some() && (ios || wheel_after > wheel_before),
            json!({ "moved": moved, "android_wheel": [wheel_before, wheel_after] }),
        );
        self.shot(cx, "real-04-scrolled", None).await;

        // C4, C5: typing and a paste reach a search field.
        self.fresh_settings(cx, settings).await;
        let rows = self.stable_ax(cx).await;
        let field = rows
            .iter()
            .find(|r| {
                let role = r.0.to_ascii_lowercase();
                role.contains("textfield")
                    || role.contains("searchfield")
                    || role.contains("edittext")
            })
            .or_else(|| {
                rows.iter()
                    .find(|r| r.1.to_ascii_lowercase().contains("search"))
            })
            .cloned();
        let probe = self.probe(cx);
        if let Some(at) = field.as_ref().and_then(|f| Self::at(&probe, f.2, f.3)) {
            self.click(cx, at, None).await;
        }
        self.pause(cx, 2500).await;
        // The click captured the keyboard.
        self.keys(cx, "w i").await;
        self.pause(cx, 1500).await;
        let typed = self.ax(cx).await;
        let typed_ok = typed
            .iter()
            .any(|r| r.1.to_ascii_lowercase().contains("wi"));
        let _ = cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("fi".into()));
        });
        self.keys(cx, "cmd-v").await;
        self.pause(cx, 2500).await;
        let pasted = self.ax(cx).await;
        let pasted_ok = pasted
            .iter()
            .any(|r| r.1.to_ascii_lowercase().replace(' ', "").contains("wifi"));
        self.keys(cx, "escape").await;
        self.record(
            "typing in the tab reaches the device's search field",
            typed_ok,
            json!({ "field": field.as_ref().map(|f| (&f.0, &f.1)), "rows": sample(&typed) }),
        );
        self.record(
            "Cmd-V pastes the Mac's clipboard into the device",
            pasted_ok,
            json!({ "rows": sample(&pasted) }),
        );
        self.shot(cx, "real-05-typed", None).await;

        // B3: Rotate; the device reports its own orientation.
        if ios {
            let _ = self
                .on_device(cx, |t| t.backend.open_url(&t.device, "https://example.com"))
                .await;
        } else {
            self.fresh_settings(cx, settings).await;
        }
        self.pause(cx, 3000).await;
        let portrait = self.probe(cx)["frame"].clone();
        self.view_do(cx, |view, cx| view.press_rotate(cx));
        let probe = self
            .until(cx, 8000, |p| {
                p["session"]["orientation"] == "landscape_left"
            })
            .await;
        self.pause(cx, 2500).await;
        let probe = if probe.is_null() {
            probe
        } else {
            self.probe(cx)
        };
        let reported = self.reported_orientation(cx, ios).await;
        let frame = probe["frame"].clone();
        let flipped = frame[0].as_u64() > frame[1].as_u64();
        self.record(
            "Rotate turns the device; the device reports landscape and the tab follows",
            probe["session"]["orientation"] == "landscape_left"
                && probe["turn"] == if ios { "R90" } else { "R0" }
                && if ios { reported == Some(3) } else { flipped },
            json!({
                "turn": probe["turn"],
                "frame_before": portrait,
                "frame_after": frame,
                "ios_ui_orientation": reported,
            }),
        );
        self.shot(cx, "real-06-landscape", None).await;
        self.view_do(cx, |view, cx| view.press_rotate(cx));
        self.until(cx, 8000, |p| p["session"]["orientation"] == "portrait")
            .await;
        self.pause(cx, 2000).await;

        // C6: Home leaves the app.
        self.fresh_settings(cx, settings).await;
        self.view_do(cx, |view, cx| view.press_button(Button::Home, cx));
        self.pause(cx, 3000).await;
        let front = self
            .on_device(cx, |t| {
                t.backend.action(
                    &t.device,
                    &socode_emulator::contract::DeviceAction::FrontmostApp,
                )
            })
            .await
            .and_then(Result::ok)
            .unwrap_or(Value::Null);
        let app = front["app"].as_str().unwrap_or("").to_string();
        self.record(
            "Home leaves Settings for the home screen",
            !app.is_empty() && app != settings,
            front,
        );
        self.shot(cx, "real-07-home", None).await;

        // B15: the live device in a window of its own and back.
        if let Some((pane, view)) = self.pane(cx) {
            self.shell(cx, |shell, window, cx| {
                shell.move_emulator_to_window(pane, true, window, cx)
            });
            self.pause(cx, 1500).await;
            let moved = self.shell(cx, |shell, _, cx| {
                json!({
                    "window": shell.emulator_windows.contains_key(&pane),
                    "probe": view.read(cx).probe(),
                })
            });
            let moved = moved.unwrap_or(Value::Null);
            let handle = self
                .shell(cx, |shell, _, _| shell.emulator_windows.get(&pane).copied())
                .flatten();
            if let Some(handle) = handle {
                self.shot(cx, "real-08-window", Some(handle.into())).await;
            }
            self.shell(cx, |shell, window, cx| {
                shell.move_emulator_to_pane(pane, window, cx)
            });
            self.pause(cx, 1000).await;
            let back = self.probe(cx);
            self.record(
                "the live device moves to its own window and back without restarting",
                moved["window"] == true
                    && moved["probe"]["session"]["state"] == "live"
                    && back["session"]["state"] == "live"
                    && back["interactive"] == true,
                json!({ "window": moved, "back": back }),
            );
        }

        if ios {
            self.device_hub_takeover(cx, &hub, &worktree, &session.device)
                .await;
        }

        // A6: Shut down powers the device off.
        let device_id = session.device.clone();
        let booted_by_socode = session.booted_by_socode;
        self.view_do(cx, |view, cx| view.press_shut_down(cx));
        for _ in 0..600 {
            if hub.session_for(&worktree).is_none() {
                break;
            }
            self.pause(cx, 100).await;
        }
        let name = session.name.clone();
        let mut state = None;
        for _ in 0..30 {
            let list_hub = hub.clone();
            let list_worktree = worktree.clone();
            let (device_id, name) = (device_id.clone(), name.clone());
            state = cx
                .background_executor()
                .spawn(async move {
                    let list = list_hub.list_devices(&list_worktree, None).ok()?;
                    list.devices
                        .iter()
                        .find(|d| d.device.id == device_id || d.device.name == name)
                        .map(|d| d.device.state)
                })
                .await;
            if state == Some(socode_emulator::contract::DeviceState::Shutdown) {
                break;
            }
            self.pause(cx, 1000).await;
        }
        self.record(
            "Shut down stops the session and powers the device off",
            hub.session_for(&worktree).is_none()
                && state.is_none_or(|s| s == socode_emulator::contract::DeviceState::Shutdown),
            json!({ "booted_by_socode": booted_by_socode, "state": state }),
        );
    }

    /// The simulator's own interface orientation (iOS; `uiOrientation`, 3
    /// for landscape left).
    async fn reported_orientation(&self, cx: &mut Cx, ios: bool) -> Option<u32> {
        if !ios {
            return None;
        }
        let backend = super::emulator_agent::ios()?;
        let device = self.probe(cx)["session"]["device"].as_str()?.to_string();
        backend.ui_orientation(&DeviceId::new(device))
    }
}

/// The texts of AX rows, in order.
fn texts(rows: &[(String, String, f64, f64)]) -> Vec<String> {
    rows.iter()
        .filter(|r| !r.1.is_empty())
        .map(|r| r.1.clone())
        .collect()
}

/// Up to 30 texts, for the report.
fn sample(rows: &[(String, String, f64, f64)]) -> Vec<String> {
    texts(rows).into_iter().take(30).collect()
}

/// A text seen before and after, and how far up it moved (a scroll down
/// moves content up).
fn moved_up(
    before: &[(String, String, f64, f64)],
    after: &[(String, String, f64, f64)],
) -> Option<(String, f64)> {
    let gone = texts(before)
        .into_iter()
        .filter(|t| !texts(after).contains(t))
        .count();
    let shift = before.iter().filter(|r| !r.1.is_empty()).find_map(|b| {
        let a = after.iter().find(|a| a.1 == b.1 && a.0 == b.0)?;
        (b.3 - a.3 > 0.02).then(|| (b.1.clone(), b.3 - a.3))
    });
    shift.or_else(|| (gone > 2).then(|| ("rows scrolled away".to_string(), gone as f64)))
}
