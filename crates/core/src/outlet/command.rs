// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The commands of a pull, checked before anything is planned or applied.
//!
//! [`check`] takes a [`CommandBatch`] and the outbox's [`OutletState`] and gives one [`Checked`]
//! per command, at most `P_PULL_MAX` of them (the rest wait for the next pull: [`deferred`] counts
//! them, and a batch with any is not marked done). It needs no agenda. A command is
//!
//! * [`Step::Resumed`] when `(batch, i)` is at or below `STATE.cmd`: it was applied before a power
//!   cut and is reported `applied` without being applied again (the rule is the first one asked,
//!   so it holds for any content);
//! * [`Step::Refused`] when its shape is wrong (`malformed`: a place that holds no command, a field
//!   this op or item does not have, a target that is not exactly one of `id` and `ref`, a date or
//!   a `seen` that does not read), a text or list is over the agenda's limits (`limit`) or a value
//!   breaks a rule of the device that needs no agenda (`invalid`: an empty title, a priority over
//!   5); the first fault found is the class, shape before the rest;
//! * [`Step::Run`] otherwise, with the values the planner needs ([`Valid`]).
//!
//! What needs the agenda is left to the caller: [`resolve`] finds the target (none →
//! `unknown`, two → `ambiguous`) and [`plan`] makes the agenda's page edit of it.
//! `Debug` prints no word of the user.
//!
//! `resolve(&Agenda, ItemKind, &Aim)` takes an id or a `ref` (unknown or ambiguous); `Checked::settled`; the
//! classes `malformed`, `limit` and `invalid` cover the shapes, lengths and dates that need no agenda.

use std::fmt;

mod plan;

pub use plan::{applied_refusal, plan, Outcome};

use super::state::OutletState;
use super::wire::text::parse_utc;
use super::wire::{
    cmd_id, Command, CommandBatch, CommandFields, CommandOp, CommandOutcome, CommandResult, End,
    Item, ItemKind, Local, NewReminder, Patch, RefusalClass, Target,
};
use crate::agenda::model::{Agenda, EventId, ItemRef as Found, TaskId, REMINDERS_MAX};
use crate::date::{CivilDate, Clock};
use crate::params::{K_NAME_MAX, K_TEXT_MAX, P_EXT_REF_MAX, P_PULL_MAX};
use crate::time::UnixSecs;

/// The task's priority scale, 0 to 5.
const PRIORITY_MAX: u8 = 5;

/// How a command names its item: exactly one of the two.
#[derive(Clone, PartialEq, Eq)]
pub enum Aim {
    /// The device's number.
    Id(u32),
    /// The external reference: never empty.
    Ref(String),
}

/// A command that passed [`check`]: its shape is right and its values are within the limits.
#[derive(Clone, PartialEq, Eq)]
pub struct Valid {
    pub op: CommandOp,
    pub item: ItemKind,
    /// `None` exactly for `create`.
    pub aim: Option<Aim>,
    /// The item's `changed` as n8n saw it.
    pub seen: Option<UnixSecs>,
    /// Present exactly for `create` and `change`; only the fields the item has are set.
    pub fields: Option<CommandFields>,
    /// Of a `create` (as given, perhaps absent) and a `set_ref` (always; `""` clears).
    pub reference: Option<String>,
}

/// What became of a command at the check.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    /// To be planned and applied.
    Run(Box<Valid>),
    /// Applied before a power cut: reported `applied`, not applied again.
    Resumed,
    /// Refused without a change.
    Refused(RefusalClass),
}

/// One command of a batch, by its place in it (`b-18/2` is `index` 2 of batch `b-18`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Checked {
    pub index: u32,
    pub step: Step,
}

impl Checked {
    /// The result of a command that is settled without the agenda: resumed or refused. `None` for
    /// one that still has to run.
    pub fn settled(&self, batch: &str) -> Option<CommandResult> {
        let (outcome, class) = match &self.step {
            Step::Run(_) => return None,
            Step::Resumed => (CommandOutcome::Applied, None),
            Step::Refused(class) => (CommandOutcome::Refused, Some(*class)),
        };
        Some(CommandResult {
            cmd: cmd_id(batch, self.index),
            outcome,
            class,
        })
    }
}

impl fmt::Debug for Aim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Aim::Id(id) => write!(f, "Id({id})"),
            Aim::Ref(_) => f.write_str("Ref"),
        }
    }
}

impl fmt::Debug for Valid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Valid({}, {:?})", self.op.as_str(), self.item)
    }
}

/// The commands taken from one batch: at most `P_PULL_MAX`.
fn taken() -> usize {
    usize::try_from(P_PULL_MAX).unwrap_or(usize::MAX)
}

/// How many commands of the batch wait for the next pull. A batch with any is not marked done.
pub fn deferred(batch: &CommandBatch) -> usize {
    batch.items.len().saturating_sub(taken())
}

/// Checks the first `P_PULL_MAX` commands of a batch, in order. `state` holds the resume mark.
pub fn check(batch: &CommandBatch, state: &OutletState) -> Vec<Checked> {
    let mut out = Vec::with_capacity(batch.items.len().min(taken()));
    for (at, item) in batch.items.iter().take(taken()).enumerate() {
        let index = u32::try_from(at).unwrap_or(u32::MAX);
        let step = if state.was_applied(&batch.batch, index) {
            Step::Resumed
        } else {
            judge(item)
        };
        out.push(Checked { index, step });
    }
    out
}

fn judge(item: &Item) -> Step {
    match judge_one(item) {
        Ok(valid) => Step::Run(Box::new(valid)),
        Err(class) => Step::Refused(class),
    }
}

/// One command checked alone, as [`check`] does each of a batch (it calls this); the device API's
/// writes of a task or an event use it so both ways keep one set of rules.
pub fn judge_one(item: &Item) -> Result<Valid, RefusalClass> {
    let Item::Command(command) = item else {
        return Err(RefusalClass::Malformed);
    };
    shape(command).and_then(|valid| limits(&valid).map(|()| valid))
}

/// A command of the device API: checked, then planned against the agenda as the page's edit.
pub fn plan_one(
    agenda: &Agenda,
    command: Command,
    env: &crate::agenda::edit::Env,
) -> Result<crate::agenda::edit::Edit, Outcome> {
    let valid = judge_one(&Item::Command(Box::new(command))).map_err(Outcome::Refused)?;
    plan(agenda, &valid, env)
}

/// The item a command names, in the agenda: by the device's id, or by
/// the external reference among the items of that kind. None → `unknown`, two → `ambiguous`.
pub fn resolve(agenda: &Agenda, item: ItemKind, aim: &Aim) -> Result<Found, RefusalClass> {
    let unknown = RefusalClass::Unknown;
    if matches!(aim, Aim::Ref(r) if r.is_empty()) {
        return Err(unknown);
    }
    match (item, aim) {
        (ItemKind::Task, Aim::Id(id)) => {
            let id = TaskId::new(*id).ok_or(unknown)?;
            agenda.task(id).map(|t| Found::Task(t.id)).ok_or(unknown)
        }
        (ItemKind::Event, Aim::Id(id)) => {
            let id = EventId::new(*id).ok_or(unknown)?;
            agenda.event(id).map(|e| Found::Event(e.id)).ok_or(unknown)
        }
        (ItemKind::Task, Aim::Ref(r)) => one(agenda
            .tasks()
            .filter(|t| agenda.text(t.remote_id) == r)
            .map(|t| Found::Task(t.id))),
        (ItemKind::Event, Aim::Ref(r)) => one(agenda
            .events()
            .filter(|e| agenda.text(e.remote_id) == r)
            .map(|e| Found::Event(e.id))),
    }
}

fn one(mut hits: impl Iterator<Item = Found>) -> Result<Found, RefusalClass> {
    let first = hits.next().ok_or(RefusalClass::Unknown)?;
    match hits.next() {
        None => Ok(first),
        Some(_) => Err(RefusalClass::Ambiguous),
    }
}

// --- shape ----------------------------------------------------------------------------------

type R<T> = Result<T, RefusalClass>;

const MALFORMED: RefusalClass = RefusalClass::Malformed;

fn shape(c: &Command) -> R<Valid> {
    let seen = match &c.seen {
        Some(text) => Some(parse_utc(text).ok_or(MALFORMED)?),
        None => None,
    };
    let creates = c.op == CommandOp::Create;
    if creates && seen.is_some() {
        return Err(MALFORMED);
    }
    let aim = match (&c.target, creates) {
        (None, true) => None,
        (Some(target), false) => Some(aim(target)?),
        _ => return Err(MALFORMED),
    };
    if matches!(c.op, CommandOp::Done | CommandOp::Reopen) && c.item != ItemKind::Task {
        return Err(MALFORMED);
    }
    let fields = match (c.op, &c.fields) {
        (CommandOp::Create, Some(fields)) if fields.title.is_some() => {
            Some(fields_shape(fields, c.item)?)
        }
        (CommandOp::Change, Some(fields)) => Some(fields_shape(fields, c.item)?),
        (_, None) if !matches!(c.op, CommandOp::Create | CommandOp::Change) => None,
        _ => return Err(MALFORMED),
    };
    let reference = match (c.op, &c.reference) {
        (CommandOp::Create, reference) => reference.clone(),
        (CommandOp::SetRef, Some(reference)) => Some(reference.clone()),
        (_, None) if c.op != CommandOp::SetRef => None,
        _ => return Err(MALFORMED),
    };
    Ok(Valid {
        op: c.op,
        item: c.item,
        aim,
        seen,
        fields,
        reference,
    })
}

fn aim(target: &Target) -> R<Aim> {
    match (target.id, &target.reference) {
        (Some(id), None) => Ok(Aim::Id(id)),
        (None, Some(r)) if !r.is_empty() => Ok(Aim::Ref(r.clone())),
        _ => Err(MALFORMED),
    }
}

/// The fields this item has, with dates that read; a field the item does not have is malformed.
fn fields_shape(f: &CommandFields, item: ItemKind) -> R<CommandFields> {
    let task = item == ItemKind::Task;
    let task_only = f.description.is_some()
        || !f.due.is_keep()
        || f.priority.is_some()
        || f.project.is_some()
        || f.tags.is_some();
    let event_only = !f.start.is_keep()
        || !f.end.is_keep()
        || f.place.is_some()
        || f.people.is_some()
        || f.notes.is_some();
    if (task && event_only) || (!task && task_only) {
        return Err(MALFORMED);
    }
    for moment in [&f.due, &f.start] {
        if let Patch::Set(local) = moment {
            local_shape(local)?;
        }
    }
    if let Patch::Set(End::Until { date, time }) = &f.end {
        date_shape(date, time.as_deref())?;
    }
    for reminder in f.reminders.iter().flatten() {
        reminder_shape(reminder)?;
    }
    Ok(f.clone())
}

fn local_shape(local: &Local) -> R<()> {
    date_shape(&local.date, local.time.as_deref())
}

fn date_shape(date: &str, time: Option<&str>) -> R<()> {
    CivilDate::parse(date).ok_or(MALFORMED)?;
    if let Some(time) = time {
        Clock::parse(time).ok_or(MALFORMED)?;
    }
    Ok(())
}

/// Exactly one of `at` and `before`.
fn reminder_shape(reminder: &NewReminder) -> R<()> {
    match (&reminder.at, reminder.before) {
        (Some(at), None) => local_shape(at),
        (None, Some(_)) => Ok(()),
        _ => Err(MALFORMED),
    }
}

// --- limits and the rules that need no agenda -----------------------------------------------

fn limits(v: &Valid) -> R<()> {
    if let Some(Aim::Ref(r)) = &v.aim {
        over(r.len(), P_EXT_REF_MAX)?;
    }
    if let Some(r) = &v.reference {
        over(r.len(), P_EXT_REF_MAX)?;
    }
    v.fields.as_ref().map_or(Ok(()), field_limits)
}

fn over(len: usize, max: usize) -> R<()> {
    if len > max {
        return Err(RefusalClass::Limit);
    }
    Ok(())
}

fn text_limit(text: &Option<String>, max: usize) -> R<()> {
    text.as_deref()
        .map_or(Ok(()), |t| over(t.chars().count(), max))
}

/// A name or a title: not empty once trimmed (the agenda's `TitleEmpty`), within `max` characters.
fn named(text: &str, max: usize) -> R<()> {
    over(text.chars().count(), max)?;
    if text.trim().is_empty() {
        return Err(RefusalClass::Invalid);
    }
    Ok(())
}

fn field_limits(f: &CommandFields) -> R<()> {
    if let Some(title) = &f.title {
        named(title, K_TEXT_MAX)?;
    }
    text_limit(&f.description, K_TEXT_MAX)?;
    text_limit(&f.place, K_TEXT_MAX)?;
    text_limit(&f.notes, K_TEXT_MAX)?;
    for person in f.people.iter().flatten() {
        over(person.chars().count(), K_NAME_MAX)?;
    }
    if let Some(project) = &f.project {
        named(project, K_NAME_MAX)?;
    }
    for tag in f.tags.iter().flatten() {
        named(tag, K_NAME_MAX)?;
    }
    if f.priority.is_some_and(|p| p > PRIORITY_MAX) {
        return Err(RefusalClass::Invalid);
    }
    if matches!(f.end, Patch::Set(End::Minutes(0))) {
        return Err(RefusalClass::Invalid);
    }
    reminder_limits(f.reminders.as_deref().unwrap_or(&[]))
}

/// At most `REMINDERS_MAX`; an `at` reminder needs its time (the page's rule).
fn reminder_limits(reminders: &[NewReminder]) -> R<()> {
    over(reminders.len(), REMINDERS_MAX)?;
    if reminders
        .iter()
        .any(|r| r.at.as_ref().is_some_and(|at| at.time.is_none()))
    {
        return Err(RefusalClass::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
