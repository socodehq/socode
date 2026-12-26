//! The plugin monitor (marketplace.md §11.2): what each plugin that is on
//! uses and how fast it answers, measured every two seconds while the page
//! is on screen. The numbers stay on this Mac.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, FontWeight, Role, SharedString, Task, div, prelude::*, px};
use socode_core::plugin_stats::{self, Stats};
use socode_core::plugin_worker::Worker;
use socode_core::{memory, plugin_limits};

use super::discover::empty_state;
use super::installed::big_section;
use super::parts::name_of;
use super::style::{Ink, Look, button, bytes, callout, list};
use super::{MAX_WIDTH, Place, PluginsView};
use crate::plugins::Plugins;
use crate::theme::tip;

const EVERY: Duration = Duration::from_secs(2);
/// A minute of measurements: the CPU column's average and its graph.
const KEPT: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Column {
    Name,
    Memory,
    Cpu,
    Start,
    Response,
    Problems,
    Disk,
}

impl Column {
    const ALL: [(Column, &'static str, f32); 7] = [
        (Column::Name, "Plugin", 0.),
        (Column::Memory, "Memory", 84.),
        (Column::Cpu, "CPU", 128.),
        (Column::Start, "Start", 72.),
        (Column::Response, "Response", 128.),
        (Column::Problems, "Problems", 150.),
        (Column::Disk, "Disk", 78.),
    ];

    /// Columns a narrow window has room for.
    fn narrow(self) -> bool {
        matches!(self, Column::Name | Column::Memory | Column::Cpu)
    }
}

/// What a plugin uses, summed over its program and its open pages.
#[derive(Clone, Debug, Default, PartialEq)]
struct Reading {
    memory: u64,
    /// Percent of one core at each measurement, the newest last.
    cpu: VecDeque<f32>,
}

impl Reading {
    fn average(&self) -> f32 {
        if self.cpu.is_empty() {
            return 0.;
        }
        self.cpu.iter().sum::<f32>() / self.cpu.len() as f32
    }
}

pub(super) struct Monitor {
    readings: HashMap<String, Reading>,
    disk: HashMap<String, u64>,
    sort: (Column, bool),
    /// The page was drawn since the last measurement.
    drawn: Rc<Cell<bool>>,
    _measuring: Task<()>,
}

/// One plugin to measure.
struct Watched {
    key: String,
    worker: Option<Worker>,
    /// Chromium's ids of the renderers that draw its pages.
    pages: Vec<u32>,
}

/// What one plugin used at one moment.
#[derive(Default)]
struct Used {
    memory: u64,
    cpu: f32,
}

/// Turns CPU time into percent between two measurements.
#[derive(Default)]
struct Gauge {
    /// CPU time by plugin and process (0: its script).
    before: HashMap<(String, u32), u64>,
    at: Option<Instant>,
}

impl Gauge {
    /// Blocks: runs off the main thread.
    fn measure(&mut self, watched: &[Watched]) -> HashMap<String, Used> {
        let mut used: HashMap<String, Used> = HashMap::new();
        let mut spent: Vec<(String, u32, u64)> = Vec::new();
        // A script that is busy answers late: they are asked side by side.
        let scripts: Vec<_> = std::thread::scope(|scope| {
            let asked: Vec<_> = (watched.iter())
                .filter_map(|w| Some((&w.key, w.worker.as_ref()?)))
                .map(|(key, worker)| (key, scope.spawn(|| worker.script_usage())))
                .collect();
            (asked.into_iter())
                .filter_map(|(key, answer)| Some((key, answer.join().ok()??)))
                .collect()
        });
        for (key, script) in scripts {
            used.entry(key.clone()).or_default().memory += script.memory_bytes;
            spent.push((key.clone(), 0, script.cpu_ns));
        }
        for w in watched {
            if let Some(native) = plugin_limits::usage(&w.key) {
                let used = used.entry(w.key.clone()).or_default();
                used.memory += native.memory_mib * 1024 * 1024;
                used.cpu += native.cpu_percent as f32;
            }
        }
        if watched.iter().any(|w| !w.pages.is_empty()) {
            let renderers = renderers();
            for w in watched {
                let pids: HashSet<u32> =
                    (w.pages.iter().filter_map(|id| renderers.get(id)).copied()).collect();
                for pid in pids {
                    if let Some(usage) = memory::usage(pid) {
                        used.entry(w.key.clone()).or_default().memory += usage.memory;
                        spent.push((w.key.clone(), pid, usage.cpu_ns));
                    }
                }
            }
        }
        let now = Instant::now();
        let elapsed = (self.at.replace(now)).map(|at| (now - at).as_nanos() as f32);
        let before = std::mem::take(&mut self.before);
        for (key, process, ns) in spent {
            let id = (key, process);
            if let (Some(elapsed), Some(was)) = (elapsed, before.get(&id))
                && let Some(used) = used.get_mut(&id.0)
            {
                used.cpu += 100. * ns.saturating_sub(*was) as f32 / elapsed.max(1.);
            }
            self.before.insert(id, ns);
        }
        used
    }
}

/// SOCode's own renderer processes by Chromium's id.
fn renderers() -> HashMap<u32, u32> {
    let table = memory::Table::read();
    (table.subtree(std::process::id(), &HashSet::new()))
        .into_iter()
        .filter_map(|pid| {
            let line = memory::command_line(pid)?;
            let id = line.split("--renderer-client-id=").nth(1)?;
            let id = id.split_whitespace().next()?.parse().ok()?;
            Some((id, pid))
        })
        .collect()
}

fn watched(cx: &App) -> Vec<Watched> {
    let Some(plugins) = cx.try_global::<Plugins>() else {
        return Vec::new();
    };
    let pages = crate::browser::embedded_renderers();
    (plugins.active())
        .map(|(key, _)| Watched {
            key: key.to_owned(),
            worker: crate::plugin_workers::running_worker(key, cx),
            pages: (pages.iter())
                .filter(|(profile, _)| *profile == crate::plugin_editors::profile(key))
                .map(|(_, id)| *id)
                .collect(),
        })
        .collect()
}

/// The folders of each plugin: what was installed, and what it keeps.
fn folders(cx: &App) -> Vec<(String, Vec<std::path::PathBuf>)> {
    let data_dir = crate::plugins::store(cx)
        .and_then(|store| Some(crate::runtime::locked(&store).ok()?.data_dir()?.to_owned()));
    let Some(plugins) = cx.try_global::<Plugins>() else {
        return Vec::new();
    };
    (plugins.list.iter())
        .map(|p| {
            let mut folders = Vec::new();
            // A development folder is the author's own project.
            if p.dev_folder().is_none() {
                folders.push(p.discovered.root.clone());
            }
            if let Some(dir) = &data_dir {
                folders.push(socode_core::plugins::plugin_data_dir(dir, p.key()));
            }
            (p.key().to_owned(), folders)
        })
        .collect()
}

pub(super) fn start(cx: &mut Context<PluginsView>) -> Monitor {
    let drawn = Rc::new(Cell::new(true));
    let folders = folders(cx);
    let seen = drawn.clone();
    let measuring = cx.spawn(async move |this, cx| {
        let sizes = cx.background_executor().spawn(async move {
            (folders.into_iter())
                .map(|(key, folders)| {
                    (key, folders.iter().map(|f| plugin_stats::disk_use(f)).sum())
                })
                .collect::<HashMap<String, u64>>()
        });
        let mut gauge = Gauge::default();
        let mut sizes = Some(sizes);
        loop {
            // Another screen is in front: nobody reads the numbers.
            if seen.replace(false) {
                let Ok(watched) = this.update(cx, |_, cx| watched(cx)) else {
                    return;
                };
                let (back, used) = (cx.background_executor())
                    .spawn(async move {
                        let used = gauge.measure(&watched);
                        (gauge, used)
                    })
                    .await;
                gauge = back;
                let shown = this.update(cx, |this, cx| {
                    if let Some(monitor) = &mut this.monitor {
                        monitor.take(used);
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
            if let Some(sizes) = sizes.take() {
                let sizes = sizes.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(monitor) = &mut this.monitor {
                        monitor.disk = sizes;
                    }
                    cx.notify();
                });
            }
            cx.background_executor().timer(EVERY).await;
        }
    });
    Monitor {
        readings: HashMap::new(),
        disk: HashMap::new(),
        sort: (Column::Memory, true),
        drawn,
        _measuring: measuring,
    }
}

impl Monitor {
    fn take(&mut self, used: HashMap<String, Used>) {
        self.readings.retain(|key, _| used.contains_key(key));
        for (key, used) in used {
            let reading = self.readings.entry(key).or_default();
            reading.memory = used.memory;
            if reading.cpu.len() == KEPT {
                reading.cpu.pop_front();
            }
            reading.cpu.push_back(used.cpu);
        }
    }
}

/// One line of the table.
struct Line {
    key: String,
    name: String,
    /// What it is doing, under its name.
    state: String,
    failed: bool,
    running: bool,
    reading: Option<Reading>,
    stats: Stats,
    disk: Option<u64>,
}

fn problems(stats: &Stats) -> u64 {
    stats.missed_deadlines + stats.crashes as u64 + stats.limited
}

fn problem_text(stats: &Stats) -> String {
    let several = |n: u64, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    [
        several(stats.crashes as u64, "crash", "crashes"),
        several(stats.missed_deadlines, "late hook", "late hooks"),
        several(stats.limited, "message refused", "messages refused"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

fn sort(lines: &mut [Line], (column, descending): (Column, bool)) {
    lines.sort_by(|a, b| {
        let memory = |l: &Line| l.reading.as_ref().map_or(0, |r| r.memory);
        let cpu = |l: &Line| l.reading.as_ref().map_or(0., Reading::average);
        let by = match column {
            Column::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Column::Memory => memory(a).cmp(&memory(b)),
            Column::Cpu => cpu(a).total_cmp(&cpu(b)),
            Column::Start => a.stats.start.cmp(&b.stats.start),
            Column::Response => a.stats.average.cmp(&b.stats.average),
            Column::Problems => problems(&a.stats).cmp(&problems(&b.stats)),
            Column::Disk => a.disk.cmp(&b.disk),
        };
        let by = if descending { by.reverse() } else { by };
        by.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

pub(super) fn time(took: Duration) -> String {
    match took.as_millis() {
        0 => "<1 ms".into(),
        ms @ 1..1000 => format!("{ms} ms"),
        ms => format!("{:.1} s", ms as f64 / 1000.),
    }
}

/// The method of a slowest answer, as people say it.
fn request_name(method: &str) -> String {
    match method {
        "command.invoke" => "a command".into(),
        "event.deliver" => "an event".into(),
        "hook.run" => "a hook".into(),
        "agentTool.call" => "an agent tool".into(),
        other => other.to_owned(),
    }
}

impl PluginsView {
    pub(crate) fn show_monitor(&mut self, cx: &mut Context<Self>) {
        self.go(Place::Installed, cx);
        self.go(Place::Monitor, cx);
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let (Some(monitor), Some(plugins)) = (&self.monitor, cx.try_global::<Plugins>()) else {
            return Vec::new();
        };
        let now = Instant::now();
        let mut lines: Vec<Line> = (plugins.active())
            .map(|(key, manifest)| {
                let program = crate::plugins::runs_worker(manifest);
                let (state, failure) = crate::plugin_workers::state(key, cx);
                let reading = monitor.readings.get(key).cloned();
                let text = match (program, state) {
                    (true, "running") => "Running".into(),
                    (true, "starting") => "Starting".into(),
                    (true, "halted") => "You stopped it. It starts again when you use it".into(),
                    (true, "errored") => failure.clone().unwrap_or_default(),
                    (true, _) => "Starts when you use it".into(),
                    (false, _) if reading.is_some() => "Its page is open".into(),
                    (false, _) => "Runs no program".into(),
                };
                Line {
                    key: key.to_owned(),
                    name: name_of(key, cx).to_string(),
                    state: text,
                    failed: program && failure.is_some(),
                    running: state == "running",
                    reading,
                    stats: plugin_stats::of(key, now),
                    disk: monitor.disk.get(key).copied(),
                }
            })
            .collect();
        sort(&mut lines, monitor.sort);
        lines
    }

    pub(super) fn monitor_page(&mut self, ink: &Ink, cx: &mut Context<Self>) -> AnyElement {
        if self.monitor.is_none() {
            self.monitor = Some(start(cx));
        }
        let Some(monitor) = &self.monitor else {
            return div().into_any_element();
        };
        monitor.drawn.set(true);
        let sorted = monitor.sort;
        let (width, narrow) = self.measure(MAX_WIDTH);
        let lines = self.lines(cx);
        let suspects = crate::plugin_control::suspect_count(cx);
        let held = self.held_note(ink, cx);
        let mut content = div().w(px(width)).pb(px(72.)).flex().flex_col().child(
            big_section(
                "Plugin monitor",
                "Since SOCode started. These numbers stay on this Mac.".into(),
                ink,
            )
            // The note about held plugins has the same button.
            .when(suspects > 0 && held.is_none(), |d| {
                d.child(
                    button(
                        "plugins-monitor-search",
                        "Find the culprit…",
                        Look::Plain,
                        false,
                        true,
                        ink,
                    )
                    .debug_selector(|| "plugins-monitor-search".into())
                    .tooltip(tip(
                        "Turns plugins off for a moment to find the one behind a problem",
                    ))
                    .on_click(|_, _, cx| crate::plugin_control::start_search(cx)),
                )
            }),
        );
        if let Some(note) = held {
            content = content.child(note);
        }
        if lines.is_empty() {
            content = content.child(empty_state(
                "No plugin is on",
                "Plugins you turn on are measured here.",
                ink,
            ));
            return self.list_page(content, ink);
        }
        let columns: Vec<_> = (Column::ALL.into_iter())
            .filter(|(column, ..)| !narrow || column.narrow())
            .collect();
        let head = div()
            .px(px(16.))
            .py(px(9.))
            .flex()
            .items_center()
            .gap(px(12.))
            .text_size(px(12.))
            .children(columns.iter().map(|&(column, label, wide)| {
                self.monitor_heading(column, label, wide, sorted, ink, cx)
            }))
            .child(div().w(px(58.)).flex_shrink_0());
        let rows: Vec<AnyElement> = (lines.iter())
            .map(|line| self.monitor_row(line, narrow, ink, cx))
            .collect();
        content = content.child(
            div().mt(px(18.)).child(
                list(ink)
                    .debug_selector(|| "plugin-monitor".into())
                    .child(head)
                    .children(rows),
            ),
        );
        self.list_page(content, ink)
    }

    fn monitor_heading(
        &self,
        column: Column,
        label: &'static str,
        wide: f32,
        (sorted, descending): (Column, bool),
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = sorted == column;
        let ink = *ink;
        cell(wide)
            .id(label)
            .debug_selector(move || format!("plugin-monitor-{}", label.to_lowercase()))
            .role(Role::Button)
            .aria_label(format!("Sort by {}", label.to_lowercase()))
            .cursor_pointer()
            .text_color(if on { ink.text } else { ink.muted })
            .hover(move |s| s.text_color(ink.text))
            .child(match (on, descending) {
                (true, true) => format!("{label} ↓"),
                (true, false) => format!("{label} ↑"),
                _ => label.to_owned(),
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(monitor) = &mut this.monitor {
                    // Names read from A; numbers from the largest.
                    let first = column != Column::Name;
                    monitor.sort = match monitor.sort {
                        (current, down) if current == column => (column, !down),
                        _ => (column, first),
                    };
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn monitor_row(
        &mut self,
        line: &Line,
        narrow: bool,
        ink: &Ink,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stats = &line.stats;
        let none = || "–".to_owned();
        let quiet = |text: String| div().text_color(ink.muted).child(text);
        let plugin = line.key.clone();
        let stop_id = format!("plugin-stop-{}", line.key);
        let selector = stop_id.clone();
        let wide = |column: Column| {
            (Column::ALL.iter().find(|c| c.0 == column)).map_or(0., |(_, _, wide)| *wide)
        };
        div()
            .debug_selector({
                let selector = format!("plugin-monitor-row-{}", line.key);
                move || selector.clone()
            })
            .px(px(16.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_t_1()
            .border_color(ink.line)
            .child(
                cell(0.)
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(self.icon(&line.key, 28., ink, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(line.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(if line.failed { ink.red } else { ink.muted })
                                    .child(line.state.clone()),
                            ),
                    ),
            )
            .child(
                cell(wide(Column::Memory)).child(
                    (line.reading.as_ref()).map_or_else(none, |reading| bytes(reading.memory)),
                ),
            )
            .child(
                cell(wide(Column::Cpu))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().w(px(46.)).flex_shrink_0().child(
                            (line.reading.as_ref())
                                .map_or_else(none, |reading| format!("{:.1}%", reading.average())),
                        ),
                    )
                    .children(
                        line.reading
                            .as_ref()
                            .map(|reading| graph(&reading.cpu, ink)),
                    ),
            )
            .when(!narrow, |d| {
                d.child(cell(wide(Column::Start)).child(stats.start.map_or_else(none, time)))
                    .child(
                        cell(wide(Column::Response))
                            .id(SharedString::from(format!("plugin-response-{}", line.key)))
                            .child(stats.average.map_or_else(none, time))
                            .when_some(stats.p95, |d, p95| {
                                d.child(quiet(format!("95% in {}", time(p95))).text_size(px(12.)))
                            })
                            .when_some(stats.slowest.clone(), |d, (took, method)| {
                                d.tooltip(tip(format!(
                                    "{} requests. The slowest was {}: {}",
                                    stats.calls,
                                    request_name(&method),
                                    time(took)
                                )))
                            }),
                    )
                    .child(
                        cell(wide(Column::Problems))
                            .text_color(if problems(stats) > 0 {
                                ink.amber
                            } else {
                                ink.muted
                            })
                            .child(match problems(stats) {
                                0 => "None".to_owned(),
                                _ => problem_text(stats),
                            }),
                    )
                    .child(cell(wide(Column::Disk)).child(line.disk.map_or_else(none, bytes)))
            })
            .child(
                div()
                    .w(px(58.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .when(line.running, |d| {
                        d.child(
                            button(
                                SharedString::from(stop_id),
                                "Stop",
                                Look::Plain,
                                false,
                                true,
                                ink,
                            )
                            .debug_selector(move || selector.clone())
                            .aria_label(format!("Stop {}", line.name))
                            .on_click(move |_, _, cx| crate::plugin_workers::halt(&plugin, cx)),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Why plugins that are on do nothing now, with the way back.
    pub(super) fn held_note(&self, ink: &Ink, cx: &mut Context<Self>) -> Option<AnyElement> {
        let held = (cx.try_global::<Plugins>()?.list.iter())
            .filter(|p| p.held)
            .count();
        if held == 0 {
            return None;
        }
        let searching = crate::plugin_control::searching(cx);
        let count = if held == 1 {
            "1 plugin is".to_owned()
        } else {
            format!("{held} plugins are")
        };
        let mut actions = vec![
            button(
                "plugins-held-release",
                if held == 1 {
                    "Turn it on"
                } else {
                    "Turn plugins on"
                },
                Look::Plain,
                false,
                true,
                ink,
            )
            .debug_selector(|| "plugins-held-release".into())
            .on_click(|_, _, cx| crate::plugin_control::release(cx))
            .into_any_element(),
        ];
        if !searching && crate::plugin_control::suspect_count(cx) > 0 {
            actions.insert(
                0,
                button(
                    "plugins-held-search",
                    "Find the culprit",
                    Look::Plain,
                    false,
                    true,
                    ink,
                )
                .on_click(|_, _, cx| crate::plugin_control::start_search(cx))
                .into_any_element(),
            );
        }
        Some(
            div()
                .mt(px(16.))
                .child(callout(
                    ink.amber,
                    "package",
                    format!("{count} off for now"),
                    if searching {
                        "SOCode is looking for the plugin behind a problem. Your settings did not change."
                    } else {
                        "This ends when you turn plugins on here or start SOCode again. Your settings did not change."
                    },
                    actions,
                    ink,
                ))
                .into_any_element(),
        )
    }
}

/// A table cell of a fixed width, or one that takes what is left.
fn cell(wide: f32) -> gpui::Div {
    if wide == 0. {
        div().flex_1().min_w_0()
    } else {
        div().w(px(wide)).flex_shrink_0()
    }
}

/// The last minute of CPU use. Its top is the largest value, or 10 %.
fn graph(values: &VecDeque<f32>, ink: &Ink) -> AnyElement {
    let top = values.iter().copied().fold(10., f32::max);
    div()
        .h(px(18.))
        .flex()
        .items_end()
        .gap(px(0.5))
        .children(values.iter().map(|value| {
            div()
                .w(px(1.5))
                .h(px((18. * value / top).max(1.)))
                .bg(ink.accent)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, memory: Option<u64>, cpu: &[f32]) -> Line {
        Line {
            key: format!("acme.{name}"),
            name: name.into(),
            state: String::new(),
            failed: false,
            running: true,
            reading: memory.map(|memory| Reading {
                memory,
                cpu: cpu.iter().copied().collect(),
            }),
            stats: Stats::default(),
            disk: None,
        }
    }

    #[test]
    fn lines_sort_by_a_column_and_then_by_name() {
        let mut lines = vec![
            line("b", None, &[]),
            line("c", Some(5), &[1., 3.]),
            line("a", Some(9), &[0.5]),
            line("A2", None, &[]),
        ];
        let names =
            |lines: &[Line]| -> Vec<String> { lines.iter().map(|l| l.name.clone()).collect() };
        sort(&mut lines, (Column::Memory, true));
        assert_eq!(names(&lines), ["a", "c", "A2", "b"]);
        sort(&mut lines, (Column::Cpu, true));
        assert_eq!(names(&lines), ["c", "a", "A2", "b"]);
        sort(&mut lines, (Column::Name, false));
        assert_eq!(names(&lines), ["a", "A2", "b", "c"]);
    }

    #[test]
    fn numbers_read_as_words() {
        assert_eq!(time(Duration::from_micros(300)), "<1 ms");
        assert_eq!(time(Duration::from_millis(999)), "999 ms");
        assert_eq!(time(Duration::from_millis(1240)), "1.2 s");
        let stats = Stats {
            crashes: 1,
            missed_deadlines: 3,
            ..Default::default()
        };
        assert_eq!(problem_text(&stats), "1 crash, 3 late hooks");
        assert_eq!(problems(&stats), 4);
    }

    #[test]
    fn a_minute_is_kept_and_a_stopped_plugin_leaves() {
        let mut monitor = Monitor {
            readings: HashMap::new(),
            disk: HashMap::new(),
            sort: (Column::Memory, true),
            drawn: Rc::default(),
            _measuring: Task::ready(()),
        };
        let used = |cpu| HashMap::from([("a.b".to_owned(), Used { memory: 7, cpu })]);
        for n in 0..KEPT + 5 {
            monitor.take(used(n as f32));
        }
        let reading = &monitor.readings["a.b"];
        assert_eq!((reading.cpu.len(), reading.cpu[0]), (KEPT, 5.));
        monitor.take(HashMap::new());
        assert!(monitor.readings.is_empty());
    }
}
