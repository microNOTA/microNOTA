// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the fake Graph holds: calendars with events, To Do lists with tasks, a change counter per mutation so a delta can say what
//! changed since a link, and the other user's side (`add_*`, `edit_*`, `remove_*`, `move_task`) that the tests act through.

use std::collections::BTreeMap;

use super::FakeGraph;

/// One entry of a collection: the value, the change counter of its last change and whether it is deleted (a tombstone a delta
/// reports as `@removed`).
#[derive(Debug, Clone)]
pub(super) struct Slot<T> {
    pub value: T,
    pub seq: u64,
    pub gone: bool,
    /// The change counter when the entry was made: a change a link never saw the start of is not told as a removal.
    pub born: u64,
}

/// A set of entries by id with the counter below which delta links are no longer served (`410 syncStateNotFound`).
#[derive(Debug, Clone)]
pub(super) struct Coll<T> {
    pub slots: BTreeMap<String, Slot<T>>,
    pub floor: u64,
}

impl<T> Default for Coll<T> {
    fn default() -> Coll<T> {
        Coll {
            slots: BTreeMap::new(),
            floor: 0,
        }
    }
}

impl<T> Coll<T> {
    pub fn put(&mut self, id: &str, value: T, seq: u64) {
        self.slots.insert(
            id.to_owned(),
            Slot {
                value,
                seq,
                gone: false,
                born: seq,
            },
        );
    }

    pub fn live(&self, id: &str) -> Option<&T> {
        self.slots.get(id).filter(|s| !s.gone).map(|s| &s.value)
    }

    pub fn edit(&mut self, id: &str, seq: u64) -> Option<&mut T> {
        let slot = self.slots.get_mut(id).filter(|s| !s.gone)?;
        slot.seq = seq;
        Some(&mut slot.value)
    }

    pub fn remove(&mut self, id: &str, seq: u64) -> bool {
        match self.slots.get_mut(id) {
            Some(slot) if !slot.gone => {
                slot.gone = true;
                slot.seq = seq;
                true
            }
            _ => false,
        }
    }

    pub fn live_ids(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter(|(_, s)| !s.gone)
            .map(|(id, _)| id.clone())
            .collect()
    }
}

/// A calendar of the user.
#[derive(Debug, Clone)]
pub(super) struct Cal {
    pub id: String,
    pub name: String,
    pub can_edit: bool,
    pub default: bool,
}

/// An event as the other side holds it. Times are UTC seconds; an all-day event holds its first midnight and its end midnight as
/// if they were UTC (Outlook keeps all-day events floating).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub subject: String,
    pub notes: String,
    /// The notes are HTML (Outlook's own events are; Graph wraps or strips them as the request's `Prefer` asks).
    pub html: bool,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    /// `originalStartTimeZone` and `originalEndTimeZone`, as the zone was named when the event was made (Windows names for
    /// Outlook's own).
    pub zone: String,
    pub zone_end: String,
    pub place: String,
    pub reminder_on: bool,
    pub reminder_minutes: u32,
    /// The `transactionId` the creating client sent.
    pub txn: Option<String>,
    /// The id of the series master of an occurrence or exception; the master itself is never listed or readable.
    pub series: Option<String>,
    pub exception: bool,
    pub attendees: Vec<String>,
    pub categories: Vec<String>,
    pub importance: String,
    pub created: i64,
    pub modified: i64,
}

impl Event {
    pub fn new(subject: &str, start: i64, end: i64) -> Event {
        Event {
            id: String::new(),
            subject: subject.to_owned(),
            notes: String::new(),
            html: false,
            start,
            end,
            all_day: false,
            zone: "UTC".to_owned(),
            zone_end: "UTC".to_owned(),
            place: String::new(),
            reminder_on: false,
            reminder_minutes: 15,
            txn: None,
            series: None,
            exception: false,
            attendees: Vec::new(),
            categories: Vec::new(),
            importance: "normal".to_owned(),
            created: 0,
            modified: 0,
        }
    }

    /// An all-day event over `days` days from the midnight `day` (seconds at 00:00 of the date as if UTC).
    pub fn all_day(subject: &str, day: i64, days: i64) -> Event {
        Event {
            all_day: true,
            ..Event::new(subject, day, day + days * 86_400)
        }
    }

    pub fn with_notes(mut self, notes: &str, html: bool) -> Event {
        self.notes = notes.to_owned();
        self.html = html;
        self
    }

    pub fn with_place(mut self, place: &str) -> Event {
        self.place = place.to_owned();
        self
    }

    pub fn with_zone(mut self, zone: &str) -> Event {
        self.zone = zone.to_owned();
        self.zone_end = zone.to_owned();
        self
    }

    pub fn with_reminder(mut self, minutes: u32) -> Event {
        self.reminder_on = true;
        self.reminder_minutes = minutes;
        self
    }

    pub fn with_txn(mut self, txn: &str) -> Event {
        self.txn = Some(txn.to_owned());
        self
    }

    pub fn with_attendee(mut self, address: &str) -> Event {
        self.attendees.push(address.to_owned());
        self
    }
}

/// A resource linked to a task (`linkedResource`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    pub id: String,
    pub web_url: String,
    pub app: String,
    pub display: String,
    pub external_id: String,
}

/// A To Do task. `due` is a date and a zone name (To Do keeps the date only); `reminder` and `completed` hold the local
/// `dateTime` text and the zone as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub notes: String,
    pub importance: String,
    pub status: String,
    pub due: Option<(String, String)>,
    pub reminder: Option<(String, String)>,
    pub completed: Option<(String, String)>,
    pub categories: Vec<String>,
    pub linked: Vec<Linked>,
    pub created: i64,
    pub modified: i64,
}

impl Task {
    pub fn new(title: &str) -> Task {
        Task {
            id: String::new(),
            title: title.to_owned(),
            notes: String::new(),
            importance: "normal".to_owned(),
            status: "notStarted".to_owned(),
            due: None,
            reminder: None,
            completed: None,
            categories: Vec::new(),
            linked: Vec::new(),
            created: 0,
            modified: 0,
        }
    }

    pub fn with_due(mut self, date: &str) -> Task {
        self.due = Some((date.to_owned(), "UTC".to_owned()));
        self
    }

    pub fn with_notes(mut self, notes: &str) -> Task {
        self.notes = notes.to_owned();
        self
    }

    pub fn with_importance(mut self, importance: &str) -> Task {
        self.importance = importance.to_owned();
        self
    }

    pub fn with_status(mut self, status: &str) -> Task {
        self.status = status.to_owned();
        self
    }

    /// The `externalId` of the task's first linked resource, the key the device made it with.
    pub fn external_id(&self) -> Option<&str> {
        self.linked.first().map(|l| l.external_id.as_str())
    }
}

/// A To Do list.
#[derive(Debug, Clone)]
pub(super) struct ListMeta {
    pub name: String,
    /// `defaultList`, `flaggedEmails` or `none`.
    pub wellknown: String,
}

// ---- the other user

impl FakeGraph {
    /// The next change counter.
    pub(super) fn bump(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// A Graph-looking id: `AAkA` is the immutable form of an event id, `AAMk` the rest.
    pub(super) fn new_id(&mut self, tag: &str) -> String {
        self.ids += 1;
        let lead = if tag == "Ev" { "AAkA" } else { "AAMk" };
        format!("{lead}{tag}{:05}-x_AAA=", self.ids)
    }

    // calendars and events

    /// A calendar; the first one made is the default. Returns its id.
    pub fn add_calendar(&mut self, name: &str, can_edit: bool) -> String {
        let id = self.new_id("Ca");
        let default = self.cals.is_empty();
        self.cals.push(Cal {
            id: id.clone(),
            name: name.to_owned(),
            can_edit,
            default,
        });
        self.events.insert(id.clone(), Coll::default());
        id
    }

    pub fn set_can_edit(&mut self, cal: &str, can_edit: bool) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.can_edit = can_edit;
        }
    }

    pub fn rename_calendar(&mut self, cal: &str, name: &str) {
        if let Some(c) = self.cals.iter_mut().find(|c| c.id == cal) {
            c.name = name.to_owned();
        }
    }

    pub fn remove_calendar(&mut self, cal: &str) {
        self.cals.retain(|c| c.id != cal);
        self.events.remove(cal);
    }

    pub fn calendar_ids(&self) -> Vec<String> {
        self.cals.iter().map(|c| c.id.clone()).collect()
    }

    /// An event as the other user; returns its id (a master of a series is [`FakeGraph::add_series`]).
    pub fn add_event(&mut self, cal: &str, mut event: Event) -> String {
        let id = self.new_id("Ev");
        event.id.clone_from(&id);
        event.created = self.now;
        event.modified = self.now;
        let seq = self.bump();
        if let Some(coll) = self.events.get_mut(cal) {
            coll.put(&id, event, seq);
        }
        id
    }

    /// `count` occurrences of `event`, one every `every_days` days (each keeps the length), as the occurrences Graph lists in a
    /// calendar view, with the id of the master they share. Returns the occurrences' ids.
    pub fn add_series(
        &mut self,
        cal: &str,
        event: &Event,
        every_days: i64,
        count: u32,
    ) -> Vec<String> {
        let master = self.new_id("Ma");
        (0..count)
            .map(|n| {
                let shift = i64::from(n) * every_days * 86_400;
                let mut e = event.clone();
                e.start += shift;
                e.end += shift;
                e.series = Some(master.clone());
                self.add_event(cal, e)
            })
            .collect()
    }

    /// Changes an event as the other user (its change key moves); whether it was there. Either form of an id is taken.
    pub fn edit_event(&mut self, cal: &str, id: &str, change: impl FnOnce(&mut Event)) -> bool {
        let id = &super::json::immutable_id(id);
        let seq = self.bump();
        let now = self.now;
        match self.events.get_mut(cal).and_then(|c| c.edit(id, seq)) {
            Some(event) => {
                change(event);
                event.modified = now;
                true
            }
            None => false,
        }
    }

    /// Deletes an event (or cancels an occurrence) as the other user; whether it was there.
    pub fn remove_event(&mut self, cal: &str, id: &str) -> bool {
        let id = &super::json::immutable_id(id);
        let seq = self.bump();
        self.events.get_mut(cal).is_some_and(|c| c.remove(id, seq))
    }

    pub fn event(&self, cal: &str, id: &str) -> Option<&Event> {
        self.events.get(cal)?.live(&super::json::immutable_id(id))
    }

    /// The ids of a calendar's live events, sorted.
    pub fn event_ids(&self, cal: &str) -> Vec<String> {
        self.events.get(cal).map(Coll::live_ids).unwrap_or_default()
    }

    /// The change key an event has now.
    pub fn change_key(&self, cal: &str, id: &str) -> Option<String> {
        let id = super::json::immutable_id(id);
        let slot = self.events.get(cal)?.slots.get(&id).filter(|s| !s.gone)?;
        Some(super::api::change_key(slot.seq))
    }

    // lists and tasks

    /// A To Do list; the first one made is the default list (`Tasks`). Returns its id.
    pub fn add_list(&mut self, name: &str) -> String {
        let id = self.new_id("Li");
        let wellknown = if self.lists.slots.is_empty() {
            "defaultList"
        } else {
            "none"
        };
        let seq = self.bump();
        self.lists.put(
            &id,
            ListMeta {
                name: name.to_owned(),
                wellknown: wellknown.to_owned(),
            },
            seq,
        );
        self.tasks.insert(id.clone(), Coll::default());
        id
    }

    pub fn rename_list(&mut self, list: &str, name: &str) -> bool {
        let seq = self.bump();
        match self.lists.edit(list, seq) {
            Some(l) => {
                l.name = name.to_owned();
                true
            }
            None => false,
        }
    }

    pub fn remove_list(&mut self, list: &str) -> bool {
        let seq = self.bump();
        let had = self.lists.remove(list, seq);
        self.tasks.remove(list);
        had
    }

    pub fn list_ids(&self) -> Vec<String> {
        self.lists.live_ids()
    }

    pub fn list_name(&self, list: &str) -> Option<&str> {
        self.lists.live(list).map(|l| l.name.as_str())
    }

    /// A task as the other user; returns its id.
    pub fn add_task(&mut self, list: &str, mut task: Task) -> String {
        let id = self.new_id("Ta");
        task.id.clone_from(&id);
        task.created = self.now;
        task.modified = self.now;
        for (n, linked) in task.linked.iter_mut().enumerate() {
            if linked.id.is_empty() {
                linked.id = format!("link-{}-{n}", self.ids);
            }
        }
        let seq = self.bump();
        if let Some(coll) = self.tasks.get_mut(list) {
            coll.put(&id, task, seq);
        }
        id
    }

    pub fn edit_task(&mut self, list: &str, id: &str, change: impl FnOnce(&mut Task)) -> bool {
        let seq = self.bump();
        let now = self.now;
        match self.tasks.get_mut(list).and_then(|c| c.edit(id, seq)) {
            Some(task) => {
                change(task);
                task.modified = now;
                true
            }
            None => false,
        }
    }

    pub fn remove_task(&mut self, list: &str, id: &str) -> bool {
        let seq = self.bump();
        self.tasks.get_mut(list).is_some_and(|c| c.remove(id, seq))
    }

    /// The other user moves a task to another list, as To Do's own app does: a deleted task in the old list and a new one (with
    /// a new id and the same fields, linked resources included) in the new list. Returns the new id.
    pub fn move_task(&mut self, from: &str, to: &str, id: &str) -> Option<String> {
        let task = self.task(from, id)?.clone();
        self.remove_task(from, id);
        Some(self.add_task(to, task))
    }

    pub fn task(&self, list: &str, id: &str) -> Option<&Task> {
        self.tasks.get(list)?.live(id)
    }

    /// The ids of a list's live tasks, sorted.
    pub fn task_ids(&self, list: &str) -> Vec<String> {
        self.tasks.get(list).map(Coll::live_ids).unwrap_or_default()
    }

    // delta links

    /// Every delta link of this calendar's view is `syncStateNotFound` from now on.
    pub fn expire_events(&mut self, cal: &str) {
        let seq = self.bump();
        if let Some(c) = self.events.get_mut(cal) {
            c.floor = seq;
        }
    }

    /// Every delta link of the lists is `syncStateNotFound` from now on.
    pub fn expire_lists(&mut self) {
        let seq = self.bump();
        self.lists.floor = seq;
    }

    /// Every delta link of this list's tasks is `syncStateNotFound` from now on.
    pub fn expire_tasks(&mut self, list: &str) {
        let seq = self.bump();
        if let Some(c) = self.tasks.get_mut(list) {
            c.floor = seq;
        }
    }
}
