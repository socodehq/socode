//! Round 2's tab features checked from the inside (R5), with
//! `SOCODE_EMULATOR_SELFTEST_R5=1`: on fake devices
//! (`SOCODE_EMULATOR_FAKE=1`) the iPhone, then the Android device; with
//! `SOCODE_EMULATOR_SELFTEST_DEVICE=<id>` one real simulator, AVD or
//! physical iPhone. Recording start and stop (the file is checked), the log
//! stream terminal, Android audio and mute, the display picker (an overlay
//! display the test adds to an AVD it booted and removes again), the L9
//! pause of an Android stream with a screenshot through the agent tool
//! while paused, the simulator's accessibility settings and camera, and on
//! a physical iPhone the mirrored screen with the input controls hidden
//! (read-only: it is let go, never shut down). Pictures as in the other
//! runs.
use super::*;

/// The overlay display the test adds to an AVD.
const OVERLAY: &str = "720x480/142";

impl Driver {
    pub(super) async fn run_r5(&mut self, cx: &mut Cx) {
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
            "the picker lists the devices",
            probe["devices"].as_u64() > Some(0),
            probe,
        );
        match std::env::var("SOCODE_EMULATOR_SELFTEST_DEVICE") {
            Ok(device) if !device.is_empty() => self.r5_device(cx, &device, "real").await,
            _ => {
                self.r5_device(cx, FAKE_IPHONE_UDID, "fake-ios").await;
                let avd = DeviceId::avd(socode_emulator::hub_api::fake::FAKE_AVD_NAME).0;
                self.r5_device(cx, &avd, "fake-android").await;
            }
        }
    }

    async fn r5_device(&mut self, cx: &mut Cx, device: &str, tag: &str) {
        let started = std::time::Instant::now();
        let id = device.to_string();
        self.view_do(cx, move |view, cx| view.pick_device(&id, cx));
        let probe = self
            .until(cx, 240_000, |p| {
                p["session"]["state"] == "live" && p["frame"].is_array()
                    || p["extras"]["screen_note"].is_string()
                    || p["selection"].is_string()
                    || p["error"].is_string()
            })
            .await;
        let mut shown = probe.clone();
        // A physical device's own name stays out of the report.
        if let Some(session) = shown["session"].as_object_mut() {
            session.remove("name");
        }
        shown["title"] = Value::Null;
        self.record(
            &format!("{tag}: the device connects and shows its screen"),
            probe["session"]["state"] == "live" && probe["frame"].is_array(),
            json!({ "seconds": started.elapsed().as_secs_f32(), "probe": shown }),
        );
        self.pause(cx, 1500).await;
        self.shot(cx, &format!("r5-{tag}-01-live"), None).await;
        let Some((hub, worktree)) = self.hub_and_worktree(cx) else {
            return;
        };
        let Some(session) = hub.session_for(&worktree) else {
            return;
        };
        if session.kind == socode_emulator::contract::DeviceKind::Physical {
            return self.r5_physical(cx, hub, worktree).await;
        }
        let ios = session.platform == Platform::Ios;

        // L2: record a few seconds from the toolbar, then stop.
        self.view_do(cx, |view, cx| {
            view.pick_extra("record", cx);
        });
        let probe = self
            .until(cx, 10000, |p| p["extras"]["recording"].is_object())
            .await;
        self.record(
            &format!("{tag}: Record starts a recording into the project"),
            probe["extras"]["recording"]["path"]
                .as_str()
                .is_some_and(|p| p.contains(".socode/recordings/")),
            probe["extras"].clone(),
        );
        self.pause(cx, 3200).await;
        self.shot(cx, &format!("r5-{tag}-02-recording"), None).await;
        let label = self.probe(cx)["extras"]["recording"]["elapsed"].as_u64();
        self.view_do(cx, |view, cx| {
            view.pick_extra("record", cx);
        });
        let probe = self
            .until(cx, 60000, |p| p["extras"]["last_recording"].is_string())
            .await;
        let file = probe["extras"]["last_recording"]
            .as_str()
            .map(PathBuf::from);
        let size = file
            .as_ref()
            .and_then(|f| std::fs::metadata(f).ok())
            .map(|m| m.len());
        self.record(
            &format!("{tag}: Stop finishes the file inside the project"),
            size.is_some_and(|s| s > 0) && file.as_ref().is_some_and(|f| f.starts_with(&worktree)),
            json!({ "file": file, "bytes": size, "elapsed_at_picture": label }),
        );
        self.shot(cx, &format!("r5-{tag}-03-saved"), None).await;

        // L3: the log stream opens a terminal tab in the worktree.
        let before = self
            .shell(cx, |shell, _, cx| shell.plugin_dock_terminals(cx).len())
            .unwrap_or(0);
        self.view_do(cx, |view, cx| {
            view.pick_extra("log-stream", cx);
        });
        let mut after = before;
        for _ in 0..50 {
            self.pause(cx, 100).await;
            after = self
                .shell(cx, |shell, _, cx| shell.plugin_dock_terminals(cx).len())
                .unwrap_or(0);
            if after > before {
                break;
            }
        }
        self.pause(cx, 2500).await;
        let tail = self
            .shell(cx, |shell, _, cx| {
                let (_, terminal) = shell.plugin_dock_terminals(cx).pop()?;
                let text = terminal.read(cx).text();
                let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
                let tail = lines[lines.len().saturating_sub(4)..].join("\n");
                Some(tail.chars().take(600).collect::<String>())
            })
            .flatten();
        self.record(
            &format!("{tag}: Open Log Stream opens a terminal running the stream"),
            after == before + 1,
            json!({ "before": before, "after": after, "tail": tail }),
        );
        self.shot(cx, &format!("r5-{tag}-04-log-stream"), None)
            .await;

        if ios {
            self.r5_ios(cx, tag).await;
        } else {
            self.r5_android(cx, &hub, &worktree, tag).await;
        }

        // The overflow menu with the round-2 rows.
        self.shell(cx, |shell, window, cx| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            let view = shell.emulator_view(pane, cx)?;
            view.update(cx, |view, cx| view.open_overflow_menu(window, cx));
            Some(())
        });
        self.pause(cx, 300).await;
        let probe = self.probe(cx);
        self.record(
            &format!("{tag}: the menu offers recording and the log stream"),
            probe["extras"]["menu"]
                .as_array()
                .is_some_and(|m| m.iter().any(|i| i == "Open Log Stream")),
            probe["extras"]["menu"].clone(),
        );
        self.shot(cx, &format!("r5-{tag}-09-menu"), None).await;
        self.view_do(cx, |view, cx| view.close_overflow_menu(cx));

        // Shut down what this run booted.
        self.view_do(cx, |view, cx| view.press_shut_down(cx));
        for _ in 0..600 {
            if hub.session_for(&worktree).is_none() {
                break;
            }
            self.pause(cx, 100).await;
        }
        self.record(
            &format!("{tag}: Shut down"),
            hub.session_for(&worktree).is_none(),
            Value::Null,
        );
    }

    async fn r5_ios(&mut self, cx: &mut Cx, tag: &str) {
        // L6: the accessibility menu turns grayscale on and off.
        let probe = self
            .until(cx, 15000, |p| p["extras"]["ax"].is_object())
            .await;
        self.record(
            &format!("{tag}: the simulator's accessibility settings are read"),
            probe["extras"]["ax"].is_object(),
            probe["extras"]["ax"].clone(),
        );
        self.view_do(cx, |view, cx| {
            view.pick_extra("ax:grayscale=on", cx);
        });
        let probe = self
            .until(cx, 15000, |p| p["extras"]["ax"]["grayscale"] == "on")
            .await;
        self.record(
            &format!("{tag}: Accessibility > Grayscale turns it on"),
            probe["extras"]["ax"]["grayscale"] == "on",
            probe["extras"]["ax"].clone(),
        );
        self.pause(cx, 1500).await;
        self.shot(cx, &format!("r5-{tag}-05-grayscale"), None).await;
        self.view_do(cx, |view, cx| {
            view.pick_extra("ax:grayscale=off", cx);
        });
        let probe = self
            .until(cx, 15000, |p| p["extras"]["ax"]["grayscale"] == "off")
            .await;
        self.record(
            &format!("{tag}: and off again"),
            probe["extras"]["ax"]["grayscale"] == "off",
            Value::Null,
        );
        self.record(
            &format!("{tag}: no Pose menu on a device that is not a Duo"),
            probe["extras"]["duo"] == false
                && probe["extras"]["menu"]
                    .as_array()
                    .is_some_and(|m| !m.iter().any(|i| i == "Pose")),
            probe["extras"]["menu"].clone(),
        );

        // L1: the test pattern in the app in front (Settings), then stop.
        self.fresh_settings(cx, "com.apple.Preferences").await;
        self.view_do(cx, |view, cx| {
            view.pick_extra("camera:pattern", cx);
        });
        let probe = self
            .until(cx, 20000, |p| {
                p["extras"]["camera"].is_string() || p["error"].is_string()
            })
            .await;
        self.record(
            &format!("{tag}: Simulated Camera > Test Pattern injects into the app in front"),
            probe["extras"]["camera"].is_string(),
            json!({ "camera": probe["extras"]["camera"], "error": probe["error"] }),
        );
        self.view_do(cx, |view, cx| {
            view.pick_extra("camera:stop", cx);
        });
        let probe = self
            .until(cx, 20000, |p| p["extras"]["camera"].is_null())
            .await;
        self.record(
            &format!("{tag}: and stops"),
            probe["extras"]["camera"].is_null(),
            Value::Null,
        );
    }

    async fn r5_android(
        &mut self,
        cx: &mut Cx,
        hub: &Arc<socode_emulator::hub::EmulatorHub>,
        worktree: &std::path::Path,
        tag: &str,
    ) {
        // L7: audio on, mute, then off.
        let probe = self
            .until(cx, 20000, |p| p["extras"]["audio"].is_object())
            .await;
        self.record(
            &format!("{tag}: the audio toggle shows (Android)"),
            probe["extras"]["audio"].is_object(),
            probe["extras"]["audio"].clone(),
        );
        self.view_do(cx, |view, cx| view.press_audio(false, cx));
        let probe = self
            .until(cx, 20000, |p| {
                let status = &p["extras"]["audio"]["status"];
                p["extras"]["audio"]["enabled"] == true
                    && (status == "playing" || status == "unavailable")
            })
            .await;
        self.record(
            &format!("{tag}: Play Device Audio turns audio on (playing or why not)"),
            probe["extras"]["audio"]["enabled"] == true,
            probe["extras"]["audio"].clone(),
        );
        self.shot(cx, &format!("r5-{tag}-05-audio"), None).await;
        self.view_do(cx, |view, cx| view.press_audio(true, cx));
        let probe = self
            .until(cx, 10000, |p| p["extras"]["audio"]["muted"] == true)
            .await;
        self.record(
            &format!("{tag}: Mute"),
            probe["extras"]["audio"]["muted"] == true,
            probe["extras"]["audio"].clone(),
        );
        self.shot(cx, &format!("r5-{tag}-06-muted"), None).await;
        self.view_do(cx, |view, cx| view.press_audio(true, cx));
        self.view_do(cx, |view, cx| view.press_audio(false, cx));
        let probe = self
            .until(cx, 20000, |p| p["extras"]["audio"]["enabled"] == false)
            .await;
        self.record(
            &format!("{tag}: audio off again"),
            probe["extras"]["audio"]["enabled"] == false,
            probe["extras"]["audio"].clone(),
        );

        // L7: a second display shows the picker; showing it changes the
        // frames, then back to the main display.
        let device = self.probe(cx)["session"]["device"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        // Fake devices share the first emulator's serial; tell them apart by
        // the backends in use.
        let real = !device.is_empty() && super::emulator_agent::FAKES.get().is_none();
        if real {
            self.adb_shell(
                cx,
                &device,
                &format!("settings put global overlay_display_devices {OVERLAY}"),
            )
            .await;
        }
        let mut probe = self.probe(cx);
        for _ in 0..6 {
            if !real {
                break;
            }
            self.pause(cx, 2500).await;
            self.view_do(cx, |view, cx| view.reload_extras(cx));
            probe = self
                .until(cx, 10000, |p| {
                    p["extras"]["displays"]
                        .as_array()
                        .is_some_and(|d| d.len() > 1)
                })
                .await;
            if probe["extras"]["displays"]
                .as_array()
                .is_some_and(|d| d.len() > 1)
            {
                break;
            }
        }
        if !real {
            probe = self
                .until(cx, 30000, |p| {
                    p["extras"]["displays"]
                        .as_array()
                        .is_some_and(|d| d.len() > 1)
                })
                .await;
        }
        let displays = probe["extras"]["displays"].clone();
        self.record(
            &format!("{tag}: more than one display offers the display picker"),
            displays.as_array().is_some_and(|d| d.len() > 1)
                && probe["extras"]["menu"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|i| i == "Display")),
            json!({ "displays": displays, "menu": probe["extras"]["menu"] }),
        );
        let other = displays
            .as_array()
            .and_then(|d| d.iter().find(|row| row[0].as_u64() != Some(0)))
            .and_then(|row| row[0].as_u64());
        if let Some(other) = other {
            let before = probe["frame"].clone();
            self.view_do(cx, move |view, cx| {
                view.pick_extra(&format!("display:{other}"), cx);
            });
            let probe = self
                .until(cx, 20000, |p| {
                    p["extras"]["display_id"].as_u64() == Some(other)
                        && (!real || p["frame"] != before)
                })
                .await;
            self.record(
                &format!("{tag}: picking the other display shows it"),
                probe["extras"]["display_id"].as_u64() == Some(other),
                json!({ "before": before, "frame": probe["frame"] }),
            );
            self.pause(cx, 1000).await;
            self.shot(cx, &format!("r5-{tag}-07-other-display"), None)
                .await;
            self.view_do(cx, |view, cx| {
                view.pick_extra("display:0", cx);
            });
            let probe = self
                .until(cx, 20000, |p| p["extras"]["display_id"].as_u64() == Some(0))
                .await;
            self.record(
                &format!("{tag}: and back to the main display"),
                probe["extras"]["display_id"].as_u64() == Some(0),
                json!({ "frame": probe["frame"] }),
            );
        }
        if real {
            self.adb_shell(
                cx,
                &device,
                "settings delete global overlay_display_devices",
            )
            .await;
        }

        // L9: no tab draws it, so the stream pauses (frames stop); an
        // agent's screenshot holds it live and gets a fresh frame; drawn
        // again, it resumes.
        let device_id = DeviceId::new(device.clone());
        let frames = hub.frame_source(&device_id);
        hub.stream_viewed(worktree, None);
        self.pause(cx, 1200).await;
        let paused_at = frames.as_ref().map(|f| f.generation());
        self.pause(cx, 1500).await;
        let still = frames.as_ref().map(|f| f.generation());
        let paused = hub.stream_paused(&device_id);
        let tool_hub = hub.clone();
        let scope = socode_core::emulator_bridge::Scope {
            session: 1,
            worktree: worktree.to_path_buf(),
        };
        let started = std::time::Instant::now();
        let shot = cx
            .background_executor()
            .spawn(async move {
                socode_core::emulator_bridge::tools::run_with(
                    &*tool_hub,
                    &scope,
                    "emulator_screenshot",
                    &json!({}),
                    true,
                )
            })
            .await;
        let after_shot = frames.as_ref().map(|f| f.generation());
        self.record(
            &format!("{tag}: a stream no tab draws pauses; a screenshot gets a fresh frame"),
            paused
                && (!real || paused_at == still)
                && !shot.is_error
                && (!real || after_shot > still),
            json!({
                "paused": paused, "generation_paused": paused_at, "generation_later": still,
                "generation_after_screenshot": after_shot,
                "screenshot_ms": started.elapsed().as_millis(), "screenshot_error": shot.is_error,
            }),
        );
        hub.stream_viewed(worktree, Some(&device_id));
        let resumed_at = std::time::Instant::now();
        let mut resumed = false;
        for _ in 0..30 {
            self.pause(cx, 100).await;
            if frames.as_ref().map(|f| f.generation()) > after_shot {
                resumed = true;
                break;
            }
        }
        self.record(
            &format!("{tag}: drawn again, it resumes"),
            !hub.stream_paused(&device_id) && (!real || resumed),
            json!({ "first_frame_ms": resumed_at.elapsed().as_millis() }),
        );
    }

    async fn adb_shell(&self, cx: &mut Cx, serial: &str, line: &str) {
        let Some(android) = super::emulator_agent::android() else {
            return;
        };
        let (serial, line) = (serial.to_string(), line.to_string());
        let _ = cx
            .background_executor()
            .spawn(async move {
                let adb = android.adb().ok()?;
                adb.shell(&serial, &line, Duration::from_secs(20)).ok()
            })
            .await;
    }

    /// A physical iPhone, read-only: its screen shows, input is not
    /// offered, and the device is let go (never shut down).
    async fn r5_physical(
        &mut self,
        cx: &mut Cx,
        hub: Arc<socode_emulator::hub::EmulatorHub>,
        worktree: PathBuf,
    ) {
        let probe = self
            .until(cx, 20000, |p| {
                p["frame"].is_array() || p["extras"]["screen_note"].is_string()
            })
            .await;
        self.record(
            "physical: the mirrored screen shows (or why not)",
            probe["frame"].is_array(),
            json!({
                "frame": probe["frame"], "screen_note": probe["extras"]["screen_note"],
                "generation": probe["generation"],
            }),
        );
        self.pause(cx, 1500).await;
        let later = self.probe(cx);
        self.record(
            "physical: the screen keeps coming",
            later["generation"].as_u64() > probe["generation"].as_u64(),
            json!({ "before": probe["generation"], "after": later["generation"] }),
        );
        self.record(
            "physical: input, rotation, buttons and recording are not offered",
            later["extras"]["physical"] == true
                && later["interactive"] == false
                && later["extras"]["menu"]
                    .as_array()
                    .is_some_and(|m| m.is_empty()),
            later["extras"].clone(),
        );
        self.shot(cx, "r5-physical-01-mirrored", None).await;
        self.shell(cx, |shell, window, cx| {
            let pane = *shell.workspace.emulator_panes.keys().next()?;
            let view = shell.emulator_view(pane, cx)?;
            view.update(cx, |view, cx| view.open_overflow_menu(window, cx));
            Some(())
        });
        self.pause(cx, 300).await;
        self.shot(cx, "r5-physical-02-menu", None).await;
        self.view_do(cx, |view, cx| view.close_overflow_menu(cx));
        // Status through the agent tool: kind physical and devicectl's
        // details (read-only).
        let tool_hub = hub.clone();
        let scope = socode_core::emulator_bridge::Scope {
            session: 1,
            worktree: worktree.clone(),
        };
        let status = cx
            .background_executor()
            .spawn(async move {
                socode_core::emulator_bridge::tools::run_with(
                    &*tool_hub,
                    &scope,
                    "emulator_status",
                    &json!({}),
                    true,
                )
            })
            .await;
        let text = match status.content.first() {
            Some(socode_core::browser::Content::Text(text)) => text.clone(),
            _ => String::new(),
        };
        let status: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let mut physical = status["session"]["physical"].clone();
        // The device's own name stays out of the report.
        if let Some(object) = physical.as_object_mut() {
            object.remove("name");
        }
        self.record(
            "physical: emulator_status says kind physical with devicectl's details",
            status["session"]["kind"] == "physical" && physical.is_object(),
            json!({ "physical": physical, "screen": status["session"]["screen"] }),
        );
        let detach_hub = hub.clone();
        let detach_worktree = worktree.clone();
        let _ = cx
            .background_executor()
            .spawn(async move { detach_hub.detach(&detach_worktree) })
            .await;
        self.record(
            "physical: let go without shutting it down",
            hub.session_for(&worktree).is_none(),
            Value::Null,
        );
    }
}
