// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reminders: which are due, which are missed, when the next alarm goes off, and the moves between
//! states.
//!
//! The records ([`Reminder`], [`ReminderSpec`], [`ReminderState`]) live in `agenda::model`. A
//! reminder's **moment** is never stored: it is computed from the local values the speaker meant
//! with the zone rule **in force now**, so a zone change moves every instant and
//! leaves the stored dates alone. A `Before` reminder follows its item's own time, so
//! moving the item moves the reminder with it; an [`ReminderSpec::At`] on the item's
//! old day moves by the same days (`item_moved`). The zone of an `At` is
//! bookkeeping here but for that move's "is it ahead" test.
//!
//! Nothing here reads the clock: `now` and the [`TzRule`] come from the caller, and the caller
//! guarantees the clock is set (with no clock there is no alarm).
//!
//! A reminder that came from the other side of a connection (`other`) counts only
//! while the switch of its item's connection is on: every function here takes the [`Remind`]
//! switches and skips the rest, so a switch takes effect at the next computation, without a read,
//! and through the one alarm that was already there.

use crate::agenda::model::{Agenda, ItemRef, Reminder, ReminderSpec, ReminderState, When};
use crate::connect::{Link, Remind, Slot};
use crate::date::{to_utc, to_utc_in, CivilDate, Clock};
use crate::params::{P_REMIND_LATE, P_REMIND_SNOOZE};
use crate::time::UnixSecs;
use crate::tz::{OffsetCache, TzRule};
use crate::tzdb;

const LATE_SECS: i64 = (P_REMIND_LATE.get() / 1000) as i64;
const SNOOZE_SECS: i64 = (P_REMIND_SNOOZE.get() / 1000) as i64;

/// One reminder that has reached its moment: where it is and the instant it was meant for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    pub item: ItemRef,
    /// Its place in the item's reminder list.
    pub index: usize,
    /// The instant it was due: the moment itself, or the snooze's end.
    pub at: UnixSecs,
}

/// The reminder asked for is not there (its item was deleted, or the list was replaced).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reminder not found")
    }
}

impl std::error::Error for Gone {}

/// The instant of `when`'s date and time, `None` for a whole day (a relative reminder needs a time).
fn timed(when: Option<When>, zone: &mut OffsetCache<'_>) -> Option<UnixSecs> {
    let when = when?;
    when.clock?;
    Some(to_utc_in(when.date, when.clock, zone))
}

/// The moment of a pending reminder, or the snooze's end; `None` for a state that is finished or a
/// moment that cannot be placed.
fn moment(
    reminder: &Reminder,
    anchor: Option<UnixSecs>,
    zone: &mut OffsetCache<'_>,
) -> Option<UnixSecs> {
    match (reminder.state, reminder.spec) {
        (ReminderState::Snoozed(until), _) => Some(until),
        (ReminderState::Pending, ReminderSpec::At { date, clock, .. }) => {
            Some(to_utc_in(date, Some(clock), zone))
        }
        (ReminderState::Pending, ReminderSpec::Before(minutes)) => {
            anchor.map(|t| UnixSecs::new(t.get() - i64::from(minutes) * 60))
        }
        _ => None,
    }
}

/// Calls `each` for every reminder of an open task or of an event that has a moment, by item
/// (tasks, then events, by id) and position. One zone cache serves the whole scan (the
/// agenda at `P_CAPACITY` has thousands of moments and each one is date arithmetic).
pub(super) fn each_armed(
    agenda: &Agenda,
    rule: &TzRule,
    remind: Remind,
    mut each: impl FnMut(Due),
) {
    let mut zone = OffsetCache::new(rule);
    let mut visit = |item: ItemRef, when: Option<When>, list, link: Option<Link>| {
        let reminders = agenda.reminders(list);
        let slot = link.map(|l| l.slot);
        let anchored = reminders.iter().any(|r| {
            r.state == ReminderState::Pending
                && matches!(r.spec, ReminderSpec::Before(_))
                && remind.rings(r, slot)
        });
        let anchor = if anchored {
            timed(when, &mut zone)
        } else {
            None
        };
        for (index, reminder) in reminders.iter().enumerate() {
            if !remind.rings(reminder, slot) {
                continue;
            }
            if let Some(at) = moment(reminder, anchor, &mut zone) {
                each(Due { item, index, at });
            }
        }
    };
    for task in agenda.tasks().filter(|task| !task.done) {
        visit(
            ItemRef::Task(task.id),
            task.body.due,
            task.body.reminders,
            task.link,
        );
    }
    for event in agenda.events() {
        visit(
            ItemRef::Event(event.id),
            event.start,
            event.reminders,
            event.link,
        );
    }
}

fn by_moment(list: &mut [Due]) {
    // Stable: equal moments keep the item order `each_armed` produced.
    crate::sorted::by_cached_key(list, |d| d.at);
}

/// The reminders to alert now: their moment has come and is less than `P_REMIND_LATE` behind
/// earliest first. A done task's reminders never alert.
pub fn due(agenda: &Agenda, now: UnixSecs, rule: &TzRule, remind: Remind) -> Vec<Due> {
    let mut list = Vec::new();
    each_armed(agenda, rule, remind, |d| {
        if d.at <= now && now.get() - d.at.get() < LATE_SECS {
            list.push(d);
        }
    });
    by_moment(&mut list);
    list
}

/// The reminders to mark [`ReminderState::Missed`], without a tone: their moment is `P_REMIND_LATE`
/// or more behind, earliest first.
pub fn missed(agenda: &Agenda, now: UnixSecs, rule: &TzRule, remind: Remind) -> Vec<Due> {
    let mut list = Vec::new();
    each_armed(agenda, rule, remind, |d| {
        if now.get() - d.at.get() >= LATE_SECS {
            list.push(d);
        }
    });
    by_moment(&mut list);
    list
}

/// [`missed`] and [`due`] in one scan of the agenda: `(missed, due)`, each earliest first.
pub fn look(agenda: &Agenda, now: UnixSecs, rule: &TzRule, remind: Remind) -> (Vec<Due>, Vec<Due>) {
    let (mut late, mut ripe) = (Vec::new(), Vec::new());
    each_armed(agenda, rule, remind, |d| {
        if now.get() - d.at.get() >= LATE_SECS {
            late.push(d);
        } else if d.at <= now {
            ripe.push(d);
        }
    });
    by_moment(&mut late);
    by_moment(&mut ripe);
    (late, ripe)
}

/// The instant of the next alarm: the earliest moment **after** `now` of a pending or snoozed
/// reminder of an open task or an event. One that has already come is
/// [`due`]'s or [`missed`]'s business, not an alarm. A snooze is part of it. The real instant is
/// returned however far ahead; what the alarm register can reach is the caller's rule. A reminder of
/// the other side counts only with its connection's switch in `remind`.
pub fn next_alarm(
    agenda: &Agenda,
    now: UnixSecs,
    rule: &TzRule,
    remind: Remind,
) -> Option<UnixSecs> {
    let mut next: Option<UnixSecs> = None;
    each_armed(agenda, rule, remind, |d| {
        if d.at > now && next.is_none_or(|best| d.at < best) {
            next = Some(d.at);
        }
    });
    next
}

/// The connection a reminder of the other side belongs to: its item's link (`None` for the device's own, and for
/// one whose item is not linked), for the derived index, which keeps those and filters at the moment it is read.
pub(super) fn other_slot(agenda: &Agenda, due: &Due) -> Option<Slot> {
    let (list, link) = match due.item {
        ItemRef::Task(id) => agenda.task(id).map(|t| (t.body.reminders, t.link))?,
        ItemRef::Event(id) => agenda.event(id).map(|e| (e.reminders, e.link))?,
    };
    let reminder = agenda.reminders(list).get(due.index)?;
    reminder.other.then_some(link?.slot)
}

/// The state a reminder takes when LATER is answered at `now`.
pub fn snoozed(now: UnixSecs) -> ReminderState {
    ReminderState::Snoozed(UnixSecs::new(now.get() + SNOOZE_SECS))
}

/// Moves one reminder to `state`. The change itself is the caller's journal record: this is
/// the one in-place edit a list allows.
pub fn set_state(
    agenda: &mut Agenda,
    item: ItemRef,
    index: usize,
    state: ReminderState,
) -> Result<(), Gone> {
    let list = match item {
        ItemRef::Task(id) => agenda.task(id).map(|t| t.body.reminders),
        ItemRef::Event(id) => agenda.event(id).map(|e| e.reminders),
    }
    .ok_or(Gone)?;
    let slot = agenda.reminders_mut(list).get_mut(index).ok_or(Gone)?;
    slot.state = state;
    Ok(())
}

/// The date an `At` reminder on `date` takes when its item goes from day `old` to day `new`: the
/// same number of days later or earlier. A reminder on another day stays (`None`).
pub fn followed(date: CivilDate, old: CivilDate, new: CivilDate) -> Option<CivilDate> {
    if date != old {
        return None;
    }
    date.add_days(new.days() - old.days())
}

/// Whether the local moment lies after `now` in the zone it was meant in. Without a clock, or for
/// a zone name the table does not know, it counts as ahead: the next look at the agenda then marks
/// a late one missed.
pub fn ahead(date: CivilDate, clock: Clock, zone: &str, now: Option<UnixSecs>) -> bool {
    let (Some(now), Some(rule)) = (now, tzdb::lookup(zone)) else {
        return true;
    };
    to_utc(date, Some(clock), &rule) > now
}

/// Called when the item's due date or start (date or time) changed from `old`: its relative
/// reminders follow the new moment and are pending again, whatever became of them at the old one
/// A reminder at a moment of its own **on the old day** moves by the same days with
/// the clock kept and is pending again when its new moment is after `now`; one on
/// another day keeps its date and state. The new moment is the item's own, already set. Deterministic
/// for a given `now` (a record's stamp), so a journal replay of the change yields the same states.
/// Returns how many reminders changed; an undo is this call with the old moment of the change.
pub fn item_moved(
    agenda: &mut Agenda,
    item: ItemRef,
    old: Option<When>,
    now: Option<UnixSecs>,
) -> usize {
    let (list, new) = match item {
        ItemRef::Task(id) => agenda.task(id).map(|t| (t.body.reminders, t.body.due)),
        ItemRef::Event(id) => agenda.event(id).map(|e| (e.reminders, e.start)),
    }
    .unzip();
    let (Some(list), Some(new)) = (list, new) else {
        return 0;
    };
    let days = old.zip(new).map(|(old, new)| (old.date, new.date));
    let mut all = agenda.reminders(list).to_vec();
    let mut changed = 0;
    for r in &mut all {
        let before = *r;
        match r.spec {
            ReminderSpec::Before(_) if r.state != ReminderState::Pending => {
                r.state = ReminderState::Pending;
            }
            ReminderSpec::At { date, clock, zone } => {
                let moved = days.and_then(|(old, new)| followed(date, old, new));
                if let Some(date) = moved {
                    r.spec = ReminderSpec::At { date, clock, zone };
                    if ahead(date, clock, agenda.zone(zone), now) {
                        r.state = ReminderState::Pending;
                    }
                }
            }
            ReminderSpec::Before(_) => {}
        }
        changed += usize::from(*r != before);
    }
    if changed > 0 {
        agenda.reminders_mut(list).copy_from_slice(&all);
    }
    changed
}
