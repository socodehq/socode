//! The decode side of a stream: a packet queue the socket reader fills
//! without ever waiting on decode (H7), and the loop that feeds a decoder,
//! drops deltas until a key frame after trouble, and gives up after too
//! many resyncs (B10).

use super::annexb::{frame_to_avcc, ParameterSets};
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// One encoded packet; owns its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedPacket {
    /// SPS and PPS (Annex-B), PTS 0.
    pub config: bool,
    pub key_frame: bool,
    pub pts_us: u64,
    pub data: Vec<u8>,
}

/// More queued frames than this: drop to the next key frame and ask the
/// server for a new one (`RESET_VIDEO`).
pub const MAX_BACKLOG: usize = 8;
/// At most this many resyncs in [`RESYNC_WINDOW`], then the stream fails.
pub const MAX_RESYNCS: usize = 3;
pub const RESYNC_WINDOW: Duration = Duration::from_secs(10);

/// What happened to a pushed packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Push {
    Queued,
    /// Dropped while waiting for a key frame, or the queue is closed.
    Dropped,
    /// The backlog overflowed: queued frames were dropped; the caller asks
    /// the server for a key frame.
    Overflow,
}

#[derive(Default)]
struct QueueState {
    packets: VecDeque<EncodedPacket>,
    closed: bool,
    drop_until_key: bool,
}

/// The reader-to-decoder queue.
#[derive(Default)]
pub struct PacketQueue {
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl PacketQueue {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Never blocks on the decoder.
    pub fn push(&self, packet: EncodedPacket) -> Push {
        let mut state = self.lock();
        if state.closed {
            return Push::Dropped;
        }
        if packet.config {
            state.packets.push_back(packet);
            self.ready.notify_one();
            return Push::Queued;
        }
        if state.drop_until_key {
            if !packet.key_frame {
                return Push::Dropped;
            }
            state.drop_until_key = false;
        }
        let frames = state.packets.iter().filter(|p| !p.config).count();
        if frames >= MAX_BACKLOG {
            state.packets.retain(|p| p.config);
            if packet.key_frame {
                state.packets.push_back(packet);
                self.ready.notify_one();
            } else {
                state.drop_until_key = true;
            }
            return Push::Overflow;
        }
        state.packets.push_back(packet);
        self.ready.notify_one();
        Push::Queued
    }

    /// Drops queued frames and waits for the next key frame.
    pub fn resync(&self) {
        let mut state = self.lock();
        state.packets.retain(|p| p.config);
        state.drop_until_key = true;
    }

    /// Blocks for the next packet; `None` once closed.
    pub fn pop(&self) -> Option<EncodedPacket> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(packet) = state.packets.pop_front() {
                return Some(packet);
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.packets.clear();
        self.ready.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    pub fn len(&self) -> usize {
        self.lock().packets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A decoder failure; `status` is the OSStatus on macOS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    pub status: i32,
    pub message: String,
}

impl DecodeError {
    pub fn new(status: i32, message: impl Into<String>) -> Self {
        DecodeError {
            status,
            message: message.into(),
        }
    }
}

/// What the loop drives: VideoToolbox on macOS, a fake in tests.
pub trait FrameDecoder {
    type Frame;
    /// New parameter sets; the decoder keeps or recreates its session.
    fn configure(&mut self, sets: &ParameterSets) -> Result<(), DecodeError>;
    /// Decodes one length-prefixed frame; `Ok(None)` when nothing came out.
    fn decode(&mut self, avcc: &[u8], pts_us: u64) -> Result<Option<Self::Frame>, DecodeError>;
    /// Drops the session after an error; `configure` builds a new one.
    fn reset(&mut self);
}

/// What one packet did.
#[derive(Debug, PartialEq, Eq)]
pub enum Step<F> {
    Frame(F),
    Nothing,
    /// The decoder was reset; drop queued frames and ask for a key frame.
    Resync,
    /// Too many resyncs: the stream fails with this sentence.
    Fatal(String),
}

pub struct DecodeLoop<D: FrameDecoder> {
    decoder: D,
    sets: Option<ParameterSets>,
    configured: bool,
    waiting_for_key: bool,
    resyncs: VecDeque<Instant>,
    /// Frames decoded so far.
    pub decoded: u64,
}

impl<D: FrameDecoder> DecodeLoop<D> {
    pub fn new(decoder: D) -> Self {
        DecodeLoop {
            decoder,
            sets: None,
            configured: false,
            waiting_for_key: true,
            resyncs: VecDeque::new(),
            decoded: 0,
        }
    }

    pub fn decoder(&self) -> &D {
        &self.decoder
    }

    fn trouble(&mut self, error: DecodeError, now: Instant) -> Step<D::Frame> {
        self.decoder.reset();
        self.configured = false;
        self.waiting_for_key = true;
        while self
            .resyncs
            .front()
            .is_some_and(|at| now.duration_since(*at) > RESYNC_WINDOW)
        {
            self.resyncs.pop_front();
        }
        self.resyncs.push_back(now);
        if self.resyncs.len() > MAX_RESYNCS {
            return Step::Fatal(format!(
                "The video decoder failed {} times within {} s ({}, status {}).",
                self.resyncs.len(),
                RESYNC_WINDOW.as_secs(),
                error.message,
                error.status
            ));
        }
        if let Some(sets) = self.sets.clone() {
            if self.decoder.configure(&sets).is_ok() {
                self.configured = true;
            }
        }
        Step::Resync
    }

    fn configure(&mut self, sets: ParameterSets, now: Instant) -> Option<Step<D::Frame>> {
        if self.configured && self.sets.as_ref() == Some(&sets) {
            return None;
        }
        self.sets = Some(sets.clone());
        // A new configuration (rotation, RESET_VIDEO) starts at a key frame.
        self.waiting_for_key = true;
        match self.decoder.configure(&sets) {
            Ok(()) => {
                self.configured = true;
                None
            }
            Err(error) => Some(self.trouble(error, now)),
        }
    }

    pub fn handle(&mut self, packet: EncodedPacket, now: Instant) -> Step<D::Frame> {
        if packet.config {
            return match ParameterSets::from_annexb(&packet.data) {
                Some(sets) => self.configure(sets, now).unwrap_or(Step::Nothing),
                None => Step::Nothing,
            };
        }
        let frame = frame_to_avcc(&packet.data);
        if let Some(sets) = frame.parameter_sets.clone() {
            if let Some(step) = self.configure(sets, now) {
                return step;
            }
        }
        if !self.configured || frame.data.is_empty() {
            return Step::Nothing;
        }
        if self.waiting_for_key && !(packet.key_frame || frame.idr) {
            return Step::Nothing;
        }
        match self.decoder.decode(&frame.data, packet.pts_us) {
            Ok(Some(out)) => {
                self.waiting_for_key = false;
                self.decoded += 1;
                Step::Frame(out)
            }
            Ok(None) => {
                self.waiting_for_key = false;
                Step::Nothing
            }
            Err(error) => self.trouble(error, now),
        }
    }
}

/// Runs the loop on the current thread until the queue closes or the stream
/// fails. `on_resync` asks the server for a key frame; `on_fatal` gets the
/// failure sentence.
pub fn run<D: FrameDecoder>(
    queue: &PacketQueue,
    decode: &mut DecodeLoop<D>,
    mut on_frame: impl FnMut(D::Frame),
    on_resync: impl Fn(),
    on_fatal: impl FnOnce(String),
) {
    while let Some(packet) = queue.pop() {
        match decode.handle(packet, Instant::now()) {
            Step::Frame(frame) => on_frame(frame),
            Step::Nothing => {}
            Step::Resync => {
                queue.resync();
                on_resync();
            }
            Step::Fatal(why) => {
                queue.close();
                on_fatal(why);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(config: bool, key: bool, data: &[u8]) -> EncodedPacket {
        EncodedPacket {
            config,
            key_frame: key,
            pts_us: 0,
            data: data.to_vec(),
        }
    }

    const CONFIG: &[u8] = &[0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2];
    const IDR: &[u8] = &[0, 0, 0, 1, 0x65, 9];
    const DELTA: &[u8] = &[0, 0, 0, 1, 0x41, 9];

    #[derive(Default)]
    struct Fake {
        configures: u32,
        resets: u32,
        fail_next: bool,
        next: u32,
    }

    impl FrameDecoder for Fake {
        type Frame = u32;
        fn configure(&mut self, _sets: &ParameterSets) -> Result<(), DecodeError> {
            self.configures += 1;
            Ok(())
        }
        fn decode(&mut self, avcc: &[u8], _pts: u64) -> Result<Option<u32>, DecodeError> {
            assert_eq!(&avcc[..4], &[0, 0, 0, 2]);
            if std::mem::take(&mut self.fail_next) {
                return Err(DecodeError::new(-12909, "bad data"));
            }
            self.next += 1;
            Ok(Some(self.next))
        }
        fn reset(&mut self) {
            self.resets += 1;
        }
    }

    #[test]
    fn queue_overflow_drops_to_the_next_key_frame() {
        let queue = PacketQueue::new();
        assert_eq!(queue.push(packet(true, false, CONFIG)), Push::Queued);
        for _ in 0..MAX_BACKLOG {
            assert_eq!(queue.push(packet(false, false, DELTA)), Push::Queued);
        }
        assert_eq!(queue.push(packet(false, false, DELTA)), Push::Overflow);
        assert_eq!(queue.len(), 1, "only the config is kept");
        assert_eq!(queue.push(packet(false, false, DELTA)), Push::Dropped);
        assert_eq!(queue.push(packet(false, true, IDR)), Push::Queued);
        assert_eq!(queue.push(packet(false, false, DELTA)), Push::Queued);
        assert_eq!(queue.len(), 3);
        queue.resync();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.push(packet(false, false, DELTA)), Push::Dropped);
        queue.close();
        assert_eq!(queue.pop(), None);
        assert_eq!(queue.push(packet(true, false, CONFIG)), Push::Dropped);
    }

    #[test]
    fn overflow_on_a_key_frame_keeps_it() {
        let queue = PacketQueue::new();
        for _ in 0..MAX_BACKLOG {
            queue.push(packet(false, false, DELTA));
        }
        assert_eq!(queue.push(packet(false, true, IDR)), Push::Overflow);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.push(packet(false, false, DELTA)), Push::Queued);
    }

    #[test]
    fn loop_waits_for_config_and_key_frames() {
        let mut decode = DecodeLoop::new(Fake::default());
        let now = Instant::now();
        assert_eq!(decode.handle(packet(false, true, IDR), now), Step::Nothing);
        assert_eq!(
            decode.handle(packet(true, false, CONFIG), now),
            Step::Nothing
        );
        assert_eq!(
            decode.handle(packet(false, false, DELTA), now),
            Step::Nothing
        );
        assert_eq!(decode.handle(packet(false, true, IDR), now), Step::Frame(1));
        assert_eq!(
            decode.handle(packet(false, false, DELTA), now),
            Step::Frame(2)
        );
        // The same config again changes nothing.
        assert_eq!(
            decode.handle(packet(true, false, CONFIG), now),
            Step::Nothing
        );
        assert_eq!(decode.decoder().configures, 1);
        assert_eq!(
            decode.handle(packet(false, false, DELTA), now),
            Step::Frame(3)
        );
        // A new config (rotation) waits for the key frame.
        let rotated = [0, 0, 0, 1, 0x67, 7, 0, 0, 0, 1, 0x68, 2];
        assert_eq!(
            decode.handle(packet(true, false, &rotated), now),
            Step::Nothing
        );
        assert_eq!(
            decode.handle(packet(false, false, DELTA), now),
            Step::Nothing
        );
        assert_eq!(decode.handle(packet(false, true, IDR), now), Step::Frame(4));
        assert_eq!(decode.decoded, 4);
    }

    #[test]
    fn errors_resync_then_fail() {
        let mut decode = DecodeLoop::new(Fake::default());
        let start = Instant::now();
        decode.handle(packet(true, false, CONFIG), start);
        decode.handle(packet(false, true, IDR), start);
        for n in 0..MAX_RESYNCS {
            decode.decoder.fail_next = true;
            let at = start + Duration::from_secs(n as u64);
            assert_eq!(decode.handle(packet(false, false, DELTA), at), Step::Resync);
            assert_eq!(
                decode.handle(packet(false, false, DELTA), at),
                Step::Nothing
            );
            assert!(matches!(
                decode.handle(packet(false, true, IDR), at),
                Step::Frame(_)
            ));
        }
        assert_eq!(decode.decoder().resets, MAX_RESYNCS as u32);
        decode.decoder.fail_next = true;
        let step = decode.handle(packet(false, true, IDR), start + Duration::from_secs(5));
        assert!(
            matches!(step, Step::Fatal(ref why) if why.contains("-12909")),
            "{step:?}"
        );
        // Old resyncs age out of the window.
        let mut decode = DecodeLoop::new(Fake::default());
        decode.handle(packet(true, false, CONFIG), start);
        for n in 0..10u64 {
            decode.decoder.fail_next = true;
            let at = start + Duration::from_secs(11 * n);
            assert_eq!(decode.handle(packet(false, true, IDR), at), Step::Resync);
        }
    }

    #[test]
    fn run_publishes_and_stops_on_close() {
        let queue = std::sync::Arc::new(PacketQueue::new());
        let producer = queue.clone();
        let thread = std::thread::spawn(move || {
            producer.push(packet(true, false, CONFIG));
            producer.push(packet(false, true, IDR));
            producer.push(packet(false, false, DELTA));
            while !producer.is_empty() {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(20));
            producer.close();
        });
        let mut frames = Vec::new();
        let mut decode = DecodeLoop::new(Fake::default());
        run(
            &queue,
            &mut decode,
            |f| frames.push(f),
            || {},
            |_| panic!("fatal"),
        );
        thread.join().unwrap();
        assert_eq!(frames, vec![1, 2]);
    }
}
