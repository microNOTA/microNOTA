// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' phase in the App: what the session machine
//! (`transcribe::session::conn`) asks of the `app`, answered one step at a time, each with `Sync::conn_done` only after the
//! card has what the step needs (the next request never goes before the last record's `Appended`).
//!
//! * **Rows.** [`App::set_connections`] (boot) and [`App::set_connection`] (the page) hand the App each row's settings; the
//!   state `NOTA/CONN/Cn.JSN` is loaded once the card is up (a state that is missing, damaged or another connection's is a new
//!   one: a first sync), and kept in memory; it goes to the card with `ConnStore::Save` after a batch, a read, a settled
//!   push and the turn's end. `ConnWork` is computed from the rows, the clock, the zone and the cached count of what waits
//!   (`push::startable`, recounted when the agenda changed and the phase is not running).
//! * **A push** is built from the agenda as it is then (`push::build`, the notes of its puts kept); the answer's confirmed
//!   changes become one `link.set` record and the confirmed deletes a `link.gone`, written through the edit queue before
//!   the next request (`ConnApply.records`); a refusal is noted on the state and the item is not sent again in the turn.
//! * **A read** is applied batch by batch (`App::conn_apply`, the report awaited), the position (`resume`) is stored with
//!   the batch, the cursor of a list at the read's end only if every batch was applied whole; a full listing that was kept
//!   whole concludes the deletes of the linked items it lacks (`apply::missing`); the last read of a Tasks turn ends with
//!   the batch that settles the held deletes (`ConnApply.ends`, also at the turn's end when a read stopped another way).
//! * **The turn's end** records the read time (every read ended whole) or the failure, and saves the state.
//!
//! * **Signing in** (`sign.rs`): the client ids, Connect and the return of the browser; **jobs** (`job.rs`): the code redeemed,
//!   the account's lists, a sign-in taken back before a disconnect, a renewed refresh token stored.
//!
//! Nothing here prints a name, a title, an id or a cursor: `Debug` of the values prints counts.

mod choose;
mod job;
mod page;
mod setup;
mod sign;
mod start;

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use super::connect::ConnApply;
use super::{App, Effect, StoreCmd};
use crate::connect::apply::missing;
use crate::connect::caldav::{KnownLink, Table};
use crate::connect::conv::{Batch, Batcher, Refusal};
use crate::connect::phase::{Ask, Built, ConnOut, ReadAsk, Settle, Spot, Store};
use crate::connect::push::{self, Note, Plan, Settled};
use crate::connect::window::window;
use crate::connect::{
    first_read, project_for, ConnEvent, ConnSettings, ConnState, ConnStore, ConnWork, Kind, Link,
    ReadCursor, Remind, Slot, SlotWork, Window,
};
use crate::params::K_CONN_SEEN_MAX;
use crate::time::{Millis, UnixSecs};

/// Keys of refused items a turn remembers (so as not to send them again in it); beyond, one more try is made.
const SKIP_MAX: usize = 64;

const fn ix(slot: Slot) -> usize {
    slot.number() as usize - 1
}

/// One row: its settings and, once the card has answered, its state.
struct Row {
    settings: ConnSettings,
    state: Option<Box<ConnState>>,
    /// A `Load` is out.
    loading: bool,
    /// The last `Load` failed (no card): asked again when the card is back.
    failed: bool,
}

/// What a connection's turn has done so far in this session.
#[derive(Default)]
struct Turn {
    /// Reads that ended (the list in flight is the `reads`-th for a kind that reads each list on its own): a request that
    /// failed and is made again asks for the same read.
    reads: usize,
    /// The turn's first read began (`begin_read` is called once).
    begun: bool,
    /// The held deletes of the Tasks row were settled (`ConnApply.ends`).
    ends_sent: bool,
    /// A batch could not be applied whole: the cursor stays and no read time is recorded.
    incomplete: bool,
    /// Hashes of the ids and hrefs the read in flight listed (one block, no string per item); `None`: too
    /// many to track, no delete is concluded from it.
    listed: Option<Vec<u64>>,
    /// Keys the other side refused in this turn.
    skip: Vec<String>,
    /// The read starts over from a full listing (the last one left items the device had no room for).
    refull: bool,
    /// The cursors of the lists read so far, stored together after the last one: a delete held for the end of the row
    /// (a task that moved to another list) is not lost to a cut between two lists.
    pending: Vec<(usize, Option<ReadCursor>)>,
}

/// How a read's end or a turn's end goes on once its batches are applied.
enum EndStep {
    Read {
        cursor: Option<ReadCursor>,
        refused: Vec<Refusal>,
        /// The lines that replace the state's margin, when the read says so.
        margin: Option<Vec<String>>,
        /// The last read of the row: the cursors of the lists before it are stored with its own.
        last: bool,
    },
    Turn {
        read: bool,
        fail: Option<crate::connect::phase::Fail>,
    },
}

struct Ending {
    slot: Slot,
    step: EndStep,
    batches: VecDeque<ConnApply>,
}

/// What the report of the batch in the queue is for.
enum Then {
    /// The `conn.pending` records of a push are written: its requests go out now.
    Pend {
        slot: Slot,
        puts: crate::connect::phase::Puts,
    },
    Settle {
        slot: Slot,
        settled: Settled,
    },
    Batch {
        slot: Slot,
        resume: Option<ReadCursor>,
    },
    Ending(Box<Ending>),
}

/// The one thing the phase waits for before it calls `Sync::conn_done` (or builds the next push).
enum Wait {
    /// The agenda is not in memory (a capture let it go): the push is built when it is back.
    Agenda(Slot),
    Applying(Then),
    Kept(Slot),
    Saved(Slot),
}

#[derive(Default)]
pub(super) struct ConnPhase {
    rows: [Option<Row>; 2],
    /// What waits per row (`push::startable`), counted when the agenda changed and no phase runs.
    waiting: [u32; 2],
    counted: Option<u64>,
    dirty: bool,
    turns: [Turn; 2],
    wait: Option<Wait>,
    /// The notes of the push in flight.
    notes: Vec<Note>,
    /// Batches of a session that ended whose reports are still to come.
    orphans: usize,
    /// The page's CalDAV set-up under way (`setup`).
    setup: Option<setup::Run>,
    /// The items the session's reads changed on the device, per row (`Applied::changes`): the toast's count.
    changes: [u32; 2],
    /// When a session starts for the connectors (`conn_phase/start.rs`).
    start: start::Start,
    /// The first-sync answer the page gave, until the card has it (`conn_phase/page.rs`).
    first_save: Option<page::FirstSave>,
    /// The client ids and the sign-in under way (`conn_phase/sign.rs`).
    sign: sign::Sign,
    /// What the page asked of the next session besides a sync (`conn_phase/job.rs`).
    jobs: job::Jobs,
}

impl ConnPhase {
    /// The phase of a boot by `wake`: it decides whether the connectors' wake trigger comes (an alarm wake never starts a session for them).
    pub(super) fn at_boot(wake: super::Wake) -> ConnPhase {
        ConnPhase {
            start: start::Start::at_boot(wake),
            ..ConnPhase::default()
        }
    }
}

impl fmt::Debug for ConnPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ConnPhase(rows {}, waiting {:?}, waits {})",
            self.rows.iter().flatten().count(),
            self.waiting,
            self.wait.is_some()
        )
    }
}

impl App {
    /// The rows' settings at boot (call before `start`, with the NVS's `c1` and `c2`): the switches
    /// *Remind me of these on the device* follow them. The states are loaded once the card is up.
    pub fn set_connections(&mut self, rows: [Option<ConnSettings>; 2]) {
        for slot in Slot::ALL {
            self.conns.rows[ix(slot)] = rows[ix(slot)].clone().map(|settings| Row {
                settings,
                state: None,
                loading: false,
                failed: false,
            });
        }
        let remind = self.conn_remind();
        self.remind_at_boot(remind);
    }

    /// A row's settings changed (connected, disconnected, a switch flipped, a new Connect): the state follows when the
    /// connection is another one, the alarm is computed again for the switches.
    pub fn set_connection(
        &mut self,
        now: Millis,
        slot: Slot,
        settings: Option<ConnSettings>,
        fx: &mut Vec<Effect>,
    ) {
        let kept = self.conns.rows[ix(slot)].take();
        let mut same = false;
        self.conns.rows[ix(slot)] = settings.map(|settings| {
            same = kept.as_ref().is_some_and(|row| {
                row.settings.kind == settings.kind && row.settings.epoch == settings.epoch
            });
            match kept {
                Some(row) if same => Row { settings, ..row },
                _ => Row {
                    settings,
                    state: None,
                    loading: false,
                    failed: false,
                },
            }
        });
        if !same {
            self.conn_read_forgotten(slot, fx);
        }
        self.conns.dirty = true;
        let remind = self.conn_remind();
        self.set_remind(now, remind, fx);
    }

    /// A row's settings as the App holds them.
    pub fn connection(&self, slot: Slot) -> Option<&ConnSettings> {
        self.conns.rows[ix(slot)].as_ref().map(|row| &row.settings)
    }

    /// What waits to go out from a row, as last counted (the card shows it).
    pub(super) fn conn_waiting(&self, slot: Slot) -> u32 {
        self.conns.waiting[ix(slot)]
    }

    /// A row's state, once the card has been asked.
    pub fn conn_state(&self, slot: Slot) -> Option<&ConnState> {
        self.conns.rows[ix(slot)].as_ref()?.state.as_deref()
    }

    fn conn_remind(&self) -> Remind {
        Remind::of(self.connection(Slot::Cal), self.connection(Slot::Task))
    }

    fn conn_row(&self, slot: Slot) -> Option<(&ConnSettings, &ConnState)> {
        let row = self.conns.rows[ix(slot)].as_ref()?;
        Some((&row.settings, row.state.as_deref()?))
    }

    fn conn_state_mut(&mut self, slot: Slot) -> Option<&mut ConnState> {
        self.conns.dirty = true;
        self.conns.rows[ix(slot)].as_mut()?.state.as_deref_mut()
    }

    /// What the connectors have to do, as the App knows it now.
    pub(super) fn conn_work(&self) -> ConnWork {
        let mut work = ConnWork::default();
        let utc = self.tx_clock(self.last_now).utc;
        for slot in Slot::ALL {
            let Some((settings, state)) = self.conn_row(slot) else {
                continue;
            };
            let ready = settings.validate().is_ok()
                && settings.kind.offered()
                && state.belongs_to(settings)
                && !state.is_stopped()
                && self.saved_zone.is_some()
                && utc.is_some()
                && !self.conn_choosing(slot);
            work.set(
                slot,
                SlotWork {
                    ready,
                    waiting: self.conns.waiting[ix(slot)],
                    read_due: false,
                    oauth: settings.kind.is_oauth(),
                    first: first_read(Some(state), settings),
                },
            );
        }
        work.capture = self.org_blocked();
        self.conn_jobs(&mut work);
        work
    }

    /// Runs at the end of every event: the states are asked for, the awaited report is taken, the count of what waits is
    /// made again when the agenda changed, and the session machine is told the work.
    pub(super) fn conn_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.conn_load(fx);
        self.conn_poll(now, fx);
        let running = self.tx.in_conn() || self.conns.wait.is_some();
        match self.agenda() {
            None => self.conns.counted = None,
            Some(_) if running => {}
            Some(_) => {
                let seq = self.agenda_seq();
                if self.conns.dirty || self.conns.counted != Some(seq) {
                    let (before, counted) = (self.conns.waiting, self.conns.counted.is_some());
                    self.conn_recount(now);
                    self.conns.counted = Some(seq);
                    self.conns.dirty = false;
                    if counted {
                        self.conn_web_changed(now, before);
                    }
                }
            }
        }
        self.tx.set_conn(self.conn_work());
        self.conn_wake_check(now, fx);
        self.conn_web_settle(now, fx);
    }

    fn conn_load(&mut self, fx: &mut Vec<Effect>) {
        for slot in Slot::ALL {
            let card = self.card_ok;
            let Some(row) = self.conns.rows[ix(slot)].as_mut() else {
                continue;
            };
            if !card {
                row.failed = false;
                continue;
            }
            if row.state.is_none() && !row.loading && !row.failed {
                row.loading = true;
                fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Load {
                    slot,
                    settings: row.settings.clone(),
                })));
            }
        }
    }

    fn conn_recount(&mut self, now: Millis) {
        let utc = self.tx_clock(now).utc;
        let mut counts = [0u32; 2];
        if let Some(agenda) = self.agenda() {
            for slot in Slot::ALL {
                if let Some((settings, state)) = self.conn_row(slot) {
                    counts[ix(slot)] = push::startable(agenda, state, settings, slot, utc);
                }
            }
        }
        self.conns.waiting = counts;
    }

    /// A capture started or ended while web mode runs: the phase's request in flight is dropped, or the held phase goes
    /// on; beside `outlet_gate`.
    pub(super) fn conn_gate(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let outputs = self.tx.conn_gate(self.org_blocked(), &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// The session ended: what the phase waited for is over, and the report of a batch still being written is dropped.
    /// The items its reads changed make one toast when the screen is on.
    pub(super) fn conn_session_ended(&mut self, fx: &mut Vec<Effect>) {
        self.conn_jobs_ended(fx);
        let changes = std::mem::take(&mut self.conns.changes);
        self.synced_toast(changes, fx);
        if let Some(Wait::Applying(_)) = self.conns.wait.take() {
            if self.conn_applied().is_none() {
                self.conns.orphans += 1;
            }
        }
        self.conns.turns = [Turn::default(), Turn::default()];
        self.conns.notes.clear();
        self.conns.counted = None;
    }

    fn conn_done(&mut self, now: Millis, slot: Slot, fx: &mut Vec<Effect>) {
        let outputs = self.tx.conn_done(slot, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    // --- what the machine asks ------------------------------------------------------------------------------------

    pub(super) fn conn_phase_out(&mut self, now: Millis, out: ConnOut, fx: &mut Vec<Effect>) {
        match out {
            ConnOut::Build {
                slot,
                ask: Ask::Push,
            } => self.conn_build_push(now, slot, fx),
            ConnOut::Build {
                slot,
                ask: Ask::Read,
            } => self.conn_build_read(now, slot, fx),
            ConnOut::Settle { slot, settle } => self.conn_settled(now, slot, &settle, fx),
            ConnOut::Apply {
                slot,
                batch,
                resume,
            } => self.conn_batch(now, slot, batch, resume, fx),
            ConnOut::Seen { slot, lines } => {
                self.conn_listed(slot, lines.iter().map(|l| hash(&l.href)));
                self.conns.wait = Some(Wait::Kept(slot));
                fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Seen {
                    slot,
                    lines,
                })));
            }
            ConnOut::Store { slot, store } => self.conn_stored(now, slot, store, fx),
            ConnOut::Signed {
                slot,
                connect,
                refresh,
                label,
            } => {
                self.conn_signed(now, connect, refresh, label, fx);
                self.conn_done(now, slot, fx);
            }
            ConnOut::SignFailed { slot, why } => {
                self.conn_sign_failed(why);
                self.conn_done(now, slot, fx);
            }
            ConnOut::Offered { slot, lists } => {
                self.conn_offer_made(slot, lists);
                self.conn_done(now, slot, fx);
            }
            ConnOut::Revoked { slot } => {
                self.conn_revoked(slot, fx);
                self.conn_done(now, slot, fx);
            }
        }
    }

    fn conn_built(&mut self, now: Millis, slot: Slot, built: Option<Built>, fx: &mut Vec<Effect>) {
        let outputs = self.tx.conn_built(slot, built, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    fn conn_build_push(&mut self, now: Millis, slot: Slot, fx: &mut Vec<Effect>) {
        if self.agenda().is_none() && self.card_ok && self.agenda_books.failure.is_none() {
            self.want_agenda();
            self.conns.wait = Some(Wait::Agenda(slot));
            return;
        }
        let utc = self.tx_clock(now).utc;
        let built = match (self.conn_row(slot), self.agenda()) {
            (Some((settings, state)), Some(agenda)) => push::build(&Plan {
                agenda,
                state,
                settings,
                slot,
                now: utc,
                zone: self.zone_name,
                skip: &self.conns.turns[ix(slot)].skip,
            }),
            _ => None,
        };
        let Some(built) = built else {
            return self.conn_built(now, slot, None, fx);
        };
        if let Some(state) = self.conn_state_mut(slot) {
            for (name, why) in &built.refused {
                state.refuse(name, *why);
            }
        }
        let sends = !built.puts.is_empty();
        self.conns.notes = built.notes;
        if sends && !built.pending.is_empty() {
            return self.conn_pend(now, slot, built.pending, built.puts, fx);
        }
        self.conn_built(now, slot, sends.then_some(Built::Push(built.puts)), fx);
    }

    /// Creates that carry no key are written down before their request, so a read can tell whether one went through when its
    /// answer is lost; the push goes out once the records are on the card.
    fn conn_pend(
        &mut self,
        now: Millis,
        slot: Slot,
        records: Vec<crate::agenda::journal::Op>,
        puts: crate::connect::phase::Puts,
        fx: &mut Vec<Effect>,
    ) {
        let Some(mut order) = self.conn_order(slot, Batch::new(), false) else {
            return self.conn_built(now, slot, None, fx);
        };
        order.records = records;
        self.conns.wait = Some(Wait::Applying(Then::Pend { slot, puts }));
        self.conn_apply(now, order, fx);
    }

    /// The answer to a push: its confirmed changes are linked by one record before anything else is asked.
    fn conn_settled(&mut self, now: Millis, slot: Slot, answer: &Settle, fx: &mut Vec<Effect>) {
        let notes = std::mem::take(&mut self.conns.notes);
        let Some(epoch) = self.connection(slot).map(|s| s.epoch) else {
            return self.conn_done(now, slot, fx);
        };
        let settled = push::settle(slot, epoch, &notes, answer);
        let skip = &mut self.conns.turns[ix(slot)].skip;
        let room = SKIP_MAX.saturating_sub(skip.len());
        skip.extend(settled.skip.iter().take(room).cloned());
        if settled.ops.is_empty() {
            return self.conn_settled_state(now, slot, &settled, fx);
        }
        let Some(mut order) = self.conn_order(slot, Batch::new(), false) else {
            return self.conn_done(now, slot, fx);
        };
        order.records = settled.ops.clone();
        self.conns.wait = Some(Wait::Applying(Then::Settle { slot, settled }));
        self.conn_apply(now, order, fx);
    }

    /// The push's refusals and lists go on the state and to the card; then the machine goes on.
    fn conn_settled_state(
        &mut self,
        now: Millis,
        slot: Slot,
        settled: &Settled,
        fx: &mut Vec<Effect>,
    ) {
        let mut changed = false;
        if let Some(state) = self.conn_state_mut(slot) {
            for (list, project, name) in &settled.lists {
                changed |= state.list_synced(list, *project, name);
            }
            for name in &settled.fine {
                changed |= state.refused.iter().any(|r| &r.item == name);
                state.unrefuse(name);
            }
            for (name, why) in &settled.refused {
                changed |= state.refuse(name, *why);
            }
        }
        self.conn_save(now, slot, changed, fx);
    }

    /// Saves the state when `changed`, then (or at once) the machine goes on.
    fn conn_save(&mut self, now: Millis, slot: Slot, changed: bool, fx: &mut Vec<Effect>) {
        let state = self.conn_state(slot).filter(|_| changed).cloned();
        match state {
            Some(state) => {
                self.conns.wait = Some(Wait::Saved(slot));
                fx.push(Effect::Store(StoreCmd::Conn(ConnStore::Save {
                    slot,
                    state: Box::new(state),
                })));
            }
            None => self.conn_done(now, slot, fx),
        }
    }

    // --- reads ----------------------------------------------------------------------------------------------------

    /// The Tasks row reads each chosen list on its own: Graph's and Google's lists are their own requests, and a CalDAV
    /// task list is a collection.
    fn per_list(slot: Slot) -> bool {
        slot == Slot::Task
    }

    fn conn_build_read(&mut self, now: Millis, slot: Slot, fx: &mut Vec<Effect>) {
        let ask = self.conn_next_read(now, slot);
        let caldav = self
            .conn_row(slot)
            .is_some_and(|(s, _)| s.kind == Kind::CalDav);
        let resumes = ask
            .as_ref()
            .and_then(|a| a.cursor.as_ref())
            .is_some_and(|c| c.page.is_some());
        if caldav && ask.is_some() && !resumes {
            // a listing that starts over: the lines an earlier, unfinished one left are of no use
            fx.push(Effect::Store(StoreCmd::Conn(ConnStore::ClearSeen(slot))));
        }
        self.conn_built(now, slot, ask.map(Built::Read), fx);
    }

    /// The next read of the turn: one for the row, or one per chosen list. The first begins the read (a stored `page`
    /// means an unfinished one that goes on): its window is kept, the count of items the device had no room for starts
    /// over; while that count was above zero the cursor is dropped, so the items refused as full get their turn again.
    fn conn_next_read(&mut self, now: Millis, slot: Slot) -> Option<ReadAsk> {
        let utc = self.tx_clock(now).utc?;
        let zone = self.zone_name;
        let (reads, begun) = {
            let turn = &self.conns.turns[ix(slot)];
            (turn.reads, turn.begun)
        };
        let (settings, state) = self.conn_row(slot)?;
        let (full, kind, before) = (state.full, settings.kind, state.window);
        let ask = if App::per_list(slot) {
            let list = state.lists.get(reads)?;
            ReadAsk::new(list.cursor.clone(), Some(list.id.clone()))
        } else if reads == 0 {
            ReadAsk::new(state.cursor.clone(), None)
        } else {
            return None;
        };
        let mut entered = None;
        if !begun {
            let resumes = ask.cursor.as_ref().is_some_and(|c| c.page.is_some());
            if !resumes {
                let around = window(utc, zone).filter(|_| slot == Slot::Cal);
                entered = before.zip(around).and_then(|(old, new)| old.entered(&new));
                if let Some(state) = self.conn_state_mut(slot) {
                    match around {
                        Some(around) => state.begin_read(around),
                        None => state.full = 0,
                    }
                }
            }
            let turn = &mut self.conns.turns[ix(slot)];
            turn.begun = true;
            turn.refull = full > 0 && !resumes;
        }
        let spot = (kind == Kind::CalDav)
            .then(|| self.conn_spot(slot, ask.list.as_deref(), entered))
            .flatten();
        let turn = &mut self.conns.turns[ix(slot)];
        turn.listed = Some(Vec::with_capacity(K_CONN_SEEN_MAX));
        let refull = turn.refull;
        Some(ReadAsk {
            cursor: ask.cursor.filter(|_| !refull),
            list: ask.list,
            spot,
        })
    }

    /// What a CalDAV read is told besides the cursor: its collection (the list of a per-list read, else the chosen calendar,
    /// else the default list of the Tasks row), the window and the days that entered it, and the links the device holds in
    /// it (the `tx` thread has no agenda; with the agenda out of memory the table is empty, which only costs a fetch).
    fn conn_spot(&self, slot: Slot, list: Option<&str>, entered: Option<Window>) -> Option<Spot> {
        let (settings, state) = self.conn_row(slot)?;
        let collection = list.map(str::to_owned).or_else(|| {
            state.cal.as_ref().map(|c| c.id.clone()).or_else(|| {
                let lists = &state.lists;
                lists
                    .iter()
                    .find(|l| l.default)
                    .or(lists.first())
                    .map(|l| l.id.clone())
            })
        })?;
        let mut links = Table::new();
        if let Some(agenda) = self.agenda() {
            let mine =
                |link: Option<Link>| link.filter(|l| l.slot == slot && l.epoch == settings.epoch);
            let mut add = |link: Link| {
                let href = agenda.text(link.href);
                if href.is_empty() {
                    return;
                }
                let occ = agenda.text(link.occ);
                links.add(
                    href,
                    &KnownLink {
                        id: agenda.text(link.id).to_owned(),
                        version: agenda.text(link.version).to_owned(),
                        occ: (!occ.is_empty()).then(|| occ.to_owned()),
                    },
                );
            };
            if slot == Slot::Cal {
                agenda
                    .events()
                    .filter_map(|e| mine(e.link))
                    .for_each(&mut add);
            } else {
                agenda
                    .tasks()
                    .filter_map(|t| mine(t.link))
                    .for_each(&mut add);
            }
        }
        Some(Spot {
            collection,
            window: state.window.filter(|_| slot == Slot::Cal),
            entered,
            links: Arc::new(links.sorted()),
        })
    }

    /// The chosen list the read in flight is of (a kind that reads each list on its own).
    fn conn_list_index(&self, slot: Slot) -> Option<usize> {
        self.conn_row(slot)?;
        App::per_list(slot).then_some(self.conns.turns[ix(slot)].reads)
    }

    /// The batch an `Apply` carries, as the App's queue takes it.
    fn conn_order(&self, slot: Slot, items: Batch, ends: bool) -> Option<ConnApply> {
        let (settings, state) = self.conn_row(slot)?;
        Some(ConnApply {
            slot,
            kind: settings.kind,
            epoch: settings.epoch,
            lists: state
                .lists
                .iter()
                .filter_map(|l| Some((l.id.clone(), project_for(state, &l.id)?.get())))
                .collect(),
            items,
            ends,
            window: state.window.filter(|_| slot == Slot::Cal),
            first: first_read(Some(state), settings),
            records: Vec::new(),
        })
    }

    fn conn_batch(
        &mut self,
        now: Millis,
        slot: Slot,
        batch: Batch,
        resume: Option<ReadCursor>,
        fx: &mut Vec<Effect>,
    ) {
        self.conn_listed(
            slot,
            batch.iter().filter_map(Result::ok).flat_map(|item| {
                [
                    hash(&listed_id(&item.link.id, item.link.occ.as_deref())),
                    hash(item.link.href.as_deref().unwrap_or("")),
                ]
            }),
        );
        let Some(order) = self.conn_order(slot, batch, false) else {
            return self.conn_done(now, slot, fx);
        };
        self.conns.wait = Some(Wait::Applying(Then::Batch { slot, resume }));
        self.conn_apply(now, order, fx);
    }

    /// Notes what a read listed, for the delete a whole listing concludes (too many: none is concluded).
    fn conn_listed(&mut self, slot: Slot, hashes: impl Iterator<Item = u64>) {
        let turn = &mut self.conns.turns[ix(slot)];
        let Some(set) = turn.listed.as_mut() else {
            return;
        };
        set.extend(hashes.filter(|h| *h != EMPTY));
        if set.len() > 2 * K_CONN_SEEN_MAX {
            turn.listed = None;
        }
    }

    // --- the reports ----------------------------------------------------------------------------------------------

    fn conn_poll(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        while self.conns.orphans > 0 {
            if self.conn_applied().is_none() {
                return;
            }
            self.conns.orphans -= 1;
        }
        if let Some(Wait::Agenda(slot)) = self.conns.wait {
            if self.agenda().is_some() || !self.card_ok || self.agenda_books.failure.is_some() {
                self.conns.wait = None;
                self.conn_build_push(now, slot, fx);
            }
            return;
        }
        if !matches!(self.conns.wait, Some(Wait::Applying(_))) {
            return;
        }
        let Some(Wait::Applying(then)) = self.conns.wait.take() else {
            return;
        };
        match self.conn_applied() {
            Some(applied) => self.conn_reported(now, then, &applied, fx),
            None => self.conns.wait = Some(Wait::Applying(then)),
        }
    }

    fn conn_reported(
        &mut self,
        now: Millis,
        then: Then,
        applied: &super::Applied,
        fx: &mut Vec<Effect>,
    ) {
        let changed = &mut self.conns.changes[ix(applied.slot)];
        *changed = changed.saturating_add(applied.changes());
        match then {
            Then::Pend { slot, puts } => {
                // without its record a create could go out twice: it waits for the next turn
                let push = applied.complete.then_some(Built::Push(puts));
                self.conn_built(now, slot, push, fx);
            }
            Then::Settle { slot, settled } => {
                if let Some(state) = self.conn_state_mut(slot) {
                    applied.settle(state);
                }
                self.conn_settled_state(now, slot, &settled, fx);
            }
            Then::Batch { slot, resume } => {
                let turn = &mut self.conns.turns[ix(slot)];
                turn.incomplete |= !applied.complete;
                let incomplete = turn.incomplete;
                let list = self.conn_list_index(slot);
                let mut changed =
                    !applied.refused.is_empty() || applied.full > 0 || !applied.again.is_empty();
                if let Some(state) = self.conn_state_mut(slot) {
                    let refused = state.refused.len();
                    applied.settle(state);
                    // an item that synced after all leaves the list of the refused; a new item does not touch the state
                    changed |= state.refused.len() != refused;
                    if let (Some(cursor), false) = (resume, incomplete) {
                        set_cursor(state, list, Some(cursor));
                        changed = true;
                    }
                }
                self.conn_save(now, slot, changed, fx);
            }
            Then::Ending(mut ending) => {
                let slot = ending.slot;
                self.conns.turns[ix(slot)].incomplete |= !applied.complete;
                if let Some(state) = self.conn_state_mut(slot) {
                    applied.settle(state);
                }
                match ending.batches.pop_front() {
                    Some(next) => {
                        self.conns.wait = Some(Wait::Applying(Then::Ending(ending)));
                        self.conn_apply(now, next, fx);
                    }
                    None => self.conn_ended(now, *ending, fx),
                }
            }
        }
    }

    pub(super) fn on_conn_store(&mut self, now: Millis, event: ConnEvent, fx: &mut Vec<Effect>) {
        match event {
            ConnEvent::Loaded { slot, state } => {
                let utc = self.tx_clock(now).utc.map_or(0, UnixSecs::get);
                if let Some(row) = self.conns.rows[ix(slot)].as_mut() {
                    row.loading = false;
                    row.state = Some(state.unwrap_or_else(|_| {
                        Box::new(ConnState::new(
                            row.settings.kind,
                            row.settings.epoch,
                            UnixSecs::new(utc),
                        ))
                    }));
                    self.conns.dirty = true;
                }
            }
            ConnEvent::Failed {
                slot,
                op: crate::connect::ConnOp::Save,
            } if self.conn_first_saved(slot, false, fx) => {}
            ConnEvent::Failed { slot, op } => {
                use crate::connect::ConnOp;
                match op {
                    ConnOp::Load => {
                        if let Some(row) = self.conns.rows[ix(slot)].as_mut() {
                            row.loading = false;
                            row.failed = true;
                        }
                    }
                    ConnOp::Seen => {
                        self.conns.turns[ix(slot)].listed = None;
                        self.conn_waited(now, slot, fx);
                    }
                    _ => self.conn_waited(now, slot, fx),
                }
            }
            ConnEvent::Kept { slot, full } => {
                if full {
                    self.conns.turns[ix(slot)].listed = None;
                }
                self.conn_waited(now, slot, fx);
            }
            ConnEvent::Saved(slot) if self.conn_first_saved(slot, true, fx) => {}
            ConnEvent::Saved(slot) => self.conn_waited(now, slot, fx),
            ConnEvent::SeenRead { .. } | ConnEvent::Cleared(_) => {}
        }
    }

    /// The card answered what the phase waited for (`Kept`, `Saved`, or a failure of either: the phase goes on, the
    /// state on the card is as it was and the read is made again).
    fn conn_waited(&mut self, now: Millis, slot: Slot, fx: &mut Vec<Effect>) {
        match self.conns.wait {
            Some(Wait::Kept(waiting) | Wait::Saved(waiting)) if waiting == slot => {
                self.conns.wait = None;
                self.conn_done(now, slot, fx);
            }
            _ => {}
        }
    }

    // --- the ends -------------------------------------------------------------------------------------------------

    fn conn_stored(&mut self, now: Millis, slot: Slot, store: Store, fx: &mut Vec<Effect>) {
        if let (Store::End { fail, .. }, true) = (&store, self.conn_redeeming(slot)) {
            // the redeem's turn ended without the provider's answer: no row exists to record it on
            self.conn_redeem_failed(fail.as_ref().map(|f| f.outcome));
            return self.conn_done(now, slot, fx);
        }
        let ending = match store {
            Store::Read {
                cursor,
                full,
                refused,
                margin,
            } => {
                if self
                    .conn_row(slot)
                    .is_some_and(|(s, _)| s.kind == Kind::CalDav)
                {
                    // the listing is over: its lines are no longer needed
                    fx.push(Effect::Store(StoreCmd::Conn(ConnStore::ClearSeen(slot))));
                }
                self.conn_read_ending(slot, (cursor, margin), full, refused)
            }
            Store::End { read, fail } => {
                let turn = &mut self.conns.turns[ix(slot)];
                let ends = slot == Slot::Task && !turn.ends_sent;
                turn.ends_sent = true;
                let batches = ends
                    .then(|| self.conn_order(slot, Batch::new(), true))
                    .flatten()
                    .into_iter()
                    .collect();
                Ending {
                    slot,
                    step: EndStep::Turn { read, fail },
                    batches,
                }
            }
        };
        self.conn_ending(now, ending, fx);
    }

    /// A read ended: the deletes a whole listing concludes, then (the last read of a Tasks turn) the batch that ends it.
    fn conn_read_ending(
        &mut self,
        slot: Slot,
        (cursor, margin): (Option<ReadCursor>, Option<Vec<String>>),
        full: bool,
        refused: Vec<Refusal>,
    ) -> Ending {
        let mut batches = VecDeque::new();
        let reads = self.conns.turns[ix(slot)].reads;
        let last = match self.conn_row(slot) {
            Some((_, state)) if App::per_list(slot) => reads + 1 >= state.lists.len(),
            _ => true,
        };
        let gone = self.conn_concluded(slot, full);
        let mut batcher = Batcher::new();
        for item in &gone {
            if let Ok(Some(batch)) = batcher.push(item) {
                batches.extend(self.conn_order(slot, batch, false));
            }
        }
        if let Some(batch) = batcher.finish() {
            batches.extend(self.conn_order(slot, batch, false));
        }
        let turn = &mut self.conns.turns[ix(slot)];
        if last && slot == Slot::Task && !turn.ends_sent {
            turn.ends_sent = true;
            batches.extend(self.conn_order(slot, Batch::new(), true));
        }
        Ending {
            slot,
            step: EndStep::Read {
                cursor,
                refused,
                margin,
                last,
            },
            batches,
        }
    }

    /// The linked items a read that listed everything did not list (deleted on the other side).
    fn conn_concluded(&self, slot: Slot, full: bool) -> Vec<crate::connect::conv::RemoteItem> {
        let turn = &self.conns.turns[ix(slot)];
        let (true, Some(listed), Some((settings, state)), Some(agenda)) = (
            full,
            turn.listed.as_ref(),
            self.conn_row(slot),
            self.agenda(),
        ) else {
            return Vec::new();
        };
        let list = if App::per_list(slot) {
            state.lists.get(turn.reads).map(|l| l.id.as_str())
        } else {
            None
        };
        let mut sorted = listed.clone();
        crate::sorted::ordered(&mut sorted);
        let has = |name: &str| sorted.binary_search(&hash(name)).is_ok();
        let is_listed = |id: &str, href: &str, occ: &str| {
            has(&listed_id(id, (!occ.is_empty()).then_some(occ))) || (!href.is_empty() && has(href))
        };
        missing(agenda, slot, settings.epoch, list, &is_listed)
    }

    fn conn_ending(&mut self, now: Millis, mut ending: Ending, fx: &mut Vec<Effect>) {
        match ending.batches.pop_front() {
            Some(first) => {
                self.conns.wait = Some(Wait::Applying(Then::Ending(Box::new(ending))));
                self.conn_apply(now, first, fx);
            }
            None => self.conn_ended(now, ending, fx),
        }
    }

    /// Every batch of the end is applied: the cursor and the refusals, or the read time and the failure, are stored.
    fn conn_ended(&mut self, now: Millis, ending: Ending, fx: &mut Vec<Effect>) {
        let slot = ending.slot;
        let utc = self.tx_clock(now).utc;
        let incomplete = self.conns.turns[ix(slot)].incomplete;
        let list = self.conn_list_index(slot);
        let turn_over = matches!(ending.step, EndStep::Turn { .. });
        let mut pending = match ending.step {
            EndStep::Read { last: true, .. } => {
                std::mem::take(&mut self.conns.turns[ix(slot)].pending)
            }
            _ => Vec::new(),
        };
        let mut deferred = Vec::new();
        let mut dirty = true;
        let mut read_at = None;
        let changed = match self.conn_state_mut(slot) {
            None => false,
            Some(state) => {
                match ending.step {
                    EndStep::Read {
                        cursor,
                        refused,
                        margin,
                        last,
                    } => {
                        for r in &refused {
                            state.refuse(&r.id, r.reason);
                        }
                        match (incomplete, list, last) {
                            (true, ..) => {}
                            (false, Some(n), false) => {
                                deferred.push((n, cursor));
                                dirty = !refused.is_empty();
                            }
                            (false, Some(n), true) => {
                                for (m, c) in std::mem::take(&mut pending) {
                                    set_cursor(state, Some(m), c);
                                }
                                set_cursor(state, Some(n), cursor);
                            }
                            (false, None, _) => {
                                set_cursor(state, None, cursor);
                                if let Some(lines) = margin {
                                    state.margin = lines;
                                }
                            }
                        }
                    }
                    EndStep::Turn { read, fail } => {
                        if let (true, false, Some(at)) = (read, incomplete, utc) {
                            state.read_done(at);
                            read_at = Some(at);
                        }
                        if let (Some(fail), Some(at)) = (fail, utc) {
                            state.failed(fail.outcome, fail.status, at);
                        }
                    }
                }
                dirty
            }
        };
        if let Some(at) = read_at {
            self.conn_read_stamped(slot, at, fx);
        }
        self.conns.turns[ix(slot)].pending.append(&mut deferred);
        if !turn_over {
            self.conns.turns[ix(slot)].reads += 1;
        }
        if turn_over {
            self.conns.turns[ix(slot)] = Turn::default();
            self.conn_rotated_store(slot, fx);
        }
        self.conn_save(now, slot, changed, fx);
    }
}

/// FNV-1a over the text, 64 bits: a listing is remembered as hashes (a collision would only keep a deleted item once more).
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The hash of the empty text: no id, no href.
const EMPTY: u64 = 0xcbf2_9ce4_8422_2325;

/// The id a listing names an item by (`id` and, for an occurrence, `id` + `#` + occurrence).
fn listed_id(id: &str, occ: Option<&str>) -> String {
    match occ.filter(|o| !o.is_empty()) {
        Some(o) => format!("{id}#{o}"),
        None => id.to_owned(),
    }
}

/// Stores the position of a list's read (`list`: its place among the chosen lists) or of the row's.
fn set_cursor(state: &mut ConnState, list: Option<usize>, cursor: Option<ReadCursor>) {
    match list.and_then(|n| state.lists.get_mut(n)) {
        Some(choice) => choice.cursor = cursor,
        None => state.cursor = cursor,
    }
}
