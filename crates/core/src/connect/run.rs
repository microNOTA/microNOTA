// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `tx` thread's side of the connector phase as a host-tested driver:
//! a [`Driver`] takes a [`ConnOrder`], runs the
//! conversation a [`Provider`] hands out over a [`Carrier`] (the firmware's one TLS client, the sim's fakes), and says what
//! happened as [`ConnReply`]s, one conversation at a time.
//!
//! * A request goes only through `exchange`, so a host the connection does not use is never sent to. Every request is
//!   metered ([`Meter`]: status, payload bytes, time, the heap a new client took) and the order's [`Wire`] is reported
//!   just before its reply, one per reply that followed a request.
//! * A read whose conversation lists the objects it went to fetch ([`Reading::take_listed`]) reports those lines first
//!   (`Listed`) and the batch that came with them at the next `Next`, so the app stores the lines before it applies the batch.
//! * A push runs to its end or its first stop and answers once ([`ConnReply::Pushed`]); a read answers a batch at a time
//!   and goes on only at the next `Next`, so the `app` applies a batch before the scanner reads on.
//! * A conversation that fails is dropped; the phase repeats the order, which makes a new one (a failed request drops the
//!   connection, so the repeat handshakes again). `Close` drops the conversation and the connection.
//! * `held` is asked between steps: when it says so (a capture in web mode, an `End`) the order stops and says nothing.
//! * [`pause::point`](crate::pause::point) is called per piece and per step, so a long scan never starves the idle task.
//!
//! The kinds plug in through [`Provider`]: a kind that has no conversation for an order (yet) answers `None` and the
//! order fails to try again. Nothing here holds a secret, a URL or an item's words.

use super::conv::{
    exchange, Answer, Class, Conversation, Flow, Head, Hosts, Refusal, Request, Step, Transport,
};
use super::lists::RemoteList;
use super::oauth::{wrapped, Redeemed};
use super::phase::{ConnOrder, ConnReply, Puts, ReadAsk, Settle};
use super::{Kind, Problem, ReadCursor, Secret, Seen, Slot, Wire, WireOp};
use crate::pause;
use crate::ports::Clock;
use crate::time::Millis;
use crate::transcribe::answer::NetKind;

/// The bytes of a request's line and headers, counted besides its body (the carrier does not report them).
pub const REQUEST_HEAD_BYTES: u64 = 300;

/// The one connection the thread owns: a [`Transport`] that also holds the credentials of the connection being served.
pub trait Carrier: Transport {
    /// `Basic` for the requests that name `Auth::Basic` (replaces the previous one).
    fn set_basic(&mut self, _user: &str, _password: &Secret) {}
    /// `Bearer` for `Auth::Bearer`: the access token (replaces the previous one).
    fn set_bearer(&mut self, _token: &Secret) {}
    /// Forgets both credentials.
    fn forget(&mut self) {}
    /// Drops the TLS connection.
    fn close(&mut self) {}
    /// The internal heap one new TLS client took up to its first request, when the last send opened one.
    fn opened(&mut self) -> Option<u32> {
        None
    }
}

/// Why an order fails before or instead of a conversation: the class and the last status, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault {
    pub class: Class,
    pub status: Option<u16>,
}

impl Fault {
    pub const TRY_AGAIN: Fault = Fault {
        class: Class::TRY_AGAIN,
        status: None,
    };

    pub const fn problem(problem: Problem) -> Fault {
        Fault {
            class: Class::Problem(problem),
            status: None,
        }
    }
}

/// Where a read ended (what [`ConnReply::ReadDone`] carries besides the refusals).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ReadEnd {
    /// The position the next read starts from.
    pub cursor: Option<ReadCursor>,
    /// The read listed every live item (a delete may be concluded from it).
    pub full: bool,
    /// The lines that replace the state's margin (Graph's events beyond the window); `None` for a kind that keeps none.
    pub margin: Option<Vec<String>>,
}

impl std::fmt::Debug for ReadEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ReadEnd(cursor: {}, full: {}, margin: {})",
            self.cursor.is_some(),
            self.full,
            self.margin.as_ref().map_or(0, Vec::len)
        )
    }
}

/// A conversation that reads: it yields `Step::Items` and tells where it stands.
pub trait Reading: Conversation + Send {
    /// The position after the last batch yielded (a kind that can continue an unfinished read), stored with the batch.
    fn resume(&self) -> Option<ReadCursor> {
        None
    }
    /// After `Step::Done`: the read's end.
    fn finished(&mut self) -> ReadEnd;
    /// The lines of a full listing that came since the last call (CalDAV: address and `ETag`), for the card's unfinished
    /// listing; the driver hands them on as `Listed` before the batch they came with.
    fn take_listed(&mut self) -> Vec<Seen> {
        Vec::new()
    }
}

/// A conversation that lists the account's calendars or lists.
pub trait Listing: Conversation {
    /// After `Step::Done`: the lists, or why there are none.
    fn lists(&mut self) -> Result<Vec<RemoteList>, Fault>;
}

/// What a kind offers the driver. The settings and the secret of a slot are the implementor's (the executor hands them
/// to the thread with the order); the driver knows the slot only.
pub trait Provider {
    /// The kind of the connection in `slot`, `None` when it is not connected.
    fn kind(&self, slot: Slot) -> Option<Kind>;
    /// The hosts the connection may talk to (`Hosts::of`).
    fn hosts(&self, slot: Slot) -> Option<Hosts>;
    /// Called when an order is for another slot than the one served before: sets the credentials the slot's requests
    /// need on the carrier (Basic for CalDAV; an OAuth kind keeps its access token if it holds one).
    fn enter(&mut self, _slot: Slot, _net: &mut dyn Carrier) -> Result<(), Fault> {
        Ok(())
    }
    /// A fresh access token if none is held (an OAuth kind); the default is for a kind that signs in with a password.
    fn refresh(&mut self, _slot: Slot, _net: &mut dyn Carrier) -> Result<(), Fault> {
        Ok(())
    }
    fn push(&mut self, _slot: Slot, _puts: Puts) -> Option<Box<dyn Conversation>> {
        None
    }
    fn read(&mut self, _slot: Slot, _ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        None
    }
    fn fetch(&mut self, _slot: Slot, _hrefs: &[String]) -> Option<Box<dyn Reading>> {
        None
    }
    fn list(&mut self, _slot: Slot) -> Option<Box<dyn Listing>> {
        None
    }
    fn revoke(&mut self, _slot: Slot) -> Option<Box<dyn Conversation>> {
        None
    }
    /// The provider of the sign-in waiting to be redeemed in `slot` (the row does not exist yet), `None` when none waits.
    fn signing(&self, _slot: Slot) -> Option<Kind> {
        None
    }
    /// Redeems the waiting sign-in's code. A failure to try again keeps the code for the next try; any other answer
    /// forgets it.
    fn redeem(&mut self, _slot: Slot, _net: &mut dyn Carrier) -> Result<Redeemed, Fault> {
        Err(Fault::TRY_AGAIN)
    }
    /// A renewed refresh token the last `refresh` got, handed over once to be stored.
    fn rotated(&mut self, _slot: Slot) -> Option<Secret> {
        None
    }
    /// A new access token after the API refused the one held (`401`); `None` for a kind that has no access token to renew.
    fn renew(&mut self, _slot: Slot, _net: &mut dyn Carrier) -> Option<Result<(), Fault>> {
        None
    }
}

/// What the requests of one order cost so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tally {
    requests: u32,
    status: Option<u16>,
    bytes: u64,
    took: u64,
    heap: Option<u32>,
}

/// A [`Carrier`] that counts what passes through it. The answer's pieces are counted as they arrive and handed on.
struct Meter<'a> {
    net: &'a mut dyn Carrier,
    clock: &'a dyn Clock,
    tally: Tally,
}

struct Count<'a> {
    answer: &'a mut dyn Answer,
    status: Option<u16>,
    bytes: u64,
}

impl Answer for Count<'_> {
    fn head(&mut self, head: &Head) -> Flow {
        self.status = Some(head.status);
        self.answer.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.bytes += bytes.len() as u64;
        pause::point();
        self.answer.piece(bytes)
    }
}

impl Transport for Meter<'_> {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let begun = self.clock.now();
        let mut count = Count {
            answer,
            status: None,
            bytes: 0,
        };
        let sent = self.net.send(request, &mut count);
        let (status, heard) = (count.status, count.bytes);
        let tally = &mut self.tally;
        tally.requests += 1;
        tally.status = status;
        tally.bytes += REQUEST_HEAD_BYTES + request.body().len() as u64 + heard;
        tally.took += self.clock.now().saturating_since(begun).get();
        tally.heap = tally.heap.or(self.net.opened());
        sent
    }
}

impl Carrier for Meter<'_> {
    fn set_basic(&mut self, user: &str, password: &Secret) {
        self.net.set_basic(user, password);
    }

    fn set_bearer(&mut self, token: &Secret) {
        self.net.set_bearer(token);
    }

    fn forget(&mut self) {
        self.net.forget();
    }

    fn close(&mut self) {
        self.net.close();
    }

    fn opened(&mut self) -> Option<u32> {
        self.net.opened()
    }
}

/// The read in flight between a `Read` and its `ReadDone`.
struct Active {
    slot: Slot,
    reading: Box<dyn Reading>,
    refused: Vec<Refusal>,
    /// The batch (or the end) that waits behind the `Listed` lines that came with it.
    stash: Option<Run>,
}

/// How a conversation's run to its next report ended.
enum Run {
    /// `Done` came.
    Done,
    /// A batch of items.
    Items(super::conv::Batch),
    /// A failure that ends this try.
    Failed(Class),
    /// `held` said so.
    Held,
}

/// Runs one conversation at a time (see the module).
#[derive(Default)]
pub struct Driver {
    served: Option<Slot>,
    active: Option<Active>,
    /// The row's access token was renewed after a `401` and no order has been answered since: a second `401` is the
    /// provider's refusal of the sign-in.
    renewed: [bool; 2],
}

impl Driver {
    pub fn new() -> Driver {
        Driver::default()
    }

    /// A read is waiting for its `Next`.
    pub fn is_reading(&self) -> bool {
        self.active.is_some()
    }

    /// Runs `order`; every report goes to `out`, in order. `held` is asked between steps.
    pub fn order(
        &mut self,
        order: &ConnOrder,
        provider: &mut dyn Provider,
        net: &mut dyn Carrier,
        clock: &dyn Clock,
        held: &dyn Fn() -> bool,
        out: &mut dyn FnMut(ConnReply),
    ) {
        let slot = order.slot();
        if let ConnOrder::Close { .. } = order {
            self.active = None;
            self.served = None;
            self.renewed = [false; 2];
            net.close();
            return out(ConnReply::Closed(slot));
        }
        if let ConnOrder::Redeem { .. } = order {
            return self.redeem(slot, provider, net, clock, held, out);
        }
        let (Some(kind), Some(hosts)) = (provider.kind(slot), provider.hosts(slot)) else {
            return out(failed(slot, Fault::TRY_AGAIN));
        };
        let mut meter = Meter {
            net,
            clock,
            tally: Tally::default(),
        };
        let mut replies = Vec::new();
        let mut collect = |reply| replies.push(reply);
        let mut job = Job {
            slot,
            kind,
            hosts: &hosts,
            held,
            meter: &mut meter,
            out: &mut collect,
        };
        self.serve(order, provider, &mut job);
        self.renewing(
            order,
            provider,
            (kind, &hosts, held),
            &mut meter,
            &mut replies,
        );
        replies.into_iter().for_each(out);
    }

    fn serve(&mut self, order: &ConnOrder, provider: &mut dyn Provider, job: &mut Job<'_, '_>) {
        let slot = job.slot;
        if self.served != Some(slot) {
            if let Err(fault) = provider.enter(slot, &mut *job.meter) {
                return job.fail(WireOp::Refresh, fault);
            }
            self.served = Some(slot);
        }
        match order {
            ConnOrder::Refresh { .. } => job.refresh(provider),
            ConnOrder::Push { puts, .. } => job.push(provider.push(slot, puts.clone())),
            ConnOrder::Read { ask, .. } => {
                self.active = None;
                self.start(slot, provider.read(slot, ask), job);
            }
            ConnOrder::Fetch { hrefs, .. } => {
                self.active = None;
                self.start(slot, provider.fetch(slot, hrefs), job);
            }
            ConnOrder::Next { .. } => self.next(job),
            ConnOrder::List { .. } => job.list(provider.list(slot)),
            ConnOrder::Revoke { .. } => job.revoke(provider.revoke(slot)),
            ConnOrder::Close { .. } | ConnOrder::Redeem { .. } => {}
        }
    }

    /// A `401` from the API of a kind with an access token is answered with a new one, once: the order's failure becomes
    /// a try-again, so the phase repeats the order with the new token. A `401` after a renewal and before any answer is
    /// the provider's refusal of the sign-in (the table's problem *revoked*), and so is a renewal the provider refuses.
    fn renewing(
        &mut self,
        order: &ConnOrder,
        provider: &mut dyn Provider,
        (kind, hosts, held): (Kind, &Hosts, &dyn Fn() -> bool),
        meter: &mut Meter<'_>,
        replies: &mut Vec<ConnReply>,
    ) {
        let slot = order.slot();
        let seen = &mut self.renewed[slot.number() as usize - 1];
        if matches!(order, ConnOrder::Refresh { .. }) || replies.is_empty() {
            return;
        }
        if !replies.last().is_some_and(unauthorized) || std::mem::take(seen) {
            *seen = false;
            return;
        }
        let Some(renewed) = provider.renew(slot, &mut *meter) else {
            return;
        };
        let mut extra = Vec::new();
        let mut collect = |reply| extra.push(reply);
        let mut job = Job {
            slot,
            kind,
            hosts,
            held,
            meter,
            out: &mut collect,
        };
        let class = match renewed {
            Ok(()) => {
                job.report(WireOp::Refresh, 0, Class::Ok);
                if let Some(renewed) = provider.rotated(slot) {
                    job.reply(ConnReply::Rotated {
                        slot,
                        refresh: wrapped(&renewed),
                    });
                }
                *seen = true;
                Class::TRY_AGAIN
            }
            Err(fault) => {
                job.report(WireOp::Refresh, 0, fault.class);
                fault.class
            }
        };
        let last = replies.pop();
        replies.extend(extra);
        replies.extend(last.map(|reply| with_class(reply, class)));
    }

    /// The sign-in's code is redeemed before the row exists, so the order needs no row: the provider is the waiting
    /// sign-in's.
    fn redeem(
        &mut self,
        slot: Slot,
        provider: &mut dyn Provider,
        net: &mut dyn Carrier,
        clock: &dyn Clock,
        held: &dyn Fn() -> bool,
        out: &mut dyn FnMut(ConnReply),
    ) {
        let (Some(kind), true) = (provider.signing(slot), !held()) else {
            return out(failed(slot, Fault::TRY_AGAIN));
        };
        let Some(hosts) = Hosts::provider(kind) else {
            return out(failed(slot, Fault::problem(Problem::Server)));
        };
        let mut meter = Meter {
            net,
            clock,
            tally: Tally::default(),
        };
        let mut job = Job {
            slot,
            kind,
            hosts: &hosts,
            held,
            meter: &mut meter,
            out,
        };
        match provider.redeem(slot, &mut *job.meter) {
            Ok(Redeemed::Signed {
                connect,
                refresh,
                label,
            }) => {
                job.report(WireOp::Redeem, 0, Class::Ok);
                job.reply(ConnReply::Redeemed {
                    slot,
                    connect,
                    refresh: wrapped(&refresh),
                    label,
                });
            }
            Ok(Redeemed::Refused(why)) => {
                job.report(WireOp::Redeem, 0, Class::Problem(Problem::Revoked));
                job.reply(ConnReply::SignRefused { slot, why });
            }
            Err(fault) => job.fail(WireOp::Redeem, fault),
        }
    }

    fn start(&mut self, slot: Slot, reading: Option<Box<dyn Reading>>, job: &mut Job<'_, '_>) {
        let Some(reading) = reading else {
            return job.fail(WireOp::Read, Fault::TRY_AGAIN);
        };
        self.active = Some(Active {
            slot,
            reading,
            refused: Vec::new(),
            stash: None,
        });
        self.next(job);
    }

    /// Reads on to the next batch or the end.
    fn next(&mut self, job: &mut Job<'_, '_>) {
        let Some(active) = self.active.as_mut().filter(|a| a.slot == job.slot) else {
            return job.fail(WireOp::Read, Fault::TRY_AGAIN);
        };
        let (ran, stashed) = match active.stash.take() {
            Some(ran) => (ran, true),
            None => {
                let refused = |refused| active.refused.push(refused);
                (job.run(&mut *active.reading, refused, |_| {}), false)
            }
        };
        if !stashed && matches!(ran, Run::Items(_) | Run::Done) {
            let lines = active.reading.take_listed();
            if !lines.is_empty() {
                // the requests so far made the batch that waits: the numbers carry its size
                let items = match &ran {
                    Run::Items(batch) => batch.len() as u32,
                    _ => 0,
                };
                active.stash = Some(ran);
                job.report(WireOp::Read, items, Class::Ok);
                return job.reply(ConnReply::Listed {
                    slot: job.slot,
                    lines,
                });
            }
        }
        match ran {
            Run::Items(batch) => {
                let resume = active.reading.resume();
                let items = batch.len() as u32;
                job.report(WireOp::Read, items, Class::Ok);
                job.reply(ConnReply::Items {
                    slot: job.slot,
                    batch,
                    resume,
                });
            }
            Run::Done => {
                let ReadEnd {
                    cursor,
                    full,
                    margin,
                } = active.reading.finished();
                let refused = std::mem::take(&mut active.refused);
                self.active = None;
                job.report(WireOp::Read, 0, Class::Ok);
                job.reply(ConnReply::ReadDone {
                    slot: job.slot,
                    cursor,
                    full,
                    refused,
                    margin,
                });
            }
            Run::Failed(class) => {
                self.active = None;
                job.fail(WireOp::Read, fault_of(class, job.meter.tally.status));
            }
            Run::Held => self.active = None,
        }
    }
}

/// One order's working parts.
struct Job<'a, 'm> {
    slot: Slot,
    kind: Kind,
    hosts: &'a Hosts,
    held: &'a dyn Fn() -> bool,
    meter: &'a mut Meter<'m>,
    out: &'a mut dyn FnMut(ConnReply),
}

fn failed(slot: Slot, fault: Fault) -> ConnReply {
    ConnReply::Failed {
        slot,
        class: fault.class,
        status: fault.status,
    }
}

/// The API refused the access token: the failure the table makes the problem *revoked* with status `401`.
fn unauthorized(reply: &ConnReply) -> bool {
    matches!(
        reply,
        ConnReply::Failed {
            class: Class::Problem(Problem::Revoked),
            status: Some(401),
            ..
        } | ConnReply::Pushed {
            end: Class::Problem(Problem::Revoked),
            status: Some(401),
            ..
        }
    )
}

/// The reply with the class its failure came to.
fn with_class(reply: ConnReply, class: Class) -> ConnReply {
    match reply {
        ConnReply::Failed { slot, status, .. } => ConnReply::Failed {
            slot,
            class,
            status,
        },
        ConnReply::Pushed {
            slot,
            settle,
            status,
            ..
        } => ConnReply::Pushed {
            slot,
            settle,
            end: class,
            status,
        },
        other => other,
    }
}

/// A failure that ends a try is a try-again or a problem; anything else a conversation says is a try-again.
fn fault_of(class: Class, status: Option<u16>) -> Fault {
    let class = match class {
        Class::TryAgain { .. } | Class::Problem(_) => class,
        Class::Ok | Class::ItemRefused(_) => Class::TRY_AGAIN,
    };
    Fault { class, status }
}

impl Job<'_, '_> {
    fn reply(&mut self, reply: ConnReply) {
        (self.out)(reply);
    }

    /// The numbers of the requests since the last report, just before the reply they belong to.
    fn report(&mut self, op: WireOp, items: u32, class: Class) {
        let tally = std::mem::take(&mut self.meter.tally);
        if tally.requests == 0 {
            return;
        }
        (self.out)(ConnReply::Wire(Wire {
            slot: self.slot,
            kind: self.kind,
            op,
            status: tally.status,
            items,
            bytes: tally.bytes,
            took: Millis::new(tally.took),
            class,
            heap: tally.heap,
        }));
    }

    fn fail(&mut self, op: WireOp, fault: Fault) {
        self.report(op, 0, fault.class);
        let reply = failed(self.slot, fault);
        self.reply(reply);
    }

    /// Steps `conv` until a report is due: sends its requests, hands refused and pushed items on.
    fn run(
        &mut self,
        conv: &mut dyn Conversation,
        mut refused: impl FnMut(Refusal),
        mut pushed: impl FnMut(super::conv::Pushed),
    ) -> Run {
        loop {
            pause::point();
            if (self.held)() {
                return Run::Held;
            }
            match conv.step() {
                Step::Send(request) => {
                    if (self.held)() {
                        return Run::Held;
                    }
                    exchange(conv, self.hosts, &mut *self.meter, &request);
                }
                Step::Items(batch) => return Run::Items(batch),
                Step::Pushed(p) => pushed(p),
                Step::Refused(r) => refused(r),
                Step::Failed(class) => return Run::Failed(class),
                Step::Done => return Run::Done,
            }
        }
    }

    fn refresh(&mut self, provider: &mut dyn Provider) {
        let slot = self.slot;
        match provider.refresh(slot, &mut *self.meter) {
            Ok(()) => {
                self.report(WireOp::Refresh, 0, Class::Ok);
                if let Some(renewed) = provider.rotated(slot) {
                    self.reply(ConnReply::Rotated {
                        slot,
                        refresh: wrapped(&renewed),
                    });
                }
                self.reply(ConnReply::Refreshed(slot));
            }
            Err(fault) => self.fail(WireOp::Refresh, fault),
        }
    }

    fn push(&mut self, conversation: Option<Box<dyn Conversation>>) {
        let Some(mut conv) = conversation else {
            return self.fail(WireOp::Push, Fault::TRY_AGAIN);
        };
        let mut settle = Settle::default();
        let (mut confirmed, mut refusals) = (Vec::new(), Vec::new());
        let ran = self.run(&mut *conv, |r| refusals.push(r), |p| confirmed.push(p));
        settle.confirmed = confirmed;
        settle.refused = refusals;
        let sent = u32::try_from(settle.confirmed.len() + settle.refused.len()).unwrap_or(u32::MAX);
        let end = match ran {
            Run::Done | Run::Items(_) => Class::Ok,
            Run::Failed(class) => fault_of(class, None).class,
            Run::Held => return,
        };
        let status = self.meter.tally.status;
        self.report(WireOp::Push, sent, end);
        self.reply(ConnReply::Pushed {
            slot: self.slot,
            settle,
            end,
            status,
        });
    }

    fn list(&mut self, conversation: Option<Box<dyn Listing>>) {
        let Some(mut conv) = conversation else {
            return self.fail(WireOp::Read, Fault::TRY_AGAIN);
        };
        match self.run(&mut *conv, |_| {}, |_| {}) {
            Run::Done | Run::Items(_) => match conv.lists() {
                Ok(lists) => {
                    let n = u32::try_from(lists.len()).unwrap_or(u32::MAX);
                    self.report(WireOp::Read, n, Class::Ok);
                    self.reply(ConnReply::Lists {
                        slot: self.slot,
                        lists,
                    });
                }
                Err(fault) => self.fail(WireOp::Read, fault),
            },
            Run::Failed(class) => self.fail(WireOp::Read, fault_of(class, self.meter.tally.status)),
            Run::Held => {}
        }
    }

    /// A disconnect does not wait for the provider: whatever the revoke came to, it is reported as tried.
    fn revoke(&mut self, conversation: Option<Box<dyn Conversation>>) {
        let class = match conversation {
            Some(mut conv) => match self.run(&mut *conv, |_| {}, |_| {}) {
                Run::Failed(class) => fault_of(class, None).class,
                Run::Held => return,
                Run::Done | Run::Items(_) => Class::Ok,
            },
            // a kind with nothing to take back (CalDAV) is done
            None => Class::Ok,
        };
        self.report(WireOp::Revoke, 0, class);
        self.reply(ConnReply::Revoked(self.slot));
    }
}
