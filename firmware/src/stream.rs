// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `stream` thread: the card side of a capture or a playback. It owns
//! the block pool (5 blocks of 16 KiB, internal DMA-capable RAM, allocated at the first capture or
//! playback and kept for the rest of the boot, so that nothing is allocated after the time sync
//! and nothing is fragmented over a long session) and writes the blocks that the `audio` thread
//! fills, or fills the blocks that it plays. Never both at once: the thread serves one job.
//!
//! The thread sleeps on its job channel and never wakes by itself. A capture is one
//! work step: it takes the file the `store` thread created from the [`Slot`], opens the pool for
//! the new session, hands the audio side its half through the `audio` thread's order channel,
//! and then writes block after block (checkpoints every `K_CHECKPOINT_BLOCKS`, the free space by
//! arithmetic: `CaptureWriter`) until the audio side has closed the pool. Then it closes the file
//! (`CaptureFile::finish`: final header, `sync`, stamp or removal) and answers
//! `AudioEvent::CaptureFinished`. A [`BusyGuard`] covers the whole step and is fed at least every
//! [`WAIT`]. `nota_sim::World::finish_capture` is the host model of the end of a capture.
//!
//! The facts of a capture (pool low-water mark, overruns, the longest card write, what the
//! microphone side saw) are gathered in a [`CaptureReport`] and logged after the answer has gone
//! out. Both reports carry the encrypted card layer's counters over the job (`XTS|`: the AES share of
//! a minute of recording; zeros on a plain card).
//!
//! A playback is the mirror image. The `store` thread has opened the recording (header
//! repaired, length measured) and left the reader in the [`PlaySlot`]; this thread takes it,
//! reads the first blocks into the pool, orders the `audio` thread to play them, and then reads
//! one block each time the session has used one. It sleeps on the pool while the pool is full
//! (a paused playback wakes nothing) and holds the watchdog only while it reads. When the file is
//! read, or the session closes the pool, the reader is dropped (the file is closed, so that it
//! may be deleted) and the `audio` thread is told; the job ends with the `audio` thread's
//! report, which is logged as a [`PlayReport`]. `nota_sim::World::fill_pool` is the host model
//! of the reader.

use std::fs::File;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use esp_idf_svc::sys::EspError;
use nota_audio::{
    Block, BlockPool, CaptureSignal, CaptureWriter, PlaybackSignal, Wait, WriterState,
};
use nota_core::app::AudioEvent;
use nota_core::params::{K_BLOCK, K_POOL_BLOCKS};
use nota_core::recording::CaptureSink;
use nota_core::{CaptureEnd, Event, RecordingId, VolumeLevel};
use nota_platform::cryptdisk::{self, Stats};
use nota_platform::fatvfs::FatVfs;
use nota_platform::memory::InternalBuffer;
use nota_platform::sysinfo;
use nota_platform::wdt::BusyGuard;
use nota_storage::{CaptureFile, PlaybackReader};

use crate::audio::{
    AudioReport, Order, PlayEnd, PlayLink, PlayOrder, PlayReport as AudioPlayReport, Pool,
    SharedReport,
};
use crate::runtime::{spawn_thread, RuntimeError};

const THREAD_NAME: &std::ffi::CStr = c"stream";
const THREAD_PRIORITY: u8 = 8;
/// Measured: never below 3 332 B free of 8 KiB (a 12-minute capture), so
/// 6 KiB would have left about 1 KB.
const THREAD_STACK: usize = 8 * 1024;
/// How long the writer waits for a block before it feeds the watchdog and looks again.
const WAIT: Duration = Duration::from_millis(500);
/// A card write slower than this is counted (the worst block took 56 ms).
const SLOW_WRITE: Duration = Duration::from_millis(50);

/// A capture file that the `store` thread created and the `stream` thread has not taken yet
/// (one slot, so two writers are impossible).
pub struct Pending {
    pub file: CaptureFile<File>,
    /// Free space of the card when the file was created.
    pub free_bytes: u64,
}

pub type Slot = Arc<Mutex<Option<Pending>>>;

/// The recording that the `store` thread opened for playing and the `stream` thread has not
/// taken yet (the same one-slot rule as [`Slot`]).
pub type PlaySlot = Arc<Mutex<Option<PlaybackReader<File>>>>;

pub enum Job {
    /// Write the capture into the file in the slot. The number is for the answer when the slot
    /// turns out to be empty.
    Capture(RecordingId),
    /// Play the recording in the play slot at this volume.
    Play {
        id: RecordingId,
        volume: VolumeLevel,
    },
}

/// What the thread works with besides its pool.
struct Links {
    events: SyncSender<Event>,
    audio: Sender<Order>,
    slot: Slot,
    play_slot: PlaySlot,
}

/// Starts the thread on core 0 (priority 8). The executor sends it jobs; the audio side of a
/// capture or a playback is started by this thread through `audio`.
pub fn spawn(
    events: SyncSender<Event>,
    audio: Sender<Order>,
    slot: Slot,
    play_slot: PlaySlot,
) -> Result<Sender<Job>, RuntimeError> {
    let (jobs, inbox) = mpsc::channel();
    let links = Links {
        events,
        audio,
        slot,
        play_slot,
    };
    spawn_thread(THREAD_NAME, THREAD_PRIORITY, THREAD_STACK, move || {
        serve(&inbox, &links);
    })?;
    Ok(jobs)
}

fn serve(inbox: &Receiver<Job>, links: &Links) {
    let mut stream = Stream {
        vfs: FatVfs::new(),
        pool: None,
    };
    // Allocated at boot, before any radio runs: with Wi-Fi up first the pool no longer fits.
    if let Err(e) = stream.pool() {
        log::error!("block pool not allocated at boot: {e}");
    }
    while let Ok(job) = inbox.recv() {
        let lines = match job {
            Job::Capture(id) => {
                let guard = BusyGuard::new().ok();
                let (event, report) = stream.capture(id, &links.audio, &links.slot, guard.as_ref());
                drop(guard);
                #[cfg(feature = "fieldlog")]
                if let Some(report) = &report {
                    note_capture(report);
                }
                if links.events.send(Event::Audio(event)).is_err() {
                    return;
                }
                report.map(|report| report.lines())
            }
            Job::Play { id, volume } => {
                let report = stream.play(id, volume, links);
                #[cfg(feature = "fieldlog")]
                if let Some(report) = &report {
                    note_play(report);
                }
                report.map(|r| r.lines())
            }
        };
        for line in lines.into_iter().flatten() {
            log::info!("{line}");
        }
    }
}

/// The field log gets the numbers of a capture that this thread already holds: after
/// the audio side stopped, never while it works.
#[cfg(feature = "fieldlog")]
fn note_capture(r: &CaptureReport) {
    use nota_core::fieldlog::Thread;
    use nota_platform::fieldlog;
    let mut stall = [0u32; BUCKETS_MS.len() + 1];
    for (slot, (a, c)) in stall
        .iter_mut()
        .zip(r.append.buckets.iter().zip(r.checkpoint.buckets))
    {
        *slot = a.saturating_add(c);
    }
    let longest = r.append.max.max(r.checkpoint.max);
    fieldlog::capture(
        r.overruns,
        u32::try_from(r.low_water).unwrap_or(u32::MAX),
        u32::try_from(millis(longest)).unwrap_or(u32::MAX),
        stall,
    );
    fieldlog::card_wrote(r.samples.saturating_mul(2));
    if r.write_failed {
        fieldlog::card_error(fieldlog::CardFault::Write);
    }
    fieldlog::stack(Thread::Stream, r.stack_min_free);
    fieldlog::stack(Thread::Audio, r.audio.stack_min_free);
}

#[cfg(feature = "fieldlog")]
fn note_play(r: &PlayReport) {
    use nota_core::fieldlog::Thread;
    use nota_platform::fieldlog;
    fieldlog::playback(r.audio.underruns);
    if r.facts.error.is_some() {
        fieldlog::card_error(fieldlog::CardFault::Read);
    }
    fieldlog::stack(Thread::Stream, r.stack_min_free);
}

struct Stream {
    vfs: FatVfs,
    pool: Option<Pool>,
}

/// The answer for a capture that could not be written at all: "cannot save".
fn failed(id: RecordingId) -> AudioEvent {
    AudioEvent::CaptureFinished {
        id,
        samples: 0,
        end: CaptureEnd::IoError,
        kept: false,
    }
}

impl Stream {
    /// The pool, allocated when the thread starts (internal RAM, kept); a failed start retries at the first job.
    fn pool(&mut self) -> Result<Pool, EspError> {
        if let Some(pool) = &self.pool {
            return Ok(pool.clone());
        }
        let before = sysinfo::memory();
        let size = K_BLOCK.get() as usize;
        let buffers = (0..K_POOL_BLOCKS)
            .map(|_| InternalBuffer::new(size))
            .collect::<Result<Vec<_>, _>>()?;
        let pool = BlockPool::new(buffers);
        let after = sysinfo::memory();
        log::info!(
            "block pool: {K_POOL_BLOCKS} x {size} B in internal RAM; free {} -> {} B, largest block {} -> {} B",
            before.internal_free,
            after.internal_free,
            before.internal_largest_block,
            after.internal_largest_block
        );
        self.pool = Some(pool.clone());
        Ok(pool)
    }

    /// One capture from the pool's opening to the closed file. The answer is returned, not sent,
    /// so that this thread's guard is gone before the application hears of the end.
    fn capture(
        &mut self,
        id: RecordingId,
        audio: &Sender<Order>,
        slot: &Slot,
        guard: Option<&BusyGuard>,
    ) -> (AudioEvent, Option<CaptureReport>) {
        let pending = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(Pending { file, free_bytes }) = pending else {
            log::error!("capture {} asked for without a file", id.number());
            return (failed(id), None);
        };
        let pool = match self.pool() {
            Ok(pool) => pool,
            Err(e) => {
                log::error!("capture pool not allocated: {e}");
                if let Err(e) = file.discard(&mut self.vfs) {
                    log::warn!("capture file not removed: {e}");
                }
                return (failed(id), None);
            }
        };
        if !pool.reopen() {
            log::error!("capture pool: blocks are still out from the last session");
        }
        let signal = CaptureSignal::new();
        let shared = SharedReport::default();
        let xts = XtsShare::begin();
        let mut writer = CaptureWriter::new(
            pool.clone(),
            signal.clone(),
            TimedFile::new(file),
            free_bytes,
        );
        let order = Order::Capture {
            pool: pool.clone(),
            signal: signal.clone(),
            report: Arc::clone(&shared),
        };
        if audio.send(order).is_err() {
            log::error!("audio thread is gone, the capture ends at once");
            signal.end(CaptureEnd::IoError);
            pool.close();
        }
        let mut free = FreeLog {
            at_start: free_bytes,
            ..FreeLog::default()
        };
        while writer.service_wait(WAIT) == WriterState::Running {
            if let Some(guard) = guard {
                guard.feed();
            }
            if writer.checkpoints() != free.checkpoints_seen {
                free.checkpoints_seen = writer.checkpoints();
                self.requery_free(&mut writer, &mut free);
            }
        }
        let blocks = writer.blocks_written();
        let checkpoints = writer.checkpoints();
        let write_failed = writer.has_failed();
        let end = signal.reason().unwrap_or(CaptureEnd::User);
        let TimedFile {
            file,
            append,
            checkpoint,
        } = writer.into_sink();
        let closing = Instant::now();
        let finished = file.finish(&mut self.vfs);
        let finish_ms = millis(closing.elapsed());
        let xts = xts.end();
        if let Some(e) = &finished.error {
            log::warn!("capture file not closed cleanly: {e}");
        }
        let event = AudioEvent::CaptureFinished {
            id: finished.id,
            samples: finished.samples,
            end,
            kept: finished.kept,
        };
        let audio_report = shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let memory = sysinfo::memory();
        let report = CaptureReport {
            id: finished.id,
            end,
            kept: finished.kept,
            samples: finished.samples,
            pool_blocks: pool.total(),
            low_water: pool.low_water(),
            overruns: pool.overruns(),
            blocks,
            checkpoints,
            write_failed,
            free,
            append,
            checkpoint,
            finish_ms,
            finish_error: finished.error.map(|e| e.to_string()),
            audio: audio_report,
            xts,
            stack_min_free: sysinfo::current_task().stack_min_free,
            heap_min_free: memory.internal_min_free,
            heap_largest_block: memory.internal_largest_block,
        };
        (event, Some(report))
    }
}

impl Stream {
    /// A fresh free-space measurement after a checkpoint: FatFs answers from its
    /// cached cluster count, so the cost is 0.07 ms and the arithmetic of the writer
    /// is corrected for cluster rounding. A failing query keeps the arithmetic.
    fn requery_free(
        &self,
        writer: &mut CaptureWriter<TimedFile, InternalBuffer>,
        free: &mut FreeLog,
    ) {
        let Some(bytes) = self.vfs.free_bytes() else {
            free.failed += 1;
            return;
        };
        writer.set_free_bytes(bytes);
        free.requeries += 1;
        free.last = Some(bytes);
    }
}

/// Blocks read before the `audio` thread is ordered to start: 1 s of audio, so the speaker never
/// starts on an empty pool (a start on a late reader would count an underrun). The reader runs
/// far ahead of the speaker, the rest of the pool fills while the first blocks play.
const PREFILL_BLOCKS: usize = 2;
/// How long the reader sleeps on a full pool before it looks again; a full pool is the normal
/// state of a playback, so this is only a safety net and no wake-up in practice.
const FULL_WAIT: Duration = Duration::from_secs(3600);

/// The answer for a playback that could not start: "cannot be played".
fn play_failed(events: &SyncSender<Event>) {
    if events
        .send(Event::Audio(AudioEvent::PlaybackFailed))
        .is_err()
    {
        log::error!("playback failure not delivered");
    }
}

impl Stream {
    /// One playback from the reader in the play slot to the end of the `audio` thread's side.
    /// `None` when it could not start (the application has been told).
    fn play(&mut self, id: RecordingId, volume: VolumeLevel, links: &Links) -> Option<PlayReport> {
        let started = Instant::now();
        let reader = links
            .play_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut reader) = reader else {
            log::error!("playback of {} asked for without a reader", id.number());
            play_failed(&links.events);
            return None;
        };
        let pool = match self.pool() {
            Ok(pool) => pool,
            Err(e) => {
                log::error!("playback pool not allocated: {e}");
                play_failed(&links.events);
                return None;
            }
        };
        if !pool.reopen() {
            log::error!("playback pool: blocks are still out from the last session");
        }
        let signal = PlaybackSignal::new();
        let link = Arc::new(PlayLink::default());
        let mut facts = ReadFacts::default();
        let xts = XtsShare::begin();

        for _ in 0..PREFILL_BLOCKS {
            let Some(block) = pool.take_free() else { break };
            if read_block(&mut reader, &pool, block, &signal, &mut facts) {
                break;
            }
        }
        facts.prefill_ms = millis(started.elapsed());
        let order = Order::Playback(PlayOrder {
            pool: pool.clone(),
            signal: signal.clone(),
            volume,
            link: Arc::clone(&link),
        });
        if links.audio.send(order).is_err() {
            log::error!("audio thread is gone, the playback ends at once");
            pool.close();
            play_failed(&links.events);
            return None;
        }

        while !pool.is_closed() {
            match pool.wait_free(FULL_WAIT) {
                Wait::Block(block) => {
                    if read_block(&mut reader, &pool, block, &signal, &mut facts) {
                        break;
                    }
                }
                Wait::Closed => break,
                Wait::Timeout => {}
            }
        }
        drop(reader);
        link.release_reader();
        let audio = link.wait_finished();
        let xts = xts.end();
        let memory = sysinfo::memory();
        Some(PlayReport {
            id,
            volume,
            facts,
            audio,
            xts,
            stack_min_free: sysinfo::current_task().stack_min_free,
            heap_min_free: memory.internal_min_free,
        })
    }
}

/// Reads the next block of the file into `block` and gives it to the session. `true` when the
/// file is read (the pool is closed then, so the session knows the data is over) or could not be
/// read (the signal is raised before the pool is closed). The watchdog is held for
/// the read only.
fn read_block(
    reader: &mut PlaybackReader<File>,
    pool: &Pool,
    mut block: Block<InternalBuffer>,
    signal: &PlaybackSignal,
    facts: &mut ReadFacts,
) -> bool {
    let guard = BusyGuard::new().ok();
    let started = Instant::now();
    let read = reader.read_block(block.spare_mut());
    facts.reads.note(started.elapsed());
    drop(guard);
    match read {
        Ok(0) => {
            pool.recycle(block);
            pool.close();
            true
        }
        Ok(n) => {
            block.set_len(n);
            pool.push_full(block);
            facts.blocks += 1;
            if reader.remaining_bytes() == 0 {
                pool.close();
                return true;
            }
            false
        }
        Err(e) => {
            facts.error = Some(e.to_string());
            pool.recycle(block);
            signal.fail();
            pool.close();
            true
        }
    }
}

/// What the reader saw during a playback.
#[derive(Debug, Clone, Default)]
struct ReadFacts {
    blocks: u32,
    reads: Timing,
    /// From the job's start to the order for the `audio` thread.
    prefill_ms: u64,
    error: Option<String>,
}

/// What a playback looked like from both threads, for the log (`KEY| value` lines).
#[derive(Debug, Clone)]
pub struct PlayReport {
    id: RecordingId,
    volume: VolumeLevel,
    facts: ReadFacts,
    audio: AudioPlayReport,
    xts: XtsShare,
    stack_min_free: u32,
    heap_min_free: usize,
}

impl PlayReport {
    pub fn lines(&self) -> Vec<String> {
        let rate = f64::from(nota_core::params::P_SAMPLE_RATE.get());
        let (r, a) = (&self.facts, &self.audio);
        let end = a.end.unwrap_or(PlayEnd::Failed);
        vec![
            format!(
                "PLAY| id={} end={end:?} volume={:?} seconds={:.2} position_samples={} written_frames={} underruns={} error={:?}",
                self.id.number(),
                self.volume,
                a.position_samples as f64 / rate,
                a.position_samples,
                a.written_frames,
                a.underruns,
                a.error
            ),
            format!(
                "PLAY| open_ms={} pauses={} pauses_with_rail_off={} volume_steps={}",
                a.open_ms, a.pauses, a.pauses_with_rail_off, a.volume_steps
            ),
            format!(
                "READ| blocks={} reads={} read_max_ms={} read_total_ms={} reads_over_{}ms={} read_hist_ms=[{}] prefill_ms={} reader_error={:?} reader_released={} reader_wait_ms={}",
                r.blocks,
                r.reads.count,
                millis(r.reads.max),
                millis(r.reads.total),
                millis(SLOW_WRITE),
                r.reads.slow,
                r.reads.histogram(),
                r.prefill_ms,
                r.error,
                a.reader_released,
                a.reader_wait_ms
            ),
            format!(
                "GAP| longest_gap_ms={} gaps_over_40ms={} stream_errors={}",
                a.longest_gap_ms, a.slow_gaps, a.stream_errors
            ),
            self.xts.line(),
            format!(
                "MEM| stream_stack_min_free={} audio_stack_min_free={} heap_min_free={}",
                self.stack_min_free, a.stack_min_free, self.heap_min_free
            ),
        ]
    }
}

/// The encrypted card layer's counters over one capture or playback, with its wall time: the time the AES took against
/// the time the job ran. The layer's counters are shared, so the `store` thread's card work in the same time counts too.
#[derive(Debug, Clone, Copy)]
pub struct XtsShare {
    stats: Stats,
    wall: Duration,
}

/// The counters of a job that is still running: [`XtsShare::begin`] clears the layer's counters.
struct XtsStarted(Instant);

impl XtsShare {
    fn begin() -> XtsStarted {
        cryptdisk::take_stats();
        XtsStarted(Instant::now())
    }

    /// `XTS|` with the bytes, the card's and the cipher's microseconds of each direction and the cipher's share in per mille.
    fn line(&self) -> String {
        let (r, w) = (&self.stats.read, &self.stats.write);
        let wall_us = u64::try_from(self.wall.as_micros())
            .unwrap_or(u64::MAX)
            .max(1);
        format!(
            "XTS| wall_ms={} read_bytes={} read_card_us={} read_cipher_us={} write_bytes={} write_card_us={} write_cipher_us={} errors={} cipher_permille={}",
            wall_us / 1000,
            r.bytes,
            r.card_us,
            r.cipher_us,
            w.bytes,
            w.card_us,
            w.cipher_us,
            r.errors + w.errors,
            (r.cipher_us + w.cipher_us).saturating_mul(1000) / wall_us
        )
    }
}

impl XtsStarted {
    fn end(self) -> XtsShare {
        XtsShare {
            stats: cryptdisk::take_stats(),
            wall: self.0.elapsed(),
        }
    }
}

/// The free-space facts of one capture, for the log.
#[derive(Debug, Clone, Copy, Default)]
pub struct FreeLog {
    /// What the store read when the file was created.
    pub at_start: u64,
    /// The last re-query at a checkpoint.
    pub last: Option<u64>,
    pub requeries: u32,
    pub failed: u32,
    checkpoints_seen: u32,
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// How long the calls of one kind took.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    pub count: u32,
    pub total: Duration,
    pub max: Duration,
    /// Calls slower than [`SLOW_WRITE`].
    pub slow: u32,
    /// How many calls took at most [`BUCKETS_MS`] each, and the last entry how many took longer.
    pub buckets: [u32; BUCKETS_MS.len() + 1],
}

/// Upper edges of the histogram of call times, in milliseconds (the stall histogram).
const BUCKETS_MS: [u64; 5] = [5, 10, 20, 30, 50];

impl Timing {
    fn note(&mut self, took: Duration) {
        self.count += 1;
        self.total += took;
        self.max = self.max.max(took);
        self.slow += u32::from(took > SLOW_WRITE);
        let ms = millis(took);
        let bucket = BUCKETS_MS.iter().position(|&edge| ms <= edge);
        self.buckets[bucket.unwrap_or(BUCKETS_MS.len())] += 1;
    }

    /// The histogram as `<=5:n <=10:n ... >50:n` for the log.
    pub fn histogram(&self) -> String {
        let mut text = String::new();
        for (edge, n) in BUCKETS_MS.iter().zip(self.buckets) {
            text.push_str(&format!("<={edge}:{n} "));
        }
        text.push_str(&format!(
            ">{}:{}",
            BUCKETS_MS[BUCKETS_MS.len() - 1],
            self.buckets[BUCKETS_MS.len()]
        ));
        text
    }
}

/// The recording file with a stopwatch on every card write.
struct TimedFile {
    file: CaptureFile<File>,
    append: Timing,
    checkpoint: Timing,
}

impl TimedFile {
    fn new(file: CaptureFile<File>) -> TimedFile {
        TimedFile {
            file,
            append: Timing::default(),
            checkpoint: Timing::default(),
        }
    }
}

impl CaptureSink for TimedFile {
    fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
        let started = Instant::now();
        let result = CaptureSink::append(&mut self.file, pcm);
        self.append.note(started.elapsed());
        result
    }

    fn checkpoint(&mut self) -> io::Result<()> {
        let started = Instant::now();
        let result = CaptureSink::checkpoint(&mut self.file);
        self.checkpoint.note(started.elapsed());
        result
    }

    fn written(&self) -> u64 {
        CaptureSink::written(&self.file)
    }
}

/// What a capture looked like from both threads, for the log (`KEY| value` lines, one fact each).
#[derive(Debug, Clone)]
pub struct CaptureReport {
    pub id: RecordingId,
    pub end: CaptureEnd,
    pub kept: bool,
    pub samples: u64,
    pub pool_blocks: usize,
    /// The fewest free blocks seen (of `pool_blocks`): how close the card came to stalling it.
    pub low_water: usize,
    pub overruns: u32,
    pub blocks: u64,
    pub checkpoints: u32,
    pub write_failed: bool,
    pub free: FreeLog,
    pub append: Timing,
    pub checkpoint: Timing,
    pub finish_ms: u64,
    pub finish_error: Option<String>,
    pub audio: AudioReport,
    pub xts: XtsShare,
    pub stack_min_free: u32,
    pub heap_min_free: usize,
    pub heap_largest_block: usize,
}

impl CaptureReport {
    /// Samples the codec should have delivered in the steady part of the capture, minus what it
    /// did deliver, in milliseconds: about zero when no sample was lost (see
    /// [`AudioReport::steady_ms`]).
    pub fn shortfall_ms(&self) -> i64 {
        let per_ms = i64::from(nota_core::params::P_SAMPLE_RATE.get()) / 1000;
        (self.audio.steady_ms as i64 * per_ms - self.audio.steady_samples as i64) / per_ms
    }

    /// The pre-roll ring of a record wake at its hand-over: what a board run reads for the
    /// ring's span (`held_ms`) and for samples pushed out before the capture took it.
    fn preroll_line(&self) -> String {
        match self.audio.preroll {
            Some(p) => format!(
                "PRE| read={} held={} held_ms={} overwritten={}",
                p.read,
                p.held,
                p.held as u64 * 1000 / u64::from(nota_core::params::P_SAMPLE_RATE.get()),
                p.overwritten
            ),
            None => "PRE| none".to_string(),
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let rate = f64::from(nota_core::params::P_SAMPLE_RATE.get());
        let (a, c, m) = (&self.append, &self.checkpoint, &self.audio);
        vec![
            format!(
                "CAP| id={} end={:?} kept={} samples={} seconds={:.2}",
                self.id.number(),
                self.end,
                self.kept,
                self.samples,
                self.samples as f64 / rate
            ),
            format!(
                "POOL| blocks={} low_water={} overruns={} blocks_written={} checkpoints={} write_failed={}",
                self.pool_blocks,
                self.low_water,
                self.overruns,
                self.blocks,
                self.checkpoints,
                self.write_failed
            ),
            format!(
                "FREE| at_start={} last_requery={:?} requeries={} failed={}",
                self.free.at_start, self.free.last, self.free.requeries, self.free.failed
            ),
            format!(
                "CARD| appends={} append_max_ms={} append_total_ms={} appends_over_{}ms={} append_hist_ms=[{}] checkpoints={} checkpoint_max_ms={} finish_ms={} finish_error={:?}",
                a.count,
                millis(a.max),
                millis(a.total),
                millis(SLOW_WRITE),
                a.slow,
                a.histogram(),
                c.count,
                millis(c.max),
                self.finish_ms,
                self.finish_error
            ),
            format!(
                "MIC| open_ms={} reads={} samples_read={} kept_samples={} discarded_samples={} wall_ms={} steady_ms={} steady_samples={} shortfall_ms={}",
                m.open_ms,
                m.reads,
                m.samples_read,
                m.kept_samples,
                m.discarded_samples,
                m.wall_ms,
                m.steady_ms,
                m.steady_samples,
                self.shortfall_ms()
            ),
            format!(
                "MIC| longest_gap_ms={} gaps_over_40ms={} stream_errors={} start_event_lost={} error={:?}",
                m.longest_gap_ms, m.slow_gaps, m.stream_errors, m.started_lost, m.error
            ),
            self.preroll_line(),
            self.xts.line(),
            format!(
                "MEM| stream_stack_min_free={} audio_stack_min_free={} heap_min_free={} heap_largest_block={}",
                self.stack_min_free, m.stack_min_free, self.heap_min_free, self.heap_largest_block
            ),
        ]
    }
}
