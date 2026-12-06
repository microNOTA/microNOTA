// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Voice changes: apply one to the agenda, record what it did, undo it.
//!
//! A change is applied to the item **as it is now**; the [`ChangeRecord`] holds the
//! fields it found and the fields it set. An item's `changed` stamp after the change is kept in the
//! record, and an undo compares it: a different stamp means the item was edited since
//! ([`UndoCheck::ChangedSince`]). Choosing the candidates a follow-up round offers is
//! [`candidates()`].
//!
//! A **delete** takes the item out and keeps all of it under the record's id ([`Kept`]); its undo
//! puts it back as it was ([`put_back`]).
//!
//! A change chosen for **several candidates** ("both") is still one record: its own
//! item is leg 0 and the others are [`Part`]s ([`Agenda::legs`]); [`records_for`] plans them,
//! [`undo`] undoes every leg and [`undo_check`] looks at all of them.
//!
//! The kinds and markers: `ChangeKind::Delete`, `Fields::Whole` (before) and `Fields::Gone`
//! (after); `change::put_back(&mut Agenda, ChangeId) -> Result<PutBack, Error>` is the one undo of
//! a delete (journal `apply` and `change::undo`): stamps and reminder states as kept, **never
//! `item_moved`**, its own copy of the reminder list, a gone project or tag
//! sanitised, a taken id gets a new one. `records_for(&agenda, &Change, &[ItemRef], id, now) ->
//! Result<Records, Refused>` returns `Records{record, more, refused}`; a part is added with
//! `add_part`. `app/org.rs` calls `edit_sweep` after a commit, `app/edit.rs` after a `YES`, so a
//! question left without its item is dropped.

mod candidates;

pub use candidates::{candidate_of, candidates, Candidate, Recorded};

use std::fmt;

use super::arena::{List, TextRef};
use super::model::LEGS_MAX;
use super::model::{
    Agenda, ChangeId, ChangeKind, ChangeRecord, End, Error, Event, Fields, ItemRef, KeptItem, Leg,
    Part, ProjectId, Reminder, Sym, Task, When,
};
use super::reminder::item_moved;
use crate::connect::Link;
use crate::date::{CivilDate, Clock};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// A change the model reported and the organiser resolved to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub item: ItemRef,
    pub memo: RecordingId,
    /// The speaker's words for the item, already in the agenda's arena.
    pub phrase: TextRef,
    /// A reschedule's new date and time: at least one. A date alone keeps the item's time of day,
    /// a time alone keeps its date.
    pub new_date: Option<CivilDate>,
    pub new_clock: Option<Clock>,
    /// The zone the speaker meant the new moment in.
    pub zone: Sym,
}

/// Why a change was not applied. Nothing is changed in any of these cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The item is gone: the change is noted as not found.
    NotFound,
    /// The kind does not fit the item (`done` on an event).
    WrongKind,
    /// The item already has what the change sets.
    NoChange,
    /// The new moment cannot be placed: a time alone on an item with no date, or a date out of range.
    Unplaceable,
    Agenda(Error),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::NotFound => f.write_str("the item is gone"),
            Refused::WrongKind => f.write_str("the change does not fit the item"),
            Refused::NoChange => f.write_str("the item already has it"),
            Refused::Unplaceable => f.write_str("the new moment cannot be placed"),
            Refused::Agenda(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Refused {}

impl From<Error> for Refused {
    fn from(error: Error) -> Refused {
        Refused::Agenda(error)
    }
}

/// What an undo would meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoCheck {
    /// The item is as the change left it.
    Clean,
    /// The item was edited since: the device asks `Changed since. Undo anyway?`.
    ChangedSince,
    /// The item was deleted: an undo is not offered.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoError {
    NoRecord,
    AlreadyUndone,
    Gone,
    /// `anyway` was not set and the item was edited since.
    ChangedSince,
}

impl fmt::Display for UndoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UndoError::NoRecord => "no such change",
            UndoError::AlreadyUndone => "already undone",
            UndoError::Gone => "the item is gone",
            UndoError::ChangedSince => "the item changed since",
        })
    }
}

impl std::error::Error for UndoError {}

/// The `changed` stamp after an edit made at `now`: strictly above the one before, so two edits in
/// one second (or on a clock that is not set) still differ and an undo notices the later one.
pub(crate) fn stamp_after(old: UnixSecs, now: Option<UnixSecs>) -> UnixSecs {
    let now = now.unwrap_or(UnixSecs::new(0));
    if now > old {
        now
    } else {
        UnixSecs::new(old.get().saturating_add(1))
    }
}

fn changed_of(agenda: &Agenda, item: ItemRef) -> Option<UnixSecs> {
    match item {
        ItemRef::Task(id) => agenda.task(id).map(|t| t.changed),
        ItemRef::Event(id) => agenda.event(id).map(|e| e.changed),
    }
}

/// What a change finds and sets.
struct Plan {
    title: TextRef,
    before: Fields,
    after: Fields,
}

/// Applies `change` to its item as it is now and records it with its memo. `now` is `None` where
/// the clock is not set: the stamps still step up and `done_at` stays empty.
pub fn apply(
    agenda: &mut Agenda,
    change: &Change,
    now: Option<UnixSecs>,
) -> Result<ChangeRecord, Refused> {
    let plan = plan(agenda, change, now)?;
    let old = changed_of(agenda, change.item).ok_or(Refused::NotFound)?;
    let stamp = stamp_after(old, now);
    let at = now.unwrap_or(UnixSecs::new(0));
    // The record first: if it cannot be stored, the item is untouched.
    let id = agenda.add_change(|id| ChangeRecord {
        id,
        memo: change.memo,
        kind: change.kind,
        item: change.item,
        title: plan.title,
        phrase: change.phrase,
        before: plan.before,
        after: plan.after,
        at,
        stamp,
        undone: false,
    })?;
    if plan.after == Fields::Gone {
        take_out(agenda, id, change.item)?;
    } else {
        set_fields(agenda, change.item, &plan.after, stamp)?;
    }
    agenda.change(id).copied().ok_or(Refused::NotFound)
}

/// Removes the item and keeps it under the change `id`; if it cannot be kept the record goes too.
fn take_out(agenda: &mut Agenda, id: ChangeId, item: ItemRef) -> Result<(), Refused> {
    let whole = match item {
        ItemRef::Task(task) => agenda.task(task).copied().map(KeptItem::Task),
        ItemRef::Event(event) => agenda.event(event).copied().map(KeptItem::Event),
    };
    let result = whole
        .ok_or(Refused::NotFound)
        .and_then(|whole| agenda.keep(id, 0, whole).map_err(Refused::from));
    if let Err(refused) = result {
        agenda.remove_change(id);
        return Err(refused);
    }
    match item {
        ItemRef::Task(task) => {
            agenda.remove_task(task);
        }
        ItemRef::Event(event) => {
            agenda.remove_event(event);
        }
    }
    Ok(())
}

/// The record [`apply`] would store for `change`, made without storing it or touching the item
/// (a memo's whole result goes into one journal record before memory changes). `id` is
/// the id the record will have. A moved moment carries `change.zone`: a caller that only has the
/// zone's name passes any symbol and writes the name into the rows it makes from the record.
pub fn record_for(
    agenda: &Agenda,
    change: &Change,
    id: ChangeId,
    now: Option<UnixSecs>,
) -> Result<ChangeRecord, Refused> {
    let plan = plan(agenda, change, now)?;
    let old = changed_of(agenda, change.item).ok_or(Refused::NotFound)?;
    Ok(ChangeRecord {
        id,
        memo: change.memo,
        kind: change.kind,
        item: change.item,
        title: plan.title,
        phrase: change.phrase,
        before: plan.before,
        after: plan.after,
        at: now.unwrap_or(UnixSecs::new(0)),
        stamp: stamp_after(old, now),
        undone: false,
    })
}

/// One change over several items: what [`records_for`] planned.
#[derive(Debug, Clone)]
pub struct Records {
    /// The first item that could be changed: the record's own.
    pub record: ChangeRecord,
    /// The others that could, in the order given (the record's [`Part`]s).
    pub more: Vec<ChangeRecord>,
    /// The ones that could not, with why: the caller notes them on the memo.
    pub refused: Vec<(ItemRef, Refused)>,
}

impl Records {
    /// The further items as the parts of the record.
    pub fn parts(&self) -> impl Iterator<Item = Part> + '_ {
        self.more.iter().zip(1u8..).map(|(c, index)| Part {
            change: self.record.id,
            index,
            item: c.item,
            before: c.before,
            after: c.after,
            stamp: c.stamp,
        })
    }
}

/// [`record_for`] for each of `items` (an item named twice counts once), as one record: the first
/// that can be changed is the record's own, the others its parts. `Err` only when none can, with
/// the first reason.
pub fn records_for(
    agenda: &Agenda,
    change: &Change,
    items: &[ItemRef],
    id: ChangeId,
    now: Option<UnixSecs>,
) -> Result<Records, Refused> {
    let mut planned: Vec<ChangeRecord> = Vec::new();
    let mut refused: Vec<(ItemRef, Refused)> = Vec::new();
    let mut seen: Vec<ItemRef> = Vec::new();
    for item in items.iter().take(LEGS_MAX) {
        if seen.contains(item) {
            continue;
        }
        seen.push(*item);
        let one = Change {
            item: *item,
            ..*change
        };
        match record_for(agenda, &one, id, now) {
            Ok(record) => planned.push(record),
            Err(why) => refused.push((*item, why)),
        }
    }
    let mut planned = planned.into_iter();
    match planned.next() {
        Some(record) => Ok(Records {
            record,
            more: planned.collect(),
            refused,
        }),
        None => Err(refused
            .into_iter()
            .next()
            .map_or(Refused::NotFound, |r| r.1)),
    }
}

fn plan(agenda: &Agenda, change: &Change, now: Option<UnixSecs>) -> Result<Plan, Refused> {
    match (change.kind, change.item) {
        (ChangeKind::Done, ItemRef::Task(id)) => {
            let task = agenda.task(id).ok_or(Refused::NotFound)?;
            if task.done {
                return Err(Refused::NoChange);
            }
            Ok(Plan {
                title: task.body.title,
                before: Fields::Done {
                    done: false,
                    done_at: task.done_at,
                },
                after: Fields::Done {
                    done: true,
                    done_at: now,
                },
            })
        }
        (ChangeKind::Reopen, ItemRef::Task(id)) => {
            let task = agenda.task(id).ok_or(Refused::NotFound)?;
            if !task.done {
                return Err(Refused::NoChange);
            }
            Ok(Plan {
                title: task.body.title,
                before: Fields::Done {
                    done: true,
                    done_at: task.done_at,
                },
                after: Fields::Done {
                    done: false,
                    done_at: None,
                },
            })
        }
        (ChangeKind::RescheduleTask, ItemRef::Task(id)) => {
            let task = agenda.task(id).ok_or(Refused::NotFound)?;
            let due = moved(task.body.due, change)?;
            Ok(Plan {
                title: task.body.title,
                before: Fields::Due(task.body.due),
                after: Fields::Due(Some(due)),
            })
        }
        (ChangeKind::RescheduleEvent, ItemRef::Event(id)) => {
            let event = agenda.event(id).ok_or(Refused::NotFound)?;
            let start = moved(event.start, change)?;
            let end = shifted_end(event.end, event.start, start)?;
            Ok(Plan {
                title: event.title,
                before: Fields::Span {
                    start: event.start,
                    end: event.end,
                },
                after: Fields::Span {
                    start: Some(start),
                    end,
                },
            })
        }
        (ChangeKind::Delete, ItemRef::Task(id)) => {
            let task = agenda.task(id).ok_or(Refused::NotFound)?;
            Ok(Plan {
                title: task.body.title,
                before: Fields::Whole,
                after: Fields::Gone,
            })
        }
        (ChangeKind::Delete, ItemRef::Event(id)) => {
            let event = agenda.event(id).ok_or(Refused::NotFound)?;
            Ok(Plan {
                title: event.title,
                before: Fields::Whole,
                after: Fields::Gone,
            })
        }
        _ if changed_of(agenda, change.item).is_none() => Err(Refused::NotFound),
        _ => Err(Refused::WrongKind),
    }
}

/// The moment a reschedule leads to: the new date or time laid over the old one.
fn moved(old: Option<When>, change: &Change) -> Result<When, Refused> {
    let date = change
        .new_date
        .or(old.map(|w| w.date))
        .ok_or(Refused::Unplaceable)?;
    let clock = change.new_clock.or(old.and_then(|w| w.clock));
    let new = When {
        date,
        clock,
        zone: change.zone,
    };
    match old {
        Some(old) if (old.date, old.clock) == (new.date, new.clock) => Err(Refused::NoChange),
        _ => Ok(new),
    }
}

/// An event keeps its length: an end given as a moment moves by the same distance as the
/// start; a length or no end stays as it is.
fn shifted_end(end: End, old: Option<When>, new: When) -> Result<End, Refused> {
    let (End::Until { date, clock }, Some(old)) = (end, old) else {
        return Ok(end);
    };
    let days = new.date.days() - old.date.days();
    let minutes = match (old.clock, new.clock) {
        (Some(from), Some(to)) => (to.secs_of_day() - from.secs_of_day()) / 60,
        _ => 0,
    };
    let (date, clock) = match clock {
        Some(clock) => {
            let total = (date.days() + days) * 1440 + clock.secs_of_day() / 60 + minutes;
            let (day, minute) = (total.div_euclid(1440), total.rem_euclid(1440));
            let clock = u8::try_from(minute / 60)
                .ok()
                .zip(u8::try_from(minute % 60).ok())
                .and_then(|(h, m)| Clock::new(h, m));
            (CivilDate::from_days(day), clock)
        }
        None => (date.add_days(days), None),
    };
    match date {
        Some(date) => Ok(End::Until { date, clock }),
        None => Err(Refused::Unplaceable),
    }
}

/// Sets the fields on the item and stamps it.
fn set_fields(
    agenda: &mut Agenda,
    item: ItemRef,
    fields: &Fields,
    stamp: UnixSecs,
) -> Result<(), Refused> {
    match (item, *fields) {
        (ItemRef::Task(id), Fields::Done { done, done_at }) => {
            let task = agenda.task_mut(id).ok_or(Refused::NotFound)?;
            (task.done, task.done_at, task.changed) = (done, done_at, stamp);
        }
        (ItemRef::Task(id), Fields::Due(due)) => {
            let task = agenda.task_mut(id).ok_or(Refused::NotFound)?;
            let old = task.body.due;
            (task.body.due, task.changed) = (due, stamp);
            item_moved(agenda, item, old, Some(stamp));
        }
        (ItemRef::Event(id), Fields::Span { start, end }) => {
            let event = agenda.event_mut(id).ok_or(Refused::NotFound)?;
            let old = event.start;
            (event.start, event.end, event.changed) = (start, end, stamp);
            item_moved(agenda, item, old, Some(stamp));
        }
        _ => return Err(Refused::WrongKind),
    }
    Ok(())
}

/// What undoing `record` would meet, over every item of it. The record's own `undone` flag is not
/// looked at here. `Gone` when none of its items can come back, `ChangedSince` when any of the
/// others was edited since, else `Clean`; an item that is gone is skipped by the undo.
pub fn undo_check(agenda: &Agenda, record: &ChangeRecord) -> UndoCheck {
    let mut found = UndoCheck::Gone;
    for leg in agenda.legs(record) {
        match leg_check(agenda, record, &leg) {
            UndoCheck::Gone => {}
            UndoCheck::ChangedSince => found = UndoCheck::ChangedSince,
            UndoCheck::Clean if found == UndoCheck::Gone => found = UndoCheck::Clean,
            UndoCheck::Clean => {}
        }
    }
    found
}

fn leg_check(agenda: &Agenda, record: &ChangeRecord, leg: &Leg) -> UndoCheck {
    if record.kind == ChangeKind::Delete {
        // The item is gone by design; what an undo needs is what the record kept.
        return match agenda.kept_leg(record.id, leg.index) {
            Some(_) => UndoCheck::Clean,
            None => UndoCheck::Gone,
        };
    }
    match changed_of(agenda, leg.item) {
        None => UndoCheck::Gone,
        Some(changed) if changed == leg.stamp => UndoCheck::Clean,
        Some(_) => UndoCheck::ChangedSince,
    }
}

/// Restores the fields the change set, on every item of it. An item edited since is
/// left alone unless `anyway` (the user answered `Undo anyway?`); a change none of whose items is
/// there, or an undone one, is refused.
pub fn undo(
    agenda: &mut Agenda,
    id: ChangeId,
    now: Option<UnixSecs>,
    anyway: bool,
) -> Result<(), UndoError> {
    let record = *agenda.change(id).ok_or(UndoError::NoRecord)?;
    if record.undone {
        return Err(UndoError::AlreadyUndone);
    }
    match undo_check(agenda, &record) {
        UndoCheck::Gone => return Err(UndoError::Gone),
        UndoCheck::ChangedSince if !anyway => return Err(UndoError::ChangedSince),
        UndoCheck::Clean | UndoCheck::ChangedSince => {}
    }
    let legs: Vec<Leg> = agenda.legs(&record).collect();
    for leg in legs {
        if leg_check(agenda, &record, &leg) == UndoCheck::Gone {
            continue;
        }
        if record.kind == ChangeKind::Delete {
            put_back(agenda, id, leg.index).map_err(|_| UndoError::Gone)?;
        } else if let Some(old) = changed_of(agenda, leg.item) {
            // The item was just found and the fields are the kind this change set: it cannot fail.
            set_fields(agenda, leg.item, &leg.before, stamp_after(old, now))
                .map_err(|_| UndoError::Gone)?;
        }
    }
    if let Some(record) = agenda.change_mut(id) {
        record.undone = true;
    }
    Ok(())
}

/// Where an undone delete's item went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutBack {
    /// Under the id it had.
    Same,
    /// Its id was taken (ids are never reused, so only a damaged card can do this): it has a new one.
    NewId,
}

/// Puts item `index` (0: the record's own) of delete `id` back as the record kept it: every field, its `changed` stamp and its
/// reminders in the states they were in (nothing is moved or reset, so an alert already answered
/// stays answered). A project or tag that is gone since is not brought back: the task goes to
/// `Inbox` and loses that tag. Refused when the agenda is full for the kind.
pub(crate) fn put_back(agenda: &mut Agenda, id: ChangeId, index: u8) -> Result<PutBack, Error> {
    let kept = agenda.kept_leg(id, index).ok_or(Error::Missing)?.item;
    match kept {
        KeptItem::Task(mut task) => {
            if agenda.project(task.body.project).is_none() {
                task.body.project = ProjectId::INBOX;
            }
            let tags: Vec<_> = agenda
                .ids(task.body.tags)
                .filter(|tag| agenda.tag(*tag).is_some())
                .collect();
            if tags.len() != task.body.tags.len() {
                task.body.tags = agenda.add_ids(&tags)?;
            }
            task.body.reminders = own_reminders(agenda, task.body.reminders)?;
            let tomb = keep_link(agenda, &mut task.link);
            let put = if agenda.task(task.id).is_some() {
                agenda.add_task(|new| Task { id: new, ..task })?;
                PutBack::NewId
            } else {
                agenda.restore_task(task)?;
                PutBack::Same
            };
            if let Some(link) = tomb {
                agenda.untomb(&link);
            }
            Ok(put)
        }
        KeptItem::Event(mut event) => {
            event.reminders = own_reminders(agenda, event.reminders)?;
            let tomb = keep_link(agenda, &mut event.link);
            let put = if agenda.event(event.id).is_some() {
                agenda.add_event(|new| Event { id: new, ..event })?;
                PutBack::NewId
            } else {
                agenda.restore_event(event)?;
                PutBack::Same
            };
            if let Some(link) = tomb {
                agenda.untomb(&link);
            }
            Ok(put)
        }
    }
}

/// The restored item keeps its link only if the delete's tombstone is still there (the other side never
/// heard of the delete), and the undo then takes the tombstone away: the link is returned for that. Without a tombstone the
/// other side deleted the item, or the connection was dropped, or the item came back as a new one: the link is stale and
/// the item goes out as a new one if it is in scope.
fn keep_link(agenda: &Agenda, link: &mut Option<Link>) -> Option<Link> {
    let tomb = link.filter(|held| agenda.has_tomb(held));
    *link = tomb;
    tomb
}

/// A copy of the reminder list for the restored item: reminder states are edited in place, so the
/// item may not share its list with the copy the delete kept (which stays as it was deleted).
fn own_reminders(agenda: &mut Agenda, list: List<Reminder>) -> Result<List<Reminder>, Error> {
    let all = agenda.reminders(list).to_vec();
    agenda.add_reminders(&all)
}
