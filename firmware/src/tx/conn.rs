// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' part of the `tx` thread: one [`Driver`] over the thread's one TLS client (`nota_platform::connect::Connector`),
//! fed by what the executor read for the row when it handed the order over (settings, secret, zone, where the row's items live).
//! The conversations of the kinds plug into [`Targets`] (`Provider`): CalDAV's are `nota_core::connect::caldav::{push, read, lists}`
//! over `Auth::Basic`; both Microsoft rows are `nota_core::connect::graph::{push, read, lists}` and both rows of Google are
//! `nota_core::connect::google::{push, read, lists}`, over `Auth::Bearer`. The OAuth kinds' token calls (the code
//! redeemed before a row exists, the access token renewed at a row's first request, Google's take-back) are
//! `nota_core::connect::oauth::Tokens`; the access token is held there, in RAM, and a renewed refresh token is handed to the
//! application. Each request's numbers are logged as the one `Conn s=… k=… op=…` line and handed to the application; no address,
//! header, body or secret is ever logged.

use esp_idf_svc::sys::EspError;
use nota_core::connect::caldav::{self, Layout, Setup};
use nota_core::connect::conv::{Answer, Conversation, Hosts, Request, Transport};
use nota_core::connect::oauth::{Redeemed, Registration, Revoke, Signing, Tokens};
use nota_core::connect::phase::{ConnOrder, ConnReply, Puts, ReadAsk};
use nota_core::connect::run::{Carrier, Driver, Fault, Listing, Provider, Reading};
use nota_core::connect::{google, graph};
use nota_core::connect::{ConnSettings, ConnState, Kind, Secret, Slot};
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::NetKind;
use nota_platform::connect::Connector;
use nota_platform::https::Trust;
use nota_platform::sysinfo;
use std::time::{SystemTime, UNIX_EPOCH};

/// What the executor read for a row when it ordered: the settings and the secret (a password; an OAuth refresh token).
pub struct ConnTarget {
    pub settings: ConnSettings,
    pub secret: Option<Secret>,
    /// The device's zone name (a floating time takes it).
    pub zone_name: String,
    /// Where the row's items live on the server (CalDAV).
    pub layout: Layout,
    /// The row's state (Microsoft: the calendar chosen and the margin the last read left; the Tasks row's lists).
    pub state: Option<ConnState>,
    /// The client the OAuth kinds renew with.
    pub registration: Option<Registration>,
    /// The Tasks row signs in with this Calendar row's account: one renewal serves both.
    pub shares_account: bool,
    /// The code to redeem (a `Redeem` order; the row does not exist yet and `settings` is a placeholder).
    pub signing: Option<Signing>,
}

/// The rows the orders have named so far, kept until the row's `Close`.
#[derive(Default)]
struct Targets {
    rows: [Option<ConnTarget>; 2],
    tokens: Tokens,
}

const fn ix(slot: Slot) -> usize {
    slot.number() as usize - 1
}

impl Targets {
    /// What a CalDAV conversation needs of the row and of the clock now; `None` for another kind, an address with no host or
    /// a zone the table does not know.
    fn caldav(&self, slot: Slot) -> Option<Setup> {
        let target = self.rows[ix(slot)].as_ref()?;
        if target.settings.kind != Kind::CalDav {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Setup::new(
            slot,
            &target.settings,
            target.layout.clone(),
            &target.zone_name,
            UnixSecs::new(i64::try_from(now.as_secs()).ok()?),
        )
    }
}

impl Targets {
    /// The access token of the row, held or renewed (`renew`: the one held was refused, so it is dropped first).
    fn token_call(&mut self, slot: Slot, net: &mut dyn Carrier, renew: bool) -> Result<(), Fault> {
        let target = self.rows[ix(slot)].as_ref();
        let (Some(target), Some(secret)) = (target, target.and_then(|t| t.secret.clone())) else {
            return Err(Fault::TRY_AGAIN);
        };
        let Some(registration) = target.registration.as_ref() else {
            return Err(Fault::problem(nota_core::connect::Problem::Revoked));
        };
        let also = (slot == Slot::Cal && target.shares_account).then_some(Slot::Task);
        if renew {
            self.tokens.renew(slot, also, registration, &secret, net)
        } else {
            self.tokens.refresh(slot, also, registration, &secret, net)
        }
    }

    /// What a Microsoft conversation needs of the row and of the clock now; `None` for another kind, a row with no state or a zone
    /// the table does not know.
    fn graph(&self, slot: Slot) -> Option<graph::Setup> {
        let target = self.rows[ix(slot)].as_ref()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        graph::Setup::new(
            slot,
            &target.settings,
            target.state.as_ref()?,
            &target.zone_name,
            UnixSecs::new(i64::try_from(now.as_secs()).ok()?),
        )
    }
}

impl Targets {
    /// What a Google conversation needs of the row and of the clock now; `None` for another kind, a row with no state or a zone
    /// the table does not know.
    fn google(&self, slot: Slot) -> Option<google::Setup> {
        let target = self.rows[ix(slot)].as_ref()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        google::Setup::new(
            slot,
            &target.settings,
            target.state.as_ref()?,
            &target.zone_name,
            UnixSecs::new(i64::try_from(now.as_secs()).ok()?),
        )
    }
}

impl Provider for Targets {
    fn kind(&self, slot: Slot) -> Option<Kind> {
        self.rows[ix(slot)].as_ref().map(|t| t.settings.kind)
    }

    fn hosts(&self, slot: Slot) -> Option<Hosts> {
        let target = self.rows[ix(slot)].as_ref()?;
        Hosts::of(&target.settings, None).ok()
    }

    fn enter(&mut self, slot: Slot, net: &mut dyn Carrier) -> Result<(), Fault> {
        net.forget();
        let Some(target) = self.rows[ix(slot)].as_ref() else {
            return Err(Fault::TRY_AGAIN);
        };
        match target.settings.kind {
            Kind::CalDav => {
                let Some(secret) = target.secret.as_ref() else {
                    return Err(Fault::TRY_AGAIN);
                };
                net.set_basic(&target.settings.user, secret);
            }
            Kind::Microsoft | Kind::Google => {
                if let Some(access) = self.tokens.access(slot) {
                    net.set_bearer(access);
                }
            }
        }
        Ok(())
    }

    fn refresh(&mut self, slot: Slot, net: &mut dyn Carrier) -> Result<(), Fault> {
        self.token_call(slot, net, false)
    }

    fn renew(&mut self, slot: Slot, net: &mut dyn Carrier) -> Option<Result<(), Fault>> {
        let oauth = self.rows[ix(slot)]
            .as_ref()
            .is_some_and(|t| t.settings.kind.is_oauth());
        oauth.then(|| self.token_call(slot, net, true))
    }

    fn rotated(&mut self, slot: Slot) -> Option<Secret> {
        self.tokens.take_rotated(slot)
    }

    fn signing(&self, _slot: Slot) -> Option<Kind> {
        self.tokens.signing_kind()
    }

    fn redeem(&mut self, _slot: Slot, net: &mut dyn Carrier) -> Result<Redeemed, Fault> {
        self.tokens.redeem(net)
    }

    fn revoke(&mut self, slot: Slot) -> Option<Box<dyn Conversation>> {
        let target = self.rows[ix(slot)].as_ref()?;
        let secret = target.secret.as_ref()?;
        let revoke = Revoke::new(target.settings.kind, secret)?;
        Some(Box::new(revoke))
    }

    fn push(&mut self, slot: Slot, puts: Puts) -> Option<Box<dyn Conversation>> {
        match self.rows[ix(slot)].as_ref()?.settings.kind {
            Kind::CalDav => Some(caldav::push(&self.caldav(slot)?, puts)),
            Kind::Microsoft => graph::push(&self.graph(slot)?, puts),
            Kind::Google => google::push(&self.google(slot)?, puts),
        }
    }

    fn read(&mut self, slot: Slot, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        match self.rows[ix(slot)].as_ref()?.settings.kind {
            Kind::CalDav => caldav::read(&self.caldav(slot)?, ask),
            Kind::Microsoft => graph::read(&self.graph(slot)?, ask),
            Kind::Google => google::read(&self.google(slot)?, ask),
        }
    }

    fn list(&mut self, slot: Slot) -> Option<Box<dyn Listing>> {
        match self.rows[ix(slot)].as_ref()?.settings.kind {
            Kind::CalDav => caldav::lists(&self.caldav(slot)?),
            Kind::Microsoft => graph::lists(&self.graph(slot)?),
            Kind::Google => google::lists(&self.google(slot)?),
        }
    }
}

/// The connector and what the heap says about the client it opened.
pub(crate) struct Link {
    connector: Connector,
    opened: Option<u32>,
}

impl Link {
    pub(crate) fn new(trust: Trust) -> Result<Link, EspError> {
        Ok(Link {
            connector: Connector::new(trust)?,
            opened: None,
        })
    }
}

impl Transport for Link {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let new = !self.connector.is_kept();
        let before = sysinfo::memory().internal_free;
        let sent = self.connector.send(request, answer);
        if new && self.connector.is_kept() {
            let after = sysinfo::memory().internal_free;
            self.opened = Some(u32::try_from(before.saturating_sub(after)).unwrap_or(u32::MAX));
        }
        sent
    }
}

impl Carrier for Link {
    fn set_basic(&mut self, user: &str, password: &Secret) {
        self.connector.set_basic(user, password);
    }

    fn set_bearer(&mut self, token: &Secret) {
        self.connector.set_bearer(token);
    }

    fn forget(&mut self) {
        self.connector.forget_credentials();
    }

    fn close(&mut self) {
        self.connector.close();
    }

    fn opened(&mut self) -> Option<u32> {
        self.opened.take()
    }
}

/// The thread's connector state: made at the first order of a session, closed before another service's request.
pub struct Conn {
    driver: Driver,
    link: Link,
    targets: Targets,
}

impl Conn {
    pub fn new(trust: Trust) -> Result<Conn, EspError> {
        Ok(Conn {
            driver: Driver::new(),
            link: Link::new(trust)?,
            targets: Targets::default(),
        })
    }

    /// Drops the TLS connection (another service is about to use the thread's one client).
    pub fn close_connection(&mut self) {
        self.link.connector.close();
    }

    /// Runs `order`; every report, the request's `Conn` line first, goes to `post`. `held` is asked between steps.
    pub fn order(
        &mut self,
        order: &ConnOrder,
        target: Option<ConnTarget>,
        held: &dyn Fn() -> bool,
        post: &mut dyn FnMut(ConnReply),
    ) {
        let slot = order.slot();
        if let Some(mut target) = target {
            match (target.signing.take(), order) {
                (Some(signing), _) => self.targets.tokens.begin(signing),
                // the placeholder of a sign-in is no row
                (None, ConnOrder::Redeem { .. }) => {}
                (None, _) => self.targets.rows[ix(slot)] = Some(target),
            }
        }
        let mut out = |reply: ConnReply| {
            if let ConnReply::Wire(wire) = &reply {
                log::info!("{wire}");
            }
            post(reply);
        };
        self.driver.order(
            order,
            &mut self.targets,
            &mut self.link,
            &nota_platform::clock::UptimeClock,
            held,
            &mut out,
        );
        if matches!(order, ConnOrder::Close { .. }) {
            self.targets.rows[ix(slot)] = None;
            self.targets.tokens.forget(slot);
        }
    }
}
