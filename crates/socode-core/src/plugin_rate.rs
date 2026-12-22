//! A plugin worker's message budget (docs/native/plugins/protocol.md §9):
//! how many frames and bytes it sent over the last 10 s, whether it has
//! stayed over that budget long enough to be stopped, and how many of its
//! calls to the host run at once. The worker's reader consults it for every
//! frame, so recording one is O(1) and allocates nothing; the clock is
//! passed in so tests can drive it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Length of the sliding window, in one-second buckets.
pub const WINDOW_SECONDS: u64 = 10;
/// Frames a worker may send per window: 500 a second sustained.
pub const WINDOW_MESSAGES: u64 = 500 * WINDOW_SECONDS;
/// Bytes a worker may send per window: 2 MiB a second sustained.
pub const WINDOW_BYTES: u64 = 2 * 1024 * 1024 * WINDOW_SECONDS;
/// Seconds over budget, within [`ABUSE_SPAN_SECONDS`], that stop a worker.
pub const ABUSE_SECONDS: usize = 30;
/// The span [`ABUSE_SECONDS`] are counted in.
pub const ABUSE_SPAN_SECONDS: u64 = 60;
/// Worker → host calls that may run at once per worker.
pub const MAX_CALLS: usize = 64;
/// `retryAfterMs` for a call refused because [`MAX_CALLS`] are running.
pub const CALLS_RETRY_MS: u64 = 100;

/// Frames and bytes sent in one second.
#[derive(Clone, Copy, Default)]
struct Bucket {
    second: u64,
    messages: u64,
    bytes: u64,
}

/// Where a worker stands after a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    Within,
    /// Over budget; the window has room again after `retry_after_ms`.
    Over {
        retry_after_ms: u64,
    },
    /// Over budget for [`ABUSE_SECONDS`] of the last minute: stop it.
    Abusive,
}

/// One worker's sliding-window meter.
pub struct Meter {
    origin: Instant,
    buckets: [Bucket; WINDOW_SECONDS as usize],
    /// Seconds spent over budget, as second + 1 (0: none), by second
    /// modulo [`ABUSE_SPAN_SECONDS`].
    over: [u64; ABUSE_SPAN_SECONDS as usize],
    /// Events and logs dropped since the last note in the worker's log.
    dropped: u64,
    /// When that note was written.
    noted: Option<u64>,
}

impl Meter {
    pub fn new(now: Instant) -> Self {
        Meter {
            origin: now,
            buckets: [Bucket::default(); WINDOW_SECONDS as usize],
            over: [0; ABUSE_SPAN_SECONDS as usize],
            dropped: 0,
            noted: None,
        }
    }

    fn second(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.origin).as_secs()
    }

    /// Frames and bytes in the window ending at `second`.
    fn totals(&self, second: u64) -> (u64, u64) {
        self.buckets
            .iter()
            .filter(|b| b.second <= second && b.second + WINDOW_SECONDS > second)
            .fold((0, 0), |(m, b), bucket| {
                (m + bucket.messages, b + bucket.bytes)
            })
    }

    /// Counts a frame of `bytes` the worker sent at `now`.
    pub fn record(&mut self, now: Instant, bytes: usize) -> Load {
        let second = self.second(now);
        let bucket = &mut self.buckets[(second % WINDOW_SECONDS) as usize];
        if bucket.second != second {
            *bucket = Bucket {
                second,
                ..Bucket::default()
            };
        }
        bucket.messages += 1;
        bucket.bytes += bytes as u64;
        let (messages, total_bytes) = self.totals(second);
        if messages <= WINDOW_MESSAGES && total_bytes <= WINDOW_BYTES {
            return Load::Within;
        }
        self.over[(second % ABUSE_SPAN_SECONDS) as usize] = second + 1;
        let spent = self
            .over
            .iter()
            .filter(|&&s| s != 0 && s - 1 <= second && s - 1 + ABUSE_SPAN_SECONDS > second)
            .count();
        if spent >= ABUSE_SECONDS {
            return Load::Abusive;
        }
        Load::Over {
            retry_after_ms: self.retry_after_ms(now, second),
        }
    }

    /// Time until enough of the window's oldest seconds expire to leave room
    /// for one more frame.
    fn retry_after_ms(&self, now: Instant, second: u64) -> u64 {
        let (mut messages, mut bytes) = self.totals(second);
        for s in (second + 1).saturating_sub(WINDOW_SECONDS)..=second {
            let bucket = self.buckets[(s % WINDOW_SECONDS) as usize];
            if bucket.second == s {
                messages -= bucket.messages;
                bytes -= bucket.bytes;
            }
            if messages < WINDOW_MESSAGES && bytes < WINDOW_BYTES {
                let free = self.origin + Duration::from_secs(s + WINDOW_SECONDS);
                let wait = free.saturating_duration_since(now).as_millis();
                return u64::try_from(wait).unwrap_or(u64::MAX).max(1);
            }
        }
        WINDOW_SECONDS * 1000
    }

    /// Counts an event or log dropped at `now`. `Some(n)`: write a note
    /// that `n` were dropped since the last one; at most one per window, so
    /// a flood cannot flood the log.
    pub fn dropped(&mut self, now: Instant) -> Option<u64> {
        self.dropped += 1;
        let second = self.second(now);
        if self
            .noted
            .is_some_and(|noted| noted + WINDOW_SECONDS > second)
        {
            return None;
        }
        self.noted = Some(second);
        Some(std::mem::take(&mut self.dropped))
    }
}

/// Worker → host calls running now, at most [`MAX_CALLS`].
#[derive(Default)]
pub struct Calls {
    running: AtomicUsize,
}

/// A running call's place; given back when dropped, also on a panic.
pub struct Call(Arc<Calls>);

impl Calls {
    /// A place for one more call, or `None` when [`MAX_CALLS`] run.
    pub fn start(self: &Arc<Self>) -> Option<Call> {
        if self.running.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
            self.running.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Call(self.clone()))
    }

    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(origin: Instant, ms: u64) -> Instant {
        origin + Duration::from_millis(ms)
    }

    #[test]
    fn traffic_under_the_budget_passes() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        // 400 small frames a second for a minute.
        for second in 0..60 {
            for i in 0..400 {
                let load = meter.record(at(origin, second * 1000 + i), 1024);
                assert_eq!(load, Load::Within);
            }
        }
    }

    #[test]
    fn a_burst_inside_the_window_passes() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        for _ in 0..WINDOW_MESSAGES {
            assert_eq!(meter.record(at(origin, 100), 100), Load::Within);
        }
        // Ten seconds later the burst has left the window.
        for _ in 0..WINDOW_MESSAGES {
            assert_eq!(meter.record(at(origin, 10_100), 100), Load::Within);
        }
    }

    #[test]
    fn too_many_messages_are_refused_until_the_window_has_room() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        for _ in 0..WINDOW_MESSAGES {
            assert_eq!(meter.record(at(origin, 0), 10), Load::Within);
        }
        // Second 0's frames leave the window at 10 s.
        assert_eq!(
            meter.record(at(origin, 2_250), 10),
            Load::Over {
                retry_after_ms: 7_750
            }
        );
        assert_eq!(meter.record(at(origin, 10_000), 10), Load::Within);
    }

    #[test]
    fn too_many_bytes_are_refused_until_the_window_has_room() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        let mib = 1024 * 1024;
        assert_eq!(meter.record(at(origin, 0), 15 * mib), Load::Within);
        assert_eq!(meter.record(at(origin, 3_000), 4 * mib), Load::Within);
        // 21 MiB in the window; once second 0's 15 MiB leave, 6 remain.
        assert_eq!(
            meter.record(at(origin, 5_000), 2 * mib),
            Load::Over {
                retry_after_ms: 5_000
            }
        );
    }

    #[test]
    fn a_flood_inside_one_second_waits_for_that_second_to_leave() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        let mib = 1024 * 1024;
        meter.record(at(origin, 4_000), 20 * mib);
        assert_eq!(
            meter.record(at(origin, 4_400), 1),
            Load::Over {
                retry_after_ms: 9_600
            }
        );
    }

    #[test]
    fn thirty_seconds_over_within_a_minute_stop_the_worker() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        let mut stopped = None;
        // 600 frames a second: over from second 8 (8 × 600 + 201 > 5 000).
        'seconds: for second in 0..60 {
            for i in 0..600 {
                if meter.record(at(origin, second * 1000 + i), 10) == Load::Abusive {
                    stopped = Some(second);
                    break 'seconds;
                }
            }
        }
        // Seconds 8 to 37 are the thirty over.
        assert_eq!(stopped, Some(37));
    }

    #[test]
    fn time_over_budget_more_than_a_minute_ago_does_not_count() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        let flood = |meter: &mut Meter, from: u64, seconds: u64| {
            for second in from..from + seconds {
                for i in 0..WINDOW_MESSAGES + 1 {
                    let load = meter.record(at(origin, second * 1000 + i / 10), 1);
                    assert_ne!(load, Load::Abusive, "second {second}");
                }
            }
        };
        // 25 seconds over, a quiet minute, then 25 more.
        flood(&mut meter, 0, 25);
        flood(&mut meter, 90, 25);
    }

    #[test]
    fn drops_are_noted_once_per_window() {
        let origin = Instant::now();
        let mut meter = Meter::new(origin);
        assert_eq!(meter.dropped(at(origin, 0)), Some(1));
        for ms in 1..100 {
            assert_eq!(meter.dropped(at(origin, ms * 90)), None);
        }
        assert_eq!(meter.dropped(at(origin, 10_000)), Some(100));
    }

    #[test]
    fn at_most_max_calls_run_at_once() {
        let calls = Arc::new(Calls::default());
        let running: Vec<Call> = (0..MAX_CALLS).map(|_| calls.start().unwrap()).collect();
        assert!(calls.start().is_none());
        assert_eq!(calls.running(), MAX_CALLS);
        drop(running);
        assert_eq!(calls.running(), 0);
        assert!(calls.start().is_some());
    }

    #[test]
    fn a_call_that_panics_gives_its_place_back() {
        let calls = Arc::new(Calls::default());
        let call = calls.start().unwrap();
        let thread = std::thread::spawn(move || {
            let _call = call;
            panic!("the host call failed");
        });
        assert!(thread.join().is_err());
        assert_eq!(calls.running(), 0);
    }
}
