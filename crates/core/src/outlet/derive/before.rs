// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a journal record takes out of the agenda or only the agenda before it knows:
//! the rows of what it deletes, which ids it creates and which it replaces, the
//! tasks a rename or a merge touches and the question it settles. [`Before::of`] reads them from the
//! agenda **before** the record is applied; [`derive`](super::derive) reads them after.

use crate::agenda::journal::{EventRow, ItemRow, Op, QuestionRow, Record, TaskRow, WholeRow};
use crate::agenda::model::{Agenda, EventId, ProjectId, QuestionId, Source, TagId, TaskId};
use crate::outlet::wire::{ItemKind, ItemRef};
use crate::recording::RecordingId;

/// The agenda's knowledge a record needs and the agenda after it no longer has.
#[derive(Clone, Default)]
pub struct Before {
    /// The rows of the tasks and events the record deletes.
    pub(super) gone: Vec<WholeRow>,
    /// The tasks and events a record that sets rows (`task.set`, `event.set`, `series.set`) replaces:
    /// the others are new.
    pub(super) known: Vec<ItemRef>,
    /// The items the record changes without carrying a row: the tasks of a renamed, merged or deleted
    /// project or tag, the items a memo's deletion keeps.
    pub(super) touched: Vec<ItemRef>,
    /// The question a drop, an answer or a YES settles.
    pub(super) question: Option<QuestionRow>,
}

fn task(id: u32) -> ItemRef {
    ItemRef {
        kind: ItemKind::Task,
        id,
    }
}

fn event(id: u32) -> ItemRef {
    ItemRef {
        kind: ItemKind::Event,
        id,
    }
}

impl Before {
    /// What `rec` needs of `a`, the agenda as it is **before** `rec` is applied (call it right
    /// before `apply`).
    pub fn of(rec: &Record, a: &Agenda) -> Before {
        let mut b = Before::default();
        match &rec.op {
            Op::TaskSet { task } => b.know_task(a, task.id),
            Op::EventSet { event } => b.know_event(a, event.id),
            Op::TaskDelete { id } => b.lose_task(a, *id),
            Op::EventDelete { id } => b.lose_event(a, *id),
            Op::SeriesSet { tasks, delete } => {
                tasks.iter().for_each(|t| b.know_task(a, t.id));
                delete.iter().for_each(|id| b.lose_task(a, *id));
            }
            // read before the record is applied, so after `validate`: its packed rows read whole
            Op::Import { tasks, events, .. } => {
                tasks.iter().flatten().for_each(|t| b.know_task(a, t.id));
                events.iter().flatten().for_each(|e| b.know_event(a, e.id));
            }
            Op::ProjectSet { project } => b.rename_project(a, project.id, &project.title),
            Op::ProjectMerge { from, .. } => b.touch_project(a, *from),
            Op::ProjectDelete { id } => b.touch_project(a, *id),
            Op::TagSet { tag } => b.rename_tag(a, tag.id, &tag.title),
            Op::TagMerge { from, .. } => b.touch_tag(a, *from),
            Op::TagDelete { id } => b.touch_tag(a, *id),
            Op::QuestionDrop { id, .. }
            | Op::QuestionAnswer { id, .. }
            | Op::QuestionYes { id, .. }
            | Op::QuestionPick { id, .. } => {
                b.question = QuestionId::new(*id)
                    .and_then(|id| a.question(id))
                    .map(|q| QuestionRow::of(a, q));
            }
            Op::MemoDelete { memo, keep_items } => b.memo_items(a, *memo, *keep_items),
            Op::Commit { .. }
            | Op::TaskDone { .. }
            | Op::QuestionTie { .. }
            | Op::ChangeUndo { .. }
            | Op::Reminder { .. }
            | Op::ZoneReread { .. }
            | Op::ZoneUndo { .. }
            | Op::LinkSet { .. }
            | Op::LinkDrop { .. }
            | Op::LinkGone { .. }
            | Op::ConnPending { .. }
            | Op::ConnTrim { .. } => {}
        }
        b
    }

    pub(super) fn gone_row(&self, item: ItemRef) -> Option<&WholeRow> {
        self.gone.iter().find(|w| match (w, item.kind) {
            (WholeRow::Task(t), ItemKind::Task) => t.id == item.id,
            (WholeRow::Event(e), ItemKind::Event) => e.id == item.id,
            _ => false,
        })
    }

    fn know_task(&mut self, a: &Agenda, id: u32) {
        if TaskId::new(id).is_some_and(|t| a.task(t).is_some()) {
            self.known.push(task(id));
        }
    }

    fn know_event(&mut self, a: &Agenda, id: u32) {
        if EventId::new(id).is_some_and(|e| a.event(e).is_some()) {
            self.known.push(event(id));
        }
    }

    fn lose_task(&mut self, a: &Agenda, id: u32) {
        if let Some(t) = TaskId::new(id).and_then(|t| a.task(t)) {
            self.gone.push(WholeRow::Task(TaskRow::of(a, t)));
        }
    }

    fn lose_event(&mut self, a: &Agenda, id: u32) {
        if let Some(e) = EventId::new(id).and_then(|e| a.event(e)) {
            self.gone.push(WholeRow::Event(EventRow::of(a, e)));
        }
    }

    /// A project set under the name it has changes no task; a rename shows in each of its tasks.
    fn rename_project(&mut self, a: &Agenda, id: u32, title: &str) {
        let Some(p) = ProjectId::new(id).and_then(|p| a.project(p)) else {
            return;
        };
        if a.text(p.title) != title {
            self.touch_project(a, id);
        }
    }

    fn touch_project(&mut self, a: &Agenda, id: u32) {
        if let Some(p) = ProjectId::new(id) {
            self.touched.extend(a.tasks_in(p).map(|t| task(t.id.get())));
        }
    }

    fn rename_tag(&mut self, a: &Agenda, id: u32, name: &str) {
        let Some(t) = TagId::new(id).and_then(|t| a.tag(t)) else {
            return;
        };
        if a.text(t.name) != name {
            self.touch_tag(a, id);
        }
    }

    fn touch_tag(&mut self, a: &Agenda, id: u32) {
        if let Some(t) = TagId::new(id) {
            self.touched
                .extend(a.tasks_tagged(t).map(|t| task(t.id.get())));
        }
    }

    /// The tasks and events a memo made: gone with it, or kept (as `source deleted`).
    fn memo_items(&mut self, a: &Agenda, memo: u32, keep: bool) {
        let Some(made) = RecordingId::new(memo).map(Source::Memo) else {
            return;
        };
        let tasks: Vec<u32> = a
            .tasks()
            .filter(|t| t.source == made)
            .map(|t| t.id.get())
            .collect();
        let events: Vec<u32> = a
            .events()
            .filter(|e| e.source == made)
            .map(|e| e.id.get())
            .collect();
        if keep {
            self.touched.extend(tasks.into_iter().map(task));
            self.touched.extend(events.into_iter().map(event));
        } else {
            tasks.into_iter().for_each(|id| self.lose_task(a, id));
            events.into_iter().for_each(|id| self.lose_event(a, id));
        }
    }
}

impl std::fmt::Debug for Before {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Before")
    }
}

/// An `ItemRow` as the wire's reference.
pub(super) fn item_ref(i: ItemRow) -> ItemRef {
    ItemRef::from(i)
}
