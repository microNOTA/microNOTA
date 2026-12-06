// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `org` thread: the organising requests of a sync session, one after the other.
//!
//! The thread exists only while a session has a request for it: the executor starts it with the
//! key at the first `OrgCmd::Send` and it ends after `OrgCmd::End` (the app sends it when the
//! session ends). It owns `P_ORG_PARALLEL` [`Organise`] clients, each with its own HTTPS
//! connection that stays open for the session, and nothing of the card: the body
//! was built by the `app` from the agenda and the transcript, the answer goes back as a classified
//! [`OrgReply`] and is read on the `app` thread. Requests are served in turn, because
//! `esp_http_client` blocks; the clients are used round-robin, so with `P_ORG_PARALLEL` above 1 the
//! other connections stay warm. A second request truly in flight is a second thread, which a
//! measurement would have to justify.
//!
//! A network failure is not a reply of the service: the thread turns it into the round's transient
//! answer with status 0, as `tx.rs` does, and a certificate that failed on the time is told to the
//! application as `TxEvent::CertTime` (the next session syncs the clock first).
//!
//! There is no way to stop a request in flight (`Organise::respond` has no callback): a cancel
//! (a deleted memo) is a mark the thread looks at before it sends and again when the answer
//! arrives, and the answer of a cancelled job is dropped. Nothing here logs a key, a
//! body, an answer or a title; the `Org` line comes from the platform.
//!
//! One `Organise` client per slot.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use nota_core::app::{OrgEvent, OrgReply, TxEvent};
use nota_core::organise::answer::OrgOutcome;
use nota_core::organise::rounds::{OrgCmd, Wire};
use nota_core::params::{P_ORG_PARALLEL, P_ORG_TIMEOUT};
use nota_core::recording::RecordingId;
use nota_core::settings::Secret;
use nota_core::transcribe::answer::{NetKind, Transient};
use nota_core::usage::Usage;
use nota_core::{Clock, Event};
use nota_platform::clock::UptimeClock;
use nota_platform::https::{Client, Error, Kind, Trust};
use nota_platform::openai::Organise;
use nota_platform::sysinfo;

const THREAD_NAME: &std::ffi::CStr = c"org";
/// Equal to `tx` (4): below `store`, `app`, `net` and `stream`, so the recorder always wins the
/// CPU. Core 1, next to `tx` and `audio` (a radio thread on core 0 starved `ui`).
const THREAD_PRIORITY: u8 = 4;
/// `tx`'s measured use is 5.2 KB with the handshake of the real chain at 4.2 KB; the
/// stack is in PSRAM like its. the line at the thread's end tells its own use.
const THREAD_STACK: usize = 12 * 1024;

/// What the executor tells the thread.
enum Order {
    Send {
        job: RecordingId,
        round: u8,
        wire: Wire,
        body: Vec<u8>,
    },
    /// The cancel mark of `job` is raised; answer `Cancelled` unless the request has taken it.
    Cancel(RecordingId),
    End,
}

enum Slot {
    Idle,
    Running(Sender<Order>),
}

/// The jobs whose answer is not wanted any more. A few entries at most: one per memo in flight.
#[derive(Default)]
struct CancelMarks(Mutex<Vec<u32>>);

impl CancelMarks {
    fn raise(&self, job: RecordingId) {
        let mut marks = lock(&self.0);
        if !marks.contains(&job.number()) {
            marks.push(job.number());
        }
    }

    /// Takes the mark of `job`; only one of the readers of a cancel gets it.
    fn take(&self, job: RecordingId) -> bool {
        let mut marks = lock(&self.0);
        let before = marks.len();
        marks.retain(|&n| n != job.number());
        marks.len() != before
    }
}

/// The executor's handle: starts the thread on demand and hands it the orders.
pub struct Org {
    slot: Arc<Mutex<Slot>>,
    cancelled: Arc<CancelMarks>,
    events: SyncSender<Event>,
    base_url: String,
}

impl Org {
    /// `base_url` is `https://api.openai.com`, or the LAN fake's in a developer build.
    pub fn new(events: SyncSender<Event>, base_url: String) -> Org {
        Org {
            slot: Arc::new(Mutex::new(Slot::Idle)),
            cancelled: Arc::new(CancelMarks::default()),
            events,
            base_url,
        }
    }

    /// One command of the application. `key` is read from the settings only when a thread has to
    /// be started (the first `Send` of a session).
    pub fn command(&self, cmd: OrgCmd, key: impl FnOnce() -> Option<Secret<String>>) {
        match cmd {
            OrgCmd::Send {
                job,
                round,
                wire,
                body,
            } => self.send(
                Order::Send {
                    job,
                    round,
                    wire,
                    body,
                },
                key,
            ),
            OrgCmd::Cancel(job) => self.cancel(job),
            OrgCmd::End => self.end(),
        }
    }

    /// The order goes to the thread that runs; with none, a thread is started for it.
    fn send(&self, order: Order, key: impl FnOnce() -> Option<Secret<String>>) {
        let mut slot = lock(&self.slot);
        let order = match &*slot {
            Slot::Running(sender) => match sender.send(order) {
                Ok(()) => return,
                // the thread has just ended on its own: a new one takes the order
                Err(mpsc::SendError(order)) => order,
            },
            Slot::Idle => order,
        };
        *slot = Slot::Idle;
        let Some(key) = key() else {
            drop(slot);
            log::warn!("org: no key stored, no thread");
            return self.answer(OrgEvent::Ended);
        };
        let (sender, inbox) = mpsc::channel();
        // the channel is ours and the receiver is not dropped yet
        let _ = sender.send(order);
        let worker = Worker {
            slot: Arc::clone(&self.slot),
            cancelled: Arc::clone(&self.cancelled),
            events: self.events.clone(),
            base_url: self.base_url.clone(),
            key,
        };
        *slot = Slot::Running(sender);
        if let Err(e) = spawn(move || worker.run(&inbox)) {
            log::error!("org: thread not started: {e}");
            *slot = Slot::Idle;
            drop(slot);
            self.answer(OrgEvent::Ended);
        }
    }

    fn cancel(&self, job: RecordingId) {
        let slot = lock(&self.slot);
        if let Slot::Running(sender) = &*slot {
            self.cancelled.raise(job);
            if sender.send(Order::Cancel(job)).is_ok() {
                return;
            }
            self.cancelled.take(job);
        }
        drop(slot);
        self.answer(OrgEvent::Cancelled(job));
    }

    fn end(&self) {
        let mut slot = lock(&self.slot);
        if let Slot::Running(sender) = &*slot {
            if sender.send(Order::End).is_ok() {
                return;
            }
        }
        *slot = Slot::Idle;
        drop(slot);
        self.answer(OrgEvent::Ended);
    }

    fn answer(&self, event: OrgEvent) {
        if self.events.send(Event::Org(event)).is_err() {
            log::error!("org: answer not delivered");
        }
    }
}

struct Worker {
    slot: Arc<Mutex<Slot>>,
    cancelled: Arc<CancelMarks>,
    events: SyncSender<Event>,
    base_url: String,
    key: Secret<String>,
}

impl Worker {
    fn run(self, inbox: &Receiver<Order>) {
        let started = sysinfo::memory();
        let Worker {
            slot,
            cancelled,
            events,
            base_url,
            key,
        } = self;
        let Some(clients) = clients(&key, &base_url) else {
            end_of(&slot, inbox, &events);
            return;
        };
        drop(key);
        log::info!(
            "org: thread started, {} client(s), internal heap free {} B",
            clients.len(),
            started.internal_free
        );
        let mut job = Job {
            clients,
            next: 0,
            cancelled,
            events,
        };
        job.serve(inbox);
        for client in &mut job.clients {
            client.close();
        }
        log::info!(
            "org: thread ends, internal heap free {} B (at the start {} B), stack never below {} B free",
            sysinfo::memory().internal_free,
            started.internal_free,
            sysinfo::current_task().stack_min_free
        );
        end_of(&slot, inbox, &job.events);
    }
}

/// One [`Organise`] per request slot, each over its own HTTPS client. `None` when one cannot be
/// made (the session goes on without organising: the thread says `Ended`).
fn clients(key: &Secret<String>, base_url: &str) -> Option<Vec<Organise>> {
    (0..P_ORG_PARALLEL)
        .map(|_| {
            Client::new(trust())
                .map(|client| Organise::new(key.clone(), base_url, client))
                .map_err(|e| log::error!("org: HTTPS client not created: {e}"))
                .ok()
        })
        .collect()
}

/// The thread is over: the slot is free, an order that arrived after `End` is answered as a
/// transient failure (the application tries the job again), and `Ended` goes out last.
fn end_of(slot: &Mutex<Slot>, inbox: &Receiver<Order>, events: &SyncSender<Event>) {
    *lock(slot) = Slot::Idle;
    while let Ok(order) = inbox.try_recv() {
        if let Order::Send {
            job, round, wire, ..
        } = order
        {
            let reply = Box::new(transient_reply(wire, NetKind::Source));
            let usage = Usage::ZERO;
            let _ = events.send(Event::Org(OrgEvent::Answer {
                job,
                round,
                reply,
                usage,
            }));
        }
    }
    if events.send(Event::Org(OrgEvent::Ended)).is_err() {
        log::error!("org: answer not delivered");
    }
}

/// The thread's working state.
struct Job {
    clients: Vec<Organise>,
    /// The client the next request uses.
    next: usize,
    cancelled: Arc<CancelMarks>,
    events: SyncSender<Event>,
}

impl Job {
    /// Serves orders until `End` (or until every sender is gone).
    fn serve(&mut self, inbox: &Receiver<Order>) {
        while let Ok(order) = inbox.recv() {
            match order {
                Order::Send {
                    job,
                    round,
                    wire,
                    body,
                } => self.request(job, round, wire, &body),
                Order::Cancel(job) => {
                    if self.cancelled.take(job) {
                        self.post(OrgEvent::Cancelled(job));
                    }
                }
                Order::End => return,
            }
        }
    }

    /// One request and the report of how it went. A job cancelled before or during the request
    /// is reported as `Cancelled` and its answer is dropped.
    fn request(&mut self, job: RecordingId, round: u8, wire: Wire, body: &[u8]) {
        if self.cancelled.take(job) {
            return self.post(OrgEvent::Cancelled(job));
        }
        let at = self.next % self.clients.len();
        self.next = self.next.wrapping_add(1);
        let deadline = UptimeClock.now().saturating_add(P_ORG_TIMEOUT);
        let served = self.clients[at].respond(job, round, wire, body, deadline);
        if self.cancelled.take(job) {
            return self.post(OrgEvent::Cancelled(job));
        }
        let reply = match served.result {
            Ok(reply) => reply,
            Err(error) => {
                if error == Error::Transient(Kind::CertTime) {
                    let _ = self.events.send(Event::Tx(TxEvent::CertTime));
                }
                log::warn!("org: request failed: {error}");
                transient_reply(wire, error.net_kind())
            }
        };
        self.post(OrgEvent::Answer {
            job,
            round,
            reply: Box::new(reply),
            usage: served.usage,
        });
    }

    fn post(&self, event: OrgEvent) {
        if self.events.send(Event::Org(event)).is_err() {
            log::error!("org: answer not delivered");
        }
    }
}

/// A network failure as the round's answer: a try of the memo, no `Retry-After` (as `tx.rs`).
fn transient_reply(wire: Wire, kind: NetKind) -> OrgReply {
    let transient = Transient::net(kind);
    match wire {
        Wire::Round1 => OrgReply::Round1(OrgOutcome::Transient(transient)),
        Wire::FollowUp => OrgReply::FollowUp(OrgOutcome::Transient(transient)),
        Wire::Answer => OrgReply::Answer(OrgOutcome::Transient(transient)),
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

/// The thread on core 1 with its stack in PSRAM (`tx`'s pattern); the spawn configuration applies
/// to every later spawn, so it is restored in any case.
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
