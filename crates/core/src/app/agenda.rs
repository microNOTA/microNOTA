// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda inside the application.
//!
//! The `store` thread keeps the files; the `app` keeps the master copy in memory, in one of three
//! states ([`AgendaState`]): the **index** read with every list (enough for Home, Standby and
//! the Menu, so the first frame waits for nothing), **loading**, and **loaded**. The full load
//! follows the first Home frame, and is asked for again at once when a session starts, a screen
//! that lists the agenda is entered, the page asks or a reminder fires ([`App::want_agenda`]);
//! it waits while a capture runs and while a list is being read, so that it always
//! follows a Home frame.
//!
//! **The agenda changes only when the card has the record**: [`App::agenda_commit`]
//! checks a record against the agenda, sends it as `AgendaStore::Append` and keeps it; the
//! agenda applies it on `StoreEvent::Appended` and not before. A failed append drops the record
//! and changes nothing. One record is in flight at a time, so each is checked against the agenda
//! it will meet.
//!
//! **Compaction** is asked for when the journal passes `K_JOURNAL_COMPACT`, at a
//! moment with no capture, no playback and no record in flight: the `app` writes the snapshot
//! out (`snapshot_lines`) and the `store` thread swaps it in. The text is built on this thread
//! because the `store` thread holds no agenda; the cost on the board is yet to be measured.
//!
//! The index of the loaded agenda is `AgendaBooks.summary`, built once per applied record, zone
//! change and day (`write_index`, `settle_summary`, `agenda_loaded`); the views borrow it
//! (`day_summary`), they never build, and `app/tests/summary.rs` counts `Index::build` per event
//! (`index::builds_made`, test builds only).

use std::cell::RefCell;
use std::collections::VecDeque;

use super::{App, Effect, StoreCmd, StoreEvent};
use crate::agenda::index::{Index, Moment, NEXT_REMINDERS};
use crate::agenda::journal::{
    apply, result_json, snapshot_image, snapshot_lines, validate, Error, Op, Record, Src,
};
use crate::agenda::model::{Agenda, Error as ModelError, ProjectId};
use crate::agenda::screens::TaskOrder;
use crate::date::CivilDate;
use crate::organise::queue::{Entry, OrgQueue, Unmentioned};
use crate::outlet::derive::Before;
use crate::outlet::settings::OutletSettings;
use crate::params::K_JOURNAL_COMPACT;
use crate::recording::RecordingId;
use crate::stats::LastStatus;
use crate::time::{Millis, UnixSecs};
use crate::tz::TzRule;
use crate::usage::Prices;
use crate::view::TasksFilter;

use super::types::{AgendaFailure, AgendaStore, ImagePayload, Payload};

/// Where the agenda is.
#[derive(Debug)]
pub enum AgendaState {
    /// Only the derived index of the card, `None` when there is none, it is damaged, or nothing
    /// was read yet.
    Index(Option<Index>),
    /// `AgendaStore::Load` is out; the index read before stays on show.
    Loading(Option<Index>),
    Loaded(Box<Agenda>),
}

/// The index of the loaded agenda, kept beside it: Home, the Menu and
/// Standby read it on every draw, and `Index::build` takes 1.2 s on the board at `P_CAPACITY`.
/// It is made once per record, per zone change and per day, and the same build is the file's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Summary {
    index: Index,
    zone: TzRule,
}

impl Summary {
    /// Whether it answers for `now` as a build at `now` would: the same agenda, zone and day, and
    /// a next reminder that is still ahead (or no more reminders than it holds). It is built at
    /// the time the screens show (`App::moment`), so one that is current never builds again.
    pub(super) fn serves(&self, now: &Moment, zone: &TzRule) -> bool {
        let reminders = self.index.reminders();
        self.zone == *zone
            && !self.index.is_stale(now.today())
            && (reminders.len() < NEXT_REMINDERS
                || reminders.last().is_some_and(|last| last.at > now.utc.get()))
    }

    pub(super) fn index(&self) -> &Index {
        &self.index
    }
}

/// What a kept [`TaskOrder`] was made for: another scope, day or UTC day makes a new one (a done
/// task leaves the list a week after it was done, by the UTC second, so the UTC day is part of it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OrderKey {
    project: Option<ProjectId>,
    filter: TasksFilter,
    today: Option<CivilDate>,
    utc_day: Option<i64>,
}

/// What the agenda gives its changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgendaBooks {
    pub(super) wanted: bool,
    /// The load is the wake path's own and waits for the first frame to be presented: the `store`
    /// thread (priority 5) would hold the `ui` thread (priority 3) off the core while it parses. Anything that needs the agenda now clears it.
    pub(super) after_frame: bool,
    pub(super) seq: u64,
    pub(super) journal_len: u64,
    pub(super) appends: VecDeque<Record>,
    pub(super) compacting: bool,
    pub(super) compact_blocked: bool,
    pub(super) failure: Option<AgendaFailure>,
    pub(super) entries: Vec<Entry>,
    /// `STATS.JSN`'s `orgsince` as the last list load found it.
    pub(super) org_since: OrgSince,
    /// The transcripts no state mentions, with their `.TXS` times, as the same list load found them.
    pub(super) unmentioned: Vec<Unmentioned>,
    pub(super) summary: Option<Summary>,
    /// The Tasks screens' order, made at the first look after a change: every press
    /// asks for it three times and making it costs 80 ms on the board at `P_CAPACITY`.
    pub(super) order: RefCell<Option<(OrderKey, TaskOrder)>>,
}

impl AgendaBooks {
    pub(super) fn new() -> AgendaBooks {
        AgendaBooks {
            wanted: false,
            after_frame: false,
            seq: 0,
            journal_len: 0,
            appends: VecDeque::new(),
            compacting: false,
            compact_blocked: false,
            failure: None,
            entries: Vec::new(),
            org_since: OrgSince::Unread,
            unmentioned: Vec::new(),
            summary: None,
            order: RefCell::new(None),
        }
    }
}

/// What the card said about `orgsince`: not read yet, or read (`None`: the card has
/// none, and the first boot with the agenda in memory makes one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrgSince {
    Unread,
    Read(Option<UnixSecs>),
}

/// Why [`App::agenda_commit`] did not send the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitError {
    /// The agenda is not in memory (yet): ask for it with [`App::want_agenda`] and try again.
    NotLoaded,
    /// A record is on its way to the card; the next is checked after `Appended`.
    Busy,
    /// The agenda refuses the record; nothing was sent.
    Refused(Error),
}

impl CommitError {
    /// The agenda is at `P_CAPACITY` for the kind of item the record adds.
    pub fn is_full(&self) -> bool {
        matches!(
            self,
            CommitError::Refused(Error::Agenda(ModelError::Full(_)))
        )
    }
}

impl App {
    /// Where the agenda is.
    pub fn agenda_state(&self) -> &AgendaState {
        &self.agenda
    }

    /// Runs `f` on the order of the tasks of `project` (or all, in the view Tasks is in), made now
    /// if the kept one is for another scope, view or day or the agenda changed since. `None`
    /// before the agenda is loaded.
    pub(super) fn with_task_order<R>(
        &self,
        project: Option<ProjectId>,
        f: impl FnOnce(&TaskOrder) -> R,
    ) -> Option<R> {
        let agenda = self.agenda()?;
        let moment = self.moment();
        let filter = if project.is_some() {
            TasksFilter::All
        } else {
            self.nav.tasks_filter
        };
        let key = OrderKey {
            project,
            filter,
            today: moment.as_ref().map(Moment::today),
            utc_day: moment.as_ref().map(|m| m.utc.get().div_euclid(86_400)),
        };
        let mut kept = self.agenda_books.order.borrow_mut();
        if kept.as_ref().is_none_or(|(held, _)| *held != key) {
            *kept = Some((
                key,
                TaskOrder::build(agenda, project, filter, moment.as_ref()),
            ));
        }
        kept.as_ref().map(|(_, order)| f(order))
    }

    /// The agenda, once loaded.
    pub fn agenda(&self) -> Option<&Agenda> {
        match &self.agenda {
            AgendaState::Loaded(agenda) => Some(agenda),
            _ => None,
        }
    }

    /// The index on show: the card's until the agenda is loaded.
    pub fn agenda_index(&self) -> Option<&Index> {
        match &self.agenda {
            AgendaState::Index(index) | AgendaState::Loading(index) => index.as_ref(),
            AgendaState::Loaded(_) => None,
        }
    }

    /// The organise states, valid once the agenda is loaded (a memo's result decides *organised*).
    pub fn org(&self) -> &OrgQueue {
        &self.org
    }

    /// The `seq` of the last record applied.
    pub fn agenda_seq(&self) -> u64 {
        self.agenda_books.seq
    }

    /// The journal's size in bytes as the `store` thread last said.
    pub fn journal_len(&self) -> u64 {
        self.agenda_books.journal_len
    }

    /// The last read or write of the master copy that failed, until the next success.
    pub fn agenda_failure(&self) -> Option<AgendaFailure> {
        self.agenda_books.failure
    }

    /// `ORGANISE` as the application runs with it; **on** until the settings say
    /// otherwise.
    pub fn organise(&self) -> bool {
        self.organise
    }

    /// The `ORGANISE` setting at boot (call before `start`, with `Settings::organise`).
    pub fn set_organise(&mut self, on: bool) {
        self.organise = on;
        self.stored_organise = on;
    }

    /// The outlet's settings as the application runs with them.
    pub fn outlet(&self) -> &OutletSettings {
        &self.outlet
    }

    /// The outlet's settings at boot (call before `start`, with `Settings::outlet`).
    pub fn set_outlet(&mut self, outlet: OutletSettings) {
        self.outlet = outlet;
    }

    /// The prices the costs are computed with.
    pub fn prices(&self) -> &Prices {
        &self.prices
    }

    /// The prices at boot (call before `start`, with `Settings::prices`).
    pub fn set_prices(&mut self, prices: Prices) {
        self.prices = prices;
    }

    /// The agenda is needed in memory: a session starts, a screen lists it, the page asks, a
    /// reminder fires. The load goes out at the end of the event, unless a capture runs.
    pub fn want_agenda(&mut self) {
        self.agenda_books.wanted = true;
        self.agenda_books.after_frame = false;
    }

    /// The list is in and Home is drawn from the card's index: the agenda is read once that frame
    /// is on the panel, unless something needs it sooner. Not for an alarm wake, whose first frame
    /// is the alert, nor for a screen that lists the agenda.
    pub(super) fn want_agenda_after_frame(&mut self) {
        if self.agenda_books.wanted {
            return;
        }
        self.agenda_books.wanted = true;
        self.agenda_books.after_frame =
            !self.frame_done && !self.screen.needs_agenda() && !self.reminder_holds();
    }

    /// The panel is done with a frame: the load that waited for the first one goes out at the end
    /// of this event.
    pub(super) fn on_frame_done(&mut self) {
        self.frame_done = true;
        self.agenda_books.after_frame = false;
    }

    /// Checks `op` against the agenda and sends it to the card as the next record, made by `src`. The agenda changes when `StoreEvent::Appended` comes (`seq` is the next
    /// number, `at` the UTC stamp).
    pub fn agenda_commit(
        &mut self,
        at: UnixSecs,
        src: Src,
        op: Op,
        fx: &mut Vec<Effect>,
    ) -> Result<u64, CommitError> {
        self.agenda_commit_cmd(at, src, None, op, fx)
    }

    /// [`App::agenda_commit`] for a record a command made: `cmd` is `"<batch>/<index>"`
    /// ([`crate::agenda::journal::command_ref`]).
    pub fn agenda_commit_cmd(
        &mut self,
        at: UnixSecs,
        src: Src,
        cmd: Option<String>,
        op: Op,
        fx: &mut Vec<Effect>,
    ) -> Result<u64, CommitError> {
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return Err(CommitError::NotLoaded);
        };
        if !self.agenda_books.appends.is_empty() {
            return Err(CommitError::Busy);
        }
        let record = Record {
            seq: self.agenda_books.seq + 1,
            at: at.get(),
            src: Some(src),
            cmd,
            op,
        };
        validate(agenda, &record).map_err(CommitError::Refused)?;
        let seq = record.seq;
        fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::Append(
            Box::new(record.clone()),
        ))));
        self.agenda_books.appends.push_back(record);
        Ok(seq)
    }

    /// Sends the memo's result for `R0000123.ORG`, made from the agenda as it is.
    /// `false` when the agenda has no such memo.
    pub fn agenda_write_result(&self, id: RecordingId, fx: &mut Vec<Effect>) -> bool {
        let text = self.agenda().and_then(|agenda| result_json(agenda, id));
        let Some(text) = text else {
            return false;
        };
        fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::WriteResult(
            id,
            Payload::new(text),
        ))));
        true
    }

    /// The zone changed: the index holds local days of the old one. Built again from
    /// the agenda when it is here, else dropped and read again with the agenda.
    pub(super) fn agenda_zone_changed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if matches!(self.agenda, AgendaState::Loaded(_)) {
            self.write_index(fx);
        } else {
            match &mut self.agenda {
                AgendaState::Index(index) | AgendaState::Loading(index) => *index = None,
                AgendaState::Loaded(_) => {}
            }
            self.want_agenda();
        }
        self.reminder_zone_changed(now, fx);
    }

    /// Builds the index from the agenda at the time the screens show and keeps it as the summary
    /// they read. Nothing is kept while the clock is not set or the agenda is not loaded.
    fn build_summary(&mut self) {
        let moment = self.moment();
        let (Some(moment), AgendaState::Loaded(agenda)) = (moment, &self.agenda) else {
            self.agenda_books.summary = None;
            return;
        };
        self.agenda_books.summary =
            Index::build(agenda, moment.utc, &self.tz).map(|index| Summary {
                index,
                zone: self.tz,
            });
    }

    /// Sends the summary's index to the card.
    fn send_index(&self, fx: &mut Vec<Effect>) {
        let text = self
            .agenda_books
            .summary
            .as_ref()
            .and_then(|summary| summary.index.encode().ok());
        if let Some(text) = text {
            fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::WriteIndex(
                Payload::new(text),
            ))));
        }
    }

    /// Builds the index (after every applied record) and sends it. Nothing while the
    /// clock is not set.
    fn write_index(&mut self, fx: &mut Vec<Effect>) {
        self.build_summary();
        self.send_index(fx);
    }

    /// The summary no longer answers for today (a new day, the reminders it holds have passed, a
    /// clock set after the load): built again and written, once. It runs before an event looks at
    /// what is shown, and again at its end.
    pub(super) fn settle_summary(&mut self, fx: &mut Vec<Effect>) {
        if !matches!(self.agenda, AgendaState::Loaded(_)) {
            return;
        }
        let Some(moment) = self.moment() else {
            return;
        };
        let serves = |summary: &Summary| summary.serves(&moment, &self.tz);
        if !self.agenda_books.summary.as_ref().is_some_and(serves) {
            self.write_index(fx);
        }
    }

    /// Nothing that a long card job must not delay is running.
    fn agenda_quiet(&self) -> bool {
        !self.is_recording_screen()
            && self.rec.is_none()
            && self.play.is_none()
            && !self.org_flow.commit_pending()
            && !self.tx.is_writing()
    }

    /// Runs at the end of every event: the load that was asked for, the compaction that is due.
    pub(super) fn settle_agenda(&mut self, fx: &mut Vec<Effect>) {
        self.settle_load(fx);
        self.settle_compaction(fx);
        self.settle_summary(fx);
        self.outlet_settle(fx);
    }

    fn settle_load(&mut self, fx: &mut Vec<Effect>) {
        let books = &self.agenda_books;
        let waiting =
            !self.card_ok || self.pending_list || books.after_frame || self.drive_active();
        if !books.wanted || waiting || books.failure == Some(AgendaFailure::Damaged) {
            return;
        }
        let capturing = self.is_recording_screen() || self.rec.is_some();
        match &mut self.agenda {
            AgendaState::Index(_) if capturing => {}
            AgendaState::Index(index) => {
                let held = index.take();
                self.agenda = AgendaState::Loading(held);
                fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::Load)));
                self.agenda_books.wanted = false;
            }
            AgendaState::Loading(_) | AgendaState::Loaded(_) => self.agenda_books.wanted = false,
        }
    }

    fn settle_compaction(&mut self, fx: &mut Vec<Effect>) {
        let books = &self.agenda_books;
        let due = books.journal_len > K_JOURNAL_COMPACT.get();
        if !due
            || books.compacting
            || books.compact_blocked
            || !books.appends.is_empty()
            || !self.agenda_quiet()
            || !self.outlet_compaction_ok()
        {
            return;
        }
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return;
        };
        let seq = books.seq;
        match snapshot_lines(agenda, seq).collect::<Result<String, _>>() {
            Ok(text) => {
                let image = snapshot_image(agenda, seq, &text).map(ImagePayload::new);
                fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::Compact {
                    seq,
                    snapshot: Payload::new(text),
                    image,
                })));
                self.agenda_books.compacting = true;
            }
            Err(_) => self.agenda_books.compact_blocked = true,
        }
    }

    /// The card is gone or was replaced: what is in memory may not be what the next card holds.
    pub(super) fn agenda_reset(&mut self) {
        self.agenda = AgendaState::Index(None);
        self.org = OrgQueue::new();
        self.agenda_books = AgendaBooks::new();
        self.last_saved = LastStatus::default();
        self.outlet_reset();
    }

    /// The answers of the `store` thread about the master copy.
    pub(super) fn on_agenda_store(&mut self, now: Millis, event: StoreEvent, fx: &mut Vec<Effect>) {
        match event {
            StoreEvent::Index(index) => match &mut self.agenda {
                AgendaState::Index(held) | AgendaState::Loading(held) => *held = index,
                AgendaState::Loaded(_) => {}
            },
            StoreEvent::OrgCard(card) => {
                self.agenda_books.org_since = OrgSince::Read(card.since);
                self.agenda_books.unmentioned = card.unmentioned;
            }
            StoreEvent::OrgStates(entries) => {
                self.agenda_books.entries = entries;
                self.rebuild_org(fx);
                self.answer_rescan();
            }
            StoreEvent::AgendaLoaded {
                agenda,
                seq,
                journal_len,
            } => {
                self.agenda_loaded(agenda, seq, journal_len, fx);
                self.hide_answers(now, fx);
                self.outlet_fresh(now, fx);
                self.answer_rescan();
                self.org_hints_dirty();
            }
            StoreEvent::Appended { seq, journal_len } => {
                self.agenda_appended(seq, journal_len, fx);
                self.org_appended(now, seq, fx);
                self.edit_appended(now, seq, fx);
                self.answer_appended(now, seq, fx);
                self.org_hints_dirty();
                self.reminder_appended(now, fx);
                self.outlet_appended(fx);
            }
            StoreEvent::Compacted => {
                let books = &mut self.agenda_books;
                books.compacting = false;
                books.journal_len = 0;
                books.failure = None;
            }
            StoreEvent::AgendaFailed(failure) => {
                self.agenda_failed(failure);
                if failure == AgendaFailure::Append {
                    self.org_append_failed(now, fx);
                    self.edit_append_failed(fx);
                    self.answer_append_failed(now, fx);
                }
                if matches!(failure, AgendaFailure::Load | AgendaFailure::Damaged) {
                    self.reminder_load_failed(now, fx);
                }
            }
            _ => {}
        }
    }

    fn agenda_loaded(
        &mut self,
        loaded: super::types::LoadedAgenda,
        seq: u64,
        journal_len: u64,
        fx: &mut Vec<Effect>,
    ) {
        let AgendaState::Loading(held) = &mut self.agenda else {
            return;
        };
        let held = held.take();
        let Some((agenda, tail)) = loaded.into_parts() else {
            self.agenda = AgendaState::Index(held);
            self.agenda_books.failure = Some(AgendaFailure::Load);
            return;
        };
        self.agenda = AgendaState::Loaded(Box::new(agenda));
        self.agenda_books.order.take();
        let books = &mut self.agenda_books;
        books.seq = seq;
        books.journal_len = journal_len;
        books.failure = None;
        self.rebuild_org(fx);
        // the records the outbox has not derived yet
        self.outlet_replay(tail, fx);
        self.rebuild_org(fx);
        self.build_summary();
        let current = self
            .agenda_books
            .summary
            .as_ref()
            .is_none_or(|summary| held.as_ref() == Some(&summary.index));
        if !current {
            self.send_index(fx);
        }
    }

    fn agenda_appended(&mut self, seq: u64, journal_len: u64, fx: &mut Vec<Effect>) {
        if self.agenda_books.appends.front().map(|r| r.seq) != Some(seq) {
            return;
        }
        let Some(record) = self.agenda_books.appends.pop_front() else {
            return;
        };
        let derive = self.outlet.form.on;
        let AgendaState::Loaded(agenda) = &mut self.agenda else {
            return;
        };
        let books = &mut self.agenda_books;
        books.journal_len = journal_len;
        books.compact_blocked = false;
        books.failure = None;
        books.order.take();
        // what the record takes out is read before it is applied
        let before = derive.then(|| Before::of(&record, agenda));
        if apply(agenda, &record).is_err() {
            return;
        }
        books.seq = seq;
        if let Some(before) = before {
            self.outlet_applied(record, before);
        }
        self.write_index(fx);
    }

    fn agenda_failed(&mut self, failure: AgendaFailure) {
        let books = &mut self.agenda_books;
        books.failure = Some(failure);
        match failure {
            AgendaFailure::Load | AgendaFailure::Damaged => {
                books.wanted = false;
                if let AgendaState::Loading(held) = &mut self.agenda {
                    self.agenda = AgendaState::Index(held.take());
                }
            }
            AgendaFailure::Append => {
                books.appends.pop_front();
            }
            AgendaFailure::Compact => {
                books.compacting = false;
                books.compact_blocked = true;
            }
        }
    }

    /// The organise queue from the card's lines and the agenda, and the boot repair of
    /// a transcript no state mentions since `ORGANISE` went on is queued, and its
    /// `.OGS` line written. On a card without `orgsince` the first rebuild with the agenda in memory
    /// makes it: the oldest committed memo's time, else now.
    pub(super) fn rebuild_org(&mut self, fx: &mut Vec<Effect>) {
        if !matches!(self.agenda, AgendaState::Loaded(_)) {
            return;
        }
        let repairing = if self.org_enqueues() {
            self.org_since_known(fx)
        } else {
            None
        };
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return;
        };
        let repaired = self.org.rebuild_repairing(
            self.agenda_books.entries.iter().copied(),
            agenda,
            repairing,
            &self.agenda_books.unmentioned,
        );
        self.org_repaired(&repaired, fx);
    }
}
