//! The footer's Memory item and panel in the real window: opened with a
//! real click, its pages visited, a row hovered, the disk measured, and the
//! panel pictured in a light and a dark theme and under memory pressure.
//! The figures are checked against the machine's own: SOCode's total is
//! counted once and never exceeds what the Mac uses.
use super::*;
use crate::memory_panel::model::ItemId;
use socode_core::memory::Pressure;

impl Driver {
    fn memory_state(&self, cx: &mut Cx) -> Option<Value> {
        self.shell(cx, |shell, _, cx| {
            let panel = shell.memory.read(cx);
            let model = panel.model.as_ref()?;
            let rows: Vec<Value> = model
                .projects
                .iter()
                .flat_map(|p| p.items.iter().map(move |i| (p.name.clone(), i)))
                .chain(model.app.iter().map(|i| ("SOCode".to_owned(), i)))
                .map(|(place, item)| {
                    json!({
                        "place": place,
                        "title": item.title,
                        "kind": format!("{:?}", item.kind),
                        "memory_mb": item.memory / 1024 / 1024,
                        "cpu": item.cpu.round(),
                    })
                })
                .collect();
            Some(json!({
                "open": panel.is_open(),
                "total_mb": model.total / 1024 / 1024,
                "host_total_mb": model.host.total / 1024 / 1024,
                "host_used_mb": model.host.used / 1024 / 1024,
                "kinds": model.kinds.iter().map(|(k, m)| json!([format!("{k:?}"), m / 1024 / 1024])).collect::<Vec<_>>(),
                "processes": model.processes.len(),
                "rows": rows,
                "pressure": format!("{:?}", panel.pressure),
            }))
        })
        .flatten()
    }

    pub(super) async fn memory(&mut self, cx: &mut Cx) {
        // A page, whose renderer must be counted as the page's own.
        self.shell(cx, |shell, window, cx| {
            shell.onboarding = None;
            shell.new_browser_pane(
                Some("data:text/html,<h1>Memory</h1><p>A page for the Memory panel.</p>".into()),
                window,
                cx,
            );
        });
        self.pause(cx, 4000).await;
        // A terminal with a job, so the panel has a terminal row that asks.
        let project = self.root.to_string_lossy().into_owned();
        self.shell(cx, |shell, window, cx| {
            shell.new_terminal_in(project.clone(), window, cx);
        });
        self.pause(cx, 1500).await;
        self.type_text(cx, "sleep 300\n").await;
        self.pause(cx, 1500).await;

        // Open the panel with a real click on the footer item.
        let clicked = self.click_on(cx, "footer-memory").await;
        let measured = self
            .until(cx, 10_000, |window, _| {
                window.debug_bounds("memory-panel").is_some()
            })
            .await;
        self.pause(cx, 2500).await;
        let state = self.memory_state(cx);
        let sane = state.as_ref().is_some_and(|s| {
            let total = s["total_mb"].as_u64().unwrap_or(0);
            total > 50
                && total <= s["host_used_mb"].as_u64().unwrap_or(0)
                && s["rows"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|r| r["title"] == "Interface"))
        });
        self.record(
            "M1",
            "a click opens the panel with SOCode measured",
            clicked && measured && sane,
            json!(state),
        );
        self.shot(cx, "memory-home").await;
        let page = state.as_ref().and_then(|s| {
            s["rows"]
                .as_array()?
                .iter()
                .find(|r| r["kind"] == "Pages")
                .cloned()
        });
        self.record(
            "M6",
            "a page's renderer is counted as the page's",
            page.as_ref()
                .is_some_and(|p| p["memory_mb"].as_u64().unwrap_or(0) > 5),
            json!(page),
        );

        // A terminal row shows its job, and its action asks first.
        let terminal = self.shell(cx, |shell, _, cx| {
            let model = shell.memory.read(cx).model.clone()?;
            model
                .projects
                .iter()
                .flat_map(|p| p.items.iter())
                .find_map(|item| {
                    matches!(item.id, ItemId::DockTerminal(_)).then(|| item.id.clone())
                })
        });
        let terminal = terminal.flatten();
        if let Some(id) = &terminal {
            let selector = format!("memory-{id:?}");
            if let Some(bounds) = self.bounds(cx, &selector) {
                self.move_to(cx, bounds.center(), Modifiers::default())
                    .await;
                self.pause(cx, 600).await;
                self.shot(cx, "memory-row-hover").await;
            }
            let asked = self
                .shell(cx, |shell, window, cx| {
                    shell.memory.update(cx, |panel, cx| {
                        panel.act(id.clone(), false, window, cx);
                        panel.asking.clone()
                    })
                })
                .flatten();
            self.pause(cx, 500).await;
            self.shot(cx, "memory-row-asks").await;
            self.record(
                "M2",
                "a terminal running a job asks before it ends",
                asked.as_ref() == Some(id),
                json!({ "terminal": format!("{id:?}") }),
            );
            self.keys(cx, "escape").await;
        } else {
            self.record(
                "M2",
                "a terminal running a job asks before it ends",
                false,
                json!(state),
            );
        }

        // All processes.
        self.click_on(cx, "memory-processes").await;
        self.pause(cx, 1200).await;
        self.shot(cx, "memory-processes").await;
        self.type_text(cx, "sleep").await;
        self.pause(cx, 800).await;
        self.shot(cx, "memory-processes-search").await;
        let found = self.shell(cx, |shell, _, cx| {
            let panel = shell.memory.read(cx);
            panel.query.clone()
        });
        self.record(
            "M3",
            "All processes opens and filters",
            found.as_deref() == Some("sleep"),
            json!({ "query": found }),
        );
        self.click_on(cx, "memory-back").await;
        self.pause(cx, 600).await;

        // Disk usage, measured.
        self.click_on(cx, "memory-disk").await;
        self.pause(cx, 800).await;
        self.shot(cx, "memory-disk-intro").await;
        self.click_on(cx, "memory-measure").await;
        for _ in 0..240 {
            self.pause(cx, 500).await;
            let done = self
                .shell(cx, |shell, _, cx| {
                    let panel = shell.memory.read(cx);
                    !panel.disk.scanning() && panel.disk.report.is_some()
                })
                .unwrap_or(false);
            if done {
                break;
            }
        }
        let report = self.shell(cx, |shell, _, cx| {
            let panel = shell.memory.read(cx);
            panel.disk.report.as_ref().map(|r| {
                json!({
                    "targets": r.targets.iter().map(|t| json!([t.name, t.size.map(|s| s / 1024 / 1024)])).collect::<Vec<_>>(),
                    "freeable_mb": r.freeable() / 1024 / 1024,
                })
            })
        });
        self.shot(cx, "memory-disk").await;
        self.record(
            "M4",
            "Disk usage measures in the background",
            report.as_ref().is_some_and(|r| r.is_some()),
            json!(report),
        );
        self.keys(cx, "escape").await;
        self.pause(cx, 500).await;

        // Under memory pressure the dot and the offer take the warning colour.
        self.shell(cx, |shell, _, cx| {
            shell.memory.update(cx, |panel, cx| {
                if let Some(model) = panel.model.clone() {
                    panel.set_model((*model).clone(), Pressure::Warning, cx);
                }
            })
        });
        self.pause(cx, 300).await;
        self.shot(cx, "memory-pressure").await;

        // A light theme, then a coloured dark one.
        for (theme, light, name) in [
            ("default", true, "memory-light"),
            ("ember", false, "memory-ember"),
        ] {
            self.shell(cx, |shell, _, cx| {
                shell.workspace.preferences.theme = if light { "light" } else { "dark" }.into();
                shell.workspace.preferences.workspace_theme = theme.into();
                cx.refresh_windows();
            });
            self.pause(cx, 1200).await;
            self.shot(cx, name).await;
        }
        self.keys(cx, "escape").await;
        self.pause(cx, 500).await;
        let closed = self.shell(cx, |shell, _, cx| !shell.memory.read(cx).is_open());
        self.record(
            "M5",
            "escape closes the panel",
            closed == Some(true),
            json!({}),
        );
        self.shot(cx, "memory-closed").await;
    }
}
