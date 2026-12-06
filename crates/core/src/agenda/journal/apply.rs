// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Applying a record to the agenda, and `fold`: the snapshot plus the journal's records make the
//! agenda.
//!
//! `apply` is the only way the agenda changes after a snapshot, live and at load, so the two cannot
//! differ. It never decides anything: a record carries the rows it results in.

use super::import::{
    change_id, event_id, item, opt_link, project_id, question_id, recording, reminder_state, slot,
    tag_id, task_id,
};
use super::validate::validate;
use super::wire::{EventRow, Op, Outcome, ProjectRow, QuestionRow, Record, Src, TagRow, TaskRow};
use super::Error;
use crate::agenda::arena::{Id, List};
use crate::agenda::change::{put_back, PutBack};
use crate::agenda::model::{
    Agenda, ChangeId, Event, EventId, Fields, ItemRef, KeptItem, Leg, NextIds, ProjectId, Reminder,
    Source, TagId, Task, TaskId,
};
use crate::agenda::reminder::item_moved;
use crate::connect::{Pending as CreatePending, Slot, Subject, What};
use crate::packed::Packed;
use crate::params::P_ALIASES_MAX;
use crate::recording::RecordingId;
use crate::time::UnixSecs;

type R<T> = Result<T, Error>;

/// A snapshot read from the card, or an empty agenda before the first one.
#[derive(Debug)]
pub struct Snapshot {
    /// The last record folded into it: older records of the journal are skipped.
    pub seq: u64,
    pub agenda: Agenda,
}

impl Snapshot {
    /// `Inbox` and nothing else, `seq` 0 (a card with no snapshot yet).
    pub fn empty() -> Snapshot {
        Snapshot {
            seq: 0,
            agenda: Agenda::new(),
        }
    }
}

/// The agenda after the journal, and what happened to each record.
#[derive(Debug)]
pub struct Folded {
    pub agenda: Agenda,
    /// The `seq` of the last record applied (the snapshot's if none was).
    pub seq: u64,
    pub applied: usize,
    /// Not newer than the one before: already in the snapshot, or a repeat.
    pub stale: usize,
    /// Newer, but refused by `validate`: left out whole, never half.
    pub rejected: usize,
}

/// Applies `records` in order to `snapshot`. A record with `seq` not above the last one applied is
/// skipped (the snapshot's `seq` at first); a record that does not validate is skipped whole.
pub fn fold(snapshot: Snapshot, records: impl IntoIterator<Item = Record>) -> Folded {
    let Snapshot { seq, mut agenda } = snapshot;
    let mut folded = Folded {
        agenda: Agenda::new(),
        seq,
        applied: 0,
        stale: 0,
        rejected: 0,
    };
    for rec in records {
        if rec.seq <= folded.seq {
            folded.stale += 1;
        } else if apply(&mut agenda, &rec).is_ok() {
            folded.seq = rec.seq;
            folded.applied += 1;
        } else {
            folded.rejected += 1;
        }
    }
    folded.agenda = agenda;
    folded
}

/// Validates the record and applies it. To keep the card and memory equal, call [`validate`], append
/// the record to the card, then `apply`: what validated applies without an error.
pub fn apply(a: &mut Agenda, rec: &Record) -> R<()> {
    validate(a, rec)?;
    let now = UnixSecs::new(rec.at);
    let tomb = Tomb::of(rec, now);
    match &rec.op {
        Op::Commit { memo, outcome } => {
            put_outcome(a, outcome, tomb)?;
            let row = memo.build(a)?;
            put_memo(a, row)
        }
        Op::TaskSet { task } => {
            let task = task.build(a)?;
            put_task(a, task)
        }
        Op::TaskDone { id, done, done_at } => {
            if let Some(task) = a.task_mut(task_id(*id)?) {
                task.done = *done;
                task.done_at = if *done {
                    done_at.map(UnixSecs::new)
                } else {
                    None
                };
                task.changed = now;
            }
            Ok(())
        }
        Op::TaskDelete { id } => {
            tomb.task(a, task_id(*id)?);
            Ok(())
        }
        Op::SeriesSet { tasks, delete } => {
            for id in delete {
                tomb.task(a, task_id(*id)?);
            }
            for row in tasks {
                let task = row.build(a)?;
                put_task(a, task)?;
            }
            Ok(())
        }
        Op::EventSet { event } => {
            let event = event.build(a)?;
            put_event(a, event)
        }
        Op::EventDelete { id } => {
            tomb.event(a, event_id(*id)?);
            Ok(())
        }
        Op::ProjectSet { project } => {
            set_project(a, project)?;
            put_parent(a, project.id, project.parent)
        }
        Op::ProjectMerge { from, into, alias } => {
            merge_project(a, project_id(*from)?, project_id(*into)?, *alias, now)
        }
        Op::ProjectDelete { id } => {
            let id = project_id(*id)?;
            a.remove_project(id, now)?;
            replace_project_in_memos(a, id, None)
        }
        Op::TagSet { tag } => set_tag(a, tag),
        Op::TagMerge { from, into } => merge_tag(a, tag_id(*from)?, tag_id(*into)?, now),
        Op::TagDelete { id } => {
            let id = tag_id(*id)?;
            a.remove_tag(id, now)?;
            replace_tag_in_memos(a, id, None)
        }
        Op::QuestionDrop { id, note } => {
            let Some(q) = a.remove_question(question_id(*id)?) else {
                return Ok(());
            };
            append_to_memo(a, q.memo, &Outcome::default(), std::slice::from_ref(note))
        }
        Op::QuestionTie { id, answer } => {
            let rec = recording(*answer)?;
            if let Some(q) = a.question_mut(question_id(*id)?) {
                q.answer = Some(rec);
            }
            Ok(())
        }
        Op::QuestionAnswer { id, outcome }
        | Op::QuestionYes { id, outcome }
        | Op::QuestionPick { id, outcome, .. } => {
            put_outcome(a, outcome, tomb)?;
            if let Some(q) = a.remove_question(question_id(*id)?) {
                append_to_memo(a, q.memo, outcome, &outcome.notes)?;
            }
            Ok(())
        }
        Op::ChangeUndo { id } => undo(a, change_id(*id)?, now),
        Op::Reminder {
            item: i,
            index,
            state,
        } => {
            let list = match item(*i)? {
                ItemRef::Task(id) => a.task(id).map(|t| t.body.reminders),
                ItemRef::Event(id) => a.event(id).map(|e| e.reminders),
            };
            if let Some(list) = list {
                if let Some(r) = a.reminders_mut(list).get_mut(usize::from(*index)) {
                    r.state = reminder_state(*state);
                }
            }
            Ok(())
        }
        Op::MemoDelete { memo, keep_items } => {
            delete_memo(a, recording(*memo)?, *keep_items, now, tomb)
        }
        Op::ZoneReread { items, .. } | Op::ZoneUndo { items, .. } => super::zone::apply(a, items),
        Op::Import {
            projects,
            tags,
            tasks,
            events,
            questions,
            ..
        } => put_import(a, projects, tags, tasks, events, questions),
        Op::LinkSet { c, e, rows } => {
            let slot = slot(*c)?;
            for row in rows {
                // an item deleted since the push has nothing to link
                if !a.has_subject(row.subject()?) {
                    continue;
                }
                let (subject, link) = row.build(a, *c, *e)?;
                a.set_link(subject, Some(link));
                if let Subject::Task(id) = subject {
                    a.clear_pending(slot, id);
                }
            }
            Ok(())
        }
        Op::LinkDrop { c, e, list } => {
            a.drop_links(slot(*c)?, *e, list.as_deref());
            Ok(())
        }
        Op::LinkGone { c, ids, occ, renew } => {
            let slot = slot(*c)?;
            a.confirm_gone(slot, ids);
            for r in occ {
                a.confirm_gone_occ(slot, &r.id, &r.o);
            }
            for r in renew {
                a.renew_gone(slot, &r.id, &r.o, &r.v)?;
            }
            Ok(())
        }
        Op::ConnPending { c, e, task } => {
            let task = task_id(*task)?;
            Ok(a.set_pending(CreatePending {
                slot: slot(*c)?,
                epoch: *e,
                task,
                at: now,
            })?)
        }
        Op::ConnTrim { events, .. } => {
            for id in events {
                a.remove_event(event_id(*id)?);
            }
            Ok(())
        }
    }
}

/// Who deleted: a delete the device made leaves the tombstone of a linked item, one a connector applied
/// from the other side does not (that side knows). `at` is the record's moment.
#[derive(Clone, Copy)]
struct Tomb(Option<UnixSecs>);

impl Tomb {
    const NONE: Tomb = Tomb(None);

    fn of(rec: &Record, at: UnixSecs) -> Tomb {
        Tomb((rec.source() != Src::Connector).then_some(at))
    }

    fn task(self, a: &mut Agenda, id: TaskId) {
        if let Some(at) = self.0 {
            a.tomb(Subject::Task(id), at);
        }
        a.remove_task(id);
        for slot in [Slot::Cal, Slot::Task] {
            a.clear_pending(slot, id);
        }
    }

    fn event(self, a: &mut Agenda, id: EventId) {
        if let Some(at) = self.0 {
            a.tomb(Subject::Event(id), at);
        }
        a.remove_event(id);
    }
}

/// An item that carries a link is the other side's item: a tombstone for the same link is moot (the other side's item
/// came back after the device's delete, as a new item).
fn arrived(a: &mut Agenda, link: Option<crate::connect::Link>) {
    if let Some(link) = link {
        if !a.gone().is_empty() {
            a.untomb(&link);
        }
    }
}

/// The row's link on the project it names (the project is already there).
pub(super) fn put_project_link(a: &mut Agenda, id: ProjectId, row: &ProjectRow) -> R<()> {
    let link = opt_link(a, &row.link, What::Project)?;
    a.set_link(Subject::Project(id), link);
    Ok(())
}

/// What an import brings, in the order of an outcome: names first, then the items that name them.
/// A task or event with an id that is there replaces it; the rest are new. **A file
/// brings no link and takes none away**: a task or event row without one keeps
/// the link of the item it replaces (a project of a file is always new, `validate`), so the next sync
/// does not take the item for a new one.
fn put_import(
    a: &mut Agenda,
    projects: &Packed<ProjectRow>,
    tags: &Packed<TagRow>,
    tasks: &Packed<TaskRow>,
    events: &Packed<EventRow>,
    questions: &Packed<QuestionRow>,
) -> R<()> {
    let mut parents = Vec::new();
    for p in projects.iter() {
        let p = p?;
        set_project(a, &p)?;
        parents.extend(p.parent.map(|parent| (p.id, Some(parent))));
    }
    for (id, parent) in parents {
        put_parent(a, id, parent)?;
    }
    for t in tags.iter() {
        set_tag(a, &t?)?;
    }
    for t in tasks.iter() {
        let mut task = t?.build(a)?;
        task.link = task.link.or_else(|| a.task(task.id)?.link);
        put_task(a, task)?;
    }
    for e in events.iter() {
        let mut event = e?.build(a)?;
        event.link = event.link.or_else(|| a.event(event.id)?.link);
        put_event(a, event)?;
    }
    for q in questions.iter() {
        let question = q?.build(a)?;
        a.restore_question(question)?;
    }
    Ok(())
}

// --- rows -----------------------------------------------------------------------------------

/// A series' id is never reused, whichever task first carries it.
fn keep_series(a: &mut Agenda, task: &Task) {
    if let Some(series) = task.series {
        let next = a.next_ids();
        a.set_next_ids(NextIds {
            series: series.id.get().saturating_add(1),
            ..next
        });
    }
}

/// A task with the id it had.
pub(super) fn add_task(a: &mut Agenda, task: Task) -> R<()> {
    a.restore_task(task)?;
    keep_series(a, &task);
    Ok(())
}

fn put_task(a: &mut Agenda, task: Task) -> R<()> {
    keep_series(a, &task);
    arrived(a, task.link);
    if let Some(link) = task.link {
        // a task the other side holds is no create about to go out any more
        a.clear_pending(link.slot, task.id);
    }
    match a.task_mut(task.id) {
        Some(slot) => {
            *slot = task;
            Ok(())
        }
        None => add_task(a, task),
    }
}

fn put_event(a: &mut Agenda, event: Event) -> R<()> {
    arrived(a, event.link);
    match a.event_mut(event.id) {
        Some(slot) => *slot = event,
        None => a.restore_event(event)?,
    }
    Ok(())
}

fn put_memo(a: &mut Agenda, row: crate::agenda::model::MemoRecord) -> R<()> {
    match a.memo_mut(row.memo) {
        Some(slot) => *slot = row,
        None => a.add_memo(row)?,
    }
    Ok(())
}

fn set_project(a: &mut Agenda, row: &ProjectRow) -> R<()> {
    let id = project_id(row.id)?;
    let exists = a.project(id).is_some();
    if !exists {
        a.restore_project(
            id,
            &row.title,
            &row.description,
            row.archived,
            row.order,
            UnixSecs::new(row.changed),
        )?;
        put_aliases(a, id, row)?;
        return put_project_link(a, id, row);
    }
    let description = a.add_text(&row.description)?;
    if id != ProjectId::INBOX {
        a.rename_project(id, &row.title, UnixSecs::new(row.changed))?;
        a.archive_project(id, row.archived, UnixSecs::new(row.changed))?;
    }
    if let Some(p) = a.project_mut(id) {
        (p.description, p.order, p.changed) = (description, row.order, UnixSecs::new(row.changed));
    }
    put_aliases(a, id, row)?;
    put_project_link(a, id, row)
}

/// The row's parent: after every project of the record is there, so a
/// sub-project may come before its parent.
pub(super) fn put_parent(a: &mut Agenda, id: u32, parent: Option<u32>) -> R<()> {
    let parent = parent.map(project_id).transpose()?;
    let id = project_id(id)?;
    if id == ProjectId::INBOX || a.parent_of(id) == parent {
        return Ok(());
    }
    Ok(a.set_parent(id, parent)?)
}

/// The row's aliases, set only when they differ from what the project holds.
pub(super) fn put_aliases(
    a: &mut Agenda,
    id: ProjectId,
    row: &ProjectRow,
) -> Result<(), crate::agenda::model::Error> {
    if a.aliases(id).eq(row.aliases.iter().map(String::as_str)) {
        return Ok(());
    }
    let aliases: Vec<&str> = row.aliases.iter().map(String::as_str).collect();
    a.set_aliases(id, &aliases)
}

fn set_tag(a: &mut Agenda, row: &TagRow) -> R<()> {
    let id = tag_id(row.id)?;
    let changed = UnixSecs::new(row.changed);
    if a.tag(id).is_none() {
        return Ok(a.restore_tag(id, &row.title, changed)?);
    }
    a.rename_tag(id, &row.title, changed)?;
    Ok(())
}

/// Everything an outcome adds, in an order in which each row finds what it points at.
fn put_outcome(a: &mut Agenda, o: &Outcome, tomb: Tomb) -> R<()> {
    for p in &o.projects {
        set_project(a, p)?;
    }
    for p in o.projects.iter().filter(|p| p.parent.is_some()) {
        put_parent(a, p.id, p.parent)?;
    }
    for t in &o.tags {
        set_tag(a, t)?;
    }
    for t in &o.tasks {
        let task = t.build(a)?;
        put_task(a, task)?;
    }
    for e in &o.events {
        let event = e.build(a)?;
        put_event(a, event)?;
    }
    for c in &o.changes {
        let change = c.store(a)?;
        let legs: Vec<Leg> = a.legs(&change).collect();
        for leg in legs {
            set_fields(a, leg.item, leg.after, leg.stamp, tomb);
        }
    }
    for q in &o.questions {
        let question = q.build(a)?;
        a.restore_question(question)?;
    }
    for add in &o.reminders {
        let (target, reminder, stamp) = add.build(a)?;
        add_reminder(a, target, reminder, stamp)?;
    }
    Ok(())
}

/// A reminder joins the item's list (a new list: a list is never edited in place) and the item is
/// stamped.
fn add_reminder(a: &mut Agenda, target: ItemRef, reminder: Reminder, stamp: UnixSecs) -> R<()> {
    let held = match target {
        ItemRef::Task(id) => a.task(id).map(|t| t.body.reminders),
        ItemRef::Event(id) => a.event(id).map(|e| e.reminders),
    };
    let Some(held) = held else { return Ok(()) };
    let mut all = a.reminders(held).to_vec();
    all.push(reminder);
    let list = a.add_reminders(&all)?;
    match target {
        ItemRef::Task(id) => {
            if let Some(t) = a.task_mut(id) {
                (t.body.reminders, t.changed) = (list, stamp);
            }
        }
        ItemRef::Event(id) => {
            if let Some(e) = a.event_mut(id) {
                (e.reminders, e.changed) = (list, stamp);
            }
        }
    }
    Ok(())
}

/// Sets the fields of a change on its item and stamps the item. An item that is gone
/// is left alone: the change record stays for the workbench. A new due date or start moves the
/// item's relative reminders back to pending and carries its fixed ones on the old day along
/// (this is the one place), so the live apply and the fold of the
/// journal give the same states.
fn set_fields(a: &mut Agenda, target: ItemRef, fields: Fields, stamp: UnixSecs, tomb: Tomb) {
    match (target, fields) {
        (ItemRef::Task(id), Fields::Done { done, done_at }) => {
            if let Some(t) = a.task_mut(id) {
                (t.done, t.done_at, t.changed) = (done, done_at, stamp);
            }
        }
        (ItemRef::Task(id), Fields::Due(due)) => {
            if let Some(t) = a.task_mut(id) {
                let old = t.body.due;
                (t.body.due, t.changed) = (due, stamp);
                item_moved(a, target, old, Some(stamp));
            }
        }
        (ItemRef::Event(id), Fields::Span { start, end }) => {
            if let Some(e) = a.event_mut(id) {
                let old = e.start;
                (e.start, e.end, e.changed) = (start, end, stamp);
                item_moved(a, target, old, Some(stamp));
            }
        }
        (ItemRef::Task(id), Fields::Gone) => tomb.task(a, id),
        (ItemRef::Event(id), Fields::Gone) => tomb.event(a, id),
        _ => {}
    }
}

fn undo(a: &mut Agenda, id: ChangeId, now: UnixSecs) -> R<()> {
    let Some(change) = a.change(id).copied() else {
        return Ok(());
    };
    if let Some(change) = a.change_mut(id) {
        change.undone = true;
    }
    let legs: Vec<Leg> = a.legs(&change).collect();
    for leg in legs {
        if leg.before != Fields::Whole {
            set_fields(a, leg.item, leg.before, now, Tomb::NONE);
            continue;
        }
        // The item comes back as the record kept it, stamps and reminder states included.
        if put_back(a, id, leg.index)? == PutBack::NewId {
            let note = format!("Restored under a new id: \"{}\"", a.text(change.title));
            append_to_memo(a, change.memo, &Outcome::default(), &[note])?;
        }
    }
    Ok(())
}

// --- lists of the memos ---------------------------------------------------------------------

/// Adds what a resolution made to its memo's lists and notes (the memo may be gone).
fn append_to_memo(a: &mut Agenda, memo: RecordingId, o: &Outcome, notes: &[String]) -> R<()> {
    let Some(rec) = a.memo(memo).copied() else {
        return Ok(());
    };
    let tags = grown(a, rec.tags, o.tags.iter().map(|t| t.id), tag_id)?;
    let projects = grown(a, rec.projects, o.projects.iter().map(|p| p.id), project_id)?;
    let tasks = grown(a, rec.tasks, o.tasks.iter().map(|t| t.id), task_id)?;
    let events = grown(a, rec.events, o.events.iter().map(|e| e.id), event_id)?;
    let changes = grown(a, rec.changes, o.changes.iter().map(|c| c.id), change_id)?;
    let notes_all = {
        let mut all: Vec<String> = a.texts(rec.notes).map(str::to_owned).collect();
        all.extend(notes.iter().filter(|n| !n.is_empty()).cloned());
        all
    };
    let refs: Vec<&str> = notes_all.iter().map(String::as_str).collect();
    let notes = a.add_texts(&refs)?;
    if let Some(m) = a.memo_mut(memo) {
        (m.tags, m.projects, m.tasks, m.events, m.changes, m.notes) =
            (tags, projects, tasks, events, changes, notes);
    }
    Ok(())
}

/// `list` and then `more`, as a new list.
fn grown<T: Id>(
    a: &mut Agenda,
    list: List<T>,
    more: impl Iterator<Item = u32>,
    make: impl Fn(u32) -> R<T>,
) -> R<List<T>> {
    let mut all: Vec<T> = a.ids(list).collect();
    for raw in more {
        all.push(make(raw)?);
    }
    if all.len() == list.len() {
        return Ok(list);
    }
    Ok(a.add_ids(&all)?)
}

/// The ids of `list` with `from` replaced by `into` (or removed, with `None`) and a repeat dropped;
/// `None` when `from` is not in it.
fn swapped<T: Id + PartialEq>(
    a: &Agenda,
    list: List<T>,
    from: T,
    into: Option<T>,
) -> Option<Vec<T>> {
    if !a.ids(list).any(|t| t == from) {
        return None;
    }
    let mut out: Vec<T> = Vec::with_capacity(list.len());
    for t in a.ids(list) {
        let t = if t == from { into } else { Some(t) };
        if let Some(t) = t.filter(|t| !out.contains(t)) {
            out.push(t);
        }
    }
    Some(out)
}

/// In every memo's tags, `from` becomes `into` (or goes, with `None`).
fn replace_tag_in_memos(a: &mut Agenda, from: TagId, into: Option<TagId>) -> R<()> {
    let memos: Vec<RecordingId> = a.memos().map(|m| m.memo).collect();
    for memo in memos {
        let Some(list) = a.memo(memo).map(|m| m.tags) else {
            continue;
        };
        if let Some(ids) = swapped(a, list, from, into) {
            let list = a.add_ids(&ids)?;
            if let Some(m) = a.memo_mut(memo) {
                m.tags = list;
            }
        }
    }
    Ok(())
}

fn replace_project_in_memos(a: &mut Agenda, from: ProjectId, into: Option<ProjectId>) -> R<()> {
    let memos: Vec<RecordingId> = a.memos().map(|m| m.memo).collect();
    for memo in memos {
        let Some(list) = a.memo(memo).map(|m| m.projects) else {
            continue;
        };
        if let Some(ids) = swapped(a, list, from, into) {
            let list = a.add_ids(&ids)?;
            if let Some(m) = a.memo_mut(memo) {
                m.projects = list;
            }
        }
    }
    Ok(())
}

// --- merges and deletions -------------------------------------------------------------------

fn merge_project(
    a: &mut Agenda,
    from: ProjectId,
    into: ProjectId,
    alias: bool,
    now: UnixSecs,
) -> R<()> {
    let kept = if alias { names_of(a, from) } else { Vec::new() };
    let moved: Vec<TaskId> = a.tasks_in(from).map(|t| t.id).collect();
    for id in moved {
        if let Some(t) = a.task_mut(id) {
            (t.body.project, t.changed) = (into, now);
        }
    }
    a.remove_project(from, now)?;
    replace_project_in_memos(a, from, Some(into))?;
    keep_as_aliases(a, into, &kept, now)
}

/// A project's name, then its aliases.
fn names_of(a: &Agenda, id: ProjectId) -> Vec<String> {
    let title = a.project(id).map(|p| a.text(p.title).to_owned());
    title
        .into_iter()
        .chain(a.aliases(id).map(str::to_owned))
        .collect()
}

/// `names` join the aliases of `into`, as many as fit under `P_ALIASES_MAX` (the names of a
/// project that is gone are free, so none repeats); the project is stamped when any joins.
fn keep_as_aliases(a: &mut Agenda, into: ProjectId, names: &[String], now: UnixSecs) -> R<()> {
    let mut aliases: Vec<String> = a.aliases(into).map(str::to_owned).collect();
    let room = P_ALIASES_MAX.saturating_sub(aliases.len());
    if room == 0 || names.is_empty() {
        return Ok(());
    }
    aliases.extend(names.iter().take(room).cloned());
    let list: Vec<&str> = aliases.iter().map(String::as_str).collect();
    a.set_aliases(into, &list)?;
    if let Some(p) = a.project_mut(into) {
        p.changed = now;
    }
    Ok(())
}

fn merge_tag(a: &mut Agenda, from: TagId, into: TagId, now: UnixSecs) -> R<()> {
    let tagged: Vec<TaskId> = a.tasks_tagged(from).map(|t| t.id).collect();
    for id in tagged {
        let Some(task) = a.task(id).copied() else {
            continue;
        };
        let mut tags: Vec<TagId> = Vec::new();
        for t in a.ids(task.body.tags) {
            let t = if t == from { into } else { t };
            if !tags.contains(&t) {
                tags.push(t);
            }
        }
        let list = a.add_ids(&tags)?;
        if let Some(t) = a.task_mut(id) {
            (t.body.tags, t.changed) = (list, now);
        }
    }
    a.remove_tag(from, now)?;
    replace_tag_in_memos(a, from, Some(into))
}

/// Deletes a memo's result with its questions and change records (nothing would list them); its
/// tasks and events go too, or stay as `source deleted`.
fn delete_memo(
    a: &mut Agenda,
    memo: RecordingId,
    keep_items: bool,
    now: UnixSecs,
    tomb: Tomb,
) -> R<()> {
    let made = Source::Memo(memo);
    let tasks: Vec<TaskId> = a
        .tasks()
        .filter(|t| t.source == made)
        .map(|t| t.id)
        .collect();
    let events: Vec<EventId> = a
        .events()
        .filter(|e| e.source == made)
        .map(|e| e.id)
        .collect();
    for id in tasks {
        if keep_items {
            if let Some(t) = a.task_mut(id) {
                (t.source, t.changed) = (Source::Deleted, now);
            }
        } else {
            tomb.task(a, id);
        }
    }
    for id in events {
        if keep_items {
            if let Some(e) = a.event_mut(id) {
                (e.source, e.changed) = (Source::Deleted, now);
            }
        } else {
            tomb.event(a, id);
        }
    }
    // An item a voice delete of another memo took out is not in the lists above: if its undo brings
    // it back it is `source deleted`, whatever was asked (it would otherwise name a memo that is gone).
    for kept in a.kept_items_mut() {
        match kept {
            KeptItem::Task(t) if t.source == made => (t.source, t.changed) = (Source::Deleted, now),
            KeptItem::Event(e) if e.source == made => {
                (e.source, e.changed) = (Source::Deleted, now);
            }
            _ => {}
        }
    }
    let questions: Vec<_> = a
        .questions()
        .filter(|q| q.memo == memo)
        .map(|q| q.id)
        .collect();
    for id in questions {
        a.remove_question(id);
    }
    let changes: Vec<_> = a
        .changes()
        .filter(|c| c.memo == memo)
        .map(|c| c.id)
        .collect();
    for id in changes {
        a.remove_change(id);
    }
    a.remove_memo(memo);
    Ok(())
}
