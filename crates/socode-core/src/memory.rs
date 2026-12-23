//! What SOCode and the Mac use, for the footer's Memory item and its panel.
//!
//! The process table is read straight from the kernel (libproc): each
//! process's parent, birth time, memory footprint (the figure Activity
//! Monitor shows) and CPU time. One sweep costs about a millisecond, where
//! `ps` spawned a process and parsed its output for ~45 ms. Footprints and
//! CPU times are read only for the processes SOCode owns.
//!
//! Attribution: the caller names root processes (an agent, a terminal's
//! shell, a page's renderer, a language server) with a key each. Every root
//! claims its live subtree, in the order given, and a process is counted
//! once: what an earlier root already claimed is skipped. What is left in
//! SOCode's own subtree is the app itself.
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// One process in a sweep.
#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    /// Birth time; with the pid it names one process for its whole life.
    pub start: (u64, u64),
    /// The executable name the kernel keeps (`p_name`, else `p_comm`).
    pub name: String,
}

/// A process's memory footprint and CPU time, read when it is counted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub memory: u64,
    pub cpu_ns: u64,
}

/// The process table at one moment.
#[derive(Debug, Default)]
pub struct Table {
    procs: HashMap<u32, Proc>,
    children: HashMap<u32, Vec<u32>>,
}

impl Table {
    pub fn from_procs(procs: impl IntoIterator<Item = Proc>) -> Self {
        let mut table = Table::default();
        for proc in procs {
            table
                .children
                .entry(proc.parent)
                .or_default()
                .push(proc.pid);
            table.procs.insert(proc.pid, proc);
        }
        for kids in table.children.values_mut() {
            kids.sort_unstable();
        }
        table
    }
    /// Every process the kernel lets us see. Blocking, about a millisecond.
    pub fn read() -> Self {
        Self::from_procs(sys::all())
    }
    /// Every pid in the sweep.
    pub fn pids(&self) -> impl Iterator<Item = u32> + '_ {
        self.procs.keys().copied()
    }
    pub fn get(&self, pid: u32) -> Option<&Proc> {
        self.procs.get(&pid)
    }
    pub fn len(&self) -> usize {
        self.procs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.procs.is_empty()
    }
    /// `root` and everything below it that is not in `skip`, root first.
    pub fn subtree(&self, root: u32, skip: &HashSet<u32>) -> Vec<u32> {
        let mut out = Vec::new();
        if !self.procs.contains_key(&root) || skip.contains(&root) {
            return out;
        }
        let mut stack = vec![root];
        let mut seen = HashSet::new();
        while let Some(pid) = stack.pop() {
            if !seen.insert(pid) || skip.contains(&pid) {
                continue;
            }
            out.push(pid);
            if let Some(kids) = self.children.get(&pid) {
                stack.extend(kids.iter().rev().copied());
            }
        }
        out
    }
}

/// A root process the caller owns, with the key its usage is reported under.
#[derive(Clone, Debug)]
pub struct Root<K> {
    pub pid: u32,
    /// The birth time recorded when the process started, if known. A root
    /// whose pid now names a newer process is skipped.
    pub start: Option<(u64, u64)>,
    pub key: K,
}

/// What one key's processes use.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim<K> {
    pub key: K,
    pub memory: u64,
    /// Percent of one core, since the previous sample; may exceed 100.
    pub cpu: f64,
    /// Every process counted, root first, with its own share.
    pub procs: Vec<Counted>,
}

/// One counted process with its own usage.
#[derive(Clone, Debug, PartialEq)]
pub struct Counted {
    pub pid: u32,
    pub start: (u64, u64),
    pub name: String,
    pub memory: u64,
    pub cpu: f64,
}

/// CPU percentages from CPU time between two samples.
#[derive(Debug, Default)]
pub struct CpuClock {
    previous: HashMap<(u32, (u64, u64)), u64>,
    at: Option<Instant>,
}

impl CpuClock {
    fn rate(&self, pid: u32, start: (u64, u64), cpu_ns: u64, elapsed_ns: f64) -> f64 {
        match self.previous.get(&(pid, start)) {
            Some(&before) if elapsed_ns > 0. && cpu_ns >= before => {
                100. * (cpu_ns - before) as f64 / elapsed_ns
            }
            _ => 0.,
        }
    }
}

/// Counts each root's subtree once, in order, then gives the rest of
/// `own`'s subtree to `rest`. Roots that have exited or whose pid was reused
/// are skipped. `read` returns a process's usage, `None` when it is gone.
pub fn attribute<K: Clone>(
    table: &Table,
    roots: &[Root<K>],
    own: Option<(u32, K)>,
    clock: &mut CpuClock,
    now: Instant,
    mut read: impl FnMut(u32) -> Option<Usage>,
) -> Vec<Claim<K>> {
    let elapsed_ns = clock
        .at
        .map(|at| now.saturating_duration_since(at).as_nanos() as f64)
        .unwrap_or(0.);
    let mut claimed: HashSet<u32> = HashSet::new();
    let mut next_previous = HashMap::new();
    let mut count = |pids: Vec<u32>, claimed: &mut HashSet<u32>| -> Vec<Counted> {
        let mut counted = Vec::with_capacity(pids.len());
        for pid in pids {
            claimed.insert(pid);
            let Some(proc) = table.get(pid) else { continue };
            let Some(usage) = read(pid) else { continue };
            let cpu = clock.rate(pid, proc.start, usage.cpu_ns, elapsed_ns);
            next_previous.insert((pid, proc.start), usage.cpu_ns);
            counted.push(Counted {
                pid,
                start: proc.start,
                name: proc.name.clone(),
                memory: usage.memory,
                cpu,
            });
        }
        counted
    };
    let mut claims = Vec::new();
    for root in roots {
        let Some(proc) = table.get(root.pid) else {
            continue;
        };
        if root.start.is_some_and(|start| start != proc.start) {
            continue;
        }
        let pids = table.subtree(root.pid, &claimed);
        if pids.is_empty() {
            continue;
        }
        let procs = count(pids, &mut claimed);
        claims.push(claim(root.key.clone(), procs));
    }
    if let Some((pid, key)) = own {
        let pids = table.subtree(pid, &claimed);
        let procs = count(pids, &mut claimed);
        claims.push(claim(key, procs));
    }
    clock.previous = next_previous;
    clock.at = Some(now);
    claims
}

fn claim<K>(key: K, procs: Vec<Counted>) -> Claim<K> {
    Claim {
        key,
        memory: procs.iter().map(|p| p.memory).sum(),
        cpu: procs.iter().map(|p| p.cpu).sum(),
        procs,
    }
}

/// A process's footprint and CPU time; `None` when it is gone or not ours.
pub fn usage(pid: u32) -> Option<Usage> {
    sys::usage(pid)
}

/// A process's command line, for naming a tool ("cargo build -p app").
/// Blocking; read it only for the few processes shown by name.
pub fn command_line(pid: u32) -> Option<String> {
    sys::command_line(pid)
}

/// The Mac's memory: physical RAM and what is in use, counted as Activity
/// Monitor's "Memory Used" (app memory, wired and compressed).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Host {
    pub total: u64,
    pub used: u64,
}

impl Host {
    pub fn free(&self) -> u64 {
        self.total.saturating_sub(self.used)
    }
}

pub fn host() -> Host {
    sys::host()
}

/// The kernel's memory pressure, which the footer's dot shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pressure {
    #[default]
    Normal,
    Warning,
    Critical,
}

impl Pressure {
    /// `kern.memorystatus_vm_pressure_level`: 1 normal, 2 warning, 4 critical.
    pub fn from_level(level: Option<u32>) -> Self {
        match level {
            Some(4..) => Self::Critical,
            Some(2..=3) => Self::Warning,
            _ => Self::Normal,
        }
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::{Host, Proc, Usage};
    use std::sync::OnceLock;

    pub(super) fn all() -> Vec<Proc> {
        // SAFETY: a null buffer asks for the count only.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        let capacity = usize::try_from(count).unwrap_or(0) + 64;
        let mut pids = vec![0 as libc::pid_t; capacity];
        // SAFETY: the buffer holds `capacity` pids and its byte size is passed.
        let filled = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (capacity * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
            )
        };
        let filled = usize::try_from(filled).unwrap_or(0).min(capacity);
        pids[..filled]
            .iter()
            .filter(|&&pid| pid > 0)
            .filter_map(|&pid| bsd(pid))
            .collect()
    }

    fn bsd(pid: libc::pid_t) -> Option<Proc> {
        // SAFETY: a zeroed plain-data struct, filled by the kernel when the
        // returned size matches.
        let info = unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of_val(&info) as libc::c_int;
            if libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            ) != size
            {
                return None;
            }
            info
        };
        // `p_name` keeps 32 bytes where `p_comm` keeps 16, so a helper reads
        // "SOCode Helper (Renderer)", not "SOCode Helper (R".
        let text = |raw: &[libc::c_char]| -> Vec<u8> {
            let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
            raw[..len].iter().map(|&c| c as u8).collect()
        };
        let long = text(&info.pbi_name);
        let name = if long.is_empty() {
            text(&info.pbi_comm)
        } else {
            long
        };
        Some(Proc {
            pid: pid as u32,
            parent: info.pbi_ppid,
            start: (info.pbi_start_tvsec, info.pbi_start_tvusec),
            name: String::from_utf8_lossy(&name).into_owned(),
        })
    }

    pub(super) fn usage(pid: u32) -> Option<Usage> {
        // SAFETY: a zeroed plain-data struct; the V2 flavor fills exactly a
        // `rusage_info_v2`.
        let info = unsafe {
            let mut info: libc::rusage_info_v2 = std::mem::zeroed();
            if libc::proc_pid_rusage(
                pid as libc::c_int,
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast::<libc::rusage_info_t>(),
            ) != 0
            {
                return None;
            }
            info
        };
        Some(Usage {
            memory: info.ri_phys_footprint,
            cpu_ns: to_ns(info.ri_user_time.saturating_add(info.ri_system_time)),
        })
    }

    /// CPU times are Mach absolute time units, not nanoseconds (about
    /// 41.7 ns a tick on Apple Silicon).
    fn to_ns(ticks: u64) -> u64 {
        static TIMEBASE: OnceLock<(u32, u32)> = OnceLock::new();
        let &(numer, denom) = TIMEBASE.get_or_init(|| {
            // SAFETY: fills a plain two-field struct.
            #[allow(deprecated)]
            unsafe {
                let mut info: libc::mach_timebase_info = std::mem::zeroed();
                if libc::mach_timebase_info(&mut info) != 0 || info.denom == 0 {
                    return (1, 1);
                }
                (info.numer, info.denom)
            }
        });
        u64::try_from(u128::from(ticks) * u128::from(numer) / u128::from(denom)).unwrap_or(u64::MAX)
    }

    pub(super) fn command_line(pid: u32) -> Option<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut size: libc::size_t = 0;
        // SAFETY: a null buffer asks for the size.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || size < 4
        {
            return None;
        }
        let mut buffer = vec![0u8; size];
        // SAFETY: the buffer is `size` bytes long.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        super::parse_procargs(&buffer[..size.min(buffer.len())])
    }

    pub(super) fn host() -> Host {
        let total = {
            let mut total: u64 = 0;
            let mut length = std::mem::size_of_val(&total);
            // SAFETY: `hw.memsize` is a u64.
            let ok = unsafe {
                libc::sysctlbyname(
                    c"hw.memsize".as_ptr(),
                    (&mut total as *mut u64).cast(),
                    &mut length,
                    std::ptr::null_mut(),
                    0,
                )
            } == 0;
            if ok {
                total
            } else {
                0
            }
        };
        // SAFETY: a zeroed plain-data struct and its count in words.
        #[allow(deprecated)]
        let used = unsafe {
            let mut stats: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            if libc::host_statistics64(
                libc::mach_host_self(),
                libc::HOST_VM_INFO64,
                (&mut stats as *mut libc::vm_statistics64).cast(),
                &mut count,
            ) != 0
            {
                return Host { total, used: 0 };
            }
            let page = libc::sysconf(libc::_SC_PAGESIZE).max(0) as u64;
            let app = u64::from(stats.internal_page_count)
                .saturating_sub(u64::from(stats.purgeable_count));
            (app + u64::from(stats.wire_count) + u64::from(stats.compressor_page_count)) * page
        };
        Host {
            total,
            used: used.min(total),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    use super::{Host, Proc, Usage};
    pub(super) fn all() -> Vec<Proc> {
        Vec::new()
    }
    pub(super) fn usage(_pid: u32) -> Option<Usage> {
        None
    }
    pub(super) fn command_line(_pid: u32) -> Option<String> {
        None
    }
    pub(super) fn host() -> Host {
        Host::default()
    }
}

/// `KERN_PROCARGS2`: argc, the executable path, padding, then argc
/// NUL-separated arguments (and the environment after them).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_procargs(buffer: &[u8]) -> Option<String> {
    let argc = u32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?) as usize;
    let mut rest = &buffer[4..];
    // The executable path, then NULs up to the first argument.
    let path_end = rest.iter().position(|&b| b == 0)?;
    rest = &rest[path_end..];
    let first = rest.iter().position(|&b| b != 0)?;
    rest = &rest[first..];
    let args: Vec<String> = rest
        .split(|&b| b == 0)
        .take(argc)
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    (!args.is_empty()).then(|| args.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: u32) -> Proc {
        Proc {
            pid,
            parent,
            start: (pid as u64, 0),
            name: format!("p{pid}"),
        }
    }

    fn table() -> Table {
        // 1 launchd; 100 SOCode; 110 an agent with a tool 111 and its child
        // 112; 120 a shell; 130 a helper; 200 an unrelated app.
        Table::from_procs([
            proc(1, 0),
            proc(100, 1),
            proc(110, 100),
            proc(111, 110),
            proc(112, 111),
            proc(120, 100),
            proc(130, 100),
            proc(200, 1),
        ])
    }

    fn read(pid: u32) -> Option<Usage> {
        Some(Usage {
            memory: pid as u64,
            cpu_ns: 0,
        })
    }

    #[test]
    fn each_process_is_counted_once_and_the_app_keeps_the_rest() {
        let table = table();
        let roots = [
            Root {
                pid: 110,
                start: None,
                key: "agent",
            },
            // Overlaps the agent's tree: what the agent claimed stays its.
            Root {
                pid: 111,
                start: None,
                key: "tool",
            },
            Root {
                pid: 120,
                start: None,
                key: "shell",
            },
        ];
        let mut clock = CpuClock::default();
        let claims = attribute(
            &table,
            &roots,
            Some((100, "app")),
            &mut clock,
            Instant::now(),
            read,
        );
        let by_key: HashMap<_, _> = claims.iter().map(|c| (c.key, c.memory)).collect();
        assert_eq!(by_key["agent"], 110 + 111 + 112);
        assert!(!by_key.contains_key("tool"));
        assert_eq!(by_key["shell"], 120);
        assert_eq!(by_key["app"], 100 + 130);
        let all: Vec<u32> = claims
            .iter()
            .flat_map(|c| c.procs.iter().map(|p| p.pid))
            .collect();
        assert!(!all.contains(&200), "an unrelated app is never counted");
        assert_eq!(all.len(), HashSet::<u32>::from_iter(all.clone()).len());
    }

    #[test]
    fn a_reused_pid_is_not_counted_as_its_old_owner() {
        let table = table();
        let roots = [Root {
            pid: 120,
            start: Some((999, 0)),
            key: "old shell",
        }];
        let claims = attribute(
            &table,
            &roots,
            None,
            &mut CpuClock::default(),
            Instant::now(),
            read,
        );
        assert!(claims.is_empty());
    }

    #[test]
    fn cpu_is_the_share_of_one_core_since_the_last_sample() {
        let table = Table::from_procs([proc(1, 0), proc(10, 1)]);
        let roots = [Root {
            pid: 10,
            start: None,
            key: (),
        }];
        let mut clock = CpuClock::default();
        let start = Instant::now();
        let at = |cpu_ns| move |_| Some(Usage { memory: 1, cpu_ns });
        let first = attribute(&table, &roots, None, &mut clock, start, at(1_000_000_000));
        assert_eq!(first[0].cpu, 0., "nothing to compare with yet");
        let later = start + std::time::Duration::from_secs(2);
        let second = attribute(&table, &roots, None, &mut clock, later, at(4_000_000_000));
        assert!((second[0].cpu - 150.).abs() < 0.01, "{}", second[0].cpu);
    }

    #[test]
    fn procargs_give_the_arguments_without_the_path() {
        let mut buffer = 3u32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/usr/bin/cargo\0\0\0cargo\0build\0-p\0PATH=/bin\0");
        assert_eq!(parse_procargs(&buffer).as_deref(), Some("cargo build -p"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_live_table_holds_this_process_with_its_footprint() {
        let table = Table::read();
        let me = std::process::id();
        let proc = table.get(me).expect("this test process is listed");
        assert!(proc.parent > 0);
        let usage = usage(me).expect("our own usage is readable");
        assert!(usage.memory > 0);
        let host = host();
        assert!(host.total > 0 && host.used > 0 && host.used <= host.total);
        assert!(command_line(me).is_some());
    }
}
