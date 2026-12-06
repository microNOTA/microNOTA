// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reminders from the other side: [`Remind`] is the two
//! switches *Remind me of these on the device* that the agenda's alarm rule reads, [`own`] the reminders a push writes
//! back, [`merge_other`] what a read makes of an item's list.
//!
//! An imported reminder is a device reminder marked `other`. It rings (and is found due or missed) only while the
//! switch of its item's connection is on; the switches are read at every alarm computation, so switching one takes
//! effect at once, without a read, through the one alarm. While it is off the reminder stays on the item.

use super::{ConnSettings, Slot};
use crate::agenda::model::{Reminder, ReminderSpec};

/// The switches of the two connections: whose `other` reminders ring. Both off by default, and for a row that is
/// not connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Remind {
    cal: bool,
    task: bool,
}

impl Remind {
    pub const OFF: Remind = Remind::new(false, false);
    /// Both on: what the derived index keeps, to filter at the moment it is read.
    pub const ALL: Remind = Remind::new(true, true);

    pub const fn new(cal: bool, task: bool) -> Remind {
        Remind { cal, task }
    }

    /// The switches of the connected rows (`None`: not connected).
    pub fn of(cal: Option<&ConnSettings>, task: Option<&ConnSettings>) -> Remind {
        Remind::new(
            cal.is_some_and(|c| c.remind),
            task.is_some_and(|c| c.remind),
        )
    }

    pub const fn on(self, slot: Slot) -> bool {
        match slot {
            Slot::Cal => self.cal,
            Slot::Task => self.task,
        }
    }

    /// Whether `reminder` of an item linked through `slot` may ring: the device's own always, one of the other side
    /// only with its connection's switch on (an unlinked item has no connection: it never rings).
    pub fn rings(self, reminder: &Reminder, slot: Option<Slot>) -> bool {
        !reminder.other || slot.is_some_and(|slot| self.on(slot))
    }
}

/// The reminders of the device's own, the ones a push writes back; the other side's go back as it holds them.
pub fn own(list: &[Reminder]) -> impl Iterator<Item = ReminderSpec> + '_ {
    list.iter().filter(|r| !r.other).map(|r| r.spec)
}

/// The item's reminders after a read that found `theirs` on the other side: the device's own stay as they are
/// (a read never clears what the other side cannot hold), a reminder of the other side stays with its
/// state while it is still there, goes when it is not, and a new one comes in pending. One equal to a device reminder
/// is that reminder's echo (the other side holds what the push wrote) and is not imported twice. Idempotent: a read
/// that finds nothing new returns `current`.
pub fn merge_other(current: &[Reminder], theirs: &[ReminderSpec]) -> Vec<Reminder> {
    let mine: Vec<ReminderSpec> = own(current).collect();
    let mut merged: Vec<Reminder> = Vec::with_capacity(current.len().max(theirs.len()));
    for r in current {
        let stays = !r.other
            || (theirs.contains(&r.spec)
                && !mine.contains(&r.spec)
                && !merged.iter().any(|m| m.other && m.spec == r.spec));
        if stays {
            merged.push(*r);
        }
    }
    for spec in theirs {
        if !mine.contains(spec) && !merged.iter().any(|m| m.spec == *spec) {
            merged.push(Reminder {
                other: true,
                ..Reminder::new(*spec)
            });
        }
    }
    merged
}
