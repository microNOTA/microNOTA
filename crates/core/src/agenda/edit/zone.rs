// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first zone saved re-reads what is still ahead, and its undo.
//!
//! Items placed while no zone was saved carry `UTC` as the zone they were meant in. When the first
//! zone is saved, the places of the items that still lie ahead (an open task's due time, an event's
//! start time, a pending reminder's moment, read in the new zone) take the new name; the local date
//! and time stay, which is what the speaker said ("17 Uhr"). Past items are not touched. The
//! instants themselves follow the zone in force (`agenda::reminder`), so the record
//! moves the name the dates are kept under, which is what the page's undo puts back.
//!
//! Both plans are pure like the rest of `agenda::edit`. The undo carries no memory of the re-read:
//! it takes the places that hold the new name on an item no edit has touched since (`changed` is
//! not after the re-read's id, which is its `at`), because the re-read itself leaves every stamp
//! alone. An item edited afterwards keeps the name its edit wrote.
//!
//! The first zone saved re-reads what is still ahead: `zone.reread`, `zone.undo`, NVS `zre`.
//!
//! `plan_reread(&Agenda, zone, &TzRule, now) -> Option<Planned>` writes `Op::ZoneReread{id = now,
//! zone, items: [RereadRow{item, before, after}]}`; `plan_reread_undo(&Agenda, zone, id, now)`
//! writes `Op::ZoneUndo{id, items}`. Date-only items, done tasks, `Before` and snoozed reminders
//! are never picked; `RereadRow` applies only where the place holds its `before` name
//! (`journal/zone.rs`; a reminder list is edited in place for its own item). The `App` queues
//! `Job::ZoneReread` from the written `SetZone` (`app/zone.rs::zone_saved`, no clock = no re-read),
//! runs it when the agenda is loaded, and after `Appended` stores the id
//! (`SettingsChange::ZoneReread(Some(id))`, `Settings::{zone_reread, set_zone_reread}`); a
//! different zone later or the undo (`WebEvent::ZoneUndo`) stores `None`; `App::zone_moved()` is
//! the page's count (0 until the agenda is in memory).

use super::Planned;
use crate::agenda::arena::List;
use crate::agenda::journal::{ItemRow, Op, RereadRow, ZonesRow};
use crate::agenda::model::{Agenda, Reminder, ReminderSpec, ReminderState, Source, When};
use crate::date::to_utc_in;
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::tz::{OffsetCache, TzRule};

/// The zone items carry while none is saved.
const UTC: &str = "UTC";

/// What picks a place: its zone name decides, and for a re-read its moment must lie ahead.
trait Pick {
    fn when(&mut self, agenda: &Agenda, when: &When) -> bool;
    fn reminder(&mut self, agenda: &Agenda, reminder: &Reminder) -> bool;
    /// Whether the item may be touched at all.
    fn item(&self, changed: UnixSecs, open: bool) -> bool;
}

struct Ahead<'a> {
    now: UnixSecs,
    cache: OffsetCache<'a>,
}

impl Pick for Ahead<'_> {
    fn when(&mut self, agenda: &Agenda, when: &When) -> bool {
        when.clock.is_some()
            && agenda.zone(when.zone) == UTC
            && to_utc_in(when.date, when.clock, &mut self.cache) > self.now
    }

    fn reminder(&mut self, agenda: &Agenda, reminder: &Reminder) -> bool {
        match (reminder.state, reminder.spec) {
            (ReminderState::Pending, ReminderSpec::At { date, clock, zone }) => {
                agenda.zone(zone) == UTC && to_utc_in(date, Some(clock), &mut self.cache) > self.now
            }
            _ => false,
        }
    }

    fn item(&self, _: UnixSecs, open: bool) -> bool {
        open
    }
}

struct Named<'a> {
    zone: &'a str,
    since: UnixSecs,
}

impl Pick for Named<'_> {
    fn when(&mut self, agenda: &Agenda, when: &When) -> bool {
        agenda.zone(when.zone) == self.zone
    }

    fn reminder(&mut self, agenda: &Agenda, reminder: &Reminder) -> bool {
        matches!(reminder.spec, ReminderSpec::At { zone, .. } if agenda.zone(zone) == self.zone)
    }

    fn item(&self, changed: UnixSecs, _: bool) -> bool {
        changed <= self.since
    }
}

/// The rows for the items `pick` takes, with the memos whose open copy shows them. `from` is the
/// name the places hold, `to` the name they take.
fn rows(
    agenda: &Agenda,
    pick: &mut impl Pick,
    from: &str,
    to: &str,
) -> (Vec<RereadRow>, Vec<RecordingId>) {
    let mut found = Vec::new();
    let mut memos = Vec::new();
    let mut visit = |item: ItemRow,
                     source: Source,
                     changed: UnixSecs,
                     open: bool,
                     when: Option<When>,
                     list: List<Reminder>| {
        if !pick.item(changed, open) {
            return;
        }
        let when_zone = when
            .filter(|w| pick.when(agenda, w))
            .map(|_| (from.to_owned(), to.to_owned()));
        let reminders: Vec<(u16, String, String)> = agenda
            .reminders(list)
            .iter()
            .enumerate()
            .filter(|(_, r)| pick.reminder(agenda, r))
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .map(|i| (i, from.to_owned(), to.to_owned()))
            .collect();
        if when_zone.is_none() && reminders.is_empty() {
            return;
        }
        if let Source::Memo(memo) = source {
            memos.push(memo);
        }
        found.push(RereadRow {
            item,
            before: ZonesRow {
                when: when_zone.as_ref().map(|(was, _)| was.clone()),
                reminders: reminders
                    .iter()
                    .map(|(i, was, _)| (*i, was.clone()))
                    .collect(),
            },
            after: ZonesRow {
                when: when_zone.map(|(_, now)| now),
                reminders: reminders.into_iter().map(|(i, _, now)| (i, now)).collect(),
            },
        });
    };
    for task in agenda.tasks() {
        visit(
            ItemRow::Task(task.id.get()),
            task.source,
            task.changed,
            !task.done,
            task.body.due,
            task.body.reminders,
        );
    }
    for event in agenda.events() {
        visit(
            ItemRow::Event(event.id.get()),
            event.source,
            event.changed,
            true,
            event.start,
            event.reminders,
        );
    }
    memos.sort_unstable();
    memos.dedup();
    (found, memos)
}

fn planned(op: Op, at: UnixSecs, memos: Vec<RecordingId>) -> Planned {
    Planned {
        op,
        at,
        memos,
        answers: Vec::new(),
    }
}

/// The re-read for the first zone `zone` saved at `now`, read in `rule`; `None` when there is
/// nothing ahead to move (or `zone` is UTC under any name, which moves no instant, or `now` has no usable id).
pub fn plan_reread(agenda: &Agenda, zone: &str, rule: &TzRule, now: UnixSecs) -> Option<Planned> {
    let id = u32::try_from(now.get()).ok().filter(|id| *id > 0)?;
    if zone == UTC || *rule == crate::tz::UTC {
        return None;
    }
    let mut pick = Ahead {
        now,
        cache: OffsetCache::new(rule),
    };
    let (items, memos) = rows(agenda, &mut pick, UTC, zone);
    if items.is_empty() {
        return None;
    }
    let op = Op::ZoneReread {
        id,
        zone: zone.to_owned(),
        items,
    };
    Some(planned(op, now, memos))
}

/// The undo of the re-read `id` that moved the places to `zone`, at `now`; `None` when no place
/// can go back (all edited since, or the re-read moved nothing).
pub fn plan_reread_undo(agenda: &Agenda, zone: &str, id: u32, now: UnixSecs) -> Option<Planned> {
    let (items, memos) = undo_rows(agenda, zone, id);
    if items.is_empty() || id == 0 {
        return None;
    }
    Some(planned(Op::ZoneUndo { id, items }, now, memos))
}

fn undo_rows(agenda: &Agenda, zone: &str, id: u32) -> (Vec<RereadRow>, Vec<RecordingId>) {
    let mut pick = Named {
        zone,
        since: UnixSecs::new(i64::from(id)),
    };
    rows(agenda, &mut pick, zone, UTC)
}

/// How many items the undo of re-read `id` would put back: the number the page names.
pub fn reread_count(agenda: &Agenda, zone: &str, id: u32) -> usize {
    undo_rows(agenda, zone, id).0.len()
}
