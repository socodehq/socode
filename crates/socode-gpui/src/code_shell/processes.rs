//! Child processes the code features start: language servers, debug adapters
//! and runs. Registered here they are listed in the footer's Memory panel
//! (`memory_panel`) with their memory, and can be stopped from there. The registry is process-wide and may be used from any thread.
use socode_core::resources;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProcessKind {
    Run,
    LanguageServer,
    DebugAdapter,
}
type Stop = Arc<dyn Fn() + Send + Sync>;

struct Owned {
    pid: u32,
    /// The process's birth time, so a reused pid is never listed or signalled.
    identity: String,
    label: String,
    kind: ProcessKind,
    stop: Option<Stop>,
}

static OWNED: Mutex<Vec<Owned>> = Mutex::new(Vec::new());

fn owned() -> std::sync::MutexGuard<'static, Vec<Owned>> {
    OWNED.lock().unwrap_or_else(|error| error.into_inner())
}

fn identity(pid: u32) -> String {
    resources::identity(pid).unwrap_or_else(|| format!("code:{pid}"))
}

fn alive(process: &Owned) -> bool {
    #[cfg(unix)]
    let running = unsafe { libc::kill(process.pid as i32, 0) } == 0;
    #[cfg(not(unix))]
    let running = true;
    running && identity(process.pid) == process.identity
}

/// Keeps a process listed for as long as it is held; dropping it takes the
/// process off the list (it does not stop it).
#[must_use = "the process is listed only while this is held"]
pub(crate) struct Registration(u32);
impl Drop for Registration {
    fn drop(&mut self) {
        unregister(self.0);
    }
}

/// Lists `pid` as running work under `kind`, named `label`. Stopping it from
/// the list terminates it, then kills it if it is still there two seconds on.
pub(crate) fn register(pid: u32, label: impl Into<String>, kind: ProcessKind) -> Registration {
    add(pid, label.into(), kind, None)
}

/// As `register`, with the feature's own way to stop the process (a server's
/// shutdown request, a debug session's disconnect). `stop` is called on a
/// background thread; the process is still killed if it outlives it.
pub(crate) fn register_with_stop(
    pid: u32,
    label: impl Into<String>,
    kind: ProcessKind,
    stop: impl Fn() + Send + Sync + 'static,
) -> Registration {
    add(pid, label.into(), kind, Some(Arc::new(stop)))
}

fn add(pid: u32, label: String, kind: ProcessKind, stop: Option<Stop>) -> Registration {
    let mut owned = owned();
    owned.retain(|process| process.pid != pid);
    owned.push(Owned {
        pid,
        identity: identity(pid),
        label,
        kind,
        stop,
    });
    Registration(pid)
}

pub(crate) fn unregister(pid: u32) {
    owned().retain(|process| process.pid != pid);
}

/// Opens the Memory panel, where these processes are listed with their
/// memory and a Stop each.
pub(crate) fn show_list(window: &mut gpui::Window, cx: &mut gpui::App) {
    super::with_shell(window, cx, |shell, window, cx| {
        shell.open_running_work(window, cx)
    });
}

/// One registered process, as the Memory panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) pid: u32,
    pub(crate) identity: String,
    pub(crate) label: String,
    pub(crate) kind: ProcessKind,
}

/// The registered processes that are still running. Cheap: it reads only
/// their own birth times, not the process table.
pub(crate) fn listed() -> Vec<Listed> {
    let mut owned = owned();
    owned.retain(alive);
    owned
        .iter()
        .map(|process| Listed {
            pid: process.pid,
            identity: process.identity.clone(),
            label: process.label.clone(),
            kind: process.kind,
        })
        .collect()
}

/// Whether `pid` is one of the registered processes.
pub(crate) fn owns(pid: u32) -> bool {
    owned().iter().any(|process| process.pid == pid)
}

/// Stops a listed process: the feature's own stop if it gave one, else a
/// terminate signal to it and the group it leads; either way it is killed if
/// it is still running two seconds later. `identity` is the row's, so a
/// process that has since exited is not mistaken for a newer one.
pub(crate) fn stop(pid: u32, identity: &str) -> Result<(), String> {
    let stop = {
        let owned = owned();
        let process = (owned.iter())
            .find(|process| process.pid == pid && process.identity == identity)
            .ok_or("This process has exited or changed; refresh the list")?;
        if !alive(process) {
            return Err("This process has exited or changed; refresh the list".into());
        }
        process.stop.clone()
    };
    match stop {
        Some(stop) => stop(),
        None => signal(pid, false),
    }
    let stamp = identity.to_owned();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        if self::identity(pid) == stamp {
            signal(pid, true);
        }
    });
    Ok(())
}

#[cfg(unix)]
fn signal(pid: u32, kill: bool) {
    let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
    unsafe {
        // A run leads its own group; a server started on pipes does not, and
        // signalling its group would reach the app itself.
        if libc::getpgid(pid as i32) == pid as i32 {
            libc::kill(-(pid as i32), signal);
        }
        libc::kill(pid as i32, signal);
    }
}
#[cfg(not(unix))]
fn signal(_pid: u32, _kill: bool) {}
