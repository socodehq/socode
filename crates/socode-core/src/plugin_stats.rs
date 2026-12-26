//! What each plugin's program has done since SOCode started, for the plugin
//! monitor (docs/native/plugins/marketplace.md §11.2) and the notice about a
//! plugin that slows SOCode down (§11.3). Kept in memory; never sent
//! anywhere.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Answers the average and the 95th percentile are taken from.
const RECENT: usize = 256;
/// How long a stop on its own is counted.
const CRASHES_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// Missed hook deadlines within [`MISSED_WITHIN`] that call for a notice.
const MISSED_LIMIT: usize = 5;
const MISSED_WITHIN: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
struct Record {
    start: Option<Duration>,
    calls: u64,
    recent: VecDeque<Duration>,
    slowest: Option<(Duration, String)>,
    missed: u64,
    missed_at: VecDeque<Instant>,
    crashes: VecDeque<Instant>,
    limited: u64,
}

/// One plugin's numbers, as the monitor shows them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// From starting its program to its `ready`, the last time.
    pub start: Option<Duration>,
    /// Requests it answered or let time out.
    pub calls: u64,
    /// Over the last 256 calls.
    pub average: Option<Duration>,
    pub p95: Option<Duration>,
    pub slowest: Option<(Duration, String)>,
    pub missed_deadlines: u64,
    /// Times it stopped on its own in the last 24 hours.
    pub crashes: usize,
    /// Messages refused or dropped for sending too many.
    pub limited: u64,
}

static RECORDS: LazyLock<Mutex<HashMap<String, Record>>> = LazyLock::new(Default::default);

fn records() -> MutexGuard<'static, HashMap<String, Record>> {
    RECORDS.lock().unwrap_or_else(|e| e.into_inner())
}

fn with(key: &str, change: impl FnOnce(&mut Record)) {
    let mut records = records();
    match records.get_mut(key) {
        Some(record) => change(record),
        None => change(records.entry(key.to_owned()).or_default()),
    }
}

pub(crate) fn started(key: &str, took: Duration) {
    with(key, |r| r.start = Some(took));
}

/// The plugin answered `what` (or did not, for `took`).
pub(crate) fn answered(key: &str, what: &str, took: Duration) {
    with(key, |r| {
        r.calls += 1;
        if r.recent.len() == RECENT {
            r.recent.pop_front();
        }
        r.recent.push_back(took);
        if r.slowest.as_ref().is_none_or(|(most, _)| took > *most) {
            r.slowest = Some((took, what.to_owned()));
        }
    });
}

pub(crate) fn limited(key: &str) {
    with(key, |r| r.limited += 1);
}

pub(crate) fn missed_deadline(key: &str, now: Instant) {
    with(key, |r| {
        r.missed += 1;
        if r.missed_at.len() == MISSED_LIMIT {
            r.missed_at.pop_front();
        }
        r.missed_at.push_back(now);
    });
}

/// Its program stopped without being asked to.
pub fn crashed(key: &str, now: Instant) {
    with(key, |r| {
        r.crashes.push_back(now);
        forget_old(&mut r.crashes, now);
    });
}

fn forget_old(crashes: &mut VecDeque<Instant>, now: Instant) {
    crashes.retain(|at| now.saturating_duration_since(*at) < CRASHES_FOR);
}

/// Whether `key` missed so many hook deadlines lately that the user should
/// hear of it. The count starts again after a yes.
pub fn holds_things_up(key: &str, now: Instant) -> bool {
    let mut records = records();
    let Some(record) = records.get_mut(key) else {
        return false;
    };
    let over = record.missed_at.len() == MISSED_LIMIT
        && (record.missed_at.front())
            .is_some_and(|at| now.saturating_duration_since(*at) < MISSED_WITHIN);
    if over {
        record.missed_at.clear();
    }
    over
}

pub fn of(key: &str, now: Instant) -> Stats {
    let mut records = records();
    let Some(record) = records.get_mut(key) else {
        return Stats::default();
    };
    forget_old(&mut record.crashes, now);
    let mut recent: Vec<Duration> = record.recent.iter().copied().collect();
    recent.sort_unstable();
    Stats {
        start: record.start,
        calls: record.calls,
        average: (!recent.is_empty())
            .then(|| recent.iter().sum::<Duration>() / recent.len() as u32),
        p95: (recent.len() * 95)
            .div_ceil(100)
            .checked_sub(1)
            .map(|ix| recent[ix]),
        slowest: record.slowest.clone(),
        missed_deadlines: record.missed,
        crashes: record.crashes.len(),
        limited: record.limited,
    }
}

/// Bytes the files under `path` take on disk. Links are not followed.
/// Blocks: call it off the main thread.
pub fn disk_use(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        #[cfg(unix)]
        return std::os::unix::fs::MetadataExt::blocks(&meta) * 512;
        #[cfg(not(unix))]
        return meta.len();
    }
    std::fs::read_dir(path).map_or(0, |entries| {
        entries.flatten().map(|e| disk_use(&e.path())).sum()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn answers_are_summed_up() {
        let (key, now) = ("stats.answers", Instant::now());
        assert_eq!(of(key, now), Stats::default());
        for n in 1..=100 {
            answered(
                key,
                if n == 100 {
                    "hook.run"
                } else {
                    "event.deliver"
                },
                MS * n,
            );
        }
        let stats = of(key, now);
        assert_eq!(stats.calls, 100);
        assert_eq!(stats.average, Some(MS * 5050 / 100));
        assert_eq!(stats.p95, Some(MS * 95));
        assert_eq!(stats.slowest, Some((MS * 100, "hook.run".into())));
        // Old answers leave the average, not the slowest.
        for _ in 0..RECENT {
            answered(key, "event.deliver", MS);
        }
        let stats = of(key, now);
        assert_eq!((stats.calls, stats.average), (356, Some(MS)));
        assert_eq!(stats.slowest.unwrap().0, MS * 100);
    }

    #[test]
    fn five_missed_deadlines_in_ten_minutes_are_told_once() {
        let (key, start) = ("stats.missed", Instant::now());
        let minute = Duration::from_secs(60);
        for n in 0..5 {
            missed_deadline(key, start + minute * 3 * n);
        }
        assert!(!holds_things_up(key, start + minute * 12), "spread out");
        for _ in 0..5 {
            missed_deadline(key, start + minute * 13);
        }
        assert!(holds_things_up(key, start + minute * 13));
        assert!(!holds_things_up(key, start + minute * 13));
        assert_eq!(of(key, start).missed_deadlines, 10);
    }

    #[test]
    fn crashes_are_counted_for_a_day() {
        let (key, start) = ("stats.crashes", Instant::now());
        crashed(key, start);
        crashed(key, start + CRASHES_FOR / 2);
        assert_eq!(of(key, start + CRASHES_FOR / 2).crashes, 2);
        assert_eq!(of(key, start + CRASHES_FOR).crashes, 1);
    }

    #[test]
    fn disk_use_adds_up_a_folder_and_follows_no_link() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("big"), vec![1; 512 * 1024]).unwrap();
        std::fs::create_dir(dir.path().join("in")).unwrap();
        std::fs::write(dir.path().join("in/file"), vec![1; 64 * 1024]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(other.path(), dir.path().join("link")).unwrap();
        let used = disk_use(dir.path());
        assert!((64 * 1024..256 * 1024).contains(&used), "{used}");
        assert_eq!(disk_use(&dir.path().join("missing")), 0);
    }
}
