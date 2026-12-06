// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Microsoft's rows in the `World`: the `tx` thread's orders for a row of
//! `Kind::Microsoft`, and for a sign-in for Microsoft that has no row yet, run through the board's `Driver` over a `FakeGraph`
//! (`World.graph`): the code redeemed, the access token renewed (a renewed refresh token handed to the application), the calendars
//! listed and, for the Calendar row, `connect::graph`'s pushes and reads. The Tasks row's conversations answer `None` until they are
//! built (the order fails to try again). The `Provider` here is a copy of the firmware's arms over what the application held when
//! the order was given, as `Rows` is for CalDAV; each reply is delivered after the virtual time the requests took.

use std::cell::Cell;

use nota_core::connect::conv::{Answer, Conversation, Hosts, Request, Transport};
use nota_core::connect::graph;
use nota_core::connect::oauth::{unwrapped, Redeemed, Registration, Tokens};
use nota_core::connect::phase::{ConnOrder, Puts, ReadAsk};
use nota_core::connect::run::{Carrier, Fault, Listing, Provider, Reading};
use nota_core::connect::{ConnSettings, ConnState, Kind, Secret, Slot};
use nota_core::ports::Clock;
use nota_core::transcribe::answer::NetKind;
use nota_core::{Millis, UnixSecs};

use super::{TxClient, World};
use crate::connect::FakeGraph;

const SMALL: Millis = Millis::new(20);

/// One row as the application held it.
struct Row {
    settings: ConnSettings,
    state: ConnState,
    /// The row's own secret, or its owner's (a Tasks row on the Calendar row's account).
    secret: Option<Secret>,
}

impl World {
    /// The order is for a Microsoft row, or for a sign-in for Microsoft, and a `FakeGraph` is attached.
    pub(super) fn serves_by_graph(&self, order: &ConnOrder) -> bool {
        if self.graph.is_none() {
            return false;
        }
        if let ConnOrder::Redeem { .. } = order {
            return self.tokens.signing_kind() == Some(Kind::Microsoft);
        }
        self.conn_settings[usize::from(order.slot().number()) - 1]
            .as_ref()
            .is_some_and(|settings| settings.kind == Kind::Microsoft)
    }

    /// One order through the board's driver over the `FakeGraph`.
    pub(super) fn conn_graph(&mut self, order: &ConnOrder) {
        let now = self.now();
        let closing = matches!(order, ConnOrder::Close { .. });
        if !closing {
            self.tx_client_for(TxClient::Conn);
        }
        let Some(mut graph) = self.graph.take() else {
            return;
        };
        let mut tokens = std::mem::take(&mut self.tokens);
        let mut rows = self.graph_rows(&mut tokens);
        let spent = Cell::new(0);
        let mut replies = Vec::new();
        self.driver.order(
            order,
            &mut rows,
            &mut Timed {
                graph: &mut graph,
                spent: &spent,
            },
            &Ticker(&spent),
            &|| false,
            &mut |reply| replies.push((spent.get(), reply)),
        );
        drop(rows);
        if closing {
            tokens.forget(order.slot());
        }
        self.tokens = tokens;
        self.graph = Some(graph);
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

    fn graph_rows<'a>(&self, tokens: &'a mut Tokens) -> GraphRows<'a> {
        let row = |slot: Slot| {
            let settings = self.conn_settings[usize::from(slot.number()) - 1].clone()?;
            let owner = slot.secret_owner(settings.same_account);
            let secret = self.conn_secrets[usize::from(owner.number()) - 1]
                .as_ref()
                .and_then(|s| unwrapped(s).ok());
            let state =
                self.app.conn_state(slot).cloned().unwrap_or_else(|| {
                    ConnState::new(settings.kind, settings.epoch, UnixSecs::new(0))
                });
            Some(Row {
                settings,
                state,
                secret,
            })
        };
        let (client_id, tenant, redirect) = self.app.conn_registration(Kind::Microsoft);
        GraphRows {
            rows: [row(Slot::Cal), row(Slot::Task)],
            zone: self.app.zone_name().to_owned(),
            now: self.utc_now().unwrap_or(UnixSecs::new(0)),
            tokens,
            registration: Registration {
                kind: Kind::Microsoft,
                client_id,
                tenant,
                redirect,
                secret: None,
            },
        }
    }
}

struct GraphRows<'a> {
    rows: [Option<Row>; 2],
    zone: String,
    now: UnixSecs,
    tokens: &'a mut Tokens,
    registration: Registration,
}

impl GraphRows<'_> {
    fn row(&self, slot: Slot) -> Option<&Row> {
        self.rows[usize::from(slot.number()) - 1].as_ref()
    }

    /// The Calendar row serves the Tasks row on its account with the same access token.
    fn shared_with(&self, slot: Slot) -> Option<Slot> {
        (slot == Slot::Cal)
            .then(|| self.row(Slot::Task))
            .flatten()
            .filter(|task| task.settings.same_account)
            .map(|_| Slot::Task)
    }

    fn setup(&self, slot: Slot) -> Option<graph::Setup> {
        let row = self.row(slot)?;
        graph::Setup::new(slot, &row.settings, &row.state, &self.zone, self.now)
    }
}

impl Provider for GraphRows<'_> {
    fn kind(&self, slot: Slot) -> Option<Kind> {
        self.row(slot).map(|row| row.settings.kind)
    }

    fn hosts(&self, slot: Slot) -> Option<Hosts> {
        Hosts::of(&self.row(slot)?.settings, None).ok()
    }

    fn enter(&mut self, slot: Slot, net: &mut dyn Carrier) -> Result<(), Fault> {
        net.forget();
        if let Some(access) = self.tokens.access(slot) {
            net.set_bearer(access);
        }
        Ok(())
    }

    fn refresh(&mut self, slot: Slot, net: &mut dyn Carrier) -> Result<(), Fault> {
        let Some(secret) = self.row(slot).and_then(|row| row.secret.clone()) else {
            return Err(Fault::TRY_AGAIN);
        };
        let also = self.shared_with(slot);
        self.tokens
            .refresh(slot, also, &self.registration, &secret, net)
    }

    fn renew(&mut self, slot: Slot, net: &mut dyn Carrier) -> Option<Result<(), Fault>> {
        let Some(secret) = self.row(slot).and_then(|row| row.secret.clone()) else {
            return Some(Err(Fault::TRY_AGAIN));
        };
        let also = self.shared_with(slot);
        Some(
            self.tokens
                .renew(slot, also, &self.registration, &secret, net),
        )
    }

    fn rotated(&mut self, slot: Slot) -> Option<Secret> {
        self.tokens.take_rotated(slot)
    }

    fn push(&mut self, slot: Slot, puts: Puts) -> Option<Box<dyn Conversation>> {
        graph::push(&self.setup(slot)?, puts)
    }

    fn read(&mut self, slot: Slot, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        graph::read(&self.setup(slot)?, ask)
    }

    fn list(&mut self, slot: Slot) -> Option<Box<dyn Listing>> {
        graph::lists(&self.setup(slot)?)
    }

    fn signing(&self, _slot: Slot) -> Option<Kind> {
        self.tokens.signing_kind()
    }

    fn redeem(&mut self, _slot: Slot, net: &mut dyn Carrier) -> Result<Redeemed, Fault> {
        self.tokens.redeem(net)
    }
}

/// The server as the driver's carrier: each request takes the time the server says, on the order's own clock.
struct Timed<'a> {
    graph: &'a mut FakeGraph,
    spent: &'a Cell<u64>,
}

impl Transport for Timed<'_> {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let sent = self.graph.send(request, answer);
        self.spent
            .set(self.spent.get() + self.graph.last_after().get().max(1));
        sent
    }
}

impl Carrier for Timed<'_> {}

struct Ticker<'a>(&'a Cell<u64>);

impl Clock for Ticker<'_> {
    fn now(&self) -> Millis {
        Millis::new(self.0.get())
    }
}
