//! L9: which devices' streams are paused because no tab draws them.
//!
//! A tab says which device it draws (or that it draws none: parked by B9,
//! switched away, closed); an agent's screenshot holds a stream for its
//! duration. A device pauses when its last viewer and hold go, and resumes
//! when one comes back. A device nobody has drawn yet (an agent's attach in
//! the background) is not paused: only a transition to zero (a tab or a
//! screenshot letting go) pauses.

use crate::contract::DeviceId;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A change to apply to a backend: `(device, paused)`.
pub type PauseChange = (DeviceId, bool);

#[derive(Debug, Default)]
pub struct StreamWatch {
    /// The device each worktree's tab draws now.
    viewers: HashMap<PathBuf, DeviceId>,
    /// Screenshots in flight per device.
    holds: HashMap<DeviceId, u32>,
    paused: HashSet<DeviceId>,
}

impl StreamWatch {
    fn watchers(&self, device: &DeviceId) -> usize {
        self.viewers.values().filter(|d| *d == device).count()
            + self.holds.get(device).copied().unwrap_or(0) as usize
    }

    fn settle(&mut self, device: &DeviceId, out: &mut Vec<PauseChange>) {
        let watched = self.watchers(device) > 0;
        if watched && self.paused.remove(device) {
            out.push((device.clone(), false));
        } else if !watched && self.paused.insert(device.clone()) {
            out.push((device.clone(), true));
        }
    }

    /// The tab of `worktree` draws `device` now (`None`: nothing).
    pub fn set_viewer(&mut self, worktree: &Path, device: Option<&DeviceId>) -> Vec<PauseChange> {
        let before = match device {
            Some(device) => self.viewers.insert(worktree.to_path_buf(), device.clone()),
            None => self.viewers.remove(worktree),
        };
        let mut out = Vec::new();
        if let Some(before) = before.filter(|b| Some(b) != device) {
            self.settle(&before, &mut out);
        }
        if let Some(device) = device {
            if self.paused.contains(device) {
                self.settle(device, &mut out);
            }
        }
        out
    }

    /// A reader that needs live frames (an agent's screenshot).
    pub fn hold(&mut self, device: &DeviceId) -> Vec<PauseChange> {
        *self.holds.entry(device.clone()).or_default() += 1;
        let mut out = Vec::new();
        if self.paused.contains(device) {
            self.settle(device, &mut out);
        }
        out
    }

    pub fn release(&mut self, device: &DeviceId) -> Vec<PauseChange> {
        let mut out = Vec::new();
        let Some(count) = self.holds.get_mut(device) else {
            return out;
        };
        *count -= 1;
        if *count == 0 {
            self.holds.remove(device);
            self.settle(device, &mut out);
        }
        out
    }

    /// A new session starts streaming: it is not paused.
    pub fn session_started(&mut self, device: &DeviceId) {
        self.paused.remove(device);
    }

    pub fn is_paused(&self, device: &DeviceId) -> bool {
        self.paused.contains(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> DeviceId {
        DeviceId::new(s)
    }

    #[test]
    fn last_viewer_pauses_and_a_new_one_resumes() {
        let mut w = StreamWatch::default();
        let (a, b) = (Path::new("/a"), Path::new("/b"));
        assert!(w.set_viewer(a, Some(&id("d"))).is_empty());
        assert!(w.set_viewer(b, Some(&id("d"))).is_empty());
        // Drawing the same device again changes nothing.
        assert!(w.set_viewer(a, Some(&id("d"))).is_empty());
        assert!(w.set_viewer(a, None).is_empty());
        assert_eq!(w.set_viewer(b, None), vec![(id("d"), true)]);
        assert!(w.is_paused(&id("d")));
        assert!(w.set_viewer(b, None).is_empty());
        assert_eq!(w.set_viewer(a, Some(&id("d"))), vec![(id("d"), false)]);
        assert!(!w.is_paused(&id("d")));
    }

    #[test]
    fn switching_devices_pauses_the_old_one() {
        let mut w = StreamWatch::default();
        let a = Path::new("/a");
        w.set_viewer(a, Some(&id("ios")));
        assert_eq!(
            w.set_viewer(a, Some(&id("android"))),
            vec![(id("ios"), true)]
        );
        assert_eq!(
            w.set_viewer(a, Some(&id("ios"))),
            vec![(id("android"), true), (id("ios"), false)]
        );
    }

    #[test]
    fn holds_resume_a_paused_stream_until_released() {
        let mut w = StreamWatch::default();
        let a = Path::new("/a");
        // Never drawn: an agent's background device is not paused until
        // its first screenshot ends.
        assert!(w.hold(&id("d")).is_empty());
        assert_eq!(w.release(&id("d")), vec![(id("d"), true)]);
        w.set_viewer(a, Some(&id("e")));
        w.set_viewer(a, None);
        assert!(w.is_paused(&id("e")));
        assert_eq!(w.hold(&id("e")), vec![(id("e"), false)]);
        assert!(w.hold(&id("e")).is_empty());
        assert!(w.release(&id("e")).is_empty());
        assert_eq!(w.release(&id("e")), vec![(id("e"), true)]);
        // A release without a hold is ignored.
        assert!(w.release(&id("e")).is_empty());
        // A held stream stays live when its tab goes.
        w.set_viewer(a, Some(&id("e")));
        w.hold(&id("e"));
        assert!(w.set_viewer(a, None).is_empty());
        assert_eq!(w.release(&id("e")), vec![(id("e"), true)]);
        w.session_started(&id("e"));
        assert!(!w.is_paused(&id("e")));
    }
}
