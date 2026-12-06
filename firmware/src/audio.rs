// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `audio` thread: the codec, the confirmation tones and the audio
//! side of a capture. It runs on core 1 at priority 18 and touches only RAM and the codec: the
//! card is the `stream` thread's business, the blocks travel through the shared [`BlockPool`].
//!
//! The thread sleeps on its order channel and never wakes by itself. A capture is
//! one work step: the codec opens, the start tone plays while the microphone is read and
//! discarded (the warm-up of [`CaptureSession`]), then every read of 20 ms goes into the
//! pool until the session ends, for whatever reason. Between two reads it looks at the order
//! channel, so a stop request is found within 20 ms. **Nothing in the loop logs, formats or
//! allocates** (AGENTS.md §5): the facts of the run are collected in an [`AudioReport`] and
//! handed over before the pool is closed, so that the `stream` thread can log them afterwards.
//! `nota_sim::World::audio_tick` is the host model of this loop.
//!
//! The codec object and the tones are created on first use, so the pool and the DMA buffers do
//! not exist while the time sync runs.
//!
//! The instant record (a wake with A held) starts this thread earlier than `runtime` does:
//! [`EarlyHandle::start`] is called by the wake gate at its first reading of A alone down, and
//! the thread opens the codec at once and reads the microphone into a [`PrerollRing`]. The gate
//! drops the handle for a tap (the thread closes the codec and ends; [`EarlyHandle::discard`]
//! waits for that), or calls [`EarlyHandle::keep`] for the hold; `spawn` then hands the thread the
//! rest of a worker and it goes on as the `audio` thread. While the ring is alive the worker
//! keeps reading between orders (the I2S ring holds only 90 ms), the capture hands the ring over
//! to its session with no start tone and no warm-up, and the ring ends by itself when no capture
//! asks for it within [`GIVE_UP`] or any other order comes. The tones are then computed after
//! the capture, not before the codec opens.
//!
//! A playback is one work step as well, driven by an order from the `stream` thread, which
//! has put the first blocks of the file into the pool: the thread opens the output, writes one
//! chunk of 20 ms at a time from the [`PlaybackSession`] and looks at the order channel between
//! two chunks (pause, resume, volume, stop). A pause closes the output and blocks on the order
//! channel without a timer or a watchdog subscription, so a paused playback wakes nothing. At the
//! end, for whatever reason, the session's block goes back to the pool, the pool is closed, and
//! the answer to the application is sent **after** the `stream` thread has said that the file is
//! closed (the app deletes a file only after `Stopped`). Nothing in the loop logs,
//! formats or allocates; the facts go into a [`PlayReport`] that the `stream` thread logs.
//! `nota_sim::World::play_tick` is the host model of this loop.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use esp_idf_svc::hal::cpu::Core;
use nota_audio::{
    preroll_samples, tone, warm_samples, AudioError, BlockPool, CaptureSession, CaptureSignal,
    LevelMeter, PcmSink, PcmSource, Phase, PlaybackError, PlaybackEvent, PlaybackSession,
    PlaybackSignal, PrerollRing, PrerollStats, CHUNK_SAMPLES,
};
use nota_core::app::{AudioCmd, AudioEvent};
use nota_core::{CaptureEnd, Event, ToneKind, VolumeLevel};
use nota_platform::audio::{CodecSink, CodecSource, PlatformAudio};
use nota_platform::i2c::Bus;
use nota_platform::memory::{InternalBuffer, InternalSamples};
use nota_platform::sysinfo;
use nota_platform::wdt::BusyGuard;

use crate::runtime::{spawn_on, RuntimeError};

const THREAD_NAME: &std::ffi::CStr = c"audio";
const THREAD_PRIORITY: u8 = 18;
/// Measured with the codec created on this thread, two captures and the saved
/// tone: never below 9 144 B free of 12 KiB, so 6 KiB kept about 3 KB. The
/// pre-roll ring adds its 640 B ramp table to the worker's frame, and a hand-over moves the ring
/// once: 8 KiB, to be read again from the `audio: stack never below` line of a record wake.
const THREAD_STACK: usize = 8 * 1024;
/// How long the pre-roll ring lives after the hold was decided while no capture asks for it
/// (the file is created after the card is up, about 0.7 s): then the codec closes.
const GIVE_UP: Duration = Duration::from_secs(3);
/// Chunks of the start tone of a record wake (the tone is made a chunk at a time, in step with the
/// reads); `FLUSH_CHUNKS` of silence follow, as in a capture that plays the tone first.
fn start_tone_chunks() -> usize {
    nota_audio::sine_tone_len().div_ceil(CHUNK)
}
/// How long the gate waits for the codec to be closed after a tap, before it sleeps.
const DISCARD_WAIT: Duration = Duration::from_secs(2);

/// Samples per read and per write: 20 ms.
const CHUNK: usize = CHUNK_SAMPLES;
const SILENCE: [i16; CHUNK] = [0; CHUNK];
/// Chunks of silence written after the start tone while the microphone is read (8 tone
/// chunks + 5 flush + 7 guard = the 400 ms of the warm-up; the guard chunks are the rest).
const FLUSH_CHUNKS: usize = 5;
/// Chunks of silence written after a playback sound: at least the ring (1 440 frames) plus 240
/// frames, so that nothing but zeros is left when the output stops.
const PLAY_FLUSH_CHUNKS: usize = 6;
/// A gap between two reads of the microphone longer than this is counted as slow (the ring holds
/// 90 ms).
const SLOW_GAP: Duration = Duration::from_millis(40);
/// How long the end of a playback waits for the `stream` thread to close the file: a block read
/// takes tens of milliseconds, so this only runs out when that thread is stuck.
const READER_WAIT: Duration = Duration::from_secs(3);

/// The block pool of the device: internal, DMA-capable RAM.
pub type Pool = BlockPool<InternalBuffer>;

/// What the `audio` thread is asked to do.
pub enum Order {
    /// A command of the application (`StartCapture` is not among them: it goes through the
    /// `stream` thread, which owns the file).
    Command(AudioCmd),
    /// A capture: the `stream` thread has opened its side of this pool and signal.
    Capture {
        pool: Pool,
        signal: CaptureSignal,
        report: SharedReport,
    },
    /// A playback: the `stream` thread has opened its side of this pool and signal and has put
    /// the first blocks of the file into the pool.
    Playback(PlayOrder),
    /// The sleep sequence: a pre-roll ring that nobody took is dropped and the codec closed (the
    /// sequence then looks at the rail). No answer; with no ring it does nothing.
    Release,
}

/// What the `audio` thread needs for one playback.
pub struct PlayOrder {
    pub pool: Pool,
    pub signal: PlaybackSignal,
    pub volume: VolumeLevel,
    pub link: Arc<PlayLink>,
}

/// How a playback ended, as the audio side saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayEnd {
    /// The file was played to the end, with the tail silence.
    Ended,
    /// The application stopped it.
    Stopped,
    /// The reader or the speaker failed.
    Failed,
}

/// The facts of one playback as the audio side saw them.
#[derive(Debug, Clone, Default)]
pub struct PlayReport {
    pub end: Option<PlayEnd>,
    /// The codec open (rail, I2S, codec), as the adapter measured it.
    pub open_ms: u64,
    /// The samples of the file that were played.
    pub position_samples: u64,
    /// Frames written to the speaker, fades and silence included.
    pub written_frames: u64,
    /// Chunks the reader was too late for (the speaker got silence).
    pub underruns: u32,
    pub pauses: u32,
    /// Pauses after which the codec was closed and the audio rail pin read high (off).
    pub pauses_with_rail_off: u32,
    pub volume_steps: u32,
    /// The longest time between two chunks, and how often it was over [`SLOW_GAP`] (the ring
    /// holds 90 ms).
    pub longest_gap_ms: u64,
    pub slow_gaps: u32,
    pub stream_errors: u32,
    /// How long the audio side waited for the `stream` thread to close the file.
    pub reader_wait_ms: u64,
    pub reader_released: bool,
    pub stack_min_free: u32,
    pub error: Option<PlaybackError>,
}

#[derive(Default)]
struct LinkState {
    reader_released: bool,
    finished: Option<PlayReport>,
}

/// The hand-shake between the two threads of a playback: the `stream` thread says that the file
/// is closed, the `audio` thread says that the output is closed and hands over its report.
#[derive(Default)]
pub struct PlayLink {
    state: Mutex<LinkState>,
    changed: Condvar,
}

impl PlayLink {
    fn lock(&self) -> std::sync::MutexGuard<'_, LinkState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reader is dropped and its file is closed (`stream` thread).
    pub fn release_reader(&self) {
        self.lock().reader_released = true;
        self.changed.notify_all();
    }

    /// Waits for [`PlayLink::release_reader`]; `false` when `timeout` passed first.
    fn wait_reader_released(&self, timeout: Duration) -> bool {
        let state = self.lock();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |s| !s.reader_released)
            .unwrap_or_else(PoisonError::into_inner);
        state.reader_released
    }

    /// The output is closed and the answer is about to go out (`audio` thread).
    fn finish(&self, report: PlayReport) {
        self.lock().finished = Some(report);
        self.changed.notify_all();
    }

    /// Waits until the audio side is done and returns its report (`stream` thread). The wait has
    /// no limit: a paused playback may last as long as the device stays awake.
    pub fn wait_finished(&self) -> PlayReport {
        let state = self.lock();
        let mut state = self
            .changed
            .wait_while(state, |s| s.finished.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        state.finished.take().unwrap_or_default()
    }
}

/// The facts of one capture as the audio side saw them.
#[derive(Debug, Clone, Default)]
pub struct AudioReport {
    /// The codec open (rail, I2S, codec, both ports), as the adapter measured it.
    pub open_ms: u64,
    pub reads: u32,
    /// Samples the codec delivered, the warm-up included.
    pub samples_read: u64,
    pub kept_samples: u64,
    pub discarded_samples: u64,
    /// From the first read to the last one.
    pub wall_ms: u64,
    /// From the read that ended the warm-up to the last one, and the samples read in that time
    /// (after the stale frames of the ring are gone the reads are paced by the microphone, so
    /// the two agree unless samples were lost).
    pub steady_ms: u64,
    pub steady_samples: u64,
    pub longest_gap_ms: u64,
    pub slow_gaps: u32,
    pub stream_errors: u32,
    pub stack_min_free: u32,
    /// `CaptureStarted` could not be queued (the event channel was full).
    pub started_lost: bool,
    /// What the pre-roll ring had seen when it was handed over (a record wake only).
    pub preroll: Option<PrerollStats>,
    pub error: Option<AudioError>,
}

/// Filled by the audio thread before it closes the pool; read by the stream thread after.
pub type SharedReport = Arc<Mutex<AudioReport>>;

/// Starts the thread on core 1. `volume` is the stored playback level, used for the tones;
/// `meter` is the level of the capture, which the `app` thread reads at the recording tick.
pub fn spawn(
    bus: Arc<Bus>,
    volume: VolumeLevel,
    events: SyncSender<Event>,
    meter: LevelMeter,
    early: Option<EarlyHandle>,
) -> Result<Sender<Order>, RuntimeError> {
    let (orders, inbox) = mpsc::channel();
    let hand = Hand {
        orders: inbox,
        events,
        volume,
        meter,
    };
    // The early thread is the worker's thread already; if it is gone (the codec did not open and
    // the handle was dropped on the way) the hand comes back in the error and a new one starts.
    let hand = match early {
        Some(early) => match early.hands.send(hand) {
            Ok(()) => return Ok(orders),
            Err(mpsc::SendError(hand)) => hand,
        },
        None => hand,
    };
    spawn_on(
        Core::Core1,
        THREAD_NAME,
        THREAD_PRIORITY,
        THREAD_STACK,
        move || {
            Worker {
                bus: &bus,
                events: hand.events,
                orders: hand.orders,
                deferred: VecDeque::new(),
                tones: Some(Tones::new()),
                volume: hand.volume,
                meter: hand.meter,
                ports: None,
                early: None,
            }
            .run();
        },
    )?;
    Ok(orders)
}

/// What a worker needs besides the bus, sent to the early thread by [`spawn`].
struct Hand {
    orders: Receiver<Order>,
    events: SyncSender<Event>,
    volume: VolumeLevel,
    meter: LevelMeter,
}

/// The wake gate's side of the early thread. Dropping it (a tap, a failed boot) closes the codec;
/// [`EarlyHandle::discard`] also waits for that.
pub struct EarlyHandle {
    bus: Arc<Bus>,
    keeps: Sender<VolumeLevel>,
    hands: Sender<Hand>,
    /// Disconnects when the thread has ended (it holds the other end).
    done: Receiver<()>,
}

impl EarlyHandle {
    /// The I2C bus and a thread that opens the codec and reads into the ring; `None` when either
    /// fails (the boot then goes the usual way).
    pub fn start() -> Option<EarlyHandle> {
        let bus = match Bus::new(true) {
            Ok(bus) => Arc::new(bus),
            Err(e) => {
                log::error!("early audio: bus not up: {e}");
                return None;
            }
        };
        let (keeps, keeps_in) = mpsc::channel();
        let (hands, hands_in) = mpsc::channel();
        let (finished, done) = mpsc::channel::<()>();
        let thread_bus = Arc::clone(&bus);
        let spawned = spawn_on(
            Core::Core1,
            THREAD_NAME,
            THREAD_PRIORITY,
            THREAD_STACK,
            move || {
                early_thread(&thread_bus, &keeps_in, &hands_in);
                drop(finished);
            },
        );
        if let Err(e) = spawned {
            log::error!("early audio: thread not started: {e}");
            return None;
        }
        Some(EarlyHandle {
            bus,
            keeps,
            hands,
            done,
        })
    }

    /// The bus the boot goes on with: the codec's thread uses it already.
    pub fn bus(&self) -> Arc<Bus> {
        Arc::clone(&self.bus)
    }

    /// The hold was decided: the ring is wanted (it gives up after [`GIVE_UP`] otherwise), and the
    /// start tone plays at `volume` while the microphone goes on.
    pub fn keep(&self, volume: VolumeLevel) {
        if self.keeps.send(volume).is_err() {
            log::warn!("early audio: the thread is gone, nothing to keep");
        }
    }

    /// The tap: the ring is dropped unseen and the codec closed before this returns (or
    /// [`DISCARD_WAIT`] has passed), so that the sleep that follows finds the rail off.
    pub fn discard(self) {
        let EarlyHandle {
            keeps, hands, done, ..
        } = self;
        drop((keeps, hands));
        // `recv` ends with an error when the thread dropped its sender, which is what is waited for.
        let _ = done.recv_timeout(DISCARD_WAIT);
    }
}

/// The microphone before the hold is decided: the ring and the buffer one read goes through.
struct Early {
    ring: Ring,
    rx: [i16; CHUNK],
    /// When the hold was decided.
    kept_at: Option<Instant>,
    /// The start tone, from the hold's decision on.
    tone: Option<ToneRun>,
    /// The chunk of the tone being written.
    tx: [i16; CHUNK],
}

/// Where the start tone of a record wake is: the next chunk, counting the silence after the tone.
struct ToneRun {
    next: usize,
    volume: VolumeLevel,
}

type Ring = PrerollRing<InternalSamples>;

/// The early thread (core 1, the audio thread's priority): codec open, reads into the ring, and
/// from the hand on the audio thread of the runtime. Ends when the handle is dropped before.
fn early_thread(bus: &Bus, keeps: &Receiver<VolumeLevel>, hands: &Receiver<Hand>) {
    let mut ports = None;
    let mut early = open_early(bus, &mut ports);
    let mut guard = BusyGuard::new().ok();
    let hand = loop {
        if let Ok(volume) = keeps.try_recv() {
            if let Some(early) = early.as_mut() {
                early.kept_at.get_or_insert_with(Instant::now);
                early.tone = Some(ToneRun { next: 0, volume });
            }
        }
        // A ring that is gone leaves nothing to read: wait for the hand without the watchdog.
        let next = if early.is_some() {
            hands.try_recv()
        } else {
            guard = None;
            hands.recv().map_err(|_| TryRecvError::Disconnected)
        };
        match next {
            Ok(hand) => break hand,
            Err(TryRecvError::Disconnected) => {
                release(&mut ports, &mut early);
                return;
            }
            Err(TryRecvError::Empty) => {}
        }
        if let Some(guard) = guard.as_ref() {
            guard.feed();
        }
        pump(&mut ports, &mut early);
    };
    drop(guard);
    let tones = early.is_none().then(Tones::new);
    Worker {
        bus,
        events: hand.events,
        orders: hand.orders,
        deferred: VecDeque::new(),
        tones,
        volume: hand.volume,
        meter: hand.meter,
        ports,
        early,
    }
    .run();
}

/// The ring's storage, then the codec; `None` (nothing is left open) when either fails.
fn open_early<'b>(bus: &'b Bus, ports: &mut Option<Ports<'b>>) -> Option<Box<Early>> {
    let storage = InternalSamples::new(preroll_samples())
        .inspect_err(|e| log::error!("early audio: ring not allocated: {e}"))
        .ok()?;
    // Built before the codec opens: the ring computes its fade ramp, which must not hold up the
    // first read.
    let early = Box::new(Early {
        ring: PrerollRing::new(storage),
        rx: [0; CHUNK],
        kept_at: None,
        tone: None,
        tx: [0; CHUNK],
    });
    let started = ports_of(ports, bus).and_then(|p| p.source.start());
    if let Err(e) = started {
        log::warn!("early audio: the codec did not open ({e:?})");
        return None;
    }
    Some(early)
}

/// One read of 20 ms into the ring. A microphone that fails, or a ring nobody took in
/// [`GIVE_UP`], ends it and closes the codec. Nothing here allocates; the one line is logged
/// after the codec is closed.
fn pump(ports: &mut Option<Ports<'_>>, early: &mut Option<Box<Early>>) {
    let (Some(p), Some(e)) = (ports.as_mut(), early.as_mut()) else {
        return;
    };
    if e.kept_at.is_some_and(|at| at.elapsed() > GIVE_UP) {
        release(ports, early);
        log::warn!("early audio: no capture asked for the ring, the codec is closed");
        return;
    }
    tone_step(p, e);
    match p.source.read(&mut e.rx) {
        Ok(n) => e.ring.push(&e.rx[..n]),
        Err(err) => {
            release(ports, early);
            log::warn!("early audio: the microphone failed ({err:?}), the ring is dropped");
        }
    }
}

/// One chunk of the start tone, written before the read that follows it: the speaker opens at the
/// first, the tone is made a chunk at a time (the sine is in `f64`, a whole tone would hold the
/// reads up) and the silence after it lets the output end on zeros. A speaker that fails ends the
/// tone, not the ring.
fn tone_step(p: &mut Ports<'_>, e: &mut Early) {
    let Some(run) = e.tone.as_mut() else {
        return;
    };
    let started = run.next > 0 || p.sink.start(run.volume).is_ok();
    let written = started && {
        if run.next < start_tone_chunks() {
            nota_audio::sine_tone_chunk(ToneKind::Start, run.next * CHUNK, &mut e.tx);
        } else {
            e.tx = SILENCE;
        }
        p.sink.write(&e.tx).is_ok()
    };
    run.next += 1;
    if !written || run.next == start_tone_chunks() + FLUSH_CHUNKS {
        p.sink.stop();
        e.tone = None;
        if !written {
            log::warn!("early audio: the start tone was not played");
        }
    }
}

/// Drops the ring unseen and stops the microphone (the codec closes with its last port); a start
/// tone under way stops with it.
fn release(ports: &mut Option<Ports<'_>>, early: &mut Option<Box<Early>>) {
    if let Some(e) = early.take() {
        if let Some(p) = ports.as_mut() {
            if e.tone.is_some() {
                p.sink.stop();
            }
            p.source.stop();
        }
    }
}

struct Ports<'b> {
    audio: PlatformAudio<'b>,
    source: CodecSource<'b>,
    sink: CodecSink<'b>,
}

/// The tones, computed once before any codec use (a per-sample sine on a work step would delay the
/// tone), padded to whole chunks. The reminder bell (11 200 samples, 22 KB) is computed when the
/// first reminder asks for it: no capture pays for it, and nothing keeps the RAM before then. The
/// low-battery warning (about 11 KB) is computed the same way when it first plays.
struct Tones {
    start: Vec<i16>,
    saved: Vec<i16>,
    reminder: Option<Vec<i16>>,
    low_battery: Option<Vec<i16>>,
}

impl Tones {
    fn new() -> Tones {
        Tones {
            start: padded(tone(ToneKind::Start)),
            saved: padded(tone(ToneKind::Saved)),
            reminder: None,
            low_battery: None,
        }
    }

    fn of(&mut self, kind: ToneKind) -> &[i16] {
        match kind {
            ToneKind::Start => &self.start,
            ToneKind::Saved => &self.saved,
            ToneKind::Reminder => self
                .reminder
                .get_or_insert_with(|| padded(tone(ToneKind::Reminder))),
            ToneKind::LowBattery => self
                .low_battery
                .get_or_insert_with(|| padded(tone(ToneKind::LowBattery))),
        }
    }
}

fn padded(mut samples: Vec<i16>) -> Vec<i16> {
    samples.resize(samples.len().div_ceil(CHUNK) * CHUNK, 0);
    samples
}

struct Worker<'b> {
    bus: &'b Bus,
    events: SyncSender<Event>,
    orders: Receiver<Order>,
    /// Orders that arrived during a capture and are not for it (none are expected).
    deferred: VecDeque<Order>,
    /// Computed before the first codec use, except at a record wake, where the codec is open
    /// before the thread is a worker: then after the capture (a per-sample sine must not hold
    /// the microphone up).
    tones: Option<Tones>,
    volume: VolumeLevel,
    meter: LevelMeter,
    ports: Option<Ports<'b>>,
    /// The pre-roll ring of a record wake until the capture takes it.
    early: Option<Box<Early>>,
}

/// The codec adapters, created on first use.
fn ports_of<'a, 'b>(
    slot: &'a mut Option<Ports<'b>>,
    bus: &'b Bus,
) -> Result<&'a mut Ports<'b>, AudioError> {
    if slot.is_none() {
        let audio = PlatformAudio::new(bus).map_err(|e| {
            log::error!("audio: {e}");
            AudioError::Open
        })?;
        let (source, sink) = (audio.source(), audio.sink());
        *slot = Some(Ports {
            audio,
            source,
            sink,
        });
    }
    slot.as_mut().ok_or(AudioError::Open)
}

impl Worker<'_> {
    fn run(&mut self) {
        while let Some(order) = self.next_order() {
            let mut guard = BusyGuard::new().ok();
            match order {
                Order::Command(cmd) => self.command(cmd),
                Order::Capture {
                    pool,
                    signal,
                    report,
                } => self.capture(pool, signal, &report, guard.as_ref()),
                Order::Playback(order) => {
                    release(&mut self.ports, &mut self.early);
                    self.playback(order, &mut guard);
                }
                Order::Release => release(&mut self.ports, &mut self.early),
            }
            trace!(
                "       audio: stack never below {} B free",
                sysinfo::current_task().stack_min_free
            );
            drop(guard);
        }
        log::error!("all order senders are gone, the audio thread ends");
    }

    fn next_order(&mut self) -> Option<Order> {
        if let Some(order) = self.deferred.pop_front() {
            return Some(order);
        }
        if self.early.is_none() {
            return self.orders.recv().ok();
        }
        self.next_order_reading()
    }

    /// Waits for an order while the microphone keeps filling the ring (the I2S ring holds 90 ms,
    /// so the thread cannot sleep on the channel). The ring may end meanwhile; then it sleeps.
    fn next_order_reading(&mut self) -> Option<Order> {
        let guard = BusyGuard::new().ok();
        while self.early.is_some() {
            match self.orders.try_recv() {
                Ok(order) => {
                    if matches!(order, Order::Capture { .. }) {
                        self.finish_tone();
                    }
                    return Some(order);
                }
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {}
            }
            if let Some(guard) = guard.as_ref() {
                guard.feed();
            }
            pump(&mut self.ports, &mut self.early);
        }
        drop(guard);
        self.orders.recv().ok()
    }

    /// A capture asked for the ring while the start tone is still under way: the rest of the tone
    /// plays, the reads going into the ring meanwhile, so the capture finds the output closed.
    fn finish_tone(&mut self) {
        while self.early.as_ref().is_some_and(|e| e.tone.is_some()) {
            pump(&mut self.ports, &mut self.early);
        }
    }

    fn answer(&self, event: AudioEvent) {
        if self.events.send(Event::Audio(event)).is_err() {
            log::error!("audio answer {event:?} not delivered");
        }
    }

    fn command(&mut self, cmd: AudioCmd) {
        match cmd {
            AudioCmd::Tone(kind) => {
                self.play_tone(kind);
                self.answer(AudioEvent::ToneDone);
            }
            AudioCmd::Stop => self.answer(AudioEvent::Stopped),
            AudioCmd::SetVolume(level) => self.volume = level,
            // the file ended a moment before the press: nothing plays any more
            AudioCmd::Pause | AudioCmd::Resume => {}
            AudioCmd::StopCapture(_) => log::warn!("stop asked for, but no capture runs"),
            AudioCmd::StartCapture { .. } | AudioCmd::StartPlayback { .. } => {
                log::error!("{cmd:?} reached the audio thread without the stream thread");
            }
        }
    }

    fn play_tone(&mut self, kind: ToneKind) {
        release(&mut self.ports, &mut self.early);
        let volume = self.volume;
        let Worker {
            bus, tones, ports, ..
        } = self;
        let tones = tones.get_or_insert_with(Tones::new);
        let played = ports_of(ports, bus).and_then(|p| play(&mut p.sink, volume, tones.of(kind)));
        if let Err(e) = played {
            log::warn!("tone {kind:?} not played: {e}");
        }
    }

    /// One capture, start to end (the start and stop sequences). Whatever happens, the
    /// session ends with `finish`, which hands the partial block over and closes the pool, so the
    /// writer always completes; a failure raises `IoError` first.
    fn capture(
        &mut self,
        pool: Pool,
        signal: CaptureSignal,
        shared: &SharedReport,
        guard: Option<&BusyGuard>,
    ) {
        // A ring handed over has skipped the settling already and no tone plays; without one the
        // tone is the usual warm-up.
        let ring = self.early.take().map(|early| early.ring);
        let warm = match ring {
            Some(_) => 0,
            None => warm_samples(self.tones().start.len()),
        };
        let mut session =
            CaptureSession::new(pool, signal.clone(), warm).with_meter(self.meter.clone());
        let mut report = AudioReport::default();
        if let Err(e) = self.record(&mut session, &mut report, guard, ring) {
            signal.end(CaptureEnd::IoError);
            report.error = Some(e);
        }
        report.kept_samples = session.kept_samples();
        report.discarded_samples = session.discarded_samples();
        report.stack_min_free = sysinfo::current_task().stack_min_free;
        *shared.lock().unwrap_or_else(PoisonError::into_inner) = report;
        session.finish();
        if let Some(p) = self.ports.as_mut() {
            p.sink.stop();
            p.source.stop();
        }
        // After the capture, so that the saved tone finds them ready (see `Worker::tones`).
        self.tones();
    }

    fn tones(&mut self) -> &mut Tones {
        self.tones.get_or_insert_with(Tones::new)
    }

    /// The real-time part: open, tone, read, push, until the session says `Draining`. A `ring`
    /// of a record wake is handed to the session first, and no tone plays.
    fn record(
        &mut self,
        session: &mut CaptureSession<InternalBuffer>,
        report: &mut AudioReport,
        guard: Option<&BusyGuard>,
        ring: Option<Ring>,
    ) -> Result<(), AudioError> {
        let volume = self.volume;
        let Worker {
            bus,
            events,
            orders,
            deferred,
            tones,
            ports,
            ..
        } = self;
        let Ports {
            audio,
            source,
            sink,
        } = ports_of(ports, bus)?;
        // Already started at a record wake.
        source.start()?;
        let tone = ring.is_none();
        if tone {
            sink.start(volume)?;
        }
        let stats = audio.stats();
        report.open_ms = u64::from(stats.last_open_us) / 1000;

        let start_tone: &[i16] = match tones {
            Some(tones) if tone => &tones.start,
            _ => &[],
        };
        let tone_chunks = start_tone.len() / CHUNK;
        let flush_chunks = if tone { FLUSH_CHUNKS } else { 0 };
        let mut sound = 0;
        let mut sink_open = tone;
        let mut rx = [0i16; CHUNK];
        let mut steady: Option<(Instant, u64)> = None;
        let mut first: Option<Instant> = None;
        let mut last: Option<Instant> = None;
        if let Some(ring) = ring {
            report.preroll = Some(ring.stats());
            ring.hand_over(session);
            if session.phase() == Phase::Running {
                steady = Some((Instant::now(), 0));
                report.started_lost = announce_started(events);
            }
        }
        loop {
            if let Some(guard) = guard {
                guard.feed();
            }
            poll_orders(orders, deferred, session);
            if sound < tone_chunks + flush_chunks {
                let chunk = if sound < tone_chunks {
                    &start_tone[sound * CHUNK..(sound + 1) * CHUNK]
                } else {
                    &SILENCE[..]
                };
                sink.write(chunk)?;
                sound += 1;
            } else if sink_open {
                sink.stop();
                sink_open = false;
            }
            let read = source.read(&mut rx)?;
            let now = Instant::now();
            if let Some(before) = last {
                let gap = now.duration_since(before);
                report.longest_gap_ms = report.longest_gap_ms.max(millis(gap));
                report.slow_gaps += u32::from(gap > SLOW_GAP);
            }
            first.get_or_insert(now);
            last = Some(now);
            report.reads += 1;
            report.samples_read += read as u64;
            let phase = session.push(&rx[..read]);
            if phase == Phase::Running && steady.is_none() {
                steady = Some((now, report.samples_read));
                report.started_lost = announce_started(events);
            }
            if phase == Phase::Draining {
                break;
            }
        }
        if let (Some(first), Some(last)) = (first, last) {
            report.wall_ms = millis(last.duration_since(first));
        }
        if let (Some((since, samples)), Some(last)) = (steady, last) {
            report.steady_ms = millis(last.duration_since(since));
            report.steady_samples = report.samples_read - samples;
        }
        report.stream_errors = audio.stats().stream_errors;
        Ok(())
    }
}

/// Tells the application that samples are being kept; `true` when the event was lost. A result
/// must not be lost, but this thread must not wait either: the channel is drained at once by the
/// application.
fn announce_started(events: &SyncSender<Event>) -> bool {
    events
        .try_send(Event::Audio(AudioEvent::CaptureStarted))
        .is_err()
}

impl Worker<'_> {
    /// One playback, start to end (the pause and stop sequences). Whatever happens, the
    /// output is closed, the block in hand goes back to the pool, the pool is closed, the
    /// `stream` thread closes the file, and only then does the application get its answer.
    fn playback(&mut self, order: PlayOrder, guard: &mut Option<BusyGuard>) {
        let PlayOrder {
            pool,
            signal,
            volume,
            link,
        } = order;
        let mut report = PlayReport::default();
        let end = match self.play_file(&pool, signal, volume, &mut report, guard) {
            Ok(end) => end,
            Err(e) => {
                report.error = Some(e);
                PlayEnd::Failed
            }
        };
        pool.close();
        let waited = Instant::now();
        report.reader_released = link.wait_reader_released(READER_WAIT);
        report.reader_wait_ms = millis(waited.elapsed());
        if let Some(p) = self.ports.as_mut() {
            p.sink.stop();
        }
        report.end = Some(end);
        report.stack_min_free = sysinfo::current_task().stack_min_free;
        link.finish(report);
        self.answer(match end {
            PlayEnd::Ended => AudioEvent::PlaybackEnded,
            PlayEnd::Stopped => AudioEvent::Stopped,
            PlayEnd::Failed => AudioEvent::PlaybackFailed,
        });
    }

    fn play_file(
        &mut self,
        pool: &Pool,
        signal: PlaybackSignal,
        volume: VolumeLevel,
        report: &mut PlayReport,
        guard: &mut Option<BusyGuard>,
    ) -> Result<PlayEnd, PlaybackError> {
        let Worker {
            bus,
            events,
            orders,
            deferred,
            ports,
            volume: level,
            ..
        } = self;
        *level = volume;
        let Ports { audio, .. } = ports_of(ports, bus).map_err(PlaybackError::Audio)?;
        let session =
            PlaybackSession::new(pool.clone(), Speaker::new(audio.sink()), signal, volume);
        let mut drive = Drive {
            session,
            audio,
            orders,
            deferred,
            events,
            volume: level,
            report,
            guard,
            paused: false,
            last: None,
        };
        let ended = drive.run();
        drive.close();
        ended
    }
}

/// The playback loop of the `audio` thread with everything it borrows from the worker.
struct Drive<'a, 'b> {
    session: PlaybackSession<Speaker<'b>, InternalBuffer>,
    audio: &'a PlatformAudio<'b>,
    orders: &'a Receiver<Order>,
    deferred: &'a mut VecDeque<Order>,
    events: &'a SyncSender<Event>,
    /// The worker's volume, kept in step for the tones that follow.
    volume: &'a mut VolumeLevel,
    report: &'a mut PlayReport,
    guard: &'a mut Option<BusyGuard>,
    paused: bool,
    /// When the last chunk was written (none after a start or a resume).
    last: Option<Instant>,
}

impl Drive<'_, '_> {
    fn run(&mut self) -> Result<PlayEnd, PlaybackError> {
        self.session.start()?;
        self.report.open_ms = u64::from(self.audio.stats().last_open_us) / 1000;
        if self
            .events
            .send(Event::Audio(AudioEvent::PlaybackStarted))
            .is_err()
        {
            log::error!("playback start not delivered");
        }
        loop {
            match self.next_order() {
                Some(order) => {
                    if self.apply(order)? {
                        return Ok(PlayEnd::Stopped);
                    }
                }
                None => {
                    if self.chunk()? {
                        return Ok(PlayEnd::Ended);
                    }
                }
            }
        }
    }

    /// The next order, if one is waiting. A paused playback blocks here with no watchdog
    /// subscription, so that it needs no timer; a vanished sender counts as a stop.
    fn next_order(&mut self) -> Option<Order> {
        if self.paused {
            *self.guard = None;
            return Some(self.orders.recv().unwrap_or(Order::Command(AudioCmd::Stop)));
        }
        if let Some(guard) = self.guard.as_ref() {
            guard.feed();
        }
        self.orders.try_recv().ok()
    }

    /// Carries out one order; `true` means the playback is to stop.
    fn apply(&mut self, order: Order) -> Result<bool, PlaybackError> {
        match order {
            Order::Command(AudioCmd::Pause) if !self.paused => self.pause()?,
            Order::Command(AudioCmd::Resume) if self.paused => self.resume()?,
            Order::Command(AudioCmd::Pause | AudioCmd::Resume) => {}
            Order::Command(AudioCmd::SetVolume(level)) => {
                *self.volume = level;
                self.report.volume_steps += 1;
                self.session.set_volume(level)?;
            }
            Order::Command(AudioCmd::Stop) => return Ok(true),
            other => self.deferred.push_back(other),
        }
        Ok(false)
    }

    fn pause(&mut self) -> Result<(), PlaybackError> {
        self.session.pause()?;
        self.paused = true;
        self.last = None;
        self.report.pauses += 1;
        let off = !self.audio.is_open() && self.audio.rail_pad_level() != 0;
        self.report.pauses_with_rail_off += u32::from(off);
        Ok(())
    }

    fn resume(&mut self) -> Result<(), PlaybackError> {
        self.session.resume()?;
        self.paused = false;
        *self.guard = BusyGuard::new().ok();
        Ok(())
    }

    /// Plays 20 ms; `true` when the file and its tail silence are over.
    fn chunk(&mut self) -> Result<bool, PlaybackError> {
        let event = self.session.play(CHUNK)?;
        let now = Instant::now();
        if let Some(before) = self.last {
            let gap = now.duration_since(before);
            self.report.longest_gap_ms = self.report.longest_gap_ms.max(millis(gap));
            self.report.slow_gaps += u32::from(gap > SLOW_GAP);
        }
        self.last = Some(now);
        Ok(event == PlaybackEvent::Ended)
    }

    /// The end of the playback, whatever its reason: the output is closed (harmless when it is),
    /// the block in hand goes back to the pool, the counters are taken.
    fn close(&mut self) {
        if let Err(e) = self.session.stop() {
            self.report.error.get_or_insert(e);
        }
        self.session.release();
        self.report.position_samples = self.session.position();
        self.report.written_frames = self.session.written();
        self.report.underruns = self.session.underruns();
        self.report.stream_errors = self.audio.stats().stream_errors;
    }
}

/// The speaker of a playback: the codec's sink plus the silence after the sound. When the output
/// closes, the I2S ring still holds the last 90 ms; writing the ring's depth plus 240 frames of
/// zeros first means that nothing but silence is left, so the end of a fade is not cut off.
struct Speaker<'b> {
    sink: CodecSink<'b>,
    written: bool,
}

impl<'b> Speaker<'b> {
    fn new(sink: CodecSink<'b>) -> Speaker<'b> {
        Speaker {
            sink,
            written: false,
        }
    }
}

impl PcmSink for Speaker<'_> {
    fn start(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        self.sink.start(volume)
    }

    fn write(&mut self, mono: &[i16]) -> Result<usize, AudioError> {
        let written = self.sink.write(mono)?;
        self.written = true;
        Ok(written)
    }

    fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), AudioError> {
        self.sink.set_volume(volume)
    }

    fn stop(&mut self) {
        if self.written {
            for _ in 0..PLAY_FLUSH_CHUNKS {
                if self.sink.write(&SILENCE).is_err() {
                    break;
                }
            }
            self.written = false;
        }
        self.sink.stop();
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Looks at the order channel between two reads: a stop request goes to the session, anything
/// else waits until the capture is over.
fn poll_orders(
    orders: &Receiver<Order>,
    deferred: &mut VecDeque<Order>,
    session: &CaptureSession<InternalBuffer>,
) {
    while let Ok(order) = orders.try_recv() {
        match order {
            Order::Command(AudioCmd::StopCapture(reason)) => session.request_stop(reason),
            other => deferred.push_back(other),
        }
    }
}

/// A sound through the speaker: open, play, a flush of silence, close.
fn play(sink: &mut CodecSink, volume: VolumeLevel, samples: &[i16]) -> Result<(), AudioError> {
    sink.start(volume)?;
    let played = write_sound(sink, samples);
    sink.stop();
    played
}

fn write_sound(sink: &mut CodecSink, samples: &[i16]) -> Result<(), AudioError> {
    for chunk in samples.chunks(CHUNK) {
        sink.write(chunk)?;
    }
    for _ in 0..PLAY_FLUSH_CHUNKS {
        sink.write(&SILENCE)?;
    }
    Ok(())
}
