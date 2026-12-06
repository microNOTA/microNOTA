// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the fake Google holds: calendars with events (cancelled ones stay as tombstones with their id), task lists with tasks
//! (deleted ones stay until purged), a change counter per mutation, and the other user's side (`add_*`, `edit_*`, `remove_*`)
//! that the tests act through. Every change moves the entry's `updated` time to the server's `now`.

use std::collections::BTreeMap;

use super::wire::{b64url, base32hex, compact, date, zone_to_utc};
use super::FakeGoogle;

/// How much of a calendar the signed-in user may do (`accessRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    FreeBusyReader,
    Reader,
    Writer,
    Owner,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::FreeBusyReader => "freeBusyReader",
            Role::Reader => "reader",
            Role::Writer => "writer",
            Role::Owner => "owner",
        }
    }

    pub(super) fn parse(text: &str) -> Option<Role> {
        [
            Role::FreeBusyReader,
            Role::Reader,
            Role::Writer,
            Role::Owner,
        ]
        .into_iter()
        .find(|r| r.name() == text)
    }
}

/// One entry of a collection: the value, the change counter of its last change and whether it is deleted (a tombstone that
/// stays listed as `cancelled` or `deleted` and reserves its id).
#[derive(Debug, Clone)]
pub(super) struct Slot<T> {
    pub value: T,
    pub seq: u64,
    pub gone: bool,
}

/// A calendar of the user (a `calendarList` entry).
#[derive(Debug, Clone)]
pub(super) struct Cal {
    pub id: String,
    pub summary: String,
    pub zone: String,
    pub role: Role,
    pub primary: bool,
    pub hidden: bool,
    pub deleted: bool,
}

/// The events of one calendar, with the counter below which sync tokens are no longer served (`410 fullSyncRequired`).
#[derive(Debug, Clone, Default)]
pub(super) struct Events {
    pub slots: BTreeMap<String, Slot<Event>>,
    pub floor: u64,
}

/// The series an instance belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    /// The id of the series' master (`recurringEventId`).
    pub master: String,
    /// The start the instance had before an edit (`originalStartTime`), UTC seconds.
    pub original: i64,
}

/// An event as the other side holds it. Times are UTC seconds; an all-day event holds its first midnight and its end midnight as
/// if they were UTC (the dates), which the calendar's zone turns into instants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub summary: String,
    pub description: String,
    pub location: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    /// `start.timeZone` and `end.timeZone` as written when the event was made.
    pub zone: String,
    pub zone_end: String,
    /// `reminders.useDefault`; the overrides count only when it is false.
    pub default_reminders: bool,
    /// `reminders.overrides`: `(method, minutes)`.
    pub reminders: Vec<(String, u32)>,
    /// The attendees' addresses (the device never reads or writes them).
    pub attendees: Vec<String>,
    /// `confirmed` or `tentative`.
    pub status: String,
    pub series: Option<Series>,
    pub creator: String,
    /// Milliseconds since the epoch.
    pub created: i64,
    pub updated: i64,
}

impl Event {
    pub fn new(summary: &str, start: i64, end: i64) -> Event {
        Event {
            id: String::new(),
            summary: summary.to_owned(),
            description: String::new(),
            location: String::new(),
            start,
            end,
            all_day: false,
            zone: "UTC".to_owned(),
            zone_end: "UTC".to_owned(),
            default_reminders: true,
            reminders: Vec::new(),
            attendees: Vec::new(),
            status: "confirmed".to_owned(),
            series: None,
            creator: "ada@example.com".to_owned(),
            created: 0,
            updated: 0,
        }
    }

    /// An all-day event over `days` days from the midnight `day` (seconds at 00:00 of the date as if UTC).
    pub fn all_day(summary: &str, day: i64, days: i64) -> Event {
        Event {
            all_day: true,
            ..Event::new(summary, day, day + days * 86_400)
        }
    }

    pub fn with_id(mut self, id: &str) -> Event {
        self.id = id.to_owned();
        self
    }

    pub fn with_description(mut self, text: &str) -> Event {
        self.description = text.to_owned();
        self
    }

    pub fn with_location(mut self, text: &str) -> Event {
        self.location = text.to_owned();
        self
    }

    pub fn with_zone(mut self, zone: &str) -> Event {
        self.zone = zone.to_owned();
        self.zone_end = zone.to_owned();
        self
    }

    /// One popup reminder `minutes` before the start (and not the calendar's defaults).
    pub fn with_reminder(mut self, minutes: u32) -> Event {
        self.default_reminders = false;
        self.reminders = vec![("popup".to_owned(), minutes)];
        self
    }

    pub fn with_attendee(mut self, address: &str) -> Event {
        self.attendees.push(address.to_owned());
        self
    }

    /// The instants the event spans in a calendar whose zone is `zone` (a date is a midnight of that zone).
    pub(super) fn span(&self, zone: &str) -> (i64, i64) {
        if self.all_day {
            let at = |wall| zone_to_utc(wall, zone).unwrap_or(wall);
            (at(self.start), at(self.end))
        } else {
            (self.start, self.end)
        }
    }
}

/// A task as the other side holds it. `due` is the date only (`YYYY-MM-DD`): Tasks keeps no time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub notes: String,
    /// `needsAction` or `completed`.
    pub status: String,
    pub due: Option<String>,
    /// Milliseconds since the epoch.
    pub completed: Option<i64>,
    /// Completed in a first-party client and cleared from view: listed only with `showHidden=true`.
    pub hidden: bool,
    pub parent: Option<String>,
    pub position: String,
    pub updated: i64,
}

impl Task {
    pub fn new(title: &str) -> Task {
        Task {
            id: String::new(),
            title: title.to_owned(),
            notes: String::new(),
            status: "needsAction".to_owned(),
            due: None,
            completed: None,
            hidden: false,
            parent: None,
            position: String::new(),
            updated: 0,
        }
    }

    pub fn with_notes(mut self, notes: &str) -> Task {
        self.notes = notes.to_owned();
        self
    }

    /// The due date as `YYYY-MM-DD`.
    pub fn with_due(mut self, day: &str) -> Task {
        self.due = Some(day.to_owned());
        self
    }

    pub fn done(mut self, at_ms: i64) -> Task {
        self.status = "completed".to_owned();
        self.completed = Some(at_ms);
        self
    }
}

/// A task list.
#[derive(Debug, Clone)]
pub(super) struct TaskList {
    pub id: String,
    pub title: String,
    pub updated: i64,
}

// ---- the other user

impl FakeGoogle {
    /// The next change counter.
    pub(super) fn bump(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn fresh(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    // calendars and events

    /// A calendar of the user's list (`id` is an address or `…@group.calendar.google.com` for a shared one, as Google's are); the
    /// first one made is the primary. Its time zone is `UTC` until `set_calendar_zone`.
    pub fn add_calendar(&mut self, id: &str, summary: &str, role: Role) {
        let primary = self.cals.is_empty();
        self.cals.push(Cal {
            id: id.to_owned(),
            summary: summary.to_owned(),
            zone: "UTC".to_owned(),
            role,
            primary,
            hidden: false,
            deleted: false,
        });
        self.events.insert(id.to_owned(), Events::default());
    }

    pub fn set_calendar_zone(&mut self, cal: &str, zone: &str) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.zone = zone.to_owned();
        }
    }

    pub fn set_role(&mut self, cal: &str, role: Role) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.role = role;
        }
    }

    pub fn rename_calendar(&mut self, cal: &str, summary: &str) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.summary = summary.to_owned();
        }
    }

    /// The user hides the calendar in their list (`calendarList` leaves it out without `showHidden=true`).
    pub fn hide_calendar(&mut self, cal: &str, hidden: bool) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.hidden = hidden;
        }
    }

    /// The user removes the calendar from their list: its events are `404`.
    pub fn remove_calendar(&mut self, cal: &str) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.deleted = true;
        }
        self.events.remove(cal);
    }

    pub(super) fn cal(&self, id: &str) -> Option<&Cal> {
        let id = if id == "primary" {
            self.cals
                .iter()
                .find(|c| c.primary && !c.deleted)?
                .id
                .as_str()
        } else {
            id
        };
        self.cals.iter().find(|c| c.id == id && !c.deleted)
    }

    /// An event as the other user; returns its id (the event's own when it has one, else a new one). A master of a series is
    /// [`FakeGoogle::add_series`].
    pub fn add_event(&mut self, cal: &str, mut event: Event) -> String {
        if event.id.is_empty() {
            let n = self.fresh();
            event.id = base32hex(n);
        }
        let id = event.id.clone();
        event.created = self.now;
        event.updated = self.now;
        let seq = self.bump();
        if let Some(events) = self.events.get_mut(cal) {
            events.slots.insert(
                id.clone(),
                Slot {
                    value: event,
                    seq,
                    gone: false,
                },
            );
        }
        id
    }

    /// `count` instances of `event`, one every `every_days` days (each keeps the length), as `singleEvents=true` lists them: each
    /// has its own id (`<master>_<start>`), the master's id as `recurringEventId` and its start as `originalStartTime`. Returns
    /// the instances' ids. The master itself is never listed or readable.
    pub fn add_series(
        &mut self,
        cal: &str,
        event: &Event,
        every_days: i64,
        count: u32,
    ) -> Vec<String> {
        let n = self.fresh();
        let master = base32hex(n);
        (0..count)
            .map(|k| {
                let shift = i64::from(k) * every_days * 86_400;
                let mut e = event.clone();
                e.start += shift;
                e.end += shift;
                let tail = if e.all_day {
                    date(e.start).replace('-', "")
                } else {
                    compact(e.start)
                };
                e.id = format!("{master}_{tail}");
                e.series = Some(Series {
                    master: master.clone(),
                    original: e.start,
                });
                self.add_event(cal, e)
            })
            .collect()
    }

    /// Changes an event as the other user (its etag and `updated` move); whether it was there.
    pub fn edit_event(&mut self, cal: &str, id: &str, change: impl FnOnce(&mut Event)) -> bool {
        let seq = self.bump();
        let now = self.now;
        let Some(slot) = self
            .events
            .get_mut(cal)
            .and_then(|e| e.slots.get_mut(id))
            .filter(|s| !s.gone)
        else {
            return false;
        };
        change(&mut slot.value);
        slot.value.updated = now;
        slot.seq = seq;
        true
    }

    /// Deletes an event (or cancels an instance) as the other user: it stays as a `cancelled` tombstone that reserves its id.
    pub fn remove_event(&mut self, cal: &str, id: &str) -> bool {
        let seq = self.bump();
        let now = self.now;
        let Some(slot) = self
            .events
            .get_mut(cal)
            .and_then(|e| e.slots.get_mut(id))
            .filter(|s| !s.gone)
        else {
            return false;
        };
        slot.gone = true;
        slot.seq = seq;
        slot.value.updated = now;
        true
    }

    /// Google forgets the tombstones of a calendar: their ids can be used again and no read tells them deleted.
    pub fn purge_cancelled(&mut self, cal: &str) {
        if let Some(events) = self.events.get_mut(cal) {
            events.slots.retain(|_, s| !s.gone);
        }
    }

    pub fn event(&self, cal: &str, id: &str) -> Option<&Event> {
        self.events
            .get(cal)?
            .slots
            .get(id)
            .filter(|s| !s.gone)
            .map(|s| &s.value)
    }

    /// Whether the id is held as a cancelled event.
    pub fn is_cancelled(&self, cal: &str, id: &str) -> bool {
        self.events
            .get(cal)
            .and_then(|e| e.slots.get(id))
            .is_some_and(|s| s.gone)
    }

    /// The ids of a calendar's live events, sorted.
    pub fn event_ids(&self, cal: &str) -> Vec<String> {
        self.events
            .get(cal)
            .map(|e| {
                e.slots
                    .iter()
                    .filter(|(_, s)| !s.gone)
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The etag an event has now (as the `etag` property and `If-Match` write it, with its quotes).
    pub fn etag(&self, cal: &str, id: &str) -> Option<String> {
        let slot = self.events.get(cal)?.slots.get(id)?;
        Some(super::json::etag(slot.seq, slot.value.updated))
    }

    /// Every sync token of this calendar is `410 fullSyncRequired` from now on.
    pub fn expire_sync_tokens(&mut self, cal: &str) {
        let seq = self.bump();
        if let Some(e) = self.events.get_mut(cal) {
            e.floor = seq;
        }
    }

    // task lists and tasks

    /// A task list; returns its id.
    pub fn add_list(&mut self, title: &str) -> String {
        let n = self.fresh();
        let id = b64url(format!("list{n:08}").as_bytes());
        self.lists.push(TaskList {
            id: id.clone(),
            title: title.to_owned(),
            updated: self.now,
        });
        self.tasks.insert(id.clone(), BTreeMap::new());
        id
    }

    pub fn rename_list(&mut self, list: &str, title: &str) -> bool {
        let now = self.now;
        match self.lists.iter_mut().find(|l| l.id == list) {
            Some(l) => {
                l.title = title.to_owned();
                l.updated = now;
                true
            }
            None => false,
        }
    }

    pub fn remove_list(&mut self, list: &str) -> bool {
        let before = self.lists.len();
        self.lists.retain(|l| l.id != list);
        self.tasks.remove(list);
        self.lists.len() != before
    }

    pub fn list_ids(&self) -> Vec<String> {
        self.lists.iter().map(|l| l.id.clone()).collect()
    }

    pub fn list_title(&self, list: &str) -> Option<&str> {
        self.lists
            .iter()
            .find(|l| l.id == list)
            .map(|l| l.title.as_str())
    }

    /// A task as the other user; returns its id.
    pub fn add_task(&mut self, list: &str, mut task: Task) -> String {
        let n = self.fresh();
        task.id = b64url(format!("task{n:08}").as_bytes());
        task.position = format!("{n:020}");
        task.updated = self.now;
        let id = task.id.clone();
        let seq = self.bump();
        if let Some(set) = self.tasks.get_mut(list) {
            set.insert(
                id.clone(),
                Slot {
                    value: task,
                    seq,
                    gone: false,
                },
            );
        }
        id
    }

    pub fn edit_task(&mut self, list: &str, id: &str, change: impl FnOnce(&mut Task)) -> bool {
        let seq = self.bump();
        let now = self.now;
        let Some(slot) = self
            .tasks
            .get_mut(list)
            .and_then(|s| s.get_mut(id))
            .filter(|s| !s.gone)
        else {
            return false;
        };
        change(&mut slot.value);
        slot.value.updated = now;
        slot.seq = seq;
        true
    }

    /// The other user completes a task in a first-party client: `completed` now, and hidden from a default listing.
    pub fn complete_task_first_party(&mut self, list: &str, id: &str) -> bool {
        let now = self.now;
        self.edit_task(list, id, |t| {
            t.status = "completed".to_owned();
            t.completed = Some(now);
            t.hidden = true;
        })
    }

    /// Deletes a task as the other user: it stays listed (`deleted: true`) with `showDeleted=true`.
    pub fn remove_task(&mut self, list: &str, id: &str) -> bool {
        let seq = self.bump();
        let now = self.now;
        let Some(slot) = self
            .tasks
            .get_mut(list)
            .and_then(|s| s.get_mut(id))
            .filter(|s| !s.gone)
        else {
            return false;
        };
        slot.gone = true;
        slot.seq = seq;
        slot.value.updated = now;
        true
    }

    /// Google forgets the deleted tasks of a list: no read tells them deleted any more.
    pub fn purge_deleted_tasks(&mut self, list: &str) {
        if let Some(set) = self.tasks.get_mut(list) {
            set.retain(|_, s| !s.gone);
        }
    }

    pub fn task(&self, list: &str, id: &str) -> Option<&Task> {
        self.tasks
            .get(list)?
            .get(id)
            .filter(|s| !s.gone)
            .map(|s| &s.value)
    }

    pub fn is_deleted_task(&self, list: &str, id: &str) -> bool {
        self.tasks
            .get(list)
            .and_then(|s| s.get(id))
            .is_some_and(|s| s.gone)
    }

    /// The ids of a list's live tasks, in creation order.
    pub fn task_ids(&self, list: &str) -> Vec<String> {
        let mut found: Vec<&Slot<Task>> = self
            .tasks
            .get(list)
            .map(|s| s.values().filter(|s| !s.gone).collect())
            .unwrap_or_default();
        found.sort_by_key(|s| s.value.position.clone());
        found.into_iter().map(|s| s.value.id.clone()).collect()
    }
}
