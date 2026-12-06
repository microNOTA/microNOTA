// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `tx` thread: the connection to the service, one request
//! at a time.
//!
//! The thread exists only while a session needs it: the executor starts it with the key for the
//! session's `Begin` (or for the page's key check) and it ends after `End`. It owns the
//! [`Service`] (the TLS connection that successive parts and memos share), one `K_TX_CHUNK`
//! buffer from internal RAM, and nothing of the card: a part is read through the `store`
//! thread's reader registry (`WebQuery::Open`, 8 KiB `read_at` calls), so a capture's
//! checkpoints always go first. A reader lives for one request, never between two, so the
//! transcript write that follows an answer finds its file slot free (FatFs
//! `max_files`). The spelling hints of `TxCmd::Hints` (product, vocabulary and project names) are kept for the session
//! and go into every upload as `keywords[]`; they are the user's words and are never logged.
//!
//! `Upload{id, part}` names a part by index; the thread knows the cuts: before the first part of
//! a memo it searches the quiet frames around every `K_TX_PART` multiple and keeps
//! the parts for the memo's remaining requests. A cancel (a delete, the awake limit) is a number
//! in memory the progress callback and the card reads look at, so a request in flight stops at
//! its next piece; the answer is `Cancelled`. Progress goes out as `Event::Tx(Progress)` once per
//! `K_TX_PROGRESS_STEP` percent of the memo's bytes. Nothing here logs a key, a header, a URL or
//! the text of a transcript.
//!
//! The outlet's requests ride on the same thread:
//! `Order::Close` drops both connections and is always answered with `Closed`;
//! `Order::Request`/`Audio` send one request over `platform::outlet::Outlet` (its own
//! `https::Client`, made at the first one) and answer one `Reply`. The URL and the token come
//! with the order, read from the settings when the request starts, and are never logged. At most
//! one of the two services holds a TLS connection: each request closes the other's first.
//! An `End` raises a flag the upload of a request in flight looks at, so it stops
//! at its next piece; a request already waiting for its answer ends within `P_OUT_TIMEOUT`.
//! `TxCmd::Hold` (a capture started in web mode) counts up `holds`; each request keeps
//! the count it was ordered under, stops at its next piece when the count has moved and then says
//! nothing, and a request that finishes after the count moved has its answer dropped, so a held
//! request's answer is never taken for the answer of the one made after it.
//!
//! A connector's order (`TxCmd::Conn`) runs one conversation at a time over the connector's own TLS client
//! (`conn.rs`: the core's driver, the row's settings and secret read by the executor with the order). Like the outlet's, it
//! closes the other services' connections first and is dropped silently when a capture holds web mode (`TxCmd::Hold`).
//! An order that cannot be run (no thread, no settings for the row) is answered `not_run`: a try to run again, so a session
//! never waits for it.
//!
//! An audio request opens the recording's reader through the same registry as an
//! upload, reads the file in `K_TX_CHUNK` pieces into the multipart body (`Outlet::send_audio`)
//! and drops the reader when the request is over; the file is never in memory.

mod conn;

use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use nota_core::app::TxEvent;
use nota_core::connect::phase::ConnOrder;
use nota_core::outlet::answer::{classify_failure, Transport};
use nota_core::outlet::phase::{AudioRequest, Reply, Request as OutletRequest, Sent};
use nota_core::params::{K_TX_CHUNK, K_TX_FORMAT, K_WEB_REPLY, P_TX_MODEL};
use nota_core::recording::{RecordingId, WAV_HEADER_LEN};
use nota_core::settings::Secret;
use nota_core::transcribe::answer::{KeyOutcome, NetKind, Outcome, Transient};
use nota_core::transcribe::request::{
    memo_percent, progress_due, Boundary, PartRange, PartSource, QuietFinder, Request, SourceFailed,
};
use nota_core::transcribe::session::{Hints, TxCmd};
use nota_core::transcribe::state::Reason;
use nota_core::usage::Usage;
use nota_core::Event;
use nota_platform::https::{Client, Control, Error, Kind, Trust};
use nota_platform::memory::InternalBuffer;
use nota_platform::openai::{OpenAi, Service};
use nota_platform::outlet::{Outlet, Target};
use nota_platform::sysinfo;
use nota_storage::{OpenError, ReadError, Reader};

use crate::store::{StoreHandle, WebAnswer, WebQuery};

use conn::Conn;
pub use conn::ConnTarget;
pub(crate) use conn::Link;

const THREAD_NAME: &std::ffi::CStr = c"tx";
/// The web workers' priority: below `store` (5), `app` (6), `net` (7) and `stream` (8), so the
/// recorder always wins the CPU. Core 1, next to `audio`: on core 0 the upload starved
/// `ui` (Recording frames 87 ms median during an upload, 30 ms on core 1,
/// 8 ms without one).
const THREAD_PRIORITY: u8 = 4;
/// Measured: 5.2 KB used, the handshake with the real chain 4.2 KB; the stack is in
/// PSRAM, like the web workers'.
const THREAD_STACK: usize = 12 * 1024;

/// What the executor tells the thread.
enum Order {
    Upload {
        id: RecordingId,
        part: u32,
    },
    /// The cancel flag of `id` is set; answer `Cancelled` unless the request in flight has.
    Cancel(RecordingId),
    /// The free key check. `linger`: nothing else holds the thread, so it ends after the check
    /// unless an order is waiting (and stays silent then, no `Ended`).
    CheckKey {
        linger: bool,
    },
    /// A session takes over a thread that was started for a key check.
    Adopt,
    /// The project names for the `keywords[]` of the uploads that follow.
    Hints(Vec<String>),
    /// Drops both services' connections; always answered with `Closed`.
    Close,
    /// One outlet request: a delivery or a pull, the body the `store` built.
    Request {
        sent: Sent,
        request: OutletRequest,
        target: OutletTarget,
        /// The `holds` count when it was ordered (`TxCmd::Hold`).
        serial: u32,
    },
    /// The recording's audio: the `meta` part the `store` built, the file read here.
    Audio {
        request: AudioRequest,
        target: OutletTarget,
        /// The `holds` count when it was ordered (`TxCmd::Hold`).
        serial: u32,
    },
    /// One connector order: the row's settings and secret come with the orders that start a conversation.
    Conn {
        order: ConnOrder,
        target: Option<Box<ConnTarget>>,
        /// The `holds` count when it was ordered (`TxCmd::Hold`).
        serial: u32,
    },
    End,
}

/// Where an outlet request goes: both are secrets, read from the settings when it starts.
pub struct OutletTarget {
    pub url: String,
    pub token: Secret<String>,
}

enum Slot {
    Idle,
    Running(Sender<Order>),
}

/// The cancel request of the request in flight: the memo's number plus one, 0 for none.
#[derive(Default)]
struct CancelFlag(AtomicU32);

impl CancelFlag {
    fn raise(&self, id: RecordingId) {
        self.0.store(id.number() + 1, Ordering::Release);
    }

    fn is_raised(&self, id: RecordingId) -> bool {
        self.0.load(Ordering::Acquire) == id.number() + 1
    }

    /// Takes the request if it is for `id`; only one of the two readers of a cancel gets it.
    fn take(&self, id: RecordingId) -> bool {
        self.0
            .compare_exchange(id.number() + 1, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// The executor's handle: starts the thread on demand and hands it the orders.
pub struct Tx {
    slot: Arc<Mutex<Slot>>,
    cancel: Arc<CancelFlag>,
    /// Raised by `End`: an outlet upload in flight stops at its next piece. Lowered when a
    /// thread starts.
    stop: Arc<AtomicBool>,
    /// Counted up by `Hold`: an outlet request ordered under an older count is dropped.
    holds: Arc<AtomicU32>,
    events: SyncSender<Event>,
    store: StoreHandle,
    base_url: String,
}

impl Tx {
    /// `base_url` is `https://api.openai.com`, or the LAN fake's in a developer build.
    pub fn new(events: SyncSender<Event>, store: StoreHandle, base_url: String) -> Tx {
        Tx {
            slot: Arc::new(Mutex::new(Slot::Idle)),
            cancel: Arc::new(CancelFlag::default()),
            stop: Arc::new(AtomicBool::new(false)),
            holds: Arc::new(AtomicU32::new(0)),
            events,
            store,
            base_url,
        }
    }

    /// One command of the application. `key` is read from the settings only when a thread has to
    /// be started (`Begin`, `CheckKey`); `session` says whether a session holds the thread;
    /// `target` is what the executor read for an outlet request (none for any other command).
    pub fn command(
        &self,
        cmd: TxCmd,
        session: bool,
        target: Option<OutletTarget>,
        key: impl FnOnce() -> Option<Secret<String>>,
    ) {
        match cmd {
            TxCmd::Begin => self.begin(key),
            TxCmd::Upload { id, part } => self.send(Order::Upload { id, part }, TxEvent::Ended),
            TxCmd::Cancel(id) => {
                self.cancel.raise(id);
                self.send(Order::Cancel(id), TxEvent::Cancelled(id));
            }
            TxCmd::Hints(Hints(names, _)) => self.hints(names),
            TxCmd::End => {
                self.stop.store(true, Ordering::Release);
                self.send(Order::End, TxEvent::Ended);
            }
            TxCmd::CheckKey => self.check_key(!session, key),
            TxCmd::Close => self.send(Order::Close, TxEvent::Closed),
            TxCmd::Hold => {
                self.holds.fetch_add(1, Ordering::AcqRel);
            }
            TxCmd::Deliver(request) => self.outlet(Sent::Delivery, request, target),
            TxCmd::Pull(request) => self.outlet(Sent::Pull, request, target),
            TxCmd::Test(request) => self.outlet(Sent::Test, request, target),
            TxCmd::Audio(request) => self.outlet_audio(request, target),
            TxCmd::Conn(order) => self.conn(order, None),
        }
    }

    /// A connector order for the thread that runs. An order that starts a conversation needs the row's `target` (settings and
    /// secret, read by the executor); without it, or without a thread, the answer is the failure to try again.
    pub fn conn(&self, order: ConnOrder, target: Option<ConnTarget>) {
        let gone = TxEvent::Conn(order.not_run());
        let needs = !matches!(order, ConnOrder::Next { .. } | ConnOrder::Close { .. });
        if needs && target.is_none() {
            log::warn!("tx: no settings for the connector order");
            return self.answer(gone);
        }
        self.send(
            Order::Conn {
                order,
                target: target.map(Box::new),
                serial: self.holds.load(Ordering::Acquire),
            },
            gone,
        );
    }

    /// An outlet request for the thread that runs. With no URL or token to be read, or no
    /// thread, the answer is a failure to try again (the session counts it like any other).
    fn outlet(&self, sent: Sent, request: OutletRequest, target: Option<OutletTarget>) {
        let Some(target) = target else {
            log::warn!("tx: no outlet URL or token to read");
            return self.answer(failed_reply(sent));
        };
        self.send(
            Order::Request {
                sent,
                request,
                target,
                serial: self.holds.load(Ordering::Acquire),
            },
            failed_reply(sent),
        );
    }

    /// The audio request for the thread that runs; no URL or token to be read, or no thread,
    /// is a failure to try again, like any outlet request.
    fn outlet_audio(&self, request: AudioRequest, target: Option<OutletTarget>) {
        let sent = Sent::Audio(request.id);
        let Some(target) = target else {
            log::warn!("tx: no outlet URL or token to read");
            return self.answer(failed_reply(sent));
        };
        self.send(
            Order::Audio {
                request,
                target,
                serial: self.holds.load(Ordering::Acquire),
            },
            failed_reply(sent),
        );
    }

    /// The names go to a thread that runs; with none they are dropped (the application sends them
    /// again at the next `Begin`).
    fn hints(&self, names: Vec<String>) {
        if let Slot::Running(sender) = &*lock(&self.slot) {
            if sender.send(Order::Hints(names)).is_ok() {
                return;
            }
        }
        log::debug!("tx: no thread for the hints");
    }

    fn begin(&self, key: impl FnOnce() -> Option<Secret<String>>) {
        let mut slot = lock(&self.slot);
        if let Slot::Running(sender) = &*slot {
            if sender.send(Order::Adopt).is_ok() {
                return;
            }
        }
        *slot = Slot::Idle;
        // A session without a transcription key (`TRANSCRIBE` off) still needs the thread for
        // the outlet's requests: the key is only for the uploads.
        self.start(&mut slot, key(), None);
    }

    fn check_key(&self, linger: bool, key: impl FnOnce() -> Option<Secret<String>>) {
        let mut slot = lock(&self.slot);
        if let Slot::Running(sender) = &*slot {
            if sender.send(Order::CheckKey { linger: false }).is_ok() {
                return;
            }
        }
        *slot = Slot::Idle;
        match key() {
            Some(key) => self.start(&mut slot, Some(key), Some(Order::CheckKey { linger })),
            None => {
                drop(slot);
                self.answer(TxEvent::KeyCheck(KeyOutcome::Unavailable { status: 0 }));
            }
        }
    }

    /// An order for a thread that runs; with none, the answer the application waits for says the
    /// thread is gone.
    fn send(&self, order: Order, gone: TxEvent) {
        let mut slot = lock(&self.slot);
        if let Slot::Running(sender) = &*slot {
            if sender.send(order).is_ok() {
                return;
            }
        }
        *slot = Slot::Idle;
        drop(slot);
        log::warn!("tx: no thread for the order");
        self.answer(gone);
    }

    fn start(
        &self,
        slot: &mut MutexGuard<'_, Slot>,
        key: Option<Secret<String>>,
        first: Option<Order>,
    ) {
        self.stop.store(false, Ordering::Release);
        let (sender, inbox) = mpsc::channel();
        if let Some(order) = first {
            let _ = sender.send(order);
        }
        let worker = Worker {
            slot: Arc::clone(&self.slot),
            cancel: Arc::clone(&self.cancel),
            stop: Arc::clone(&self.stop),
            holds: Arc::clone(&self.holds),
            events: self.events.clone(),
            store: self.store.clone(),
            base_url: self.base_url.clone(),
            key,
        };
        **slot = Slot::Running(sender);
        if let Err(e) = spawn(move || worker.run(&inbox)) {
            log::error!("tx: thread not started: {e}");
            **slot = Slot::Idle;
            self.answer(TxEvent::Ended);
        }
    }

    fn answer(&self, event: TxEvent) {
        if self.events.send(Event::Tx(event)).is_err() {
            log::error!("tx: answer not delivered");
        }
    }
}

struct Worker {
    slot: Arc<Mutex<Slot>>,
    cancel: Arc<CancelFlag>,
    stop: Arc<AtomicBool>,
    holds: Arc<AtomicU32>,
    events: SyncSender<Event>,
    store: StoreHandle,
    base_url: String,
    /// `None`: the session has no transcription key and the thread serves the outlet only.
    key: Option<Secret<String>>,
}

/// The parts of the memo being sent, found before its first request.
struct Plan {
    id: RecordingId,
    ranges: Vec<PartRange>,
    /// Captured bytes of the whole memo.
    total: u64,
    /// The last percent reported.
    reported: u8,
}

/// What a request or a preparation ended with, short of an answer.
enum Stop {
    Cancelled,
    Answer(Outcome),
}

impl Worker {
    fn run(self, inbox: &Receiver<Order>) {
        let started = sysinfo::memory();
        let Worker {
            slot,
            cancel,
            stop,
            holds,
            events,
            store,
            base_url,
            key,
        } = self;
        let service = key
            .map(|key| {
                Client::new(trust())
                    .map(|client| OpenAi::new(key, &base_url, client))
                    .map_err(|e| log::error!("tx: HTTPS client not created: {e}"))
            })
            .transpose();
        let ready = service
            .ok()
            .zip(InternalBuffer::new(K_TX_CHUNK.get() as usize).ok());
        let Some((service, chunk)) = ready else {
            *lock(&slot) = Slot::Idle;
            let _ = events.send(Event::Tx(TxEvent::Ended));
            return;
        };
        log::info!(
            "tx: thread started, internal heap free {} B",
            started.internal_free
        );
        let mut job = Job {
            service,
            outlet: None,
            conn: None,
            cancel,
            stop,
            holds,
            events,
            store,
            chunk,
            plan: None,
            hints: Vec::new(),
            billed: Usage::ZERO,
        };
        let ended = job.serve(inbox, &slot);
        job.close_connections();
        log::info!(
            "tx: thread ends, internal heap free {} B (at the start {} B), stack never below {} B free",
            sysinfo::memory().internal_free,
            started.internal_free,
            sysinfo::current_task().stack_min_free
        );
        if ended {
            job.post(TxEvent::Ended, true);
        }
    }
}

/// The thread's working state.
struct Job {
    /// The transcription service; `None` in a session without a key.
    service: Option<OpenAi>,
    /// The outlet's client, made at its first request.
    outlet: Option<Outlet>,
    /// The connectors' client and driver, made at the first connector order.
    conn: Option<Conn>,
    cancel: Arc<CancelFlag>,
    stop: Arc<AtomicBool>,
    holds: Arc<AtomicU32>,
    events: SyncSender<Event>,
    store: StoreHandle,
    chunk: InternalBuffer,
    plan: Option<Plan>,
    /// The project names of the uploads' `keywords[]`; never logged.
    hints: Vec<String>,
    /// What the request just made cost, set by `send_part` and taken by
    /// `upload` for the answer.
    billed: Usage,
}

impl Job {
    /// Serves orders until `End` (`true`: the application waits for `Ended`) or until a thread
    /// that only did a key check has nothing more to do (`false`).
    fn serve(&mut self, inbox: &Receiver<Order>, slot: &Mutex<Slot>) -> bool {
        let mut lingering = false;
        loop {
            let order = if lingering {
                let mut held = lock(slot);
                match inbox.try_recv() {
                    Ok(order) => order,
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                        *held = Slot::Idle;
                        return false;
                    }
                }
            } else {
                match inbox.recv() {
                    Ok(order) => order,
                    Err(_) => {
                        *lock(slot) = Slot::Idle;
                        return true;
                    }
                }
            };
            match order {
                Order::Adopt => lingering = false,
                Order::CheckKey { linger } => {
                    self.check_key();
                    lingering = linger;
                }
                Order::Upload { id, part } => {
                    self.close_outlet();
                    self.close_conn();
                    self.upload(id, part);
                }
                Order::Conn {
                    order,
                    target,
                    serial,
                } => self.conn_order(&order, target.map(|boxed| *boxed), serial),
                Order::Close => {
                    self.close_connections();
                    self.post(TxEvent::Closed, true);
                }
                Order::Request {
                    sent,
                    request,
                    target,
                    serial,
                } => self.outlet_request(sent, &request, &target, serial),
                Order::Audio {
                    request,
                    target,
                    serial,
                } => self.outlet_audio(&request, &target, serial),
                Order::Hints(names) => {
                    log::info!("tx: {} spelling hint(s)", names.len());
                    self.hints = names;
                }
                Order::Cancel(id) => {
                    if self.cancel.take(id) {
                        self.post(TxEvent::Cancelled(id), true);
                    }
                }
                Order::End => {
                    *lock(slot) = Slot::Idle;
                    return true;
                }
            }
        }
    }

    fn post(&self, event: TxEvent, wait: bool) {
        let event = Event::Tx(event);
        if wait {
            if self.events.send(event).is_err() {
                log::error!("tx: answer not delivered");
            }
        } else if self.events.try_send(event).is_err() {
            log::warn!("tx: report dropped, the event channel is full");
        }
    }

    fn check_key(&mut self) {
        self.close_outlet();
        self.close_conn();
        let outcome = match self.service.as_mut().map(Service::check_key) {
            Some(Ok(outcome)) => outcome,
            Some(Err(e)) => {
                log::warn!("tx: key check failed: {e}");
                KeyOutcome::Unavailable { status: 0 }
            }
            None => KeyOutcome::Unavailable { status: 0 },
        };
        self.post(TxEvent::KeyCheck(outcome), true);
    }

    /// Drops the transcription service's connection.
    fn close_service(&mut self) {
        if let Some(service) = self.service.as_mut() {
            service.close();
        }
    }

    /// Drops the outlet's connection.
    fn close_outlet(&mut self) {
        if let Some(outlet) = self.outlet.as_mut() {
            outlet.close();
        }
    }

    /// Drops the connectors' connection.
    fn close_conn(&mut self) {
        if let Some(conn) = self.conn.as_mut() {
            conn.close_connection();
        }
    }

    fn close_connections(&mut self) {
        self.close_service();
        self.close_outlet();
        self.close_conn();
    }

    /// One connector order. The other services' connections are closed first, so one TLS connection is open at a
    /// time. A request that a capture held (`serial` is no longer the `holds` count) or that `End` stopped is
    /// not made, or its answer is dropped, and says nothing: the machine has gone on.
    fn conn_order(&mut self, order: &ConnOrder, target: Option<ConnTarget>, serial: u32) {
        let (holds, stop) = (Arc::clone(&self.holds), Arc::clone(&self.stop));
        let held = || stop.load(Ordering::Acquire) || holds.load(Ordering::Acquire) != serial;
        if held() {
            return log::info!("tx: connector order held before it began");
        }
        self.close_service();
        self.close_outlet();
        if self.conn.is_none() {
            match Conn::new(trust()) {
                Ok(conn) => self.conn = Some(conn),
                Err(e) => log::error!("tx: connector client not created: {e}"),
            }
        }
        let Some(conn) = self.conn.as_mut() else {
            return self.post(TxEvent::Conn(order.not_run()), true);
        };
        let events = self.events.clone();
        let mut post = |reply| {
            if held() {
                return log::info!("tx: connector answer dropped, the order was held");
            }
            if events.send(Event::Tx(TxEvent::Conn(reply))).is_err() {
                log::error!("tx: answer not delivered");
            }
        };
        conn.order(order, target, &held, &mut post);
    }

    /// One outlet request, and its answer. The service's connection is closed first, so that
    /// one TLS connection is open at a time. A cancelled request has no answer:
    /// the `End` that cancelled it is the one the application waits for. A request held by a
    /// capture (`serial` is no longer the `holds` count) stops at its next piece, or is not made,
    /// and says nothing: the machine has gone on.
    fn outlet_request(
        &mut self,
        sent: Sent,
        request: &OutletRequest,
        target: &OutletTarget,
        serial: u32,
    ) {
        let holds = Arc::clone(&self.holds);
        let held = || holds.load(Ordering::Acquire) != serial;
        if held() {
            return log::info!("tx: outlet request held before it began");
        }
        self.close_service();
        self.close_conn();
        if self.outlet.is_none() {
            match Outlet::new(trust()) {
                Ok(outlet) => self.outlet = Some(outlet),
                Err(e) => log::error!("tx: outlet client not created: {e}"),
            }
        }
        let to = Target {
            url: &target.url,
            token: target.token.expose(),
        };
        let stop = &self.stop;
        let stopped = || stop.load(Ordering::Acquire) || held();
        let reply = match self.outlet.as_mut() {
            Some(outlet) => outlet.send(&to, sent, &request.body, request.events, &stopped),
            None => Some(failure(sent, Transport::NoMemory)),
        };
        match reply {
            Some(_) if held() => log::info!("tx: outlet answer dropped, the request was held"),
            Some(reply) => self.post(TxEvent::Outlet(reply), true),
            None => log::info!("tx: outlet request cancelled"),
        }
    }

    /// One audio request, and its answer. Held and stopped as [`Job::outlet_request`]
    /// is. The recording is opened through the `store` thread's reader registry; a file that is
    /// gone or a card that fails is a request that went nowhere (to try again: the `store` drops
    /// the entry of a recording that is not on the card when it builds the next one).
    fn outlet_audio(&mut self, request: &AudioRequest, target: &OutletTarget, serial: u32) {
        let sent = Sent::Audio(request.id);
        let holds = Arc::clone(&self.holds);
        let held = || holds.load(Ordering::Acquire) != serial;
        if held() {
            return log::info!("tx: outlet audio held before it began");
        }
        self.close_service();
        self.close_conn();
        if self.outlet.is_none() {
            match Outlet::new(trust()) {
                Ok(outlet) => self.outlet = Some(outlet),
                Err(e) => log::error!("tx: outlet client not created: {e}"),
            }
        }
        let reader = match open(&self.store, request.id) {
            Ok(reader) => reader,
            Err(_) => return self.post(TxEvent::Outlet(failure(sent, Transport::Lost)), true),
        };
        let size = reader.size();
        let to = Target {
            url: &target.url,
            token: target.token.expose(),
        };
        let stop = &self.stop;
        let stopped = || stop.load(Ordering::Acquire) || held();
        let mut file = CardFile {
            reader: &reader,
            at: 0,
            size,
            chunk: &mut self.chunk,
        };
        let reply = match self.outlet.as_mut() {
            Some(outlet) => outlet.send_audio(&to, request, size, &mut file, &stopped),
            None => Some(failure(sent, Transport::NoMemory)),
        };
        drop(reader);
        match reply {
            Some(_) if held() => log::info!("tx: outlet answer dropped, the request was held"),
            Some(reply) => self.post(TxEvent::Outlet(reply), true),
            None => log::info!("tx: outlet request cancelled"),
        }
    }

    /// One request, and the report of how it went.
    fn upload(&mut self, id: RecordingId, part: u32) {
        self.billed = Usage::ZERO;
        let (parts, event) = match self.send_part(id, part) {
            Ok((parts, outcome)) => (parts, outcome),
            Err((_, Stop::Cancelled)) => {
                self.cancel.take(id);
                return self.post(TxEvent::Cancelled(id), true);
            }
            Err((parts, Stop::Answer(outcome))) => (parts, outcome),
        };
        let usage = std::mem::take(&mut self.billed);
        self.post(
            TxEvent::Answer {
                id,
                part,
                parts,
                outcome: event,
                usage,
            },
            true,
        );
    }

    /// Prepares and sends part `part` of `id`: `Ok((parts, outcome))` for what the service
    /// answered, `Err((parts, stop))` for a cancel or a failure that is an answer of our own.
    fn send_part(&mut self, id: RecordingId, part: u32) -> Result<(u32, Outcome), (u32, Stop)> {
        if self.plan.as_ref().is_none_or(|plan| plan.id != id) {
            self.plan = None;
            let plan = self.plan_of(id).map_err(|stop| (1, stop))?;
            self.plan = Some(plan);
        }
        let Some(plan) = self.plan.as_mut() else {
            return Err((1, Stop::Answer(transient(NetKind::Source))));
        };
        let parts = u32::try_from(plan.ranges.len()).unwrap_or(u32::MAX);
        let Some(&range) = usize::try_from(part).ok().and_then(|n| plan.ranges.get(n)) else {
            log::error!("tx: part {part} of {parts} asked for");
            return Err((
                parts,
                Stop::Answer(Outcome::MemoPermanent(Reason::RejectedAudio)),
            ));
        };
        let before: u64 = plan.ranges[..part as usize]
            .iter()
            .map(|r| u64::from(r.bytes()))
            .sum();
        let (total, reported) = (plan.total, plan.reported);
        let reader = open(&self.store, id).map_err(|stop| (parts, stop))?;
        log::info!(
            "tx: memo {} part {}/{parts}, {} B of audio",
            id.number(),
            part + 1,
            range.bytes()
        );
        let request = Request::new(
            P_TX_MODEL,
            &id.file_name(),
            K_TX_FORMAT,
            range,
            Boundary::from_random(sysinfo::random_u64()),
        )
        .with_keywords(&self.hints);
        let mut source = CardPart {
            reader: &reader,
            range,
            at: 0,
            chunk: &mut self.chunk,
            gone: false,
        };
        let cancel = Arc::clone(&self.cancel);
        let events = self.events.clone();
        let mut last = reported;
        let Some(service) = self.service.as_mut() else {
            log::error!("tx: an upload without a key");
            return Err((parts, Stop::Answer(transient(NetKind::Source))));
        };
        let served = service.transcribe(id, &mut source, &request, &mut |sent, body| {
            if cancel.is_raised(id) {
                return Control::Cancel;
            }
            let percent = memo_percent(before, u64::from(range.bytes()), sent, body, total);
            if progress_due(last, percent) {
                last = percent;
                // A report the full channel drops is made up for by the next one.
                let _ = events.try_send(Event::Tx(TxEvent::Progress { id, percent }));
            }
            Control::Continue
        });
        let gone = source.gone;
        self.billed = served.usage;
        let result = served.result;
        drop(reader);
        if let Some(plan) = self.plan.as_mut() {
            plan.reported = last;
        }
        match result {
            Ok(outcome) => Ok((parts, outcome)),
            Err(Error::Cancelled) => Err((parts, Stop::Cancelled)),
            Err(Error::Source) if gone => Err((
                parts,
                Stop::Answer(Outcome::MemoPermanent(Reason::FileMissing)),
            )),
            Err(error) => {
                if error == Error::Transient(Kind::CertTime) {
                    self.post(TxEvent::CertTime, true);
                }
                log::warn!("tx: request failed: {error}");
                Err((parts, Stop::Answer(transient(error.net_kind()))))
            }
        }
    }

    /// The parts of `id`: one when it fits a request, else cut at the quietest frame near every
    /// `K_TX_PART` multiple.
    fn plan_of(&mut self, id: RecordingId) -> Result<Plan, Stop> {
        let reader = open(&self.store, id)?;
        let total = (reader.size().saturating_sub(WAV_HEADER_LEN) & !1).min(u64::from(u32::MAX));
        let total32 = u32::try_from(total).unwrap_or(u32::MAX) & !1;
        let mut cuts = Vec::new();
        for window in PartRange::cut_windows(total32, K_TX_FORMAT) {
            cuts.push(self.quiet_frame(&reader, id, window)?);
        }
        let ranges = PartRange::split(total32, K_TX_FORMAT, &cuts);
        if ranges.is_empty() {
            return Err(Stop::Answer(Outcome::MemoPermanent(Reason::RejectedAudio)));
        }
        log::info!(
            "tx: memo {} has {} B of audio in {} part(s)",
            id.number(),
            total32,
            ranges.len()
        );
        Ok(Plan {
            id,
            ranges,
            total: u64::from(total32),
            reported: 0,
        })
    }

    /// The start of the quietest frame of `window`, read 8 KiB at a time.
    fn quiet_frame(
        &mut self,
        reader: &Reader<File>,
        id: RecordingId,
        window: PartRange,
    ) -> Result<u32, Stop> {
        let mut finder = QuietFinder::new(window);
        let mut at = 0u32;
        while at < window.bytes() {
            if self.cancel.is_raised(id) {
                return Err(Stop::Cancelled);
            }
            let want = (window.bytes() - at).min(K_TX_CHUNK.get() as u32) as usize;
            let offset = window.file_offset() + u64::from(at);
            match reader.read_at(offset, &mut self.chunk[..want]) {
                Ok(0) => break,
                Ok(n) => {
                    finder.push(&self.chunk[..n]);
                    at += n as u32;
                }
                Err(e) => return Err(Stop::Answer(read_failed(&e))),
            }
        }
        Ok(finder.finish())
    }
}

/// A reader for `id` from the `store` thread.
fn open(store: &StoreHandle, id: RecordingId) -> Result<Reader<File>, Stop> {
    match store.ask(WebQuery::Open(id), Duration::from_millis(K_WEB_REPLY.get())) {
        Ok(WebAnswer::Open(Ok(reader))) => Ok(reader),
        Ok(WebAnswer::Open(Err(OpenError::NotFound))) => {
            Err(Stop::Answer(Outcome::MemoPermanent(Reason::FileMissing)))
        }
        Ok(_) | Err(_) => Err(Stop::Answer(transient(NetKind::Source))),
    }
}

/// A card failure while reading: a file that is gone is the memo's, anything else may pass.
fn read_failed(error: &ReadError) -> Outcome {
    match error {
        ReadError::Gone => Outcome::MemoPermanent(Reason::FileMissing),
        ReadError::Io(_) => transient(NetKind::Source),
    }
}

/// The answer to an outlet request that went nowhere: no thread, nothing to read, no client.
fn failure(sent: Sent, why: Transport) -> Reply {
    Reply {
        sent,
        answer: classify_failure(why),
        status: None,
    }
}

fn failed_reply(sent: Sent) -> TxEvent {
    TxEvent::Outlet(failure(sent, Transport::Lost))
}

/// A network failure as the answer: no status, the platform's kind and its reach; a
/// failure of the device itself (the card, the store) is `NetKind::Source`.
fn transient(kind: NetKind) -> Outcome {
    Outcome::Transient(Transient::net(kind))
}

/// The samples of one part, read from the card in pieces of at most `K_TX_CHUNK`.
struct CardPart<'a> {
    reader: &'a Reader<File>,
    range: PartRange,
    at: u32,
    chunk: &'a mut InternalBuffer,
    /// The file was revoked or is shorter than its size said.
    gone: bool,
}

impl PartSource for CardPart<'_> {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        let left = self.range.bytes() - self.at;
        if left == 0 {
            return Ok(None);
        }
        let want = left.min(K_TX_CHUNK.get() as u32) as usize;
        let offset = self.range.file_offset() + u64::from(self.at);
        match self.reader.read_at(offset, &mut self.chunk[..want]) {
            Ok(n) if n == want => {
                self.at += want as u32;
                Ok(Some(&self.chunk[..want]))
            }
            Ok(_) => {
                self.gone = true;
                Err(SourceFailed)
            }
            Err(e) => {
                self.gone = matches!(e, ReadError::Gone);
                Err(SourceFailed)
            }
        }
    }

    fn rewind(&mut self) -> Result<(), SourceFailed> {
        self.at = 0;
        Ok(())
    }
}

/// The whole file of a recording, read from the card in pieces of at most `K_TX_CHUNK`.
struct CardFile<'a> {
    reader: &'a Reader<File>,
    at: u64,
    size: u64,
    chunk: &'a mut InternalBuffer,
}

impl PartSource for CardFile<'_> {
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed> {
        let left = self.size - self.at;
        if left == 0 {
            return Ok(None);
        }
        let want = usize::try_from(left.min(K_TX_CHUNK.get())).map_err(|_| SourceFailed)?;
        match self.reader.read_at(self.at, &mut self.chunk[..want]) {
            Ok(n) if n == want => {
                self.at += want as u64;
                Ok(Some(&self.chunk[..want]))
            }
            // revoked, shorter than its size said, or a card error: the request goes nowhere
            Ok(_) | Err(_) => Err(SourceFailed),
        }
    }

    fn rewind(&mut self) -> Result<(), SourceFailed> {
        self.at = 0;
        Ok(())
    }
}

#[cfg(feature = "fake-service")]
fn trust() -> Trust {
    Trust::BundlePlusTestCa
}

#[cfg(not(feature = "fake-service"))]
fn trust() -> Trust {
    Trust::Bundle
}

/// The thread on core 1 with its stack in PSRAM (the web workers' pattern); the spawn
/// configuration applies to every later spawn, so it is restored in any case.
fn spawn(body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    ThreadSpawnConfiguration {
        name: Some(THREAD_NAME),
        stack_size: THREAD_STACK,
        priority: THREAD_PRIORITY,
        pin_to_core: Some(Core::Core1),
        stack_alloc_caps: MallocCap::Spiram | MallocCap::Cap8bit,
        ..Default::default()
    }
    .set()
    .map_err(std::io::Error::other)?;
    let spawned = thread::Builder::new()
        .name(THREAD_NAME.to_string_lossy().into_owned())
        .stack_size(THREAD_STACK)
        .spawn(body);
    let restored = ThreadSpawnConfiguration::default().set();
    spawned?;
    restored.map_err(std::io::Error::other)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
