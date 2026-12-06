// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in of Google and Microsoft in the App: the user's client ids, **Connect**, and what the browser brings back.
//!
//! * **Connect** (`WebEvent::ConnConnect`): the state and the verifier are made from the seeds the page's worker drew
//!   (`SignState::begin`), the address the browser is sent to is built from the client id and kept for the page to read
//!   ([`App::conn_authorize_url`]), the view says *waiting*. It is refused while a row it is for is connected, without a client id
//!   of the provider, while a connector change or session is under way and without an address the forwarding page may
//!   send the browser to.
//! * **The browser comes back** (`WebEvent::ConnFinish`, from the back page's script or the paste): the state must be the one
//!   made, unused and younger than `P_SIGN_WAIT`, else the answer is `Failed` and nothing changes (a stray request cannot
//!   cancel the user's sign-in). A matching state is used up whatever comes of it: the provider's `error` becomes the view
//!   *refused*; a code becomes a [`Redeem`], which the `tx` thread's redeem takes ([`App::conn_redeem`]) and the view says
//!   *redeeming*, until [`App::conn_sign_done`] or [`App::conn_sign_failed`].
//! * Web mode ending forgets a Connect that waits. `Debug` prints nothing of a verifier, a code or a state.

use super::App;
use crate::app::Effect;
use crate::connect::oauth::{authorize_url, Authorize, Connect, FORWARDING_PAGE};
use crate::connect::{Back, ClientIds, Kind, Redeem, Seeds, SignRefusal, SignView, Slot};
use crate::params::K_CONN_SECRET_MAX;
use crate::time::Millis;
use crate::web::{Ticket, WebReply};

/// What the sign-in keeps in the App.
#[derive(Default)]
pub(super) struct Sign {
    pub(super) ids: ClientIds,
    state: crate::connect::oauth::SignState,
    pub(super) view: Option<SignView>,
    url: Option<String>,
    pub(super) redeem: Option<Redeem>,
    /// The identity the Connect that waits gives its connection (drawn from the seeds).
    pub(super) epoch: Option<crate::connect::Epoch>,
    /// The address the provider returns the browser to; empty is [`FORWARDING_PAGE`] (a stand-in's copy of it names its own).
    pub(super) redirect: String,
}

impl App {
    /// The user's client ids at boot (the NVS's `gcid`, `mcid`, `mten`, and whether `gcsec` is stored).
    pub fn set_client_ids(&mut self, ids: ClientIds) {
        self.conns.sign.ids = ids;
    }

    pub fn client_ids(&self) -> &ClientIds {
        &self.conns.sign.ids
    }

    /// The address the provider returns the browser to, for a build whose forwarding step is not `micronota.io`'s.
    pub fn set_forwarding_page(&mut self, address: &str) {
        self.conns.sign.redirect = address.to_owned();
    }

    /// What the group shows of the sign-in under way.
    pub fn conn_sign(&self) -> SignView {
        self.conns.sign.view.clone().unwrap_or(SignView::Idle)
    }

    /// The provider's sign-in address of the Connect that waits, for the page's `303`.
    pub fn conn_authorize_url(&self) -> Option<&str> {
        self.conns.sign.url.as_deref()
    }

    /// The accepted code with its verifier, once: the redeem on the `tx` thread takes it.
    pub fn conn_redeem(&mut self) -> Option<Redeem> {
        self.conns.sign.redeem.take()
    }

    /// The redeem was refused or failed: the group says why.
    pub fn conn_sign_failed(&mut self, why: SignRefusal) {
        if let Some(connect) = self.conn_sign().connect() {
            self.conns.sign.view = Some(SignView::Refused { connect, why });
        }
    }

    /// The redeem is done (the row is connected) or given up silently.
    pub fn conn_sign_done(&mut self) {
        self.conns.sign.view = None;
    }

    /// The address the provider returns the browser to: the forwarding page, or the stand-in's copy of it.
    pub(super) fn conn_redirect(&self) -> String {
        if self.conns.sign.redirect.is_empty() {
            FORWARDING_PAGE.to_owned()
        } else {
            self.conns.sign.redirect.clone()
        }
    }

    /// A Connect that waited longer than `P_SIGN_WAIT` is forgotten (every page request calls this).
    pub(in crate::app) fn conn_sign_expire(&mut self, now: Millis) {
        if self.conns.sign.state.expire(now) {
            self.conns.sign.url = None;
            if matches!(self.conns.sign.view, Some(SignView::Waiting(_))) {
                self.conns.sign.view = None;
            }
        }
    }

    /// Web mode ended: nothing waits for a browser any more.
    pub(in crate::app) fn conn_sign_forget(&mut self) {
        self.conns.sign.state.forget();
        self.conns.sign.url = None;
        if matches!(self.conns.sign.view, Some(SignView::Waiting(_))) {
            self.conns.sign.view = None;
        }
    }

    /// The executor stored a client app: the ids follow (`ClientIds::apply` passed on the page and again here).
    pub(in crate::app) fn client_app_stored(
        &mut self,
        kind: Kind,
        id: &str,
        tenant: &str,
        secret: bool,
    ) {
        if !kind.offered() {
            return;
        }
        let _ = self.conns.sign.ids.apply(kind, id, tenant, secret);
    }

    /// `WebEvent::ConnConnect`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn conn_connect_asked(
        &mut self,
        now: Millis,
        ticket: Ticket,
        connect: Connect,
        host: Option<&str>,
        own: &str,
        seeds: &Seeds,
        fx: &mut Vec<Effect>,
    ) {
        let reply = if self.conn_connect(now, connect, host, own, seeds) {
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    fn conn_connect(
        &mut self,
        now: Millis,
        connect: Connect,
        host: Option<&str>,
        own: &str,
        seeds: &Seeds,
    ) -> bool {
        let rows_free = Slot::ALL
            .into_iter()
            .filter(|slot| *slot == connect.slot || connect.both)
            .all(|slot| self.connection(slot).is_none());
        let sign = &self.conns.sign;
        let Some(client_id) = sign
            .ids
            .get(connect.kind)
            .filter(|_| connect.kind.is_oauth() && connect.kind.offered())
        else {
            return false;
        };
        if !rows_free || self.conn_page_busy() {
            return false;
        }
        let client_id = client_id.to_owned();
        let tenant = sign.ids.tenant().to_owned();
        let redirect = if sign.redirect.is_empty() {
            FORWARDING_PAGE.to_owned()
        } else {
            sign.redirect.clone()
        };
        let Ok(started) = self
            .conns
            .sign
            .state
            .begin(connect, host, own, &mut seeds.source(), now)
        else {
            return false;
        };
        let url = authorize_url(&Authorize {
            kind: connect.kind,
            client_id: &client_id,
            tenant: &tenant,
            scopes: connect.scopes(),
            redirect_uri: &redirect,
            started: &started,
        });
        let Ok(url) = url else {
            self.conns.sign.state.forget();
            return false;
        };
        self.conns.sign.url = Some(url);
        self.conns.sign.epoch = Some(seeds.epoch());
        self.conns.sign.view = Some(SignView::Waiting(connect));
        true
    }

    /// `WebEvent::ConnFinish`.
    pub(in crate::app) fn conn_finish_asked(
        &mut self,
        now: Millis,
        ticket: Ticket,
        state: &str,
        back: Back,
        fx: &mut Vec<Effect>,
    ) {
        let accepted = self.conns.sign.state.take(state, now).ok();
        let reply = match accepted {
            Some(accepted) => {
                self.conns.sign.url = None;
                self.conn_sign_back(accepted.connect, accepted.verifier, back);
                WebReply::Saved
            }
            None => {
                self.conn_sign_expire(now);
                WebReply::Failed
            }
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    fn conn_sign_back(
        &mut self,
        connect: Connect,
        verifier: crate::connect::oauth::Pkce,
        back: Back,
    ) {
        let sign = &mut self.conns.sign;
        match back {
            Back::Error(word) => {
                sign.view = Some(SignView::Refused {
                    connect,
                    why: SignRefusal::of_error(&word),
                });
            }
            Back::Code(code)
                if code.expose().is_empty() || code.expose().len() > K_CONN_SECRET_MAX =>
            {
                sign.view = Some(SignView::Refused {
                    connect,
                    why: SignRefusal::of_error("too_long"),
                });
            }
            Back::Code(code) => {
                sign.redeem = Some(Redeem {
                    connect,
                    code,
                    verifier,
                });
                sign.view = Some(SignView::Redeeming(connect));
            }
        }
    }
}
