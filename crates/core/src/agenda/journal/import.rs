// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rows back into records: `check` (pure: does the row hold a value the agenda can store?) and
//! `build` (pushes the row's texts and lists into the agenda and returns the `Copy` record).
//!
//! A row that passes `check` builds without failing for its own content; what depends on the
//! agenda's state (capacity, ids, targets) is `apply`'s `validate`.

use super::wire::{
    BodyRow, ChangeKindRow, ChangeRow, DayWordRow, EndRow, EventRow, FieldsRow, GoneRow, ItemRow,
    LinkRow, LinkSetRow, MemoRow, MoreRow, OriginRow, PendRow, PendingRow, ProjectRow, QuestionRow,
    ReminderAddRow, ReminderRow, ReminderSpecRow, ReminderStateRow, RuleRow, SeriesRow, SourceRow,
    SubjectRow, TagRow, TaskRow, UsageRow, WhatRow, WhenRow, WholeRow,
};
use super::Error;
use crate::agenda::arena::{Id, List, TextRef};
use crate::agenda::model::LEGS_MAX;
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind, ChangeRecord, DayWord, End, Event, EventId, Fields, ItemRef,
    KeptItem, MemoRecord, Origin, Part, Pending, ProjectId, Question, QuestionId, Reminder,
    ReminderSpec, ReminderState, SeriesId, Source, TagId, Task, TaskBody, TaskId, When,
};
use crate::agenda::series::{Rule, WeekdaySet};
use crate::connect::{Epoch, Gone, Link, Pending as CreatePending, Slot, Subject, What, LINK_MAX};
use crate::date::{CivilDate, Clock};
use crate::params::P_ALIASES_MAX;
use crate::recording::RecordingId;
use crate::time::{UnixSecs, Weekday};

type R<T> = Result<T, Error>;

/// The longest text or list a reference can hold.
const MAX: usize = u16::MAX as usize;

pub(super) fn text_fits(s: &str) -> R<()> {
    if s.len() > MAX {
        return Err(Error::Bad);
    }
    Ok(())
}

fn fits_all(rows: &[String]) -> R<()> {
    if rows.len() > MAX {
        return Err(Error::Bad);
    }
    rows.iter().try_for_each(|s| text_fits(s))
}

fn secs(t: i64) -> UnixSecs {
    UnixSecs::new(t)
}

fn date(s: &str) -> R<CivilDate> {
    CivilDate::parse(s).ok_or(Error::Bad)
}

fn clock(s: &str) -> R<Clock> {
    Clock::parse(s).ok_or(Error::Bad)
}

fn opt_clock(s: &Option<String>) -> R<Option<Clock>> {
    s.as_deref().map(clock).transpose()
}

fn id<T: Id>(raw: u32, make: impl Fn(u32) -> Option<T>) -> R<T> {
    make(raw).ok_or(Error::Bad)
}

pub(super) fn task_id(raw: u32) -> R<TaskId> {
    id(raw, TaskId::new)
}

pub(super) fn event_id(raw: u32) -> R<EventId> {
    id(raw, EventId::new)
}

pub(super) fn project_id(raw: u32) -> R<ProjectId> {
    id(raw, ProjectId::new)
}

pub(super) fn tag_id(raw: u32) -> R<TagId> {
    id(raw, TagId::new)
}

pub(super) fn question_id(raw: u32) -> R<QuestionId> {
    id(raw, QuestionId::new)
}

pub(super) fn change_id(raw: u32) -> R<ChangeId> {
    id(raw, ChangeId::new)
}

pub(super) fn recording(raw: u32) -> R<RecordingId> {
    RecordingId::new(raw).ok_or(Error::Bad)
}

pub(super) fn item(i: ItemRow) -> R<ItemRef> {
    Ok(match i {
        ItemRow::Task(raw) => ItemRef::Task(task_id(raw)?),
        ItemRow::Event(raw) => ItemRef::Event(event_id(raw)?),
    })
}

fn origin(o: OriginRow) -> Origin {
    match o {
        OriginRow::Explicit => Origin::Explicit,
        OriginRow::Relative => Origin::Relative,
        OriginRow::Unknown => Origin::Unknown,
    }
}

fn source(s: SourceRow) -> R<Source> {
    Ok(match s {
        SourceRow::Page => Source::Page,
        SourceRow::Memo(n) => Source::Memo(recording(n)?),
        SourceRow::Deleted => Source::Deleted,
    })
}

fn rule(r: &RuleRow) -> R<Rule> {
    Ok(match r {
        RuleRow::Days(n) => Rule::Days(*n),
        RuleRow::Weeks { n, weekdays } => {
            let mut set = WeekdaySet::EMPTY;
            for day in weekdays {
                set = set.with(*Weekday::ALL.get(usize::from(*day)).ok_or(Error::Bad)?);
            }
            Rule::Weeks {
                n: *n,
                weekdays: set,
            }
        }
        RuleRow::MonthDay(d) => Rule::MonthDay(*d),
    })
}

fn kind(k: ChangeKindRow) -> ChangeKind {
    match k {
        ChangeKindRow::Done => ChangeKind::Done,
        ChangeKindRow::Reopen => ChangeKind::Reopen,
        ChangeKindRow::RescheduleTask => ChangeKind::RescheduleTask,
        ChangeKindRow::RescheduleEvent => ChangeKind::RescheduleEvent,
        ChangeKindRow::Delete => ChangeKind::Delete,
    }
}

fn end(e: &EndRow) -> R<End> {
    Ok(match e {
        EndRow::Point => End::Point,
        EndRow::Until { date: d, time } => End::Until {
            date: date(d)?,
            clock: opt_clock(time)?,
        },
        EndRow::Length(minutes) => End::Length(*minutes),
    })
}

/// A date with its zone: no date means no time and no zone either.
fn flat_check(date_s: &Option<String>, time: &Option<String>, zone: &Option<String>) -> R<()> {
    match (date_s, time, zone) {
        (None, None, _) => Ok(()),
        (Some(d), time, Some(zone)) if !zone.is_empty() => {
            date(d)?;
            opt_clock(time)?;
            text_fits(zone)
        }
        _ => Err(Error::Bad),
    }
}

fn flat_build(
    a: &mut Agenda,
    date_s: &Option<String>,
    time: &Option<String>,
    zone: &Option<String>,
) -> R<Option<When>> {
    flat_check(date_s, time, zone)?;
    let (Some(d), Some(zone)) = (date_s, zone) else {
        return Ok(None);
    };
    Ok(Some(When {
        date: date(d)?,
        clock: opt_clock(time)?,
        zone: a.intern_zone(zone)?,
    }))
}

impl WhenRow {
    fn check(&self) -> R<()> {
        flat_check(
            &Some(self.date.clone()),
            &self.time,
            &Some(self.zone.clone()),
        )
    }

    fn build(&self, a: &mut Agenda) -> R<When> {
        self.check()?;
        Ok(When {
            date: date(&self.date)?,
            clock: opt_clock(&self.time)?,
            zone: a.intern_zone(&self.zone)?,
        })
    }
}

fn opt_when(a: &mut Agenda, w: &Option<WhenRow>) -> R<Option<When>> {
    w.as_ref().map(|w| w.build(a)).transpose()
}

impl ReminderRow {
    fn check(&self) -> R<()> {
        match &self.spec {
            ReminderSpecRow::At(w) if w.time.is_some() => w.check(),
            ReminderSpecRow::At(_) => Err(Error::Bad),
            ReminderSpecRow::Before(_) => Ok(()),
        }
    }

    fn build(&self, a: &mut Agenda) -> R<Reminder> {
        self.check()?;
        let spec = match &self.spec {
            ReminderSpecRow::At(w) => ReminderSpec::At {
                date: date(&w.date)?,
                clock: opt_clock(&w.time)?.ok_or(Error::Bad)?,
                zone: a.intern_zone(&w.zone)?,
            },
            ReminderSpecRow::Before(minutes) => ReminderSpec::Before(*minutes),
        };
        Ok(Reminder {
            spec,
            state: reminder_state(self.state),
            other: self.o,
        })
    }
}

pub(super) fn slot(c: u8) -> R<Slot> {
    Slot::from_number(c).ok_or(Error::Bad)
}

/// A link's text is one to `K_CONN_LINK_MAX` bytes together, and it has an id (a longer link is the
/// item's *not synced*: the maker does not write it).
pub(super) fn link_text_fits(id: &str, parts: [&str; 3]) -> R<()> {
    let total = id.len() + parts.iter().map(|p| p.len()).sum::<usize>();
    if id.is_empty() || total > LINK_MAX {
        return Err(Error::Bad);
    }
    Ok(())
}

pub(super) fn make_link(
    a: &mut Agenda,
    (slot, epoch): (Slot, Epoch),
    (id, version, href, occ): (&str, &str, &str, &str),
    ds: i64,
) -> R<Link> {
    link_text_fits(id, [version, href, occ])?;
    Ok(Link {
        slot,
        epoch,
        id: a.add_text(id)?,
        version: a.add_text(version)?,
        ds: secs(ds),
        href: a.add_text(href)?,
        occ: a.add_text(occ)?,
    })
}

impl LinkRow {
    /// The row is the right connection's for an item of kind `what`, and its text fits.
    pub(super) fn check(&self, what: What) -> R<()> {
        if slot(self.c)? != what.slot() {
            return Err(Error::Bad);
        }
        link_text_fits(&self.id, [&self.v, &self.h, &self.o])
    }

    pub(super) fn build(&self, a: &mut Agenda, what: What) -> R<Link> {
        self.check(what)?;
        let text = (&*self.id, &*self.v, &*self.h, &*self.o);
        make_link(a, (slot(self.c)?, self.e), text, self.ds)
    }
}

fn opt_link_check(link: &Option<LinkRow>, what: What) -> R<()> {
    link.as_ref().map_or(Ok(()), |l| l.check(what))
}

pub(super) fn opt_link(a: &mut Agenda, link: &Option<LinkRow>, what: What) -> R<Option<Link>> {
    link.as_ref().map(|l| l.build(a, what)).transpose()
}

impl LinkSetRow {
    pub(super) fn check(&self, c: u8) -> R<()> {
        let want = match self.subject {
            SubjectRow::Event(_) => Slot::Cal,
            SubjectRow::Task(_) | SubjectRow::Project(_) => Slot::Task,
        };
        if slot(c)? != want {
            return Err(Error::Bad);
        }
        link_text_fits(&self.id, [&self.v, &self.h, &self.o])?;
        self.subject()?;
        Ok(())
    }

    pub(super) fn subject(&self) -> R<Subject> {
        Ok(match self.subject {
            SubjectRow::Task(raw) => Subject::Task(task_id(raw)?),
            SubjectRow::Event(raw) => Subject::Event(event_id(raw)?),
            SubjectRow::Project(raw) => Subject::Project(project_id(raw)?),
        })
    }

    pub(super) fn build(&self, a: &mut Agenda, c: u8, e: Epoch) -> R<(Subject, Link)> {
        self.check(c)?;
        let text = (&*self.id, &*self.v, &*self.h, &*self.o);
        Ok((self.subject()?, make_link(a, (slot(c)?, e), text, self.ds)?))
    }
}

impl GoneRow {
    pub(super) fn check(&self) -> R<()> {
        let what = what_of(self.w);
        if slot(self.c)? != what.slot() {
            return Err(Error::Bad);
        }
        link_text_fits(&self.id, [&self.v, &self.h, &self.o])?;
        text_fits(&self.l)
    }

    pub(super) fn build(&self, a: &mut Agenda) -> R<Gone> {
        self.check()?;
        Ok(Gone {
            slot: slot(self.c)?,
            epoch: self.e,
            what: what_of(self.w),
            id: a.add_text(&self.id)?,
            version: a.add_text(&self.v)?,
            href: a.add_text(&self.h)?,
            occ: a.add_text(&self.o)?,
            list: a.add_text(&self.l)?,
            at: secs(self.at),
        })
    }
}

fn what_of(w: WhatRow) -> What {
    match w {
        WhatRow::Task => What::Task,
        WhatRow::Event => What::Event,
        WhatRow::Project => What::Project,
    }
}

impl PendRow {
    pub(super) fn build(&self) -> R<CreatePending> {
        Ok(CreatePending {
            slot: slot(self.c)?,
            epoch: self.e,
            task: task_id(self.task)?,
            at: secs(self.at),
        })
    }
}

impl ReminderAddRow {
    pub(super) fn check(&self) -> R<()> {
        item(self.item)?;
        self.reminder.check()
    }

    /// The item, the reminder to add to it and the stamp the item takes.
    pub(super) fn build(&self, a: &mut Agenda) -> R<(ItemRef, Reminder, UnixSecs)> {
        self.check()?;
        Ok((item(self.item)?, self.reminder.build(a)?, secs(self.stamp)))
    }
}

pub(super) fn reminder_state(s: ReminderStateRow) -> ReminderState {
    match s {
        ReminderStateRow::Pending => ReminderState::Pending,
        ReminderStateRow::Snoozed(t) => ReminderState::Snoozed(secs(t)),
        ReminderStateRow::Dismissed => ReminderState::Dismissed,
        ReminderStateRow::Alerted => ReminderState::Alerted,
        ReminderStateRow::Missed => ReminderState::Missed,
    }
}

fn reminders_check(rows: &[ReminderRow]) -> R<()> {
    if rows.len() > MAX {
        return Err(Error::Bad);
    }
    rows.iter().try_for_each(ReminderRow::check)
}

fn reminders_build(a: &mut Agenda, rows: &[ReminderRow]) -> R<List<Reminder>> {
    let list = rows
        .iter()
        .map(|r| r.build(a))
        .collect::<R<Vec<Reminder>>>()?;
    Ok(a.add_reminders(&list)?)
}

fn texts_build(a: &mut Agenda, rows: &[String]) -> R<List<TextRef>> {
    fits_all(rows)?;
    let texts: Vec<&str> = rows.iter().map(String::as_str).collect();
    Ok(a.add_texts(&texts)?)
}

fn ids_build<T: Id>(a: &mut Agenda, raws: &[u32], make: impl Fn(u32) -> R<T>) -> R<List<T>> {
    if raws.len() > MAX {
        return Err(Error::Bad);
    }
    let ids = raws.iter().map(|raw| make(*raw)).collect::<R<Vec<T>>>()?;
    Ok(a.add_ids(&ids)?)
}

impl BodyRow {
    pub(super) fn check(&self) -> R<()> {
        text_fits(&self.title)?;
        text_fits(&self.description)?;
        text_fits(&self.date_phrase)?;
        project_id(self.project_id)?;
        self.labels.iter().try_for_each(|t| tag_id(*t).map(drop))?;
        if self.labels.len() > MAX || self.priority > 5 {
            return Err(Error::Bad);
        }
        flat_check(&self.due_date, &self.due_time, &self.zone)?;
        reminders_check(&self.reminders)
    }

    pub(super) fn build(&self, a: &mut Agenda) -> R<TaskBody> {
        self.check()?;
        Ok(TaskBody {
            title: a.add_text(&self.title)?,
            description: a.add_text(&self.description)?,
            project: project_id(self.project_id)?,
            tags: ids_build(a, &self.labels, tag_id)?,
            priority: self.priority,
            due: flat_build(a, &self.due_date, &self.due_time, &self.zone)?,
            date_phrase: a.add_text(&self.date_phrase)?,
            date_origin: origin(self.date_origin),
            reminders: reminders_build(a, &self.reminders)?,
        })
    }
}

impl SeriesRow {
    fn check(&self) -> R<()> {
        SeriesId::new(self.id).ok_or(Error::Bad)?;
        rule(&self.rule).map(drop)
    }
}

impl TaskRow {
    pub(super) fn check(&self) -> R<()> {
        task_id(self.id)?;
        self.body.check()?;
        source(self.source)?;
        text_fits(&self.remote_id)?;
        opt_link_check(&self.link, What::Task)?;
        self.series.as_ref().map_or(Ok(()), SeriesRow::check)
    }

    pub(super) fn build(&self, a: &mut Agenda) -> R<Task> {
        self.check()?;
        let series = match &self.series {
            Some(s) => Some(crate::agenda::model::Series {
                id: SeriesId::new(s.id).ok_or(Error::Bad)?,
                rule: rule(&s.rule)?,
            }),
            None => None,
        };
        Ok(Task {
            id: task_id(self.id)?,
            body: self.body.build(a)?,
            done: self.done,
            done_at: self.done_at.map(secs),
            series,
            source: source(self.source)?,
            created: secs(self.created),
            changed: secs(self.changed),
            remote_id: a.add_text(&self.remote_id)?,
            link: opt_link(a, &self.link, What::Task)?,
        })
    }
}

impl EventRow {
    pub(super) fn check(&self) -> R<()> {
        event_id(self.id)?;
        text_fits(&self.title)?;
        text_fits(&self.place)?;
        text_fits(&self.notes)?;
        text_fits(&self.date_phrase)?;
        text_fits(&self.remote_id)?;
        fits_all(&self.people)?;
        flat_check(&self.start_date, &self.start_time, &self.zone)?;
        end(&self.end)?;
        source(self.source)?;
        opt_link_check(&self.link, What::Event)?;
        reminders_check(&self.reminders)
    }

    pub(super) fn build(&self, a: &mut Agenda) -> R<Event> {
        self.check()?;
        Ok(Event {
            id: event_id(self.id)?,
            title: a.add_text(&self.title)?,
            start: flat_build(a, &self.start_date, &self.start_time, &self.zone)?,
            end: end(&self.end)?,
            place: a.add_text(&self.place)?,
            people: texts_build(a, &self.people)?,
            notes: a.add_text(&self.notes)?,
            reminders: reminders_build(a, &self.reminders)?,
            date_phrase: a.add_text(&self.date_phrase)?,
            date_origin: origin(self.date_origin),
            source: source(self.source)?,
            created: secs(self.created),
            changed: secs(self.changed),
            remote_id: a.add_text(&self.remote_id)?,
            link: opt_link(a, &self.link, What::Event)?,
        })
    }
}

impl ProjectRow {
    pub(super) fn check(&self) -> R<()> {
        project_id(self.id)?;
        text_fits(&self.title)?;
        text_fits(&self.description)?;
        self.aliases_ok()?;
        opt_link_check(&self.link, What::Project)?;
        if let Some(parent) = self.parent {
            let parent = project_id(parent)?;
            if parent == ProjectId::INBOX
                || parent.get() == self.id
                || self.id == ProjectId::INBOX.get()
            {
                return Err(Error::Bad);
            }
        }
        // The name key is pushed as well.
        text_fits(&crate::normalise::key(&self.title))
    }

    /// At most `P_ALIASES_MAX` aliases that fit, none empty (apart from case, spaces and accents),
    /// none repeated or the title's own.
    fn aliases_ok(&self) -> R<()> {
        if self.aliases.len() > P_ALIASES_MAX {
            return Err(Error::Bad);
        }
        let mut keys = vec![crate::normalise::key(&self.title)];
        for alias in &self.aliases {
            text_fits(alias)?;
            let key = crate::normalise::key(alias);
            if key.is_empty() || keys.contains(&key) {
                return Err(Error::Bad);
            }
            keys.push(key);
        }
        Ok(())
    }
}

impl TagRow {
    pub(super) fn check(&self) -> R<()> {
        tag_id(self.id)?;
        text_fits(&self.title)?;
        text_fits(&crate::normalise::key(&self.title))
    }
}

impl MemoRow {
    pub(super) fn check(&self) -> R<()> {
        recording(self.memo)?;
        text_fits(&self.title)?;
        text_fits(&self.model)?;
        fits_all(&self.summary)?;
        fits_all(&self.people)?;
        fits_all(&self.notes)?;
        for list in [
            &self.labels,
            &self.projects,
            &self.tasks,
            &self.events,
            &self.changes,
        ] {
            if list.len() > MAX || list.contains(&0) {
                return Err(Error::Bad);
            }
        }
        Ok(())
    }

    pub(super) fn build(&self, a: &mut Agenda) -> R<MemoRecord> {
        self.check()?;
        Ok(MemoRecord {
            memo: recording(self.memo)?,
            title: a.add_text(&self.title)?,
            summary: texts_build(a, &self.summary)?,
            tags: ids_build(a, &self.labels, tag_id)?,
            people: texts_build(a, &self.people)?,
            projects: ids_build(a, &self.projects, project_id)?,
            tasks: ids_build(a, &self.tasks, task_id)?,
            events: ids_build(a, &self.events, event_id)?,
            changes: ids_build(a, &self.changes, change_id)?,
            notes: texts_build(a, &self.notes)?,
            model: a.intern_model(&self.model)?,
            schema: self.schema,
            at: secs(self.at),
            usage: self.usage.as_ref().map(UsageRow::to_memo_usage),
        })
    }
}

impl FieldsRow {
    fn check(&self) -> R<()> {
        match self {
            FieldsRow::Done { .. } => Ok(()),
            FieldsRow::Due(w) => w.as_ref().map_or(Ok(()), WhenRow::check),
            FieldsRow::Span { start, end: e } => {
                end(e)?;
                start.as_ref().map_or(Ok(()), WhenRow::check)
            }
            FieldsRow::Whole(whole) => match &**whole {
                WholeRow::Task(t) => t.check(),
                WholeRow::Event(e) => e.check(),
            },
            FieldsRow::Gone(true) => Ok(()),
            FieldsRow::Gone(false) => Err(Error::Bad),
        }
    }

    fn build(&self, a: &mut Agenda) -> R<Fields> {
        self.check()?;
        Ok(match self {
            FieldsRow::Done { done, done_at } => Fields::Done {
                done: *done,
                done_at: done_at.map(secs),
            },
            FieldsRow::Due(w) => Fields::Due(opt_when(a, w)?),
            FieldsRow::Span { start, end: e } => Fields::Span {
                start: opt_when(a, start)?,
                end: end(e)?,
            },
            // The item itself is built by `ChangeRow::build` into the agenda's `Kept`.
            FieldsRow::Whole(_) => Fields::Whole,
            FieldsRow::Gone(_) => Fields::Gone,
        })
    }
}

impl MoreRow {
    fn check(&self) -> R<()> {
        item(self.item)?;
        self.before.check()?;
        self.after.check()
    }
}

impl FieldsRow {
    /// A delete's `before` holds the item it took out: it becomes the kept item.
    fn kept(&self, a: &mut Agenda) -> R<Option<KeptItem>> {
        Ok(match self {
            FieldsRow::Whole(whole) => Some(match &**whole {
                WholeRow::Task(t) => KeptItem::Task(t.build(a)?),
                WholeRow::Event(e) => KeptItem::Event(e.build(a)?),
            }),
            _ => None,
        })
    }
}

impl ChangeRow {
    pub(super) fn check(&self) -> R<()> {
        change_id(self.id)?;
        recording(self.memo)?;
        item(self.item)?;
        text_fits(&self.title)?;
        text_fits(&self.phrase)?;
        self.before.check()?;
        self.after.check()?;
        if self.more.len() >= LEGS_MAX {
            return Err(Error::Bad);
        }
        self.more.iter().try_for_each(MoreRow::check)
    }

    /// The record, with every further item and, for a delete, the items it took out, stored in
    /// the agenda. The record stays `Copy`; the parts are read back with [`Agenda::parts`].
    pub(super) fn store(&self, a: &mut Agenda) -> R<ChangeRecord> {
        self.check()?;
        let kept = self.before.kept(a)?;
        let record = ChangeRecord {
            id: change_id(self.id)?,
            memo: recording(self.memo)?,
            kind: kind(self.kind),
            item: item(self.item)?,
            title: a.add_text(&self.title)?,
            phrase: a.add_text(&self.phrase)?,
            before: self.before.build(a)?,
            after: self.after.build(a)?,
            at: secs(self.at),
            stamp: secs(self.stamp),
            undone: self.undone,
        };
        a.restore_change(record, kept)?;
        for (more, index) in self.more.iter().zip(1u8..) {
            let kept = more.before.kept(a)?;
            let part = Part {
                change: record.id,
                index,
                item: item(more.item)?,
                before: more.before.build(a)?,
                after: more.after.build(a)?,
                stamp: secs(more.stamp),
            };
            a.restore_part(part, kept)?;
        }
        Ok(record)
    }
}

impl PendingRow {
    fn check(&self) -> R<()> {
        match self {
            PendingRow::Change {
                phrase,
                new_date,
                new_clock,
                ..
            } => {
                text_fits(phrase)?;
                new_date.as_deref().map(date).transpose()?;
                opt_clock(new_clock).map(drop)
            }
            PendingRow::Series { task, rule: r } => {
                task.check()?;
                r.as_ref().map_or(Ok(()), |r| rule(r).map(drop))
            }
            PendingRow::Reminder { item: i, phrase } => {
                item(*i)?;
                text_fits(phrase)
            }
            PendingRow::Day { began, other, .. } => {
                let (began, other) = (date(began)?, date(other)?);
                if began.add_days(1) == Some(other) {
                    Ok(())
                } else {
                    Err(Error::Bad)
                }
            }
        }
    }

    fn build(&self, a: &mut Agenda) -> R<Pending> {
        self.check()?;
        Ok(match self {
            PendingRow::Change {
                kind: k,
                phrase,
                new_date,
                new_clock,
                origin: o,
            } => Pending::Change {
                kind: kind(*k),
                phrase: a.add_text(phrase)?,
                new_date: new_date.as_deref().map(date).transpose()?,
                new_clock: opt_clock(new_clock)?,
                origin: origin(*o),
            },
            PendingRow::Series { task, rule: r } => Pending::Series {
                task: task.build(a)?,
                rule: r.as_ref().map(rule).transpose()?,
            },
            PendingRow::Reminder { item: i, phrase } => Pending::Reminder {
                item: item(*i)?,
                phrase: a.add_text(phrase)?,
            },
            PendingRow::Day { word, began, other } => Pending::Day {
                word: match word {
                    DayWordRow::Tomorrow => DayWord::Tomorrow,
                    DayWordRow::DayAfter => DayWord::DayAfter,
                },
                began: date(began)?,
                other: date(other)?,
            },
        })
    }
}

impl QuestionRow {
    pub(super) fn check(&self) -> R<()> {
        question_id(self.id)?;
        recording(self.memo)?;
        text_fits(&self.text)?;
        self.pending.check()?;
        self.candidates
            .iter()
            .try_for_each(|c| item(*c).map(drop))?;
        self.answer.map(recording).transpose()?;
        if self.candidates.len() > MAX {
            return Err(Error::Bad);
        }
        Ok(())
    }

    pub(super) fn build(&self, a: &mut Agenda) -> R<Question> {
        self.check()?;
        let candidates = self
            .candidates
            .iter()
            .map(|c| item(*c))
            .collect::<R<Vec<ItemRef>>>()?;
        Ok(Question {
            id: question_id(self.id)?,
            memo: recording(self.memo)?,
            text: a.add_text(&self.text)?,
            pending: self.pending.build(a)?,
            candidates: a.add_items(&candidates)?,
            answer: self.answer.map(recording).transpose()?,
            asked: secs(self.asked),
            moment: self.moment.map(secs),
        })
    }
}
