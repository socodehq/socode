//! Tells the app that a worktree was created or removed, by anyone (the
//! user, an agent's bridge, a plugin): [`create::create`](super::create::create)
//! and [`remove::remove`](super::remove::remove) announce here, on the thread
//! that did the work. The app listens once at startup and turns each change
//! into the plugin events `worktree.created` / `worktree.removed` on its main
//! thread; it says whether any plugin wants them ([`set_wanted`]), so with
//! none nothing is built or sent.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// One finished creation or removal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Created {
        /// The repository's main checkout.
        project: PathBuf,
        path: PathBuf,
        branch: String,
    },
    Removed {
        project: PathBuf,
        path: PathBuf,
        /// `None` for a detached checkout.
        branch: Option<String>,
    },
}

type Listener = Arc<dyn Fn(Change) + Send + Sync>;

/// A listener and whether it wants changes now.
struct Notifier {
    listener: RwLock<Option<Listener>>,
    wanted: AtomicBool,
}

impl Notifier {
    const fn new() -> Self {
        Self {
            listener: RwLock::new(None),
            wanted: AtomicBool::new(false),
        }
    }

    fn listen(&self, listener: Listener) {
        if let Ok(mut slot) = self.listener.write() {
            *slot = Some(listener);
        }
    }

    fn set_wanted(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::Relaxed);
    }

    /// Calls the listener with `make()`'s change, only when one is set and
    /// wants it: `make` runs only then.
    fn announce(&self, make: impl FnOnce() -> Change) {
        if !self.wanted.load(Ordering::Relaxed) {
            return;
        }
        // Cloned out so a slow listener never holds the lock.
        let listener = self.listener.read().ok().and_then(|l| l.clone());
        if let Some(listener) = listener {
            listener(make());
        }
    }
}

static NOTIFIER: Notifier = Notifier::new();

/// The app's ear for [`Change`]s. Set at startup; called from whichever
/// thread created or removed the worktree, so it should only hand the
/// change on (to a channel).
pub fn listen(listener: impl Fn(Change) + Send + Sync + 'static) {
    NOTIFIER.listen(Arc::new(listener));
}

/// Whether anyone wants changes now (a plugin subscribes to
/// `worktree.created` or `worktree.removed`). Off by default.
pub fn set_wanted(wanted: bool) {
    NOTIFIER.set_wanted(wanted);
}

pub(crate) fn created(project: &Path, path: &Path, branch: &str) {
    NOTIFIER.announce(|| Change::Created {
        project: project.to_path_buf(),
        path: path.to_path_buf(),
        branch: branch.to_owned(),
    });
}

pub(crate) fn removed(project: &Path, path: &Path, branch: &str) {
    NOTIFIER.announce(|| Change::Removed {
        project: project.to_path_buf(),
        path: path.to_path_buf(),
        branch: Some(branch.trim())
            .filter(|b| !b.is_empty())
            .map(str::to_owned),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn changes_reach_the_listener_only_while_wanted() {
        let notifier = Notifier::new();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let change = || Change::Removed {
            project: "/p".into(),
            path: "/w".into(),
            branch: None,
        };

        // No listener yet: nothing is built.
        notifier.set_wanted(true);
        notifier.announce(|| unreachable!("no listener"));

        let sink = heard.clone();
        notifier.listen(Arc::new(move |c| sink.lock().unwrap().push(c)));
        notifier.set_wanted(false);
        notifier.announce(|| unreachable!("not wanted"));
        assert!(heard.lock().unwrap().is_empty());

        notifier.set_wanted(true);
        notifier.announce(change);
        assert_eq!(*heard.lock().unwrap(), vec![change()]);
    }
}
