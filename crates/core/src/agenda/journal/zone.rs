// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `zone.reread` and `zone.undo`: the zone names of the places of some items change, nothing else
//!
//! A place is an item's due date or start and each `At` reminder; its local date and time are what
//! the speaker meant and stay. Both records carry the rows they result in, `before`
//! and `after` of each item, so the fold decides nothing; a row applies only where the place holds
//! its `before` name, which keeps a stale record from naming a place that moved on.

use std::collections::HashSet;

use super::import::{item, text_fits};
use super::wire::{ItemRow, RereadRow, ZonesRow};
use super::Error;
use crate::agenda::arena::List;
use crate::agenda::model::{Agenda, ItemRef, Reminder, ReminderSpec, When};

type R<T> = Result<T, Error>;

/// The due date or start of an item with its reminders' list.
fn places(a: &Agenda, i: ItemRef) -> Option<(Option<When>, List<Reminder>)> {
    match i {
        ItemRef::Task(id) => a.task(id).map(|t| (t.body.due, t.body.reminders)),
        ItemRef::Event(id) => a.event(id).map(|e| (e.start, e.reminders)),
    }
}

/// The record names real places, each holding the zone its `before` says, and moves each to a name
/// that fits.
pub(super) fn validate(a: &Agenda, id: u32, zone: Option<&str>, items: &[RereadRow]) -> R<()> {
    if id == 0 || items.is_empty() {
        return Err(Error::Bad);
    }
    if let Some(zone) = zone {
        named(zone)?;
    }
    let mut seen = HashSet::new();
    for row in items {
        item(row.item)?;
        if !seen.insert(match row.item {
            ItemRow::Task(id) => (false, id),
            ItemRow::Event(id) => (true, id),
        }) {
            return Err(Error::Bad);
        }
        row_ok(a, row, zone)?;
    }
    Ok(())
}

fn named(zone: &str) -> R<()> {
    if zone.is_empty() {
        return Err(Error::Bad);
    }
    text_fits(zone)
}

fn row_ok(a: &Agenda, row: &RereadRow, zone: Option<&str>) -> R<()> {
    let target = item(row.item)?;
    let (when, list) =
        places(a, target).ok_or(Error::Agenda(crate::agenda::model::Error::Missing))?;
    let (before, after) = (&row.before, &row.after);
    if before.when.is_none() && before.reminders.is_empty() {
        return Err(Error::Bad);
    }
    match (&before.when, &after.when) {
        (None, None) => {}
        (Some(was), Some(now)) => {
            named(now)?;
            let held = when.map(|w| a.zone(w.zone));
            if held != Some(was.as_str()) || zone.is_some_and(|z| z != now) {
                return Err(Error::Bad);
            }
        }
        _ => return Err(Error::Bad),
    }
    if before.reminders.len() != after.reminders.len() {
        return Err(Error::Bad);
    }
    let reminders = a.reminders(list);
    let mut indexes = HashSet::new();
    for ((index, was), (again, now)) in before.reminders.iter().zip(&after.reminders) {
        named(now)?;
        let held = match reminders.get(usize::from(*index)).map(|r| r.spec) {
            Some(ReminderSpec::At { zone: held, .. }) => a.zone(held),
            _ => return Err(Error::Bad),
        };
        if index != again
            || held != was
            || !indexes.insert(*index)
            || zone.is_some_and(|z| z != now)
        {
            return Err(Error::Bad);
        }
    }
    Ok(())
}

/// Moves every place of every row from `before` to `after`.
pub(super) fn apply(a: &mut Agenda, items: &[RereadRow]) -> R<()> {
    for row in items {
        let target = item(row.item)?;
        if let Some(name) = &row.after.when {
            let sym = a.intern_zone(name)?;
            match target {
                ItemRef::Task(id) => {
                    if let Some(due) = a.task_mut(id).and_then(|t| t.body.due.as_mut()) {
                        due.zone = sym;
                    }
                }
                ItemRef::Event(id) => {
                    if let Some(start) = a.event_mut(id).and_then(|e| e.start.as_mut()) {
                        start.zone = sym;
                    }
                }
            }
        }
        set_reminders(a, target, &row.after)?;
    }
    Ok(())
}

fn set_reminders(a: &mut Agenda, target: ItemRef, after: &ZonesRow) -> R<()> {
    let Some((_, list)) = places(a, target) else {
        return Ok(());
    };
    for (index, name) in &after.reminders {
        let sym = a.intern_zone(name)?;
        if let Some(ReminderSpec::At { zone, .. }) = a
            .reminders_mut(list)
            .get_mut(usize::from(*index))
            .map(|r| &mut r.spec)
        {
            *zone = sym;
        }
    }
    Ok(())
}
