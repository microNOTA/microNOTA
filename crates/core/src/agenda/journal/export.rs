// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda's records as rows: what the snapshot writes and what a caller starts an operation
//! from.

use super::wire::{
    BodyRow, ChangeKindRow, ChangeRow, DayWordRow, EndRow, EventRow, FieldsRow, GoneRow, ItemRow,
    LinkRow, MemoRow, MoreRow, NextRow, OriginRow, PendRow, PendingRow, ProjectRow, QuestionRow,
    ReminderRow, ReminderSpecRow, ReminderStateRow, RuleRow, SeriesRow, SourceRow, TagRow, TaskRow,
    UsageRow, WhatRow, WhenRow, WholeRow,
};
use crate::agenda::arena::Id;
use crate::agenda::change::Records;
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind, ChangeRecord, DayWord, End, Event, Fields, ItemRef, KeptItem,
    MemoRecord, NextIds, Origin, Pending, Project, Question, Reminder, ReminderSpec, ReminderState,
    Series, Source, Tag, Task, TaskBody, When,
};
use crate::agenda::series::Rule;
use crate::connect::{Gone, Link, Pending as CreatePending, What};
use crate::time::{UnixSecs, Weekday};

fn secs(t: UnixSecs) -> i64 {
    t.get()
}

fn when(a: &Agenda, w: When) -> WhenRow {
    WhenRow {
        date: w.date.to_string(),
        time: w.clock.map(|c| c.to_string()),
        zone: a.zone(w.zone).to_owned(),
    }
}

/// `(date, time, zone)` of an optional moment, the flat form of a task and an event.
fn flat(a: &Agenda, w: Option<When>) -> (Option<String>, Option<String>, Option<String>) {
    match w {
        Some(w) => {
            let row = when(a, w);
            (Some(row.date), row.time, Some(row.zone))
        }
        None => (None, None, None),
    }
}

fn origin(o: Origin) -> OriginRow {
    match o {
        Origin::Explicit => OriginRow::Explicit,
        Origin::Relative => OriginRow::Relative,
        Origin::Unknown => OriginRow::Unknown,
    }
}

fn source(s: Source) -> SourceRow {
    match s {
        Source::Page => SourceRow::Page,
        Source::Memo(id) => SourceRow::Memo(id.number()),
        Source::Deleted => SourceRow::Deleted,
    }
}

fn item(i: ItemRef) -> ItemRow {
    match i {
        ItemRef::Task(id) => ItemRow::Task(id.get()),
        ItemRef::Event(id) => ItemRow::Event(id.get()),
    }
}

/// A rule as its row (the page's fake builds series rows with it).
pub fn rule(r: Rule) -> RuleRow {
    match r {
        Rule::Days(n) => RuleRow::Days(n),
        Rule::Weeks { n, weekdays } => RuleRow::Weeks {
            n,
            weekdays: Weekday::ALL
                .iter()
                .filter(|d| weekdays.contains(**d))
                .map(|d| d.index() as u8)
                .collect(),
        },
        Rule::MonthDay(d) => RuleRow::MonthDay(d),
    }
}

fn end(e: End) -> EndRow {
    match e {
        End::Point => EndRow::Point,
        End::Until { date, clock } => EndRow::Until {
            date: date.to_string(),
            time: clock.map(|c| c.to_string()),
        },
        End::Length(minutes) => EndRow::Length(minutes),
    }
}

fn reminders(a: &Agenda, list: &[Reminder]) -> Vec<ReminderRow> {
    list.iter()
        .map(|r| ReminderRow {
            spec: match r.spec {
                ReminderSpec::At { date, clock, zone } => ReminderSpecRow::At(WhenRow {
                    date: date.to_string(),
                    time: Some(clock.to_string()),
                    zone: a.zone(zone).to_owned(),
                }),
                ReminderSpec::Before(minutes) => ReminderSpecRow::Before(minutes),
            },
            state: match r.state {
                ReminderState::Pending => ReminderStateRow::Pending,
                ReminderState::Snoozed(t) => ReminderStateRow::Snoozed(secs(t)),
                ReminderState::Dismissed => ReminderStateRow::Dismissed,
                ReminderState::Alerted => ReminderStateRow::Alerted,
                ReminderState::Missed => ReminderStateRow::Missed,
            },
            o: r.other,
        })
        .collect()
}

fn ids<T: Id>(a: &Agenda, list: crate::agenda::arena::List<T>) -> Vec<u32> {
    a.ids(list).map(Id::raw).collect()
}

fn texts(
    a: &Agenda,
    list: crate::agenda::arena::List<crate::agenda::arena::TextRef>,
) -> Vec<String> {
    a.texts(list).map(str::to_owned).collect()
}

fn kind(k: ChangeKind) -> ChangeKindRow {
    match k {
        ChangeKind::Done => ChangeKindRow::Done,
        ChangeKind::Reopen => ChangeKindRow::Reopen,
        ChangeKind::RescheduleTask => ChangeKindRow::RescheduleTask,
        ChangeKind::RescheduleEvent => ChangeKindRow::RescheduleEvent,
        ChangeKind::Delete => ChangeKindRow::Delete,
    }
}

/// The item a delete took out as leg `index` of change `id`: what the record kept, or, for a record
/// `record_for` made and nothing has stored yet, the item as it still is.
fn whole(a: &Agenda, id: ChangeId, index: u8, item: ItemRef) -> FieldsRow {
    let held = match a.kept_leg(id, index) {
        Some(kept) => Some(kept.item),
        None => match item {
            ItemRef::Task(id) => a.task(id).copied().map(KeptItem::Task),
            ItemRef::Event(id) => a.event(id).copied().map(KeptItem::Event),
        },
    };
    match held {
        Some(KeptItem::Task(t)) => FieldsRow::Whole(Box::new(WholeRow::Task(TaskRow::of(a, &t)))),
        Some(KeptItem::Event(e)) => {
            FieldsRow::Whole(Box::new(WholeRow::Event(EventRow::of(a, &e))))
        }
        None => FieldsRow::Gone(false),
    }
}

fn fields(a: &Agenda, id: ChangeId, index: u8, item: ItemRef, f: Fields) -> FieldsRow {
    match f {
        Fields::Whole => whole(a, id, index, item),
        Fields::Gone => FieldsRow::Gone(true),
        Fields::Done { done, done_at } => FieldsRow::Done {
            done,
            done_at: done_at.map(secs),
        },
        Fields::Due(w) => FieldsRow::Due(w.map(|w| when(a, w))),
        Fields::Span { start, end: e } => FieldsRow::Span {
            start: start.map(|w| when(a, w)),
            end: end(e),
        },
    }
}

impl BodyRow {
    pub fn of(a: &Agenda, b: &TaskBody) -> BodyRow {
        let (due_date, due_time, zone) = flat(a, b.due);
        BodyRow {
            title: a.text(b.title).to_owned(),
            description: a.text(b.description).to_owned(),
            project_id: b.project.get(),
            labels: ids(a, b.tags),
            priority: b.priority,
            due_date,
            due_time,
            zone,
            date_phrase: a.text(b.date_phrase).to_owned(),
            date_origin: origin(b.date_origin),
            reminders: reminders(a, a.reminders(b.reminders)),
        }
    }
}

impl LinkRow {
    pub fn of(a: &Agenda, l: &Link) -> LinkRow {
        LinkRow {
            c: l.slot.number(),
            e: l.epoch,
            id: a.text(l.id).to_owned(),
            v: a.text(l.version).to_owned(),
            ds: secs(l.ds),
            h: a.text(l.href).to_owned(),
            o: a.text(l.occ).to_owned(),
        }
    }
}

impl GoneRow {
    pub fn of(a: &Agenda, g: &Gone) -> GoneRow {
        GoneRow {
            c: g.slot.number(),
            e: g.epoch,
            w: match g.what {
                What::Task => WhatRow::Task,
                What::Event => WhatRow::Event,
                What::Project => WhatRow::Project,
            },
            id: a.text(g.id).to_owned(),
            v: a.text(g.version).to_owned(),
            h: a.text(g.href).to_owned(),
            o: a.text(g.occ).to_owned(),
            l: a.text(g.list).to_owned(),
            at: secs(g.at),
        }
    }
}

impl PendRow {
    pub fn of(p: &CreatePending) -> PendRow {
        PendRow {
            c: p.slot.number(),
            e: p.epoch,
            task: p.task.get(),
            at: secs(p.at),
        }
    }
}

impl TaskRow {
    pub fn of(a: &Agenda, t: &Task) -> TaskRow {
        TaskRow {
            id: t.id.get(),
            body: BodyRow::of(a, &t.body),
            done: t.done,
            done_at: t.done_at.map(secs),
            series: t.series.map(|Series { id, rule: r }| SeriesRow {
                id: id.get(),
                rule: rule(r),
            }),
            source: source(t.source),
            created: secs(t.created),
            changed: secs(t.changed),
            remote_id: a.text(t.remote_id).to_owned(),
            link: t.link.as_ref().map(|l| LinkRow::of(a, l)),
        }
    }
}

impl EventRow {
    pub fn of(a: &Agenda, e: &Event) -> EventRow {
        let (start_date, start_time, zone) = flat(a, e.start);
        EventRow {
            id: e.id.get(),
            title: a.text(e.title).to_owned(),
            start_date,
            start_time,
            zone,
            end: end(e.end),
            place: a.text(e.place).to_owned(),
            people: texts(a, e.people),
            notes: a.text(e.notes).to_owned(),
            reminders: reminders(a, a.reminders(e.reminders)),
            date_phrase: a.text(e.date_phrase).to_owned(),
            date_origin: origin(e.date_origin),
            source: source(e.source),
            created: secs(e.created),
            changed: secs(e.changed),
            remote_id: a.text(e.remote_id).to_owned(),
            link: e.link.as_ref().map(|l| LinkRow::of(a, l)),
        }
    }
}

impl ProjectRow {
    pub fn of(a: &Agenda, p: &Project) -> ProjectRow {
        ProjectRow {
            id: p.id.get(),
            title: a.text(p.title).to_owned(),
            description: a.text(p.description).to_owned(),
            aliases: a.texts(p.aliases).map(str::to_owned).collect(),
            archived: p.archived,
            order: p.order,
            changed: secs(p.changed),
            parent: p.parent.map(|parent| parent.get()),
            link: p.link.as_ref().map(|l| LinkRow::of(a, l)),
        }
    }
}

impl TagRow {
    pub fn of(a: &Agenda, t: &Tag) -> TagRow {
        TagRow {
            id: t.id.get(),
            title: a.text(t.name).to_owned(),
            changed: secs(t.changed),
        }
    }
}

impl MemoRow {
    pub fn of(a: &Agenda, m: &MemoRecord) -> MemoRow {
        MemoRow {
            memo: m.memo.number(),
            title: a.text(m.title).to_owned(),
            summary: texts(a, m.summary),
            labels: ids(a, m.tags),
            people: texts(a, m.people),
            projects: ids(a, m.projects),
            tasks: ids(a, m.tasks),
            events: ids(a, m.events),
            changes: ids(a, m.changes),
            notes: texts(a, m.notes),
            model: a.model(m.model).to_owned(),
            schema: m.schema,
            at: secs(m.at),
            usage: m.usage.as_ref().map(UsageRow::of),
        }
    }
}

impl ChangeRow {
    /// The record with the further items it holds ([`Agenda::parts`]).
    pub fn of(a: &Agenda, c: &ChangeRecord) -> ChangeRow {
        let more = a
            .parts(c.id)
            .iter()
            .map(|p| MoreRow {
                item: item(p.item),
                before: fields(a, c.id, p.index, p.item, p.before),
                after: fields(a, c.id, p.index, p.item, p.after),
                stamp: secs(p.stamp),
            })
            .collect();
        ChangeRow {
            more,
            ..ChangeRow::single(a, c)
        }
    }

    /// The record for one item (`record_for`'s, before it is stored) without any part.
    pub fn single(a: &Agenda, c: &ChangeRecord) -> ChangeRow {
        ChangeRow {
            id: c.id.get(),
            memo: c.memo.number(),
            kind: kind(c.kind),
            item: item(c.item),
            title: a.text(c.title).to_owned(),
            phrase: a.text(c.phrase).to_owned(),
            before: fields(a, c.id, 0, c.item, c.before),
            after: fields(a, c.id, 0, c.item, c.after),
            at: secs(c.at),
            stamp: secs(c.stamp),
            undone: c.undone,
            more: Vec::new(),
        }
    }

    /// The row of a change planned by [`records_for`](crate::agenda::change::records_for), nothing
    /// stored yet: `more` holds the other items' `before` and `after` as they are now.
    pub fn of_records(a: &Agenda, records: &Records) -> ChangeRow {
        let id = records.record.id;
        ChangeRow {
            more: records
                .more
                .iter()
                .zip(1u8..)
                .map(|(c, index)| MoreRow {
                    item: item(c.item),
                    before: fields(a, id, index, c.item, c.before),
                    after: fields(a, id, index, c.item, c.after),
                    stamp: secs(c.stamp),
                })
                .collect(),
            ..ChangeRow::single(a, &records.record)
        }
    }
}

impl QuestionRow {
    pub fn of(a: &Agenda, q: &Question) -> QuestionRow {
        QuestionRow {
            id: q.id.get(),
            memo: q.memo.number(),
            text: a.text(q.text).to_owned(),
            pending: match q.pending {
                Pending::Change {
                    kind: k,
                    phrase,
                    new_date,
                    new_clock,
                    origin: o,
                } => PendingRow::Change {
                    kind: kind(k),
                    phrase: a.text(phrase).to_owned(),
                    new_date: new_date.map(|d| d.to_string()),
                    new_clock: new_clock.map(|c| c.to_string()),
                    origin: origin(o),
                },
                Pending::Series { task, rule: r } => PendingRow::Series {
                    task: BodyRow::of(a, &task),
                    rule: r.map(rule),
                },
                Pending::Reminder { item: i, phrase } => PendingRow::Reminder {
                    item: item(i),
                    phrase: a.text(phrase).to_owned(),
                },
                Pending::Day { word, began, other } => PendingRow::Day {
                    word: match word {
                        DayWord::Tomorrow => DayWordRow::Tomorrow,
                        DayWord::DayAfter => DayWordRow::DayAfter,
                    },
                    began: began.to_string(),
                    other: other.to_string(),
                },
            },
            candidates: a.items(q.candidates).iter().copied().map(item).collect(),
            answer: q.answer.map(|r| r.number()),
            asked: secs(q.asked),
            moment: q.moment.map(secs),
        }
    }
}

impl NextRow {
    pub fn of(n: NextIds) -> NextRow {
        NextRow {
            task: n.task,
            event: n.event,
            project: n.project,
            tag: n.tag,
            question: n.question,
            change: n.change,
            series: n.series,
        }
    }

    pub fn ids(self) -> NextIds {
        NextIds {
            task: self.task,
            event: self.event,
            project: self.project,
            tag: self.tag,
            question: self.question,
            change: self.change,
            series: self.series,
        }
    }
}
