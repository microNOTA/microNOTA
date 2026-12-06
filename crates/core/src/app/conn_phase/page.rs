// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page's Connections group changes in a row: the switch *Remind me of these on the device*, the first-sync answer
//! and **Disconnect**, each answered with `Saved` or `Failed` ([`App::conn_page_asked`]).
//!
//! * **Remind** writes the row's settings with the switch changed (`SettingsChange::Connection`); the application takes
//!   them when the executor has stored them ([`App::conn_row_stored`]), and the alarm follows without a read.
//! * **The first-sync answer** is kept in the row's state and saved to the card; it is only taken while no read has ended
//!   (afterwards it would change nothing), and the answer waits for the card.
//! * **Disconnect** removes the row's blob and its own secret through the settings; when they are stored the row's state
//!   file goes, the connection's links are dropped in one `link.drop` record (every item stays), and a Tasks row that signed
//!   in with the Calendar row's account keeps working with a secret of its own. Nothing is asked of the other side here
//!   (the revoke request is made before, where the provider has one). None of the three is taken while a connector session
//!   or an earlier change of a row is under way: the page says it could not.

use super::{ix, App};
use crate::app::connect::ConnApply;
use crate::app::{Effect, StoreCmd};
use crate::connect::apply::disconnect;
use crate::connect::conv::Batch;
use crate::connect::{ConnSettings, ConnStore, First, Slot};
use crate::settings::SettingsChange;
use crate::time::Millis;
use crate::web::{ConnAsk, Ticket, WebReply};

/// A first-sync answer waiting for the card.
#[derive(Debug, Clone, Copy)]
pub(super) struct FirstSave {
    ticket: Ticket,
    slot: Slot,
    /// The answer before, for a save the card refused.
    before: Option<First>,
}

impl App {
    /// The row's first-sync question: `Some` while the connection's state is here and no read has ended, with the
    /// answer given so far; `None` when it is not asked.
    pub fn conn_first_asked(&self, slot: Slot) -> Option<Option<First>> {
        let row = self.conns.rows[ix(slot)].as_ref()?;
        let state = row
            .state
            .as_deref()
            .filter(|s| s.belongs_to(&row.settings))?;
        state.is_first_read().then_some(state.first)
    }

    /// The page's change of a row (`WebEvent::Conn`).
    pub(in crate::app) fn conn_page_asked(
        &mut self,
        ticket: Ticket,
        slot: Slot,
        ask: ConnAsk,
        fx: &mut Vec<Effect>,
    ) {
        if self.connection(slot).is_none() || self.conn_page_busy() {
            return fx.push(Effect::WebReply(ticket, WebReply::Failed));
        }
        match ask {
            ConnAsk::List => self.conn_list_asked(ticket, slot, fx),
            ConnAsk::Remind(on) => self.conn_page_remind(ticket, slot, on, fx),
            ConnAsk::First(first) => self.conn_page_first(ticket, slot, first, fx),
            ConnAsk::Disconnect => self.conn_disconnect_asked(ticket, slot, fx),
        }
    }

    /// A connector session, a batch being applied or an earlier answer being saved: the row is not changed now.
    pub(super) fn conn_page_busy(&self) -> bool {
        self.tx.in_conn()
            || self.conn_disconnecting()
            || self.conns.wait.is_some()
            || self.conn_applying()
            || self.conns.first_save.is_some()
    }

    fn conn_page_remind(&mut self, ticket: Ticket, slot: Slot, on: bool, fx: &mut Vec<Effect>) {
        let Some(settings) = self.connection(slot).filter(|s| s.remind != on) else {
            return fx.push(Effect::WebReply(ticket, WebReply::Saved));
        };
        let next = ConnSettings {
            remind: on,
            ..settings.clone()
        };
        let change = SettingsChange::Connection {
            slot,
            settings: Some(Box::new(next)),
        };
        self.pending_settings
            .push_back((Some(ticket), change.clone()));
        fx.push(Effect::PersistSettings(change));
    }

    fn conn_page_first(&mut self, ticket: Ticket, slot: Slot, first: First, fx: &mut Vec<Effect>) {
        let open = self
            .conn_state(slot)
            .is_some_and(|state| state.is_first_read());
        let before = self.conn_state(slot).and_then(|state| state.first);
        if !open
            || self.conns.rows[ix(slot)]
                .as_ref()
                .is_none_or(|r| r.state.as_ref().is_none_or(|s| !s.belongs_to(&r.settings)))
        {
            return fx.push(Effect::WebReply(ticket, WebReply::Failed));
        }
        if before == Some(first) {
            return fx.push(Effect::WebReply(ticket, WebReply::Saved));
        }
        let Some(state) = self.conn_state_mut(slot) else {
            return fx.push(Effect::WebReply(ticket, WebReply::Failed));
        };
        state.first = Some(first);
        let state = Box::new(state.clone());
        self.conns.first_save = Some(FirstSave {
            ticket,
            slot,
            before,
        });
        fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Save {
            slot,
            state,
        })));
    }

    /// The card answered the save of a first-sync answer: `true` when it was this one.
    pub(super) fn conn_first_saved(
        &mut self,
        slot: Slot,
        saved: bool,
        fx: &mut Vec<Effect>,
    ) -> bool {
        let Some(save) = self.conns.first_save.filter(|save| save.slot == slot) else {
            return false;
        };
        self.conns.first_save = None;
        if !saved {
            if let Some(state) = self.conn_state_mut(slot) {
                state.first = save.before;
            }
        }
        let reply = if saved {
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        fx.push(Effect::WebReply(save.ticket, reply));
        true
    }

    /// The executor stored a row's settings: the application follows them (a row removed is a disconnect).
    pub(in crate::app) fn conn_row_stored(
        &mut self,
        now: Millis,
        slot: Slot,
        settings: Option<ConnSettings>,
        fx: &mut Vec<Effect>,
    ) {
        match settings {
            Some(settings) => self.set_connection(now, slot, Some(settings), fx),
            None => self.conn_disconnected(now, slot, fx),
        }
    }

    fn conn_disconnected(&mut self, now: Millis, slot: Slot, fx: &mut Vec<Effect>) {
        let Some((kind, epoch)) = self.connection(slot).map(|s| (s.kind, s.epoch)) else {
            return;
        };
        if slot == Slot::Cal {
            let shared = self.connection(Slot::Task).filter(|s| s.same_account);
            if let Some(task) = shared.cloned() {
                let own = ConnSettings {
                    same_account: false,
                    ..task
                };
                self.set_connection(now, Slot::Task, Some(own), fx);
            }
        }
        self.set_connection(now, slot, None, fx);
        fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Remove(slot))));
        let drop = ConnApply {
            slot,
            kind,
            epoch,
            lists: Vec::new(),
            items: Batch::default(),
            ends: false,
            window: None,
            first: false,
            records: vec![disconnect(slot, epoch)],
        };
        self.conn_apply(now, drop, fx);
        self.conns.orphans += 1;
    }
}
