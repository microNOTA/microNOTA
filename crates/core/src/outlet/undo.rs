// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The undo of command changes (`UNDO.JSL`).
//!
//! Each create, change, done, reopen and `set_ref` a pull's command applies leaves one [`Line`] in
//! `NOTA/OUT/UNDO.JSL`: the item, what was done, the item's row **before** the command (`null` for
//! a create) and the stamp the command gave it (`after`). The page's **Changes from n8n** lists the
//! lines newest first with an Undo each; an Undo is a page edit built from the line ([`edit`]):
//! the before-row as the form with `seen` = `after`, so an item changed since answers the agenda's
//! `Changed since`, and the page asks `Undo anyway?` ([`edit`] with `anyway` takes the item's
//! stamp as it is now). Undoing a create deletes the item; undoing a delete (a connector's, [`What::Deleted`]) makes it again. A command's delete leaves no line
//! (a page delete is not undoable either).
//!
//! The line is `<json> <crc32>\n`, the journal's seal ([`crate::agenda::journal::seal`]):
//!
//! ```text
//! {"n":4,"at":1793541731,"cmd":"b-7/0","item":{"task":3},"op":"done","title":"Call Anna","after":1793541731,"before":{…}}
//! ```
//!
//! `n` rises with every line and names it on the page; `op` and `title` (clipped to `K_NAME_MAX`
//! characters) are additions to the fields above so the list needs no agenda; `undone` appears once
//! the line was used. The app keeps only the [`Head`]s (no row); the store reads a line's row when
//! an undo asks for it. A line that is too long for the file ([`LINE_MAX`]) is not written: the
//! undo is a convenience and the command is applied either way.
//!
//! A change applied from the other side by a connector leaves a line too, with `"src":"connector"`
//! and no `cmd`; `"lost":true` marks the other side's version that lost a conflict (its `before` is that version as a device
//! row, so the Undo makes it the device's). Lines written before connectors existed have neither key and read as [`Src::Command`], not lost.
//!
//! `Debug` of a line, a head and a draft prints numbers only: the rows
//! are the user's words.
//!
//! `Line`, `Head` and `Draft` hold a command change's before-row: `Draft::of(agenda, op, &planned)`,
//! `edit(agenda, &Line, anyway) -> Result<Edit, Rejected>`, `task_form` and `event_form`; the sealed line is
//! `UNDO.JSL`'s.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agenda::edit::{Edit, EventForm, Planned, Rejected, TaskForm};
use crate::agenda::journal::{seal, unseal, EventRow, Op, TaskRow};
use crate::agenda::model::{Agenda, EventId, TaskId};
use crate::outlet::wire::{CommandOp, ItemKind};
use crate::params::K_NAME_MAX;
use crate::text::clip_words;
use crate::time::UnixSecs;

/// The longest line the file holds; a longer one is not written (the undo is skipped).
pub const LINE_MAX: usize = 32 * 1024;

/// Why a line did not read or write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not a line of ours: a checksum that fails, JSON of another shape, a row that does not fit
    /// its item.
    Bad,
    /// Over [`LINE_MAX`].
    TooLong,
}

/// The item a line is about, by its device id.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Task(u32),
    Event(u32),
}

impl Item {
    pub const fn kind(self) -> ItemKind {
        match self {
            Item::Task(_) => ItemKind::Task,
            Item::Event(_) => ItemKind::Event,
        }
    }

    pub const fn id(self) -> u32 {
        match self {
            Item::Task(id) | Item::Event(id) => id,
        }
    }
}

impl fmt::Debug for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Task(id) => write!(f, "Task({id})"),
            Item::Event(id) => write!(f, "Event({id})"),
        }
    }
}

/// What the command did to the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Created,
    /// A `change` or a `set_ref`.
    Changed,
    Done,
    Reopened,
    /// The other side deleted the item and the device followed: `before` is the item as it was, and the
    /// Undo makes it again, as a new item (the other side no longer holds it).
    Deleted,
}

impl What {
    /// The word of the command that was applied; a delete has none (no line is written).
    pub const fn of(op: CommandOp) -> Option<What> {
        match op {
            CommandOp::Create => Some(What::Created),
            CommandOp::Change | CommandOp::SetRef => Some(What::Changed),
            CommandOp::Done => Some(What::Done),
            CommandOp::Reopen => Some(What::Reopened),
            CommandOp::Delete => None,
        }
    }
}

/// Where the change came from: an n8n command, or the other side of a connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Src {
    #[default]
    Command,
    Connector,
}

impl Src {
    fn is_command(&self) -> bool {
        *self == Src::Command
    }
}

/// The item's row before the command.
#[derive(Clone, PartialEq, Eq)]
pub enum Prior {
    Task(TaskRow),
    Event(EventRow),
}

impl fmt::Debug for Prior {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Prior::Task(row) => write!(f, "Prior::Task({})", row.id),
            Prior::Event(row) => write!(f, "Prior::Event({})", row.id),
        }
    }
}

/// One line of `UNDO.JSL`.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub n: u32,
    /// When the command was applied (UTC; zero while the clock was not set).
    pub at: UnixSecs,
    /// The command's id, `<batch>/<index>`: n8n's word, kept for the file only; empty (and not
    /// written) for a connector's line.
    pub cmd: String,
    pub src: Src,
    /// The other side's version that lost a conflict: `before` holds it as a device row.
    pub lost: bool,
    pub item: Item,
    pub what: What,
    pub title: String,
    /// The stamp the command gave the item: what `seen` is for the undo.
    pub after: UnixSecs,
    /// `None` for a create.
    pub before: Option<Prior>,
    pub undone: bool,
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "UndoLine(#{} {:?} {:?} undone {})",
            self.n, self.item, self.what, self.undone
        )
    }
}

/// What the app keeps of a line, and the page lists.
#[derive(Clone, PartialEq, Eq)]
pub struct Head {
    pub n: u32,
    pub at: UnixSecs,
    pub src: Src,
    pub lost: bool,
    pub item: Item,
    pub what: What,
    pub title: String,
    pub undone: bool,
}

impl fmt::Debug for Head {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "UndoHead(#{} {:?} {:?} undone {})",
            self.n, self.item, self.what, self.undone
        )
    }
}

impl Line {
    pub fn head(&self) -> Head {
        Head {
            n: self.n,
            at: self.at,
            src: self.src,
            lost: self.lost,
            item: self.item,
            what: self.what,
            title: self.title.clone(),
            undone: self.undone,
        }
    }
}

// --- the line on disk ---------------------------------------------------------------------------

#[derive(Serialize)]
struct WireOut<'a, B: Serialize> {
    n: u32,
    at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cmd: Option<&'a str>,
    #[serde(skip_serializing_if = "Src::is_command")]
    src: Src,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    lost: bool,
    item: Item,
    op: What,
    title: &'a str,
    after: i64,
    before: Option<&'a B>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    undone: bool,
}

/// What every line says before its row: all the head needs, and what picks the row's type.
#[derive(Deserialize)]
struct WireHead {
    n: u32,
    at: i64,
    #[serde(default)]
    cmd: String,
    #[serde(default)]
    src: Src,
    #[serde(default)]
    lost: bool,
    item: Item,
    op: What,
    #[serde(default)]
    title: String,
    after: i64,
    #[serde(default)]
    undone: bool,
}

#[derive(Deserialize)]
struct WireTask {
    before: Option<TaskRow>,
}

#[derive(Deserialize)]
struct WireEvent {
    before: Option<EventRow>,
}

impl Line {
    /// The sealed line with its newline, or [`Error::TooLong`].
    pub fn encode(&self) -> Result<String, Error> {
        let json = match &self.before {
            None => self.json::<TaskRow>(None),
            Some(Prior::Task(row)) => self.json(Some(row)),
            Some(Prior::Event(row)) => self.json(Some(row)),
        }?;
        let line = seal(&json);
        if line.len() > LINE_MAX {
            return Err(Error::TooLong);
        }
        Ok(line)
    }

    fn json<B: Serialize>(&self, before: Option<&B>) -> Result<String, Error> {
        let out = WireOut {
            n: self.n,
            at: self.at.get(),
            cmd: self.src.is_command().then_some(self.cmd.as_str()),
            src: self.src,
            lost: self.lost,
            item: self.item,
            op: self.what,
            title: &self.title,
            after: self.after.get(),
            before,
            undone: self.undone,
        };
        serde_json::to_string(&out).map_err(|_| Error::Bad)
    }

    /// A line of the file (with or without its newline) whose checksum holds and whose row fits
    /// its item.
    pub fn decode(line: &str) -> Result<Line, Error> {
        let body = unseal(line).map_err(|_| Error::Bad)?;
        let head: WireHead = serde_json::from_str(body).map_err(|_| Error::Bad)?;
        let before = match head.item {
            Item::Task(id) => serde_json::from_str::<WireTask>(body)
                .map_err(|_| Error::Bad)?
                .before
                .map(|row| (row.id == id).then_some(Prior::Task(row)).ok_or(Error::Bad))
                .transpose()?,
            Item::Event(id) => serde_json::from_str::<WireEvent>(body)
                .map_err(|_| Error::Bad)?
                .before
                .map(|row| {
                    (row.id == id)
                        .then_some(Prior::Event(row))
                        .ok_or(Error::Bad)
                })
                .transpose()?,
        };
        Ok(Line {
            n: head.n,
            at: UnixSecs::new(head.at),
            cmd: head.cmd,
            src: head.src,
            lost: head.lost,
            item: head.item,
            what: head.op,
            title: head.title,
            after: UnixSecs::new(head.after),
            before,
            undone: head.undone,
        })
    }

    /// Only the head of a line: its row is skipped, not built.
    pub fn decode_head(line: &str) -> Result<Head, Error> {
        let body = unseal(line).map_err(|_| Error::Bad)?;
        let head: WireHead = serde_json::from_str(body).map_err(|_| Error::Bad)?;
        Ok(Head {
            n: head.n,
            at: UnixSecs::new(head.at),
            src: head.src,
            lost: head.lost,
            item: head.item,
            what: head.op,
            title: head.title,
            undone: head.undone,
        })
    }
}

// --- making a line ------------------------------------------------------------------------------

/// What an applied command leaves, read from the agenda **before** the record is applied (the
/// store's `n` and the moment come later).
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub item: Item,
    pub what: What,
    pub title: String,
    pub after: UnixSecs,
    pub before: Option<Prior>,
}

impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UndoDraft({:?} {:?})", self.item, self.what)
    }
}

fn clip(text: &str) -> String {
    clip_words(text, K_NAME_MAX)
}

impl Draft {
    /// The line of a command about to be applied as `planned`, or `None` for a delete and for a
    /// record that is not one item's own (a create has no row before it, every other has).
    pub fn of(agenda: &Agenda, command: CommandOp, planned: &Planned) -> Option<Draft> {
        let what = What::of(command)?;
        let (item, title, before) = match &planned.op {
            Op::TaskSet { task } => {
                let held = TaskId::new(task.id).and_then(|id| agenda.task(id));
                let before = held.map(|held| Prior::Task(TaskRow::of(agenda, held)));
                (Item::Task(task.id), task.body.title.clone(), before)
            }
            Op::TaskDone { id, .. } => {
                let held = TaskId::new(*id).and_then(|id| agenda.task(id))?;
                let title = agenda.text(held.body.title).to_owned();
                let before = Prior::Task(TaskRow::of(agenda, held));
                (Item::Task(*id), title, Some(before))
            }
            Op::EventSet { event } => {
                let held = EventId::new(event.id).and_then(|id| agenda.event(id));
                let before = held.map(|held| Prior::Event(EventRow::of(agenda, held)));
                (Item::Event(event.id), event.title.clone(), before)
            }
            _ => return None,
        };
        if (what == What::Created) != before.is_none() {
            return None;
        }
        Some(Draft {
            item,
            what,
            title: clip(&title),
            after: planned.at,
            before,
        })
    }

    pub fn line(self, n: u32, at: UnixSecs, cmd: String) -> Line {
        Line {
            n,
            at,
            cmd,
            src: Src::Command,
            lost: false,
            item: self.item,
            what: self.what,
            title: self.title,
            after: self.after,
            before: self.before,
            undone: false,
        }
    }
}

impl Draft {
    /// The draft of a change a connector makes: `after` is the stamp the winning item has.
    pub fn connector(
        item: Item,
        what: What,
        title: &str,
        after: UnixSecs,
        before: Option<Prior>,
    ) -> Draft {
        Draft {
            item,
            what,
            title: clip(title),
            after,
            before,
        }
    }

    /// The line of a change a connector applied (no command id); `lost` for the other side's version
    /// that lost a conflict, whose `before` is that version as a device row.
    pub fn connector_line(self, n: u32, at: UnixSecs, lost: bool) -> Line {
        Line {
            src: Src::Connector,
            lost,
            ..self.line(n, at, String::new())
        }
    }
}

// --- the undo -----------------------------------------------------------------------------------

/// The page edit that undoes the line: the before-row as the form (a create: the item's delete),
/// with `seen` = the stamp the command gave, or the item's own stamp when the user said `anyway`.
/// `Gone` when the item is not there any more, or the line does not fit its item.
pub fn edit(agenda: &Agenda, line: &Line, anyway: bool) -> Result<Edit, Rejected> {
    if line.what == What::Deleted {
        return made_again(line);
    }
    let now = |changed: UnixSecs| if anyway { changed } else { line.after };
    match (line.item, &line.before) {
        (Item::Task(id), before) => {
            let id = TaskId::new(id).ok_or(Rejected::Gone)?;
            let seen = now(agenda.task(id).ok_or(Rejected::Gone)?.changed);
            match before {
                None => Ok(Edit::TaskDelete { id, seen }),
                Some(Prior::Task(row)) => Ok(Edit::Referenced {
                    edit: Box::new(Edit::Task {
                        id,
                        seen,
                        form: task_form(row),
                    }),
                    reference: row.remote_id.clone(),
                }),
                Some(Prior::Event(_)) => Err(Rejected::Gone),
            }
        }
        (Item::Event(id), before) => {
            let id = EventId::new(id).ok_or(Rejected::Gone)?;
            let seen = now(agenda.event(id).ok_or(Rejected::Gone)?.changed);
            match before {
                None => Ok(Edit::EventDelete { id, seen }),
                Some(Prior::Event(row)) => Ok(Edit::Referenced {
                    edit: Box::new(Edit::Event {
                        id,
                        seen,
                        form: event_form(row),
                    }),
                    reference: row.remote_id.clone(),
                }),
                Some(Prior::Task(_)) => Err(Rejected::Gone),
            }
        }
    }
}

/// The undo of a delete: the item as the line kept it, made again (it has a new number; nothing on the other side points
/// at it, so it goes out as a new item if it is in scope).
fn made_again(line: &Line) -> Result<Edit, Rejected> {
    match (line.item, &line.before) {
        (Item::Task(_), Some(Prior::Task(row))) => Ok(Edit::Referenced {
            edit: Box::new(Edit::NewTask(task_form(row))),
            reference: row.remote_id.clone(),
        }),
        (Item::Event(_), Some(Prior::Event(row))) => Ok(Edit::Referenced {
            edit: Box::new(Edit::NewEvent(event_form(row))),
            reference: row.remote_id.clone(),
        }),
        _ => Err(Rejected::Gone),
    }
}

/// The task row as the page's form shows it.
pub fn task_form(row: &TaskRow) -> TaskForm {
    TaskForm {
        title: row.body.title.clone(),
        description: row.body.description.clone(),
        project: row.body.project_id,
        tags: row.body.labels.clone(),
        priority: row.body.priority,
        due_date: row.body.due_date.clone(),
        due_time: row.body.due_time.clone(),
        reminders: row.body.reminders.clone(),
        done: row.done,
    }
}

/// The event row as the page's form shows it.
pub fn event_form(row: &EventRow) -> EventForm {
    EventForm {
        title: row.title.clone(),
        start_date: row.start_date.clone(),
        start_time: row.start_time.clone(),
        end: row.end.clone(),
        place: row.place.clone(),
        people: row.people.clone(),
        notes: row.notes.clone(),
        reminders: row.reminders.clone(),
    }
}

#[cfg(test)]
mod tests;
