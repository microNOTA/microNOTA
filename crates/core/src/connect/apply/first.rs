// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first read's match: [`matching`] finds the device item a remote
//! item with no link of its own is the same as, so the read links the two instead of doubling the item.
//!
//! * an **event** matches an unlinked, dated device event with the same normalised title (`normalise::key`) and the
//!   same start: the same instant to the minute for a timed start, the same day for a whole day;
//! * a **task** matches an unlinked device task with the same normalised title in the project of the remote item's list
//!   (`Env::project`; a list nobody chose maps to none, so its tasks match nothing);
//! * an item whose link belongs to another connection or epoch counts as unlinked (`Link` says nothing about this one);
//! * a device item is matched once: the record that links it makes it linked for the next remote item of that title, so a
//!   second one of the same title is created. The first in the agenda's order wins when several fit.
//!
//! Pure, on the agenda as it is now; the walk pauses every `PAUSE_EVERY` rows (a first read meets every device item).

use super::{make, Env};
use crate::agenda::journal::EventRow;
use crate::agenda::model::{Agenda, Event, Task};
use crate::connect::conv::RemoteItem;
use crate::connect::{Link, Slot};
use crate::normalise;
use crate::pause;

/// Rows looked at between two [`pause::point`]s.
const PAUSE_EVERY: usize = 200;
/// A remote day and the device's differ by at most this many days for one moment (zones span 26 hours).
const DAYS_APART: i64 = 2;

/// The device item a remote item is the same as.
pub(super) enum Hit<'a> {
    Task(&'a Task),
    Event(&'a Event),
}

/// The link is another connection's, or none.
fn free(link: Option<Link>, env: &Env) -> bool {
    link.is_none_or(|l| l.slot != env.slot || l.epoch != env.epoch)
}

/// The unlinked device item the remote one is the same as, if there is one (see the module description).
pub(super) fn matching<'a>(agenda: &'a Agenda, env: &Env, remote: &RemoteItem) -> Option<Hit<'a>> {
    if remote.deleted || remote.fields.title.trim().is_empty() {
        return None;
    }
    let title = normalise::key(&remote.fields.title);
    match env.slot {
        Slot::Task => task(agenda, env, &title).map(Hit::Task),
        Slot::Cal => event(agenda, env, remote, &title).map(Hit::Event),
    }
}

fn task<'a>(agenda: &'a Agenda, env: &Env, title: &str) -> Option<&'a Task> {
    let project = env.project?;
    agenda.tasks().enumerate().find_map(|(i, task)| {
        if i % PAUSE_EVERY == 0 {
            pause::point();
        }
        let fits = free(task.link, env)
            && task.body.project.get() == project
            && normalise::key(agenda.text(task.body.title)) == title;
        fits.then_some(task)
    })
}

fn event<'a>(agenda: &'a Agenda, env: &Env, remote: &RemoteItem, title: &str) -> Option<&'a Event> {
    let start = remote.fields.start.as_ref()?;
    agenda.events().enumerate().find_map(|(i, event)| {
        if i % PAUSE_EVERY == 0 {
            pause::point();
        }
        let when = event.start.as_ref()?;
        let near = (when.date.days() - start.date.days()).abs() <= DAYS_APART;
        let fits = free(event.link, env)
            && near
            && normalise::key(agenda.text(event.title)) == title
            && make::same_start(&EventRow::of(agenda, event), start, env);
        fits.then_some(event)
    })
}
