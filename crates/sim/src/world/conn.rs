// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' `tx` thread in the `World`: a [`ConnOrder`] becomes an order
//! to the row's [`FakeRemote`] (`remotes[slot]`), the conversation it hands out is run step by step, and each step is the
//! thread's `TxEvent::Conn` after the time the call takes (`Talk::after`; the next steps of a read follow a millisecond
//! after the `Next` that asked for them). The one TLS client is the connector's (`TxClient::Conn`, opened by the first
//! order and dropped by `Close` or `Hold`), so `tls.peak()` stays at one (never beside the outlet's or the
//! transcription's). A `Hold` drops the request in flight and its answer; the other side has acted already. Each request
//! also reports its numbers (`ConnReply::Wire`) just before its reply: the time is the call's delay, the bytes a
//! stand-in (`WIRE_BASE` and `WIRE_ITEM`), the status none.
//!
//! A row of `Kind::CalDav` with a `World.dav` is served the way the board serves it instead: the real `Driver` runs the
//! order's conversations (`connect::caldav`) over the `FakeDav`, the replies carry the numbers of the requests it made, and
//! each reply is delivered after the virtual time the requests took (the server's delay of each, one millisecond at least).
//! The other side has acted by the time the order is given, whether or not the device hears the answer.

use std::cell::Cell;

use nota_core::app::TxEvent;
use nota_core::connect::caldav::{self, Layout, Setup};
use nota_core::connect::conv::{
    Answer, Class, Conversation as _, Hosts, Refusal, Request, Step, Transport,
};
use nota_core::connect::phase::{ConnOrder, ConnReply, Puts, ReadAsk, Settle};
use nota_core::connect::run::{Carrier, Driver, Listing, Provider, Reading};
use nota_core::connect::{ConnSettings, Kind, ReadCursor, Slot, Wire, WireOp};
use nota_core::ports::Clock;
use nota_core::transcribe::answer::NetKind;
use nota_core::{Millis, UnixSecs};

use super::{Event, TxClient, World};
use crate::connect::{Order, Talk, TokenCall};

/// The delay of a refresh and of the close, on the virtual clock.
const SMALL: Millis = Millis::new(20);
/// From a `Next` to the next step of the read in flight.
const STEP: Millis = Millis::new(1);

/// The bytes a request is reported to take on the wire: the headers and the framing, and each item.
const WIRE_BASE: u64 = 400;
const WIRE_ITEM: u64 = 180;

/// The conversation of the order in flight.
pub(super) struct Conversation {
    slot: Slot,
    talk: Talk,
    refused: Vec<Refusal>,
    push: bool,
}

impl World {
    /// The `tx` thread's part of a connector's order.
    pub(super) fn conn_order(&mut self, order: &ConnOrder) {
        let now = self.now();
        let slot = order.slot();
        if let ConnOrder::Redeem { .. } = order {
            if let Some(signing) = self.app.conn_signing(self.google_secret.clone()) {
                self.tokens.begin(signing);
            }
        }
        if self.serves_by_graph(order) {
            return self.conn_graph(order);
        }
        if self.serves_by_google(order) {
            return self.conn_google(order);
        }
        if self.serves_by_dav(slot) {
            return self.conn_dav(order);
        }
        match order {
            ConnOrder::Refresh { .. } => self.conn_token(slot, TokenCall::Refresh),
            ConnOrder::Redeem { .. } => self.conn_token(slot, TokenCall::Redeem),
            ConnOrder::Revoke { .. } => self.conn_token(slot, TokenCall::Revoke),
            ConnOrder::Push { puts, .. } => {
                self.tx_client_for(TxClient::Conn);
                let puts = puts.iter().filter_map(Result::ok).collect();
                let talk = self.remote(slot).serve(now, &Order::Push(puts));
                self.conversation = Some(Conversation {
                    slot,
                    talk,
                    refused: Vec::new(),
                    push: true,
                });
                self.conn_step(true);
            }
            ConnOrder::Read { ask, .. } => {
                self.tx_client_for(TxClient::Conn);
                let order = Order::Read {
                    cursor: ask.cursor.as_ref().and_then(|c| c.token.clone()),
                    list: ask.list.clone(),
                };
                let talk = self.remote(slot).serve(now, &order);
                self.conversation = Some(Conversation {
                    slot,
                    talk,
                    refused: Vec::new(),
                    push: false,
                });
                self.conn_step(true);
            }
            ConnOrder::Next { .. } => self.conn_step(false),
            ConnOrder::Fetch { .. } | ConnOrder::List { .. } => {
                self.conn_reply(now.saturating_add(SMALL), order.not_run());
            }
            ConnOrder::Close { .. } => {
                self.conversation = None;
                self.tokens.forget(slot);
                if self.tx_client == Some(TxClient::Conn) {
                    self.drop_tx_client();
                }
                self.conn_reply(now.saturating_add(SMALL), ConnReply::Closed(slot));
            }
        }
    }

    /// A token request against the generic other side (`Call::Token` of its script): the reply a board would give for it.
    fn conn_token(&mut self, slot: Slot, call: TokenCall) {
        self.tx_client_for(TxClient::Conn);
        let now = self.now();
        let mut talk = self.remote(slot).serve(now, &Order::Token(call));
        let at = now.saturating_add(talk.after().max(SMALL));
        let class = match talk.step() {
            Step::Failed(class) => class,
            _ => Class::Ok,
        };
        let op = match call {
            TokenCall::Redeem => WireOp::Redeem,
            TokenCall::Refresh => WireOp::Refresh,
            TokenCall::Revoke => WireOp::Revoke,
        };
        self.conn_wire(at, slot, op, 0, class);
        let reply = match (call, class) {
            (TokenCall::Revoke, _) => ConnReply::Revoked(slot),
            (TokenCall::Refresh, Class::Ok) => ConnReply::Refreshed(slot),
            (TokenCall::Redeem, Class::Ok) => match self.tokens.connect() {
                Some(connect) => {
                    self.tokens.end_signing();
                    ConnReply::Redeemed {
                        slot,
                        connect,
                        refresh: nota_core::settings::Secret::new(format!(
                            "refresh-{}",
                            self.remote(slot).requests().len()
                        )),
                        label: Some("alice@example.test".to_owned()),
                    }
                }
                None => failed_reply(slot, Class::TRY_AGAIN),
            },
            (call, class) => {
                if call == TokenCall::Redeem && matches!(class, Class::Problem(_)) {
                    self.tokens.end_signing();
                }
                failed_reply(slot, class)
            }
        };
        self.conn_reply(at, reply);
    }

    /// A capture in web mode drops the request in flight, its answer and the connection; the thread says nothing.
    pub(super) fn conn_hold(&mut self) {
        self.pending
            .retain(|(_, due)| !matches!(due, super::Due::Event(Event::Tx(TxEvent::Conn(_)))));
        self.conversation = None;
        self.driver = Driver::new();
        if self.tx_client == Some(TxClient::Conn) {
            self.drop_tx_client();
        }
    }

    /// The row is a CalDAV one and a server is attached.
    fn serves_by_dav(&self, slot: Slot) -> bool {
        self.dav.is_some()
            && self.conn_settings[usize::from(slot.number()) - 1]
                .as_ref()
                .is_some_and(|settings| settings.kind == Kind::CalDav)
    }

    /// One order through the board's driver over the `FakeDav`.
    fn conn_dav(&mut self, order: &ConnOrder) {
        let now = self.now();
        let closing = matches!(order, ConnOrder::Close { .. });
        if !closing {
            self.tx_client_for(TxClient::Conn);
        }
        let mut rows = self.dav_rows();
        let Some(mut dav) = self.dav.take() else {
            return;
        };
        let spent = Cell::new(0);
        let mut replies = Vec::new();
        self.driver.order(
            order,
            &mut rows,
            &mut Timed {
                dav: &mut dav,
                spent: &spent,
            },
            &Ticker(&spent),
            &|| false,
            &mut |reply| replies.push((spent.get(), reply)),
        );
        self.dav = Some(dav);
        for (took, reply) in replies {
            let at =
                now.saturating_add(Millis::new(if closing { SMALL.get() } else { took.max(1) }));
            self.conn_reply(at, reply);
        }
        if closing {
            self.conversation = None;
            if self.tx_client == Some(TxClient::Conn) {
                self.drop_tx_client();
            }
        }
    }

    /// What the executor reads for the rows when it hands an order over: the settings, the zone, the clock, where the
    /// items of each row live.
    fn dav_rows(&self) -> Rows {
        let row = |slot: Slot| {
            let settings = self.conn_settings[usize::from(slot.number()) - 1].clone()?;
            let layout = self
                .app
                .conn_state(slot)
                .map(|state| caldav::layout_of(slot, state))
                .unwrap_or_default();
            Some((settings, layout))
        };
        Rows {
            rows: [row(Slot::Cal), row(Slot::Task)],
            zone: self.app.zone_name().to_owned(),
            now: self.utc_now().unwrap_or(UnixSecs::new(0)),
        }
    }

    pub(super) fn conn_reply(&mut self, at: Millis, reply: ConnReply) {
        self.schedule(at, Event::Tx(TxEvent::Conn(reply)));
    }

    /// The numbers of the request that ends at `at`, delivered just before its reply.
    pub(super) fn conn_wire(
        &mut self,
        at: Millis,
        slot: Slot,
        op: WireOp,
        items: u32,
        class: Class,
    ) {
        let Some(kind) = self.conn_settings[usize::from(slot.number()) - 1]
            .as_ref()
            .map(|settings| settings.kind)
        else {
            return;
        };
        let wire = Wire {
            slot,
            kind,
            op,
            status: None,
            items,
            bytes: WIRE_BASE + WIRE_ITEM * u64::from(items),
            took: at.saturating_since(self.now()),
            class,
            heap: None,
        };
        self.conn_reply(at, ConnReply::Wire(wire));
    }

    /// The next reply of the conversation: a push answers whole, a read one batch at a time.
    fn conn_step(&mut self, first: bool) {
        let Some(mut run) = self.conversation.take() else {
            return;
        };
        let at = self
            .now()
            .saturating_add(if first { run.talk.after() } else { STEP });
        let slot = run.slot;
        if run.push {
            let reply = push_reply(slot, &mut run.talk);
            if let ConnReply::Pushed { settle, end, .. } = &reply {
                let sent = settle.confirmed.len() + settle.refused.len();
                self.conn_wire(at, slot, WireOp::Push, sent as u32, *end);
            }
            return self.conn_reply(at, reply);
        }
        loop {
            match run.talk.step() {
                Step::Items(batch) => {
                    let resume = resume_after(&batch);
                    self.conn_wire(at, slot, WireOp::Read, batch.len() as u32, Class::Ok);
                    let reply = ConnReply::Items {
                        slot,
                        batch,
                        resume,
                    };
                    self.conversation = Some(run);
                    return self.conn_reply(at, reply);
                }
                Step::Refused(refusal) => run.refused.push(refusal),
                Step::Pushed(_) | Step::Send(_) => {}
                Step::Failed(class) => {
                    self.conn_wire(at, slot, WireOp::Read, 0, class);
                    let reply = ConnReply::Failed {
                        slot,
                        class,
                        status: None,
                    };
                    return self.conn_reply(at, reply);
                }
                Step::Done => {
                    // a keyless remote (Google Tasks) has a cursor that names the time the read began, as Google's does
                    let since = self.remotes[usize::from(slot.number()) - 1]
                        .keyless
                        .then(|| self.utc_now().map(UnixSecs::get))
                        .flatten();
                    let reply = ConnReply::ReadDone {
                        slot,
                        cursor: run.talk.cursor().map(|token| ReadCursor {
                            token: Some(token.to_owned()),
                            page: None,
                            since,
                        }),
                        full: run.talk.full(),
                        refused: run.refused,
                        margin: None,
                    };
                    return self.conn_reply(at, reply);
                }
            }
        }
    }
}

fn failed_reply(slot: Slot, class: Class) -> ConnReply {
    ConnReply::Failed {
        slot,
        class,
        status: None,
    }
}

/// Where a read stands after `batch`: the fake's feed is ordered by version (`v<n>`), so the position is `c<n>` of the last
/// item, which is what a provider that can continue an unfinished read gives (Graph's `nextLink`, Google's `pageToken`).
fn resume_after(batch: &nota_core::connect::conv::Batch) -> Option<ReadCursor> {
    let last = batch.iter().filter_map(Result::ok).last()?;
    let n: u64 = last.link.version.strip_prefix('v')?.parse().ok()?;
    Some(ReadCursor {
        token: Some(format!("c{n}")),
        page: None,
        since: None,
    })
}

/// A push's whole answer: what the other side confirmed and refused, and how the call ended.
fn push_reply(slot: Slot, talk: &mut Talk) -> ConnReply {
    let mut settle = Settle::default();
    let end = loop {
        match talk.step() {
            Step::Pushed(pushed) => settle.confirmed.push(pushed),
            Step::Refused(refusal) => settle.refused.push(refusal),
            Step::Failed(class) => break class,
            Step::Done => break Class::Ok,
            Step::Items(_) | Step::Send(_) => {}
        }
    };
    ConnReply::Pushed {
        slot,
        settle,
        end,
        status: None,
    }
}

/// The CalDAV arms of the firmware's `Provider` over what the application held when the order was given.
struct Rows {
    rows: [Option<(ConnSettings, Layout)>; 2],
    zone: String,
    now: UnixSecs,
}

impl Rows {
    fn row(&self, slot: Slot) -> Option<&(ConnSettings, Layout)> {
        self.rows[usize::from(slot.number()) - 1].as_ref()
    }

    fn setup(&self, slot: Slot) -> Option<Setup> {
        let (settings, layout) = self.row(slot)?;
        Setup::new(slot, settings, layout.clone(), &self.zone, self.now)
    }
}

impl Provider for Rows {
    fn kind(&self, slot: Slot) -> Option<Kind> {
        self.row(slot).map(|(settings, _)| settings.kind)
    }

    fn hosts(&self, slot: Slot) -> Option<Hosts> {
        Hosts::of(&self.row(slot)?.0, None).ok()
    }

    fn push(
        &mut self,
        slot: Slot,
        puts: Puts,
    ) -> Option<Box<dyn nota_core::connect::conv::Conversation>> {
        Some(caldav::push(&self.setup(slot)?, puts))
    }

    fn read(&mut self, slot: Slot, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        caldav::read(&self.setup(slot)?, ask)
    }

    fn list(&mut self, slot: Slot) -> Option<Box<dyn Listing>> {
        caldav::lists(&self.setup(slot)?)
    }
}

/// The server as the driver's carrier: each request takes the time the server says, on the order's own clock.
struct Timed<'a> {
    dav: &'a mut crate::connect::FakeDav,
    spent: &'a Cell<u64>,
}

impl Transport for Timed<'_> {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let sent = self.dav.send(request, answer);
        self.spent
            .set(self.spent.get() + self.dav.last_after().get().max(1));
        sent
    }
}

impl Carrier for Timed<'_> {}

/// The time the order's requests took so far.
struct Ticker<'a>(&'a Cell<u64>);

impl Clock for Ticker<'_> {
    fn now(&self) -> Millis {
        Millis::new(self.0.get())
    }
}
