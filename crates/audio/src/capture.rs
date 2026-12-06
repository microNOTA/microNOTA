// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A capture as two cooperating halves around the [`BlockPool`]:
//!
//! * [`CaptureSession`], the audio thread's side: warm-up (the samples that come while the start
//!   tone plays and the converter settles are discarded), then mono samples into blocks, a block
//!   that is full goes to the writer, and when the capture ends the partial block is flushed and
//!   the pool closed. It never touches the card and never blocks: when no block is free it ends
//!   the capture with [`CaptureEnd::Overrun`] instead of dropping samples in the middle. At
//!   the maximum recording length of kept audio it ends the capture with [`CaptureEnd::MaxLength`].
//! * [`LevelMeter`], the loudest sample of the kept audio since the app last asked (the recording
//!   screen's band); the session raises it with one atomic operation per chunk.
//! * [`CaptureWriter`], the stream thread's side: appends each full block to a
//!   [`CaptureSink`] (the recording file), checkpoints every `K_CHECKPOINT_BLOCKS` blocks, and
//!   watches the free space by arithmetic. A write error or a full card ends the capture through
//!   the shared [`CaptureSignal`].
//!
//! Neither half owns a thread, a codec or a file: tests drive both with a counter signal, and
//! the firmware wraps each in its thread. The first reason raised on the signal wins, and every
//! reason keeps the audio that was accepted.

use std::ops::DerefMut;
use std::sync::atomic::{AtomicU16, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use nota_core::params::{max_rec_samples, K_CHECKPOINT_BLOCKS, P_SAMPLE_RATE};
use nota_core::recording::{is_storage_full, must_stop_for_space, CaptureEnd, CaptureSink};
use nota_core::Millis;

use crate::pool::{Block, BlockPool, Wait};

/// Length of one read of the microphone (the unit of the warm-up count).
pub const CHUNK_SAMPLES: usize = 320;

/// How long after the first read the microphone stream is still unusable (ADC start-up and
/// ring-down of the tone, measured on the board): 240 ms beyond the tone itself.
pub const MIC_SETTLE: Millis = Millis::new(240);

/// Samples to discard after the first read: the tone, rounded up to whole chunks, plus
/// [`MIC_SETTLE`]. With the 150 ms tone that is 400 ms; without a tone only the settling.
pub fn warm_samples(tone_samples: usize) -> u64 {
    let tone = tone_samples.div_ceil(CHUNK_SAMPLES) * CHUNK_SAMPLES;
    tone as u64 + MIC_SETTLE.get() * u64::from(P_SAMPLE_RATE.get()) / 1000
}

/// Where the capture is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The start tone plays and the converter settles: samples are discarded.
    Warm,
    /// Samples go into blocks.
    Running,
    /// Ended: the partial block is flushed by [`CaptureSession::finish`].
    Draining,
}

const NO_REASON: u8 = 0;

fn code(reason: CaptureEnd) -> u8 {
    match reason {
        CaptureEnd::User => 1,
        CaptureEnd::LowSpace => 2,
        CaptureEnd::LowBattery => 3,
        CaptureEnd::IoError => 4,
        CaptureEnd::Overrun => 5,
        CaptureEnd::MaxLength => 6,
    }
}

fn reason_of(code: u8) -> Option<CaptureEnd> {
    match code {
        1 => Some(CaptureEnd::User),
        2 => Some(CaptureEnd::LowSpace),
        3 => Some(CaptureEnd::LowBattery),
        4 => Some(CaptureEnd::IoError),
        5 => Some(CaptureEnd::Overrun),
        6 => Some(CaptureEnd::MaxLength),
        _ => None,
    }
}

/// Why the capture ends, shared by both halves and the code that asks for a stop. The first
/// reason raised stays.
#[derive(Debug, Clone, Default)]
pub struct CaptureSignal {
    reason: Arc<AtomicU8>,
}

impl CaptureSignal {
    pub fn new() -> CaptureSignal {
        CaptureSignal::default()
    }

    /// Raises a reason; `false` if an earlier one is already set.
    pub fn end(&self, reason: CaptureEnd) -> bool {
        self.reason
            .compare_exchange(NO_REASON, code(reason), Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub fn reason(&self) -> Option<CaptureEnd> {
        reason_of(self.reason.load(Ordering::SeqCst))
    }
}

/// The loudest sample (absolute value) the capture kept since the last [`LevelMeter::take`].
/// The `audio` thread raises it once per chunk and does nothing else with
/// it (no formatting, no logging); the `app` thread's executor reads and clears it at the
/// recording tick.
#[derive(Debug, Clone, Default)]
pub struct LevelMeter {
    peak: Arc<AtomicU16>,
}

impl LevelMeter {
    pub fn new() -> LevelMeter {
        LevelMeter::default()
    }

    /// Raises the peak to the loudest sample of `chunk` (one `fetch_max`).
    pub fn record(&self, chunk: &[i16]) {
        let peak = chunk.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        self.peak.fetch_max(peak, Ordering::Relaxed);
    }

    /// The peak since the last call; the meter starts again from silence.
    pub fn take(&self) -> u16 {
        self.peak.swap(0, Ordering::Relaxed)
    }
}

/// The audio thread's half.
#[derive(Debug)]
pub struct CaptureSession<B> {
    pool: BlockPool<B>,
    signal: CaptureSignal,
    meter: Option<LevelMeter>,
    phase: Phase,
    warm_left: u64,
    current: Option<Block<B>>,
    kept: u64,
    discarded: u64,
    finished: bool,
}

impl<B: DerefMut<Target = [u8]>> CaptureSession<B> {
    /// A session that discards `warm_samples` samples first (see [`warm_samples`]).
    pub fn new(pool: BlockPool<B>, signal: CaptureSignal, warm_samples: u64) -> CaptureSession<B> {
        CaptureSession {
            pool,
            signal,
            meter: None,
            phase: if warm_samples == 0 {
                Phase::Running
            } else {
                Phase::Warm
            },
            warm_left: warm_samples,
            current: None,
            kept: 0,
            discarded: 0,
            finished: false,
        }
    }

    /// Lets `meter` follow the kept audio; what an earlier capture left in it is cleared.
    pub fn with_meter(mut self, meter: LevelMeter) -> CaptureSession<B> {
        meter.take();
        self.meter = Some(meter);
        self
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Samples accepted into blocks (what the recording will hold).
    pub fn kept_samples(&self) -> u64 {
        self.kept
    }

    /// Samples thrown away during the warm-up.
    pub fn discarded_samples(&self) -> u64 {
        self.discarded
    }

    /// Asks the capture to end for `reason` (the user, the battery); the next chunk finds it.
    pub fn request_stop(&self, reason: CaptureEnd) {
        self.signal.end(reason);
    }

    /// Feeds one read of the microphone. A chunk that arrives after the capture was told to end
    /// is dropped; so is the part of a chunk that finds no free block (the capture then ends with
    /// `Overrun`: nothing is ever missing from the middle of the recording).
    pub fn push(&mut self, chunk: &[i16]) -> Phase {
        if self.phase != Phase::Draining && self.signal.reason().is_some() {
            self.phase = Phase::Draining;
        }
        if self.phase == Phase::Draining {
            return self.phase;
        }
        let mut rest = chunk;
        if self.phase == Phase::Warm {
            let skip = rest.len().min(self.warm_left as usize);
            self.warm_left -= skip as u64;
            self.discarded += skip as u64;
            rest = &rest[skip..];
            if self.warm_left == 0 {
                self.phase = Phase::Running;
            }
        }
        if let Some(meter) = &self.meter {
            meter.record(rest);
        }
        while !rest.is_empty() {
            let room = max_rec_samples().saturating_sub(self.kept) as usize;
            if room == 0 {
                break;
            }
            if self.current.is_none() {
                self.current = self.pool.take_free();
                if self.current.is_none() {
                    self.signal.end(CaptureEnd::Overrun);
                    self.phase = Phase::Draining;
                    break;
                }
            }
            let Some(block) = self.current.as_mut() else {
                break;
            };
            let took = block.fill(&rest[..rest.len().min(room)]);
            self.kept += took as u64;
            rest = &rest[took..];
            if block.is_full() {
                if let Some(full) = self.current.take() {
                    self.pool.push_full(full);
                }
            }
        }
        if self.kept >= max_rec_samples() {
            self.signal.end(CaptureEnd::MaxLength);
            self.phase = Phase::Draining;
        }
        self.phase
    }

    /// Ends the audio side: the partial block goes to the writer and the pool is closed, so the
    /// writer knows nothing more will come. Call it once the phase is `Draining` (or to end a
    /// capture that never left the warm-up); calling it again does nothing.
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.phase = Phase::Draining;
        self.signal.end(CaptureEnd::User);
        if let Some(block) = self.current.take() {
            if block.is_empty() {
                self.pool.recycle(block);
            } else {
                self.pool.push_full(block);
            }
        }
        self.pool.close();
    }
}

/// What the writer is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterState {
    /// More blocks may come.
    Running,
    /// The audio side closed the pool and every block is written (or discarded after a failure).
    Done,
}

/// The stream thread's half.
#[derive(Debug)]
pub struct CaptureWriter<S, B> {
    pool: BlockPool<B>,
    signal: CaptureSignal,
    sink: S,
    free_at_start: u64,
    /// `sink.written()` when `free_at_start` was measured.
    free_base: u64,
    blocks_since_checkpoint: u32,
    blocks_written: u64,
    checkpoints: u32,
    failed: bool,
}

impl<S: CaptureSink, B: DerefMut<Target = [u8]>> CaptureWriter<S, B> {
    /// `free_at_start` is the free space of the card when the capture started.
    pub fn new(
        pool: BlockPool<B>,
        signal: CaptureSignal,
        sink: S,
        free_at_start: u64,
    ) -> CaptureWriter<S, B> {
        let free_base = sink.written();
        CaptureWriter {
            pool,
            signal,
            sink,
            free_at_start,
            free_base,
            blocks_since_checkpoint: 0,
            blocks_written: 0,
            checkpoints: 0,
            failed: false,
        }
    }

    /// A fresh measurement of the free space (the stream thread asks the card at a checkpoint);
    /// the arithmetic continues from it.
    pub fn set_free_bytes(&mut self, free_bytes: u64) {
        self.free_at_start = free_bytes;
        self.free_base = self.sink.written();
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    pub fn into_sink(self) -> S {
        self.sink
    }

    pub fn blocks_written(&self) -> u64 {
        self.blocks_written
    }

    pub fn checkpoints(&self) -> u32 {
        self.checkpoints
    }

    /// Whether a write failed (later blocks are discarded).
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    /// Writes every block that is full now, without waiting.
    pub fn service(&mut self) -> WriterState {
        while let Some(block) = self.pool.try_take_full() {
            self.handle(block);
        }
        self.state()
    }

    /// Waits up to `timeout` for a block, writes it and then every other that is full.
    pub fn service_wait(&mut self, timeout: Duration) -> WriterState {
        if let Wait::Block(block) = self.pool.wait_full(timeout) {
            self.handle(block);
        }
        self.service()
    }

    fn state(&self) -> WriterState {
        if self.pool.is_drained() {
            WriterState::Done
        } else {
            WriterState::Running
        }
    }

    fn handle(&mut self, block: Block<B>) {
        if !self.failed {
            self.write(&block);
        }
        self.pool.recycle(block);
    }

    fn write(&mut self, block: &Block<B>) {
        if let Err(e) = self.sink.append(block.bytes()) {
            self.fail(&e);
            return;
        }
        self.blocks_written += 1;
        self.blocks_since_checkpoint += 1;
        if self.blocks_since_checkpoint >= K_CHECKPOINT_BLOCKS {
            self.blocks_since_checkpoint = 0;
            match self.sink.checkpoint() {
                Ok(()) => self.checkpoints += 1,
                Err(e) => {
                    self.fail(&e);
                    return;
                }
            }
        }
        let written = self.sink.written() - self.free_base;
        if must_stop_for_space(self.free_at_start, written) {
            self.signal.end(CaptureEnd::LowSpace);
        }
    }

    fn fail(&mut self, error: &std::io::Error) {
        self.failed = true;
        self.signal.end(if is_storage_full(error) {
            CaptureEnd::LowSpace
        } else {
            CaptureEnd::IoError
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    /// The recording file of the tests: keeps the bytes and what happened to it.
    #[derive(Default)]
    struct MemSink {
        bytes: Vec<u8>,
        /// Bytes written at each checkpoint.
        checkpoints: Vec<usize>,
        appends: usize,
        /// This append (1-based) fails with the given error.
        fail_append: Option<(usize, i32)>,
        fail_checkpoint: bool,
    }

    impl CaptureSink for MemSink {
        fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
            self.appends += 1;
            match self.fail_append {
                Some((n, 28)) if n == self.appends => Err(io::Error::from_raw_os_error(28)),
                Some((n, _)) if n == self.appends => Err(io::Error::other("write failed")),
                _ => {
                    self.bytes.extend_from_slice(pcm);
                    Ok(())
                }
            }
        }

        fn checkpoint(&mut self) -> io::Result<()> {
            if self.fail_checkpoint {
                return Err(io::Error::other("sync failed"));
            }
            self.checkpoints.push(self.bytes.len());
            Ok(())
        }

        fn written(&self) -> u64 {
            self.bytes.len() as u64
        }
    }

    type Pool = BlockPool<Box<[u8]>>;

    struct Rig {
        pool: Pool,
        signal: CaptureSignal,
        session: CaptureSession<Box<[u8]>>,
        writer: CaptureWriter<MemSink, Box<[u8]>>,
        /// Index of the next sample of the counter signal.
        next: usize,
    }

    /// Blocks of `block_samples`, six of them like the product pool.
    fn rig(block_samples: usize, warm: u64, sink: MemSink, free: u64) -> Rig {
        let pool = BlockPool::heap(6, block_samples * 2);
        let signal = CaptureSignal::new();
        Rig {
            session: CaptureSession::new(pool.clone(), signal.clone(), warm),
            writer: CaptureWriter::new(pool.clone(), signal.clone(), sink, free),
            pool,
            signal,
            next: 0,
        }
    }

    const PLENTY: u64 = 1 << 40;

    impl Rig {
        /// One 20 ms read of the counter signal.
        fn chunk(&mut self) -> Phase {
            let samples: Vec<i16> = (self.next..self.next + CHUNK_SAMPLES)
                .map(|i| i as u16 as i16)
                .collect();
            self.next += CHUNK_SAMPLES;
            self.session.push(&samples)
        }

        /// Feeds `chunks` reads, the writer runs after every `every`-th; stops feeding when the
        /// capture ended.
        fn feed(&mut self, chunks: usize, every: usize) {
            for i in 0..chunks {
                if self.chunk() == Phase::Draining {
                    break;
                }
                if (i + 1) % every == 0 {
                    self.writer.service();
                }
            }
        }

        /// [`Rig::feed`], then ends the audio side and lets the writer finish.
        fn run(&mut self, chunks: usize, every: usize) {
            self.feed(chunks, every);
            self.session.finish();
            assert_eq!(self.writer.service(), WriterState::Done);
        }

        /// The recording as samples.
        fn samples(&self) -> Vec<i16> {
            self.writer
                .sink()
                .bytes
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect()
        }

        /// The file holds exactly the accepted audio, a gapless counter that starts right
        /// after the warm-up (so the tone is not in it).
        fn assert_gapless_and_complete(&self, warm: u64) {
            let samples = self.samples();
            assert_eq!(samples.len() as u64, self.session.kept_samples());
            for (k, &s) in samples.iter().enumerate() {
                assert_eq!(s, (warm as usize + k) as u16 as i16, "sample {k}");
            }
        }
    }

    #[test]
    fn the_warm_up_is_400_ms_with_the_tone_and_240_ms_without() {
        assert_eq!(warm_samples(2400), 6400);
        assert_eq!(warm_samples(0), 3840);
        assert_eq!(warm_samples(1), 320 + 3840);
    }

    #[test]
    fn the_warm_up_is_discarded_and_what_follows_is_a_gapless_counter() {
        let mut rig = rig(70, 6400, MemSink::default(), PLENTY);
        for _ in 0..19 {
            assert_eq!(rig.chunk(), Phase::Warm);
            rig.writer.service();
        }
        assert_eq!(rig.chunk(), Phase::Running);
        rig.writer.service();
        assert_eq!(rig.session.discarded_samples(), 6400);
        assert_eq!(rig.session.kept_samples(), 0);
        rig.feed(150 - 20, 1);
        rig.session.request_stop(CaptureEnd::User);
        rig.run(1, 1);
        assert_eq!(rig.session.kept_samples(), 150 * 320 - 6400);
        rig.assert_gapless_and_complete(6400);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::User));
    }

    #[test]
    fn the_start_tone_and_the_settling_noise_are_not_in_the_file() {
        use nota_core::ToneKind;
        let tone = crate::tone::tone(ToneKind::Start);
        let mut stream: Vec<i16> = tone.clone();
        stream.resize(tone.len().div_ceil(CHUNK_SAMPLES) * CHUNK_SAMPLES, 0);
        stream.resize(stream.len() + 3840, 999);
        let warm = stream.len() as u64;
        assert_eq!(warm, warm_samples(tone.len()));
        stream.extend((0..4800).map(|i| i as i16));
        let mut rig = rig(64, warm, MemSink::default(), PLENTY);
        for chunk in stream.chunks(CHUNK_SAMPLES) {
            rig.session.push(chunk);
            rig.writer.service();
        }
        rig.session.finish();
        rig.writer.service();
        assert_eq!(
            rig.samples(),
            (0..4800).map(|i| i as i16).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_chunk_that_crosses_the_end_of_the_warm_up_keeps_its_tail() {
        let mut rig = rig(64, 100, MemSink::default(), PLENTY);
        assert_eq!(rig.chunk(), Phase::Running);
        assert_eq!(
            (rig.session.discarded_samples(), rig.session.kept_samples()),
            (100, 220)
        );
        rig.session.finish();
        rig.writer.service();
        rig.assert_gapless_and_complete(100);
    }

    #[test]
    fn the_meter_holds_the_loudest_sample_of_the_kept_audio_and_a_take_clears_it() {
        let meter = LevelMeter::new();
        meter.record(&[3, -700, 12]);
        meter.record(&[500, 40]);
        assert_eq!(meter.take(), 700, "the absolute value, the maximum of both");
        assert_eq!(meter.take(), 0, "cleared by the take");
        meter.record(&[i16::MIN]);
        assert_eq!(
            meter.take(),
            32_768,
            "the most negative sample does not wrap"
        );
        meter.record(&[]);
        assert_eq!(meter.take(), 0);
    }

    #[test]
    fn the_session_feeds_the_meter_only_with_audio_it_keeps() {
        let meter = LevelMeter::new();
        let pool = BlockPool::heap(6, 640);
        let signal = CaptureSignal::new();
        let mut session = CaptureSession::new(pool, signal, 100).with_meter(meter.clone());
        // 100 samples of tone are discarded, then 20 quiet ones are kept
        let mut chunk = vec![30_000i16; 100];
        chunk.extend([20i16; 20]);
        session.push(&chunk);
        assert_eq!(meter.take(), 20, "the loud warm-up is not in the meter");
        session.push(&[900, -1_200]);
        session.push(&[300]);
        assert_eq!(
            meter.take(),
            1_200,
            "the loudest of the chunks since the last take"
        );
        session.request_stop(CaptureEnd::User);
        session.push(&[31_000]);
        assert_eq!(
            meter.take(),
            0,
            "a chunk after the stop is dropped, not measured"
        );
    }

    #[test]
    fn a_new_session_starts_its_meter_from_silence() {
        let meter = LevelMeter::new();
        meter.record(&[5_000]);
        let pool: Pool = BlockPool::heap(6, 640);
        let _session = CaptureSession::new(pool, CaptureSignal::new(), 0).with_meter(meter.clone());
        assert_eq!(meter.take(), 0);
    }

    #[test]
    fn stopping_in_the_warm_up_writes_nothing() {
        let mut rig = rig(64, 6400, MemSink::default(), PLENTY);
        rig.chunk();
        rig.session.request_stop(CaptureEnd::User);
        assert_eq!(rig.chunk(), Phase::Draining);
        rig.session.finish();
        assert_eq!(rig.writer.service(), WriterState::Done);
        assert!(rig.writer.sink().bytes.is_empty());
    }

    #[test]
    fn a_stall_that_fits_in_the_pool_loses_nothing() {
        // six blocks of 160 samples, two per chunk: the writer is serviced every third chunk, so
        // six blocks are waiting or being filled and the pool just holds
        let mut rig = rig(160, 0, MemSink::default(), PLENTY);
        rig.feed(63, 3);
        rig.session.request_stop(CaptureEnd::User);
        rig.run(1, 1);
        assert_eq!(rig.pool.overruns(), 0);
        assert_eq!(rig.pool.low_water(), 0);
        assert_eq!(rig.session.kept_samples(), 63 * 320);
        rig.assert_gapless_and_complete(0);
    }

    #[test]
    fn a_stall_longer_than_the_pool_ends_the_capture_and_keeps_the_audio() {
        let mut rig = rig(160, 0, MemSink::default(), PLENTY);
        rig.run(200, 4);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::Overrun));
        assert!(rig.pool.overruns() >= 1);
        assert!(rig.session.kept_samples() < 200 * 320);
        assert_eq!(rig.session.kept_samples(), 6 * 160);
        rig.assert_gapless_and_complete(0);
    }

    #[test]
    fn user_and_low_battery_stops_keep_every_accepted_sample_including_the_partial_block() {
        for reason in [CaptureEnd::User, CaptureEnd::LowBattery] {
            let mut rig = rig(70, 0, MemSink::default(), PLENTY);
            rig.feed(30, 1);
            rig.session.request_stop(reason);
            assert_eq!(rig.chunk(), Phase::Draining);
            rig.run(1, 1);
            assert_eq!(rig.signal.reason(), Some(reason));
            assert_eq!(rig.session.kept_samples(), 30 * 320);
            assert_ne!(30 * 320 % 70, 0, "the last block is partial");
            rig.assert_gapless_and_complete(0);
        }
    }

    #[test]
    fn low_space_is_found_by_arithmetic_and_keeps_the_audio() {
        use nota_core::params::P_FREE_STOP;
        let free = P_FREE_STOP.get() + 5000;
        let mut rig = rig(256, 0, MemSink::default(), free);
        rig.run(400, 1);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::LowSpace));
        let written = rig.writer.sink().written();
        assert!((5000..5000 + 6 * 512 + 640).contains(&written), "{written}");
        assert!(written < free);
        rig.assert_gapless_and_complete(0);
    }

    #[test]
    fn a_fresh_free_space_measurement_moves_the_arithmetic() {
        use nota_core::params::P_FREE_STOP;
        let mut rig = rig(256, 0, MemSink::default(), P_FREE_STOP.get() + 100_000);
        rig.run(10, 1);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::User));
        let mut rig2 = self::rig(256, 0, MemSink::default(), P_FREE_STOP.get() + 100_000);
        for _ in 0..40 {
            rig2.chunk();
            rig2.writer.service();
        }
        rig2.writer.set_free_bytes(P_FREE_STOP.get() + 5_000_000);
        for _ in 0..200 {
            rig2.chunk();
            rig2.writer.service();
        }
        assert_eq!(
            rig2.signal.reason(),
            None,
            "plenty of room after the new reading"
        );
    }

    /// A recording file that only counts, for the one-hour capture.
    #[derive(Default)]
    struct CountSink(u64);

    impl CaptureSink for CountSink {
        fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
            self.0 += pcm.len() as u64;
            Ok(())
        }

        fn checkpoint(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn written(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn the_capture_ends_with_max_length_at_exactly_p_max_rec_of_kept_audio() {
        // reads of 777 samples never divide the limit, so the last one is cut
        let limit = max_rec_samples();
        assert_ne!(limit % 777, 0);
        let pool = BlockPool::heap(6, 8192 * 2);
        let signal = CaptureSignal::new();
        let warm = warm_samples(2400);
        let mut session = CaptureSession::new(pool.clone(), signal.clone(), warm);
        let mut writer = CaptureWriter::new(pool, signal.clone(), CountSink::default(), PLENTY);
        let read = vec![1000i16; 777];
        let mut reads = 0u64;
        while session.push(&read) != Phase::Draining {
            writer.service();
            reads += 1;
            assert!(reads < 100_000, "the capture never ended");
        }
        assert_eq!(signal.reason(), Some(CaptureEnd::MaxLength));
        assert_eq!(session.kept_samples(), limit);
        assert_eq!(session.discarded_samples(), warm);
        assert_eq!(session.push(&read), Phase::Draining, "nothing more is kept");
        session.finish();
        assert_eq!(writer.service(), WriterState::Done);
        assert_eq!(writer.sink().written(), limit * 2);
        assert_eq!(signal.reason(), Some(CaptureEnd::MaxLength));
    }

    #[test]
    fn a_stop_before_the_limit_keeps_its_own_reason() {
        let mut rig = rig(256, 0, MemSink::default(), PLENTY);
        rig.run(10, 1);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::User));
        assert!(rig.session.kept_samples() < max_rec_samples());
    }

    #[test]
    fn a_full_card_error_ends_the_capture_like_low_space() {
        let sink = MemSink {
            fail_append: Some((3, 28)),
            ..MemSink::default()
        };
        let mut rig = rig(256, 0, sink, PLENTY);
        rig.run(100, 1);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::LowSpace));
        assert!(rig.writer.has_failed());
        assert_eq!(rig.writer.sink().bytes.len(), 2 * 512);
        assert_eq!(
            rig.pool.free_len(),
            6,
            "blocks after the failure go back to the pool"
        );
    }

    #[test]
    fn a_write_error_and_a_failed_checkpoint_are_io_errors_that_keep_what_was_written() {
        let write_error = MemSink {
            fail_append: Some((4, 5)),
            ..MemSink::default()
        };
        let checkpoint_error = MemSink {
            fail_checkpoint: true,
            ..MemSink::default()
        };
        for (sink, expect_blocks) in [(write_error, 3usize), (checkpoint_error, 8)] {
            let mut rig = rig(64, 0, sink, PLENTY);
            rig.run(200, 1);
            assert_eq!(rig.signal.reason(), Some(CaptureEnd::IoError));
            assert_eq!(rig.writer.sink().bytes.len(), expect_blocks * 128);
            let samples = rig.samples();
            assert!(samples
                .iter()
                .enumerate()
                .all(|(k, &s)| s == k as u16 as i16));
        }
    }

    #[test]
    fn the_first_reason_wins() {
        let mut rig = rig(160, 0, MemSink::default(), PLENTY);
        rig.run(200, 4);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::Overrun));
        rig.session.request_stop(CaptureEnd::User);
        assert_eq!(rig.signal.reason(), Some(CaptureEnd::Overrun));
        let signal = CaptureSignal::new();
        assert!(signal.end(CaptureEnd::LowBattery));
        assert!(!signal.end(CaptureEnd::IoError));
        assert_eq!(signal.reason(), Some(CaptureEnd::LowBattery));
    }

    #[test]
    fn the_header_is_checkpointed_every_k_checkpoint_blocks() {
        let mut rig = rig(64, 0, MemSink::default(), PLENTY);
        // 20 blocks of 64 samples = 6.4 chunks each
        rig.run(64, 1);
        let blocks = rig.writer.blocks_written() as usize;
        assert!(blocks >= 16);
        let want: Vec<usize> = (1..=blocks / 8).map(|n| n * 8 * 128).collect();
        assert_eq!(rig.writer.sink().checkpoints, want);
        assert_eq!(rig.writer.checkpoints() as usize, blocks / 8);
    }

    #[test]
    fn nothing_is_pushed_after_the_end_and_finish_is_idempotent() {
        let mut rig = rig(64, 0, MemSink::default(), PLENTY);
        rig.chunk();
        rig.session.request_stop(CaptureEnd::User);
        assert_eq!(rig.chunk(), Phase::Draining);
        let kept = rig.session.kept_samples();
        assert_eq!(rig.chunk(), Phase::Draining);
        assert_eq!(rig.session.kept_samples(), kept);
        rig.session.finish();
        rig.session.finish();
        assert_eq!(rig.writer.service(), WriterState::Done);
        assert_eq!(rig.samples().len() as u64, kept);
    }

    #[test]
    fn two_threads_capture_thirty_seconds_without_a_gap() {
        let pool = BlockPool::standard();
        let signal = CaptureSignal::new();
        let writer_pool = pool.clone();
        let writer_signal = signal.clone();
        let writer = std::thread::spawn(move || {
            let mut writer =
                CaptureWriter::new(writer_pool, writer_signal, MemSink::default(), PLENTY);
            while writer.service_wait(Duration::from_secs(5)) == WriterState::Running {}
            writer
        });
        let warm = warm_samples(2400);
        let mut session = CaptureSession::new(pool.clone(), signal.clone(), warm);
        let mut next = 0usize;
        for _ in 0..1500 {
            while pool.free_len() < 2 {
                std::thread::yield_now();
            }
            let chunk: Vec<i16> = (next..next + CHUNK_SAMPLES)
                .map(|i| i as u16 as i16)
                .collect();
            next += CHUNK_SAMPLES;
            session.push(&chunk);
        }
        session.request_stop(CaptureEnd::User);
        session.push(&[0; CHUNK_SAMPLES]);
        session.finish();
        let writer = writer.join().unwrap();
        let kept = session.kept_samples() as usize;
        assert_eq!(kept, 1500 * 320 - 6400);
        let sink = writer.into_sink();
        assert_eq!(sink.bytes.len(), kept * 2);
        let ok = sink
            .bytes
            .chunks_exact(2)
            .enumerate()
            .all(|(k, b)| i16::from_le_bytes([b[0], b[1]]) == (6400 + k) as u16 as i16);
        assert!(ok, "the counter has a gap");
        assert_eq!(pool.overruns(), 0);
        assert_eq!(
            sink.checkpoints.len(),
            sink.bytes.len().div_ceil(16_384) / 8
        );
        assert_eq!(signal.reason(), Some(CaptureEnd::User));
    }
}
