// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page on the device: the [`WebBackend`] the routes ask, and the
//! server that runs while the radio does.
//!
//! [`Web`] is the shared state of three threads. The web workers read it through [`WebBackend`]:
//! the list and a recording come from the `store` thread (`StoreHandle::ask`, at most
//! `K_WEB_REPLY`), a delete goes to the application as `Event::Web` with a [`Ticket`] and waits for
//! `Effect::WebReply`, and the status comes from a board the executor keeps current (the server
//! asks for the host name with every request, so nothing there may wait). The `app` thread is the
//! only writer of the board and of the activity record; the `net` thread starts the [`Server`]
//! when the radio is up and stops it before the radio goes down. Settings changes
//! and the clock go the same way as a delete; the executor refreshes the board's
//! settings view after every write, before the application answers, so the page that follows the
//! redirect already shows the new values.
//!
//! The agenda lives in the `app` thread only. A **read** of it is a job: the worker
//! registers a closure under a ticket and sends `WebEvent::Read`; the executor runs the closure
//! against the application before the event reaches it, on its own thread, and the closure hands
//! the owned result (built by `nota_web::device`) back to the worker within `K_WEB_REPLY`. A
//! change goes the same way as a delete: an event with a ticket and an answer as `WebReply`.

use std::collections::HashMap;
use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use nota_core::agenda::edit::{Edit, Env, ProjectEdit, TagEdit};
use nota_core::agenda::model::{ChangeId, EventId, ProjectId, QuestionId, TaskId};
use nota_core::app::App;
use nota_core::auth::{ApiToken, AuthError, PasswordHash, Scope as TokenScope, Tokens};
use nota_core::battery::BatteryReading;
use nota_core::boot::ResetScope;
use nota_core::cardcrypt::{CardAsk, CardFormat, CardRefusal, CardReply};
use nota_core::connect::oauth::Connect;
use nota_core::connect::{Back, Epoch, First, Seeds, SetupAsk, SetupView, Slot};
use nota_core::date::CivilDate;
use nota_core::format::is_plausible_time;
use nota_core::organise::queue::OrgState;
use nota_core::outlet::command::{plan_one, Outcome};
use nota_core::outlet::wire::json::to_vec;
use nota_core::outlet::wire::{
    Command, CommandOp, EventRecord, ItemKind, MemoRecord, QuestionRecord, RefusalClass, TaskRecord,
};
use nota_core::params::{
    K_AP_ADDR, K_AUTH_ITER, K_WEB_CHUNK, K_WEB_IO_TIMEOUT, K_WEB_REPLY, K_WEB_ROWS, K_WEB_WORKERS,
    P_HOSTNAME,
};
use nota_core::recording::{Meta, RecordingId};
use nota_core::settings::sending::{ConnCard, Stops};
use nota_core::settings::{SettingsChange, Ssid, UiSettings, ZoneName};
use nota_core::stats::LastTimes;
use nota_core::time::Millis;
use nota_core::transcribe::answer::{KeyOutcome, Problem};
use nota_core::transcribe::state::MemoState;
use nota_core::usage::{Months, Prices};
use nota_core::view::TxStatusView;
use nota_core::vocab::{VocabEdit, Vocabulary};
use nota_core::volume::VolumeLevel;
use nota_core::web::{
    Activity as ActivityReading, ConnAsk, JoinError, KeptPlan, NetEvent, Ticket, WebEvent, WebReply,
};
use nota_core::{Event, UnixSecs};
use nota_platform::clock;
use nota_platform::memory::InternalBuffer;
use nota_platform::sysinfo;
use nota_storage::{OpenError as StoreOpenError, Reader};
use nota_web::backend::{
    ApiEvents, ApiPage, ApiTasks, ApiWrite, AuthCell, BackendError, CardSpace, EditOutcome,
    EventDetail, Export, ImportHold, IsoWeek, JoinProgress, KeyCheck, KeyCheckResult, ListPage,
    MemoFilter, MemoOrg, MemoTx, MonthView, NetworkMode, OpenError, OrgStatus, OutletView,
    PreviewError, ProjectCard, RecordingBody, RowMark, RowOrg, SettingsSummary, SettingsView,
    Status, TagChip, TaskChoices, TaskDate, TaskDetail, TaskFilter, TaskPage, Transcript, TxStatus,
    WaitingQuestion, WebBackend, WeekView, Writes, YearMonth,
};
use nota_web::backend::{Checked, ConnRow, ExistingView, FirstSync, Kept, SignPanel};
use nota_web::device::export as exporting;
use nota_web::device::memos::{self, OrgInputs};
use nota_web::device::{api, projects, questions, stats, tasks, Read as DeviceRead};
use nota_web::dns::{self, DnsHandle};
use nota_web::server::{Job, Role, STACK_SIZE};
use nota_web::{Activity, ChunkPool, ReadAt, Service};

use nota_core::settings::KeyState;
use nota_core::transcribe::queue::PerState;

use crate::store::{AskError, ListError, Scope, StoreHandle, WebAnswer, WebQuery};

/// The port of the page.
pub const PORT: u16 = 80;
/// Below `store` (5), `app` (6) and `stream` (8): the recorder always wins the CPU.
const WORKER_PRIORITY: u8 = 4;
const FIRMWARE: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("NOTA_BUILD"), ")");
/// The wait between two asks for the plan of an import while the agenda is being loaded.
const IMPORT_RETRY_MS: u64 = 250;
/// How long the page waits for the `app` thread's plan of an import: a pass over a full list takes
/// seconds on the board, and a read the worker gave up on is planned for nothing.
const IMPORT_PLAN_WAIT: Duration = Duration::from_secs(60);
/// The wait for the recovery code (the store thread draws the secret) and for an adopt (it reads, mounts and stores the key): both come
/// between its other commands, and a compaction or a list load can be under way.
const CARD_DRAW_WAIT: Duration = Duration::from_secs(10);

/// The join that setup mode starts when a network is saved, as the board follows it.
#[derive(Clone, PartialEq, Eq)]
enum SetupJoin {
    Idle,
    Joining(Ssid),
    Joined,
    Failed(Ssid, JoinError),
}

/// What the executor knows and the page shows.
struct Board {
    battery: BatteryReading,
    network: NetworkMode,
    addr: Ipv4Addr,
    host: Option<String>,
    networks: Vec<Ssid>,
    zone: Option<ZoneName>,
    /// The stored `setup.done`, read at a web session's start and set when the page's write was
    /// saved.
    setup_done: bool,
    /// The stored `crash.rec` bytes and whether the dump partition holds a core dump, read at a web session's start.
    crash_blob: Option<Vec<u8>>,
    core_dump: bool,
    setup: bool,
    /// Whether the device lock is on, as the application holds it (the page cannot set, show or clear it); `None` before it is told.
    lock: Option<bool>,
    join: SetupJoin,
    /// The device settings the executor reads after every write and at a session start. The last-sync times are not here: the `store` thread reads them from the card
    /// with the status.
    ui: UiSettings,
    volume: VolumeLevel,
    /// The application's transcription state, copied by the executor after each work step while
    /// web mode runs: the status fields, every memo that is not *not queued*,
    /// and where the key check stands.
    tx: TxStatusView,
    memos: Vec<(RecordingId, MemoState)>,
    key_check: KeyCheck,
}

impl Board {
    fn new() -> Board {
        Board {
            battery: BatteryReading::none(),
            network: NetworkMode::Hotspot {
                ssid: String::new(),
            },
            addr: Ipv4Addr::UNSPECIFIED,
            host: None,
            networks: Vec::new(),
            zone: None,
            setup_done: false,
            crash_blob: None,
            core_dump: false,
            setup: false,
            lock: None,
            join: SetupJoin::Idle,
            ui: UiSettings::DEFAULT,
            volume: VolumeLevel::DEFAULT,
            tx: TxStatusView {
                transcribe: false,
                key: KeyState::NotSet,
                counts: PerState::default(),
                last_done: None,
                last_failure: None,
                last_skip: None,
                sending: Stops::none(),
            },
            memos: Vec::new(),
            key_check: KeyCheck::Idle,
        }
    }

    /// The setup join ended with this event; a join that setup did not start changes nothing.
    fn join_ended(&mut self, event: &NetEvent) {
        match (&self.join, event) {
            (SetupJoin::Joining(_), NetEvent::Joined { .. }) => self.join = SetupJoin::Joined,
            (SetupJoin::Joining(ssid), NetEvent::JoinFailed(error)) => {
                self.join = SetupJoin::Failed(ssid.clone(), *error);
            }
            _ => {}
        }
    }

    /// The save was refused or failed: no join was started.
    fn abandon_join(&mut self, ssid: &Ssid) {
        if self.join == SetupJoin::Joining(ssid.clone()) {
            self.join = SetupJoin::Idle;
        }
    }
}

/// Answers to the page's requests that went through the application, by ticket.
struct Replies {
    next: AtomicU32,
    waiting: Mutex<HashMap<Ticket, Sender<WebReply>>>,
    /// The Card section's asks: the answer is a `CardReply` (it may carry the recovery code), not a `WebReply`.
    cards: Mutex<HashMap<Ticket, Sender<CardReply>>>,
}

impl Replies {
    fn register(&self) -> (Ticket, Receiver<WebReply>) {
        let ticket = Ticket::new(self.next.fetch_add(1, Ordering::Relaxed));
        let (reply, answer) = mpsc::channel();
        lock(&self.waiting).insert(ticket, reply);
        (ticket, answer)
    }

    fn forget(&self, ticket: Ticket) {
        lock(&self.waiting).remove(&ticket);
    }

    fn register_card(&self) -> (Ticket, Receiver<CardReply>) {
        let ticket = Ticket::new(self.next.fetch_add(1, Ordering::Relaxed));
        let (reply, answer) = mpsc::channel();
        lock(&self.cards).insert(ticket, reply);
        (ticket, answer)
    }

    fn forget_card(&self, ticket: Ticket) {
        lock(&self.cards).remove(&ticket);
    }

    /// `false` when nobody waits for the ticket any more (the worker gave up).
    fn answer_card(&self, ticket: Ticket, reply: CardReply) -> bool {
        let waiting = lock(&self.cards).remove(&ticket);
        waiting.is_some_and(|waiting| waiting.send(reply).is_ok())
    }

    /// `false` when nobody waits for the ticket any more (the worker gave up).
    fn answer(&self, ticket: Ticket, reply: WebReply) -> bool {
        let waiting = lock(&self.waiting).remove(&ticket);
        waiting.is_some_and(|waiting| waiting.send(reply).is_ok())
    }
}

/// A read of the application a worker wants done on the `app` thread; it gets the application and
/// the UTC time (`None` while the clock is not set) and hands its result back itself.
type ReadJob = Box<dyn FnOnce(&App, Option<UnixSecs>) + Send>;

struct Inner {
    store: StoreHandle,
    events: SyncSender<Event>,
    board: Mutex<Board>,
    replies: Replies,
    /// The reads that wait for the `app` thread, by ticket.
    reads: Mutex<HashMap<Ticket, ReadJob>>,
    activity: Mutex<Arc<Activity>>,
    /// The page password and the API tokens, loaded at web mode's start.
    auth: AuthCell,
    /// The import plan the page keeps for `K_IMP_HOLD`.
    import: ImportHold,
}

/// The shared state of the page; clones share it.
#[derive(Clone)]
pub struct Web {
    inner: Arc<Inner>,
}

impl Web {
    pub fn new(store: StoreHandle, events: SyncSender<Event>) -> Web {
        Web {
            inner: Arc::new(Inner {
                store,
                events,
                board: Mutex::new(Board::new()),
                replies: Replies {
                    next: AtomicU32::new(0),
                    waiting: Mutex::new(HashMap::new()),
                    cards: Mutex::new(HashMap::new()),
                },
                reads: Mutex::new(HashMap::new()),
                activity: Mutex::new(Arc::new(Activity::new())),
                auth: AuthCell::new(),
                import: ImportHold::new(),
            }),
        }
    }

    /// A new web session starts: the idle time counts from now, no setup join is running, and the
    /// page's settings view is read again.
    pub fn session_started(&self, networks: Vec<Ssid>, zone: Option<ZoneName>) {
        *lock(&self.inner.activity) = Arc::new(Activity::new());
        self.settings_stored(networks, zone);
        lock(&self.inner.board).join = SetupJoin::Idle;
    }

    /// The settings were written: the page's settings view shows what is stored now.
    pub fn settings_stored(&self, networks: Vec<Ssid>, zone: Option<ZoneName>) {
        let mut board = lock(&self.inner.board);
        board.networks = networks;
        board.zone = zone;
    }

    /// A device setting was written (or a session starts): the page's device block shows what is
    /// stored now.
    pub fn device_stored(&self, ui: UiSettings, volume: VolumeLevel) {
        let mut board = lock(&self.inner.board);
        board.ui = ui;
        board.volume = volume;
    }

    /// Web mode starts: the password and the tokens the settings hold replace what was in RAM.
    pub fn auth_loaded(&self, password: Option<PasswordHash>, tokens: Tokens) {
        self.inner.auth.load(password, tokens);
    }

    /// Web mode starts and the stored password could not be read: the page stays closed (the gate
    /// answers `password_unreadable`) and no token is valid.
    pub fn auth_unreadable(&self) {
        self.inner.auth.load_unreadable();
    }

    /// Web mode starts: the first setup's mark the settings hold.
    pub fn setup_loaded(&self, done: bool) {
        lock(&self.inner.board).setup_done = done;
    }

    /// Web mode starts: the crash records' bytes and the core dump's presence, as the device holds them (a crash is kept at a start, so
    /// they do not change while the page is served).
    pub fn crashes_loaded(&self, blob: Option<Vec<u8>>, core_dump: bool) {
        let mut board = lock(&self.inner.board);
        board.crash_blob = blob;
        board.core_dump = core_dump;
    }

    /// Web mode ends: the tokens to store if one was used since they were last stored, once
    /// (the *last used* time is never written per request).
    pub fn auth_unsaved(&self) -> Option<Tokens> {
        self.inner.auth.take_unsaved()
    }

    /// Runs `f` with the way a password or token change reaches the settings (a ticketed event to
    /// the application, as every page change) and the true random generator, which runs while the
    /// radio does.
    fn with_writes<T>(&self, f: impl FnOnce(&mut Writes<'_>) -> T) -> T {
        let persist = |change| self.change(change);
        let mut random = sysinfo::random_u64;
        f(&mut Writes {
            persist: &persist,
            random: &mut random,
        })
    }

    /// The server's activity for `Effect::QueryActivity`.
    pub fn activity(&self) -> ActivityReading {
        lock(&self.inner.activity).snapshot()
    }

    /// The requests of the current web session not yet counted (debug telemetry).
    #[cfg(feature = "telemetry")]
    pub fn take_requests(&self) -> u32 {
        lock(&self.inner.activity).take_requests()
    }

    /// What the radio reported, for the status page and the settings view.
    pub fn net_event(&self, event: &NetEvent) {
        let mut board = lock(&self.inner.board);
        board.join_ended(event);
        match event {
            NetEvent::Joined { ip, ssid } => {
                board.network = NetworkMode::Home { ssid: ssid.clone() };
                board.addr = *ip;
                board.host = Some(P_HOSTNAME.to_string());
            }
            NetEvent::HotspotUp { ap } => {
                board.network = NetworkMode::Hotspot {
                    ssid: ap.ssid.clone(),
                };
                board.addr = ap.addr;
                board.host = None;
            }
            NetEvent::MdnsName(name) => board.host = Some(name.clone()),
            NetEvent::Stopped => {
                board.network = Board::new().network;
                board.addr = Ipv4Addr::UNSPECIFIED;
                board.host = None;
            }
            NetEvent::JoinFailed(_)
            | NetEvent::ApStations(_)
            | NetEvent::Lost
            | NetEvent::Rejoined
            | NetEvent::WebUp
            | NetEvent::WebDown
            | NetEvent::Sync(_) => {}
        }
    }

    /// The application's state that the page shows.
    pub fn app_state(&self, battery: BatteryReading, setup: bool, device_lock: Option<bool>) {
        let mut board = lock(&self.inner.board);
        board.battery = battery;
        board.setup = setup;
        board.lock = device_lock;
    }

    /// The application's transcription state after a work step; `memos` is its queue.
    pub fn tx_state(
        &self,
        view: TxStatusView,
        memos: impl Iterator<Item = (RecordingId, MemoState)> + Clone,
    ) {
        let mut board = lock(&self.inner.board);
        board.tx = view;
        if !board.memos.iter().copied().eq(memos.clone()) {
            board.memos = memos.collect();
        }
    }

    /// What the service said to the key check (`TxEvent::KeyCheck`).
    pub fn key_checked(&self, outcome: KeyOutcome) {
        let result = match outcome {
            KeyOutcome::Accepted => KeyCheckResult::Accepted,
            KeyOutcome::Rejected => KeyCheckResult::Rejected,
            KeyOutcome::Unavailable { .. } => KeyCheckResult::Unreachable,
        };
        lock(&self.inner.board).key_check = KeyCheck::Done(result);
    }

    fn memo_state(&self, id: RecordingId) -> MemoState {
        let board = self.board();
        board
            .memos
            .binary_search_by_key(&id, |(held, _)| *held)
            .map_or(MemoState::NotQueued, |at| board.memos[at].1)
    }

    /// Hands the application's answer to the worker that waits for it.
    pub fn answer(&self, ticket: Ticket, reply: WebReply) -> bool {
        self.inner.replies.answer(ticket, reply)
    }

    /// Hands the application's answer to a Card section ask to the worker that waits for it.
    pub fn answer_card(&self, ticket: Ticket, reply: CardReply) -> bool {
        self.inner.replies.answer_card(ticket, reply)
    }

    /// Runs the read a worker registered under `ticket` (the executor, on the `app` thread, before
    /// the event reaches the application). A worker that gave up has taken its job back already.
    pub fn run_read(&self, ticket: Ticket, app: &App, now: Option<UnixSecs>) {
        let job = lock(&self.inner.reads).remove(&ticket);
        match job {
            Some(job) => job(app, now),
            None => log::warn!("web: nobody waits for the read {ticket:?} any more"),
        }
    }

    /// The record of a task or an event as the API lists it, written as JSON; `None` when the item
    /// is not there or the application did not answer.
    fn item_record(&self, kind: ItemKind, id: Option<u32>) -> Option<Vec<u8>> {
        let id = id?;
        self.read(move |reader, _| match kind {
            ItemKind::Task => {
                let task = TaskId::new(id).and_then(|id| reader.agenda.task(id))?;
                to_vec(&TaskRecord::of(reader.agenda, task)).ok()
            }
            ItemKind::Event => {
                let event = EventId::new(id).and_then(|id| reader.agenda.event(id))?;
                to_vec(&EventRecord::of(reader.agenda, event)).ok()
            }
        })
        .flatten()
    }

    /// One read of the application, run on the `app` thread; `None` when it did not answer within
    /// `K_WEB_REPLY` or the event channel was full.
    fn app_read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&App, Option<UnixSecs>) -> T + Send + 'static,
    ) -> Option<T> {
        self.app_read_within(Duration::from_millis(K_WEB_REPLY.get()), read)
    }

    /// [`Web::app_read`] with its own wait, for a read that is a long pass (the import's plan).
    fn app_read_within<T: Send + 'static>(
        &self,
        wait: Duration,
        read: impl FnOnce(&App, Option<UnixSecs>) -> T + Send + 'static,
    ) -> Option<T> {
        let ticket = Ticket::new(self.inner.replies.next.fetch_add(1, Ordering::Relaxed));
        let (hand_back, result) = mpsc::channel();
        lock(&self.inner.reads).insert(
            ticket,
            Box::new(move |app, now| {
                // The worker may have given up; its result is then of no use to anyone.
                let _ = hand_back.send(read(app, now));
            }),
        );
        let sent = self
            .inner
            .events
            .try_send(Event::Web(WebEvent::Read { ticket }));
        if sent.is_err() {
            log::warn!("web: the event channel is full, read refused");
            lock(&self.inner.reads).remove(&ticket);
            return None;
        }
        result
            .recv_timeout(wait)
            .inspect_err(|_| {
                log::warn!("web: no answer for the read {ticket:?} within {wait:?}");
                lock(&self.inner.reads).remove(&ticket);
            })
            .ok()
    }

    /// A read of the loaded agenda; `None` also while the agenda is not in memory (the executor
    /// asks for it, the next request finds it).
    fn read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&DeviceRead<'_>, &App) -> T + Send + 'static,
    ) -> Option<T> {
        self.app_read(move |app, now| {
            let agenda = app.agenda()?;
            let answers = app.answer_recordings();
            let reader = DeviceRead {
                agenda,
                org: app.org(),
                rule: app.tz_rule(),
                now,
                answers: &answers,
                remind: app.remind(),
            };
            Some(read(&reader, app))
        })
        .flatten()
    }

    /// The recordings that are answers to questions, in recording order. When the
    /// application does not answer, every recording is listed rather than none.
    fn answers(&self) -> Arc<[RecordingId]> {
        self.app_read(|app, _| app.answer_recordings())
            .unwrap_or_default()
            .into()
    }

    /// One page of the list from `scope`.
    fn page(&self, offset: usize, count: usize, scope: Scope) -> Result<ListPage, BackendError> {
        match self.ask(WebQuery::List {
            offset,
            count,
            scope,
        }) {
            Ok(WebAnswer::List(Ok(page))) => Ok(ListPage {
                total: page.total,
                offset: page.offset,
                rows: page.rows,
            }),
            Ok(WebAnswer::List(Err(ListError::NoCard))) => Err(BackendError::NoCard),
            Ok(_) | Err(_) => Err(BackendError::Unavailable),
        }
    }

    fn ask(&self, query: WebQuery) -> Result<WebAnswer, AskError> {
        self.inner
            .store
            .ask(query, Duration::from_millis(K_WEB_REPLY.get()))
    }

    /// One request through the application: the event goes out with a ticket, and the answer
    /// comes back by `Effect::WebReply` within `K_WEB_REPLY`.
    fn request(&self, event: impl FnOnce(Ticket) -> WebEvent) -> WebReply {
        self.request_within(Duration::from_millis(K_WEB_REPLY.get()), event)
    }

    /// One ask of the Card section through the application. The recovery code comes back only in the answer of `Begin(Encrypted)`, after
    /// the store thread has drawn the secret, which may wait behind a longer command of its own: that ask waits `CARD_DRAW_WAIT`.
    fn card_request(&self, ask: CardAsk) -> CardReply {
        let wait = match ask {
            CardAsk::Begin(CardFormat::Encrypted) | CardAsk::Adopt(_) => CARD_DRAW_WAIT,
            _ => Duration::from_millis(K_WEB_REPLY.get()),
        };
        let replies = &self.inner.replies;
        let (ticket, answer) = replies.register_card();
        let event = Event::Web(WebEvent::Card { ticket, ask });
        if self.inner.events.try_send(event).is_err() {
            log::warn!("web: the event channel is full, card ask refused");
            replies.forget_card(ticket);
            return CardReply::Refused(CardRefusal::Failed);
        }
        answer.recv_timeout(wait).unwrap_or_else(|_| {
            log::warn!("web: no card answer for {ticket:?} within {wait:?}");
            replies.forget_card(ticket);
            CardReply::Refused(CardRefusal::Failed)
        })
    }

    /// One request through the application with its own wait (an import's record may be a megabyte
    /// on the card).
    fn request_within(&self, wait: Duration, event: impl FnOnce(Ticket) -> WebEvent) -> WebReply {
        let replies = &self.inner.replies;
        let (ticket, answer) = replies.register();
        if self
            .inner
            .events
            .try_send(Event::Web(event(ticket)))
            .is_err()
        {
            log::warn!("web: the event channel is full, request refused");
            replies.forget(ticket);
            return WebReply::Failed;
        }
        answer.recv_timeout(wait).unwrap_or_else(|_| {
            log::warn!("web: no answer for {ticket:?} within {wait:?}");
            replies.forget(ticket);
            WebReply::Failed
        })
    }

    /// An answer recording's length is the card's to tell: it comes from the scan's file size.
    fn fill_answer_lengths(&self, waiting: &mut [WaitingQuestion]) {
        let ids: Vec<RecordingId> = waiting
            .iter()
            .filter_map(|q| q.answer.map(|answer| answer.id))
            .collect();
        if ids.is_empty() {
            return;
        }
        let Ok(WebAnswer::Metas(metas)) = self.ask(WebQuery::Metas(ids.into())) else {
            return;
        };
        for answer in waiting.iter_mut().filter_map(|q| q.answer.as_mut()) {
            if let Some(meta) = metas.iter().find(|m: &&Meta| m.id() == answer.id) {
                answer.length_secs = meta.length_secs();
            }
        }
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        lock(&self.inner.board)
    }

    /// The Improv reader's network joined: it is saved through the application like the page's
    /// save, so the application's list is the one the next web mode joins. Not
    /// `change`: that would start the page's setup-join bookkeeping for a join that is over.
    pub fn save_joined(&self, input: nota_core::settings::NetworkInput) -> bool {
        let change = SettingsChange::SaveNetwork(input);
        self.request(|ticket| WebEvent::Settings { ticket, change }) == WebReply::Saved
    }

    /// Saving a network on setup mode's page starts the join. The board follows it
    /// from before the request goes out: the radio's answer may come before the worker is back.
    fn begin_setup_join(&self, change: &SettingsChange) -> Option<Ssid> {
        let SettingsChange::SaveNetwork(input) = change else {
            return None;
        };
        let mut board = self.board();
        if !board.setup {
            return None;
        }
        let ssid = input.ssid().clone();
        board.join = SetupJoin::Joining(ssid.clone());
        Some(ssid)
    }
}

impl WebBackend for Web {
    fn list(&self, offset: usize, count: usize) -> Result<ListPage, BackendError> {
        let answers = self.answers();
        let scope = if answers.is_empty() {
            Scope::Every
        } else {
            Scope::Without(answers)
        };
        self.page(offset, count, scope)
    }

    fn open(&self, id: RecordingId) -> Result<RecordingBody, OpenError> {
        match self.ask(WebQuery::Open(id)) {
            Ok(WebAnswer::Open(Ok(reader))) => Ok(RecordingBody::new(
                reader.size(),
                reader.recorded_at(),
                Box::new(Source(reader)),
            )),
            Ok(WebAnswer::Open(Err(StoreOpenError::NotFound))) => Err(OpenError::NotFound),
            Ok(WebAnswer::Open(Err(StoreOpenError::Busy))) => Err(OpenError::Busy),
            Ok(WebAnswer::Open(Err(StoreOpenError::Io(e)))) => {
                log::warn!("web: recording {} not opened: {e}", id.number());
                Err(OpenError::Io)
            }
            Ok(_) | Err(_) => Err(OpenError::Busy),
        }
    }

    fn delete(&self, id: RecordingId) -> WebReply {
        self.request(|ticket| WebEvent::DeleteRequested { ticket, id })
    }

    fn status(&self) -> Status {
        let card = match self.ask(WebQuery::Status) {
            Ok(WebAnswer::Status(card, last)) => (card, last),
            Ok(_) | Err(_) => (None, LastTimes::default()),
        };
        let (card, last) = card;
        let board = self.board();
        Status {
            battery: board.battery,
            card: card.map(|c| CardSpace {
                free: c.free,
                total: c.total,
            }),
            recordings: card.map_or(0, |c| c.recordings),
            questions: self.read(|reader, _| questions::count(reader)).unwrap_or(0),
            clock: plausible_now(),
            network: board.network.clone(),
            addr: board.addr,
            host: board.host.clone(),
            firmware: FIRMWARE.to_string(),
            lock: board.lock,
            last,
        }
    }

    fn host(&self) -> Option<String> {
        self.board().host.clone()
    }

    fn settings(&self) -> SettingsView {
        let board = self.board();
        SettingsView {
            networks: board.networks.clone(),
            zone: board.zone,
            joined: match &board.network {
                NetworkMode::Home { ssid } => Some(ssid.clone()),
                NetworkMode::Hotspot { .. } => None,
            },
            setup: board.setup,
            ui: board.ui,
            volume: board.volume,
            zone_moved: 0,
        }
    }

    /// The settings menu's status lines: what the board holds, the application's two switches in
    /// one read, the password and the token count; no card read. A read that
    /// gets no answer in `K_WEB_REPLY` shows both switches off.
    fn settings_summary(&self) -> SettingsSummary {
        let (organise, outlet) = self
            .app_read(|app, _| (app.organise(), app.outlet().form.on))
            .unwrap_or((false, false));
        let password = self.inner.auth.password_set();
        let tokens = if password {
            self.inner.auth.tokens().len()
        } else {
            0
        };
        let board = self.board();
        SettingsSummary {
            volume: board.volume,
            sleep: board.ui.sleep,
            networks: board.networks.len(),
            zone: board.zone,
            key: board.tx.key,
            transcribe: board.tx.transcribe,
            organise,
            outlet,
            password,
            tokens,
        }
    }

    fn zone_moved(&self) -> u32 {
        self.read(|_, app| app.zone_moved()).unwrap_or(0)
    }

    fn zone_undo(&self) -> WebReply {
        self.request(|ticket| WebEvent::ZoneUndo { ticket })
    }

    /// The outlet's settings and status are the application's: it applies a saved change after the
    /// write and keeps the store's last word on the outbox. A read that gets no
    /// answer in `K_WEB_REPLY` shows the outlet off.
    fn outlet(&self) -> OutletView {
        self.app_read(|app, _| OutletView {
            settings: app.outlet().clone(),
            status: app.outlet_status(),
            waiting: app.outlet_waiting(),
            test: app.outlet_test(),
            changes: app.outlet_changes(),
        })
        .unwrap_or_else(OutletView::off)
    }

    fn outlet_clear(&self) -> WebReply {
        self.request(|ticket| WebEvent::OutletClear { ticket })
    }

    fn outlet_test(&self) -> WebReply {
        self.request(|ticket| WebEvent::OutletTest { ticket })
    }

    /// The application's view of the rows; a read that gets no answer in `K_WEB_REPLY` shows both as not connected.
    fn connections(&self) -> [ConnCard; 2] {
        self.app_read(|app, _| app.conn_cards())
            .unwrap_or(ConnCard::NONE)
    }

    fn conn_sync_now(&self) -> WebReply {
        self.request(|ticket| WebEvent::ConnSyncNow { ticket })
    }

    /// The rows with what only the page shows; a read that gets no answer in `K_WEB_REPLY` shows both as not connected.
    fn conn_rows(&self) -> [ConnRow; 2] {
        self.app_read(|app, _| {
            app.conn_cards().map(|card| {
                let settings = app.connection(card.slot);
                ConnRow {
                    card,
                    account: settings.map(|s| s.label.clone()).unwrap_or_default(),
                    remind: settings.is_some_and(|s| s.remind),
                    same_account: settings.is_some_and(|s| s.same_account),
                    first: app
                        .conn_first_asked(card.slot)
                        .map_or(FirstSync::Closed, FirstSync::Open),
                    picked: app.conn_picked(card.slot),
                }
            })
        })
        .unwrap_or_else(|| ConnCard::NONE.map(ConnRow::of_card))
    }

    fn conn_remind(&self, slot: Slot, on: bool) -> WebReply {
        self.request(|ticket| WebEvent::Conn {
            ticket,
            slot,
            ask: ConnAsk::Remind(on),
        })
    }

    fn conn_first(&self, slot: Slot, first: First) -> WebReply {
        self.request(|ticket| WebEvent::Conn {
            ticket,
            slot,
            ask: ConnAsk::First(first),
        })
    }

    /// The CalDAV set-up under way; a read that gets no answer in `K_WEB_REPLY` shows none.
    fn conn_setup(&self) -> Option<SetupView> {
        self.app_read(|app, _| app.conn_setup()).flatten()
    }

    /// A step of the set-up; the identity a new connection takes is drawn here (the hardware generator).
    fn conn_setup_ask(&self, slot: Slot, ask: SetupAsk) -> WebReply {
        let epoch = Epoch::drawn(sysinfo::random_u64());
        self.request(|ticket| WebEvent::ConnSetup {
            ticket,
            slot,
            ask: Box::new(ask),
            epoch,
        })
    }

    /// The client ids and the sign-in under way; a read that gets no answer in `K_WEB_REPLY` shows none.
    fn sign_panel(&self) -> SignPanel {
        self.app_read(|app, _| SignPanel {
            ids: app.client_ids().clone(),
            view: app.conn_sign(),
        })
        .unwrap_or_default()
    }

    /// **Connect**: the state and the verifier are made on the `app` thread from random bits drawn here (the hardware generator);
    /// the address to send the browser to is read back after the application's `Saved`.
    fn conn_connect(&self, connect: Connect, host: Option<&str>, own: &str) -> Option<String> {
        let seeds = Seeds::new(std::array::from_fn(|_| sysinfo::random_u64()));
        let (host, own) = (host.map(str::to_owned), own.to_owned());
        let reply = self.request(|ticket| WebEvent::ConnConnect {
            ticket,
            connect,
            host,
            own,
            seeds,
        });
        if reply != WebReply::Saved {
            return None;
        }
        self.app_read(|app, _| app.conn_authorize_url().map(str::to_owned))
            .flatten()
    }

    fn conn_finish(&self, state: &str, back: Back) -> WebReply {
        let state = nota_core::settings::Secret::new(state.to_owned());
        self.request(|ticket| WebEvent::ConnFinish {
            ticket,
            state,
            back,
        })
    }

    fn conn_disconnect(&self, slot: Slot) -> WebReply {
        self.request(|ticket| WebEvent::Conn {
            ticket,
            slot,
            ask: ConnAsk::Disconnect,
        })
    }

    /// The prices are the application's, applied after the write. A read that
    /// gets no answer in `K_WEB_REPLY` shows the reference prices.
    fn prices(&self) -> Prices {
        self.app_read(|app, _| *app.prices())
            .unwrap_or(Prices::REFERENCE)
    }

    /// The list is the application's, applied after the write. A read that
    /// gets no answer in `K_WEB_REPLY` shows an empty list.
    fn vocabulary(&self) -> Vocabulary {
        self.app_read(|app, _| app.vocab().clone())
            .unwrap_or_default()
    }

    fn vocab_edit(&self, edit: VocabEdit) -> WebReply {
        self.request(|ticket| WebEvent::Vocab { ticket, edit })
    }

    /// The device API's reads: the same pure functions as the page's, run on
    /// the `app` thread; `None` (a 503 on the wire) when the agenda is not in memory or the
    /// application does not answer within `K_WEB_REPLY`.
    /// A task or event command of the device API: planned as the pull's commands are on the `app`
    /// thread, applied through the edit queue as the page's edits are, answered with the item.
    fn api_write_item(&self, command: Command) -> ApiWrite {
        let (kind, op) = (command.item, command.op);
        let target = command.target.as_ref().and_then(|t| t.id);
        let planned = self.app_read(move |app, now| {
            let agenda = app.agenda()?;
            let env = Env {
                now,
                zone: app.zone_name(),
            };
            Some(plan_one(agenda, command, &env))
        });
        let edit = match planned.flatten() {
            None => return ApiWrite::Unavailable,
            Some(Ok(edit)) => edit,
            Some(Err(Outcome::Unchanged)) => {
                return self
                    .item_record(kind, target)
                    .map_or(ApiWrite::Unavailable, |now| ApiWrite::Done(Some(now)));
            }
            Some(Err(Outcome::Stale(found))) => {
                return self
                    .item_record(found.kind, Some(found.id))
                    .map_or(ApiWrite::Unavailable, ApiWrite::Stale);
            }
            Some(Err(Outcome::Refused(class))) => return ApiWrite::Refused(class),
        };
        let edit = Box::new(edit);
        let id = match self.request(|ticket| WebEvent::Edit { ticket, edit }) {
            WebReply::SavedAs(made) => Some(made),
            WebReply::Saved => target,
            WebReply::ChangedSince => {
                return self
                    .item_record(kind, target)
                    .map_or(ApiWrite::Unavailable, ApiWrite::Stale);
            }
            WebReply::AlreadyGone => return ApiWrite::Refused(RefusalClass::Unknown),
            WebReply::Invalid(_) => return ApiWrite::Refused(RefusalClass::Invalid),
            WebReply::Full => return ApiWrite::Refused(RefusalClass::Limit),
            _ => return ApiWrite::Unavailable,
        };
        if op == CommandOp::Delete {
            return ApiWrite::Done(None);
        }
        ApiWrite::Done(self.item_record(kind, id))
    }

    fn api_tasks(&self, query: &ApiTasks) -> Option<ApiPage<TaskRecord>> {
        let query = query.clone();
        self.read(move |reader, _| api::tasks(reader, &query))
    }

    fn api_events(&self, query: &ApiEvents) -> Option<ApiPage<EventRecord>> {
        let query = query.clone();
        self.read(move |reader, _| api::events(reader, &query))
    }

    fn api_questions(&self) -> Option<Vec<QuestionRecord>> {
        self.read(|reader, _| api::questions(reader))
    }

    fn api_projects(&self) -> Option<Vec<ProjectCard>> {
        self.read(|reader, _| projects::cards(reader))
    }

    fn api_tags(&self) -> Option<Vec<TagChip>> {
        self.read(|reader, _| projects::chips(reader))
    }

    /// The data file: the front is one read of the agenda on the `app` thread
    /// (the settings and the device's name are the application's), the memos' records come in
    /// batches the same way, a transcript from the `store` thread as the page's, and the usage
    /// from `STATS.JSN` through the `store` (never the UI thread). `None` = a 503.
    fn export(&self) -> Option<Export> {
        Export::open(self)
    }

    fn export_front(&self) -> Option<Vec<u8>> {
        self.read(|reader, app| {
            exporting::front(reader, app.export_device(), &app.export_settings()).ok()
        })
        .flatten()
    }

    fn export_records(&self, memos: &[(Meta, MemoState)]) -> Option<Vec<MemoRecord>> {
        let memos = memos.to_vec();
        self.read(move |reader, _| exporting::records(reader, &memos))
    }

    /// The upload probe's Wi-Fi power-save mode (the field log build only): set for one
    /// request and put back by the route.
    #[cfg(feature = "fieldlog")]
    fn probe_power_save(&self, mode: &str) -> Option<String> {
        use nota_platform::wifi::{power_save, set_power_save, PowerSave};
        let before = power_save()?;
        if let Some(mode) = PowerSave::from_name(mode) {
            if let Err(e) = set_power_save(mode) {
                log::warn!("probe: power save not set: {e}");
            }
        }
        Some(before.name().to_owned())
    }

    fn export_usage(&self) -> Option<Months> {
        match self.ask(WebQuery::Stats) {
            Ok(WebAnswer::Stats(months)) => months,
            Ok(_) | Err(_) => None,
        }
    }

    /// When each task was made and done, for the statistics: one pass over the
    /// agenda on the `app` thread.
    fn stats_tasks(&self) -> Option<Vec<TaskDate>> {
        self.read(|reader, _| stats::task_dates(reader))
    }

    /// **Send existing data**: the counts are the application's, made by the rule
    /// that makes the lines; a read that gets no answer in `K_WEB_REPLY` shows the outlet off.
    fn outlet_existing(&self) -> ExistingView {
        self.app_read(|app, _| app.outlet_existing())
            .unwrap_or(ExistingView::OFF)
    }

    fn outlet_send_existing(&self, lines: u32, audio: bool) -> WebReply {
        self.request(|ticket| WebEvent::OutletExisting {
            ticket,
            lines,
            audio,
        })
    }

    /// **Undo** of a change n8n made: a page edit in the application's edit queue.
    fn outlet_undo(&self, n: u32, anyway: bool) -> WebReply {
        self.request(|ticket| WebEvent::OutletUndo { ticket, n, anyway })
    }

    /// **Import data**: the checked file is planned on the `app` thread, the
    /// plan comes back owned and is kept for `K_IMP_HOLD`. A read cannot ask for the agenda
    /// itself: the executor does (`page_read`), so the read is asked again until the agenda is
    /// in memory or `K_WEB_IO_TIMEOUT` has passed (the page's socket waits that long).
    fn import_preview(&self, file: Checked) -> Result<Kept, PreviewError> {
        let file = Arc::new(file);
        let began = Instant::now();
        loop {
            let asked = Arc::clone(&file);
            match self.app_read_within(IMPORT_PLAN_WAIT, move |app, _| app.import_plan(&asked)) {
                Some(Some(Ok(plan))) => {
                    log::info!(
                        "web: import planned after {} ms",
                        began.elapsed().as_millis()
                    );
                    return Ok(self.inner.import.keep(Arc::new(plan)));
                }
                Some(Some(Err(refused))) => return Err(PreviewError::Refused(refused)),
                Some(None) | None => {}
            }
            if began.elapsed() >= Duration::from_millis(K_WEB_IO_TIMEOUT.get()) {
                return Err(PreviewError::Busy);
            }
            thread::sleep(Duration::from_millis(IMPORT_RETRY_MS));
        }
    }

    fn import_kept(&self) -> Option<Kept> {
        self.inner.import.current()
    }

    /// The kept plan goes to the application as one event; its record may be a megabyte and a pass
    /// over it takes seconds on the board, so the answer is waited for as long as the plan was.
    fn import_apply(&self, number: u32, settings: bool) -> WebReply {
        let Some(kept) = self.inner.import.named(number) else {
            return WebReply::ChangedSince;
        };
        let plan = KeptPlan(Arc::clone(&kept.plan));
        let reply = self.request_within(IMPORT_PLAN_WAIT, |ticket| WebEvent::Import {
            ticket,
            plan,
            settings,
        });
        if matches!(reply, WebReply::Saved | WebReply::ChangedSince) {
            self.inner.import.release(number);
        }
        reply
    }

    fn change(&self, change: SettingsChange) -> WebReply {
        let joining = self.begin_setup_join(&change);
        let marks_done = change == SettingsChange::SetupDone;
        let reply = self.request(|ticket| WebEvent::Settings { ticket, change });
        if marks_done && reply == WebReply::Saved {
            self.board().setup_done = true;
        }
        if let (Some(ssid), false) = (joining, reply == WebReply::Saved) {
            self.board().abandon_join(&ssid);
        }
        reply
    }

    fn set_clock(&self, utc: UnixSecs) -> WebReply {
        self.request(|ticket| WebEvent::SetClock { ticket, utc })
    }

    fn transcript(&self, id: RecordingId) -> Result<MemoTx, OpenError> {
        match self.ask(WebQuery::Exists(id)) {
            Ok(WebAnswer::Exists(true)) => {}
            Ok(WebAnswer::Exists(false)) => return Err(OpenError::NotFound),
            Ok(_) | Err(_) => return Err(OpenError::Busy),
        }
        let state = self.memo_state(id);
        let transcript = if state == MemoState::Done {
            match self.ask(WebQuery::Transcript(id)) {
                Ok(WebAnswer::Transcript(Some(read))) => Some(Transcript {
                    text: read.text,
                    at: read.at,
                    model: read.model,
                }),
                Ok(_) | Err(_) => None,
            }
        } else {
            None
        };
        // the class of the last failed try, read from the application
        let retry = (state == MemoState::Queued)
            .then(|| self.app_read(move |app, _| app.tx_retry_class(id)))
            .flatten()
            .flatten();
        Ok(MemoTx {
            state,
            transcript,
            retry,
        })
    }

    /// The API's list: the states from the board's copy, no preview read per memo.
    fn memo_states(&self, ids: &[RecordingId]) -> Vec<MemoState> {
        ids.iter().map(|&id| self.memo_state(id)).collect()
    }

    fn row_marks(&self, ids: &[RecordingId]) -> Vec<RowMark> {
        ids.iter()
            .map(|&id| {
                let state = self.memo_state(id);
                let first_words = (state == MemoState::Done)
                    .then(|| match self.ask(WebQuery::Preview(id)) {
                        Ok(WebAnswer::Preview(text)) => text,
                        Ok(_) | Err(_) => None,
                    })
                    .flatten();
                RowMark { state, first_words }
            })
            .collect()
    }

    fn tx_status(&self) -> TxStatus {
        let recordings = match self.ask(WebQuery::Status) {
            Ok(WebAnswer::Status(Some(card), _)) => card.recordings,
            Ok(_) | Err(_) => 0,
        };
        let board = self.board();
        let view = &board.tx;
        let counts = view.counts;
        let marked =
            counts.queued + counts.working + counts.done + counts.no_speech + counts.failed;
        TxStatus {
            on: view.transcribe,
            key: view.key,
            problem: match view.key {
                KeyState::Rejected => Some(Problem::KeyRejected),
                KeyState::NoCredit => Some(Problem::NoCredit),
                KeyState::NotSet | KeyState::Set => None,
            },
            not_queued: u32::try_from(recordings)
                .unwrap_or(u32::MAX)
                .saturating_sub(marked),
            counts,
            last_done: view.last_done,
            last_failure: view.last_failure,
            skipped: view.last_skip,
            sending: view.sending,
        }
    }

    fn process_again(&self, id: RecordingId) -> WebReply {
        self.request(|ticket| WebEvent::ProcessAgain { ticket, id })
    }

    fn transcribe_all(&self, count: u32) -> WebReply {
        self.request(|ticket| WebEvent::TranscribeAll { ticket, count })
    }

    fn retry(&self) -> WebReply {
        self.request(|ticket| WebEvent::Retry { ticket })
    }

    /// The flag is set before the request goes out: the service's answer may come before the
    /// worker is back.
    fn check_key(&self) -> WebReply {
        self.board().key_check = KeyCheck::Checking;
        let reply = self.request(|ticket| WebEvent::CheckKey { ticket });
        if reply != WebReply::Saved {
            self.board().key_check = KeyCheck::Idle;
        }
        reply
    }

    fn key_check(&self) -> KeyCheck {
        self.board().key_check
    }

    fn reset(&self, scope: ResetScope) -> WebReply {
        self.request(|ticket| WebEvent::Reset { ticket, scope })
    }

    fn crash_blob(&self) -> Option<Vec<u8>> {
        self.board().crash_blob.clone()
    }

    fn core_dump_kept(&self) -> bool {
        self.board().core_dump
    }

    /// The update section: the application's `Flow` and release list, read on the `app` thread (a page load asks no
    /// request of the network). `None` while it did not answer in `K_WEB_REPLY`: the section then says the device takes no updates.
    fn update_view(&self) -> Option<nota_web::backend::UpdateView> {
        self.app_read(|app, _| {
            let parts = app.update_parts()?;
            Some(nota_web::backend::UpdateView::of(
                parts.flow,
                parts.running.clone(),
                parts.updater,
                parts.previous.cloned(),
                parts.releases.to_vec(),
            ))
        })
        .flatten()
    }

    /// The chip's state and the trusted keys the application holds (the signing keys card); `None` while it did not answer.
    fn about(&self) -> Option<nota_core::about::AboutFacts> {
        self.app_read(|app, _| app.about_facts().cloned()).flatten()
    }

    /// **Check now**: the application joins for the look alone, or the session that holds the radio looks at its end; `Failed` on the
    /// hotspot.
    fn update_check_now(&self) -> WebReply {
        self.request(|ticket| WebEvent::UpdateCheck { ticket })
    }

    fn update_set_channel(&self, channel: nota_core::params::UpdateChannel) -> WebReply {
        self.request(|ticket| WebEvent::UpdateChannel { ticket, channel })
    }

    /// The conditions the application can judge now (battery, recording, the second slot, the network, a lock, a run under way); the
    /// card's room and the release's manifest are the install thread's, so a refusal for them reaches the device's toast, not the page.
    fn update_pick(
        &self,
        start: &nota_web::backend::UpdateStart,
    ) -> nota_web::backend::UpdateAnswer {
        let pick = pick_of(start);
        self.app_read(move |app, _| app.install_check(&pick).map(drop).map_err(cannot_of))
            .unwrap_or(Err(nota_web::backend::UpdateCannot::Unavailable))
    }

    fn update_start(
        &self,
        start: &nota_web::backend::UpdateStart,
    ) -> nota_web::backend::UpdateAnswer {
        self.update_pick(start)?;
        let pick = pick_of(start);
        match self.request(|ticket| WebEvent::UpdateStart { ticket, pick }) {
            WebReply::Saved => Ok(()),
            _ => Err(nota_web::backend::UpdateCannot::Busy),
        }
    }

    fn card_view(&self) -> Option<nota_web::backend::CardView> {
        self.app_read(|app, _| nota_web::backend::CardView {
            encrypted: app.card_encrypted(),
            working: app.card_formatting(),
            unreadable: app.card_unreadable(),
        })
    }

    fn card_ask(&self, ask: CardAsk) -> CardReply {
        self.card_request(ask)
    }

    fn password_set(&self) -> bool {
        self.inner.auth.password_set()
    }

    fn setup_done(&self) -> bool {
        self.board().setup_done
    }

    fn check_password(&self, password: &str) -> bool {
        self.inner.auth.check_password(password)
    }

    fn set_password(&self, password: &str) -> Result<(), AuthError> {
        self.with_writes(|w| self.inner.auth.set_password(password, K_AUTH_ITER, w))
    }

    fn remove_password(&self) -> Result<(), AuthError> {
        self.with_writes(|w| self.inner.auth.remove_password(w))
    }

    fn api_tokens(&self) -> Vec<ApiToken> {
        self.inner.auth.tokens()
    }

    fn add_token(&self, name: &str) -> Result<String, AuthError> {
        let now = stamp_now();
        self.with_writes(|w| self.inner.auth.add_token(name, now, w))
    }

    fn revoke_token(&self, name: &str) -> Result<(), AuthError> {
        self.with_writes(|w| self.inner.auth.revoke_token(name, w))
    }

    fn check_token(&self, text: &str) -> bool {
        self.inner.auth.check_token(text, stamp_now())
    }

    fn token_scope(&self, text: &str) -> Option<TokenScope> {
        self.inner.auth.token_scope(text, stamp_now())
    }

    fn add_token_scoped(&self, name: &str, scope: TokenScope) -> Result<String, AuthError> {
        let now = stamp_now();
        self.with_writes(|w| self.inner.auth.add_token_scoped(name, now, scope, w))
    }

    fn password_unreadable(&self) -> bool {
        self.inner.auth.unreadable()
    }

    fn open_session(&self, now: Millis) -> Option<String> {
        let mut random = sysinfo::random_u64;
        Some(self.inner.auth.open_session(&mut random, now))
    }

    fn session_open(&self, cookie: &str) -> bool {
        self.inner.auth.session_open(cookie)
    }

    fn close_session(&self, cookie: &str) {
        self.inner.auth.close_session(cookie);
    }

    fn join_progress(&self) -> JoinProgress {
        let board = self.board();
        match &board.join {
            SetupJoin::Idle => JoinProgress::Idle,
            SetupJoin::Joining(ssid) => JoinProgress::Joining { ssid: ssid.clone() },
            SetupJoin::Joined => JoinProgress::Joined {
                addr: board.addr,
                host: board.host.clone().unwrap_or_else(|| P_HOSTNAME.to_string()),
            },
            SetupJoin::Failed(ssid, error) => JoinProgress::Failed {
                ssid: ssid.clone(),
                error: *error,
            },
        }
    }
    // --- Feature 005: reads are jobs on the `app` thread, changes are events ---

    fn list_filtered(
        &self,
        filter: &MemoFilter,
        offset: usize,
        count: usize,
    ) -> Result<ListPage, BackendError> {
        if filter.is_empty() {
            return self.list(offset, count);
        }
        let filter = filter.clone();
        let ids = self
            .read(move |reader, _| memos::matching(reader, &filter))
            .ok_or(BackendError::Unavailable)?;
        self.page(offset, count, Scope::Only(ids.into()))
    }

    fn row_orgs(&self, ids: &[RecordingId]) -> Vec<RowOrg> {
        let wanted = ids.to_vec();
        self.read(move |reader, _| memos::rows(reader, &wanted))
            .unwrap_or_else(|| ids.iter().map(|_| RowOrg::not_organised()).collect())
    }

    fn memo_result(&self, id: RecordingId) -> Result<MemoOrg, OpenError> {
        match self.ask(WebQuery::Exists(id)) {
            Ok(WebAnswer::Exists(true)) => {}
            Ok(WebAnswer::Exists(false)) => return Err(OpenError::NotFound),
            Ok(_) | Err(_) => return Err(OpenError::Busy),
        }
        match self.read(move |reader, _| memos::memo(reader, id)) {
            Some(Some(mut org)) => {
                if org.state == OrgState::Queued {
                    org.retry = self
                        .app_read(move |app, _| app.org_retry_class(id))
                        .flatten();
                }
                Ok(org)
            }
            Some(None) => Err(OpenError::NotFound),
            None => Err(OpenError::Busy),
        }
    }

    fn org_status(&self) -> OrgStatus {
        self.app_read(|app, _| {
            let problem = match app.tx_status().key {
                KeyState::Rejected => Some(Problem::KeyRejected),
                KeyState::NoCredit => Some(Problem::NoCredit),
                KeyState::NotSet | KeyState::Set => None,
            };
            let input = OrgInputs {
                on: app.organise(),
                waiting: app.organise_waiting(),
                problem,
                failure: app.org_last_failure(),
            };
            match app.agenda() {
                Some(agenda) => {
                    let answers = app.answer_recordings();
                    let reader = DeviceRead {
                        agenda,
                        org: app.org(),
                        rule: app.tz_rule(),
                        now: plausible_now(),
                        answers: &answers,
                        remind: app.remind(),
                    };
                    memos::status(&reader, input)
                }
                None => OrgStatus {
                    on: input.on,
                    not_organised: input.waiting,
                    counts: app.org().counts(),
                    last_failure: memos::last_failure(input.failure, input.problem),
                    ..OrgStatus::off()
                },
            }
        })
        .unwrap_or_else(OrgStatus::off)
    }

    fn organise_all(&self, count: u32) -> WebReply {
        self.request(|ticket| WebEvent::OrganiseAll { ticket, count })
    }

    fn undo(&self, change: ChangeId, anyway: bool) -> WebReply {
        self.request(|ticket| WebEvent::Undo {
            ticket,
            change,
            anyway,
        })
    }

    // Every page edit, a series too (`new_series`, `change_series`: the trait's defaults call
    // this), is one ticketed event whose answer is the card's.
    fn edit(&self, edit: Edit) -> EditOutcome {
        let edit = Box::new(edit);
        EditOutcome::of(self.request(|ticket| WebEvent::Edit { ticket, edit }))
    }

    fn tasks(&self, filter: &TaskFilter, offset: usize, count: usize) -> TaskPage {
        let filter = filter.clone();
        self.read(move |reader, _| tasks::page(reader, &filter, offset, count))
            .unwrap_or_else(|| TaskPage::empty(offset))
    }

    fn task(&self, id: TaskId) -> Option<TaskDetail> {
        self.read(move |reader, _| tasks::detail(reader, id))
            .flatten()
    }

    fn task_choices(&self) -> TaskChoices {
        self.read(|reader, _| tasks::choices(reader))
            .unwrap_or_default()
    }

    fn week(&self, week: IsoWeek) -> Result<WeekView, BackendError> {
        self.read(move |reader, _| WeekView::build(reader.agenda, week, K_WEB_ROWS))
            .ok_or(BackendError::Unavailable)
    }

    fn month(&self, month: YearMonth) -> Result<MonthView, BackendError> {
        self.read(move |reader, _| MonthView::build(reader.agenda, month, K_WEB_ROWS))
            .ok_or(BackendError::Unavailable)
    }

    fn calendar_events(
        &self,
        from: CivilDate,
        to: CivilDate,
    ) -> Result<Vec<EventDetail>, BackendError> {
        self.read(move |reader, _| EventDetail::in_range(reader.agenda, from, to))
            .ok_or(BackendError::Unavailable)
    }

    fn event(&self, id: EventId) -> Result<Option<EventDetail>, BackendError> {
        self.read(move |reader, _| {
            reader
                .agenda
                .event(id)
                .map(|event| EventDetail::of(reader.agenda, event))
        })
        .ok_or(BackendError::Unavailable)
    }

    fn projects(&self) -> Vec<ProjectCard> {
        self.read(|reader, _| projects::cards(reader))
            .unwrap_or_default()
    }

    fn project(&self, id: ProjectId) -> Option<ProjectCard> {
        self.read(move |reader, _| projects::project(reader, id))
            .flatten()
    }

    fn edit_project(&self, edit: ProjectEdit) -> EditOutcome {
        self.edit(Edit::Project(edit))
    }

    fn tags(&self) -> Vec<TagChip> {
        self.read(|reader, _| projects::chips(reader))
            .unwrap_or_default()
    }

    fn tag(&self, name: &str) -> Option<TagChip> {
        let name = name.to_string();
        self.read(move |reader, _| projects::tag(reader, &name))
            .flatten()
    }

    fn edit_tag(&self, edit: TagEdit) -> EditOutcome {
        self.edit(Edit::Tag(edit))
    }

    fn questions(&self) -> Vec<WaitingQuestion> {
        let mut waiting = self
            .read(|reader, _| questions::all(reader))
            .unwrap_or_default();
        self.fill_answer_lengths(&mut waiting);
        waiting
    }

    fn question(&self, id: QuestionId) -> Option<WaitingQuestion> {
        let mut waiting: Vec<WaitingQuestion> = self
            .read(move |reader, _| questions::one(reader, id))
            .flatten()
            .into_iter()
            .collect();
        self.fill_answer_lengths(&mut waiting);
        waiting.pop()
    }

    fn drop_question(&self, id: QuestionId) -> WebReply {
        self.request(|ticket| WebEvent::DropQuestion {
            ticket,
            question: id,
        })
    }

    fn yes_question(&self, id: QuestionId) -> WebReply {
        self.request(|ticket| WebEvent::Yes {
            ticket,
            question: id,
        })
    }

    fn pick_question(&self, id: QuestionId, n: u8) -> WebReply {
        self.request(|ticket| WebEvent::QuestionPick {
            ticket,
            question: id,
            n,
        })
    }
}

/// A registered reader as the routes read it; a revoked one ends the transfer.
struct Source(Reader<File>);

impl ReadAt for Source {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_at(offset, buf).map_err(io::Error::from)
    }
}

/// The running server: an acceptor and `K_WEB_WORKERS` workers on core 0 with their stacks in
/// PSRAM; a transfer allocates its buffer in internal RAM when it starts and frees it when
/// it ends. Created when the radio is up, stopped before it goes down.
pub struct Server {
    handle: nota_web::server::ServerHandle,
    pool: Arc<ChunkPool<InternalBuffer>>,
    tasks_before: u32,
    heap_before: usize,
}

impl Server {
    pub fn start(web: &Web) -> io::Result<Server> {
        let tasks_before = sysinfo::task_count();
        let heap_before = sysinfo::memory().internal_free;
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
        let pool = ChunkPool::new(K_WEB_WORKERS, || {
            InternalBuffer::new(K_WEB_CHUNK.get() as usize).ok()
        });
        let chunks = pool.chunks();
        let service = Service::new(
            Arc::new(web.clone()),
            Arc::clone(&lock(&web.inner.activity)),
        )
        .with_chunks(move || chunks());
        let handle = serve(listener, service, spawn)?;
        log::info!(
            "web: server up on port {PORT}, tasks {tasks_before} -> {}, internal heap {} B -> {} B free",
            sysinfo::task_count(),
            heap_before,
            sysinfo::memory().internal_free
        );
        #[cfg(feature = "fieldlog")]
        field::web(true);
        Ok(Server {
            handle,
            pool,
            tasks_before,
            heap_before,
        })
    }

    /// Ends the connections, joins every thread and frees the buffers.
    pub fn stop(self) {
        let started = Instant::now();
        let Server {
            handle,
            pool,
            tasks_before,
            heap_before,
        } = self;
        let outcome = handle.stop();
        let counts = pool.counts();
        drop(pool);
        #[cfg(feature = "fieldlog")]
        field::web(false);
        log::info!(
            "web: server stopped in {} ms ({outcome:?}), transfer buffers peak {} failed {} left {}, tasks {} (before the start {tasks_before}), internal heap {} B free (before the start {heap_before})",
            started.elapsed().as_millis(),
            counts.peak,
            counts.failed,
            counts.in_use,
            sysinfo::task_count(),
            sysinfo::memory().internal_free
        );
    }
}

#[cfg(not(feature = "fieldlog"))]
fn serve<S>(
    listener: TcpListener,
    service: Service,
    spawn: S,
) -> io::Result<nota_web::server::ServerHandle>
where
    S: FnMut(Role, Job) -> io::Result<JoinHandle<()>>,
{
    nota_web::start(listener, service, spawn)
}

/// The field log's heap step at every page connection with the count of open ones.
/// The server answers one request per connection, so a connection is a request in a worker.
#[cfg(feature = "fieldlog")]
fn serve<S>(
    listener: TcpListener,
    service: Service,
    spawn: S,
) -> io::Result<nota_web::server::ServerHandle>
where
    S: FnMut(Role, Job) -> io::Result<JoinHandle<()>>,
{
    use std::sync::atomic::{AtomicU8, Ordering};
    let open = AtomicU8::new(0);
    nota_web::server::serve(
        listener,
        move |head, connection| {
            let now = open.fetch_add(1, Ordering::Relaxed).saturating_add(1);
            nota_platform::fieldlog::heap_step(nota_core::fieldlog::HeapAt::Conn, Some(now));
            let outcome = if nota_web::is_upload(head) {
                field::upload(head, connection, now, |c| service.handle(head, c))
            } else {
                service.handle(head, connection)
            };
            open.fetch_sub(1, Ordering::Relaxed);
            outcome
        },
        spawn,
    )
}

/// The field log's taps of the server.
#[cfg(feature = "fieldlog")]
mod field {
    use std::io;
    use std::time::Instant;

    use nota_core::fieldlog::{HeapAt, Live, Record};
    use nota_platform::{fieldlog, wifi};
    use nota_web::{Connection, Head};

    /// The waits of an upload that get a line of their own.
    const SLOW_LINES: u8 = 8;

    /// The data file's upload: the heap at its start and end, and one `k=upload` line
    /// with the bytes read, the length promised and the milliseconds from the head to the answer.
    /// It adds the reads of the socket and their waits, the power-save mode and the signal,
    /// and a `k=upload_wait` line with a heap step for each of the first eight waits of a second
    /// or more (the bytes read before it tell where in the file the browser stopped).
    pub fn upload(
        head: &Head<'_>,
        connection: &mut Connection<'_>,
        open: u8,
        handle: impl FnOnce(&mut Connection<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut slow_lines = 0u8;
        connection.on_slow_wait(move |slow| {
            if slow_lines >= SLOW_LINES {
                return;
            }
            slow_lines += 1;
            let word = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
            fieldlog::record(Record::UploadWait {
                at: word(slow.at),
                ms: word(slow.ms),
                up_ms: fieldlog::up_ms(),
            });
            fieldlog::heap_step(HeapAt::UploadWait, None);
        });
        fieldlog::heap_step(HeapAt::UploadBegin, Some(open));
        let began = Instant::now();
        let outcome = handle(connection);
        let word = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
        let (reads, wait_ms) = connection.reads();
        fieldlog::record(Record::Upload {
            bytes: word(connection.bytes_read()),
            of: head
                .header("content-length")
                .and_then(|v| v.parse().ok())
                .map_or(0, word),
            ms: word(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX)),
            gap_ms: word(connection.longest_wait_ms()),
            reads,
            wait_ms: word(wait_ms),
            ps: wifi::power_save().map_or("n/a", wifi::PowerSave::name),
            rssi: wifi::station_rssi(),
            class: if outcome.is_ok() { "ok" } else { "io" },
            up_ms: fieldlog::up_ms(),
        });
        fieldlog::heap_step(HeapAt::UploadEnd, Some(open));
        outcome
    }

    /// Web mode's server came up or went down: the heap at that point, and the live flag.
    pub fn web(up: bool) {
        fieldlog::live(Live::Web, up);
        fieldlog::heap_step(
            if up {
                HeapAt::WebOpen
            } else {
                HeapAt::WebClose
            },
            None,
        );
    }
}

/// The captive portal's name server: one thread, only while the hotspot is open.
/// Created after the hotspot is up, stopped before it goes down.
pub struct Dns {
    handle: DnsHandle,
    tasks_before: u32,
    heap_before: usize,
}

impl Dns {
    pub fn start() -> io::Result<Dns> {
        let tasks_before = sysinfo::task_count();
        let heap_before = sysinfo::memory().internal_free;
        let socket = UdpSocket::bind((K_AP_ADDR, dns::PORT))?;
        let handle = dns::serve(socket, K_AP_ADDR, |job| {
            spawn_on_core0(
                c"web-dns",
                Box::new(move || {
                    job();
                    log::info!(
                        "dns: thread ends, stack never below {} B free of {STACK_SIZE}",
                        sysinfo::current_task().stack_min_free
                    );
                }),
            )
        })?;
        log::info!(
            "dns: name server up on port {}, tasks {tasks_before} -> {}, internal heap {heap_before} B -> {} B free",
            dns::PORT,
            sysinfo::task_count(),
            sysinfo::memory().internal_free
        );
        Ok(Dns {
            handle,
            tasks_before,
            heap_before,
        })
    }

    pub fn stop(self) {
        let started = Instant::now();
        let Dns {
            handle,
            tasks_before,
            heap_before,
        } = self;
        let outcome = handle.stop();
        log::info!(
            "dns: name server stopped in {} ms ({outcome:?}), tasks {} (before the start {tasks_before}), internal heap {} B free (before the start {heap_before})",
            started.elapsed().as_millis(),
            sysinfo::task_count(),
            sysinfo::memory().internal_free
        );
    }
}

fn spawn(role: Role, job: Job) -> io::Result<JoinHandle<()>> {
    spawn_on_core0(role.thread_name(), job)
}

/// A server thread on core 0 with its stack in PSRAM; the spawn configuration applies to every
/// later spawn, so it is restored in any case.
fn spawn_on_core0(name: &'static CStr, job: Job) -> io::Result<JoinHandle<()>> {
    // The field log reads the thread's own stack margin when its job is over.
    #[cfg(feature = "fieldlog")]
    let job: Job = {
        let kind = if name == c"web-dns" {
            nota_core::fieldlog::Thread::Dns
        } else {
            nota_core::fieldlog::Thread::Web
        };
        Box::new(move || {
            job();
            nota_platform::fieldlog::own_stack(kind);
        })
    };
    ThreadSpawnConfiguration {
        name: Some(name),
        stack_size: STACK_SIZE,
        priority: WORKER_PRIORITY,
        pin_to_core: Some(Core::Core0),
        stack_alloc_caps: MallocCap::Spiram | MallocCap::Cap8bit,
        ..Default::default()
    }
    .set()
    .map_err(io::Error::other)?;
    let spawned = thread::Builder::new()
        .name(name.to_string_lossy().into_owned())
        .stack_size(STACK_SIZE)
        .spawn(job);
    let restored = ThreadSpawnConfiguration::default().set();
    let thread = spawned?;
    restored.map_err(io::Error::other)?;
    Ok(thread)
}

/// The system time, unless the clock is not set.
/// The clock as the tokens keep it: UTC seconds, 0 while the clock is not set.
fn stamp_now() -> u32 {
    plausible_now().map_or(0, UnixSecs::to_stamp)
}

fn plausible_now() -> Option<UnixSecs> {
    Some(UnixSecs::new(clock::system_secs())).filter(|&t| is_plausible_time(t))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The page's pick as the application's.
fn pick_of(start: &nota_web::backend::UpdateStart) -> nota_core::update::job::Pick {
    use nota_core::update::job::Pick;
    use nota_web::backend::UpdateStart;
    match start {
        UpdateStart::Release(version) => Pick::Release(version.clone()),
        UpdateStart::Previous => Pick::Previous,
        UpdateStart::Card => Pick::Card,
    }
}

/// Why the application would not start, in the page's terms.
fn cannot_of(block: nota_core::app::InstallBlock) -> nota_web::backend::UpdateCannot {
    use nota_core::app::InstallBlock;
    use nota_web::backend::UpdateCannot;
    match block {
        InstallBlock::Missing(missing) => UpdateCannot::Missing(missing),
        InstallBlock::NoNetwork => UpdateCannot::NoNetwork,
        InstallBlock::Busy => UpdateCannot::Busy,
        InstallBlock::Unavailable => UpdateCannot::Unavailable,
    }
}
