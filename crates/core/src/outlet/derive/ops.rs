// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The events of one journal record, per operation.

use super::before::{item_ref, Before};
use super::{deleted_draft, organised_draft, source_of, Ctx, Draft, Origin};
use crate::agenda::journal::{
    command_ref, ChangeKindRow, ChangeRow, FieldsRow, Op, Outcome, Record, WholeRow,
};
use crate::agenda::model::{Agenda, ChangeId, EventId, TaskId};
use crate::outlet::wire::{
    change_id, ChangeNote, Data, EventKind, EventRecord, ItemKind, ItemRef, MemoRecord, Operation,
    QuestionOutcome, QuestionRecord, TaskRecord,
};
use crate::time::UnixSecs;

/// The events `rec` gives, in order: its memo or question, then the tasks it touches by id, then
/// the events by id. `a` is the agenda **after** `rec` and `before` what [`Before::of`] read just
/// before it was applied. Kinds switched off give nothing.
pub fn derive(rec: &Record, a: &Agenda, before: &Before, ctx: &Ctx<'_>) -> Vec<Draft> {
    let o = Origin {
        jseq: Some(rec.seq),
        at: UnixSecs::new(rec.at),
        source: source_of(rec.source()),
        command: rec
            .command()
            .map(|(batch, index)| command_ref(batch, index)),
    };
    let mut out = Vec::new();
    let mut items = Items::default();
    match &rec.op {
        Op::Commit { memo, outcome } => {
            if ctx.wants(EventKind::MemoOrganised) {
                let facts = ctx.memos.facts(memo.memo);
                let record = MemoRecord::from_row(a, memo, facts);
                out.push(organised_draft(ctx, &o, record));
            }
            items.outcome(outcome);
        }
        Op::TaskSet { task } => items.set(before, ItemKind::Task, task.id),
        Op::TaskDone { id, done, .. } => {
            let op = if *done {
                Operation::Done
            } else {
                Operation::Reopened
            };
            items.push(ItemKind::Task, *id, op, None);
        }
        Op::TaskDelete { id } => items.push(ItemKind::Task, *id, Operation::Deleted, None),
        Op::SeriesSet { tasks, delete } => {
            tasks
                .iter()
                .for_each(|t| items.set(before, ItemKind::Task, t.id));
            for id in delete {
                items.push(ItemKind::Task, *id, Operation::Deleted, None);
            }
        }
        Op::EventSet { event } => items.set(before, ItemKind::Event, event.id),
        // a record that was applied validated, so its packed rows read whole
        Op::Import { tasks, events, .. } => {
            for t in tasks.iter().flatten() {
                items.set(before, ItemKind::Task, t.id);
            }
            for e in events.iter().flatten() {
                items.set(before, ItemKind::Event, e.id);
            }
        }
        Op::EventDelete { id } => items.push(ItemKind::Event, *id, Operation::Deleted, None),
        Op::ProjectSet { .. }
        | Op::ProjectMerge { .. }
        | Op::ProjectDelete { .. }
        | Op::TagSet { .. }
        | Op::TagMerge { .. }
        | Op::TagDelete { .. } => items.touched(before),
        Op::QuestionDrop { .. } => {
            out.extend(settled(ctx, &o, before, QuestionOutcome::Dropped, None))
        }
        Op::QuestionAnswer { outcome, .. }
        | Op::QuestionYes { outcome, .. }
        | Op::QuestionPick { outcome, .. } => {
            let change = outcome.changes.first();
            out.extend(settled(ctx, &o, before, QuestionOutcome::Answered, change));
            items.outcome(outcome);
        }
        Op::ChangeUndo { id } => {
            let change = ChangeId::new(*id).and_then(|id| a.change(id));
            if let Some(change) = change {
                items.change(&ChangeRow::of(a, change), true);
            }
        }
        Op::ZoneReread { items: rows, .. } => rows
            .iter()
            .for_each(|r| items.push_ref(item_ref(r.item), Operation::Changed, None)),
        Op::ZoneUndo { items: rows, .. } => rows
            .iter()
            .for_each(|r| items.push_ref(item_ref(r.item), Operation::Undone, None)),
        Op::MemoDelete { memo, .. } => {
            if ctx.wants(EventKind::MemoDeleted) {
                out.push(deleted_draft(ctx, &o, *memo));
            }
            items.touched(before);
            items.gone(before);
        }
        // the connectors' bookkeeping gives the outlet nothing
        Op::QuestionTie { .. }
        | Op::Reminder { .. }
        | Op::LinkSet { .. }
        | Op::LinkDrop { .. }
        | Op::LinkGone { .. }
        | Op::ConnPending { .. }
        | Op::ConnTrim { .. } => {}
    }
    out.extend(items.drafts(a, before, ctx, &o));
    out
}

fn settled(
    ctx: &Ctx<'_>,
    o: &Origin,
    before: &Before,
    outcome: QuestionOutcome,
    change: Option<&ChangeRow>,
) -> Option<Draft> {
    if !ctx.wants(EventKind::QuestionSettled) {
        return None;
    }
    let row = before.question.as_ref()?;
    let record = QuestionRecord::from_row(row).settled(outcome, change.map(ChangeNote::from_row));
    Some(ctx.draft(o, EventKind::QuestionSettled, Data::Question(record)))
}

/// The item as it is in `a`, with the kind of event that carries it.
pub(super) fn item_data(a: &Agenda, item: ItemRef) -> Option<(EventKind, Data)> {
    match item.kind {
        ItemKind::Task => {
            let task = a.task(TaskId::new(item.id)?)?;
            Some((EventKind::TaskChanged, Data::Task(TaskRecord::of(a, task))))
        }
        ItemKind::Event => {
            let event = a.event(EventId::new(item.id)?)?;
            Some((
                EventKind::EventChanged,
                Data::Event(EventRecord::of(a, event)),
            ))
        }
    }
}

/// An item a record deleted, as the row that went.
fn gone_data(a: &Agenda, row: &WholeRow) -> (EventKind, Data) {
    match row {
        WholeRow::Task(t) => (
            EventKind::TaskChanged,
            Data::Task(TaskRecord::from_row(a, t)),
        ),
        WholeRow::Event(e) => (
            EventKind::EventChanged,
            Data::Event(EventRecord::from_row(e)),
        ),
    }
}

struct Entry {
    item: ItemRef,
    op: Operation,
    change: Option<u32>,
    /// The row a change deleted (carried by the record itself).
    gone: Option<WholeRow>,
}

/// The items one record touches, each once.
#[derive(Default)]
struct Items(Vec<Entry>);

impl Items {
    fn push(&mut self, kind: ItemKind, id: u32, op: Operation, change: Option<u32>) {
        self.push_ref(ItemRef { kind, id }, op, change);
    }

    fn push_ref(&mut self, item: ItemRef, op: Operation, change: Option<u32>) {
        self.entry(item, op, change, None);
    }

    /// An item twice in a record keeps the first operation; a change it was part of is not lost.
    fn entry(&mut self, item: ItemRef, op: Operation, change: Option<u32>, gone: Option<WholeRow>) {
        match self.0.iter_mut().find(|e| e.item == item) {
            Some(e) => e.change = e.change.or(change),
            None => self.0.push(Entry {
                item,
                op,
                change,
                gone,
            }),
        }
    }

    /// A row the record sets: new, or the one with this id replaced.
    fn set(&mut self, before: &Before, kind: ItemKind, id: u32) {
        let item = ItemRef { kind, id };
        let op = if before.known.contains(&item) {
            Operation::Changed
        } else {
            Operation::Created
        };
        self.push_ref(item, op, None);
    }

    fn touched(&mut self, before: &Before) {
        for item in &before.touched {
            self.push_ref(*item, Operation::Changed, None);
        }
    }

    fn gone(&mut self, before: &Before) {
        for row in &before.gone {
            let item = match row {
                WholeRow::Task(t) => ItemRef {
                    kind: ItemKind::Task,
                    id: t.id,
                },
                WholeRow::Event(e) => ItemRef {
                    kind: ItemKind::Event,
                    id: e.id,
                },
            };
            self.push_ref(item, Operation::Deleted, None);
        }
    }

    /// What a memo's or an answer's result makes: its new items, its changes, the reminders it adds.
    fn outcome(&mut self, o: &Outcome) {
        for t in &o.tasks {
            self.push(ItemKind::Task, t.id, Operation::Created, None);
        }
        for e in &o.events {
            self.push(ItemKind::Event, e.id, Operation::Created, None);
        }
        for c in &o.changes {
            self.change(c, false);
        }
        for r in &o.reminders {
            self.push_ref(item_ref(r.item), Operation::Changed, None);
        }
    }

    /// Every item of a change, each naming it; an `undo` gives the restored state.
    fn change(&mut self, c: &ChangeRow, undo: bool) {
        let legs =
            std::iter::once((c.item, &c.before)).chain(c.more.iter().map(|m| (m.item, &m.before)));
        for (item, before) in legs {
            let (op, gone) = if undo {
                (Operation::Undone, None)
            } else {
                (operation_of(c.kind), whole_of(before))
            };
            self.entry(item_ref(item), op, Some(c.id), gone);
        }
    }

    fn drafts(mut self, a: &Agenda, before: &Before, ctx: &Ctx<'_>, o: &Origin) -> Vec<Draft> {
        crate::sorted::by_cached_key(&mut self.0, |e| (e.item.kind == ItemKind::Event, e.item.id));
        let mut out = Vec::new();
        for e in self.0 {
            let found = if e.op == Operation::Deleted {
                let row = e.gone.as_ref().or_else(|| before.gone_row(e.item));
                row.map(|row| gone_data(a, row))
            } else {
                item_data(a, e.item)
            };
            let Some((kind, data)) = found.filter(|(kind, _)| ctx.wants(*kind)) else {
                continue;
            };
            let mut d = ctx.draft(o, kind, data);
            d.event = d.event.with_op(e.op);
            if let Some(change) = e.change {
                d.event = d.event.with_change(&change_id(change));
            }
            out.push(d);
        }
        out
    }
}

fn operation_of(kind: ChangeKindRow) -> Operation {
    match kind {
        ChangeKindRow::Done => Operation::Done,
        ChangeKindRow::Reopen => Operation::Reopened,
        ChangeKindRow::RescheduleTask | ChangeKindRow::RescheduleEvent => Operation::Changed,
        ChangeKindRow::Delete => Operation::Deleted,
    }
}

fn whole_of(fields: &FieldsRow) -> Option<WholeRow> {
    match fields {
        FieldsRow::Whole(w) => Some((**w).clone()),
        _ => None,
    }
}
