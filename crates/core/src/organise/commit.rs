// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A finished memo as one journal record.
//!
//! [`build`] turns the organiser's [`Commit`] (the checked round-1 answer and the verdict on each
//! change) into an [`Op::Commit`]: the memo's result, the projects and tags it names that do not
//! exist yet, its tasks and events, the changes it applies and the questions it raises, with the ids
//! the agenda will hand out. It reads the agenda **as it is now** and changes nothing: the app
//! validates the record, appends it, and only then applies it, so a power cut leaves the
//! whole result or none. A new project the memo put under an existing top-level one is
//! made with that parent.
//!
//! The check ran when the answer arrived, against what the agenda held then; an older memo may have
//! committed since. So names are resolved by [`normalise::key`] against the agenda here (a project
//! that is new in the check but exists now is the existing one), every change is planned against the
//! item as it is now (a gone item is *not found*, an item already as asked is noted), and the caps
//! of questions are taken from [`question::room`]. What does not fit `P_CAPACITY` is refused whole by
//! `validate`, and the organiser treats that as a failed commit.
//!
//! An item the memo names that the agenda holds already is not made again: an
//! open task equal in [`normalise::key`] of its title and in due date (or both without), an event
//! equal in title key and start. Items of the same memo count too, and the memo says
//! `Already on the list: <title>`. A done task never blocks a new one; a repeating task's
//! instances are made as ever.
//!
//! The words are the user's: nothing here is logged, and the lines it adds to the memo's notes are
//! short English sentences that quote at most [`SUBJECT_MAX`] characters of the speaker's phrase.
//!
//! `Builder::task_once`, `listed_task` and `listed_event` do the duplicate rule; the note is
//! `agenda::model::NOTE_ALREADY_LISTED`, a plain note line (no card format change), shown in the
//! workbench's summary panel, and an item not made answers to the id of the one on the list (its
//! reminder question points there).

use crate::agenda::arena::{Id, TextRef};
use crate::agenda::change::{records_for, Change, Refused};
use crate::agenda::journal::{
    rule_row, BodyRow, ChangeKindRow, ChangeRow, DayWordRow, EndRow, EventRow, FieldsRow, ItemRow,
    MemoRow, Op, OriginRow, Outcome, PendingRow, ProjectRow, QuestionRow, ReminderRow,
    ReminderSpecRow, ReminderStateRow, SeriesRow, SourceRow, TagRow, TaskRow, UsageRow, WhenRow,
};
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind as ModelKind, DayWord, ItemRef, NextIds, ProjectId, Sym,
    NOTE_ALREADY_LISTED,
};
use crate::agenda::question::room;
use crate::date::{to_utc, CivilDate, Clock};
use crate::normalise;
use crate::organise::answer::check::{
    ChangeItem, Checked, EventEnd, EventItem, ItemRef as DraftItem, NameRef, Note, NoteKind,
    Pending as DraftPending, QuestionDraft, ReminderSpec, TaskItem,
};
use crate::organise::resolve::{Resolved, Verdict};
use crate::organise::rounds::Commit;
use crate::organise::schema::{ChangeKind, DateOrigin};
use crate::params::K_ORG_SCHEMA;
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::usage::{Audio, MemoUsage};

/// Longest quote of the speaker's words in a note.
const SUBJECT_MAX: usize = 40;

/// What a record needs besides the commit: the time and the zone of the device.
#[derive(Debug, Clone, Copy)]
pub struct BuildEnv<'a> {
    /// `None` where the clock is not set: stamps step up from 0 and `done_at` stays empty.
    pub now: Option<UnixSecs>,
    /// The device's zone name, the zone every new date is meant in.
    pub zone: &'a str,
    pub rule: &'a TzRule,
    /// The model that made the answer.
    pub model: &'a str,
    /// The audio the memo's transcription counted (its `.TXS`), for the result's usage; `None`
    /// where the line does not say (a transcript from before version 2).
    pub audio: Option<Audio>,
}

/// The journal record for `commit` against `agenda`.
pub fn build(agenda: &Agenda, commit: &Commit, env: &BuildEnv) -> Op {
    let mut b = Builder::new(agenda, commit, env);
    let checked = &commit.result;
    let projects: Vec<u32> = checked.projects.iter().map(|p| b.project(p)).collect();
    let labels: Vec<u32> = checked.tags.iter().map(|t| b.tag(t)).collect();
    let task_ids = b.tasks(&checked.tasks);
    let event_ids = b.events(&checked.events);
    b.changes(checked, &commit.changes);
    b.questions(checked, &commit.changes, &task_ids, &event_ids);
    b.notes(&checked.notes);
    let memo = MemoRow {
        memo: commit.memo.number(),
        title: checked.title.clone(),
        summary: checked.summary.clone(),
        labels,
        people: checked.people.clone(),
        projects,
        tasks: b.tasks.iter().map(|t| t.id).collect(),
        events: b.events.iter().map(|e| e.id).collect(),
        changes: b.changes.iter().map(|c| c.id).collect(),
        notes: std::mem::take(&mut b.lines),
        model: env.model.to_owned(),
        schema: K_ORG_SCHEMA,
        at: b.at.get(),
        usage: Some(UsageRow::of(&MemoUsage::new(env.audio, &commit.usage))),
    };
    Op::Commit {
        memo,
        outcome: Outcome {
            projects: b.new_projects,
            tags: b.new_tags,
            tasks: b.tasks,
            events: b.events,
            changes: b.changes,
            questions: b.questions,
            reminders: Vec::new(),
            notes: Vec::new(),
        },
    }
}

/// A task or event of this memo: its title key and when, and the id and title the note names.
struct Made {
    key: String,
    date: Option<CivilDate>,
    clock: Option<Clock>,
    id: u32,
    title: String,
}

struct Builder<'a> {
    agenda: &'a Agenda,
    memo: crate::recording::RecordingId,
    env: &'a BuildEnv<'a>,
    at: UnixSecs,
    next: NextIds,
    /// The order a new project takes: after the last one.
    order: u32,
    new_projects: Vec<ProjectRow>,
    new_tags: Vec<TagRow>,
    tasks: Vec<TaskRow>,
    events: Vec<EventRow>,
    changes: Vec<ChangeRow>,
    questions: Vec<QuestionRow>,
    lines: Vec<String>,
    /// The tasks and events this memo made, for the items after them.
    made_tasks: Vec<Made>,
    made_events: Vec<Made>,
    /// Items a change of this memo has set already.
    touched: Vec<ItemRow>,
    /// Questions this memo may still raise.
    room: usize,
}

impl<'a> Builder<'a> {
    fn new(agenda: &'a Agenda, commit: &Commit, env: &'a BuildEnv<'a>) -> Builder<'a> {
        Builder {
            agenda,
            memo: commit.memo,
            env,
            at: env.now.unwrap_or(UnixSecs::new(0)),
            next: agenda.next_ids(),
            order: agenda.projects().map(|p| p.order).max().unwrap_or(0),
            new_projects: Vec::new(),
            new_tags: Vec::new(),
            tasks: Vec::new(),
            events: Vec::new(),
            changes: Vec::new(),
            questions: Vec::new(),
            lines: Vec::new(),
            made_tasks: Vec::new(),
            made_events: Vec::new(),
            touched: Vec::new(),
            room: room(agenda, commit.memo),
        }
    }

    fn take(counter: &mut u32) -> u32 {
        let id = *counter;
        *counter = counter.saturating_add(1);
        id
    }

    // --- names ----------------------------------------------------------------------------

    /// The project's id: the existing one by key, one made earlier in this record, or a new one,
    /// under the existing top-level project the memo named.
    fn project(&mut self, name: &NameRef) -> u32 {
        let key = normalise::key(&name.name);
        if let Some(id) = self.agenda.project_by_key(&key) {
            return id.get();
        }
        if let Some(made) = self
            .new_projects
            .iter()
            .find(|p| normalise::key(&p.title) == key)
        {
            return made.id;
        }
        let parent = name
            .parent
            .as_deref()
            .and_then(|parent| self.agenda.project_by_name(parent))
            .filter(|parent| self.agenda.parent_of(*parent).is_none());
        let id = Self::take(&mut self.next.project);
        self.order = self.order.saturating_add(1);
        self.new_projects.push(ProjectRow {
            id,
            title: name.name.clone(),
            description: String::new(),
            aliases: Vec::new(),
            archived: parent.is_some_and(|p| self.agenda.project(p).is_some_and(|p| p.archived)),
            order: self.order,
            changed: self.at.get(),
            parent: parent.map(|p| p.get()),
            link: None,
        });
        id
    }

    fn tag(&mut self, name: &NameRef) -> u32 {
        let key = normalise::key(&name.name);
        if let Some(id) = self.agenda.tag_by_key(&key) {
            return id.get();
        }
        if let Some(made) = self
            .new_tags
            .iter()
            .find(|t| normalise::key(&t.title) == key)
        {
            return made.id;
        }
        let id = Self::take(&mut self.next.tag);
        self.new_tags.push(TagRow {
            id,
            title: name.name.clone(),
            changed: self.at.get(),
        });
        id
    }

    // --- dates ----------------------------------------------------------------------------

    fn when(&self, date: CivilDate, clock: Option<crate::date::Clock>) -> WhenRow {
        WhenRow {
            date: date.to_string(),
            time: clock.map(|c| c.to_string()),
            zone: self.env.zone.to_owned(),
        }
    }

    fn reminders(&self, specs: &[ReminderSpec]) -> Vec<ReminderRow> {
        specs
            .iter()
            .map(|spec| ReminderRow {
                spec: match *spec {
                    ReminderSpec::At { date, clock } => {
                        ReminderSpecRow::At(self.when(date, Some(clock)))
                    }
                    ReminderSpec::Before(minutes) => ReminderSpecRow::Before(minutes),
                },
                state: ReminderStateRow::Pending,
                o: false,
            })
            .collect()
    }

    // --- tasks and events -----------------------------------------------------------------

    fn body(&mut self, item: &TaskItem, date: Option<CivilDate>) -> BodyRow {
        let project_id = match &item.project {
            Some(name) => self.project(name),
            None => ProjectId::INBOX.get(),
        };
        let labels = item.tags.iter().map(|t| self.tag(t)).collect();
        BodyRow {
            title: item.title.clone(),
            description: item.description.clone().unwrap_or_default(),
            project_id,
            labels,
            priority: item.priority,
            due_date: date.map(|d| d.to_string()),
            due_time: date.and(item.due.clock).map(|c| c.to_string()),
            zone: date.map(|_| self.env.zone.to_owned()),
            date_phrase: item.due.phrase.clone().unwrap_or_default(),
            date_origin: origin(item.due.origin),
            reminders: self.reminders(&item.reminders),
        }
    }

    /// The tasks of the memo; the id of each item's first (or only) task, by the item's index.
    fn tasks(&mut self, items: &[TaskItem]) -> Vec<Option<u32>> {
        let mut first = Vec::new();
        for item in items {
            let mut firsts = None;
            match &item.repeat {
                Some(plan) => {
                    let series = Self::take(&mut self.next.series);
                    for date in &plan.dates {
                        let id = self.push_task(item, Some(*date), Some((series, plan.rule)));
                        firsts.get_or_insert(id);
                    }
                }
                None => firsts = Some(self.task_once(item)),
            }
            first.push(firsts);
        }
        first
    }

    /// The id of the open task that is `item` already (a note says so), else of the new one.
    fn task_once(&mut self, item: &TaskItem) -> u32 {
        let (key, date) = (normalise::key(&item.title), item.due.date);
        match self.listed_task(&key, date) {
            Some((id, title)) => {
                self.lines.push(already_listed(&title));
                id
            }
            None => self.push_task(item, date, None),
        }
    }

    fn listed_task(&self, key: &str, date: Option<CivilDate>) -> Option<(u32, String)> {
        if let Some(m) = self
            .made_tasks
            .iter()
            .find(|m| m.date == date && m.key == key)
        {
            return Some((m.id, m.title.clone()));
        }
        let a = self.agenda;
        a.tasks()
            .filter(|t| !t.done && t.body.due.map(|w| w.date) == date)
            .find(|t| normalise::key(a.text(t.body.title)) == key)
            .map(|t| (t.id.get(), a.text(t.body.title).to_owned()))
    }

    fn push_task(
        &mut self,
        item: &TaskItem,
        date: Option<CivilDate>,
        series: Option<(u32, crate::agenda::series::Rule)>,
    ) -> u32 {
        let body = self.body(item, date);
        let id = Self::take(&mut self.next.task);
        self.made_tasks.push(Made {
            key: normalise::key(&item.title),
            date,
            clock: None,
            id,
            title: item.title.clone(),
        });
        self.tasks.push(TaskRow {
            id,
            body,
            done: false,
            done_at: None,
            series: series.map(|(id, rule)| SeriesRow {
                id,
                rule: rule_row(rule),
            }),
            source: SourceRow::Memo(self.memo.number()),
            created: self.at.get(),
            changed: self.at.get(),
            remote_id: String::new(),
            link: None,
        });
        id
    }

    fn events(&mut self, items: &[EventItem]) -> Vec<u32> {
        items
            .iter()
            .map(|item| {
                let key = normalise::key(&item.title);
                let start = item.start.date;
                let clock = start.and(item.start.clock);
                if let Some((id, title)) = self.listed_event(&key, start, clock) {
                    self.lines.push(already_listed(&title));
                    return id;
                }
                let id = Self::take(&mut self.next.event);
                let row = self.event_row(id, item);
                self.events.push(row);
                self.made_events.push(Made {
                    key,
                    date: start,
                    clock,
                    id,
                    title: item.title.clone(),
                });
                id
            })
            .collect()
    }

    fn listed_event(
        &self,
        key: &str,
        date: Option<CivilDate>,
        clock: Option<Clock>,
    ) -> Option<(u32, String)> {
        if let Some(m) = self
            .made_events
            .iter()
            .find(|m| (m.date, m.clock) == (date, clock) && m.key == key)
        {
            return Some((m.id, m.title.clone()));
        }
        let a = self.agenda;
        a.events()
            .filter(|e| e.start.map(|w| (w.date, w.clock)) == date.map(|d| (d, clock)))
            .find(|e| normalise::key(a.text(e.title)) == key)
            .map(|e| (e.id.get(), a.text(e.title).to_owned()))
    }

    fn event_row(&self, id: u32, item: &EventItem) -> EventRow {
        let start = item.start.date;
        EventRow {
            id,
            title: item.title.clone(),
            start_date: start.map(|d| d.to_string()),
            start_time: start.and(item.start.clock).map(|c| c.to_string()),
            zone: start.map(|_| self.env.zone.to_owned()),
            end: match item.end {
                EventEnd::Point => EndRow::Point,
                EventEnd::Until { date, clock } => EndRow::Until {
                    date: date.to_string(),
                    time: clock.map(|c| c.to_string()),
                },
                EventEnd::Length(minutes) => EndRow::Length(minutes),
            },
            place: item.place.clone().unwrap_or_default(),
            people: item.people.clone(),
            notes: item.notes.clone().unwrap_or_default(),
            reminders: self.reminders(&item.reminders),
            date_phrase: item.start.phrase.clone().unwrap_or_default(),
            date_origin: origin(item.start.origin),
            source: SourceRow::Memo(self.memo.number()),
            created: self.at.get(),
            changed: self.at.get(),
            remote_id: String::new(),
            link: None,
        }
    }

    // --- changes --------------------------------------------------------------------------

    fn changes(&mut self, checked: &Checked, resolved: &[Resolved]) {
        for r in resolved {
            let Some(item) = checked.changes.get(r.change) else {
                continue;
            };
            match &r.verdict {
                Verdict::Apply(targets) => self.apply_change(item, targets),
                Verdict::NotFound => {
                    let what = match item.kind {
                        ChangeKind::RescheduleEvent => "event",
                        ChangeKind::Delete => "task or event",
                        _ => "task",
                    };
                    self.lines
                        .push(quoted(&format!("No {what} found for"), &item.phrase));
                }
                Verdict::Ask { .. } => {}
            }
        }
    }

    /// One change over `targets` is one record. An item this memo changed already
    /// is left out with a line; the others that cannot be changed too, each with its own.
    fn apply_change(&mut self, item: &ChangeItem, targets: &[ItemRef]) {
        let (free, taken): (Vec<ItemRef>, Vec<ItemRef>) = targets
            .iter()
            .partition(|target| !self.touched.contains(&item_row(**target)));
        if !taken.is_empty() {
            self.lines.push(quoted(
                "Change not applied, the item was changed by this memo already:",
                &item.phrase,
            ));
        }
        if free.is_empty() {
            return;
        }
        let change = Change {
            kind: model_kind(item.kind),
            item: free[0],
            memo: self.memo,
            phrase: TextRef::EMPTY,
            new_date: item.new_date,
            new_clock: item.new_time,
            zone: Sym(0),
        };
        let id = ChangeId::from_raw(self.next.change);
        match records_for(self.agenda, &change, &free, id, self.env.now) {
            Ok(records) => {
                Self::take(&mut self.next.change);
                let mut row = ChangeRow::of_records(self.agenda, &records);
                row.phrase = item.phrase.clone();
                self.in_zone(&mut row.after);
                for more in &mut row.more {
                    self.in_zone(&mut more.after);
                }
                self.touched.push(row.item);
                self.touched.extend(row.more.iter().map(|m| m.item));
                self.changes.push(row);
                for (_, why) in &records.refused {
                    self.refused(item, *why);
                }
            }
            Err(why) => self.refused(item, why),
        }
    }

    fn refused(&mut self, item: &ChangeItem, why: Refused) {
        self.lines.push(match why {
            Refused::NoChange => quoted("Already as asked, nothing changed:", &item.phrase),
            _ => quoted("Change not applied:", &item.phrase),
        });
    }

    /// The moment a change sets is meant in the device's zone: `record_for` carries a placeholder.
    fn in_zone(&self, fields: &mut FieldsRow) {
        match fields {
            FieldsRow::Due(Some(w)) | FieldsRow::Span { start: Some(w), .. } => {
                w.zone = self.env.zone.to_owned();
            }
            _ => {}
        }
    }

    // --- questions ------------------------------------------------------------------------

    fn questions(
        &mut self,
        checked: &Checked,
        resolved: &[Resolved],
        tasks: &[Option<u32>],
        events: &[u32],
    ) {
        for draft in &checked.questions {
            if let DraftPending::Day { .. } = draft.pending {
                self.day_question(draft, checked, tasks, events);
            } else if let Some(pending) = self.draft_pending(draft, tasks, events) {
                self.raise(draft.text.clone(), pending, Vec::new(), None, &draft.title);
            }
        }
        for r in resolved {
            let (Verdict::Ask { text, candidates }, Some(item)) =
                (&r.verdict, checked.changes.get(r.change))
            else {
                continue;
            };
            // Rounds used up leave the text empty: the device words it.
            let kind = kind_row(item.kind);
            let pending = PendingRow::Change {
                kind,
                phrase: item.phrase.clone(),
                new_date: item.new_date.map(|d| d.to_string()),
                new_clock: item.new_time.map(|c| c.to_string()),
                origin: origin(item.origin),
            };
            let moment = item
                .new_date
                .map(|d| to_utc(d, item.new_time, self.env.rule).get());
            let candidates = candidates.iter().copied().map(item_row).collect();
            self.raise(text.clone(), pending, candidates, moment, &item.phrase);
        }
    }

    /// The small hours' question over the items this memo made: an item already on
    /// the list is not the memo's to move. Its moment is the earliest of the candidates' reminders
    /// and clock times, a candidate with neither being about its whole day.
    fn day_question(
        &mut self,
        draft: &QuestionDraft,
        checked: &Checked,
        tasks: &[Option<u32>],
        events: &[u32],
    ) {
        let DraftPending::Day {
            word,
            began,
            other,
            items,
        } = &draft.pending
        else {
            return;
        };
        let mut candidates = Vec::new();
        let mut moment: Option<UnixSecs> = None;
        for item in items {
            let (row, moments) = match *item {
                DraftItem::Task(i) => {
                    let (Some(Some(id)), Some(task)) = (tasks.get(i), checked.tasks.get(i)) else {
                        continue;
                    };
                    (
                        self.tasks
                            .iter()
                            .any(|t| t.id == *id)
                            .then_some(ItemRow::Task(*id)),
                        self.moments(task.due.date, task.due.clock, &task.reminders),
                    )
                }
                DraftItem::Event(i) => {
                    let (Some(id), Some(event)) = (events.get(i), checked.events.get(i)) else {
                        continue;
                    };
                    (
                        self.events
                            .iter()
                            .any(|e| e.id == *id)
                            .then_some(ItemRow::Event(*id)),
                        self.moments(event.start.date, event.start.clock, &event.reminders),
                    )
                }
            };
            let Some(row) = row else {
                continue;
            };
            candidates.push(row);
            let day_end = to_utc(*other, None, self.env.rule);
            let earliest = moments.into_iter().min().unwrap_or(day_end);
            moment = Some(moment.map_or(earliest, |m| m.min(earliest)));
        }
        if candidates.is_empty() {
            return;
        }
        let pending = PendingRow::Day {
            word: match word {
                DayWord::Tomorrow => DayWordRow::Tomorrow,
                DayWord::DayAfter => DayWordRow::DayAfter,
            },
            began: began.to_string(),
            other: other.to_string(),
        };
        let moment = moment.map(UnixSecs::get);
        self.raise(String::new(), pending, candidates, moment, &draft.title);
    }

    /// The moments an item has: its own date and time, and the reminders at a time.
    fn moments(
        &self,
        date: Option<CivilDate>,
        clock: Option<Clock>,
        reminders: &[ReminderSpec],
    ) -> Vec<UnixSecs> {
        let own = date.zip(clock);
        let fixed = reminders.iter().filter_map(|r| match *r {
            ReminderSpec::At { date, clock } => Some((date, clock)),
            ReminderSpec::Before(_) => None,
        });
        own.into_iter()
            .chain(fixed)
            .map(|(d, c)| to_utc(d, Some(c), self.env.rule))
            .collect()
    }

    fn draft_pending(
        &mut self,
        draft: &QuestionDraft,
        tasks: &[Option<u32>],
        events: &[u32],
    ) -> Option<PendingRow> {
        Some(match &draft.pending {
            DraftPending::Day { .. } => return None,
            DraftPending::Series { task, rule } => PendingRow::Series {
                task: self.body(task, task.due.date),
                rule: rule.map(rule_row),
            },
            DraftPending::Reminder { item, phrase } => PendingRow::Reminder {
                item: match *item {
                    DraftItem::Task(i) => ItemRow::Task((*tasks.get(i)?)?),
                    DraftItem::Event(i) => ItemRow::Event(*events.get(i)?),
                },
                phrase: phrase.clone().unwrap_or_default(),
            },
        })
    }

    fn raise(
        &mut self,
        text: String,
        pending: PendingRow,
        candidates: Vec<ItemRow>,
        moment: Option<i64>,
        subject: &str,
    ) {
        if self.room == 0 {
            self.lines
                .push(quoted("Question not asked, too many waiting:", subject));
            return;
        }
        self.room -= 1;
        let id = Self::take(&mut self.next.question);
        self.questions.push(QuestionRow {
            id,
            memo: self.memo.number(),
            text,
            pending,
            candidates,
            answer: None,
            asked: self.at.get(),
            moment,
        });
    }

    // --- notes ----------------------------------------------------------------------------

    fn notes(&mut self, notes: &[Note]) {
        for note in notes {
            let head = match note.kind {
                NoteKind::Cut => "Text cut to its limit",
                NoteKind::ItemsCut => "Items beyond the limit cut",
                NoteKind::Untitled => "Item without a title dropped",
                NoteKind::DateDropped => "Date dropped, not certain",
                NoteKind::EndDropped => "End of an event dropped",
                NoteKind::ProjectFull => "Project not created, no room; the task is in Inbox",
                NoteKind::TagFull => "Tag not created, no room",
                NoteKind::ChangeDropped => "Change dropped, could not be placed",
                NoteKind::QuestionDropped => "Question not asked, too many",
                NoteKind::PriorityClamped => "Priority out of range, clamped",
            };
            let head = if note.count > 1 {
                format!("{head} ({})", note.count)
            } else {
                head.to_owned()
            };
            self.lines.push(quoted(&format!("{head}:"), &note.subject));
        }
    }
}

/// `head "words"` with the words on one line and short, or `head` alone (a colon at its end goes).
pub(crate) fn quoted(head: &str, words: &str) -> String {
    let flat: String = words
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(SUBJECT_MAX)
        .collect();
    let flat = flat.trim();
    if flat.is_empty() {
        head.trim_end_matches(':').to_owned()
    } else {
        format!("{head} \"{flat}\"")
    }
}

/// `Already on the list: <title>` (the words flat, at most [`SUBJECT_MAX`] characters).
fn already_listed(title: &str) -> String {
    let flat: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(SUBJECT_MAX)
        .collect();
    format!("{NOTE_ALREADY_LISTED}{}", flat.trim())
}

fn origin(origin: DateOrigin) -> OriginRow {
    match origin {
        DateOrigin::Explicit => OriginRow::Explicit,
        DateOrigin::Relative | DateOrigin::Tomorrow | DateOrigin::DayAfterTomorrow => {
            OriginRow::Relative
        }
        DateOrigin::Unknown => OriginRow::Unknown,
    }
}

fn model_kind(kind: ChangeKind) -> ModelKind {
    match kind {
        ChangeKind::Done => ModelKind::Done,
        ChangeKind::Reopen => ModelKind::Reopen,
        ChangeKind::RescheduleTask => ModelKind::RescheduleTask,
        ChangeKind::RescheduleEvent => ModelKind::RescheduleEvent,
        ChangeKind::Delete => ModelKind::Delete,
    }
}

fn kind_row(kind: ChangeKind) -> ChangeKindRow {
    match kind {
        ChangeKind::Done => ChangeKindRow::Done,
        ChangeKind::Reopen => ChangeKindRow::Reopen,
        ChangeKind::RescheduleTask => ChangeKindRow::RescheduleTask,
        ChangeKind::RescheduleEvent => ChangeKindRow::RescheduleEvent,
        ChangeKind::Delete => ChangeKindRow::Delete,
    }
}

fn item_row(item: ItemRef) -> ItemRow {
    match item {
        ItemRef::Task(id) => ItemRow::Task(id.get()),
        ItemRef::Event(id) => ItemRow::Event(id.get()),
    }
}
