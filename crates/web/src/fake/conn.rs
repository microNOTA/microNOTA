// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's connections: the two rows the page shows, what the page asked of them in
//! order, and the answers a test forces. A row is put in with `set_connection`; a disconnect
//! removes it and leaves the rest as the device would. No secret is kept: a connection's password
//! and tokens are not the page's.
//!
//! Hooks: `set_connection`, `connection`, `conn_ops`, `set_conn_reply`, `set_conn_sync_reply`; the
//! sign-in (the real `SignState` over a clock a test moves): `set_client_ids`, `client_ids`,
//! `sign_view`, `advance_sign`, `conn_redeems`, `set_sign_refuses`.

use nota_core::connect::oauth::{authorize_url, Authorize, Connect, SignState, FORWARDING_PAGE};
use nota_core::connect::{
    Back, ClientIds, ConnSettings, Epoch, First, Kind, Line, Pick, Redeem, Seeds, SetupAsk,
    SetupStage, SetupView, SignRefusal, SignView, Slot, Status as ConnStatus,
};
use nota_core::settings::sending::ConnCard;
use nota_core::settings::Secret;
use nota_core::time::Millis;
use nota_core::web::WebReply;

use super::{FakeBackend, State};
use crate::backend::{ConnRow, FirstSync};

/// What the page asked of a fake row, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnOp {
    Remind(Slot, bool),
    First(Slot, First),
    Disconnect(Slot),
    SyncNow,
    /// The look at a server; the password as the page sent it (it prints as `***`).
    Probe {
        slot: Slot,
        address: String,
        user: String,
        password: Secret<String>,
    },
    Change(Slot),
    Confirm(Slot),
    Cancel(Slot),
    Pick(Slot, Pick),
    /// A Connect the device accepted: the browser was sent on.
    Connect(Connect),
    /// A state the device used, with whether it came with a code (else the provider's error).
    Finish {
        code: bool,
    },
}

/// What a fake device knows of its connections.
#[derive(Debug, Default)]
pub(super) struct ConnFake {
    rows: [Option<Row>; 2],
    ops: Vec<ConnOp>,
    /// Forces the answer of the page's changes of a row.
    reply: Option<WebReply>,
    /// Forces the answer of **Sync now**.
    sync: Option<WebReply>,
    /// The CalDAV set-up under way.
    setup: Option<SetupView>,
    /// The stage a look comes to as soon as it is asked (none: it keeps working until a test sets it).
    script: Option<SetupStage>,
    /// The client ids as the page saved them.
    ids: ClientIds,
    /// The sign-in's state, the real one: a test moves its clock with `advance_sign`.
    sign: SignState,
    sign_view: Option<SignView>,
    sign_at: Millis,
    sign_draws: u64,
    /// The accepted codes, oldest first: what the device's redeem would be given.
    redeems: Vec<(Connect, String)>,
    /// Forces `conn_connect` to say no.
    sign_refuses: bool,
}

#[derive(Debug, Clone)]
struct Row {
    card: ConnCard,
    settings: ConnSettings,
    first: FirstSync,
    picked: Vec<String>,
}

const fn ix(slot: Slot) -> usize {
    slot.number() as usize - 1
}

impl State {
    pub(super) fn conn_settings(&self) -> [Option<ConnSettings>; 2] {
        Slot::ALL.map(|slot| {
            self.conn.rows[ix(slot)]
                .as_ref()
                .map(|row| row.settings.clone())
        })
    }

    fn conn_rows(&self) -> [ConnRow; 2] {
        Slot::ALL.map(|slot| match &self.conn.rows[ix(slot)] {
            None => ConnRow::of_card(ConnCard::not_connected(slot)),
            Some(row) => ConnRow {
                card: row.card,
                account: row.settings.label.clone(),
                remind: row.settings.remind,
                same_account: row.settings.same_account,
                first: row.first,
                picked: row.picked.clone(),
            },
        })
    }
}

impl FakeBackend {
    /// A row connected: its card (provider, status, last read), its settings and the first-sync question's state.
    pub fn set_connection(
        &self,
        slot: Slot,
        card: ConnCard,
        settings: ConnSettings,
        first: FirstSync,
    ) {
        self.state().conn.rows[ix(slot)] = Some(Row {
            card,
            settings,
            first,
            picked: Vec::new(),
        });
    }

    /// A row's settings as the page left them; `None` when it is not connected.
    pub fn connection(&self, slot: Slot) -> Option<ConnSettings> {
        self.state().conn.rows[ix(slot)]
            .as_ref()
            .map(|row| row.settings.clone())
    }

    /// A row's first-sync question as the page left it.
    pub fn conn_first_sync(&self, slot: Slot) -> Option<FirstSync> {
        self.state().conn.rows[ix(slot)]
            .as_ref()
            .map(|row| row.first)
    }

    /// What the page asked of the connections, oldest first.
    pub fn conn_ops(&self) -> Vec<ConnOp> {
        self.state().conn.ops.clone()
    }

    /// Forces the answer of the next changes of a row (remind, first, disconnect).
    pub fn set_conn_reply(&self, reply: Option<WebReply>) {
        self.state().conn.reply = reply;
    }

    /// Forces the answer of the next **Sync now**.
    pub fn set_conn_sync_reply(&self, reply: Option<WebReply>) {
        self.state().conn.sync = reply;
    }

    /// What a CalDAV row syncs, by name, as a test sets it.
    pub fn set_conn_picked(&self, slot: Slot, picked: &[&str]) {
        if let Some(row) = self.state().conn.rows[ix(slot)].as_mut() {
            row.picked = picked.iter().map(|name| (*name).to_owned()).collect();
        }
    }

    /// The CalDAV set-up as the page would poll it.
    pub fn conn_setup_now(&self) -> Option<SetupView> {
        self.state().conn.setup.clone()
    }

    /// Puts the set-up in a stage (a look that ended, a host to confirm, an offer).
    pub fn set_conn_setup(&self, setup: Option<SetupView>) {
        self.state().conn.setup = setup;
    }

    /// The stage the next look comes to at once (the fake has no server); none: it keeps working.
    pub fn script_conn_look(&self, stage: Option<SetupStage>) {
        self.state().conn.script = stage;
    }

    pub(super) fn conn_setup_asked(&self, slot: Slot, ask: SetupAsk, epoch: Epoch) -> WebReply {
        let mut state = self.state();
        if let Some(reply) = state.conn.reply {
            return reply;
        }
        let script = state.conn.script.take();
        match ask {
            SetupAsk::Probe {
                address,
                user,
                password,
            } => {
                if state.conn.rows[ix(slot)].is_some() {
                    return WebReply::Failed;
                }
                state.conn.setup = Some(SetupView {
                    slot,
                    address: address.clone(),
                    user: user.clone(),
                    change: false,
                    stage: script.unwrap_or(SetupStage::Working),
                });
                state.conn.ops.push(ConnOp::Probe {
                    slot,
                    address,
                    user,
                    password,
                });
            }
            SetupAsk::Change => {
                let Some(row) = state.conn.rows[ix(slot)].as_ref() else {
                    return WebReply::Failed;
                };
                state.conn.setup = Some(SetupView {
                    slot,
                    address: row.settings.url.clone(),
                    user: row.settings.user.clone(),
                    change: true,
                    stage: script.unwrap_or(SetupStage::Working),
                });
                state.conn.ops.push(ConnOp::Change(slot));
            }
            SetupAsk::Confirm => {
                let Some(view) = state.conn.setup.as_mut().filter(|v| v.slot == slot) else {
                    return WebReply::Failed;
                };
                if !matches!(view.stage, SetupStage::Moved { .. }) {
                    return WebReply::Failed;
                }
                view.stage = script.unwrap_or(SetupStage::Working);
                state.conn.ops.push(ConnOp::Confirm(slot));
            }
            SetupAsk::Cancel => {
                state.conn.setup = None;
                state.conn.ops.push(ConnOp::Cancel(slot));
            }
            SetupAsk::Pick(pick) => return state.conn_picked(slot, pick, epoch),
        }
        WebReply::Saved
    }
}

impl State {
    /// The choice of the offer: a new row is connected with it, a connected row takes the names.
    fn conn_picked(&mut self, slot: Slot, pick: Pick, epoch: Epoch) -> WebReply {
        let Some(view) = self.conn.setup.take().filter(|v| v.slot == slot) else {
            return WebReply::Failed;
        };
        let SetupStage::Offered(offer) = &view.stage else {
            self.conn.setup = Some(view);
            return WebReply::Failed;
        };
        let names: Option<Vec<String>> = std::iter::once(pick.chosen)
            .chain(pick.others.iter().copied())
            .map(|n| offer.names.get(n).cloned())
            .collect();
        let Some(names) = names else {
            self.conn.setup = Some(view);
            return WebReply::Failed;
        };
        if let Some(row) = self.conn.rows[ix(slot)].as_mut() {
            row.picked = names;
        } else {
            let mut settings = ConnSettings::new(Kind::CalDav, epoch);
            settings.url.clone_from(&view.address);
            settings.user.clone_from(&view.user);
            settings.label.clone_from(&view.user);
            let card = ConnCard {
                slot,
                kind: Some(Kind::CalDav),
                status: ConnStatus {
                    line: Line::Connected {
                        last_read: None,
                        waiting: 0,
                    },
                    full: 0,
                    not_synced: 0,
                },
                read: None,
            };
            self.conn.rows[ix(slot)] = Some(Row {
                card,
                settings,
                first: FirstSync::Open(pick.sync),
                picked: names,
            });
        }
        self.conn.ops.push(ConnOp::Pick(slot, pick));
        WebReply::Saved
    }
}

impl FakeBackend {
    pub(super) fn conn_rows_view(&self) -> [ConnRow; 2] {
        self.state().conn_rows()
    }

    pub(super) fn conn_synced(&self) -> WebReply {
        let mut state = self.state();
        let reply = state.conn.sync.unwrap_or_else(|| {
            if state.conn.rows.iter().flatten().next().is_some() {
                WebReply::Saved
            } else {
                WebReply::Failed
            }
        });
        if reply == WebReply::Saved {
            state.conn.ops.push(ConnOp::SyncNow);
        }
        reply
    }

    pub(super) fn conn_changed(&self, slot: Slot, op: ConnOp) -> WebReply {
        let mut state = self.state();
        if let Some(reply) = state.conn.reply {
            return reply;
        }
        let Some(row) = state.conn.rows[ix(slot)].as_mut() else {
            return WebReply::Failed;
        };
        match op {
            ConnOp::Remind(_, on) => row.settings.remind = on,
            ConnOp::First(_, first) => match row.first {
                FirstSync::Open(_) => row.first = FirstSync::Open(Some(first)),
                FirstSync::Closed => return WebReply::Failed,
            },
            ConnOp::Disconnect(_) => state.conn.rows[ix(slot)] = None,
            _ => return WebReply::Failed,
        }
        state.conn.ops.push(op);
        WebReply::Saved
    }
}

impl FakeBackend {
    pub(super) fn sign_panel_view(&self) -> crate::backend::SignPanel {
        let state = self.state();
        crate::backend::SignPanel {
            ids: state.conn.ids.clone(),
            view: state.conn.sign_view.clone().unwrap_or(SignView::Idle),
        }
    }

    pub(super) fn client_app_saved(
        &self,
        kind: Kind,
        id: &str,
        tenant: &str,
        secret: bool,
    ) -> WebReply {
        let mut state = self.state();
        match state.conn.ids.apply(kind, id, tenant, secret) {
            Ok(()) => WebReply::Saved,
            Err(_) => WebReply::Failed,
        }
    }

    /// The real state and verifier, from a counter the fake draws seeds from; the address is the request's.
    pub(super) fn conn_connected(
        &self,
        connect: Connect,
        host: Option<&str>,
        own: &str,
    ) -> Option<String> {
        let mut state = self.state();
        let conn = &mut state.conn;
        let rows_free = Slot::ALL
            .into_iter()
            .filter(|slot| *slot == connect.slot || connect.both)
            .all(|slot| conn.rows[ix(slot)].is_none());
        let client = conn.ids.get(connect.kind)?.to_owned();
        if conn.sign_refuses || !rows_free {
            return None;
        }
        conn.sign_draws += 1;
        let base = conn.sign_draws * 0x1000;
        let seeds = Seeds::new(std::array::from_fn(|n| base + n as u64));
        let started = conn
            .sign
            .begin(connect, host, own, &mut seeds.source(), conn.sign_at)
            .ok()?;
        let url = authorize_url(&Authorize {
            kind: connect.kind,
            client_id: &client,
            tenant: conn.ids.tenant(),
            scopes: connect.scopes(),
            redirect_uri: FORWARDING_PAGE,
            started: &started,
        })
        .ok()?;
        conn.sign_view = Some(SignView::Waiting(connect));
        conn.ops.push(ConnOp::Connect(connect));
        Some(url)
    }

    pub(super) fn conn_finished(&self, text: &str, back: Back) -> WebReply {
        let mut state = self.state();
        let conn = &mut state.conn;
        if conn.sign.expire(conn.sign_at) && matches!(conn.sign_view, Some(SignView::Waiting(_))) {
            conn.sign_view = None;
        }
        let Ok(accepted) = conn.sign.take(text, conn.sign_at) else {
            return WebReply::Failed;
        };
        let connect = accepted.connect;
        let code = matches!(back, Back::Code(_));
        match back {
            Back::Code(code) => {
                let redeem = Redeem {
                    connect,
                    code,
                    verifier: accepted.verifier,
                };
                conn.redeems.push((connect, redeem.code.expose().clone()));
                conn.sign_view = Some(SignView::Redeeming(connect));
            }
            Back::Error(word) => {
                conn.sign_view = Some(SignView::Refused {
                    connect,
                    why: SignRefusal::of_error(&word),
                });
            }
        }
        conn.ops.push(ConnOp::Finish { code });
        WebReply::Saved
    }

    /// The client ids as the page saved them.
    pub fn client_ids(&self) -> ClientIds {
        self.state().conn.ids.clone()
    }

    /// Puts client ids in, as the device would hold them after boot.
    pub fn set_client_ids(&self, ids: ClientIds) {
        self.state().conn.ids = ids;
    }

    /// The sign-in's view as the page would show it.
    pub fn sign_view(&self) -> SignView {
        self.state()
            .conn
            .sign_view
            .clone()
            .unwrap_or(SignView::Idle)
    }

    /// Moves the sign-in's clock (the state's age).
    pub fn advance_sign(&self, by: Millis) {
        let mut state = self.state();
        state.conn.sign_at = Millis::new(state.conn.sign_at.get() + by.get());
    }

    /// The codes the device accepted, oldest first, with the Connect each was for.
    pub fn conn_redeems(&self) -> Vec<(Connect, String)> {
        self.state().conn.redeems.clone()
    }

    /// Makes the next **Connect** answer "not now".
    pub fn set_sign_refuses(&self, refuses: bool) {
        self.state().conn.sign_refuses = refuses;
    }
}
