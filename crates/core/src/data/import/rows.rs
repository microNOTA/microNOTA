// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A checked task, event or question of the data file as the journal's row: the plan has resolved the ids, the project, the tags and
//! the source; this only changes the shape. The file passed `check`, so a text that does not
//! convert is a fault of the caller (`MergeError::Invalid`), never a guess.

use super::merge::MergeError;
use super::CheckedTask;
use crate::agenda::journal::{
    ChangeKindRow, EndRow, EventRow, ItemRow, OriginRow, PendingRow, QuestionRow, ReminderRow,
    ReminderSpecRow, ReminderStateRow, RuleRow, SeriesRow, SourceRow, TaskRow, WhenRow,
};
use crate::outlet::wire::text::parse_utc;
use crate::outlet::wire::{
    ChangeKind, DateOrigin, Day, End, EventRecord, ItemKind, ItemSource, PendingKind,
    QuestionRecord, Reminder, ReminderState, Rule, When,
};

type R<T> = Result<T, MergeError>;

fn instant(text: &str) -> R<i64> {
    parse_utc(text).map(|t| t.get()).ok_or(MergeError::Invalid)
}

fn origin(o: DateOrigin) -> OriginRow {
    match o {
        DateOrigin::Explicit => OriginRow::Explicit,
        DateOrigin::Relative => OriginRow::Relative,
        DateOrigin::Unknown => OriginRow::Unknown,
    }
}

fn weekday(d: Day) -> u8 {
    match d {
        Day::Mon => 0,
        Day::Tue => 1,
        Day::Wed => 2,
        Day::Thu => 3,
        Day::Fri => 4,
        Day::Sat => 5,
        Day::Sun => 6,
    }
}

/// The rule as the row the agenda writes it: weekdays in the week's order, each once.
pub(super) fn rule_of(rule: &Rule) -> RuleRow {
    match rule {
        Rule::Days { n } => RuleRow::Days(*n),
        Rule::Weeks { n, weekdays } => {
            let mut days: Vec<u8> = weekdays.iter().map(|d| weekday(*d)).collect();
            crate::sorted::ordered(&mut days);
            days.dedup();
            RuleRow::Weeks {
                n: *n,
                weekdays: days,
            }
        }
        Rule::MonthDay { day } => RuleRow::MonthDay(*day),
    }
}

fn when_row(w: &When) -> WhenRow {
    WhenRow {
        date: w.date.clone(),
        time: w.time.clone(),
        zone: w.zone.clone(),
    }
}

fn reminder_row(r: &Reminder) -> R<ReminderRow> {
    let spec = match (&r.at, r.before) {
        (Some(at), None) => ReminderSpecRow::At(when_row(at)),
        (None, Some(minutes)) => ReminderSpecRow::Before(minutes),
        _ => return Err(MergeError::Invalid),
    };
    let state = match r.state {
        ReminderState::Pending => ReminderStateRow::Pending,
        ReminderState::Snoozed => {
            let until = r.until.as_deref().ok_or(MergeError::Invalid)?;
            ReminderStateRow::Snoozed(instant(until)?)
        }
        ReminderState::Dismissed => ReminderStateRow::Dismissed,
        ReminderState::Alerted => ReminderStateRow::Alerted,
        ReminderState::Missed => ReminderStateRow::Missed,
    };
    Ok(ReminderRow {
        spec,
        state,
        o: false,
    })
}

fn reminder_rows(all: &[Reminder]) -> R<Vec<ReminderRow>> {
    all.iter().map(reminder_row).collect()
}

/// What the plan decided about a row's place in the agenda.
pub(super) struct Place {
    pub id: u32,
    pub project: u32,
    pub tags: Vec<u32>,
    pub source: SourceRow,
    pub series: Option<SeriesRow>,
}

/// A task of the file as the row `place` says. `created` is the file's unless the plan keeps the
/// list's own.
pub(super) fn task_row(t: &CheckedTask, place: Place, created: Option<i64>) -> R<TaskRow> {
    let r = &t.record;
    let (due_date, due_time, zone) = match &r.due {
        Some(w) => (Some(w.date.clone()), w.time.clone(), Some(w.zone.clone())),
        None => (None, None, None),
    };
    Ok(TaskRow {
        id: place.id,
        body: crate::agenda::journal::BodyRow {
            title: r.title.clone(),
            description: r.description.clone(),
            project_id: place.project,
            labels: place.tags,
            priority: r.priority,
            due_date,
            due_time,
            zone,
            date_phrase: r.date_phrase.clone(),
            date_origin: origin(r.date_origin),
            reminders: reminder_rows(&r.reminders)?,
        },
        done: r.done,
        done_at: r.done_at.as_deref().map(instant).transpose()?,
        series: place.series,
        source: place.source,
        created: match created {
            Some(kept) => kept,
            None => instant(&r.created)?,
        },
        changed: instant(&r.changed)?,
        remote_id: r.reference.clone().unwrap_or_default(),
        link: None,
    })
}

/// An event of the file with the id and source the plan decided.
pub(super) fn event_row(
    e: &EventRecord,
    id: u32,
    source: SourceRow,
    created: Option<i64>,
) -> R<EventRow> {
    let (start_date, start_time, zone) = match &e.start {
        Some(w) => (Some(w.date.clone()), w.time.clone(), Some(w.zone.clone())),
        None => (None, None, None),
    };
    let end = match &e.end {
        None => EndRow::Point,
        Some(End::Until { date, time }) => EndRow::Until {
            date: date.clone(),
            time: time.clone(),
        },
        Some(End::Minutes(minutes)) => EndRow::Length(*minutes),
    };
    Ok(EventRow {
        id,
        title: e.title.clone(),
        start_date,
        start_time,
        zone,
        end,
        place: e.place.clone(),
        people: e.people.clone(),
        notes: e.notes.clone(),
        reminders: reminder_rows(&e.reminders)?,
        date_phrase: e.date_phrase.clone(),
        date_origin: origin(e.date_origin),
        source,
        created: match created {
            Some(kept) => kept,
            None => instant(&e.created)?,
        },
        changed: instant(&e.changed)?,
        remote_id: e.reference.clone().unwrap_or_default(),
        link: None,
    })
}

fn item_row(at: crate::outlet::wire::ItemRef) -> ItemRow {
    match at.kind {
        ItemKind::Task => ItemRow::Task(at.id),
        ItemKind::Event => ItemRow::Event(at.id),
    }
}

/// How a source of the file reads here: a memo's number only where the file is this device's own
/// and the recording is still on the card, else the memo is gone (the memos are not imported).
pub(super) fn source_row(source: ItemSource, own_memo: impl Fn(u32) -> bool) -> SourceRow {
    match source {
        ItemSource::Page => SourceRow::Page,
        ItemSource::Memo { memo } if own_memo(memo) => SourceRow::Memo(memo),
        ItemSource::Memo { .. } | ItemSource::Deleted => SourceRow::Deleted,
    }
}

/// A waiting question as the row a restore writes, where the file holds enough of it: a reminder
/// for an item, or a done, reopen or delete of one of the candidates. A reschedule and a series
/// keep what they will do (the new date, the rule) out of the data file, so they are not restored
/// (`Ok(None)`), nor is the small hours' day question.
pub(super) fn question_row(q: &QuestionRecord) -> R<Option<QuestionRow>> {
    let pending = match q.pending.kind {
        PendingKind::Reminder => match q.pending.item {
            Some(item) => PendingRow::Reminder {
                item: item_row(item),
                phrase: q.pending.phrase.clone(),
            },
            None => return Ok(None),
        },
        PendingKind::Change => {
            let kind = match q.pending.change {
                Some(ChangeKind::Done) => ChangeKindRow::Done,
                Some(ChangeKind::Reopen) => ChangeKindRow::Reopen,
                Some(ChangeKind::Delete) => ChangeKindRow::Delete,
                Some(ChangeKind::Reschedule) | None => return Ok(None),
            };
            PendingRow::Change {
                kind,
                phrase: q.pending.phrase.clone(),
                new_date: None,
                new_clock: None,
                origin: OriginRow::Unknown,
            }
        }
        PendingKind::Series | PendingKind::Day => return Ok(None),
    };
    Ok(Some(QuestionRow {
        id: q.id,
        memo: q.memo,
        text: q.text.clone(),
        pending,
        candidates: q.candidates.iter().copied().map(item_row).collect(),
        answer: None,
        asked: instant(&q.asked)?,
        moment: q.moment.as_deref().map(instant).transpose()?,
    }))
}
