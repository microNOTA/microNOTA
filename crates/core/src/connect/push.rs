// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the device sends, and what comes of it:
//! [`build`] makes the next push from what waits ([`waiting_at`]) in the
//! plan's order (lists, deletes, creates, updates), the fields of each item as the generic seam states them
//! ([`RemoteFields`], the device's scale; a provider maps them with the `to` side of the fold tables), and [`settle`] turns
//! what the other side confirmed into the records that link the items. Pure, on the agenda as it is now.
//!
//! * **The create key** ([`create_key`]) names the item to the other side so that a create sent twice is one item: `n`, the
//!   epoch in eight hex digits, the kind of item (`t`, `e`, `p`) and the device's number, lowercase letters and digits only
//!   (CalDAV's `UID` and file name, Google's event id, Graph's `transactionId`). [`parse_key`] reads it back: a read that
//!   meets a key of this connection links the item instead of importing it (`apply::find`).
//! * **A create without a key** (Google Tasks takes none of ours): the push records `conn.pending` for the task before the
//!   request ([`Built::pending`]), the next read links the first task of the same list and title made after it
//!   (`apply::find`), and until then the task is held back ([`held`]): a create that may have gone through is never sent
//!   twice. Once a read of its list began after the row and ended whole without finding it, the create goes out again.
//! * **A put's key in the answer** is the create key, the remote id of an update or a delete, the project's key of a list.
//!   Every put leaves a [`Note`] (what the key stands for and the stamp the item had when it was built), so an answer that
//!   comes later is settled against the stamps of the time (an item changed again meanwhile keeps waiting).
//! * **An item the other side refused in this turn** (`skip`) is not sent again in it. An item too long for the other side
//!   is refused here ([`Built::refused`]) and not sent. Moves between lists and the removal of a link (`lists::moves`) are the
//!   providers': an update puts the task's current list in its fields.
//!
//! `Debug` of the values prints counts only.

use std::fmt;

use super::conv::{Pushed, RemoteFields, RemoteReminder, When};
use super::phase::{Put, Puts, Settle};
use super::slot::Kind;
use super::{
    list_for, waiting, waiting_at, ConnSettings, ConnState, Epoch, Reason, Slot, Subject, Waiting,
};
use crate::agenda::journal::{
    EndRow, EventRow, LinkSetRow, Op, ReminderRow, ReminderSpecRow, SubjectRow, TaskRow,
};
use crate::agenda::model::{Agenda, ProjectId};
use crate::date::{self, CivilDate, Clock};
use crate::params::{K_CONN_BATCH, K_CONN_ITEM_MAX};
use crate::time::UnixSecs;
use crate::tzdb;

/// What a put's key in the answer stands for.
#[derive(Clone, PartialEq, Eq)]
pub struct Note {
    /// The key the put goes by ([`Put::key`]).
    pub key: String,
    /// The item it is about; `None` for a delete (its tombstone is told by the answer's key).
    pub subject: Option<Subject>,
    /// The device's name for the item (`t12`, `e7`, `p3`).
    pub name: String,
    /// The item's `changed` stamp when the put was built: the link's `ds`.
    pub ds: UnixSecs,
    /// The occurrence a change is about (empty for none).
    pub occ: String,
    /// The list's name for a project's put (`list_synced`).
    pub title: String,
}

impl fmt::Debug for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Note")
    }
}

/// The next push: the puts, one note each, and the items refused before they were sent.
#[derive(Default)]
pub struct Built {
    pub puts: Puts,
    pub notes: Vec<Note>,
    /// Items the device did not send because the other side could not hold them (`name`, why).
    pub refused: Vec<(String, Reason)>,
    /// The records to write before the puts go out: `conn.pending` for each create that carries no key.
    pub pending: Vec<Op>,
}

impl Built {
    /// Packs one put with its note (one at a time: a list of the puts would hold a string per field); a put that
    /// does not pack is refused as too long.
    fn pack(&mut self, put: Put, note: Note) {
        if self.puts.push(&put).is_ok() {
            self.notes.push(note);
        } else if note.subject.is_some() {
            self.refused.push((note.name, Reason::TooLong));
        }
    }

    /// Nothing to send and nothing refused.
    pub fn is_empty(&self) -> bool {
        self.puts.is_empty() && self.refused.is_empty()
    }
}

impl fmt::Debug for Built {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Built({} puts, {} refused)",
            self.puts.len(),
            self.refused.len()
        )
    }
}

/// Whether the creates of this row go out without a key of ours (Google Tasks).
fn keyless(settings: &ConnSettings, slot: Slot) -> bool {
    settings.kind == Kind::Google && slot == Slot::Task
}

/// Whether a read of the task's list that began after `at` ended whole (a cursor with a place is a read still under way).
fn read_after(state: &ConnState, project: ProjectId, at: UnixSecs) -> bool {
    list_for(state, project)
        .and_then(|list| list.cursor.as_ref())
        .is_some_and(|c| c.page.is_none() && c.since.is_some_and(|since| since > at.get()))
}

/// Whether the create of `task` waits for a read to tell whether it went through: it has a pending row and no read of its
/// list has ended whole since. Always `false` for a row whose creates carry a key.
pub fn held(
    agenda: &Agenda,
    state: &ConnState,
    settings: &ConnSettings,
    slot: Slot,
    task: crate::agenda::model::TaskId,
) -> bool {
    if !keyless(settings, slot) {
        return false;
    }
    let Some(row) = agenda
        .pending_creates()
        .iter()
        .find(|p| p.slot == slot && p.epoch == settings.epoch && p.task == task)
    else {
        return false;
    };
    let Some(project) = agenda.task(task).map(|t| t.body.project) else {
        return false;
    };
    !read_after(state, project, row.at)
}

/// The key a create goes by (see the module description).
pub fn create_key(epoch: Epoch, subject: Subject) -> String {
    let (kind, number) = match subject {
        Subject::Task(id) => ('t', id.get()),
        Subject::Event(id) => ('e', id.get()),
        Subject::Project(id) => ('p', id.get()),
    };
    format!("n{:08x}{kind}{number}", epoch.get())
}

/// The kind of item and the number a create key of this epoch names; `None` for any other text.
pub fn parse_key(epoch: Epoch, key: &str) -> Option<(char, u32)> {
    let rest = key.strip_prefix('n')?;
    let (hex, rest) = rest.split_at_checked(8)?;
    if u32::from_str_radix(hex, 16).ok()? != epoch.get()
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut chars = rest.chars();
    let kind = chars.next().filter(|c| matches!(c, 't' | 'e' | 'p'))?;
    let digits = chars.as_str();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((kind, digits.parse().ok()?))
}

/// What a push is built from.
pub struct Plan<'a> {
    pub agenda: &'a Agenda,
    pub state: &'a ConnState,
    pub settings: &'a ConnSettings,
    pub slot: Slot,
    /// The clock, if it is set (a done task older than `P_CONN_DONE_PAST` is not sent).
    pub now: Option<UnixSecs>,
    /// The device's zone: the zone of a time the device holds without one.
    pub zone: &'a str,
    /// Keys the other side refused in this turn.
    pub skip: &'a [String],
}

fn waiting_of(plan: &Plan) -> Waiting {
    match plan.now {
        Some(now) => waiting_at(plan.agenda, plan.state, plan.settings, plan.slot, now),
        None => waiting(plan.agenda, plan.state, plan.settings, plan.slot),
    }
}

/// How many of the waiting changes are a reason to start a session: an item the other side refused earlier (it is on the
/// state's list) is retried when a session runs anyway, but does not start one by itself.
pub fn startable(
    agenda: &Agenda,
    state: &ConnState,
    settings: &ConnSettings,
    slot: Slot,
    now: Option<UnixSecs>,
) -> u32 {
    let plan = Plan {
        agenda,
        state,
        settings,
        slot,
        now,
        zone: "UTC",
        skip: &[],
    };
    let w = waiting_of(&plan);
    let refused = |s: &Subject| state.refused.iter().any(|r| r.item == name_of(*s));
    let n = w.lists.len()
        + w.deletes.len()
        + w.creates
            .iter()
            .filter(|s| !refused(s))
            .filter(|s| !matches!(s, Subject::Task(id) if held(agenda, state, settings, slot, *id)))
            .count()
        + w.updates.iter().filter(|s| !refused(s)).count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn name_of(subject: Subject) -> String {
    match subject {
        Subject::Task(id) => format!("t{}", id.get()),
        Subject::Event(id) => format!("e{}", id.get()),
        Subject::Project(id) => format!("p{}", id.get()),
    }
}

/// The next push of `plan.slot`: at most `K_CONN_BATCH` puts of what waits, in the plan's order; `None` when nothing (more)
/// can go.
pub fn build(plan: &Plan) -> Option<Built> {
    if !plan.state.belongs_to(plan.settings) {
        return None;
    }
    let w = waiting_of(plan);
    let epoch = plan.settings.epoch;
    let mut out = Built::default();
    let skipped = |key: &str| plan.skip.iter().any(|k| k == key);
    // the plan's order: lists first, then deletes, creates and updates (a renamed list among the updates goes first)
    for &project in &w.lists {
        let subject = Subject::Project(project);
        let key = create_key(epoch, subject);
        let Some(row) = plan.agenda.project(project) else {
            continue;
        };
        let title = plan.agenda.text(row.title).to_owned();
        if out.puts.len() < K_CONN_BATCH && !skipped(&key) {
            let note = Note {
                key: key.clone(),
                subject: Some(subject),
                name: name_of(subject),
                ds: row.changed,
                occ: String::new(),
                title: title.clone(),
            };
            out.pack(Put::MakeList { key, name: title }, note);
        }
    }
    for subject in &w.updates {
        let Subject::Project(project) = *subject else {
            continue;
        };
        let (Some(row), true) = (plan.agenda.project(project), out.puts.len() < K_CONN_BATCH)
        else {
            continue;
        };
        let Some(link) = row.link else { continue };
        let id = plan.agenda.text(link.id).to_owned();
        if skipped(&id) {
            continue;
        }
        let title = plan.agenda.text(row.title).to_owned();
        let note = Note {
            key: id.clone(),
            subject: Some(*subject),
            name: name_of(*subject),
            ds: row.changed,
            occ: String::new(),
            title: title.clone(),
        };
        out.pack(Put::RenameList { id, name: title }, note);
    }
    for gone in &w.deletes {
        if out.puts.len() >= K_CONN_BATCH {
            break;
        }
        let id = plan.agenda.text(gone.id).to_owned();
        let version = plan.agenda.text(gone.version);
        let occ = plan.agenda.text(gone.occ);
        if skipped(&id) {
            continue;
        }
        let note = Note {
            key: id.clone(),
            subject: None,
            name: id.clone(),
            ds: gone.at,
            occ: occ.to_owned(),
            title: String::new(),
        };
        let put = Put::Delete {
            id,
            version: some(version),
            occ: some(occ),
            href: some(plan.agenda.text(gone.href)),
        };
        out.pack(put, note);
    }
    for subject in &w.creates {
        if out.puts.len() >= K_CONN_BATCH {
            break;
        }
        let key = create_key(epoch, *subject);
        if skipped(&key) {
            continue;
        }
        let task = match subject {
            Subject::Task(id) if keyless(plan.settings, plan.slot) => Some(*id),
            _ => None,
        };
        if task.is_some_and(|id| held(plan.agenda, plan.state, plan.settings, plan.slot, id)) {
            continue;
        }
        let Some((fields, ds)) = fields_of(plan, *subject) else {
            continue;
        };
        if fields.text_len() > K_CONN_ITEM_MAX {
            out.refused.push((name_of(*subject), Reason::TooLong));
            continue;
        }
        let note = Note {
            key: key.clone(),
            subject: Some(*subject),
            name: name_of(*subject),
            ds,
            occ: String::new(),
            title: String::new(),
        };
        let before = out.puts.len();
        out.pack(Put::Create { key, fields }, note);
        if let (Some(id), true) = (task, out.puts.len() > before) {
            out.pending.push(Op::ConnPending {
                c: plan.slot.number(),
                e: epoch,
                task: id.get(),
            });
        }
    }
    for subject in &w.updates {
        if out.puts.len() >= K_CONN_BATCH {
            break;
        }
        let link = match subject {
            Subject::Task(id) => plan.agenda.task(*id).and_then(|t| t.link),
            Subject::Event(id) => plan.agenda.event(*id).and_then(|e| e.link),
            Subject::Project(_) => continue,
        };
        let Some(link) = link else { continue };
        let id = plan.agenda.text(link.id).to_owned();
        if skipped(&id) {
            continue;
        }
        let Some((fields, ds)) = fields_of(plan, *subject) else {
            continue;
        };
        if fields.text_len() > K_CONN_ITEM_MAX {
            out.refused.push((name_of(*subject), Reason::TooLong));
            continue;
        }
        let occ = plan.agenda.text(link.occ);
        let note = Note {
            key: id.clone(),
            subject: Some(*subject),
            name: name_of(*subject),
            ds,
            occ: occ.to_owned(),
            title: String::new(),
        };
        let put = Put::Update {
            id,
            version: some(plan.agenda.text(link.version)),
            occ: some(occ),
            href: some(plan.agenda.text(link.href)),
            fields,
        };
        out.pack(put, note);
    }
    (!out.is_empty()).then_some(out)
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

/// The fields of the item as the other side holds them, and its `changed` stamp.
fn fields_of(plan: &Plan, subject: Subject) -> Option<(RemoteFields, UnixSecs)> {
    let agenda = plan.agenda;
    match subject {
        Subject::Task(id) => {
            let task = agenda.task(id)?;
            let row = TaskRow::of(agenda, task);
            let list = list_for(plan.state, ProjectId::new(row.body.project_id)?)?;
            let tags = row
                .body
                .labels
                .iter()
                .filter_map(|id| agenda.tag(crate::agenda::model::TagId::new(*id)?))
                .map(|tag| agenda.text(tag.name).to_owned())
                .collect();
            let fields = RemoteFields {
                list: Some(list.id.clone()),
                title: row.body.title.clone(),
                notes: row.body.description.clone(),
                due: when(
                    &row.body.due_date,
                    &row.body.due_time,
                    &row.body.zone,
                    plan.zone,
                ),
                priority: Some(row.body.priority),
                tags,
                reminders: reminders(&row.body.reminders, plan.zone),
                done: row.done,
                done_at: row.done_at.map(UnixSecs::new),
                ..RemoteFields::default()
            };
            Some((fields, task.changed))
        }
        Subject::Event(id) => {
            let event = agenda.event(id)?;
            let row = EventRow::of(agenda, event);
            let start = when(&row.start_date, &row.start_time, &row.zone, plan.zone)?;
            let end = end_of(&start, &row.end);
            let fields = RemoteFields {
                title: row.title.clone(),
                notes: row.notes.clone(),
                place: row.place.clone(),
                start: Some(start),
                end,
                reminders: reminders(&row.reminders, plan.zone),
                ..RemoteFields::default()
            };
            Some((fields, event.changed))
        }
        Subject::Project(_) => None,
    }
}

/// A date with its time of day in the zone it was meant in (a whole day has none).
fn when(
    date: &Option<String>,
    time: &Option<String>,
    zone: &Option<String>,
    device: &str,
) -> Option<When> {
    let date = CivilDate::parse(date.as_deref()?)?;
    let time = match time {
        Some(text) => Some(Clock::parse(text)?),
        None => None,
    };
    Some(When {
        date,
        time,
        zone: time.map(|_| zone.clone().unwrap_or_else(|| device.to_owned())),
    })
}

/// The end as the other side states it: a whole-day end is the day after the last one, a timed end is in the start's zone;
/// no end for an event that is a point.
fn end_of(start: &When, end: &EndRow) -> Option<When> {
    match (end, start.time) {
        (EndRow::Point, _) => None,
        (EndRow::Until { date, .. }, None) => Some(When::day(CivilDate::parse(date)?.add_days(1)?)),
        (EndRow::Until { date, time }, Some(_)) => Some(When {
            date: CivilDate::parse(date)?,
            time: Some(Clock::parse(time.as_deref()?)?),
            zone: start.zone.clone(),
        }),
        (EndRow::Length(minutes), None) => Some(When::day(
            start
                .date
                .add_days(i64::from(*minutes / 1440))?
                .add_days(1)?,
        )),
        (EndRow::Length(minutes), Some(clock)) => {
            let zone = start.zone.clone()?;
            let rule = tzdb::lookup(&zone)?;
            let from = date::to_utc(start.date, Some(clock), &rule);
            let local = date::local_date_time(
                UnixSecs::new(from.get().checked_add(i64::from(*minutes) * 60)?),
                &rule,
            )?;
            Some(When {
                date: local.date,
                time: Some(local.clock),
                zone: Some(zone),
            })
        }
    }
}

/// The device's own reminders (the ones it wrote itself; the other side's go back as it holds them).
fn reminders(list: &[ReminderRow], device: &str) -> Vec<RemoteReminder> {
    list.iter()
        .filter(|r| !r.o)
        .filter_map(|r| match &r.spec {
            ReminderSpecRow::Before(m) => Some(RemoteReminder::Before(*m)),
            ReminderSpecRow::At(w) => {
                let date = CivilDate::parse(&w.date)?;
                let clock = Clock::parse(w.time.as_deref()?)?;
                let zone = if w.zone.is_empty() { device } else { &w.zone };
                let rule = tzdb::lookup(zone)?;
                Some(RemoteReminder::At(date::to_utc(date, Some(clock), &rule)))
            }
        })
        .collect()
}

/// What the answer to a push comes to on the device.
#[derive(Default)]
pub struct Settled {
    /// The records, in order: `link.set` for the items created and changed, `link.gone` for the deletes.
    pub ops: Vec<Op>,
    /// Lists the other side made or renamed: (list id, project, name) for `ConnState::list_synced`.
    pub lists: Vec<(String, ProjectId, String)>,
    /// Device names of the items now in sync (a refusal of an earlier try is over).
    pub fine: Vec<String>,
    /// Items the other side refused, by the device's name.
    pub refused: Vec<(String, Reason)>,
    /// Keys the other side refused: not sent again in this turn.
    pub skip: Vec<String>,
}

impl fmt::Debug for Settled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Settled({} records, {} lists, {} refused)",
            self.ops.len(),
            self.lists.len(),
            self.refused.len()
        )
    }
}

/// Turns the answer into records (a change counts as sent only now, and its stamp is the one it had when it was
/// built). `notes` are those of the push that was answered.
pub fn settle(slot: Slot, epoch: Epoch, notes: &[Note], answer: &Settle) -> Settled {
    let mut out = Settled::default();
    let note_of = |key: &str| notes.iter().find(|n| n.key == key);
    // two occurrences of one series share the key (the object's UID): the occurrence tells them apart
    let note_for = |pushed: &Pushed| {
        let occ = pushed.occ.as_deref().unwrap_or_default();
        notes
            .iter()
            .find(|n| n.key == pushed.key && n.occ == occ)
            .or_else(|| note_of(&pushed.key))
    };
    let mut rows = Vec::new();
    for pushed in &answer.confirmed {
        let (Some(note), Some(remote)) = (note_for(pushed), pushed.remote.as_ref()) else {
            continue;
        };
        let Some(subject) = note.subject else {
            continue;
        };
        let (subject_row, project) = match subject {
            Subject::Task(id) => (SubjectRow::Task(id.get()), None),
            Subject::Event(id) => (SubjectRow::Event(id.get()), None),
            Subject::Project(id) => (SubjectRow::Project(id.get()), Some(id)),
        };
        let occ = pushed
            .occ
            .clone()
            .or_else(|| remote.occ.clone())
            .unwrap_or_else(|| note.occ.clone());
        rows.push(LinkSetRow {
            subject: subject_row,
            id: remote.id.clone(),
            v: remote.version.clone(),
            ds: note.ds.get(),
            h: remote.href.clone().unwrap_or_default(),
            o: occ,
        });
        if let Some(project) = project {
            out.lists
                .push((remote.id.clone(), project, note.title.clone()));
        }
        out.fine.push(note.name.clone());
    }
    if !rows.is_empty() {
        out.ops.push(Op::LinkSet {
            c: slot.number(),
            e: epoch,
            rows,
        });
    }
    let deletes: Vec<Pushed> = answer
        .confirmed
        .iter()
        .filter(|p| p.remote.is_none())
        .cloned()
        .collect();
    out.ops.extend(super::apply::confirmed(slot, &deletes));
    for refusal in &answer.refused {
        out.skip.push(refusal.id.clone());
        if let Some(note) = note_of(&refusal.id).filter(|n| n.subject.is_some()) {
            out.refused.push((note.name.clone(), refusal.reason));
        }
    }
    out
}
