// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `store` thread: the card and the library behind the `StoreCmd`s of
//! the application; its answers come back as `Event::Store`.
//!
//! The thread sleeps on the command channel and never wakes by itself; each command is one work
//! step under a [`BusyGuard`]. The card is mounted when a list is loaded (or when the poll finds
//! a card again) and unmounted when a probe or a scan fails, so that removal and reinsertion
//! need no special case. `nota_sim::World::store_command` is the host model
//! of this loop. `BeginCapture` creates the recording file and leaves it in the [`Slot`] for the
//! `stream` thread, which writes it; `OpenPlayback` repairs and measures the recording and
//! leaves the open reader in the [`PlaySlot`] for the `stream` thread, which reads it.
//!
//! The USB drive's side of the card (`store/drive.rs`): the thread unmounts the FAT, hands the card to the drive
//! and takes it back after it, because it is the one that owns the card.
//!
//! The thread also answers the web page's queries: the list comes
//! from the scan it keeps, an opened recording is a registered [`Reader`] that the web worker
//! reads on its own thread, and a delete closes the readers of that recording first. The
//! recording being captured is neither listed nor opened.
//!
//! The master copy of the agenda is
//! the `StoreCmd::Agenda` family: every list load also reads the index and the `.OGS` files
//! (`OrgStates`, `Index`), the full load reads the snapshot and the journal in 8 KiB pieces with
//! the watchdog fed after each and then runs `agenda::reconcile`, and a compaction writes in
//! 4 KiB pieces and stops when a capture or a playback is waiting in the queue
//! ([`StoreHandle::send`] counts them). The thread holds no agenda; the `app` sends texts.
//!
//! The outlet's outbox is the one thing it does hold:
//! the `Outbox` (the index of the pending lines, 24 bytes each) is opened at every list load
//! (`nota_storage::outbox::open`, which tells the agenda's load where to stop folding) and the
//! `StoreCmd::Outlet` orders run through `nota_storage::outbox::run`, the same code the sim's
//! store runs. A list load that comes while a request is out keeps what its answer marks
//! (`Outbox::inherit_flight`). The outbox's epoch is drawn from `esp_random` only after the radio
//! has run.

use std::fs::File;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use std::sync::PoisonError;

use nota_core::app::{
    AgendaFailure, AgendaStore, CaptureRefusal, DriveCmd, ImagePayload, LoadedAgenda, OrgCard,
    OutletEvent, OutletStore, Payload, StatsStore, StoreCmd, StoreEvent, UndoStore,
};
use nota_core::cardcrypt::Unreadable;
use nota_core::connect::{ConnEvent, ConnStore, Fresh};
use nota_core::format::is_plausible_time;
use nota_core::outlet::state::Epoch;
use nota_core::params::{K_CARD_POLL, K_TRANSCRIPT_VIEW_MAX, K_TX_PREVIEW_BYTES, K_WEB_WORKERS};
use nota_core::recording::{may_start_capture, Meta};
use nota_core::stats::{LastTimes, Stats};
use nota_core::transcribe::preview::Excerpt;
use nota_core::transcribe::session::TxStore;
use nota_core::usage::Months;
use nota_core::{Event, RecordingId, UnixSecs};
use nota_platform::clock;
use nota_platform::fatvfs::FatVfs;
use nota_platform::radio;
use nota_platform::sdcard::{self, PlatformCard};
use nota_platform::settings::PlatformSettings;
use nota_platform::sysinfo;
use nota_platform::usbdrive::Drive;
use nota_platform::wdt::BusyGuard;
use nota_storage::conn;
use nota_storage::outbox::{self, Outbox};
use nota_storage::stats;
use nota_storage::{
    agenda, transcript, CaptureError, CaptureFile, Card, CardError, Library, OpenError, Page, Pick,
    PlaybackReader, Reader, Readers, Repair,
};

use crate::runtime::{spawn_psram_thread, RuntimeError};
use crate::stream::{Pending, PlaySlot, Slot};

mod card;
mod drive;

const THREAD_NAME: &std::ffi::CStr = c"store";
const THREAD_PRIORITY: u8 = 5;
/// 16 KiB **in PSRAM**: a measurement left 204 B of the 8 KiB at `P_CAPACITY`
/// and 940 B of 12 KiB internal after the load with a journal. The
/// thread never writes to flash, so its stack can be out of the cache's reach (the `ui` thread's rule).
const THREAD_STACK: usize = 16 * 1024;

/// What the thread is asked: a command of the application or a query of the web page.
enum StoreMsg {
    App(StoreCmd),
    Web(WebQuery, Sender<WebAnswer>),
    /// The USB drive's start, its stop, and its end as the platform's timer reports it.
    Drive(drive::DriveMsg),
}

/// Which recordings a page of the list draws from; the ids are in
/// recording order.
#[derive(Debug, Clone)]
pub enum Scope {
    Every,
    /// Every recording but the answers of questions.
    Without(Arc<[RecordingId]>),
    /// Only the memos a tag or a project names.
    Only(Arc<[RecordingId]>),
}

impl Scope {
    fn pick(&self) -> Pick<'_> {
        match self {
            Scope::Every => Pick::Every,
            Scope::Without(ids) => Pick::Without(ids),
            Scope::Only(ids) => Pick::Only(ids),
        }
    }
}

/// A query of the web page.
#[derive(Debug, Clone)]
pub enum WebQuery {
    /// Recordings of `scope` newest first from `offset`, at most `count`.
    List {
        offset: usize,
        count: usize,
        scope: Scope,
    },
    /// What the scan knows of these recordings (an answer's length for the question page); the
    /// ones that are not on the card are left out.
    Metas(Arc<[RecordingId]>),
    /// A reader for one recording.
    Open(RecordingId),
    /// The recordings count and the card space, for the status page.
    Status,
    /// Whether the recording is on the card and not being captured (the page's memo detail).
    Exists(RecordingId),
    /// The transcript of a memo with its stored time and model, for the page.
    Transcript(RecordingId),
    /// The start of a memo's transcript for a list row.
    Preview(RecordingId),
    /// The usage months of `STATS.JSN`, for the data file.
    Stats,
}

/// A transcript as the page shows it.
pub struct TranscriptRead {
    pub text: String,
    pub at: Option<UnixSecs>,
    pub model: String,
}

/// Why the list is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListError {
    NoCard,
}

/// What the card holds now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardUse {
    /// Recordings in all (the one being captured not counted).
    pub recordings: usize,
    pub free: u64,
    pub total: u64,
}

/// The answer to a [`WebQuery`]; the variant is the query's.
pub enum WebAnswer {
    List(Result<Page, ListError>),
    Metas(Vec<Meta>),
    Open(Result<Reader<File>, OpenError>),
    /// `None` without a card; the last times are *never* then.
    Status(Option<CardUse>, LastTimes),
    Exists(bool),
    /// `None`: no card, no file, or it cannot be read.
    Transcript(Option<TranscriptRead>),
    Preview(Option<String>),
    /// `None` without a card or when the card does not answer; a file that does not read is empty
    /// usage (the status page starts empty from it too).
    Stats(Option<Months>),
}

/// The way to the `store` thread: commands for the application, queries for the web page.
#[derive(Clone)]
pub struct StoreHandle {
    messages: Sender<StoreMsg>,
    /// Commands that need the card at once (a capture start, a recording opened for playing) and
    /// that the thread has not taken yet; a compaction in progress stops while this is above 0.
    urgent: Arc<AtomicUsize>,
}

/// What a stats order was, for the log.
fn stats_what(cmd: &StatsStore) -> &'static str {
    match cmd {
        StatsStore::Add(_) => "usage",
        StatsStore::Stamp(..) => "sync time",
        StatsStore::OrgSince(_) => "organise time",
        StatsStore::Last(_) => "last status",
        StatsStore::Read => "read",
    }
}

/// A command that a running compaction gives way to.
fn is_urgent(cmd: &StoreCmd) -> bool {
    matches!(cmd, StoreCmd::BeginCapture | StoreCmd::OpenPlayback(_))
}

/// The thread has ended.
#[derive(Debug, Clone, Copy)]
pub struct StoreGone;

impl StoreHandle {
    /// Sends a command of the application; it never waits for the thread.
    pub fn send(&self, cmd: StoreCmd) -> Result<(), StoreGone> {
        let urgent = is_urgent(&cmd);
        if urgent {
            self.urgent.fetch_add(1, Ordering::Relaxed);
        }
        self.messages.send(StoreMsg::App(cmd)).map_err(|_| {
            if urgent {
                self.urgent.fetch_sub(1, Ordering::Relaxed);
            }
            StoreGone
        })
    }

    /// Sends the application's order for the USB drive; the answer comes back as an `Event::Drive`. The drive's end
    /// is reported to the thread through this handle's channel, from the timer's task (never blocking it).
    pub fn drive(&self, cmd: DriveCmd) -> Result<(), StoreGone> {
        let msg = match cmd {
            DriveCmd::Start => drive::DriveMsg::Start {
                ended: self.messages.clone(),
            },
            DriveCmd::Stop(end) => drive::DriveMsg::Stop(end),
        };
        self.messages
            .send(StoreMsg::Drive(msg))
            .map_err(|_| StoreGone)
    }

    /// Asks the thread for the web page and waits at most `wait` for the answer (`K_WEB_REPLY`).
    /// A reader that arrives after the wait is closed with the abandoned channel.
    pub fn ask(&self, query: WebQuery, wait: Duration) -> Result<WebAnswer, AskError> {
        let (reply, answer) = mpsc::channel();
        self.messages
            .send(StoreMsg::Web(query, reply))
            .map_err(|_| AskError::Gone)?;
        answer.recv_timeout(wait).map_err(|e| match e {
            RecvTimeoutError::Timeout => AskError::TimedOut,
            RecvTimeoutError::Disconnected => AskError::Gone,
        })
    }
}

/// Why a [`StoreHandle::ask`] has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskError {
    TimedOut,
    Gone,
}

/// Starts the thread on core 0 (priority 5, 8 KiB). The application sends commands through the
/// returned handle; it never waits for the thread. A capture file goes into `slot`, a recording
/// opened for playing into `play_slot`. The channel carries one `()` after every
/// `StoreCmd::Unmount`, so that the sleep sequence knows the card is closed.
pub fn spawn(
    events: SyncSender<Event>,
    slot: Slot,
    play_slot: PlaySlot,
    settings: Option<PlatformSettings>,
) -> Result<(StoreHandle, Receiver<()>), RuntimeError> {
    let (messages, inbox) = mpsc::channel();
    let (unmounted, unmount_acks) = mpsc::channel();
    let urgent = Arc::new(AtomicUsize::new(0));
    let waiting = Arc::clone(&urgent);
    spawn_psram_thread(THREAD_NAME, THREAD_PRIORITY, THREAD_STACK, move || {
        serve(
            &inbox, &events, &unmounted, slot, play_slot, waiting, settings,
        );
    })?;
    Ok((StoreHandle { messages, urgent }, unmount_acks))
}

fn serve(
    inbox: &Receiver<StoreMsg>,
    events: &SyncSender<Event>,
    unmounted: &Sender<()>,
    slot: Slot,
    play_slot: PlaySlot,
    urgent: Arc<AtomicUsize>,
    settings: Option<PlatformSettings>,
) {
    let mut store = Store {
        card: PlatformCard::new(),
        library: Library::new(FatVfs::new()),
        // one slot more than the page has workers: the `tx` thread's reader
        readers: Readers::with_limit(K_WEB_WORKERS + 1),
        capturing: None,
        slot,
        play_slot,
        page_mount_tried: None,
        mounted_for_page: false,
        urgent,
        outbox: None,
        drive: None,
        keys: card::Keys::new(settings),
        keys_synced: false,
        refused: None,
    };
    while let Ok(msg) = inbox.recv() {
        let cmd = match msg {
            StoreMsg::App(StoreCmd::Card(job)) => {
                let guard = BusyGuard::new().ok();
                let mut tell = |event| {
                    // the application may be gone with the program; the job goes on to its end
                    let _ = events.send(Event::Store(StoreEvent::Card(event)));
                };
                let ended = store.card_job(job, guard.as_ref(), &mut tell);
                drop(guard);
                if events.send(Event::Store(StoreEvent::Card(ended))).is_err() {
                    return;
                }
                continue;
            }
            StoreMsg::App(cmd) => cmd,
            StoreMsg::Drive(msg) => {
                let guard = BusyGuard::new().ok();
                let answers = store.drive(msg);
                drop(guard);
                for answer in answers {
                    if events.send(Event::Drive(answer)).is_err() {
                        return;
                    }
                }
                continue;
            }
            StoreMsg::Web(query, reply) => {
                let guard = BusyGuard::new().ok();
                let name = if cfg!(feature = "trace") {
                    format!("{query:?}")
                } else {
                    String::new()
                };
                let began = Instant::now();
                let answer = store.web(query);
                #[cfg(feature = "fieldlog")]
                field::done("web", began.elapsed(), &[]);
                #[cfg(not(feature = "fieldlog"))]
                let _ = began;
                drop(guard);
                if reply.send(answer).is_err() {
                    trace!("       store: the page stopped waiting for {name}");
                }
                // The page's request mounted a card the device had not seen: the application
                // learns of it like of a poll's find (web mode shows no list to poll on).
                if std::mem::take(&mut store.mounted_for_page)
                    && events.send(Event::Store(StoreEvent::CardAppeared)).is_err()
                {
                    return;
                }
                continue;
            }
        };
        if is_urgent(&cmd) {
            // taken now: a compaction that is still running has no reason to stop for it any more
            let _ = store
                .urgent
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        }
        let guard = BusyGuard::new().ok();
        let started = Instant::now();
        let answers = store.answer(&cmd, guard.as_ref());
        #[cfg(feature = "fieldlog")]
        field::done(field::name(&cmd), started.elapsed(), &answers);
        trace!(
            "       store: {cmd:?} took {} ms, stack never below {} B free, internal heap {} B free (lowest ever {})",
            started.elapsed().as_millis(),
            sysinfo::current_task().stack_min_free,
            sysinfo::memory().internal_free,
            sysinfo::memory().internal_min_free
        );
        drop(guard);
        if matches!(cmd, StoreCmd::Unmount) {
            trace!(
                "       store: at the sleep, stack never below {} B free",
                sysinfo::current_task().stack_min_free
            );
            if unmounted.send(()).is_err() {
                log::error!("unmount acknowledgement not delivered");
            }
        }
        for answer in answers {
            if events.send(Event::Store(answer)).is_err() {
                return;
            }
        }
    }
}

/// The field log's reads of what this thread does: the time of each command, the
/// mounts, the card errors by what failed. Nothing is formatted and nothing touches the card.
#[cfg(feature = "fieldlog")]
mod field {
    use std::time::Duration;

    use nota_core::app::{AgendaStore, CaptureRefusal, StoreCmd, StoreEvent};
    use nota_core::fieldlog::{Stage, Thread};
    use nota_platform::fieldlog::{self, CardFault};

    /// The name of a command in the log.
    pub fn name(cmd: &StoreCmd) -> &'static str {
        match cmd {
            StoreCmd::LoadList { .. } => "load_list",
            StoreCmd::Fetch(_) => "fetch",
            StoreCmd::BeginCapture => "begin_capture",
            StoreCmd::OpenPlayback(_) => "open_playback",
            StoreCmd::Delete(_) => "delete",
            StoreCmd::Probe => "probe",
            StoreCmd::Mount => "mount",
            StoreCmd::Unmount => "unmount",
            StoreCmd::Tx(_) => "tx",
            StoreCmd::Agenda(AgendaStore::Load) => "agenda_load",
            StoreCmd::Agenda(AgendaStore::Append(_)) => "agenda_append",
            StoreCmd::Agenda(AgendaStore::Compact { .. }) => "agenda_compact",
            StoreCmd::Agenda(_) => "agenda",
            StoreCmd::Transcript(_) => "transcript",
            StoreCmd::Outlet(_) => "outlet",
            StoreCmd::Stats(_) => "stats",
            StoreCmd::Conn(_) => "conn",
            StoreCmd::Card(_) => "card",
            #[cfg(feature = "fieldlog")]
            StoreCmd::FieldAppend(_) => "field_append",
        }
    }

    /// One command answered: its time (the slowest of the session is kept), this thread's stack,
    /// the errors among its answers, and the agenda load's numbers.
    pub fn done(name: &'static str, took: Duration, answers: &[StoreEvent]) {
        let ms = u32::try_from(took.as_millis()).unwrap_or(u32::MAX);
        fieldlog::store_command(name, ms);
        fieldlog::own_stack(Thread::Store);
        match name {
            "load_list" => fieldlog::stage(Stage::List),
            "agenda_load" => fieldlog::stage(Stage::Agenda),
            _ => {}
        }
        for answer in answers {
            match answer {
                StoreEvent::DeleteFailed
                | StoreEvent::TxWriteFailed(_)
                | StoreEvent::AgendaFailed(_)
                | StoreEvent::CaptureRefused(CaptureRefusal::Io) => {
                    fieldlog::card_error(CardFault::Write);
                }
                StoreEvent::PlaybackFailed => fieldlog::card_error(CardFault::Read),
                StoreEvent::AgendaLoaded { journal_len, .. } => {
                    fieldlog::agenda_loaded(ms, None, u32::try_from(*journal_len).ok())
                }
                _ => {}
            }
        }
    }

    pub fn mounted(took: Duration, ok: bool) {
        if ok {
            fieldlog::stage(Stage::Card);
        }
        fieldlog::card_mount(u32::try_from(took.as_millis()).unwrap_or(u32::MAX), ok);
    }
}

/// Tells the watchdog that a long card job is alive (the step has a guard unless it could not
/// subscribe).
fn feed(guard: Option<&BusyGuard>) {
    if let Some(guard) = guard {
        guard.feed();
    }
}

struct Store {
    card: PlatformCard,
    library: Library<FatVfs>,
    /// The recordings the web page has open; closed before a delete and before an unmount.
    readers: Arc<Readers<File>>,
    /// The recording being captured, from the creation of its file until the list is loaded
    /// again after the capture (the application always reloads it then); the page
    /// neither lists nor opens it.
    capturing: Option<RecordingId>,
    slot: Slot,
    play_slot: PlaySlot,
    /// When a page request last tried to mount a missing card (at most one try per `K_CARD_POLL`).
    page_mount_tried: Option<Instant>,
    /// The last page request mounted the card.
    mounted_for_page: bool,
    /// See [`StoreHandle`]: the urgent commands still in the queue.
    urgent: Arc<AtomicUsize>,
    /// The outlet's outbox, opened at each list load.
    outbox: Option<Outbox>,
    /// The running USB drive: while it is `Some` the card is the computer's, not mounted here (`store/drive.rs`).
    drive: Option<Drive>,
    /// The card's settings, reached through a helper thread (`store/card.rs`).
    keys: card::Keys,
    /// The card has the keys of the settings (read at the first mount).
    keys_synced: bool,
    /// Why the last mount refused a card that answered, until it is told to the application.
    refused: Option<Unreadable>,
}

impl Store {
    fn answer(&mut self, cmd: &StoreCmd, guard: Option<&BusyGuard>) -> Vec<StoreEvent> {
        if self.drive.is_some() {
            // the application sends nothing while the drive runs; the card is not here to serve it
            log::warn!("store: a command is ignored while the USB drive runs");
            return Vec::new();
        }
        match cmd {
            StoreCmd::LoadList { .. } => {
                self.capturing = None;
                if self.open() {
                    let mut answers = Vec::new();
                    match transcript::scan(&mut self.library) {
                        Ok(entries) => answers.push(StoreEvent::TxStates(entries)),
                        Err(e) => log::warn!("transcripts and states not read: {e}"),
                    }
                    answers.extend(self.agenda_scan());
                    answers.extend(self.open_outbox(guard));
                    answers.push(StoreEvent::ListLoaded {
                        ids: self.library.ids().to_vec(),
                    });
                    answers
                } else {
                    vec![self.card_missing()]
                }
            }
            StoreCmd::Fetch(ids) => {
                let fetched = self.library.meta(ids);
                vec![StoreEvent::MetaLoaded {
                    found: fetched.found,
                    unusable: fetched.unusable,
                }]
            }
            StoreCmd::Probe => {
                if self.card.probe() {
                    Vec::new()
                } else {
                    self.unmount();
                    vec![StoreEvent::CardLost]
                }
            }
            StoreCmd::Mount => {
                if self.open() {
                    vec![StoreEvent::CardAppeared]
                } else {
                    // every poll tells again why a refused card stays out: the application ignores a repeat
                    self.refused
                        .take()
                        .map(StoreEvent::CardRefused)
                        .into_iter()
                        .collect()
                }
            }
            StoreCmd::Unmount => {
                #[cfg(feature = "telemetry-card")]
                {
                    let free = self.card.free_bytes().ok();
                    crate::telemetry::append_pending(
                        self.library.vfs_mut(),
                        self.card.is_mounted(),
                        free,
                    );
                }
                self.unmount();
                Vec::new()
            }
            StoreCmd::BeginCapture => vec![self.begin_capture()],
            StoreCmd::OpenPlayback(id) => match self.library.open_playback(*id) {
                Ok(reader) => {
                    let duration_secs = reader.duration_secs();
                    self.leave_reader(reader);
                    vec![StoreEvent::PlaybackReady {
                        id: *id,
                        duration_secs,
                    }]
                }
                Err(e) => {
                    log::warn!("recording {} cannot be opened: {e:?}", id.number());
                    vec![StoreEvent::PlaybackFailed]
                }
            },
            StoreCmd::Tx(TxStore::Mark(id, stored)) => {
                if let Err(e) = transcript::write_state(self.library.vfs_mut(), *id, stored) {
                    log::warn!("state of {} not written: {e}", id.number());
                }
                Vec::new()
            }
            StoreCmd::Tx(TxStore::MarkDoneQueued(id, done, at)) => {
                if let Err(e) = agenda::write_done_queued(self.library.vfs_mut(), *id, done, *at) {
                    log::warn!("state of {} not written: {e}", id.number());
                }
                Vec::new()
            }
            StoreCmd::Tx(TxStore::WriteTranscript(id, text)) => {
                match transcript::write_transcript(self.library.vfs_mut(), *id, text) {
                    Ok(()) => vec![StoreEvent::TranscriptWritten(*id)],
                    Err(e) => {
                        log::warn!("transcript of {} not written: {e}", id.number());
                        vec![StoreEvent::TxWriteFailed(*id)]
                    }
                }
            }
            StoreCmd::Tx(TxStore::Preview(id)) => {
                let text =
                    transcript::read_preview(self.library.vfs_mut(), *id, K_TX_PREVIEW_BYTES.get())
                        .map(|excerpt| excerpt.text)
                        .unwrap_or_default();
                vec![StoreEvent::Preview(*id, Excerpt::new(text))]
            }
            StoreCmd::Transcript(id) => {
                let result =
                    transcript::read_view(self.library.vfs_mut(), *id, K_TRANSCRIPT_VIEW_MAX.get());
                match &result {
                    Ok(text) => log::info!("transcript of {} read: {} B", id.number(), text.len()),
                    Err(e) => log::warn!("transcript of {} not read: {e:?}", id.number()),
                }
                vec![StoreEvent::Transcript(*id, result)]
            }
            StoreCmd::Agenda(cmd) => self.agenda(cmd, guard),
            StoreCmd::Outlet(cmd) => self.outlet(cmd, guard),
            StoreCmd::Stats(cmd) => self.stats(cmd),
            StoreCmd::Conn(cmd) => self.conn(cmd),
            // a job runs in `serve`, which hands its steps to the application while it works
            StoreCmd::Card(_) => Vec::new(),
            #[cfg(feature = "fieldlog")]
            StoreCmd::FieldAppend(block) => {
                let free = self.card.free_bytes().ok();
                crate::telemetry::append_block(
                    self.library.vfs_mut(),
                    self.card.is_mounted(),
                    free,
                    block.text(),
                );
                Vec::new()
            }
            StoreCmd::Delete(id) => {
                // A memo opened for the detail screen and never played still has its reader in
                // the slot; a file must not be removed while it is open.
                drop(self.take_reader());
                let closed = self.readers.revoke(*id);
                if closed > 0 {
                    log::info!(
                        "recording {} deleted while {closed} page transfer(s) were open",
                        id.number()
                    );
                }
                match self.library.delete(*id) {
                    Ok(()) => {
                        // the transcript and the state line go with the recording
                        if let Err(e) = transcript::remove_all(self.library.vfs_mut(), *id) {
                            log::warn!("transcript of {} not removed: {e}", id.number());
                        }
                        // and so do its open copy and its organise state
                        if let Err(e) = agenda::remove_result(self.library.vfs_mut(), *id) {
                            log::warn!("result of {} not removed: {e}", id.number());
                        }
                        if let Err(e) = agenda::remove_org_state(self.library.vfs_mut(), *id) {
                            log::warn!("organise state of {} not removed: {e}", id.number());
                        }
                        vec![StoreEvent::Deleted(*id)]
                    }
                    Err(e) => {
                        log::warn!("recording {} not deleted: {e}", id.number());
                        vec![StoreEvent::DeleteFailed]
                    }
                }
            }
        }
    }

    /// What a list load adds for the agenda: the `.OGS` files with the transcripts (the queue is
    /// rebuilt from them once the agenda is loaded) and the derived index (Home, Standby and the
    /// Menu read it before anything else is loaded). A few KB and one 65 KB file at `P_CAPACITY`.
    fn agenda_scan(&mut self) -> Vec<StoreEvent> {
        let mut answers = Vec::with_capacity(4);
        let last = stats::read(self.library.vfs_mut())
            .map(|read| read.stats.last_status())
            .unwrap_or_default();
        answers.push(StoreEvent::Last(last));
        match agenda::org_entries(&mut self.library) {
            Ok(entries) => {
                let since = stats::read(self.library.vfs_mut())
                    .ok()
                    .and_then(|read| read.stats.org_since());
                let unmentioned =
                    agenda::org_unmentioned(&mut self.library, &entries).unwrap_or_default();
                answers.push(StoreEvent::OrgCard(OrgCard { since, unmentioned }));
                answers.push(StoreEvent::OrgStates(entries));
            }
            Err(e) => log::warn!("organise states not read: {e}"),
        }
        answers.push(StoreEvent::Index(agenda::load_index(
            self.library.vfs_mut(),
        )));
        answers
    }

    /// The agenda's load folds the journal only up to what the outbox derived; the `app` applies
    /// the rest one record at a time.
    fn fold_to(&self) -> Option<u64> {
        let outbox = self.outbox.as_ref().filter(|outbox| outbox.exists())?;
        Some(outbox.state().jseq)
    }

    /// The epoch of a new outbox: none until the radio has run, a true random one after.
    fn epoch() -> Epoch {
        Epoch::drawn(radio::has_run(), sysinfo::random_u64())
    }

    /// The UTC second the outbox's gap spans end at; 0 before the clock is set.
    fn now() -> UnixSecs {
        Some(UnixSecs::new(clock::system_secs()))
            .filter(|&t| is_plausible_time(t))
            .unwrap_or(UnixSecs::new(0))
    }

    /// The outbox after a list load: the marks and the recordings to report go to the `app`
    /// right before the list. An outlet that was never on has nothing to say (and
    /// writes nothing). A request in flight stays the new outbox's.
    fn open_outbox(&mut self, guard: Option<&BusyGuard>) -> Vec<StoreEvent> {
        let opened = outbox::open(&mut self.library, Self::now(), Self::epoch(), &mut || {
            feed(guard)
        });
        let mut opened = match opened {
            Ok(opened) => opened,
            Err(e) => {
                log::warn!("outbox not loaded: {e}");
                return Vec::new();
            }
        };
        let told = opened
            .outbox
            .exists()
            .then(|| StoreEvent::Outlet(opened.event));
        if let Some(mut previous) = self.outbox.take() {
            opened.outbox.inherit_flight(&mut previous);
        }
        self.outbox = Some(opened.outbox);
        told.into_iter().collect()
    }

    /// `STATS.JSN`: read, changed, written back, no answer. A card
    /// that is not there, or a write that fails, loses the count and says so in the log (the
    /// numbers only, never the file's text); a file that did not read starts again empty.
    /// `Read` writes nothing and is always answered, with an empty `Stats` for
    /// a card that is not there or a file that cannot be read, so the card on the screen never
    /// waits for an answer that does not come.
    fn stats(&mut self, cmd: &StatsStore) -> Vec<StoreEvent> {
        let mounted = self.card.is_mounted();
        if !mounted {
            log::warn!("stats: no card, {} lost", stats_what(cmd));
        }
        if matches!(cmd, StatsStore::Read) {
            let stats = if mounted {
                match stats::read(self.library.vfs_mut()) {
                    Ok(read) => {
                        if read.damaged {
                            log::warn!("stats: STATS.JSN did not read");
                        }
                        read.stats
                    }
                    Err(e) => {
                        log::warn!("stats: not read: {e}");
                        Stats::new()
                    }
                }
            } else {
                Stats::new()
            };
            return vec![StoreEvent::Stats(Box::new(stats))];
        }
        if mounted {
            match stats::run(self.library.vfs_mut(), cmd) {
                Ok(false) => {}
                Ok(true) => log::warn!("stats: STATS.JSN did not read, started again"),
                Err(e) => log::warn!("stats: {} not written: {e}", stats_what(cmd)),
            }
        }
        Vec::new()
    }

    /// An order for `NOTA/CONN/`. A missing card fails it; a state that starts a first sync says why in the
    /// log (the reason, never the file's text).
    fn conn(&mut self, cmd: &ConnStore) -> Vec<StoreEvent> {
        if !self.card.is_mounted() {
            log::warn!("conn: no card, {cmd:?} failed");
            return vec![StoreEvent::Conn(conn::failed(cmd))];
        }
        let (event, error) = conn::run(self.library.vfs_mut(), cmd);
        if let Some(e) = error {
            log::warn!("conn: {cmd:?} failed: {e}");
        }
        if let ConnEvent::Loaded {
            slot,
            state: Err(why),
        } = &event
        {
            if *why != Fresh::Missing {
                log::warn!("conn: state {} is {why:?}, a first sync", slot.number());
            }
        }
        vec![StoreEvent::Conn(event)]
    }

    /// An order for the outbox. A missing card fails the ones with an answer; a missing outbox is
    /// opened first (it writes nothing until its first append).
    fn outlet(&mut self, cmd: &OutletStore, guard: Option<&BusyGuard>) -> Vec<StoreEvent> {
        let usable = self.card.is_mounted();
        if usable && self.outbox.is_none() {
            self.open_outbox(guard);
        }
        let answer = match (&mut self.outbox, usable) {
            (Some(outbox), true) => outbox::run(outbox, &mut self.library, cmd, Self::epoch()),
            _ => match cmd {
                OutletStore::Append { .. } | OutletStore::Start { .. } => Some(OutletEvent::Failed),
                OutletStore::Build { .. } => Some(OutletEvent::BuildFailed),
                // a card that is gone knows no memo: the run ends at its first append
                OutletStore::Known(_) => Some(OutletEvent::Known(Vec::new())),
                // the card cannot give the line: the page is told it is not there
                OutletStore::Undo(UndoStore::Read(n)) => {
                    Some(OutletEvent::UndoRead { n: *n, line: None })
                }
                OutletStore::Withdraw(_)
                | OutletStore::Settle { .. }
                | OutletStore::Tidy
                | OutletStore::Clear { .. }
                | OutletStore::Status
                | OutletStore::DropAudio
                | OutletStore::Command(_)
                | OutletStore::Undo(_) => None,
            },
        };
        answer.map(StoreEvent::Outlet).into_iter().collect()
    }

    /// The master copy's commands. The thread holds no agenda: the `app` sends the
    /// texts, which are written as they are. A write that has no answer and fails is logged and
    /// found again by the next load (`reconcile`) or the next mark.
    fn agenda(&mut self, cmd: &AgendaStore, guard: Option<&BusyGuard>) -> Vec<StoreEvent> {
        let mounted = self.card.is_mounted();
        match cmd {
            AgendaStore::Load => vec![self.agenda_load(mounted, guard)],
            AgendaStore::Append(record) => vec![if mounted {
                self.agenda_append(record)
            } else {
                StoreEvent::AgendaFailed(AgendaFailure::Append)
            }],
            AgendaStore::Compact {
                snapshot, image, ..
            } => {
                vec![self.agenda_compact(mounted, snapshot, image.as_ref(), guard)]
            }
            AgendaStore::WriteResult(id, text) => {
                let done = mounted
                    .then(|| agenda::write_result_text(self.library.vfs_mut(), *id, text.as_str()));
                self.agenda_logged("result", done);
                Vec::new()
            }
            AgendaStore::WriteIndex(text) => {
                let done =
                    mounted.then(|| agenda::write_index(self.library.vfs_mut(), text.as_str()));
                self.agenda_logged("index", done);
                Vec::new()
            }
            AgendaStore::MarkOrg { id, state, at } => {
                let line = agenda::org_line(*state, *at);
                let done =
                    mounted.then(|| agenda::write_org_state(self.library.vfs_mut(), *id, &line));
                self.agenda_logged("organise state", done);
                Vec::new()
            }
            AgendaStore::ClearOrg(id) => {
                let done = mounted.then(|| agenda::remove_org_state(self.library.vfs_mut(), *id));
                self.agenda_logged("organise state removal", done);
                Vec::new()
            }
            AgendaStore::ReadMemo(id) => vec![self.agenda_read_memo(*id)],
        }
    }

    fn agenda_logged(&self, what: &str, done: Option<std::io::Result<()>>) {
        match done {
            Some(Ok(())) => {}
            Some(Err(e)) => log::warn!("{what} not written: {e}"),
            None => log::warn!("{what} not written: no card"),
        }
    }

    /// The full load: the snapshot and the journal in 8 KiB pieces (the watchdog fed after each),
    /// then `reconcile` (a committed memo without its `.ORG` gets it, a leftover `.OTM` or the
    /// `.OGS` of a committed memo goes). A capture in progress defers the load: it fails as `Load`
    /// and the `app` asks again with the next list load, which follows the capture.
    fn agenda_load(&mut self, mounted: bool, guard: Option<&BusyGuard>) -> StoreEvent {
        if !mounted || self.capturing.is_some() {
            return StoreEvent::AgendaFailed(AgendaFailure::Load);
        }
        let mut tick = || feed(guard);
        let began = std::time::Instant::now();
        let fold_to = self.fold_to();
        match agenda::load_folded_to(self.library.vfs_mut(), fold_to, &mut tick) {
            Ok((folded, tail, journal_len, from_image)) => {
                trace!(
                    "       store: agenda folded in {} ms ({})",
                    began.elapsed().as_millis(),
                    if from_image { "image" } else { "text" }
                );
                match agenda::reconcile_ticking(&mut self.library, &folded.agenda, &mut tick) {
                    Ok(done) if done != agenda::Reconciled::default() => {
                        log::info!("agenda reconciled: {done:?}");
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("agenda files not reconciled: {e}"),
                }
                StoreEvent::AgendaLoaded {
                    agenda: LoadedAgenda::with_tail(folded.agenda, tail),
                    seq: folded.seq,
                    journal_len,
                }
            }
            Err(e) => {
                log::warn!("agenda not loaded: {e}");
                StoreEvent::AgendaFailed(agenda::load_failure(&e))
            }
        }
    }

    fn agenda_append(&mut self, record: &nota_core::agenda::journal::Record) -> StoreEvent {
        let vfs = self.library.vfs_mut();
        match agenda::append(vfs, record).and_then(|()| agenda::journal_len(vfs)) {
            Ok(journal_len) => StoreEvent::Appended {
                seq: record.seq,
                journal_len,
            },
            Err(e) => {
                log::warn!("record {} not appended: {e}", record.seq);
                StoreEvent::AgendaFailed(AgendaFailure::Append)
            }
        }
    }

    /// Writes the snapshot out in 4 KiB pieces; before each it feeds the watchdog and asks whether
    /// a capture or a playback is waiting, and then gives the card up (the old snapshot and journal
    /// stay valid). Not at all while a capture runs.
    fn agenda_compact(
        &mut self,
        mounted: bool,
        snapshot: &Payload,
        image: Option<&ImagePayload>,
        guard: Option<&BusyGuard>,
    ) -> StoreEvent {
        if !mounted || self.capturing.is_some() {
            return StoreEvent::AgendaFailed(AgendaFailure::Compact);
        }
        let urgent = Arc::clone(&self.urgent);
        let mut keep_going = || {
            feed(guard);
            urgent.load(Ordering::Relaxed) == 0
        };
        let result =
            agenda::compact_text_until(self.library.vfs_mut(), snapshot.as_str(), &mut keep_going);
        match result {
            Ok(()) => {
                self.agenda_image(image, &mut keep_going);
                StoreEvent::Compacted
            }
            Err(e) => {
                log::warn!("agenda not compacted: {e}");
                StoreEvent::AgendaFailed(AgendaFailure::Compact)
            }
        }
    }

    /// The binary image after a compaction: a cache, so a failure or an interruption
    /// is logged and the next load reads the text. Without an image the old one goes: it belongs
    /// to a snapshot that is gone.
    fn agenda_image(&mut self, image: Option<&ImagePayload>, keep_going: &mut dyn FnMut() -> bool) {
        let vfs = self.library.vfs_mut();
        let began = std::time::Instant::now();
        let done = match image {
            Some(image) => agenda::write_image_until(vfs, image.as_bytes(), keep_going)
                .map(|()| image.as_bytes().len()),
            None => agenda::remove_image(vfs).map(|()| 0),
        };
        match done {
            Ok(bytes) => log::info!(
                "agenda image: {bytes} B in {} ms",
                began.elapsed().as_millis()
            ),
            Err(e) => log::warn!("agenda image not written: {e}"),
        }
    }

    /// What organising a memo needs from the card: its transcript and when it was recorded.
    fn agenda_read_memo(&mut self, id: RecordingId) -> StoreEvent {
        let recorded_at = self.library.find(id).and_then(|meta| meta.recorded_at());
        let transcript = transcript::read_transcript(self.library.vfs_mut(), id)
            .ok()
            .map(Payload::new);
        let audio = transcript::read_stored(self.library.vfs_mut(), id)
            .ok()
            .flatten()
            .and_then(|stored| stored.audio());
        StoreEvent::MemoRead {
            id,
            recorded_at,
            transcript,
            audio,
        }
    }

    /// Answers the web page from the scan this thread keeps: no card access for the
    /// list, one file open for a recording.
    fn web(&mut self, query: WebQuery) -> WebAnswer {
        self.mount_for_page();
        match query {
            WebQuery::List {
                offset,
                count,
                scope,
            } => WebAnswer::List(if self.card.is_mounted() {
                Ok(self
                    .library
                    .page_of(offset, count, self.capturing, scope.pick()))
            } else {
                Err(ListError::NoCard)
            }),
            WebQuery::Metas(ids) => WebAnswer::Metas(
                ids.iter()
                    .filter(|id| self.card.is_mounted() && Some(**id) != self.capturing)
                    .filter_map(|&id| self.library.find(id))
                    .collect(),
            ),
            WebQuery::Open(id) => WebAnswer::Open(if self.card.is_mounted() {
                self.readers.open(&mut self.library, id, self.capturing)
            } else {
                Err(OpenError::NotFound)
            }),
            WebQuery::Status => WebAnswer::Status(self.card_use(), self.last_times()),
            WebQuery::Stats => WebAnswer::Stats(
                self.card
                    .is_mounted()
                    .then(|| stats::read(self.library.vfs_mut()).ok())
                    .flatten()
                    .map(|read| read.stats.months),
            ),
            WebQuery::Exists(id) => WebAnswer::Exists(
                self.card.is_mounted()
                    && self.capturing != Some(id)
                    && self.library.find(id).is_some(),
            ),
            WebQuery::Transcript(id) => WebAnswer::Transcript(self.transcript(id)),
            WebQuery::Preview(id) => WebAnswer::Preview(
                self.card
                    .is_mounted()
                    .then(|| {
                        transcript::read_preview(
                            self.library.vfs_mut(),
                            id,
                            K_TX_PREVIEW_BYTES.get(),
                        )
                        .map(|excerpt| excerpt.text)
                        .ok()
                    })
                    .flatten(),
            ),
        }
    }

    /// The text of a transcript and the time and model of its state line (the line may be
    /// missing: the text is what counts).
    fn transcript(&mut self, id: RecordingId) -> Option<TranscriptRead> {
        if !self.card.is_mounted() {
            return None;
        }
        let text = transcript::read_transcript(self.library.vfs_mut(), id)
            .inspect_err(|e| log::warn!("transcript of {} not read: {e}", id.number()))
            .ok()?;
        let stored = transcript::read_stored(self.library.vfs_mut(), id)
            .ok()
            .flatten();
        Some(TranscriptRead {
            text,
            at: stored.as_ref().and_then(|s| s.at()),
            model: stored
                .as_ref()
                .map_or_else(String::new, |s| s.model().to_string()),
        })
    }

    /// Web mode shows no screen with the card poll (it runs on Home and Memos only), so a card
    /// put in while the page is open would never be found: a page request with no card mounted
    /// tries the mount, at most once per `K_CARD_POLL`. No timer and no wake-up of its own: the
    /// request is the trigger.
    fn mount_for_page(&mut self) {
        if self.card.is_mounted() || self.drive.is_some() {
            return;
        }
        let due = self
            .page_mount_tried
            .is_none_or(|at| at.elapsed() >= Duration::from_millis(K_CARD_POLL.get()));
        if !due {
            return;
        }
        self.page_mount_tried = Some(Instant::now());
        self.mounted_for_page = self.open();
        if self.mounted_for_page {
            log::info!("store: a page request found the card");
        }
    }

    /// The four last times of the status: `STATS.JSN` and the outbox's state.
    /// *Never* without a card.
    fn last_times(&mut self) -> LastTimes {
        if !self.card.is_mounted() {
            return LastTimes::default();
        }
        let outlet = self.outbox.as_ref().map(|outbox| outbox.state().last);
        stats::last_times(self.library.vfs_mut(), outlet.as_ref())
    }

    /// The count from the scan and the space from the file system; `None` if the card is not
    /// mounted or does not answer.
    fn card_use(&self) -> Option<CardUse> {
        if !self.card.is_mounted() {
            return None;
        }
        let (total, free) = sdcard::mount_usage()
            .inspect_err(|e| log::warn!("card space not read: {e}"))
            .ok()?;
        Some(CardUse {
            recordings: self.library.page(0, 0, self.capturing).total,
            free,
            total,
        })
    }

    /// Mounts the card if it is not mounted and reads the recordings folder; a card that cannot
    /// be mounted or read is left unmounted. The headers of the newest recordings are repaired
    /// after a fresh mount.
    fn open(&mut self) -> bool {
        self.open_checked().is_some()
    }

    /// [`Store::open`] that also says whether a recording was repaired by the mount's check (`Some(true)`); `None` when the card
    /// is not usable.
    fn open_checked(&mut self) -> Option<bool> {
        self.ensure_keys();
        let fresh = !self.card.is_mounted();
        let mount_began = Instant::now();
        self.refused = None;
        if let Err(e) = self.card.mount() {
            self.refused = self.card.take_refusal().map(Unreadable::of);
            match e {
                CardError::NoCard => trace!("       store: no card"),
                other => {
                    log::warn!(
                        "card not usable: {other} ({:?}, refused: {:?})",
                        self.card.last_error(),
                        self.refused
                    );
                    #[cfg(feature = "fieldlog")]
                    field::mounted(mount_began.elapsed(), false);
                }
            }
            return None;
        }
        #[cfg(feature = "fieldlog")]
        if fresh {
            field::mounted(mount_began.elapsed(), true);
        }
        if fresh {
            log::info!(
                "card mounted in {} ms ({}): {:?}",
                mount_began.elapsed().as_millis(),
                if self.card.is_encrypted() {
                    "encrypted"
                } else {
                    "plain"
                },
                self.card.info()
            );
        }
        if let Err(e) = self.library.scan() {
            log::warn!("recordings folder not readable: {e}");
            self.unmount();
            return None;
        }
        Some(fresh && self.repair_newest())
    }

    /// What a failed mount means for the application: the card is there and the device does not mount it (`CardRefused`), or no card
    /// answers (`NoCard`).
    fn card_missing(&mut self) -> StoreEvent {
        self.refused
            .take()
            .map_or(StoreEvent::NoCard, StoreEvent::CardRefused)
    }

    /// Unmounts the card. A reader that was left for the `stream` thread and not taken, and
    /// every reader of the page, are closed first: no file may outlive the mount.
    fn unmount(&mut self) {
        drop(self.take_reader());
        self.capturing = None;
        let closed = self.readers.revoke_all();
        if closed > 0 {
            log::info!("{closed} page transfer(s) ended by the unmount");
        }
        self.card.unmount();
    }

    fn take_reader(&self) -> Option<PlaybackReader<File>> {
        self.play_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Puts the reader into the slot. One that is still there was never taken (a memo was opened
    /// for its detail screen and never played.3); it is closed.
    fn leave_reader(&mut self, reader: PlaybackReader<File>) {
        let stale = self
            .play_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(reader);
        if stale.is_some() {
            log::debug!("a recording was opened and never played: closing it");
        }
    }

    /// Whether a recording was patched.
    fn repair_newest(&mut self) -> bool {
        let mut patched = false;
        for (id, outcome) in self.library.repair_mount() {
            match outcome {
                Ok(Repair::Patched { data_len }) => {
                    patched = true;
                    log::info!("recording {} repaired: {data_len} B of audio", id.number())
                }
                Ok(other) => trace!("       store: recording {} {other:?}", id.number()),
                Err(e) => log::warn!("recording {} not checked: {e}", id.number()),
            }
        }
        patched
    }

    /// The store's part of a capture start: the card answers, the free space allows
    /// it, the next number is taken and the file is created with its header. The file waits in
    /// the slot for the `stream` thread; the start time is the system clock when it is plausible.
    fn begin_capture(&mut self) -> StoreEvent {
        // A record wake starts here with no list load before it, so nothing has
        // mounted the card yet.
        if !self.card.is_mounted() && !self.open() {
            return StoreEvent::CaptureRefused(CaptureRefusal::NoCard);
        }
        if !self.card.probe() {
            self.unmount();
            return StoreEvent::CaptureRefused(CaptureRefusal::NoCard);
        }
        let free = match self.card.free_bytes() {
            Ok(free) => free,
            Err(e) => {
                log::warn!("free space not read: {e}");
                return StoreEvent::CaptureRefused(CaptureRefusal::Io);
            }
        };
        if !may_start_capture(free) {
            return StoreEvent::CaptureRefused(CaptureRefusal::Full);
        }
        let started_at =
            Some(UnixSecs::new(clock::system_secs())).filter(|&t| is_plausible_time(t));
        match CaptureFile::create(&mut self.library, started_at) {
            Ok(file) => {
                let id = file.id();
                self.capturing = Some(id);
                self.leave(Pending {
                    file,
                    free_bytes: free,
                });
                StoreEvent::CaptureReady {
                    id,
                    started_at,
                    free_bytes: free,
                }
            }
            Err(CaptureError::NumbersExhausted) => StoreEvent::CaptureRefused(CaptureRefusal::Full),
            Err(CaptureError::Io(e)) => {
                log::warn!("capture file not created: {e}");
                StoreEvent::CaptureRefused(CaptureRefusal::Io)
            }
        }
    }

    /// Puts the file into the slot. A file that is still there was never taken (the application
    /// asks for the next capture only after the last one ended); it is removed.
    fn leave(&mut self, pending: Pending) {
        let stale = self
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(pending);
        if let Some(stale) = stale {
            log::warn!("a capture file was never taken: removing it");
            if let Err(e) = stale.file.discard(self.library.vfs_mut()) {
                log::warn!("capture file not removed: {e}");
            }
        }
    }
}
