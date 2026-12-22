//! CPU and memory limits for `native` plugins (manifest `limits`,
//! docs/native/plugins/security.md §8).
//!
//! A native plugin runs its own program with the user's access, so nothing
//! inside it bounds what it uses. [`register`] hands each worker's process to
//! one watchdog thread, started on the first registration and gone once no
//! native worker runs. Every [`SAMPLE_EVERY`] it measures each plugin's
//! process tree (the program and everything it started) and applies the
//! rules in [`Watch`]:
//!
//! - memory over `memoryMiB` on two samples in a row: the worker is stopped;
//! - CPU averaged over [`CPU_WINDOW`] over `cpuPercent`: the tree runs at
//!   nice 20; still over twice the limit a minute later, or over the limit
//!   for [`STOP_AFTER_OVER`] in all, it is stopped; back under it for a
//!   minute, its priority is restored where macOS allows (see
//!   [`restore_priority`]).
//!
//! The rules are pure ([`Watch`]); measuring and acting are the thread's.
//! A plugin's `mcpServers` and `languageServers` processes are started by
//! agents and the language server registry, not by its worker, and are not
//! covered.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use socode_plugins::manifest::Manifest;

/// How often process trees are measured.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// The window CPU use is averaged over, and how long a state must last.
pub const CPU_WINDOW: Duration = Duration::from_secs(60);
/// Time over the CPU limit, once throttled, after which a plugin is stopped.
pub const STOP_AFTER_OVER: Duration = Duration::from_secs(5 * 60);
/// Samples in a row over the memory limit that stop a plugin.
const MEMORY_STRIKES: u32 = 2;
/// The nice value a plugin over its CPU limit runs at.
const THROTTLED_NICE: i32 = 20;
const MIB: u64 = 1024 * 1024;

/// A native plugin's limits, from its manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub memory_mib: u32,
    pub cpu_percent: u32,
}

impl Limits {
    pub fn of(manifest: &Manifest) -> Self {
        Limits {
            memory_mib: manifest.memory_mib(),
            cpu_percent: manifest.cpu_percent(),
        }
    }
}

/// What a plugin's process tree uses now, for its card and `plugin status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Usage {
    /// Physical footprint of the tree (what Activity Monitor shows).
    #[serde(rename = "memoryMiB")]
    pub memory_mib: u64,
    /// CPU over the last minute (or since it started), in percent of one
    /// core.
    #[serde(rename = "cpuPercent")]
    pub cpu_percent: u32,
    /// Running at low priority for going over its CPU limit.
    pub throttled: bool,
}

/// What the watchdog does after a sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Ok,
    /// Lower the tree's priority.
    Throttle,
    /// Back under the limit for a minute: restore its priority.
    Unthrottle,
    /// Stop the worker; the text says why ("used … ; stopped").
    Stop(String),
}

/// CPU time used between two samples.
#[derive(Debug, Clone, Copy)]
struct Slice {
    from: Duration,
    to: Duration,
    cpu_ns: u64,
}

/// The limit rules for one worker, fed with samples; no syscalls. Times
/// are offsets from any fixed instant.
#[derive(Debug, Clone)]
pub struct Watch {
    limits: Limits,
    started: Duration,
    last: Duration,
    window: VecDeque<Slice>,
    memory_strikes: u32,
    throttled: bool,
    /// Since when, while throttled, it has been over twice the limit.
    over_double_since: Option<Duration>,
    /// Time over the limit since it was throttled.
    over_for: Duration,
    /// Since when, while throttled, it has been back under the limit.
    under_since: Option<Duration>,
    memory_bytes: u64,
    cpu_percent: u32,
    sampled: bool,
}

impl Watch {
    /// A watch for a process started at `started`.
    pub fn new(limits: Limits, started: Duration) -> Self {
        Watch {
            limits,
            started,
            last: started,
            window: VecDeque::new(),
            memory_strikes: 0,
            throttled: false,
            over_double_since: None,
            over_for: Duration::ZERO,
            under_since: None,
            memory_bytes: 0,
            cpu_percent: 0,
            sampled: false,
        }
    }

    /// Takes a sample at `at`: the tree's footprint now, and the CPU time
    /// (user + system, ns) it used since the previous sample.
    pub fn sample(&mut self, at: Duration, memory_bytes: u64, cpu_ns: u64) -> Decision {
        self.sampled = true;
        self.memory_bytes = memory_bytes;
        if memory_bytes > u64::from(self.limits.memory_mib) * MIB {
            self.memory_strikes += 1;
        } else {
            self.memory_strikes = 0;
        }
        if self.memory_strikes >= MEMORY_STRIKES {
            return Decision::Stop(format!(
                "used {} MiB, over its limit of {} MiB; stopped",
                memory_bytes / MIB,
                self.limits.memory_mib
            ));
        }

        let from = self.last;
        if at <= from {
            return Decision::Ok;
        }
        let dt = at - from;
        self.last = at;
        self.window.push_back(Slice {
            from,
            to: at,
            cpu_ns,
        });
        if let Some(cut) = at.checked_sub(CPU_WINDOW) {
            while self.window.front().is_some_and(|s| s.to <= cut) {
                self.window.pop_front();
            }
        }
        let span = self
            .window
            .front()
            .map_or(Duration::ZERO, |s| at - s.from)
            .as_nanos();
        let used: u128 = self.window.iter().map(|s| u128::from(s.cpu_ns)).sum();
        self.cpu_percent = (used * 100)
            .checked_div(span)
            .map_or(0, |percent| u32::try_from(percent).unwrap_or(u32::MAX));

        // CPU is judged on a full minute: starting up may be busy.
        if at - self.started < CPU_WINDOW {
            return Decision::Ok;
        }
        let limit = self.limits.cpu_percent;
        let over = self.cpu_percent > limit;
        if !self.throttled {
            if over {
                self.throttled = true;
                self.over_for = dt;
                self.over_double_since = None;
                self.under_since = None;
                return Decision::Throttle;
            }
            return Decision::Ok;
        }
        if over {
            self.under_since = None;
            self.over_for += dt;
            let long_over_double = if self.cpu_percent > limit.saturating_mul(2) {
                let since = *self.over_double_since.get_or_insert(at);
                at - since >= CPU_WINDOW
            } else {
                self.over_double_since = None;
                false
            };
            if long_over_double || self.over_for >= STOP_AFTER_OVER {
                return Decision::Stop(format!(
                    "used {}% CPU for a minute, over its limit of {limit}%; stopped",
                    self.cpu_percent
                ));
            }
            return Decision::Ok;
        }
        self.over_double_since = None;
        let since = *self.under_since.get_or_insert(at);
        if at - since >= CPU_WINDOW {
            self.throttled = false;
            self.over_for = Duration::ZERO;
            self.under_since = None;
            return Decision::Unthrottle;
        }
        Decision::Ok
    }

    /// Usage as of the last sample; `None` before the first.
    pub fn usage(&self, throttled: bool) -> Option<Usage> {
        self.sampled.then_some(Usage {
            memory_mib: self.memory_bytes / MIB,
            cpu_percent: self.cpu_percent,
            throttled,
        })
    }
}

/// The worker a registration belongs to, as the watchdog sees it.
pub trait Watched: Send + Sync {
    fn alive(&self) -> bool;
    /// Adds a line to the plugin's log.
    fn note(&self, line: &str);
    /// Ends the worker now: kills its process; its exit reaches the host as
    /// any other.
    fn end(&self);
}

struct Entry {
    key: String,
    pid: u32,
    watched: Weak<dyn Watched>,
    watch: Watch,
    /// CPU time each pid of the tree had used at the last sample (ns).
    cpu: HashMap<i32, u64>,
    /// The pids of the tree at the last sample.
    pids: Vec<i32>,
    /// Its tree runs at nice [`THROTTLED_NICE`].
    low_priority: bool,
    /// The nice value it was started with, to go back to.
    normal_nice: i32,
}

impl Entry {
    fn live(&self) -> bool {
        self.watched.upgrade().is_some_and(|w| w.alive())
    }
}

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    /// Whether the watchdog thread runs.
    running: bool,
    /// Why each plugin's worker was last stopped for a limit, until the
    /// supervisor takes it.
    stops: HashMap<String, String>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
/// The watchdog's clock.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> Duration {
    EPOCH.elapsed()
}

/// Watches `pid`, the just-started program of the native plugin `key`,
/// until `watched` is gone or no longer alive (or [`unregister`]).
pub fn register(pid: u32, key: &str, limits: Limits, watched: Weak<dyn Watched>) {
    let normal_nice = measure::nice(pid);
    let mut state = state();
    state.stops.remove(key);
    state.entries.retain(|e| e.key != key && e.pid != pid);
    state.entries.push(Entry {
        key: key.to_owned(),
        pid,
        watched,
        watch: Watch::new(limits, now()),
        cpu: HashMap::new(),
        pids: Vec::new(),
        low_priority: false,
        normal_nice,
    });
    if !state.running {
        let spawned = std::thread::Builder::new()
            .name("plugin-limits".into())
            .spawn(run);
        state.running = spawned.is_ok();
        if let Err(error) = spawned {
            eprintln!("plugins: the limits watchdog did not start: {error}");
        }
    }
}

/// Stops watching `pid` (its worker is being stopped).
pub fn unregister(pid: u32) {
    state().entries.retain(|e| e.pid != pid);
}

/// What `key`'s native worker uses now, once measured.
pub fn usage(key: &str) -> Option<Usage> {
    let state = state();
    let entry = state.entries.iter().find(|e| e.key == key && e.live())?;
    entry.watch.usage(entry.low_priority)
}

/// Why `key`'s worker was stopped for a limit, if it was; asked once.
pub fn take_stop_reason(key: &str) -> Option<String> {
    state().stops.remove(key)
}

enum Act {
    Note(Weak<dyn Watched>, String),
    Stop {
        watched: Weak<dyn Watched>,
        descendants: Vec<i32>,
        line: String,
    },
}

/// The watchdog: samples every [`SAMPLE_EVERY`], exits when nothing is
/// left to watch.
fn run() {
    loop {
        std::thread::sleep(SAMPLE_EVERY);
        let mut acts = Vec::new();
        {
            let mut state = state();
            state.entries.retain(Entry::live);
            if state.entries.is_empty() {
                state.running = false;
                return;
            }
            let at = now();
            let State { entries, stops, .. } = &mut *state;
            for entry in entries.iter_mut() {
                if let Some(act) = sample(entry, at, stops) {
                    acts.push(act);
                }
            }
            let stopped: Vec<u32> = acts
                .iter()
                .filter_map(|act| match act {
                    Act::Stop { watched, .. } => entries.iter().find(|e| e.watched.ptr_eq(watched)),
                    Act::Note(..) => None,
                })
                .map(|e| e.pid)
                .collect();
            entries.retain(|e| !stopped.contains(&e.pid));
        }
        // Outside the lock: ending a worker waits for its process.
        for act in acts {
            match act {
                Act::Note(watched, line) => {
                    if let Some(watched) = watched.upgrade() {
                        watched.note(&line);
                    }
                }
                Act::Stop {
                    watched,
                    descendants,
                    line,
                } => {
                    let Some(watched) = watched.upgrade() else {
                        continue;
                    };
                    watched.note(&line);
                    // Its process group dies with it; descendants that left
                    // the group are killed here.
                    measure::kill(&descendants);
                    watched.end();
                }
            }
        }
    }
}

/// Measures one entry's tree and applies its decision.
fn sample(entry: &mut Entry, at: Duration, stops: &mut HashMap<String, String>) -> Option<Act> {
    let root = i32::try_from(entry.pid).ok()?;
    let pids = measure::tree(root);
    let mut memory = 0u64;
    let mut cpu_delta = 0u64;
    let mut cpu = HashMap::with_capacity(pids.len());
    let mut present = Vec::with_capacity(pids.len());
    for pid in pids {
        // Gone between listing and reading: skipped.
        let Some(read) = measure::read(pid) else {
            continue;
        };
        memory += read.memory_bytes;
        // A pid new to the tree counts all it used: it started since the
        // last sample.
        let before = entry.cpu.get(&pid).copied().unwrap_or(0);
        cpu_delta += read.cpu_ns.saturating_sub(before);
        cpu.insert(pid, read.cpu_ns);
        present.push(pid);
    }
    if !present.contains(&root) {
        // The program itself is gone (or cannot be measured here): its
        // worker ends on its own.
        return None;
    }
    entry.cpu = cpu;
    entry.pids = present;
    if entry.low_priority {
        // Descendants started since inherit it; ones that reset it get it
        // again.
        measure::set_nice(&entry.pids, THROTTLED_NICE);
    }
    match entry.watch.sample(at, memory, cpu_delta) {
        Decision::Ok => None,
        Decision::Throttle => {
            measure::set_nice(&entry.pids, THROTTLED_NICE);
            entry.low_priority = true;
            Some(Act::Note(
                entry.watched.clone(),
                "socode: over its CPU limit; running at low priority".into(),
            ))
        }
        Decision::Unthrottle => {
            let restored = restore_priority(&entry.pids, entry.normal_nice);
            entry.low_priority = !restored;
            let line = if restored {
                "socode: back under its CPU limit; normal priority again"
            } else {
                "socode: back under its CPU limit; it stays at low priority until it restarts"
            };
            Some(Act::Note(entry.watched.clone(), line.into()))
        }
        Decision::Stop(why) => {
            // The card's line: "It used 2300 MiB, over its limit of …".
            stops.insert(entry.key.clone(), format!("It {why}."));
            Some(Act::Stop {
                watched: entry.watched.clone(),
                descendants: entry.pids.iter().copied().filter(|&p| p != root).collect(),
                line: format!("socode: {why}"),
            })
        }
    }
}

/// Puts `pids` back at `nice`. macOS lets only root lower a process's nice
/// value (`setpriority` answers EACCES otherwise), so for an app run by the
/// user this fails and the tree stays at low priority until its worker
/// restarts. `true` when every pid was restored.
fn restore_priority(pids: &[i32], nice: i32) -> bool {
    measure::set_nice(pids, nice)
}

/// A process's use, as read.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct Read {
    memory_bytes: u64,
    cpu_ns: u64,
}

#[cfg(target_os = "macos")]
mod measure {
    use std::sync::OnceLock;

    use super::Read;

    /// Deepest descendant level looked at.
    const MAX_DEPTH: usize = 8;
    /// Most pids in one tree.
    const MAX_PIDS: usize = 512;
    /// Children read per `proc_listchildpids` call.
    const CHILDREN: usize = 256;

    /// `root` and its descendants, breadth first, bounded by [`MAX_DEPTH`]
    /// and [`MAX_PIDS`].
    pub(super) fn tree(root: i32) -> Vec<i32> {
        let mut pids = vec![root];
        let mut level = vec![root];
        for _ in 0..MAX_DEPTH {
            let mut next = Vec::new();
            for &parent in &level {
                for child in children(parent) {
                    if pids.len() >= MAX_PIDS {
                        return pids;
                    }
                    if !pids.contains(&child) {
                        pids.push(child);
                        next.push(child);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            level = next;
        }
        pids
    }

    /// `parent`'s child processes. libproc's `proc_listchildpids` returns
    /// how many pids it wrote (it divides `proc_listpids`' byte count by the
    /// size of a pid); the count is clamped to the buffer and empty slots
    /// (pid 0) are skipped either way.
    fn children(parent: i32) -> Vec<i32> {
        let mut buffer = [0 as libc::pid_t; CHILDREN];
        // SAFETY: the buffer is CHILDREN pids long, and its size in bytes
        // is what is passed.
        let count = unsafe {
            libc::proc_listchildpids(
                parent,
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&buffer) as libc::c_int,
            )
        };
        let count = usize::try_from(count).unwrap_or(0).min(CHILDREN);
        buffer[..count].iter().copied().filter(|&p| p > 0).collect()
    }

    /// A process's physical footprint and CPU time, `None` when it is gone
    /// or not ours to read.
    pub(super) fn read(pid: i32) -> Option<Read> {
        // SAFETY: a zeroed plain-data struct; `proc_pid_rusage` with the V2
        // flavor fills exactly a `rusage_info_v2`.
        let info = unsafe {
            let mut info: libc::rusage_info_v2 = std::mem::zeroed();
            let status = libc::proc_pid_rusage(
                pid,
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast::<libc::rusage_info_t>(),
            );
            if status != 0 {
                return None;
            }
            info
        };
        Some(Read {
            memory_bytes: info.ri_phys_footprint,
            cpu_ns: to_ns(info.ri_user_time.saturating_add(info.ri_system_time)),
        })
    }

    /// `ri_user_time` and `ri_system_time` are in Mach absolute time units,
    /// not nanoseconds: the kernel fills them from the task's absolute time.
    /// They are equal on Intel (timebase 1/1) but not on Apple Silicon
    /// (125/3, so a tick is about 41.7 ns); `mach_timebase_info` converts.
    fn to_ns(ticks: u64) -> u64 {
        static TIMEBASE: OnceLock<(u32, u32)> = OnceLock::new();
        let &(numer, denom) = TIMEBASE.get_or_init(timebase);
        u64::try_from(u128::from(ticks) * u128::from(numer) / u128::from(denom)).unwrap_or(u64::MAX)
    }

    /// The Mach timebase as `(numer, denom)`. libc marks the Mach calls
    /// deprecated in favour of the `mach2` crate; the call is the same.
    #[allow(deprecated)]
    fn timebase() -> (u32, u32) {
        // SAFETY: fills a plain two-field struct.
        unsafe {
            let mut info: libc::mach_timebase_info = std::mem::zeroed();
            if libc::mach_timebase_info(&mut info) != 0 || info.denom == 0 {
                return (1, 1);
            }
            (info.numer, info.denom)
        }
    }

    /// The nice value of `pid` (what the app started it at: its own or 10,
    /// whichever is higher, as `process::spawn` sets).
    pub(super) fn nice(_pid: u32) -> i32 {
        // SAFETY: a plain query of this process's own priority.
        unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }.max(10)
    }

    /// Sets every pid's nice value; `true` when all calls succeeded.
    pub(super) fn set_nice(pids: &[i32], nice: i32) -> bool {
        let mut all = true;
        for &pid in pids {
            // SAFETY: a plain syscall; a pid that is gone fails with ESRCH.
            let status = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice) };
            all &= status == 0;
        }
        all
    }

    pub(super) fn kill(pids: &[i32]) {
        for &pid in pids {
            // SAFETY: a plain syscall on a pid measured in this tree
            // moments ago.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

/// Elsewhere nothing is measured, so no limit applies.
#[cfg(not(target_os = "macos"))]
mod measure {
    use super::Read;

    pub(super) fn tree(root: i32) -> Vec<i32> {
        vec![root]
    }

    pub(super) fn read(_pid: i32) -> Option<Read> {
        None
    }

    pub(super) fn nice(_pid: u32) -> i32 {
        10
    }

    pub(super) fn set_nice(_pids: &[i32], _nice: i32) -> bool {
        false
    }

    pub(super) fn kill(_pids: &[i32]) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        memory_mib: 128,
        cpu_percent: 100,
    };

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// The real measurement on a busy child: its CPU time comes back in
    /// nanoseconds (about one second for a second of work) and its memory
    /// and children are seen.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_busy_child_is_measured_in_nanoseconds() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "/usr/bin/yes > /dev/null & wait"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let pids = measure::tree(child.id() as i32);
        assert!(pids.len() >= 2, "the shell and its busy child: {pids:?}");
        let reads: Vec<Read> = pids.iter().filter_map(|&p| measure::read(p)).collect();
        let cpu_ns: u64 = reads.iter().map(|r| r.cpu_ns).sum();
        let memory: u64 = reads.iter().map(|r| r.memory_bytes).sum();
        measure::kill(&pids);
        let _ = child.kill();
        let _ = child.wait();
        // About 1.5 s of one core, give or take scheduling.
        assert!(
            (300_000_000..3_000_000_000).contains(&cpu_ns),
            "cpu {cpu_ns} ns"
        );
        assert!(memory > 100 * 1024, "memory {memory} bytes");
    }

    /// Feeds samples every 2 s in `(from, to]` at `percent` of one core;
    /// returns the decisions other than `Ok`, with their times.
    fn feed(watch: &mut Watch, from: u64, to: u64, percent: u64) -> Vec<(u64, Decision)> {
        let mut out = Vec::new();
        let mut t = from + 2;
        while t <= to {
            let cpu_ns = percent * 2_000_000_000 / 100;
            let decision = watch.sample(secs(t), 10 * MIB, cpu_ns);
            if decision != Decision::Ok {
                out.push((t, decision));
            }
            t += 2;
        }
        out
    }

    #[test]
    fn memory_over_twice_in_a_row_stops() {
        let mut watch = Watch::new(LIMITS, secs(0));
        assert_eq!(watch.sample(secs(2), 200 * MIB, 0), Decision::Ok);
        assert_eq!(watch.sample(secs(4), 100 * MIB, 0), Decision::Ok);
        assert_eq!(watch.sample(secs(6), 200 * MIB, 0), Decision::Ok);
        assert_eq!(
            watch.sample(secs(8), 200 * MIB, 0),
            Decision::Stop("used 200 MiB, over its limit of 128 MiB; stopped".into())
        );
        assert_eq!(watch.usage(false).unwrap().memory_mib, 200);
    }

    #[test]
    fn cpu_is_averaged_over_the_window() {
        let mut watch = Watch::new(LIMITS, secs(0));
        assert_eq!(watch.usage(false), None);
        assert!(feed(&mut watch, 0, 20, 50).is_empty());
        assert_eq!(watch.usage(false).unwrap().cpu_percent, 50);
        // Half of the last minute at 0%, half at 200%.
        feed(&mut watch, 20, 100, 0);
        feed(&mut watch, 100, 130, 200);
        assert_eq!(watch.usage(true).unwrap().cpu_percent, 100);
        assert!(watch.usage(true).unwrap().throttled);
    }

    #[test]
    fn under_the_cpu_limit_nothing_happens() {
        let mut watch = Watch::new(LIMITS, secs(0));
        assert!(feed(&mut watch, 0, 600, 100).is_empty());
    }

    #[test]
    fn a_busy_start_is_not_judged_before_a_full_minute() {
        let mut watch = Watch::new(LIMITS, secs(0));
        assert!(feed(&mut watch, 0, 58, 400).is_empty());
        assert_eq!(
            feed(&mut watch, 58, 60, 400),
            vec![(60, Decision::Throttle)]
        );
    }

    #[test]
    fn over_the_limit_throttles_then_stops_after_five_minutes() {
        let mut watch = Watch::new(LIMITS, secs(0));
        let decisions = feed(&mut watch, 0, 358, 150);
        assert_eq!(
            decisions,
            vec![
                (60, Decision::Throttle),
                (
                    358,
                    Decision::Stop(
                        "used 150% CPU for a minute, over its limit of 100%; stopped".into()
                    )
                ),
            ]
        );
    }

    #[test]
    fn over_twice_the_limit_stops_a_minute_after_throttling() {
        let mut watch = Watch::new(LIMITS, secs(0));
        let decisions = feed(&mut watch, 0, 200, 300);
        assert_eq!(decisions[0], (60, Decision::Throttle));
        assert_eq!(
            decisions[1],
            (
                122,
                Decision::Stop(
                    "used 300% CPU for a minute, over its limit of 100%; stopped".into()
                )
            )
        );
    }

    #[test]
    fn back_under_the_limit_for_a_minute_unthrottles() {
        let mut watch = Watch::new(LIMITS, secs(0));
        assert_eq!(feed(&mut watch, 0, 60, 300), vec![(60, Decision::Throttle)]);
        // The minute's average reaches 100% at 100 s; a minute later it is
        // unthrottled.
        assert_eq!(
            feed(&mut watch, 60, 200, 0),
            vec![(160, Decision::Unthrottle)]
        );
        // A new episode starts from scratch.
        assert_eq!(feed(&mut watch, 200, 262, 150)[0].1, Decision::Throttle);
    }

    #[test]
    fn a_sample_out_of_order_changes_nothing() {
        let mut watch = Watch::new(LIMITS, secs(10));
        assert_eq!(watch.sample(secs(10), 0, 5_000_000_000), Decision::Ok);
        assert_eq!(watch.usage(false).unwrap().cpu_percent, 0);
    }
}
