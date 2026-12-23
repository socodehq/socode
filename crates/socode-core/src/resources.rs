//! The system's CPU load and memory pressure, and the birth stamp that
//! names a process for its whole life. What SOCode's own processes use is
//! measured by `memory`.

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mach_host_self() -> u32;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub cpu_percent: Option<f64>,
    pub memory_pressure: Option<u32>,
}

/// Kernel process birth time prevents PID reuse from authorizing a stop.
#[cfg(target_os = "macos")]
pub fn identity(pid: u32) -> Option<String> {
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of_val(&info) as i32;
        if libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut _ as *mut _,
            size,
        ) != size
        {
            return None;
        }
        Some(format!(
            "{}:{}:{}",
            pid, info.pbi_start_tvsec, info.pbi_start_tvusec
        ))
    }
}
#[cfg(not(target_os = "macos"))]
pub fn identity(_pid: u32) -> Option<String> {
    None
}

/// System CPU since the previous call, and the kernel's memory pressure level.
pub fn usage() -> Usage {
    #[cfg(target_os = "macos")]
    unsafe {
        use std::sync::{Mutex, OnceLock};
        static CPU: Mutex<Option<[u32; 4]>> = Mutex::new(None);
        static HOST: OnceLock<u32> = OnceLock::new();
        let host = *HOST.get_or_init(|| mach_host_self());
        let mut ticks = [0u32; 4];
        let mut count = 4;
        let mut cpu_percent = None;
        if libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr() as *mut i32,
            &mut count,
        ) == 0
        {
            let mut previous = CPU.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(before) = *previous {
                let delta: Vec<u64> = ticks
                    .iter()
                    .zip(before)
                    .map(|(now, old)| now.wrapping_sub(old) as u64)
                    .collect();
                let total: u64 = delta.iter().sum();
                if total > 0 {
                    cpu_percent = Some(100.0 * (total - delta[2]) as f64 / total as f64);
                }
            }
            *previous = Some(ticks);
        }
        let mut pressure: u32 = 0;
        let mut length = std::mem::size_of_val(&pressure);
        let ok = libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            &mut pressure as *mut _ as *mut _,
            &mut length,
            std::ptr::null_mut(),
            0,
        ) == 0;
        Usage {
            cpu_percent,
            memory_pressure: ok.then_some(pressure),
        }
    }
    #[cfg(not(target_os = "macos"))]
    Usage::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process;
    use std::process::Command;

    #[cfg(unix)]
    #[test]
    fn owned_children_are_listed_under_their_session() {
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let registration = process::owned_by(42, || process::register(child.id()));
        let agents = process::agents();
        let mine = agents.iter().find(|a| a.pid == child.id()).unwrap();
        assert_eq!(mine.session, 42);
        assert_eq!(mine.identity, identity(child.id()));
        drop(registration);
        assert!(process::agents().iter().all(|a| a.pid != child.id()));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn usage_reads_the_memory_pressure_level() {
        let usage = usage();
        #[cfg(target_os = "macos")]
        assert!(usage.memory_pressure.is_some());
        let _ = usage;
    }
}
