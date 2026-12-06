// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A checked command planned as a page edit.
//!
//! [`plan`] turns a [`Valid`] command into the agenda's [`Edit`], so the checks, the stamps and the journal ops
//! are the agenda's own (`agenda::edit::plan_edit` is run once here to judge it, and again by the edit queue
//! when it is applied). It says in [`Outcome`] why there is no edit:
//!
//! * [`Outcome::Stale`]: the command's `seen` is older than the item's `changed`; the
//!   caller queues the item's `snapshot` event (the information is the [`ItemRef`] it carries);
//! * [`Outcome::Unchanged`]: the command would leave the item as it is, or a `create`
//!   names a `ref` that an item of its kind already carries (a re-sent create makes no second one);
//! * [`Outcome::Refused`]: the target is not found (`resolve`), or the agenda refuses the edit.
//!
//! **A command reaches tasks and events only**: [`CommandOp`] and [`ItemKind`] are closed
//! enums, `plan` builds nothing but task and event [`Edit`]s, and the test `no_op_or_kind_names_more_than_a_task_or_an_event`
//! matches both exhaustively. A project or tag a command names is looked up by name and never made.
//! A series instance is changed alone, as the page's single-task save does; no command can move it
//! into another series. `Debug` prints no word of the user.
//!
//! `plan(&Agenda, &Valid, &Env) -> Result<Edit, Outcome>` with `Outcome::{Unchanged, Stale(ItemRef),
//! Refused(class)}` and `result(cmd)`: a checked command as the agenda's page edit; `Edit::Referenced` carries the
//! external reference.

use super::{resolve, Valid};
use crate::agenda::edit::{plan_edit, Edit, Env, EventForm, Rejected, TaskForm};
use crate::agenda::journal::{
    EndRow, EventRow, Op, ReminderRow, ReminderSpecRow, ReminderStateRow, TaskRow, WhenRow,
};
use crate::agenda::model::{Agenda, Error, EventId, ItemRef as Found, ProjectId, TaskId};
use crate::normalise;
use crate::outlet::undo;
use crate::outlet::wire::{
    CommandFields, CommandOp, CommandOutcome, CommandResult, End, ItemKind, ItemRef, Local,
    NewReminder, Patch, RefusalClass,
};
use crate::settings::Invalid;
use crate::time::UnixSecs;

/// Why a command has no edit to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The item already shows what the command asks.
    Unchanged,
    /// The item changed on the device after n8n saw it; the item's `snapshot` goes into the outbox.
    Stale(ItemRef),
    Refused(RefusalClass),
}

impl Outcome {
    /// The words of the `command.result` line.
    pub fn result(self, cmd: String) -> CommandResult {
        let (outcome, class) = match self {
            Outcome::Unchanged => (CommandOutcome::Unchanged, None),
            Outcome::Stale(_) => (CommandOutcome::Stale, None),
            Outcome::Refused(class) => (CommandOutcome::Refused, Some(class)),
        };
        CommandResult {
            cmd,
            outcome,
            class,
        }
    }
}

type R<T> = Result<T, Outcome>;

const fn refused(class: RefusalClass) -> Outcome {
    Outcome::Refused(class)
}

/// Plans one command that passed `check`. `env` is the device's clock and zone, as the edit queue's.
pub fn plan(agenda: &Agenda, command: &Valid, env: &Env) -> Result<Edit, Outcome> {
    let Some(aim) = &command.aim else {
        return match command.op {
            CommandOp::Create => create(agenda, command, env),
            _ => Err(refused(RefusalClass::Malformed)),
        };
    };
    let found = resolve(agenda, command.item, aim).map_err(refused)?;
    if command
        .seen
        .is_some_and(|seen| seen < changed(agenda, found))
    {
        return Err(Outcome::Stale(wire_ref(found)));
    }
    let edit = on_item(agenda, command, found, env.zone)?;
    let planned = plan_edit(agenda, &edit, env).map_err(rejected(found))?;
    if leaves_as_is(agenda, found, &planned.op) {
        return Err(Outcome::Unchanged);
    }
    Ok(edit)
}

/// The agenda's answer to the edit [`plan`] made, when the edit queue plans it again to apply it:
/// the same words as `plan`'s own. Nothing changed between the two calls, so this is the net under
/// a rule that `plan` and the queue disagree on, never the usual path.
pub fn applied_refusal(agenda: &Agenda, command: &Valid, why: Rejected) -> Outcome {
    let found = command
        .aim
        .as_ref()
        .and_then(|aim| resolve(agenda, command.item, aim).ok());
    match (found, why) {
        (Some(item), why) => rejected(item)(why),
        (None, Rejected::Unchanged) => Outcome::Unchanged,
        (None, Rejected::Gone) => refused(RefusalClass::Unknown),
        (None, Rejected::Refused(Error::Full(_)) | Rejected::Cap(_)) => {
            refused(RefusalClass::Limit)
        }
        (None, _) => refused(RefusalClass::Invalid),
    }
}

// --- the item ----------------------------------------------------------------------------------

fn changed(agenda: &Agenda, item: Found) -> UnixSecs {
    match item {
        Found::Task(id) => agenda.task(id).map(|t| t.changed),
        Found::Event(id) => agenda.event(id).map(|e| e.changed),
    }
    .unwrap_or(UnixSecs::new(0))
}

fn wire_ref(item: Found) -> ItemRef {
    match item {
        Found::Task(id) => ItemRef {
            kind: ItemKind::Task,
            id: id.get(),
        },
        Found::Event(id) => ItemRef {
            kind: ItemKind::Event,
            id: id.get(),
        },
    }
}

/// The agenda's answer as a command's: a full agenda is a limit, a gone item is unknown, a stamp that
/// moved between the check and the plan is stale.
fn rejected(item: Found) -> impl Fn(Rejected) -> Outcome {
    move |why| match why {
        Rejected::Unchanged => Outcome::Unchanged,
        Rejected::Gone => refused(RefusalClass::Unknown),
        Rejected::ChangedSince => Outcome::Stale(wire_ref(item)),
        Rejected::Refused(Error::Full(_)) | Rejected::Cap(_) => refused(RefusalClass::Limit),
        Rejected::Invalid(Invalid::TextLong { .. }) => refused(RefusalClass::Limit),
        Rejected::Invalid(_) | Rejected::NotOffered | Rejected::Refused(_) => {
            refused(RefusalClass::Invalid)
        }
    }
}

/// Whether the record would write the item as it already is (stamp aside).
fn leaves_as_is(agenda: &Agenda, item: Found, op: &Op) -> bool {
    match (item, op) {
        (Found::Task(id), Op::TaskSet { task }) => agenda.task(id).is_some_and(|held| {
            let mut now = TaskRow::of(agenda, held);
            now.changed = task.changed;
            now == *task
        }),
        (Found::Event(id), Op::EventSet { event }) => agenda.event(id).is_some_and(|held| {
            let mut now = EventRow::of(agenda, held);
            now.changed = event.changed;
            now == *event
        }),
        _ => false,
    }
}

// --- the edits ---------------------------------------------------------------------------------

fn on_item(agenda: &Agenda, c: &Valid, item: Found, zone: &str) -> R<Edit> {
    use CommandOp as Cmd;
    let seen = changed(agenda, item);
    let edit = match (c.op, item) {
        (Cmd::Done | Cmd::Reopen, Found::Task(id)) => Edit::TaskDone {
            id,
            seen,
            done: c.op == Cmd::Done,
        },
        (Cmd::Delete, Found::Task(id)) => Edit::TaskDelete { id, seen },
        (Cmd::Delete, Found::Event(id)) => Edit::EventDelete { id, seen },
        (Cmd::Change, Found::Task(id)) => {
            let mut form = task_form(agenda, id)?;
            lay_task(agenda, &mut form, fields(c)?, zone)?;
            Edit::Task { id, seen, form }
        }
        (Cmd::Change, Found::Event(id)) => {
            let mut form = event_form(agenda, id)?;
            lay_event(&mut form, fields(c)?, zone);
            Edit::Event { id, seen, form }
        }
        (Cmd::SetRef, Found::Task(id)) => Edit::Referenced {
            edit: Box::new(Edit::Task {
                id,
                seen,
                form: task_form(agenda, id)?,
            }),
            reference: reference(c),
        },
        (Cmd::SetRef, Found::Event(id)) => Edit::Referenced {
            edit: Box::new(Edit::Event {
                id,
                seen,
                form: event_form(agenda, id)?,
            }),
            reference: reference(c),
        },
        // `check` refuses these shapes; a `create` has no item and a done or reopen no event.
        (Cmd::Create | Cmd::Done | Cmd::Reopen, _) => return Err(refused(RefusalClass::Malformed)),
    };
    Ok(edit)
}

fn fields(c: &Valid) -> R<&CommandFields> {
    c.fields.as_ref().ok_or(refused(RefusalClass::Malformed))
}

fn reference(c: &Valid) -> String {
    c.reference.clone().unwrap_or_default()
}

fn create(agenda: &Agenda, c: &Valid, env: &Env) -> R<Edit> {
    let reference = c.reference.as_deref().filter(|r| !r.is_empty());
    if reference.is_some_and(|r| carries(agenda, c.item, r)) {
        return Err(Outcome::Unchanged);
    }
    let fields = fields(c)?;
    let edit = match c.item {
        ItemKind::Task => {
            let mut form = new_task_form();
            lay_task(agenda, &mut form, fields, env.zone)?;
            Edit::NewTask(form)
        }
        ItemKind::Event => {
            let mut form = new_event_form();
            lay_event(&mut form, fields, env.zone);
            Edit::NewEvent(form)
        }
    };
    let edit = match reference {
        Some(reference) => Edit::Referenced {
            edit: Box::new(edit),
            reference: reference.to_owned(),
        },
        None => edit,
    };
    plan_edit(agenda, &edit, env).map_err(rejected_new)?;
    Ok(edit)
}

/// A new item has no stamp to be stale against.
fn rejected_new(why: Rejected) -> Outcome {
    match why {
        Rejected::Unchanged => Outcome::Unchanged,
        Rejected::Refused(Error::Full(_)) | Rejected::Cap(_) => refused(RefusalClass::Limit),
        Rejected::Invalid(Invalid::TextLong { .. }) => refused(RefusalClass::Limit),
        _ => refused(RefusalClass::Invalid),
    }
}

/// Whether an item of that kind carries the reference.
fn carries(agenda: &Agenda, kind: ItemKind, reference: &str) -> bool {
    match kind {
        ItemKind::Task => agenda
            .tasks()
            .any(|t| agenda.text(t.remote_id) == reference),
        ItemKind::Event => agenda
            .events()
            .any(|e| agenda.text(e.remote_id) == reference),
    }
}

// --- the forms ---------------------------------------------------------------------------------

fn new_task_form() -> TaskForm {
    TaskForm {
        title: String::new(),
        description: String::new(),
        project: ProjectId::INBOX.get(),
        tags: Vec::new(),
        priority: 0,
        due_date: None,
        due_time: None,
        reminders: Vec::new(),
        done: false,
    }
}

fn new_event_form() -> EventForm {
    EventForm {
        title: String::new(),
        start_date: None,
        start_time: None,
        end: EndRow::Point,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    }
}

/// The task as the page's form shows it.
fn task_form(agenda: &Agenda, id: TaskId) -> R<TaskForm> {
    let task = agenda.task(id).ok_or(refused(RefusalClass::Unknown))?;
    Ok(undo::task_form(&TaskRow::of(agenda, task)))
}

fn event_form(agenda: &Agenda, id: EventId) -> R<EventForm> {
    let event = agenda.event(id).ok_or(refused(RefusalClass::Unknown))?;
    Ok(undo::event_form(&EventRow::of(agenda, event)))
}

/// The command's task fields over the form; a field it does not name stays.
fn lay_task(agenda: &Agenda, form: &mut TaskForm, f: &CommandFields, zone: &str) -> R<()> {
    if let Some(title) = &f.title {
        form.title.clone_from(title);
    }
    if let Some(description) = &f.description {
        form.description.clone_from(description);
    }
    moment(&f.due, &mut form.due_date, &mut form.due_time);
    if let Some(priority) = f.priority {
        form.priority = priority;
    }
    if let Some(name) = &f.project {
        let key = normalise::key(name);
        let id = agenda
            .project_by_key(&key)
            .ok_or(refused(RefusalClass::Invalid))?;
        form.project = id.get();
    }
    if let Some(names) = &f.tags {
        form.tags = tag_ids(agenda, names)?;
    }
    lay_reminders(&mut form.reminders, f, zone);
    Ok(())
}

fn lay_event(form: &mut EventForm, f: &CommandFields, zone: &str) {
    if let Some(title) = &f.title {
        form.title.clone_from(title);
    }
    moment(&f.start, &mut form.start_date, &mut form.start_time);
    match &f.end {
        Patch::Keep => {}
        Patch::Clear => form.end = EndRow::Point,
        Patch::Set(End::Minutes(m)) => form.end = EndRow::Length(*m),
        Patch::Set(End::Until { date, time }) => {
            form.end = EndRow::Until {
                date: date.clone(),
                time: time.clone(),
            }
        }
    }
    if let Some(place) = &f.place {
        form.place.clone_from(place);
    }
    if let Some(people) = &f.people {
        form.people.clone_from(people);
    }
    if let Some(notes) = &f.notes {
        form.notes.clone_from(notes);
    }
    lay_reminders(&mut form.reminders, f, zone);
}

fn moment(patch: &Patch<Local>, date: &mut Option<String>, time: &mut Option<String>) {
    match patch {
        Patch::Keep => {}
        Patch::Clear => (*date, *time) = (None, None),
        Patch::Set(local) => (*date, *time) = (Some(local.date.clone()), local.time.clone()),
    }
}

/// Tags by name, each found by its key and none made; the same tag twice is one.
fn tag_ids(agenda: &Agenda, names: &[String]) -> R<Vec<u32>> {
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        let id = agenda
            .tag_by_key(&normalise::key(name))
            .ok_or(refused(RefusalClass::Invalid))?
            .get();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The whole list, as the command gives it; new reminders are pending, and one whose spec stands
/// where it stood keeps its state in the edit (`reminders_of`).
fn lay_reminders(reminders: &mut Vec<ReminderRow>, f: &CommandFields, zone: &str) {
    if let Some(list) = &f.reminders {
        *reminders = list.iter().map(|r| reminder_row(r, zone)).collect();
    }
}

/// An `at` reminder is meant in the device's zone, as the page's form puts it (`check` made sure
/// it has a time).
fn reminder_row(reminder: &NewReminder, zone: &str) -> ReminderRow {
    let spec = match (&reminder.at, reminder.before) {
        (Some(at), _) => ReminderSpecRow::At(WhenRow {
            date: at.date.clone(),
            time: at.time.clone(),
            zone: zone.to_owned(),
        }),
        (None, before) => ReminderSpecRow::Before(before.unwrap_or(0)),
    };
    ReminderRow {
        spec,
        state: ReminderStateRow::Pending,
        o: false,
    }
}

#[cfg(test)]
mod tests;
