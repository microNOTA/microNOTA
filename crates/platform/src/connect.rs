// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' requests: [`Connector`] carries a conversation's [`Request`] over the raw path of [`https::Client`]
//! (`Client::request`) and hands the answer to it in pieces, as `nota_core::connect::conv::Transport`.
//!
//! It owns the one TLS client of the connector phase (the `tx` thread closes the other services' connections first, so there
//! is never a second one) and the credentials of the session: the `Authorization` value of the connection being served, made
//! once into a buffer that is zeroed when it drops, and attached to a request by its [`Auth`]. A request names no credential
//! itself. The body's pieces, secrets among them, are joined into one buffer that is zeroed after the request.
//!
//! Every wait is bounded by `K_TX_STALL` and the request's own `P_CONN_TIMEOUT`; no redirect is followed (the `Location` goes to
//! the conversation); the certificate is always checked against the image's bundle (the `fake-service` build adds the LAN fake's
//! test CA, never less). A request that fails on a kept connection before any answer byte is repeated once on a new one: an idle
//! server may have closed it. Nothing here logs a URL, a header, a body or a secret.

use esp_idf_svc::sys::EspError;
use nota_core::connect::conv::{Answer, Auth, Flow, Head, Request, Transport, Verb as Wanted};
use nota_core::connect::{basic_authorization, Secret};
use nota_core::params::P_CONN_TIMEOUT;
use nota_core::settings::{Secret as Wrapped, Wipe};
use nota_core::transcribe::answer::NetKind;
use nota_core::Clock;

use crate::clock::UptimeClock;
use crate::https::{authorization, Client, Control, Error, Reply, Sink, Trust, Verb};
use crate::openai::is_stale;

/// `User-Agent` of every connector request.
const USER_AGENT: &str = concat!("microNOTA/", env!("CARGO_PKG_VERSION"));

pub struct Connector {
    client: Client,
    basic: Option<Wrapped<String>>,
    bearer: Option<Wrapped<String>>,
}

impl Connector {
    pub fn new(trust: Trust) -> Result<Connector, EspError> {
        Ok(Connector {
            client: Client::new(trust)?,
            basic: None,
            bearer: None,
        })
    }

    /// `Basic` for the requests that name [`Auth::Basic`]: the connection's user name and app password. Replaces the previous one.
    pub fn set_basic(&mut self, user: &str, password: &Secret) {
        self.basic = Some(basic_authorization(user, password));
    }

    /// `Bearer` for [`Auth::Bearer`]: the access token of the session. Replaces the previous one.
    pub fn set_bearer(&mut self, token: &Secret) {
        self.bearer = Some(authorization("Bearer", token.expose()));
    }

    /// Forgets both credentials (the end of a connection's work: the next one sets its own).
    pub fn forget_credentials(&mut self) {
        self.basic = None;
        self.bearer = None;
    }

    /// Drops the connection and with it the TLS session.
    pub fn close(&mut self) {
        self.client.close();
    }

    pub fn is_kept(&self) -> bool {
        self.client.is_kept()
    }
}

/// The value for a request's [`Auth`]; a credential that was never set is the device's own failure.
fn credential<'a>(
    basic: &'a Option<Wrapped<String>>,
    bearer: &'a Option<Wrapped<String>>,
    auth: Auth,
) -> Result<Option<&'a Wrapped<String>>, NetKind> {
    match auth {
        Auth::None => Ok(None),
        Auth::Basic => basic.as_ref().map(Some).ok_or(NetKind::Source),
        Auth::Bearer => bearer.as_ref().map(Some).ok_or(NetKind::Source),
    }
}

impl Transport for Connector {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        let Connector {
            client,
            basic,
            bearer,
        } = self;
        let credential = credential(basic, bearer, request.auth)?;
        let url = request.url();
        let body = Joined::of(request);
        let mut headers: Vec<(&str, &str)> = request
            .headers()
            .map(|(name, value)| (name.name(), value))
            .collect();
        headers.push(("User-Agent", USER_AGENT));
        if let Some(value) = credential {
            headers.push(("Authorization", value.expose().as_str()));
        }
        let deadline = UptimeClock.now().saturating_add(P_CONN_TIMEOUT);
        let mut kept = client.is_kept();
        loop {
            let mut sink = Deliver {
                answer: &mut *answer,
                heard: false,
            };
            let result = client.request(
                verb(request.verb),
                &url,
                &headers,
                &body.0,
                deadline,
                &mut sink,
            );
            let heard = sink.heard;
            match result {
                Ok(_) => return Ok(()),
                Err(Error::Transient(kind)) if kept && !heard && is_stale(kind) => kept = false,
                Err(e) => return Err(e.net_kind()),
            }
        }
    }
}

/// Gives the answer to the conversation as the carrier reads it.
struct Deliver<'a> {
    answer: &'a mut dyn Answer,
    /// The head went to the conversation: a repeat would deliver it twice.
    heard: bool,
}

impl Sink for Deliver<'_> {
    fn head(&mut self, reply: &Reply) -> Control {
        self.heard = true;
        let head = Head {
            status: reply.status,
            location: reply.location.clone(),
            etag: reply.etag.clone(),
            retry_after: reply.retry_after,
        };
        control(self.answer.head(&head))
    }

    fn piece(&mut self, bytes: &[u8]) -> Control {
        control(self.answer.piece(bytes))
    }
}

const fn control(flow: Flow) -> Control {
    match flow {
        Flow::Read => Control::Continue,
        Flow::Stop => Control::Cancel,
    }
}

const fn verb(wanted: Wanted) -> Verb {
    match wanted {
        Wanted::Get => Verb::Get,
        Wanted::Post => Verb::Post,
        Wanted::Put => Verb::Put,
        Wanted::Patch => Verb::Patch,
        Wanted::Delete => Verb::Delete,
        Wanted::Propfind => Verb::Propfind,
        Wanted::Proppatch => Verb::Proppatch,
        Wanted::Mkcol => Verb::Mkcol,
        Wanted::Report => Verb::Report,
    }
}

/// A request body's pieces in one exactly sized buffer, zeroed when it drops (a piece can be a secret).
struct Joined(Vec<u8>);

impl Joined {
    fn of(request: &Request) -> Joined {
        let body = request.body();
        let mut bytes = Vec::with_capacity(body.len());
        for piece in body.pieces() {
            bytes.extend_from_slice(piece.bytes());
        }
        Joined(bytes)
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        self.0.wipe();
    }
}
