// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's CalDAV set-up and its choose step in the App.
//!
//! * **The look** (`SetupAsk::Probe`, `Confirm`, `Change`): one job on a thread of its own with its TLS client
//!   (`Effect::ConnProbe`), started only while the home network is up and no session, update look or connector change holds
//!   the radio; the answer is `Event::ConnProbe`. A new connection's typed password stays in memory (never stored, never
//!   shown) until the choice is stored or the set-up ends: a failure clears it and **stores nothing**; another host found is
//!   kept for the user to confirm, and nothing goes there before.
//! * **The choice** (`Pick`): for a new connection the settings and the password are written together
//!   (`SettingsChange::ConnectCalDav`) and, once stored, the row takes its state (the choice and the first-sync answer) and
//!   the card keeps it; for a connected row only the state changes. Changing the calendar, or the default list of Tasks,
//!   drops the row's links (every item stays, unlinked) and starts its reads over; the other lists change on their own.
//! * A set-up that is not under way is forgotten when the home network is left. `Debug` prints sizes only.

use super::{ix, App, Row};
use crate::app::connect::ConnApply;
use crate::app::{Effect, StoreCmd};
use crate::connect::apply::disconnect;
use crate::connect::caldav::{Cause, Collection, Found, Moved, Probe, Probed};
use crate::connect::conv::{Batch, Host};
use crate::connect::{
    address_ok, password_ok, user_ok, Chosen, ConnSettings, ConnState, ConnStore, Epoch, Kind,
    ListChoice, Offer, Pick, SetupAsk, SetupStage, SetupView, Slot,
};
use crate::params::P_CONN_LISTS;
use crate::settings::{Secret, SettingsChange};
use crate::text::pct::eq_decoded;
use crate::time::{Millis, UnixSecs};
use crate::web::{Ticket, WebReply};

/// How far the set-up has come.
enum Stage {
    Working,
    Failed(Cause),
    Moved(Moved),
    Offered { list: Vec<Collection> },
}

/// The set-up of one row.
pub(super) struct Run {
    slot: Slot,
    /// The address as it is kept if the connection is made (the confirmed host's, after a move).
    address: String,
    user: String,
    /// The typed password, until the set-up ends; none for a connected row (the executor reads its own).
    password: Option<Secret<String>>,
    change: bool,
    confirmed: Option<Host>,
    stage: Stage,
    /// The state of a new connection while its settings are being written.
    saving: Option<(Epoch, Box<ConnState>)>,
}

/// What a step of the set-up answers.
enum Done {
    Now(bool),
    /// The answer follows the settings' write.
    Later,
}

impl App {
    /// The set-up under way, for the page.
    pub fn conn_setup(&self) -> Option<SetupView> {
        let Some(run) = self.conns.setup.as_ref() else {
            return self.conn_choose_view();
        };
        let stage = match &run.stage {
            Stage::Working => SetupStage::Working,
            Stage::Failed(cause) => SetupStage::Failed(*cause),
            Stage::Moved(moved) => SetupStage::Moved {
                host: moved.host.url(""),
            },
            Stage::Offered { list } => SetupStage::Offered(self.conn_offer(
                run.slot,
                list.iter().map(|c| (c.id.as_str(), c.name.as_str())),
            )),
        };
        Some(SetupView {
            slot: run.slot,
            address: run.address.clone(),
            user: run.user.clone(),
            change: run.change,
            stage,
        })
    }

    /// The names of what a connected CalDAV row syncs: the calendar, or the default list and then the others.
    pub fn conn_picked(&self, slot: Slot) -> Vec<String> {
        let Some(state) = self.conn_state(slot) else {
            return Vec::new();
        };
        if self.connection(slot).is_none() {
            return Vec::new();
        }
        match slot {
            Slot::Cal => state.cal.iter().map(|c| c.name.clone()).collect(),
            Slot::Task => {
                let defaults = state.lists.iter().filter(|l| l.default);
                let others = state.lists.iter().filter(|l| !l.default);
                defaults.chain(others).map(|l| l.name.clone()).collect()
            }
        }
    }

    /// What is chosen now among `list` (id and name), by place.
    pub(super) fn conn_offer<'a>(
        &self,
        slot: Slot,
        list: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    ) -> Offer {
        let at = |id: &str| list.clone().position(|(other, _)| eq_decoded(other, id));
        let state = self.conn_state(slot);
        let (mut chosen, mut others) = (None, Vec::new());
        if let Some(state) = state {
            match slot {
                Slot::Cal => chosen = state.cal.as_ref().and_then(|c| at(&c.id)),
                Slot::Task => {
                    for choice in &state.lists {
                        match (at(&choice.id), choice.default) {
                            (Some(n), true) => chosen = Some(n),
                            (Some(n), false) => others.push(n),
                            (None, _) => {}
                        }
                    }
                }
            }
        }
        Offer {
            names: list.map(|(_, name)| name.to_owned()).collect(),
            chosen,
            others,
        }
    }

    /// The page's step of the set-up (`WebEvent::ConnSetup`).
    pub(in crate::app) fn conn_setup_asked(
        &mut self,
        now: Millis,
        ticket: Ticket,
        slot: Slot,
        ask: SetupAsk,
        epoch: Epoch,
        fx: &mut Vec<Effect>,
    ) {
        if self.connection(slot).is_some_and(|s| s.kind.is_oauth()) {
            let ok = self.conn_choose_asked(now, slot, ask, fx);
            let reply = if ok {
                WebReply::Saved
            } else {
                WebReply::Failed
            };
            return fx.push(Effect::WebReply(ticket, reply));
        }
        let done = match ask {
            SetupAsk::Probe {
                address,
                user,
                password,
            } => Done::Now(self.setup_probe(slot, address, user, password, fx)),
            SetupAsk::Change => Done::Now(self.setup_change(slot, fx)),
            SetupAsk::Confirm => Done::Now(self.setup_confirm(slot, fx)),
            SetupAsk::Cancel => Done::Now(self.setup_cancel(slot)),
            SetupAsk::Pick(pick) => self.setup_pick(now, ticket, slot, &pick, epoch, fx),
        };
        if let Done::Now(ok) = done {
            let reply = if ok {
                WebReply::Saved
            } else {
                WebReply::Failed
            };
            fx.push(Effect::WebReply(ticket, reply));
        }
    }

    /// Nothing holds the radio or the TLS client, no change of a row is under way and no look runs.
    fn setup_free(&self) -> bool {
        self.tx_radio.station.is_some()
            && !self.tx.is_running()
            && !self.look.running()
            && !self.look.check_pending()
            && !self.conn_page_busy()
            && self
                .conns
                .setup
                .as_ref()
                .is_none_or(|run| !matches!(run.stage, Stage::Working) && run.saving.is_none())
    }

    fn setup_start(&mut self, run: Run, probe: Probe, fx: &mut Vec<Effect>) {
        self.conns.setup = Some(run);
        self.look.probe_started();
        fx.push(Effect::ConnProbe(Box::new(probe)));
    }

    fn setup_probe(
        &mut self,
        slot: Slot,
        address: String,
        user: String,
        password: Secret<String>,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if self.connection(slot).is_some()
            || !self.setup_free()
            || !address_ok(&address)
            || !user_ok(&user)
            || !password_ok(password.expose())
        {
            return false;
        }
        let probe = Probe {
            slot,
            address: address.clone(),
            user: user.clone(),
            password: Some(password.clone()),
            confirmed: None,
        };
        let run = Run {
            slot,
            address,
            user,
            password: Some(password),
            change: false,
            confirmed: None,
            stage: Stage::Working,
            saving: None,
        };
        self.setup_start(run, probe, fx);
        true
    }

    /// A connected CalDAV row looks again with its own address, user and password.
    fn setup_change(&mut self, slot: Slot, fx: &mut Vec<Effect>) -> bool {
        let Some(settings) = self.connection(slot).filter(|s| s.kind == Kind::CalDav) else {
            return false;
        };
        if !self.setup_free() || self.conn_state(slot).is_none() {
            return false;
        }
        let (address, user) = (settings.url.clone(), settings.user.clone());
        let probe = Probe {
            slot,
            address: address.clone(),
            user: user.clone(),
            password: None,
            confirmed: None,
        };
        let run = Run {
            slot,
            address,
            user,
            password: None,
            change: true,
            confirmed: None,
            stage: Stage::Working,
            saving: None,
        };
        self.setup_start(run, probe, fx);
        true
    }

    /// The user agreed to the other host: the look goes on there with the same credentials.
    fn setup_confirm(&mut self, slot: Slot, fx: &mut Vec<Effect>) -> bool {
        if !self.setup_free() {
            return false;
        }
        let Some(run) = self.conns.setup.as_mut().filter(|r| r.slot == slot) else {
            return false;
        };
        let Stage::Moved(moved) = &run.stage else {
            return false;
        };
        let probe = Probe {
            slot,
            address: moved.url(),
            user: run.user.clone(),
            password: run.password.clone(),
            confirmed: Some(moved.host.clone()),
        };
        run.address = moved.host.url("");
        run.confirmed = Some(moved.host.clone());
        run.stage = Stage::Working;
        self.look.probe_started();
        fx.push(Effect::ConnProbe(Box::new(probe)));
        true
    }

    /// The set-up is forgotten, with the typed password; a look under way cannot be called back.
    fn setup_cancel(&mut self, slot: Slot) -> bool {
        match self.conns.setup.as_ref().filter(|r| r.slot == slot) {
            Some(run) if matches!(run.stage, Stage::Working) || run.saving.is_some() => false,
            Some(_) => {
                self.conns.setup = None;
                true
            }
            None => true,
        }
    }

    /// The set-up is dropped when the home network is left (no look under way).
    pub(super) fn setup_left_home(&mut self) {
        let under_way = self
            .conns
            .setup
            .as_ref()
            .is_some_and(|run| matches!(run.stage, Stage::Working) || run.saving.is_some());
        if !under_way {
            self.conns.setup = None;
        }
    }

    /// The look ended.
    pub(in crate::app) fn conn_probed(
        &mut self,
        now: Millis,
        probed: Probed,
        fx: &mut Vec<Effect>,
    ) {
        self.look.probe_ended();
        if let Some(run) = self
            .conns
            .setup
            .as_mut()
            .filter(|r| r.slot == probed.slot && matches!(r.stage, Stage::Working))
        {
            match probed.result {
                Ok(Found::Collections { list, .. }) => run.stage = Stage::Offered { list },
                Ok(Found::Moved(moved)) => run.stage = Stage::Moved(moved),
                Err(cause) => {
                    run.password = None;
                    run.stage = Stage::Failed(cause);
                }
            }
        }
        self.look_ended(now, fx);
    }

    fn setup_pick(
        &mut self,
        now: Millis,
        ticket: Ticket,
        slot: Slot,
        pick: &Pick,
        epoch: Epoch,
        fx: &mut Vec<Effect>,
    ) -> Done {
        if self.conn_page_busy() {
            return Done::Now(false);
        }
        let Some(run) = self.conns.setup.as_ref().filter(|r| r.slot == slot) else {
            return Done::Now(false);
        };
        let Stage::Offered { list } = &run.stage else {
            return Done::Now(false);
        };
        if run.saving.is_some() {
            return Done::Now(false);
        }
        let own = |n: usize| {
            list.get(n).map(|c| Chosen {
                id: c.id.clone(),
                name: c.name.clone(),
            })
        };
        let Some(chosen) = chosen_of(slot, &own, pick) else {
            return Done::Now(false);
        };
        if run.change {
            Done::Now(self.setup_changed(now, slot, &chosen, fx))
        } else {
            self.setup_connect(now, ticket, slot, epoch, &chosen, pick, fx)
        }
    }

    /// A new connection: the settings and the password are written, the row takes its state when they are stored.
    #[allow(clippy::too_many_arguments)] // the step's own inputs
    fn setup_connect(
        &mut self,
        now: Millis,
        ticket: Ticket,
        slot: Slot,
        epoch: Epoch,
        chosen: &Picked,
        pick: &Pick,
        fx: &mut Vec<Effect>,
    ) -> Done {
        let utc = self.tx_clock(now).utc.map_or(0, UnixSecs::get);
        let Some(run) = self.conns.setup.as_mut() else {
            return Done::Now(false);
        };
        let Some(password) = run.password.clone() else {
            return Done::Now(false);
        };
        let mut settings = ConnSettings::new(Kind::CalDav, epoch);
        settings.url.clone_from(&run.address);
        settings.user.clone_from(&run.user);
        settings.label.clone_from(&run.user);
        if settings.validate().is_err() {
            return Done::Now(false);
        }
        let mut state = ConnState::new(Kind::CalDav, epoch, UnixSecs::new(utc));
        state.first = pick.sync;
        apply_choice(&mut state, slot, chosen);
        run.saving = Some((epoch, Box::new(state)));
        let change = SettingsChange::ConnectCalDav {
            slot,
            settings: Box::new(settings),
            password,
        };
        self.pending_settings
            .push_back((Some(ticket), change.clone()));
        fx.push(Effect::PersistSettings(change));
        Done::Later
    }

    /// The write of a new connection's settings and password succeeded: the row takes them and its state.
    pub(in crate::app) fn conn_caldav_stored(
        &mut self,
        now: Millis,
        slot: Slot,
        settings: ConnSettings,
        fx: &mut Vec<Effect>,
    ) {
        let saved = self
            .conns
            .setup
            .take()
            .filter(|run| run.slot == slot)
            .and_then(|run| run.saving);
        self.set_connection(now, slot, Some(settings), fx);
        let (Some((epoch, state)), Some(Row { settings, .. })) =
            (saved, self.conns.rows[ix(slot)].as_ref())
        else {
            return;
        };
        if settings.epoch != epoch {
            return;
        }
        let kept = state.clone();
        if let Some(row) = self.conns.rows[ix(slot)].as_mut() {
            row.state = Some(state);
        }
        fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Save {
            slot,
            state: kept,
        })));
    }

    /// The write failed: the choice is still the user's to make again.
    pub(in crate::app) fn conn_caldav_unsaved(&mut self, slot: Slot) {
        if let Some(run) = self.conns.setup.as_mut().filter(|r| r.slot == slot) {
            run.saving = None;
        }
    }

    /// A connected row takes a new choice: its links go when the calendar or the default list changed.
    pub(super) fn setup_changed(
        &mut self,
        now: Millis,
        slot: Slot,
        chosen: &Picked,
        fx: &mut Vec<Effect>,
    ) -> bool {
        let Some((kind, epoch)) = self.connection(slot).map(|s| (s.kind, s.epoch)) else {
            return false;
        };
        let Some(state) = self.conn_state_mut(slot) else {
            return false;
        };
        let moved = apply_choice(state, slot, chosen);
        if moved {
            start_over(state);
        }
        let state = Box::new(state.clone());
        fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Save {
            slot,
            state,
        })));
        self.conns.dirty = true;
        if moved {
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
        self.conns.setup = None;
        true
    }
}

/// The collections of a pick, copied: the calendar (or the default list) and the other lists.
pub(super) struct Picked {
    first: Chosen,
    others: Vec<Chosen>,
}

/// The pick as collections, `None` when an index is outside the offer, repeated, or too many lists.
pub(super) fn chosen_of(
    slot: Slot,
    own: &dyn Fn(usize) -> Option<Chosen>,
    pick: &Pick,
) -> Option<Picked> {
    let first = own(pick.chosen)?;
    if slot == Slot::Cal && !pick.others.is_empty() {
        return None;
    }
    let mut seen = vec![pick.chosen];
    let mut others = Vec::new();
    for &n in &pick.others {
        if seen.contains(&n) {
            return None;
        }
        seen.push(n);
        others.push(own(n)?);
    }
    (seen.len() <= P_CONN_LISTS).then_some(Picked { first, others })
}

/// Puts the choice into the state; `true` when the calendar, or the default list of Tasks, is another than before (the
/// links of the old one would read as deleted).
fn apply_choice(state: &mut ConnState, slot: Slot, chosen: &Picked) -> bool {
    match slot {
        Slot::Cal => {
            let moved = state
                .cal
                .as_ref()
                .is_some_and(|c| !eq_decoded(&c.id, &chosen.first.id));
            state.cal = Some(chosen.first.clone());
            moved
        }
        Slot::Task => {
            let before = state.lists.iter().find(|l| l.default).map(|l| l.id.clone());
            let lists = std::iter::once(&chosen.first)
                .chain(&chosen.others)
                .enumerate()
                .map(|(n, c)| {
                    let kept = state.lists.iter().find(|l| eq_decoded(&l.id, &c.id));
                    ListChoice {
                        id: c.id.clone(),
                        name: c.name.clone(),
                        project: kept.map_or(0, |l| l.project),
                        default: n == 0,
                        cursor: kept.and_then(|l| l.cursor.clone()),
                    }
                })
                .collect();
            state.lists = lists;
            before.is_some_and(|id| !eq_decoded(&id, &chosen.first.id))
        }
    }
}

/// The reads start over at the new place; the first-sync answer and the connect time stay.
fn start_over(state: &mut ConnState) {
    state.cursor = None;
    state.window = None;
    state.margin.clear();
    state.last = crate::connect::Last::default();
    state.problem = None;
    state.full = 0;
    for list in &mut state.lists {
        list.cursor = None;
    }
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Setup({}, change {}, typed {})",
            self.slot.number(),
            self.change,
            self.password.is_some()
        )
    }
}
