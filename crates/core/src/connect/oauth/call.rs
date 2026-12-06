// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The token endpoint's calls on the `tx` thread and what the thread keeps of a sign-in: [`Signing`] (the accepted code with
//! everything its request needs), [`Tokens`] (the code redeemed, the access token renewed, a renewed refresh token held
//! until the application stores it) and [`Revoke`] (Google's take-back).
//!
//! * Every call goes through `token_call`: the host check, the send, then the status through the shared table first
//!   ([`classify`]) so a `5xx`, `429` or lost connection stays *try again* whatever the body says, then the body as a
//!   [`TokenAnswer`]. A refused renewal is the problem *sign-in expired or revoked*; a body that is not the endpoint's is a
//!   failure to try again.
//! * The access token is held in a [`Secret`] (zeroed when dropped) for the slots that use it, never printed and never in a
//!   reply; the refresh token travels only as a [`Rotated`](crate::connect::phase::ConnReply::Rotated) reply, to be stored.
//! * The code and the verifier are used once: a redeem that reached the provider (granted or refused) forgets them; a
//!   failure to try again keeps them for the next try of the same order.

use std::fmt;

use super::super::conv::{
    classify, Answer, Class, Conversation, Ctx, Failure, Flow, Head, Hosts, NoHook, Op, Request,
    Step, Transport,
};
use super::super::run::{Carrier, Fault};
use super::super::{Kind, Problem, Secret, SecretError, Slot};
use super::answer::{Grant, Granted, TokenAnswer, TokenReader};
use super::pkce::Pkce;
use super::state::Connect;
use super::token::{redeem_request, refresh_request, revoke_request, Client};
use crate::connect::SignRefusal;
use crate::settings::Secret as Wrapped;

/// An accepted code to redeem: the Connect it came from, the code and its verifier, and the client's registration.
pub struct Signing {
    pub connect: Connect,
    code: Wrapped<String>,
    verifier: Pkce,
    client_id: String,
    tenant: String,
    redirect: String,
    client_secret: Option<Secret>,
}

impl Signing {
    pub fn new(
        redeem: crate::connect::Redeem,
        client_id: &str,
        tenant: &str,
        redirect: &str,
        client_secret: Option<Secret>,
    ) -> Signing {
        Signing {
            connect: redeem.connect,
            code: redeem.code,
            verifier: redeem.verifier,
            client_id: client_id.to_owned(),
            tenant: tenant.to_owned(),
            redirect: redirect.to_owned(),
            client_secret,
        }
    }
}

impl fmt::Debug for Signing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signing({:?}, ***)", self.connect)
    }
}

/// The client a refresh or a revoke speaks for, as the row's settings and the user's client ids give it.
#[derive(Clone)]
pub struct Registration {
    pub kind: Kind,
    pub client_id: String,
    pub tenant: String,
    pub redirect: String,
    pub secret: Option<Secret>,
}

impl Registration {
    fn client(&self) -> Client<'_> {
        Client {
            kind: self.kind,
            client_id: &self.client_id,
            secret: self.secret.as_ref(),
            tenant: &self.tenant,
            redirect_uri: &self.redirect,
        }
    }
}

impl fmt::Debug for Registration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Registration({:?}, ***)", self.kind)
    }
}

/// What redeeming a code came to when the provider answered.
pub enum Redeemed {
    /// The code was good: the refresh token to store and the account's label.
    Signed {
        connect: Connect,
        refresh: Secret,
        label: Option<String>,
    },
    /// The provider refused it.
    Refused(SignRefusal),
}

impl fmt::Debug for Redeemed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Redeemed::Signed { .. } => f.write_str("Redeemed::Signed(***)"),
            Redeemed::Refused(why) => write!(f, "Redeemed::Refused({why:?})"),
        }
    }
}

enum Called {
    Granted(Granted),
    Refused(TokenAnswer, Option<u16>),
    Fault(Fault),
}

fn token_call(
    net: &mut dyn Transport,
    hosts: &Hosts,
    kind: Kind,
    request: &Request,
    grant: Grant,
) -> Called {
    if hosts.check(request).is_err() {
        return Called::Fault(Fault::problem(Problem::Server));
    }
    let mut reader = TokenReader::new();
    if let Err(net_kind) = net.send(request, &mut reader) {
        return Called::Fault(Fault {
            class: Failure::Net(net_kind).class(Op::Token),
            status: None,
        });
    }
    let status = reader.answered().map(|head| head.status);
    if let Some(head) = reader.answered() {
        let ctx = Ctx {
            kind,
            op: Op::Token,
        };
        let class = classify(ctx, head, &[], &NoHook);
        if matches!(class, Class::TryAgain { .. }) {
            return Called::Fault(Fault { class, status });
        }
    }
    match reader.finish(grant) {
        TokenAnswer::Ok(granted) => Called::Granted(granted),
        other => Called::Refused(other, status),
    }
}

/// What the `tx` thread holds of the sign-ins: the code being redeemed, the access tokens of the rows being served and a
/// renewed refresh token not yet handed to the application.
#[derive(Default)]
pub struct Tokens {
    signing: Option<Signing>,
    access: [Option<Secret>; 2],
    rotated: [Option<Secret>; 2],
    /// The refresh token a renewal of this session got: a second renewal in the session (a `401`) must use it, since the
    /// application writes it only at the end of the row's turn and the provider has retired the one that was stored.
    latest: [Option<Secret>; 2],
}

const fn ix(slot: Slot) -> usize {
    slot.number() as usize - 1
}

impl Tokens {
    pub fn new() -> Tokens {
        Tokens::default()
    }

    /// A code to redeem (it replaces an earlier one, which is forgotten).
    pub fn begin(&mut self, signing: Signing) {
        self.signing = Some(signing);
    }

    pub fn is_signing(&self) -> bool {
        self.signing.is_some()
    }

    /// The provider of the code waiting to be redeemed.
    pub fn signing_kind(&self) -> Option<Kind> {
        self.signing.as_ref().map(|s| s.connect.kind)
    }

    /// The Connect the code waiting to be redeemed came from.
    pub fn connect(&self) -> Option<Connect> {
        self.signing.as_ref().map(|s| s.connect)
    }

    /// The code is not redeemed any more (a stand-in answered for the provider).
    pub fn end_signing(&mut self) {
        self.signing = None;
    }

    /// The access token held for the row, if any.
    pub fn access(&self, slot: Slot) -> Option<&Secret> {
        self.access[ix(slot)].as_ref()
    }

    /// Redeems the code `begin` gave. Granted or refused, the code and the verifier are forgotten; a failure to try again
    /// keeps them. The access token of the new connection is held for its rows (`connect.both`: both).
    pub fn redeem(&mut self, net: &mut dyn Transport) -> Result<Redeemed, Fault> {
        let Some(signing) = self.signing.as_ref() else {
            return Err(Fault::TRY_AGAIN);
        };
        let kind = signing.connect.kind;
        let Some(hosts) = Hosts::provider(kind) else {
            self.signing = None;
            return Err(Fault::problem(Problem::Server));
        };
        let request = Secret::from_text(signing.code.expose())
            .ok()
            .and_then(|code| {
                let client = Client {
                    kind,
                    client_id: &signing.client_id,
                    secret: signing.client_secret.as_ref(),
                    tenant: &signing.tenant,
                    redirect_uri: &signing.redirect,
                };
                redeem_request(&client, &code, &signing.verifier).ok()
            });
        let Some(request) = request else {
            self.signing = None;
            return Ok(Redeemed::Refused(SignRefusal::of_error("too_long")));
        };
        let called = token_call(net, &hosts, kind, &request, Grant::Code);
        drop(request);
        match called {
            Called::Fault(fault) => Err(fault),
            Called::Refused(answer, _) => {
                self.signing = None;
                Ok(Redeemed::Refused(
                    SignRefusal::of(&answer).unwrap_or(SignRefusal::of_error("malformed")),
                ))
            }
            Called::Granted(granted) => {
                let signing = self.signing.take();
                let connect = signing.as_ref().map(|s| s.connect);
                let (Some(connect), Some(refresh)) = (connect, granted.refresh.clone()) else {
                    return Ok(Redeemed::Refused(SignRefusal::of_error("no_refresh_token")));
                };
                self.access[ix(connect.slot)] = Some(granted.access.clone());
                if connect.both {
                    self.access[ix(other(connect.slot))] = Some(granted.access);
                }
                Ok(Redeemed::Signed {
                    connect,
                    refresh,
                    label: granted.label,
                })
            }
        }
    }

    /// Makes `net` carry the row's access token, renewing it first when none is held. `also` is the other row when it signs in
    /// with the same account: it takes the same token. A renewed refresh token is kept for [`Tokens::take_rotated`].
    pub fn refresh(
        &mut self,
        slot: Slot,
        also: Option<Slot>,
        registration: &Registration,
        refresh: &Secret,
        net: &mut dyn Carrier,
    ) -> Result<(), Fault> {
        if let Some(access) = &self.access[ix(slot)] {
            net.set_bearer(access);
            return Ok(());
        }
        self.renew(slot, also, registration, refresh, net)
    }

    /// Drops the row's access token and renews it (a `401` said the one held was refused).
    pub fn renew(
        &mut self,
        slot: Slot,
        also: Option<Slot>,
        registration: &Registration,
        refresh: &Secret,
        net: &mut dyn Carrier,
    ) -> Result<(), Fault> {
        self.access[ix(slot)] = None;
        let Some(hosts) = Hosts::provider(registration.kind) else {
            return Err(Fault::problem(Problem::Server));
        };
        let refresh = self.latest[ix(slot)]
            .clone()
            .unwrap_or_else(|| refresh.clone());
        let refresh = &refresh;
        // a request that cannot be made (no client id any more, a secret too long) can never work
        let Ok(request) = refresh_request(&registration.client(), refresh) else {
            return Err(Fault::problem(Problem::Revoked));
        };
        let called = token_call(net, &hosts, registration.kind, &request, Grant::Refresh);
        drop(request);
        match called {
            Called::Fault(fault) => Err(fault),
            Called::Refused(answer, status) => Err(refusal_fault(&answer, status)),
            Called::Granted(granted) => {
                net.set_bearer(&granted.access);
                if let Some(new) = granted
                    .refresh
                    .filter(|new| new.expose() != refresh.expose())
                {
                    self.latest[ix(slot)] = Some(new.clone());
                    self.rotated[ix(slot)] = Some(new);
                }
                if let Some(also) = also {
                    self.access[ix(also)] = Some(granted.access.clone());
                }
                self.access[ix(slot)] = Some(granted.access);
                Ok(())
            }
        }
    }

    /// A renewed refresh token the application has not been given yet (once).
    pub fn take_rotated(&mut self, slot: Slot) -> Option<Secret> {
        self.rotated[ix(slot)].take()
    }

    /// The row's access token is no longer needed (its connection is closed).
    pub fn forget(&mut self, slot: Slot) {
        self.access[ix(slot)] = None;
        self.latest[ix(slot)] = None;
    }

    /// Everything is dropped (the thread's connector state ends).
    pub fn clear(&mut self) {
        *self = Tokens::default();
    }
}

fn other(slot: Slot) -> Slot {
    match slot {
        Slot::Cal => Slot::Task,
        Slot::Task => Slot::Cal,
    }
}

/// A refused renewal: the grant, the client or the consent is gone, which is the problem *sign-in expired or revoked*; any other
/// word of the endpoint is not the user's to fix and is tried again.
fn refusal_fault(answer: &TokenAnswer, status: Option<u16>) -> Fault {
    let class = match answer {
        TokenAnswer::InvalidGrant
        | TokenAnswer::InvalidClient
        | TokenAnswer::Consent
        | TokenAnswer::Admin => Class::Problem(Problem::Revoked),
        TokenAnswer::Other(_) | TokenAnswer::Ok(_) => Class::TRY_AGAIN,
    };
    Fault { class, status }
}

/// Google's take-back of a sign-in: one `POST`, whatever it answers (a disconnect does not wait for it).
pub struct Revoke {
    request: Option<Request>,
    failed: bool,
}

impl Revoke {
    /// `None` for a kind that has none (Microsoft, CalDAV) or a token that cannot be sent.
    pub fn new(kind: Kind, refresh: &Secret) -> Option<Revoke> {
        if kind != Kind::Google {
            return None;
        }
        revoke_request(refresh).ok().map(|request| Revoke {
            request: Some(request),
            failed: false,
        })
    }
}

impl Answer for Revoke {
    fn head(&mut self, _: &Head) -> Flow {
        Flow::Stop
    }

    fn piece(&mut self, _: &[u8]) -> Flow {
        Flow::Stop
    }
}

impl Conversation for Revoke {
    fn step(&mut self) -> Step {
        match self.request.take() {
            Some(request) => Step::Send(request),
            None if self.failed => Step::Failed(Class::TRY_AGAIN),
            None => Step::Done,
        }
    }

    fn end(&mut self) {}

    fn failed(&mut self, _: Failure) {
        self.failed = true;
    }
}

/// A secret text in the application's wrapper, for a reply or a settings change.
pub fn wrapped(secret: &Secret) -> Wrapped<String> {
    Wrapped::new(secret.expose().to_owned())
}

/// A secret from the wrapper.
pub fn unwrapped(secret: &Wrapped<String>) -> Result<Secret, SecretError> {
    Secret::from_text(secret.expose())
}
