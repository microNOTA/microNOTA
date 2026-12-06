// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Edits, undo, drop, `YES` and a memo's delete as journal records.
//!
//! Every function is pure: it reads the agenda as it is, checks the request and returns the
//! [`Planned`] record, or says why not ([`Rejected`]). Nothing is stored here; the `app` validates the
//! record, appends it to the card and applies it only when the card has it, which is why
//! the rules of `agenda::question` and `agenda::change` that change the agenda at once are not called:
//! their results are built as rows ([`change::record_for`](super::change::record_for)).
//!
//! **A stamp rises strictly** (`max(now, old + 1)`): an edit, a done, an undo and a delete that
//! keeps items all stamp the item so, or an undo could not tell that the item changed since. A request
//! that carries the stamp it saw (`seen`) is refused with [`Rejected::ChangedSince`] when the item has
//! another now, never overwritten.
//!
//! Text of a memo or an edit is private: `Debug` of [`Edit`] and its forms prints ids only.
//!
//! `plan_edit(&Agenda, &Edit, &Env)` (the page's task and event forms, validated with `Invalid`
//! reasons; titles are trimmed; dates are the device's zone name; relative reminders are `Pending`
//! again when the due moment or start moved, and a fixed one on the old day moves with it), `plan_undo(.., anyway)`, `plan_drop(.., Why)`,
//! `plan_yes`, `plan_pick(.., n)` (the small hours' day question, `edit/pick.rs`), `plan_delete_memo(.., keep_items)`, `memo_items` and `orphans` (questions whose
//! subject is gone). `change::stamp_after` is `pub(crate)`; `journal::apply` calls
//! `reminder::item_moved` for a changed due or start, so the fold and the live rule agree.
//! `check_task_row` and `check_event_row` hold a connector's row to the same rules.

use std::fmt;

use super::arena::Id;
use super::change::{record_for, stamp_after, Change, Refused, UndoCheck};
use super::journal::{
    BodyRow, ChangeRow, EndRow, EventRow, FieldsRow, Op, OriginRow, Outcome, ReminderRow,
    ReminderSpecRow, ReminderStateRow, SourceRow, TaskRow, WhenRow,
};
use super::model::{
    Agenda, ChangeId, Error, Event, EventId, ItemRef, Pending, ProjectId, QuestionId, Source, Sym,
    TagId, Task, TaskId,
};
use super::question::{note, Why};
use super::reminder;
use super::series::{Cap, SeriesRule};

mod names;
mod pick;
mod series;
mod zone;

use crate::date::{CivilDate, Clock};
use crate::params::{K_NAME_MAX, K_TEXT_MAX, P_EXT_REF_MAX};
use crate::recording::RecordingId;
use crate::settings::Invalid;
use crate::time::UnixSecs;
pub use names::{plan_project, plan_tag, ProjectEdit, TagEdit};
pub(crate) use pick::pick_op;
pub use pick::plan_pick;
pub use zone::{plan_reread, plan_reread_undo, reread_count};

/// What a task form of the page holds; the bookkeeping (ids, stamps, source, a series) is
/// the agenda's. Dates are the page's `YYYY-MM-DD` and `HH:MM`, judged here.
#[derive(Clone, PartialEq, Eq)]
pub struct TaskForm {
    pub title: String,
    pub description: String,
    pub project: u32,
    pub tags: Vec<u32>,
    /// 0 to 5.
    pub priority: u8,
    pub due_date: Option<String>,
    pub due_time: Option<String>,
    pub reminders: Vec<ReminderRow>,
    pub done: bool,
}

/// What an event form of the page holds. A start without a date is an undated event.
#[derive(Clone, PartialEq, Eq)]
pub struct EventForm {
    pub title: String,
    pub start_date: Option<String>,
    pub start_time: Option<String>,
    pub end: EndRow,
    pub place: String,
    pub people: Vec<String>,
    pub notes: String,
    pub reminders: Vec<ReminderRow>,
}

impl fmt::Debug for TaskForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TaskForm")
    }
}

impl fmt::Debug for EventForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EventForm")
    }
}

/// An edit of the page. `seen` is the item's `changed` stamp the page showed.
#[derive(Clone, PartialEq, Eq)]
pub enum Edit {
    NewTask(TaskForm),
    Task {
        id: TaskId,
        seen: UnixSecs,
        form: TaskForm,
    },
    /// Done or reopened, also what the device's Tasks screen does.
    TaskDone {
        id: TaskId,
        seen: UnixSecs,
        done: bool,
    },
    TaskDelete {
        id: TaskId,
        seen: UnixSecs,
    },
    /// A series from the form (its due date is the first instance) and a rule with its end
    /// (`rule`'s end included). The caps are checked again here.
    NewSeries {
        form: TaskForm,
        series: SeriesRule,
    },
    /// The form and the rule with its end for every instance of task `id`'s series that is not
    /// done; `seen` is task `id`'s stamp.
    ChangeSeries {
        id: TaskId,
        seen: UnixSecs,
        form: TaskForm,
        series: SeriesRule,
    },
    NewEvent(EventForm),
    Event {
        id: EventId,
        seen: UnixSecs,
        form: EventForm,
    },
    EventDelete {
        id: EventId,
        seen: UnixSecs,
    },
    /// A project is made, renamed, archived, merged or deleted, or gets or loses an alias.
    Project(ProjectEdit),
    /// A tag is renamed, merged or deleted.
    Tag(TagEdit),
    /// A task or event form (`NewTask`, `Task`, `NewEvent`, `Event`) that also sets the external
    /// reference, `""` clearing it: what a pull's `create` with a `ref` and
    /// `set_ref` plan. Any other edit inside is `NotOffered`.
    Referenced {
        edit: Box<Edit>,
        reference: String,
    },
}

impl fmt::Debug for Edit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Edit::NewTask(_) => f.write_str("NewTask"),
            Edit::Task { id, .. } => write!(f, "Task({})", id.get()),
            Edit::TaskDone { id, done, .. } => write!(f, "TaskDone({}, {done})", id.get()),
            Edit::TaskDelete { id, .. } => write!(f, "TaskDelete({})", id.get()),
            Edit::NewSeries { .. } => f.write_str("NewSeries"),
            Edit::ChangeSeries { id, .. } => write!(f, "ChangeSeries({})", id.get()),
            Edit::NewEvent(_) => f.write_str("NewEvent"),
            Edit::Event { id, .. } => write!(f, "Event({})", id.get()),
            Edit::EventDelete { id, .. } => write!(f, "EventDelete({})", id.get()),
            Edit::Project(edit) => edit.fmt(f),
            Edit::Tag(edit) => edit.fmt(f),
            Edit::Referenced { edit, .. } => edit.fmt(f),
        }
    }
}

/// What a plan needs of the device.
#[derive(Debug, Clone, Copy)]
pub struct Env<'a> {
    /// `None` where the clock is not set: stamps step up from 0 and `done_at` stays empty.
    pub now: Option<UnixSecs>,
    /// The device's zone name, the zone every date of an edit is meant in.
    pub zone: &'a str,
}

/// A record to append, and what must follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub op: Op,
    /// The record's `at`: the stamp the items it touches take.
    pub at: UnixSecs,
    /// Memos whose open copy (`R0000123.ORG`) changes with the record.
    pub memos: Vec<RecordingId>,
    /// Recordings of the answers of the questions the record removes: the caller deletes them.
    pub answers: Vec<RecordingId>,
}

/// Why nothing was planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    /// A field the page may show again.
    Invalid(Invalid),
    /// The item, change or question is not there (any more).
    Gone,
    /// The item has another stamp than the request saw, or an undo meets an edited item.
    ChangedSince,
    /// The request asks for what already is: done on a done task, a second undo.
    Unchanged,
    /// `YES` is not offered for this question.
    NotOffered,
    /// The agenda cannot take it (full).
    Refused(Error),
    /// A series with more than `P_REPEAT_MAX` instances or ending later than `P_REPEAT_HORIZON_YEARS`
    /// after its first: the page refuses it with these numbers before it asks.
    Cap(Cap),
}

impl From<Invalid> for Rejected {
    fn from(reason: Invalid) -> Rejected {
        Rejected::Invalid(reason)
    }
}

type R<T> = Result<T, Rejected>;

/// Plans a page edit.
pub fn plan_edit(agenda: &Agenda, edit: &Edit, env: &Env) -> R<Planned> {
    match edit {
        Edit::NewTask(form) => new_task(agenda, form, env),
        Edit::Task { id, seen, form } => set_task(agenda, *id, *seen, form, env),
        Edit::TaskDone { id, seen, done } => task_done(agenda, *id, *seen, *done, env),
        Edit::TaskDelete { id, seen } => delete_task(agenda, *id, *seen, env),
        Edit::NewSeries { form, series } => series::new_series(agenda, form, series, env),
        Edit::ChangeSeries {
            id,
            seen,
            form,
            series,
        } => series::change_series(agenda, *id, *seen, form, series, env),
        Edit::NewEvent(form) => new_event(agenda, form, env),
        Edit::Event { id, seen, form } => set_event(agenda, *id, *seen, form, env),
        Edit::EventDelete { id, seen } => delete_event(agenda, *id, *seen, env),
        Edit::Project(edit) => plan_project(agenda, edit, env),
        Edit::Tag(edit) => plan_tag(agenda, edit, env),
        Edit::Referenced { edit, reference } => referenced(agenda, edit, reference, env),
    }
}

/// The inner edit with its row's `remote_id` set; the reference is judged by `P_EXT_REF_MAX` bytes.
fn referenced(agenda: &Agenda, edit: &Edit, reference: &str, env: &Env) -> R<Planned> {
    if reference.len() > P_EXT_REF_MAX {
        let (chars, max) = (reference.len(), P_EXT_REF_MAX);
        return Err(Invalid::TextLong { chars, max }.into());
    }
    if !matches!(
        edit,
        Edit::NewTask(_) | Edit::Task { .. } | Edit::NewEvent(_) | Edit::Event { .. }
    ) {
        return Err(Rejected::NotOffered);
    }
    let mut planned = plan_edit(agenda, edit, env)?;
    match &mut planned.op {
        Op::TaskSet { task } => task.remote_id = reference.to_owned(),
        Op::EventSet { event } => event.remote_id = reference.to_owned(),
        _ => {}
    }
    Ok(planned)
}

fn secs(at: UnixSecs) -> i64 {
    at.get()
}

fn first_stamp(env: &Env) -> UnixSecs {
    env.now.unwrap_or(UnixSecs::new(0))
}

fn source_memo(source: Source) -> Vec<RecordingId> {
    match source {
        Source::Memo(memo) => vec![memo],
        Source::Page | Source::Deleted => Vec::new(),
    }
}

// --- validation -----------------------------------------------------------------------------

fn text_ok(text: &str, max: usize) -> R<()> {
    let chars = text.chars().count();
    if chars > max {
        return Err(Invalid::TextLong { chars, max }.into());
    }
    Ok(())
}

fn title_ok(title: &str) -> R<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Invalid::TitleEmpty.into());
    }
    text_ok(title, K_TEXT_MAX)?;
    Ok(title.to_owned())
}

fn date_ok(text: &str) -> R<CivilDate> {
    CivilDate::parse(text).ok_or_else(|| Invalid::DateInvalid.into())
}

fn clock_ok(text: &str) -> R<Clock> {
    Clock::parse(text).ok_or_else(|| Invalid::TimeInvalid.into())
}

/// A date and the time of day with it: no time without a date.
fn moment_ok(date: &Option<String>, time: &Option<String>) -> R<()> {
    match (date, time) {
        (Some(date), time) => {
            date_ok(date)?;
            time.as_deref().map(clock_ok).transpose()?;
            Ok(())
        }
        (None, Some(_)) => Err(Invalid::TimeWithoutDate.into()),
        (None, None) => Ok(()),
    }
}

fn reminders_ok(reminders: &[ReminderRow]) -> R<()> {
    for reminder in reminders {
        if let ReminderSpecRow::At(when) = &reminder.spec {
            date_ok(&when.date)?;
            when.time
                .as_deref()
                .map_or(Err(Invalid::TimeInvalid), |t| {
                    clock_ok(t).map(drop).map_err(|_| Invalid::TimeInvalid)
                })?;
        }
    }
    Ok(())
}

fn task_form_ok(agenda: &Agenda, form: &TaskForm) -> R<String> {
    let title = title_ok(&form.title)?;
    text_ok(&form.description, K_TEXT_MAX)?;
    if form.priority > 5 {
        return Err(Invalid::PriorityRange.into());
    }
    moment_ok(&form.due_date, &form.due_time)?;
    reminders_ok(&form.reminders)?;
    let project = ProjectId::new(form.project).ok_or(Invalid::UnknownProject)?;
    if agenda.project(project).is_none() {
        return Err(Invalid::UnknownProject.into());
    }
    for tag in &form.tags {
        let known = TagId::new(*tag).and_then(|id| agenda.tag(id));
        if known.is_none() {
            return Err(Invalid::UnknownTag.into());
        }
    }
    Ok(title)
}

fn event_form_ok(form: &EventForm) -> R<String> {
    let title = title_ok(&form.title)?;
    text_ok(&form.place, K_TEXT_MAX)?;
    text_ok(&form.notes, K_TEXT_MAX)?;
    for person in &form.people {
        text_ok(person, K_NAME_MAX)?;
    }
    moment_ok(&form.start_date, &form.start_time)?;
    reminders_ok(&form.reminders)?;
    end_ok(form)?;
    Ok(title)
}

/// An end needs a start, and an `Until` is not before it.
fn end_ok(form: &EventForm) -> R<()> {
    let start = match &form.start_date {
        Some(date) => Some((
            date_ok(date)?,
            form.start_time.as_deref().map(clock_ok).transpose()?,
        )),
        None => None,
    };
    match (&form.end, start) {
        (EndRow::Point, _) => Ok(()),
        (_, None) => Err(Invalid::EndInvalid.into()),
        (EndRow::Length(minutes), Some(_)) => {
            if *minutes == 0 {
                return Err(Invalid::EndInvalid.into());
            }
            Ok(())
        }
        (EndRow::Until { date, time }, Some((from, clock))) => {
            let until = date_ok(date)?;
            let at = time.as_deref().map(clock_ok).transpose()?;
            let key = |date: CivilDate, clock: Option<Clock>| {
                (date.days(), clock.map_or(0, Clock::secs_of_day))
            };
            if key(until, at) <= key(from, clock) {
                return Err(Invalid::EndInvalid.into());
            }
            Ok(())
        }
    }
}

/// A task row a connector made, checked as the page's form is: the title is trimmed, and the
/// project and tags must be there. The reason is why the item is *not synced*.
pub fn check_task_row(agenda: &Agenda, row: &mut TaskRow) -> R<()> {
    let form = TaskForm {
        title: row.body.title.clone(),
        description: row.body.description.clone(),
        project: row.body.project_id,
        tags: row.body.labels.clone(),
        priority: row.body.priority,
        due_date: row.body.due_date.clone(),
        due_time: row.body.due_time.clone(),
        reminders: row.body.reminders.clone(),
        done: row.done,
    };
    row.body.title = task_form_ok(agenda, &form)?;
    Ok(())
}

/// An event row a connector made, checked as the page's form is; the title is trimmed.
pub fn check_event_row(row: &mut EventRow) -> R<()> {
    let form = EventForm {
        title: row.title.clone(),
        start_date: row.start_date.clone(),
        start_time: row.start_time.clone(),
        end: row.end.clone(),
        place: row.place.clone(),
        people: row.people.clone(),
        notes: row.notes.clone(),
        reminders: row.reminders.clone(),
    };
    row.title = event_form_ok(&form)?;
    Ok(())
}

// --- the rows an edit makes -----------------------------------------------------------------

/// The day an item goes from and to, when it had one and has one.
fn day_move(old: Option<&String>, new: Option<&String>) -> Option<(CivilDate, CivilDate)> {
    Some((CivilDate::parse(old?)?, CivilDate::parse(new?)?))
}

/// The row of an `At` reminder on the old day after the item moved to the new one, and whether its
/// new moment is ahead. `None` for any other reminder.
fn followed_row(
    spec: &ReminderSpecRow,
    days: (CivilDate, CivilDate),
    now: Option<UnixSecs>,
) -> Option<(ReminderSpecRow, bool)> {
    let ReminderSpecRow::At(when) = spec else {
        return None;
    };
    let date = reminder::followed(CivilDate::parse(&when.date)?, days.0, days.1)?;
    let ahead = when
        .time
        .as_deref()
        .and_then(Clock::parse)
        .is_none_or(|clock| reminder::ahead(date, clock, &when.zone, now));
    let row = WhenRow {
        date: date.to_string(),
        ..when.clone()
    };
    Some((ReminderSpecRow::At(row), ahead))
}

/// The reminders of a form: one whose spec stands where it stood keeps its state; relative ones are
/// pending again when the item's moment moved; a fixed one on the old
/// day goes with the item, pending again when its new moment is ahead. `days` is the
/// move of the item's day, `None` for a new item or no change of day.
fn reminders_of(
    form: &[ReminderRow],
    old: &[ReminderRow],
    moved: bool,
    days: Option<(CivilDate, CivilDate)>,
    now: Option<UnixSecs>,
) -> Vec<ReminderRow> {
    form.iter()
        .enumerate()
        .map(|(i, row)| {
            let kept = old.get(i).filter(|o| o.spec == row.spec);
            let relative = matches!(row.spec, ReminderSpecRow::Before(_));
            let follow = kept.and(days).and_then(|d| followed_row(&row.spec, d, now));
            let (spec, state) = match (kept, follow) {
                (Some(_), Some((spec, true))) => (spec, ReminderStateRow::Pending),
                (Some(o), Some((spec, false))) => (spec, o.state),
                (Some(_), None) if relative && moved => {
                    (row.spec.clone(), ReminderStateRow::Pending)
                }
                (Some(o), None) => (row.spec.clone(), o.state),
                (None, _) => (row.spec.clone(), ReminderStateRow::Pending),
            };
            ReminderRow {
                spec,
                state,
                o: kept.is_some_and(|o| o.o),
            }
        })
        .collect()
}

fn task_body(
    agenda: &Agenda,
    form: &TaskForm,
    title: String,
    old: Option<&Task>,
    env: &Env,
) -> BodyRow {
    let before = old.map(|t| BodyRow::of(agenda, &t.body));
    let due_date = form.due_date.clone();
    let due_time = form.due_time.clone();
    let zone = due_date.as_ref().map(|_| env.zone.to_owned());
    let old_moment = before.as_ref().map(|b| (&b.due_date, &b.due_time, &b.zone));
    let moved = old_moment != Some((&due_date, &due_time, &zone));
    let days = before
        .as_ref()
        .and_then(|b| day_move(b.due_date.as_ref(), due_date.as_ref()));
    let reminders = reminders_of(
        &form.reminders,
        before.as_ref().map_or(&[], |b| &b.reminders),
        moved && old.is_some(),
        days,
        env.now,
    );
    let (date_phrase, date_origin) = match (&before, moved) {
        (Some(b), false) => (b.date_phrase.clone(), b.date_origin),
        _ => (String::new(), OriginRow::Explicit),
    };
    BodyRow {
        title,
        description: form.description.clone(),
        project_id: form.project,
        labels: form.tags.clone(),
        priority: form.priority,
        due_date,
        due_time,
        zone,
        date_phrase,
        date_origin,
        reminders,
    }
}

fn new_task(agenda: &Agenda, form: &TaskForm, env: &Env) -> R<Planned> {
    let title = task_form_ok(agenda, form)?;
    let at = first_stamp(env);
    let row = TaskRow {
        id: agenda.next_ids().task,
        body: task_body(agenda, form, title, None, env),
        done: form.done,
        done_at: if form.done { env.now.map(secs) } else { None },
        series: None,
        source: SourceRow::Page,
        created: secs(at),
        changed: secs(at),
        remote_id: String::new(),
        link: None,
    };
    Ok(planned(Op::TaskSet { task: row }, at, Vec::new()))
}

fn planned(op: Op, at: UnixSecs, memos: Vec<RecordingId>) -> Planned {
    Planned {
        op,
        at,
        memos,
        answers: Vec::new(),
    }
}

fn task_seen(agenda: &Agenda, id: TaskId, seen: UnixSecs) -> R<&Task> {
    let task = agenda.task(id).ok_or(Rejected::Gone)?;
    if task.changed != seen {
        return Err(Rejected::ChangedSince);
    }
    Ok(task)
}

fn set_task(agenda: &Agenda, id: TaskId, seen: UnixSecs, form: &TaskForm, env: &Env) -> R<Planned> {
    let task = task_seen(agenda, id, seen)?;
    let title = task_form_ok(agenda, form)?;
    let at = stamp_after(task.changed, env.now);
    let mut row = TaskRow::of(agenda, task);
    row.body = task_body(agenda, form, title, Some(task), env);
    if form.done != task.done {
        row.done = form.done;
        row.done_at = if form.done { env.now.map(secs) } else { None };
    }
    row.changed = secs(at);
    Ok(planned(
        Op::TaskSet { task: row },
        at,
        source_memo(task.source),
    ))
}

fn task_done(agenda: &Agenda, id: TaskId, seen: UnixSecs, done: bool, env: &Env) -> R<Planned> {
    let task = task_seen(agenda, id, seen)?;
    if task.done == done {
        return Err(Rejected::Unchanged);
    }
    let at = stamp_after(task.changed, env.now);
    let op = Op::TaskDone {
        id: id.get(),
        done,
        done_at: if done { env.now.map(secs) } else { None },
    };
    Ok(planned(op, at, source_memo(task.source)))
}

fn delete_task(agenda: &Agenda, id: TaskId, seen: UnixSecs, env: &Env) -> R<Planned> {
    let task = task_seen(agenda, id, seen)?;
    let at = stamp_after(task.changed, env.now);
    Ok(planned(
        Op::TaskDelete { id: id.get() },
        at,
        source_memo(task.source),
    ))
}

fn event_body(
    agenda: &Agenda,
    form: &EventForm,
    title: String,
    old: Option<&Event>,
    env: &Env,
) -> EventRow {
    let before = old.map(|e| EventRow::of(agenda, e));
    let zone = form.start_date.as_ref().map(|_| env.zone.to_owned());
    let old_moment = before
        .as_ref()
        .map(|b| (&b.start_date, &b.start_time, &b.zone, &b.end));
    let moved = old_moment != Some((&form.start_date, &form.start_time, &zone, &form.end));
    let days = before
        .as_ref()
        .and_then(|b| day_move(b.start_date.as_ref(), form.start_date.as_ref()));
    let reminders = reminders_of(
        &form.reminders,
        before.as_ref().map_or(&[], |b| &b.reminders),
        moved && old.is_some(),
        days,
        env.now,
    );
    let (date_phrase, date_origin) = match (&before, moved) {
        (Some(b), false) => (b.date_phrase.clone(), b.date_origin),
        _ => (String::new(), OriginRow::Explicit),
    };
    EventRow {
        id: old.map_or(agenda.next_ids().event, |e| e.id.get()),
        title,
        start_date: form.start_date.clone(),
        start_time: form.start_time.clone(),
        zone,
        end: form.end.clone(),
        place: form.place.clone(),
        people: form.people.clone(),
        notes: form.notes.clone(),
        reminders,
        date_phrase,
        date_origin,
        source: SourceRow::Page,
        created: 0,
        changed: 0,
        remote_id: String::new(),
        link: None,
    }
}

fn new_event(agenda: &Agenda, form: &EventForm, env: &Env) -> R<Planned> {
    let title = event_form_ok(form)?;
    let at = first_stamp(env);
    let mut row = event_body(agenda, form, title, None, env);
    (row.created, row.changed) = (secs(at), secs(at));
    Ok(planned(Op::EventSet { event: row }, at, Vec::new()))
}

fn event_seen(agenda: &Agenda, id: EventId, seen: UnixSecs) -> R<&Event> {
    let event = agenda.event(id).ok_or(Rejected::Gone)?;
    if event.changed != seen {
        return Err(Rejected::ChangedSince);
    }
    Ok(event)
}

fn set_event(
    agenda: &Agenda,
    id: EventId,
    seen: UnixSecs,
    form: &EventForm,
    env: &Env,
) -> R<Planned> {
    let event = event_seen(agenda, id, seen)?;
    let title = event_form_ok(form)?;
    let at = stamp_after(event.changed, env.now);
    let mut row = event_body(agenda, form, title, Some(event), env);
    let kept = EventRow::of(agenda, event);
    (row.source, row.created, row.remote_id) = (kept.source, kept.created, kept.remote_id);
    row.link = kept.link;
    row.changed = secs(at);
    Ok(planned(
        Op::EventSet { event: row },
        at,
        source_memo(event.source),
    ))
}

fn delete_event(agenda: &Agenda, id: EventId, seen: UnixSecs, env: &Env) -> R<Planned> {
    let event = event_seen(agenda, id, seen)?;
    let at = stamp_after(event.changed, env.now);
    Ok(planned(
        Op::EventDelete { id: id.get() },
        at,
        source_memo(event.source),
    ))
}

// --- undo -----------------------------------------------------------------------------------

/// Undo of a change. An item edited since asks first: `anyway` is the user's answer to
/// `Changed since. Undo anyway?`; an undo of a deleted item is not offered (`Gone`).
pub fn plan_undo(agenda: &Agenda, change: ChangeId, anyway: bool, env: &Env) -> R<Planned> {
    let record = agenda.change(change).ok_or(Rejected::Gone)?;
    if record.undone {
        return Err(Rejected::Unchanged);
    }
    let old = match super::change::undo_check(agenda, record) {
        UndoCheck::Gone => return Err(Rejected::Gone),
        UndoCheck::ChangedSince if !anyway => return Err(Rejected::ChangedSince),
        UndoCheck::Clean | UndoCheck::ChangedSince => agenda
            .legs(record)
            .filter_map(|leg| item_changed(agenda, leg.item))
            .max(),
    };
    let at = stamp_after(old.unwrap_or(UnixSecs::new(0)), env.now);
    Ok(planned(
        Op::ChangeUndo { id: change.get() },
        at,
        vec![record.memo],
    ))
}

fn item_changed(agenda: &Agenda, item: ItemRef) -> Option<UnixSecs> {
    match item {
        ItemRef::Task(id) => agenda.task(id).map(|t| t.changed),
        ItemRef::Event(id) => agenda.event(id).map(|e| e.changed),
    }
}

// --- questions ------------------------------------------------------------------------------

/// Drops a question: the pending change is discarded, the memo notes why, the answer
/// recording goes with it.
pub fn plan_drop(agenda: &Agenda, id: QuestionId, why: Why, env: &Env) -> R<Planned> {
    let question = agenda.question(id).ok_or(Rejected::Gone)?;
    let op = Op::QuestionDrop {
        id: id.get(),
        note: note(agenda, question, why),
    };
    Ok(Planned {
        op,
        at: first_stamp(env),
        memos: vec![question.memo],
        answers: question.answer.into_iter().collect(),
    })
}

/// `YES` on a change question with exactly one candidate: the change is applied to the
/// item as it is now, without an answer recording. A change that no longer applies closes
/// the question with a note, as `question::yes` does.
pub fn plan_yes(agenda: &Agenda, id: QuestionId, env: &Env) -> R<Planned> {
    let question = agenda.question(id).ok_or(Rejected::Gone)?;
    let (
        Pending::Change {
            kind,
            phrase,
            new_date,
            new_clock,
            ..
        },
        [item],
    ) = (question.pending, agenda.items(question.candidates))
    else {
        return Err(Rejected::NotOffered);
    };
    let change = Change {
        kind,
        item: *item,
        memo: question.memo,
        phrase,
        new_date,
        new_clock,
        zone: Sym(0),
    };
    let change_id = ChangeId::from_raw(agenda.next_ids().change);
    let (outcome, at) = match record_for(agenda, &change, change_id, env.now) {
        Ok(record) => {
            let mut row = ChangeRow::of(agenda, &record);
            in_zone(&mut row.after, env.zone);
            let at = record.stamp;
            (
                Outcome {
                    changes: vec![row],
                    ..Outcome::default()
                },
                at,
            )
        }
        Err(Refused::Agenda(error)) => return Err(Rejected::Refused(error)),
        Err(refused) => {
            let why = match refused {
                Refused::NotFound => Why::ItemDeleted,
                Refused::NoChange => Why::AlreadyAsked,
                _ => Why::CannotApply,
            };
            (
                Outcome {
                    notes: vec![note(agenda, question, why)],
                    ..Outcome::default()
                },
                first_stamp(env),
            )
        }
    };
    Ok(Planned {
        op: Op::QuestionYes {
            id: id.get(),
            outcome,
        },
        at,
        memos: vec![question.memo],
        answers: question.answer.into_iter().collect(),
    })
}

/// The moment a change sets is meant in the device's zone: `record_for` carries a placeholder.
pub(crate) fn in_zone(fields: &mut FieldsRow, zone: &str) {
    match fields {
        FieldsRow::Due(Some(when))
        | FieldsRow::Span {
            start: Some(when), ..
        } => {
            when.zone = zone.to_owned();
        }
        _ => {}
    }
}

/// The questions whose subject is gone: a reminder question about an item that no longer exists, a
/// change question none of whose candidates exists. A question that keeps one candidate
/// stays; `YES` and the answer round meet the missing ones as not found.
pub fn orphans(agenda: &Agenda) -> Vec<QuestionId> {
    let exists = |item: &ItemRef| item_changed(agenda, *item).is_some();
    agenda
        .questions()
        .filter(|q| {
            let listed = agenda.items(q.candidates);
            let about = matches!(q.pending, Pending::Reminder { item, .. } if !exists(&item));
            about || (!listed.is_empty() && !listed.iter().any(exists))
        })
        .map(|q| q.id)
        .collect()
}

// --- a memo's delete ------------------------------------------------------------------------

/// What a memo made that is still there: the count the second dialog names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoItems {
    pub tasks: u16,
    pub events: u16,
}

impl MemoItems {
    pub fn is_empty(self) -> bool {
        self.tasks == 0 && self.events == 0
    }
}

/// The tasks and events whose source is `memo`.
pub fn memo_items(agenda: &Agenda, memo: RecordingId) -> MemoItems {
    let made = Source::Memo(memo);
    let count = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    MemoItems {
        tasks: count(agenda.tasks().filter(|t| t.source == made).count()),
        events: count(agenda.events().filter(|e| e.source == made).count()),
    }
}

/// Deletes the memo's result with its questions and change records; its tasks and events go too, or
/// stay as `source deleted` when `keep_items`. `Gone` when the agenda holds no result for
/// the memo: the caller deletes the recording alone.
pub fn plan_delete_memo(
    agenda: &Agenda,
    memo: RecordingId,
    keep_items: bool,
    env: &Env,
) -> R<Planned> {
    agenda.memo(memo).ok_or(Rejected::Gone)?;
    let made = Source::Memo(memo);
    let stamps = agenda
        .tasks()
        .filter(|t| t.source == made)
        .map(|t| t.changed)
        .chain(
            agenda
                .events()
                .filter(|e| e.source == made)
                .map(|e| e.changed),
        );
    let newest = stamps.max().unwrap_or(UnixSecs::new(0));
    let at = if keep_items {
        stamp_after(newest, env.now)
    } else {
        first_stamp(env)
    };
    let answers = agenda
        .questions()
        .filter(|q| q.memo == memo)
        .filter_map(|q| q.answer)
        .collect();
    Ok(Planned {
        op: Op::MemoDelete {
            memo: memo.number(),
            keep_items,
        },
        at,
        memos: Vec::new(),
        answers,
    })
}
