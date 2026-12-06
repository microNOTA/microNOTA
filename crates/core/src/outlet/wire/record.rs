// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The records of the wire: a task, an event, a memo and a question as the outlet's events, the
//! device API and the data file show them.
//!
//! A record is the item **in full** (a receiver needs no earlier event to use it): every field is
//! always written, an absent value as `null` or an empty list, so a workflow reads
//! `$json.data.due.date` without testing for the key (one key is optional: a task's `project_parent`,
//! absent without a parent). Names, not ids, for projects and tags. The
//! rows of the journal are the source (`from_row`); `of` takes the agenda's own record. Nothing here
//! decides: a rule lives where the row is made.
//!
//! A task and an event also carry `links` (`[]` for none): where the item is kept on the other
//! side of a connection, never the sync's bookkeeping.
//!
//! The words of a user are private: `Debug` prints the type only.

use serde::{Deserialize, Serialize};

use super::text;
use crate::agenda::journal::{
    ChangeKindRow, ChangeRow, EndRow, EstRow, EventRow, ItemRow, LinkRow, MemoRow, OriginRow,
    PendingRow, QuestionRow, ReminderRow, ReminderSpecRow, ReminderStateRow, RuleRow, SourceRow,
    TaskRow, UsageRow, WhenRow,
};
use crate::agenda::model::{self, Agenda, ChangeId, ProjectId, TagId};
use crate::connect::Slot;
use crate::organise::queue::OrgState;
use crate::params::P_OUT_TEXT_MAX;
use crate::time::UnixSecs;
use crate::transcribe::state::MemoState;

macro_rules! private_debug {
    ($($row:ident),+ $(,)?) => {$(
        impl std::fmt::Debug for $row {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(stringify!($row))
            }
        }
    )+};
}
pub(super) use private_debug;

fn instant(secs: i64) -> String {
    text::utc(UnixSecs::new(secs))
}

/// The change id as the wire writes it: `ch-12`.
pub fn change_id(id: u32) -> String {
    format!("ch-{id}")
}

/// A local date with its time of day and the zone they were meant in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct When {
    /// `2026-10-23`.
    pub date: String,
    /// `15:00`; `null` for a whole day.
    pub time: Option<String>,
    /// An IANA name such as `Europe/Berlin`.
    pub zone: String,
}

impl From<&WhenRow> for When {
    fn from(w: &WhenRow) -> When {
        When {
            date: w.date.clone(),
            time: w.time.clone(),
            zone: w.zone.clone(),
        }
    }
}

/// A date and time of day without a zone: what a command names (the device's zone is meant).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Local {
    pub date: String,
    #[serde(default)]
    pub time: Option<String>,
}

/// How sure an item's date is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateOrigin {
    Explicit,
    Relative,
    Unknown,
}

impl From<OriginRow> for DateOrigin {
    fn from(o: OriginRow) -> DateOrigin {
        match o {
            OriginRow::Explicit => DateOrigin::Explicit,
            OriginRow::Relative => DateOrigin::Relative,
            OriginRow::Unknown => DateOrigin::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderState {
    Pending,
    Snoozed,
    Dismissed,
    Alerted,
    Missed,
}

/// A reminder: exactly one of `at` (its own moment) and `before` (minutes before the item's time).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<When>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u32>,
    pub state: ReminderState,
    /// Where `state` is `snoozed`: the moment it alerts again (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

impl From<&ReminderRow> for Reminder {
    fn from(r: &ReminderRow) -> Reminder {
        let (at, before) = match &r.spec {
            ReminderSpecRow::At(w) => (Some(When::from(w)), None),
            ReminderSpecRow::Before(m) => (None, Some(*m)),
        };
        let (state, until) = match r.state {
            ReminderStateRow::Pending => (ReminderState::Pending, None),
            ReminderStateRow::Snoozed(t) => (ReminderState::Snoozed, Some(instant(t))),
            ReminderStateRow::Dismissed => (ReminderState::Dismissed, None),
            ReminderStateRow::Alerted => (ReminderState::Alerted, None),
            ReminderStateRow::Missed => (ReminderState::Missed, None),
        };
        Reminder {
            at,
            before,
            state,
            until,
        }
    }
}

/// A reminder a command sets: no state, the device's zone.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewReminder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Local>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    const ALL: [Day; 7] = [
        Day::Mon,
        Day::Tue,
        Day::Wed,
        Day::Thu,
        Day::Fri,
        Day::Sat,
        Day::Sun,
    ];
}

/// How a series repeats.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Rule {
    Days { n: u16 },
    Weeks { n: u16, weekdays: Vec<Day> },
    MonthDay { day: u8 },
}

impl From<&RuleRow> for Rule {
    fn from(r: &RuleRow) -> Rule {
        match r {
            RuleRow::Days(n) => Rule::Days { n: *n },
            RuleRow::Weeks { n, weekdays } => Rule::Weeks {
                n: *n,
                weekdays: weekdays
                    .iter()
                    .filter_map(|d| Day::ALL.get(usize::from(*d)).copied())
                    .collect(),
            },
            RuleRow::MonthDay(d) => Rule::MonthDay { day: *d },
        }
    }
}

/// The series a task belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    pub id: u32,
    pub rule: Rule,
}

/// Where an item came from (not who changed it: that is the event's `source`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemSource {
    /// Made on the page (or by a command).
    Page,
    Memo {
        memo: u32,
    },
    /// Made from a memo that was deleted while the item was kept.
    Deleted,
}

impl From<SourceRow> for ItemSource {
    fn from(s: SourceRow) -> ItemSource {
        match s {
            SourceRow::Page => ItemSource::Page,
            SourceRow::Memo(memo) => ItemSource::Memo { memo },
            SourceRow::Deleted => ItemSource::Deleted,
        }
    }
}

/// How an event ends; no end is `null`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Until {
        date: String,
        #[serde(default)]
        time: Option<String>,
    },
    Minutes(u32),
}

fn end_of(e: &EndRow) -> Option<End> {
    match e {
        EndRow::Point => None,
        EndRow::Until { date, time } => Some(End::Until {
            date: date.clone(),
            time: time.clone(),
        }),
        EndRow::Length(m) => Some(End::Minutes(*m)),
    }
}

fn when_of(date: &Option<String>, time: &Option<String>, zone: &Option<String>) -> Option<When> {
    date.as_ref().map(|date| When {
        date: date.clone(),
        time: time.clone(),
        zone: zone.clone().unwrap_or_else(|| "UTC".to_owned()),
    })
}

fn reference(remote_id: &str) -> Option<String> {
    (!remote_id.is_empty()).then(|| remote_id.to_owned())
}

fn project_name(a: &Agenda, id: u32) -> String {
    let project = ProjectId::new(id).and_then(|id| a.project(id));
    project.map_or_else(|| "Inbox".to_owned(), |p| a.text(p.title).to_owned())
}

/// The name of the project's parent; `None` for a top-level project and `Inbox`.
fn project_parent(a: &Agenda, id: u32) -> Option<String> {
    let parent = a.parent_of(ProjectId::new(id)?)?;
    a.project(parent).map(|p| a.text(p.title).to_owned())
}

fn tag_names(a: &Agenda, ids: &[u32]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| TagId::new(*id).and_then(|id| a.tag(id)))
        .map(|t| a.text(t.name).to_owned())
        .collect()
}

fn project_names(a: &Agenda, ids: &[u32]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| ProjectId::new(*id).and_then(|id| a.project(id)))
        .map(|p| a.text(p.title).to_owned())
        .collect()
}

/// The connection a link belongs to: the Calendar row syncs events, the Tasks row tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Calendar,
    Tasks,
}

impl Connection {
    pub const ALL: [Connection; 2] = [Connection::Calendar, Connection::Tasks];

    pub const fn as_str(self) -> &'static str {
        match self {
            Connection::Calendar => "calendar",
            Connection::Tasks => "tasks",
        }
    }
}

/// Where an item is kept on the other side of a connection: the connection and the
/// remote id, the address within the server and the occurrence where there are any, `null` for none. The
/// remote version and the sync bookkeeping stay on the device, and so does the epoch.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteLink {
    pub connection: Connection,
    pub id: String,
    pub href: Option<String>,
    pub occurrence: Option<String>,
}

private_debug!(RemoteLink);

impl RemoteLink {
    /// The link of a row; `None` for a row that names no known connection.
    pub fn of_row(r: &LinkRow) -> Option<RemoteLink> {
        let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        Some(RemoteLink {
            connection: match Slot::from_number(r.c)? {
                Slot::Cal => Connection::Calendar,
                Slot::Task => Connection::Tasks,
            },
            id: r.id.clone(),
            href: some(&r.h),
            occurrence: some(&r.o),
        })
    }
}

/// An item has at most one link today; the list leaves room for more.
fn links_of(link: Option<&LinkRow>) -> Vec<RemoteLink> {
    link.and_then(RemoteLink::of_row).into_iter().collect()
}

/// A task in full (with the names of its project and tags).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: u32,
    pub title: String,
    pub description: String,
    pub done: bool,
    pub done_at: Option<String>,
    pub due: Option<When>,
    pub date_phrase: String,
    pub date_origin: DateOrigin,
    /// 0 unset, 1 low … 5 do now.
    pub priority: u8,
    pub project: String,
    /// The name of the project's parent; absent for a project of the top level and `Inbox`
    /// (an addition within format 1, a reader that does not know it ignores it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_parent: Option<String>,
    pub tags: Vec<String>,
    pub reminders: Vec<Reminder>,
    pub series: Option<Series>,
    pub source: ItemSource,
    pub created: String,
    /// The stamp a command echoes as `seen`.
    pub changed: String,
    /// The external reference (`remote_id`); `null` for none.
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// Where the task is kept on the other side of a connection; `[]` for none. A file or an
    /// answer from before connections existed has no key.
    #[serde(default)]
    pub links: Vec<RemoteLink>,
}

impl TaskRecord {
    /// A task of the agenda.
    pub fn of(a: &Agenda, t: &model::Task) -> TaskRecord {
        TaskRecord::from_row(a, &TaskRow::of(a, t))
    }

    /// A task row (the agenda's, a before-row or one an import brings); `a` names its project and
    /// tags.
    pub fn from_row(a: &Agenda, r: &TaskRow) -> TaskRecord {
        let b = &r.body;
        TaskRecord {
            id: r.id,
            title: b.title.clone(),
            description: b.description.clone(),
            done: r.done,
            done_at: r.done_at.map(instant),
            due: when_of(&b.due_date, &b.due_time, &b.zone),
            date_phrase: b.date_phrase.clone(),
            date_origin: b.date_origin.into(),
            priority: b.priority,
            project: project_name(a, b.project_id),
            project_parent: project_parent(a, b.project_id),
            tags: tag_names(a, &b.labels),
            reminders: b.reminders.iter().map(Reminder::from).collect(),
            series: r.series.as_ref().map(|s| Series {
                id: s.id,
                rule: Rule::from(&s.rule),
            }),
            source: r.source.into(),
            created: instant(r.created),
            changed: instant(r.changed),
            reference: reference(&r.remote_id),
            links: links_of(r.link.as_ref()),
        }
    }
}

/// An event in full.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: u32,
    pub title: String,
    /// `null` for an undated event.
    pub start: Option<When>,
    pub end: Option<End>,
    /// A dated event with no start time.
    pub all_day: bool,
    pub place: String,
    pub people: Vec<String>,
    pub notes: String,
    pub reminders: Vec<Reminder>,
    pub date_phrase: String,
    pub date_origin: DateOrigin,
    pub source: ItemSource,
    pub created: String,
    pub changed: String,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// Where the event is kept on the other side of a connection; `[]` for none.
    #[serde(default)]
    pub links: Vec<RemoteLink>,
}

impl EventRecord {
    pub fn of(a: &Agenda, e: &model::Event) -> EventRecord {
        EventRecord::from_row(&EventRow::of(a, e))
    }

    pub fn from_row(r: &EventRow) -> EventRecord {
        let start = when_of(&r.start_date, &r.start_time, &r.zone);
        EventRecord {
            id: r.id,
            title: r.title.clone(),
            all_day: start.as_ref().is_some_and(|s| s.time.is_none()),
            start,
            end: end_of(&r.end),
            place: r.place.clone(),
            people: r.people.clone(),
            notes: r.notes.clone(),
            reminders: r.reminders.iter().map(Reminder::from).collect(),
            date_phrase: r.date_phrase.clone(),
            date_origin: r.date_origin.into(),
            source: r.source.into(),
            created: instant(r.created),
            changed: instant(r.changed),
            reference: reference(&r.remote_id),
            links: links_of(r.link.as_ref()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Task,
    Event,
}

/// A task or an event by its device id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRef {
    pub kind: ItemKind,
    pub id: u32,
}

impl From<ItemRow> for ItemRef {
    fn from(i: ItemRow) -> ItemRef {
        match i {
            ItemRow::Task(id) => ItemRef {
                kind: ItemKind::Task,
                id,
            },
            ItemRow::Event(id) => ItemRef {
                kind: ItemKind::Event,
                id,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Done,
    Reopen,
    Reschedule,
    Delete,
}

impl From<ChangeKindRow> for ChangeKind {
    fn from(k: ChangeKindRow) -> ChangeKind {
        match k {
            ChangeKindRow::Done => ChangeKind::Done,
            ChangeKindRow::Reopen => ChangeKind::Reopen,
            ChangeKindRow::RescheduleTask | ChangeKindRow::RescheduleEvent => {
                ChangeKind::Reschedule
            }
            ChangeKindRow::Delete => ChangeKind::Delete,
        }
    }
}

/// A change a memo (or an answer) made, as a line of the memo and of a question.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeNote {
    /// `ch-12`: what the events of this change name.
    pub id: String,
    pub kind: ChangeKind,
    /// The item and the further items the change took together.
    pub items: Vec<ItemRef>,
    /// The item's title when it was changed.
    pub title: String,
    /// The speaker's words for the item.
    pub phrase: String,
    pub undone: bool,
}

impl ChangeNote {
    pub fn from_row(r: &ChangeRow) -> ChangeNote {
        let items = std::iter::once(r.item)
            .chain(r.more.iter().map(|m| m.item))
            .map(ItemRef::from)
            .collect();
        ChangeNote {
            id: change_id(r.id),
            kind: r.kind.into(),
            items,
            title: r.title.clone(),
            phrase: r.phrase.clone(),
            undone: r.undone,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscribeState {
    NotQueued,
    Queued,
    Working,
    Done,
    NoSpeech,
    Failed,
}

impl From<MemoState> for TranscribeState {
    fn from(s: MemoState) -> TranscribeState {
        match s {
            MemoState::NotQueued => TranscribeState::NotQueued,
            MemoState::Queued => TranscribeState::Queued,
            MemoState::Working => TranscribeState::Working,
            MemoState::Done => TranscribeState::Done,
            MemoState::NoSpeech => TranscribeState::NoSpeech,
            MemoState::Failed(_) | MemoState::SetAside(_) => TranscribeState::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganiseState {
    NotOrganised,
    Queued,
    Working,
    Organised,
    Failed,
}

impl From<OrgState> for OrganiseState {
    fn from(s: OrgState) -> OrganiseState {
        match s {
            OrgState::NotOrganised => OrganiseState::NotOrganised,
            OrgState::Queued => OrganiseState::Queued,
            OrgState::Working => OrganiseState::Working,
            OrgState::Organised => OrganiseState::Organised,
            OrgState::Failed(_) | OrgState::SetAside(_) => OrganiseState::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoStates {
    pub transcribe: TranscribeState,
    pub organise: OrganiseState,
}

/// What the agenda does not know of a memo: the recording and its states (the caller knows them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoFacts {
    pub started: Option<UnixSecs>,
    pub length_s: Option<u32>,
    pub states: MemoStates,
}

/// What a memo cost: seconds transcribed and tokens in and out; `est` names the
/// figures that are estimates (`tx`, `in`, `out`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub tx_s: Option<u32>,
    #[serde(rename = "in")]
    pub tokens_in: Option<u32>,
    #[serde(rename = "out")]
    pub tokens_out: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub est: Vec<String>,
}

impl Usage {
    /// The journal's usage of a memo as the published shape.
    pub fn of_row(row: &UsageRow) -> Usage {
        Usage {
            tx_s: row.tx_s,
            tokens_in: Some(row.tokens_in),
            tokens_out: Some(row.tokens_out),
            est: row
                .est
                .iter()
                .map(|kind| match kind {
                    EstRow::Tx => "tx",
                    EstRow::In => "in",
                    EstRow::Out => "out",
                })
                .map(str::to_owned)
                .collect(),
        }
    }
}

/// Why a recording's audio does not follow its `memo.recorded`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioNote {
    TooLong,
}

/// A memo: what is known of it when the event is made. `memo.recorded` has the recording's facts
/// and nothing else, `memo.transcribed` adds the transcript, `memo.organised` the result,
/// `memo.deleted` is the bare id.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoRecord {
    /// The recording's number.
    pub id: u32,
    /// The recording's file name without the extension: `R0000123` (the audio request names it).
    pub file: String,
    /// When the recording started (UTC); `null` where the clock was not set.
    pub started: Option<String>,
    pub length_s: Option<u32>,
    pub states: MemoStates,
    pub title: Option<String>,
    pub summary: Vec<String>,
    pub tags: Vec<String>,
    pub people: Vec<String>,
    pub projects: Vec<String>,
    /// The tasks and events the memo made (device ids).
    pub tasks: Vec<u32>,
    pub events: Vec<u32>,
    pub changes: Vec<ChangeNote>,
    pub notes: Vec<String>,
    pub model: Option<String>,
    pub organised_at: Option<String>,
    pub usage: Option<Usage>,
    /// `too_long` where the recording is over `P_OUT_AUDIO_MAX` and its audio is not sent;
    /// `null` otherwise.
    pub audio: Option<AudioNote>,
    /// The transcript, whole or cut to `P_OUT_TEXT_MAX`; absent without one or with **include
    /// transcripts** off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The transcript's length in bytes, whenever there is one (cut or not, sent or not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_len: Option<u32>,
    /// `text` is shorter than the transcript.
    #[serde(default, skip_serializing_if = "is_false")]
    pub text_cut: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The longest prefix of `s` of at most `max` bytes that ends on a character.
fn cut_at(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl MemoRecord {
    /// A memo with no result: the recording alone.
    pub fn bare(memo: u32, facts: MemoFacts) -> MemoRecord {
        MemoRecord {
            id: memo,
            file: format!("R{memo:07}"),
            started: facts.started.map(text::utc),
            length_s: facts.length_s,
            states: facts.states,
            title: None,
            summary: Vec::new(),
            tags: Vec::new(),
            people: Vec::new(),
            projects: Vec::new(),
            tasks: Vec::new(),
            events: Vec::new(),
            changes: Vec::new(),
            notes: Vec::new(),
            model: None,
            organised_at: None,
            usage: None,
            audio: None,
            text: None,
            text_len: None,
            text_cut: false,
        }
    }

    /// A memo with its result; `a` names its tags and projects and holds its changes.
    pub fn of(a: &Agenda, m: &model::MemoRecord, facts: MemoFacts) -> MemoRecord {
        MemoRecord::from_row(a, &MemoRow::of(a, m), facts)
    }

    pub fn from_row(a: &Agenda, r: &MemoRow, facts: MemoFacts) -> MemoRecord {
        MemoRecord {
            title: Some(r.title.clone()),
            summary: r.summary.clone(),
            tags: tag_names(a, &r.labels),
            people: r.people.clone(),
            projects: project_names(a, &r.projects),
            tasks: r.tasks.clone(),
            events: r.events.clone(),
            changes: r
                .changes
                .iter()
                .filter_map(|id| ChangeId::new(*id).and_then(|id| a.change(id)))
                .map(|c| ChangeNote::from_row(&ChangeRow::of(a, c)))
                .collect(),
            notes: r.notes.clone(),
            model: Some(r.model.clone()),
            organised_at: Some(instant(r.at)),
            usage: r.usage.as_ref().map(Usage::of_row),
            ..MemoRecord::bare(r.memo, facts)
        }
    }

    /// Adds the transcript: its length always, its words only where `include`, cut to
    /// `P_OUT_TEXT_MAX` on a character and marked as cut.
    pub fn set_transcript(&mut self, transcript: &str, include: bool) {
        self.text_len = Some(u32::try_from(transcript.len()).unwrap_or(u32::MAX));
        if !include {
            self.text = None;
            self.text_cut = false;
            return;
        }
        let kept = cut_at(transcript, P_OUT_TEXT_MAX.get() as usize);
        self.text_cut = kept.len() < transcript.len();
        self.text = Some(kept.to_owned());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    Change,
    Series,
    Reminder,
    /// Which day "tomorrow" meant: `phrase` is empty, the candidates are the items.
    Day,
}

/// What a question will do once it is answered.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub kind: PendingKind,
    /// Of a pending change.
    pub change: Option<ChangeKind>,
    /// The speaker's words for the item, or the series task's title.
    pub phrase: String,
    /// The item a pending reminder is for.
    pub item: Option<ItemRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionOutcome {
    Answered,
    Dropped,
}

/// A question; `outcome` and `change` are set in a `question.settled` event.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRecord {
    pub id: u32,
    pub memo: u32,
    pub text: String,
    pub pending: Pending,
    pub candidates: Vec<ItemRef>,
    pub asked: String,
    /// The moment the question is about (UTC), after which it drops.
    pub moment: Option<String>,
    pub outcome: Option<QuestionOutcome>,
    /// The change the answer made.
    pub change: Option<ChangeNote>,
}

impl QuestionRecord {
    pub fn of(a: &Agenda, q: &model::Question) -> QuestionRecord {
        QuestionRecord::from_row(&crate::agenda::journal::QuestionRow::of(a, q))
    }

    pub fn from_row(r: &QuestionRow) -> QuestionRecord {
        let pending = match &r.pending {
            PendingRow::Change { kind, phrase, .. } => Pending {
                kind: PendingKind::Change,
                change: Some((*kind).into()),
                phrase: phrase.clone(),
                item: None,
            },
            PendingRow::Series { task, .. } => Pending {
                kind: PendingKind::Series,
                change: None,
                phrase: task.title.clone(),
                item: None,
            },
            PendingRow::Reminder { item, phrase } => Pending {
                kind: PendingKind::Reminder,
                change: None,
                phrase: phrase.clone(),
                item: Some((*item).into()),
            },
            PendingRow::Day { .. } => Pending {
                kind: PendingKind::Day,
                change: None,
                phrase: String::new(),
                item: None,
            },
        };
        QuestionRecord {
            id: r.id,
            memo: r.memo,
            text: r.text.clone(),
            pending,
            candidates: r.candidates.iter().copied().map(ItemRef::from).collect(),
            asked: instant(r.asked),
            moment: r.moment.map(instant),
            outcome: None,
            change: None,
        }
    }

    /// How the question ended and the change its answer made.
    pub fn settled(mut self, outcome: QuestionOutcome, change: Option<ChangeNote>) -> Self {
        self.outcome = Some(outcome);
        self.change = change;
        self
    }
}

private_debug!(
    TaskRecord,
    EventRecord,
    MemoRecord,
    QuestionRecord,
    When,
    Local,
    Reminder,
    NewReminder,
    ChangeNote,
    Pending,
);
