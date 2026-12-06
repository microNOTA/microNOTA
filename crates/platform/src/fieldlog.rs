// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Platform side of the field log.
//! Only built with the feature `fieldlog`: a product image has none of it.
//!
//! The threads hand their numbers over here by calling the functions below at moments where they
//! already hold the number (the end of a capture, a frame the `ui` thread presented, a command the
//! `store` thread answered). Every call is a short lock on a small table: **no call is made from
//! the audio or the capture-writing path while they work**, and nothing here wakes the device,
//! starts a timer or powers a peripheral. The `app` thread takes the table once per session
//! ([`take`]) and the core's collector turns it into the session's lines.
//!
//! The RTC memory part keeps the breadcrumb ring across a panic or a watchdog reset
//! (`.rtc_noinit`, never loaded again by the bootloader), and three small counters across a deep
//! sleep (`.rtc.data`). Like `telemetry`, it keeps the RTC slow memory powered in deep sleep: the
//! standby current measured with this build is an upper bound.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use esp_idf_svc::sys;
use nota_core::fieldlog::crumbs::{DumpSummary, Ring, WORDS};
use nota_core::fieldlog::{
    keep_record, AgendaProbe, AudioProbe, CardProbe, Drops, FirstFrame, FrameStat, HeapAt,
    HeapReading, HeapSteps, Hw, Live, MemoryProbe, Pm, Probes, Record, Stage, Tag, Thread, Warn,
};
use nota_core::params::{K_FLD_RECORDS, P_FLD_POLL_AWAKE, P_FLD_POLL_AWAKE_RANGE};
use nota_core::ports::RefreshMode;
use nota_core::time::UnixSecs;

/// The tables are bounded: what does not fit is counted or dropped.
const WARNS_MAX: usize = 16;
const FRAMES_MAX: usize = 32;

/// The log targets whose warnings and errors the log keeps. Each target was read for what its
/// messages print: numbers, recording numbers and error names, never a name, a path of the
/// user's, a URL or a text (the executor's page-reply warning is dropped by [`message_allowed`]).
const WARN_TARGETS: [&str; 12] = [
    "firmware::store",
    "firmware::stream",
    "firmware::ui",
    "firmware::boot",
    "firmware::audio",
    "firmware::executor",
    "firmware::main",
    "nota_platform::sdcard",
    "nota_platform::power",
    "nota_platform::panel",
    "nota_platform::battery",
    "nota_platform::wdt",
];

// --- RTC memory ---------------------------------------------------------------------------------

/// The breadcrumb ring (`nota_core::fieldlog::crumbs`) as atomics. `.rtc_noinit` is the one RTC
/// section the bootloader leaves alone at a software restart, which is what a
/// panic and a watchdog reset are. After a power-up it holds anything; the ring's magic and CRC
/// say so.
#[link_section = ".rtc_noinit.nota_crumbs"]
static RING: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];

fn ring_words() -> [u32; WORDS] {
    core::array::from_fn(|i| RING[i].load(Ordering::Relaxed))
}

fn store_ring(ring: &Ring) {
    for (slot, word) in RING.iter().zip(ring.words()) {
        slot.store(*word, Ordering::Relaxed);
    }
}

/// What the ring holds now: the crumbs of the start that ended, when called before [`reset_ring`].
pub fn ring() -> Ring {
    Ring::from_words(ring_words())
}

/// Starts a fresh ring for this session; call once, after the old one was read.
pub fn reset_ring() {
    let mut ring = Ring::zeroed();
    ring.reset();
    store_ring(&ring);
}

/// One breadcrumb, from the `app` thread only (the ring has one writer).
pub fn crumb(tag: Tag, up_ms: u32) {
    let mut ring = ring();
    ring.push(tag, up_ms);
    store_ring(&ring);
}

/// Restarts after a refused sleep since the last session line; `.rtc.data` is loaded again at
/// every start but a deep-sleep wake, so it survives the sleeps and starts at 0 after a power-up.
#[link_section = ".rtc.data.nota_fl_restarts"]
static RESTARTS: AtomicU32 = AtomicU32::new(0);

/// The `restart()` after a refused sleep is about to run.
pub fn count_restart_after_refusal() {
    RESTARTS.fetch_add(1, Ordering::Relaxed);
}

/// The restarts since the previous call, and resets the count.
pub fn take_restarts() -> u32 {
    RESTARTS.swap(0, Ordering::Relaxed)
}

/// The alarm the last sleep left in the clock chip (UTC seconds as a stamp, 0 = none).
#[link_section = ".rtc.data.nota_fl_alarm"]
static ALARM_PLAN: AtomicU32 = AtomicU32::new(0);

pub fn set_alarm_plan(at: Option<UnixSecs>) {
    ALARM_PLAN.store(at.map_or(0, UnixSecs::to_stamp), Ordering::Relaxed);
}

pub fn alarm_plan() -> Option<UnixSecs> {
    UnixSecs::from_stamp(ALARM_PLAN.load(Ordering::Relaxed))
}

/// The next pending reminder's moment as the last sleep knew it (UTC seconds as a stamp, 0 =
/// none), whether or not the chip could be armed for it: a timer wake that finds it passed without
/// an alarm wake writes `uncov=1`.
#[link_section = ".rtc.data.nota_fl_remind"]
static REMIND_NEXT: AtomicU32 = AtomicU32::new(0);

pub fn set_remind_next(at: Option<UnixSecs>) {
    REMIND_NEXT.store(at.map_or(0, UnixSecs::to_stamp), Ordering::Relaxed);
}

pub fn remind_next() -> Option<UnixSecs> {
    UnixSecs::from_stamp(REMIND_NEXT.load(Ordering::Relaxed))
}

/// The system time in ms at the first moment of this start, before the boot set it from the clock
/// chip (0 = not taken): the standby wake's drift is the chip's time minus this one.
static SYSTEM_MS_AT_START: Mutex<u64> = Mutex::new(0);

/// Takes the system time now; call it once, early in `main` (a timer wake only needs it).
pub fn note_system_time_at_start() {
    *SYSTEM_MS_AT_START
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = crate::clock::system_millis();
}

/// What [`note_system_time_at_start`] took.
pub fn system_ms_at_start() -> Option<u64> {
    let ms = *SYSTEM_MS_AT_START
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Some(ms).filter(|&ms| ms > 0)
}

/// A fingerprint of the core dump that was last reported, so that one crash is reported once
/// and not at every start (the image stays in flash for `esptool read_flash`).
#[link_section = ".rtc.data.nota_fl_dump"]
static DUMP_SEEN: AtomicU32 = AtomicU32::new(0);

/// The core dump summary of the last crash, once. `None` when there is no valid dump, or when
/// this one was reported before in this power cycle.
pub fn new_dump_summary() -> Option<DumpSummary> {
    use esp_idf_svc::sys;
    // SAFETY: `esp_core_dump_image_check` only reads the core dump partition.
    if unsafe { sys::esp_core_dump_image_check() } != sys::ESP_OK {
        return None;
    }
    // SAFETY: an all-zero `esp_core_dump_summary_t` is a valid plain-data value; the call fills it.
    let mut summary: sys::esp_core_dump_summary_t = unsafe { core::mem::zeroed() };
    // SAFETY: `summary` is valid for writes for the duration of the call.
    if unsafe { sys::esp_core_dump_get_summary(&mut summary) } != sys::ESP_OK {
        return None;
    }
    let depth = (summary.exc_bt_info.depth as usize).min(summary.exc_bt_info.bt.len());
    let backtrace: Vec<u32> = summary.exc_bt_info.bt[..depth].to_vec();
    let print = backtrace
        .iter()
        .fold(summary.exc_pc ^ summary.exc_tcb, |acc, pc| {
            acc.rotate_left(5) ^ pc
        })
        .max(1);
    if DUMP_SEEN.swap(print, Ordering::Relaxed) == print {
        return None;
    }
    let task: Vec<u8> = summary
        .exc_task
        .iter()
        .take_while(|c| **c != 0)
        .copied()
        .collect();
    Some(DumpSummary {
        task: String::from_utf8_lossy(&task).into_owned(),
        exc_cause: summary.ex_info.exc_cause,
        pc: summary.exc_pc,
        backtrace,
        corrupted: summary.exc_bt_info.corrupted,
    })
}

// --- what the threads hand over -------------------------------------------------------------------

#[derive(Default)]
struct State {
    stacks: Vec<(Thread, u32)>,
    frames: Vec<FrameStat>,
    audio: AudioProbe,
    card: CardProbe,
    agenda: AgendaProbe,
    slow: Option<(&'static str, u32)>,
    records: Vec<Record>,
    records_dropped: Drops,
    warns: Vec<Warn>,
    warns_dropped: u32,
    stages: Vec<(Stage, u32)>,
    first_frame: Option<FirstFrame>,
    heap: HeapSteps,
    pm: Option<Pm>,
    hw: Hw,
    /// The heap the poll timer read last and the `app` thread has not yet turned into a line.
    poll: Option<(u32, HeapReading)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut guard: MutexGuard<'_, Option<State>> =
        STATE.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(State::default))
}

/// The chip uptime in milliseconds (the log clock).
pub fn up_ms() -> u32 {
    crate::power::log_timestamp_ms()
}

/// The free stack of the calling thread `thread`, as the thread's own high-water mark says.
pub fn stack(thread: Thread, free: u32) {
    with(|s| match s.stacks.iter_mut().find(|(t, _)| *t == thread) {
        Some(entry) => entry.1 = entry.1.min(free),
        None => s.stacks.push((thread, free)),
    });
}

/// The calling thread's own stack margin, under the name `thread`.
pub fn own_stack(thread: Thread) {
    stack(thread, crate::sysinfo::current_task().stack_min_free);
}

/// One frame the `ui` thread presented, by the label of its view.
pub fn frame(label: &str, render_us: u32, present_ms: u32, full: bool) {
    with(|s| {
        let at = match s.frames.iter().position(|f| f.name == label) {
            Some(at) => at,
            None if s.frames.len() < FRAMES_MAX => {
                s.frames.push(FrameStat {
                    name: label.to_string(),
                    ..FrameStat::default()
                });
                s.frames.len() - 1
            }
            None => return,
        };
        let f = &mut s.frames[at];
        if f.n == 0 {
            f.first_render_us = render_us;
        } else {
            f.later_max_us = f.later_max_us.max(render_us);
        }
        f.n = f.n.saturating_add(1);
        f.render_max_us = f.render_max_us.max(render_us);
        f.render_sum_us = f.render_sum_us.saturating_add(u64::from(render_us));
        f.present_max_ms = f.present_max_ms.max(present_ms);
        f.present_sum_ms = f.present_sum_ms.saturating_add(u64::from(present_ms));
        if present_ms > 0 {
            if full {
                f.full = f.full.saturating_add(1);
            } else {
                f.partial = f.partial.saturating_add(1);
            }
        }
    });
}

/// The wake path reached `stage` now; the first call of a start for a stage is the one kept, so a
/// stage that happens again (a second card mount) does not move it.
pub fn stage(stage: Stage) {
    stage_at(stage, up_ms());
}

fn stage_at(stage: Stage, up_ms: u32) {
    with(|s| {
        if !s.stages.iter().any(|(known, _)| *known == stage) {
            s.stages.push((stage, up_ms));
        }
    });
}

/// The first frame of the start is done: its render, the whole present and the controller's own
/// update inside it. The present began `present_ms` before now, which is the stage `Handed`.
pub fn first_frame(render_us: u32, present_ms: u32, wave_ms: u32) {
    let now = up_ms();
    let first = with(|s| s.first_frame.is_none());
    // The clock and the power-management locks are read once a session, here; the
    // read is outside the table's lock because it takes the power-management lock list's.
    let pm = first.then(crate::pm::snapshot);
    with(|s| {
        if s.first_frame.is_none() {
            s.pm = pm;
            s.first_frame = Some(FirstFrame {
                render_us,
                present_ms,
                wave_ms,
            });
            for (stage, at) in [
                (Stage::Handed, now.saturating_sub(present_ms)),
                (Stage::Done, now),
            ] {
                if !s.stages.iter().any(|(known, _)| *known == stage) {
                    s.stages.push((stage, at));
                }
            }
        }
    });
}

/// The codec was opened in `ms` (rail on to microphone gain set), the time the user waits for a
/// recording or a playback to be ready.
pub fn codec_start(ms: u32) {
    with(|s| s.hw.codec.note(ms));
}

/// A panel refresh by the mode the panel used, `ms` of the whole present (rail on to rail off).
pub fn refresh(used: RefreshMode, ms: u32) {
    with(|s| {
        let peak = match used {
            RefreshMode::Full => &mut s.hw.full,
            RefreshMode::Partial => &mut s.hw.partial,
            RefreshMode::Fast { .. } => &mut s.hw.fast,
        };
        peak.note(ms);
    });
}

/// The internal heap free now, for a before/after difference (a few tens of microseconds).
pub fn internal_free() -> u32 {
    u32::try_from(crate::sysinfo::memory().internal_free).unwrap_or(u32::MAX)
}

/// A new HTTPS client got its connection to its first request: it took `before` minus the free
/// heap now (what other threads allocated meanwhile counts too; the log keeps the largest).
pub fn tls_client(before: u32) {
    let took = before.saturating_sub(internal_free());
    with(|s| s.hw.tls.note(took));
}

/// What is running now, for the `live=` list of a new heap low: set when the thing starts and
/// cleared when it ends, where the heap steps below are taken.
static LIVE: AtomicU8 = AtomicU8::new(0);

pub fn live(what: Live, on: bool) {
    if on {
        LIVE.fetch_or(what.bit(), Ordering::Relaxed);
    } else {
        LIVE.fetch_and(!what.bit(), Ordering::Relaxed);
    }
}

/// HTTPS connections held open now (a kept one holds memory between requests).
static TLS_OPEN: AtomicU32 = AtomicU32::new(0);

/// A TLS connection was opened (`true`) or dropped (`false`); the live flag follows the count.
pub fn tls_connection(opened: bool) {
    let open = if opened {
        TLS_OPEN.fetch_add(1, Ordering::Relaxed).saturating_add(1)
    } else {
        TLS_OPEN
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .map_or(0, |n| n - 1)
    };
    live(Live::Tls, open > 0);
}

/// HTTPS connections held open now (the net thread reads it before it stops the radio).
pub fn tls_open() -> u32 {
    TLS_OPEN.load(Ordering::Relaxed)
}

/// The internal heap now, kept as a step of the session (at most 48 and 16 new lows, the rest is
/// counted). `conn` is the count of open page connections where that is the point. The caller
/// holds no lock of its own and is not an audio or capture-writing path; the read walks the free
/// list under the allocator's lock for about a hundred microseconds.
pub fn heap_step(at: HeapAt, conn: Option<u8>) {
    let memory = crate::sysinfo::memory();
    let word = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    let reading = HeapReading {
        free: word(memory.internal_free),
        largest: word(memory.internal_largest_block),
        min: word(memory.internal_min_free),
    };
    let up = up_ms();
    let live = LIVE.load(Ordering::Relaxed);
    with(|s| s.heap.record(up, at, reading, conn, live));
}

/// The poll timer (every `P_FLD_POLL_AWAKE`).
/// It exists from the start of the `app` thread's session until the sleep sequence closes it, and
/// only in a `fieldlog` build: it is a task-dispatched `esp_timer`, so it runs only while the chip
/// is awake, and nothing arms it for the time asleep.
static POLL_TIMER: Mutex<Option<PollTimer>> = Mutex::new(None);

struct PollTimer(sys::esp_timer_handle_t);

// SAFETY: an `esp_timer` handle is an opaque pointer that the timer API accepts from any task.
unsafe impl Send for PollTimer {}

/// Set by the timer's callback with a reading, cleared by [`take_poll`]: the `app` thread looks at
/// it after every turn without taking a lock.
static POLL_DUE: AtomicBool = AtomicBool::new(false);

/// The timer's callback, on the `esp_timer` task: reads the heap and leaves the reading for the
/// `app` thread, which owns the field log and reads the stacks, the battery and the clock. A
/// reading the `app` thread has not taken is replaced by the newer one (one line for the missed
/// periods). Nothing here formats, logs, takes a card or the field log's own lock for long.
unsafe extern "C" fn poll_timer_callback(_arg: *mut core::ffi::c_void) {
    let memory = crate::sysinfo::memory();
    let word = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    let reading = HeapReading {
        free: word(memory.internal_free),
        largest: word(memory.internal_largest_block),
        min: word(memory.internal_min_free),
    };
    let up = up_ms();
    with(|s| s.poll = Some((up, reading)));
    POLL_DUE.store(true, Ordering::Release);
}

/// The poll period in microseconds: `P_FLD_POLL_AWAKE`, or `NOTA_FLD_POLL_S` (whole seconds) at
/// build time within its range of 1 to 5 s.
fn poll_period_us() -> u64 {
    let (low, high) = P_FLD_POLL_AWAKE_RANGE;
    let ms = option_env!("NOTA_FLD_POLL_S")
        .and_then(|text| text.parse::<u64>().ok())
        .map_or(P_FLD_POLL_AWAKE.get(), |s| s.saturating_mul(1000))
        .clamp(low.get(), high.get());
    ms.saturating_mul(1000)
}

/// How long the `app` thread may wait for an event before it looks at the poll flag again: half
/// the period, so a reading waits at most that long for its line.
pub fn poll_check_ms() -> u64 {
    poll_period_us() / 2000
}

/// Starts the poll timer; does nothing when it runs or cannot be made (the log then has no poll
/// lines, which the analyser reads as such).
pub fn start_poll_timer() {
    let mut slot = POLL_TIMER.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() {
        return;
    }
    let args = sys::esp_timer_create_args_t {
        callback: Some(poll_timer_callback),
        dispatch_method: sys::esp_timer_dispatch_t_ESP_TIMER_TASK,
        name: c"fld_poll".as_ptr(),
        ..Default::default()
    };
    let mut handle: sys::esp_timer_handle_t = core::ptr::null_mut();
    // SAFETY: `args` is valid for the call (the library copies it) and `handle` is a valid
    // out-pointer.
    if unsafe { sys::esp_timer_create(&args, &mut handle) } != sys::ESP_OK {
        log::warn!("fieldlog: the poll timer was not created");
        return;
    }
    // SAFETY: `handle` was just made by `esp_timer_create` and is not running.
    if unsafe { sys::esp_timer_start_periodic(handle, poll_period_us()) } != sys::ESP_OK {
        log::warn!("fieldlog: the poll timer was not started");
        // SAFETY: `handle` is valid and not running, so it may be deleted.
        unsafe { sys::esp_timer_delete(handle) };
        return;
    }
    *slot = Some(PollTimer(handle));
}

/// Stops and deletes the poll timer; the sleep sequence calls it before it closes the card, so
/// that nothing runs on the timer task when `esp_deep_sleep_start` is reached. Does nothing when
/// there is none.
pub fn stop_poll_timer() {
    let timer = POLL_TIMER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(PollTimer(handle)) = timer {
        // SAFETY: `handle` is the live timer made by `start_poll_timer`, taken out of the slot so
        // that nobody else stops or deletes it; a stopped timer may be deleted (a stop of one that
        // is not running only returns an error, which is of no use here).
        unsafe {
            sys::esp_timer_stop(handle);
            sys::esp_timer_delete(handle);
        }
    }
}

/// Whether the timer left a reading the `app` thread has not taken.
pub fn poll_due() -> bool {
    POLL_DUE.load(Ordering::Acquire)
}

/// The reading the poll timer left (with the log clock at its moment), once.
pub fn take_poll() -> Option<(u32, HeapReading)> {
    POLL_DUE.store(false, Ordering::Release);
    with(|s| s.poll.take())
}

/// Each thread's smallest free stack reported so far (the threads' own high-water marks), for the
/// poll line; the calling thread's own is brought up to date first.
pub fn stacks_now(own: Thread) -> Vec<(Thread, u32)> {
    own_stack(own);
    with(|s| s.stacks.clone())
}

/// The calling thread's free stack now, in bytes: its lowest ever (the high-water mark).
pub fn current_stack_free() -> u32 {
    // SAFETY: a null task handle means the calling task, which exists.
    unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) }
}

/// A `store` command that took `ms`: the slowest of the session is kept.
pub fn store_command(name: &'static str, ms: u32) {
    with(|s| {
        if s.slow.is_none_or(|(_, slowest)| ms > slowest) {
            s.slow = Some((name, ms));
        }
    });
}

pub fn card_mount(ms: u32, ok: bool) {
    with(|s| {
        s.card.mounts = s.card.mounts.saturating_add(1);
        s.card.mount_ms_max = s.card.mount_ms_max.max(ms);
        if !ok {
            s.card.mount_fail = s.card.mount_fail.saturating_add(1);
        }
    });
}

/// A card error by what failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardFault {
    Read,
    Write,
    Other,
}

pub fn card_error(fault: CardFault) {
    with(|s| {
        let n = match fault {
            CardFault::Read => &mut s.card.read_err,
            CardFault::Write => &mut s.card.write_err,
            CardFault::Other => &mut s.card.other_err,
        };
        *n = n.saturating_add(1);
    });
}

pub fn card_wrote(bytes: u64) {
    with(|s| s.card.wrote_b = s.card.wrote_b.saturating_add(bytes));
}

pub fn card_free_mib(mib: u32) {
    with(|s| s.card.free_mib = Some(mib));
}

/// A capture ended (from the `stream` thread, after the audio side stopped): overruns, the pool's
/// lowest free block count, the longest card write and the writes by duration.
pub fn capture(overruns: u32, low_water: u32, write_max_ms: u32, stall: [u32; 6]) {
    with(|s| {
        let a = &mut s.audio;
        a.captures = a.captures.saturating_add(1);
        a.overruns = a.overruns.saturating_add(overruns);
        a.pool_low = Some(a.pool_low.map_or(low_water, |l| l.min(low_water)));
        a.write_max_ms = a.write_max_ms.max(write_max_ms);
        for (sum, n) in a.stall.iter_mut().zip(stall) {
            *sum = sum.saturating_add(n);
        }
    });
}

pub fn playback(underruns: u32) {
    with(|s| {
        s.audio.plays = s.audio.plays.saturating_add(1);
        s.audio.underruns = s.audio.underruns.saturating_add(underruns);
    });
}

pub fn agenda_loaded(ms: u32, snapshot_b: Option<u32>, journal_b: Option<u32>) {
    with(|s| {
        s.agenda = AgendaProbe {
            load_ms: Some(ms),
            snapshot_b,
            journal_b,
        };
    });
}

/// A thing that happened once; the session keeps the first `K_FLD_RECORDS` (the table grows in
/// PSRAM, past 2 KiB) and counts the kinds of the rest.
pub fn record(record: Record) {
    with(|s| {
        keep_record(
            &mut s.records,
            &mut s.records_dropped,
            K_FLD_RECORDS,
            record,
        )
    });
}

/// `target` as the allow-listed static name, when a warning of it may be kept (see [`WARN_TARGETS`]).
pub fn allowed_target(target: &str) -> Option<&'static str> {
    WARN_TARGETS.iter().copied().find(|t| *t == target)
}

/// The one message of an allowed target that prints a page reply, which can hold names.
pub fn message_allowed(message: &str) -> bool {
    !message.starts_with("web:")
}

/// A warning or an error that the logger saw; the first [`WARNS_MAX`] of a session are kept.
pub fn warn(target: &'static str, error: bool, msg: String) {
    let up_ms = up_ms();
    with(|s| {
        if s.warns.len() < WARNS_MAX {
            s.warns.push(Warn {
                target,
                error,
                up_ms,
                msg,
            });
        } else {
            s.warns_dropped = s.warns_dropped.saturating_add(1);
        }
    });
}

/// What the `store` thread's write at the end of the last session cost, in `.rtc.data` so that
/// the next session's line can report it (`u32::MAX` = no write yet).
#[link_section = ".rtc.data.nota_fl_wbytes"]
static WRITE_BYTES: AtomicU32 = AtomicU32::new(u32::MAX);
#[link_section = ".rtc.data.nota_fl_wms"]
static WRITE_MS: AtomicU32 = AtomicU32::new(0);
/// Blocks and lines that were lost since the last line that could report them.
#[link_section = ".rtc.data.nota_fl_lost"]
static LOST: AtomicU32 = AtomicU32::new(0);

/// The `store` thread wrote the session's lines (`kept` = they fitted) in `ms`.
pub fn write_done(bytes: u32, ms: u32, kept: bool) {
    WRITE_BYTES.store(bytes, Ordering::Relaxed);
    WRITE_MS.store(ms, Ordering::Relaxed);
    if !kept {
        LOST.fetch_add(1, Ordering::Relaxed);
    }
}

/// A block handed on in mid-session could not be kept (no card, no room): counted with the
/// previous write's losses in the next session line.
pub fn flush_lost() {
    LOST.fetch_add(1, Ordering::Relaxed);
}

/// Hands the session's numbers over and starts the next session's tables.
pub fn take(memory: MemoryProbe) -> Probes {
    let taken = with(core::mem::take);
    let bytes = WRITE_BYTES.load(Ordering::Relaxed);
    Probes {
        memory,
        stacks: taken.stacks,
        frames: taken.frames,
        audio: taken.audio,
        card: taken.card,
        agenda: taken.agenda,
        slow: taken.slow,
        records: taken.records,
        records_dropped: taken.records_dropped,
        warns: taken.warns,
        warns_dropped: taken.warns_dropped,
        prev_write: (bytes != u32::MAX).then(|| (bytes, WRITE_MS.load(Ordering::Relaxed))),
        lost: LOST.swap(0, Ordering::Relaxed),
        stages: taken.stages,
        first_frame: taken.first_frame,
        heap: taken.heap,
        pm: taken.pm,
        hw: taken.hw,
    }
}
