// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The serde types of the snapshot's lines and the journal's records.
//!
//! These rows own their text, so a page edit or a model's answer can build one without an
//! [`Agenda`](crate::agenda::model::Agenda); `export` makes them from the agenda and `import`
//! checks and stores them. Field names follow Vikunja where a field exists there (`title`,
//! `description`, `done`, `done_at`, `due_date`, `priority`, `project_id`, `labels`, `reminders`);
//! device-only fields keep their own. Dates are local values with the zone (`"due_date":
//! "2026-10-23"`, `"due_time":"15:00"`, `"zone":"Europe/Berlin"`); instants are UTC
//! seconds. A tag of the enums below is `snake_case`.
//!
//! The words of a memo are private: `Debug` of every row prints its type, never a field.
//!
//! `Record.src` is the `Src` (`Voice|Device|Page|Outlet`) and `cmd` the command reference
//! (`"<batch>/<index>"`, `journal::command_ref`; `Record::command()` splits it); both are optional
//! on read and not written when `None`, so a line of the first versions re-encodes byte for byte and an
//! older reader ignores them. `Record::source()` falls back to `Op::default_source()`
//! for an old record; a new record always names its source (`App::agenda_commit(at, src, op, fx)`
//! has no default, `agenda_commit_cmd` adds `cmd`).
//!
//! A task, event or project row has an optional `link` ([`LinkRow`]) and a
//! reminder an optional `o`; `Src` also has `connector`; the snapshot has `gone` and `pend` lines
//! ([`GoneRow`], [`PendRow`]) and the journal the ops `link.set`, `link.drop`, `link.gone`,
//! `conn.pending` and `conn.trim`. All optional, so a card without them re-encodes byte for byte; an
//! op's own fields never use the record's names (`seq`, `at`, `src`, `cmd`).
//!
//! A delete's kept item is on the wire as `FieldsRow::Whole(Box<WholeRow>)` (before) and
//! `Gone(bool)` (after).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::connect::Epoch;
use crate::packed::Packed;
use crate::usage::MemoUsage;

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

fn no_text(s: &str) -> bool {
    s.is_empty()
}

fn no_ids(v: &[u32]) -> bool {
    v.is_empty()
}

/// Implements a `Debug` that names the type and nothing else.
macro_rules! private_debug {
    ($($row:ident),+ $(,)?) => {$(
        impl fmt::Debug for $row {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(stringify!($row))
            }
        }
    )+};
}

/// A local date, with a time of day or without, in the zone it was meant in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhenRow {
    pub date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    pub zone: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginRow {
    Explicit,
    Relative,
    #[default]
    Unknown,
}

impl OriginRow {
    pub(super) fn is_unknown(&self) -> bool {
        *self == OriginRow::Unknown
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceRow {
    Page,
    Memo(u32),
    Deleted,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemRow {
    Task(u32),
    Event(u32),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleRow {
    Days(u16),
    /// Weekdays are `0` Monday … `6` Sunday.
    Weeks {
        n: u16,
        weekdays: Vec<u8>,
    },
    MonthDay(u8),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesRow {
    pub id: u32,
    pub rule: RuleRow,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderSpecRow {
    /// The clock is required here.
    At(WhenRow),
    /// Minutes before the item's own time.
    Before(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReminderStateRow {
    #[default]
    Pending,
    Snoozed(i64),
    Dismissed,
    Alerted,
    Missed,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderRow {
    #[serde(flatten)]
    pub spec: ReminderSpecRow,
    #[serde(default)]
    pub state: ReminderStateRow,
    /// `true` on a reminder that came from the other side of a connection.
    #[serde(default, skip_serializing_if = "is_false")]
    pub o: bool,
}

/// An item's link to the other side: `{"c":1|2,"e":"<epoch hex>","id":…,"v":…,"ds":…,"h":…?,"o":…?}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRow {
    /// The connection row: 1 Calendar, 2 Tasks.
    pub c: u8,
    pub e: Epoch,
    pub id: String,
    /// The remote version (ETag, `changeKey`, `updated`).
    #[serde(default, skip_serializing_if = "no_text")]
    pub v: String,
    /// The device's `changed` stamp at the last sync.
    pub ds: i64,
    #[serde(default, skip_serializing_if = "no_text")]
    pub h: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub o: String,
}

/// The item a `link.set` row is about, as `"task":5`, `"event":5` or `"project":5`.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectRow {
    Task(u32),
    Event(u32),
    Project(u32),
}

/// One link a `link.set` sets: the item and the link's fields (the connection is the record's).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkSetRow {
    #[serde(flatten)]
    pub subject: SubjectRow,
    pub id: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub v: String,
    pub ds: i64,
    #[serde(default, skip_serializing_if = "no_text")]
    pub h: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub o: String,
}

/// The version a tombstone now waits with: the remote id, its occurrence and the other side's version.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewRow {
    pub id: String,
    pub v: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub o: String,
}

/// The tombstone of one occurrence the other side confirmed: the remote id and the occurrence's id.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmRow {
    pub id: String,
    pub o: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhatRow {
    Task,
    Event,
    Project,
}

/// A delete the other side has not confirmed (the snapshot's `{"t":"gone",…}`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoneRow {
    pub c: u8,
    pub e: Epoch,
    pub w: WhatRow,
    pub id: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub v: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub h: String,
    #[serde(default, skip_serializing_if = "no_text")]
    pub o: String,
    /// The list the item was in.
    #[serde(default, skip_serializing_if = "no_text")]
    pub l: String,
    pub at: i64,
}

/// A create recorded before its request (the snapshot's `{"t":"pend",…}`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendRow {
    pub c: u8,
    pub e: Epoch,
    pub task: u32,
    pub at: i64,
}

#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndRow {
    #[default]
    Point,
    Until {
        date: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time: Option<String>,
    },
    Length(u32),
}

impl EndRow {
    pub(super) fn is_point(&self) -> bool {
        *self == EndRow::Point
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRow {
    pub id: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Other names a memo may use for it; a row of an older firmware has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    pub order: u32,
    pub changed: i64,
    /// The project it is a sub-project of; a row of an older firmware has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// The other side's list it is synced with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkRow>,
}

/// A tag; Vikunja calls it a label.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRow {
    pub id: u32,
    pub title: String,
    pub changed: i64,
}

/// What a task is, apart from its bookkeeping (a withheld series holds one).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyRow {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub project_id: u32,
    /// Tag ids.
    #[serde(default, skip_serializing_if = "no_ids")]
    pub labels: Vec<u32>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub priority: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_time: Option<String>,
    /// The zone of `due_date`; absent with no date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub date_phrase: String,
    #[serde(default, skip_serializing_if = "OriginRow::is_unknown")]
    pub date_origin: OriginRow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<ReminderRow>,
}

/// A task line on the card: `body` is written inline (`#[serde(flatten)]`). Reading goes through
/// [`FlatTask`], the same fields without `flatten`, which makes serde buffer every line into a map
/// first; what is written and what is accepted are unchanged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "FlatTask")]
pub struct TaskRow {
    pub id: u32,
    #[serde(flatten)]
    pub body: BodyRow,
    #[serde(default, skip_serializing_if = "is_false")]
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesRow>,
    pub source: SourceRow,
    pub created: i64,
    pub changed: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remote_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkRow>,
}

/// What [`TaskRow`] is read as: its fields and [`BodyRow`]'s side by side, in any order. The two
/// lists must name the same keys, with the same defaults, as `TaskRow` and `BodyRow` write them
/// (a test compares the two readings).
#[derive(Deserialize)]
struct FlatTask {
    id: u32,
    title: String,
    #[serde(default)]
    description: String,
    project_id: u32,
    #[serde(default)]
    labels: Vec<u32>,
    #[serde(default)]
    priority: u8,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    due_time: Option<String>,
    #[serde(default)]
    zone: Option<String>,
    #[serde(default)]
    date_phrase: String,
    #[serde(default)]
    date_origin: OriginRow,
    #[serde(default)]
    reminders: Vec<ReminderRow>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    done_at: Option<i64>,
    #[serde(default)]
    series: Option<SeriesRow>,
    source: SourceRow,
    created: i64,
    changed: i64,
    #[serde(default)]
    remote_id: String,
    #[serde(default)]
    link: Option<LinkRow>,
}

impl From<FlatTask> for TaskRow {
    fn from(f: FlatTask) -> TaskRow {
        TaskRow {
            id: f.id,
            body: BodyRow {
                title: f.title,
                description: f.description,
                project_id: f.project_id,
                labels: f.labels,
                priority: f.priority,
                due_date: f.due_date,
                due_time: f.due_time,
                zone: f.zone,
                date_phrase: f.date_phrase,
                date_origin: f.date_origin,
                reminders: f.reminders,
            },
            done: f.done,
            done_at: f.done_at,
            series: f.series,
            source: f.source,
            created: f.created,
            changed: f.changed,
            remote_id: f.remote_id,
            link: f.link,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRow {
    pub id: u32,
    pub title: String,
    /// Absent: an undated event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default, skip_serializing_if = "EndRow::is_point")]
    pub end: EndRow,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<ReminderRow>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub date_phrase: String,
    #[serde(default, skip_serializing_if = "OriginRow::is_unknown")]
    pub date_origin: OriginRow,
    pub source: SourceRow,
    pub created: i64,
    pub changed: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remote_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkRow>,
}

/// A memo's result; the lists name what the memo made.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoRow {
    pub memo: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summary: Vec<String>,
    #[serde(default, skip_serializing_if = "no_ids")]
    pub labels: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    #[serde(default, skip_serializing_if = "no_ids")]
    pub projects: Vec<u32>,
    #[serde(default, skip_serializing_if = "no_ids")]
    pub tasks: Vec<u32>,
    #[serde(default, skip_serializing_if = "no_ids")]
    pub events: Vec<u32>,
    #[serde(default, skip_serializing_if = "no_ids")]
    pub changes: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub model: String,
    pub schema: u32,
    pub at: i64,
    /// What the memo cost; absent on a result committed by an older firmware.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageRow>,
}

/// A figure of a memo's usage that is an estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EstRow {
    Tx,
    In,
    Out,
}

/// A memo's usage in its `commit`: `{"tx_s":…,"in":…,"out":…,"est":["tx","in","out"]}`.
/// Numbers only, so `Debug` may show them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    /// The audio seconds transcribed; absent where the `.TXS` did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_s: Option<u32>,
    #[serde(default, rename = "in")]
    pub tokens_in: u32,
    #[serde(default, rename = "out")]
    pub tokens_out: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub est: Vec<EstRow>,
}

impl UsageRow {
    pub fn of(usage: &MemoUsage) -> UsageRow {
        let est = [
            (usage.tx_est && usage.tx_s.is_some(), EstRow::Tx),
            (usage.in_est, EstRow::In),
            (usage.out_est, EstRow::Out),
        ];
        UsageRow {
            tx_s: usage.tx_s,
            tokens_in: usage.tok_in,
            tokens_out: usage.tok_out,
            est: est
                .into_iter()
                .filter_map(|(is, kind)| is.then_some(kind))
                .collect(),
        }
    }

    pub fn to_memo_usage(&self) -> MemoUsage {
        let has = |kind| self.est.contains(&kind);
        MemoUsage {
            tx_s: self.tx_s,
            tok_in: self.tokens_in,
            tok_out: self.tokens_out,
            tx_est: has(EstRow::Tx),
            in_est: has(EstRow::In),
            out_est: has(EstRow::Out),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKindRow {
    Done,
    Reopen,
    RescheduleTask,
    RescheduleEvent,
    Delete,
}

/// What a delete took out: the item with every field and reminder.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WholeRow {
    Task(TaskRow),
    Event(EventRow),
}

/// The fields a change sets, before or after.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldsRow {
    Done {
        done: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done_at: Option<i64>,
    },
    Due(Option<WhenRow>),
    Span {
        start: Option<WhenRow>,
        #[serde(default, skip_serializing_if = "EndRow::is_point")]
        end: EndRow,
    },
    /// `{"whole": {"task": …}}` or `{"whole": {"event": …}}`: the `before` of a delete.
    Whole(Box<WholeRow>),
    /// `{"gone": true}`: the `after` of a delete.
    Gone(bool),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRow {
    pub id: u32,
    pub memo: u32,
    pub kind: ChangeKindRow,
    pub item: ItemRow,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phrase: String,
    pub before: FieldsRow,
    pub after: FieldsRow,
    pub at: i64,
    pub stamp: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub undone: bool,
    /// The further items of a change chosen for several candidates; absent for
    /// one item, which is what every older record means.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<MoreRow>,
}

/// One further item of a change: what the record has once for its own item (a delete's `before`
/// carries the whole item here as well).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoreRow {
    pub item: ItemRow,
    pub before: FieldsRow,
    pub after: FieldsRow,
    pub stamp: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingRow {
    Change {
        kind: ChangeKindRow,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        phrase: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_clock: Option<String>,
        #[serde(default, skip_serializing_if = "OriginRow::is_unknown")]
        origin: OriginRow,
    },
    Series {
        task: BodyRow,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<RuleRow>,
    },
    Reminder {
        item: ItemRow,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        phrase: String,
    },
    /// The small hours' question: `began` and `other` are dates.
    Day {
        word: DayWordRow,
        began: String,
        other: String,
    },
}

/// The word of a [`PendingRow::Day`].
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayWordRow {
    Tomorrow,
    DayAfter,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRow {
    pub id: u32,
    pub memo: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub pending: PendingRow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<ItemRow>,
    /// The recording of the user's answer, deleted with the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<u32>,
    pub asked: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moment: Option<i64>,
}

/// The zone names of the places of an item that carry one: its due
/// date or start, and its reminders by position.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ZonesRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<(u16, String)>,
}

/// One item of a `zone.reread` / `zone.undo`: only the zone names change, `before` to `after`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RereadRow {
    pub item: ItemRow,
    pub before: ZonesRow,
    pub after: ZonesRow,
}

/// A reminder an answer adds to an item that exists: the one change an
/// outcome makes to a row it did not create. The item takes `stamp` as its `changed`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderAddRow {
    pub item: ItemRow,
    pub reminder: ReminderRow,
    pub stamp: i64,
}

/// What a memo's answer, or the answer to one of its questions, adds: all of it is
/// stored together. New rows only; a row whose id exists is refused (`reminders` is the exception:
/// it adds to an item that must exist).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    pub projects: Vec<ProjectRow>,
    pub tags: Vec<TagRow>,
    pub tasks: Vec<TaskRow>,
    pub events: Vec<EventRow>,
    /// Each is applied to its item as well: the item takes the change's `after` and its `stamp`.
    pub changes: Vec<ChangeRow>,
    pub questions: Vec<QuestionRow>,
    /// Reminders an answer places on existing items; only `question.answer` carries them.
    pub reminders: Vec<ReminderAddRow>,
    /// Lines for the memo's notes (what was cut, dropped or not found).
    pub notes: Vec<String>,
}

/// One line of the snapshot after its header (`{"t":"task",…}`). `read_snapshot` does not use the
/// derived reading (serde buffers the whole line to find the tag): it looks at the line's first
/// bytes and reads the row type directly (`codec::parse_line`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Line {
    Project(ProjectRow),
    Tag(TagRow),
    Task(TaskRow),
    Event(EventRow),
    Memo(MemoRow),
    Question(QuestionRow),
    Change(ChangeRow),
    Gone(GoneRow),
    Pend(PendRow),
}

/// The counters that keep an id from being used twice (`NextIds`).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextRow {
    pub task: u32,
    pub event: u32,
    pub project: u32,
    pub tag: u32,
    pub question: u32,
    pub change: u32,
    pub series: u32,
}

/// Line 1 of the snapshot.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub kind: String,
    pub schema: u32,
    /// The last journal record folded into this snapshot.
    pub seq: u64,
    pub next: NextRow,
}

/// The last line of the snapshot: the number of lines before it and their CRC-32.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct End {
    pub end: usize,
    pub crc: String,
}

/// A journal operation. It carries the data it results in, so folding it never
/// decides anything: the rules live where the operation is made. It is written as `"op":"<name>"`
/// and the fields below it, flat in the record (`op_serde`).
#[derive(Clone, PartialEq, Eq)]
pub enum Op {
    /// A memo's whole result, in one record.
    Commit {
        memo: MemoRow,
        outcome: Outcome,
    },
    /// Creates a task or replaces the one with this id.
    TaskSet {
        task: TaskRow,
    },
    /// Marks done or reopens; a reopened task has no done time.
    TaskDone {
        id: u32,
        done: bool,
        done_at: Option<i64>,
    },
    TaskDelete {
        id: u32,
    },
    /// The instances of one series in one record: every row of `tasks` carries
    /// the same `series` and is created or replaces the instance with its id; the tasks of
    /// `delete` go. A record that makes a series, changes it or ends it is all of it or none.
    SeriesSet {
        tasks: Vec<TaskRow>,
        delete: Vec<u32>,
    },
    EventSet {
        event: EventRow,
    },
    EventDelete {
        id: u32,
    },
    ProjectSet {
        project: ProjectRow,
    },
    /// The tasks of `from` move to `into`; `from` is deleted. With `alias`, its name and its
    /// aliases stay as aliases of `into` as far as `P_ALIASES_MAX` leaves room (absent = false: the older
    /// firmware drops them).
    ProjectMerge {
        from: u32,
        into: u32,
        alias: bool,
    },
    /// The tasks of the project go to `Inbox`.
    ProjectDelete {
        id: u32,
    },
    TagSet {
        tag: TagRow,
    },
    TagMerge {
        from: u32,
        into: u32,
    },
    TagDelete {
        id: u32,
    },
    /// Discards the question and its pending change; `note` goes to the memo's notes.
    QuestionDrop {
        id: u32,
        note: String,
    },
    /// The recording of the user's answer is tied to the question; an answer
    /// recorded before replaces it.
    QuestionTie {
        id: u32,
        answer: u32,
    },
    /// The question is answered: what the answer made is stored and the question goes.
    QuestionAnswer {
        id: u32,
        outcome: Outcome,
    },
    /// The single candidate's change is applied and the question goes.
    QuestionYes {
        id: u32,
        outcome: Outcome,
    },
    /// The small hours' question is answered, `n` 1 for the day that has just begun (nothing moves)
    /// or 2 for the other (every candidate moved one day on, as one change in `changes`). A firmware
    /// from before this op stops reading the journal here.
    QuestionPick {
        id: u32,
        n: u8,
        outcome: Outcome,
    },
    /// Puts the item back to the change's `before` and marks the change undone.
    ChangeUndo {
        id: u32,
    },
    /// A reminder's state; the item's `changed` stamp stays.
    Reminder {
        item: ItemRow,
        index: u16,
        state: ReminderStateRow,
    },
    /// Deletes the memo's result, its questions and its change records. The tasks and events it
    /// made go too, unless `keep_items`; kept ones become `source deleted`.
    MemoDelete {
        memo: u32,
        keep_items: bool,
    },
    /// The first zone saved: the places of the items that were placed
    /// while no zone was saved and still lie ahead take `zone` as the zone they were meant in. The
    /// local dates and times stay. `id` is the record's `at`, the number the device keeps to offer
    /// the undo.
    ZoneReread {
        id: u32,
        zone: String,
        items: Vec<RereadRow>,
    },
    /// Puts the places of a `zone.reread` back (`id` is its id); the rows say which, as the fold
    /// decides nothing.
    ZoneUndo {
        id: u32,
        items: Vec<RereadRow>,
    },
    /// Links after confirmed pushes, one record per pushed batch: the items
    /// stay as they are. A row of an item that is gone since is skipped.
    LinkSet {
        c: u8,
        e: Epoch,
        rows: Vec<LinkSetRow>,
    },
    /// Every link of the connection (`c`, `e`), or of one list, dropped; the items stay (Disconnect,
    /// a list unchosen or gone, the calendar changed). The connection's tombstones and pending
    /// creates go with them.
    LinkDrop {
        c: u8,
        e: Epoch,
        list: Option<String>,
    },
    /// Tombstones the other side confirmed, by remote id (`ids`: those of items that are no occurrence; `occ`: those of
    /// one occurrence of a series, by id and occurrence); `renew` sets the version of a tombstone whose item
    /// the other side changed after the device deleted it and the device's delete stands.
    LinkGone {
        c: u8,
        ids: Vec<String>,
        occ: Vec<ConfirmRow>,
        renew: Vec<RenewRow>,
    },
    /// A Google Tasks create about to be sent; its `link.set` clears it. The moment is
    /// the record's own `at` (a flattened `at` would clash with it).
    ConnPending {
        c: u8,
        e: Epoch,
        task: u32,
    },
    /// Events past the window removed locally, with no tombstone.
    ConnTrim {
        c: u8,
        events: Vec<u32>,
    },
    /// A data file merged or restored: the rows to
    /// create or replace, ids already resolved by the plan, in one record, so a power cut leaves the
    /// agenda as it was or as merged. An older firmware stops reading the journal here.
    /// `from` is the file's device name, `same` whether it is this device's own. The rows are
    /// [`Packed`]: the line is the same JSON, but a record of two thousand tasks
    /// is two buffers in memory, not a few dozen thousand small blocks of the internal heap.
    Import {
        from: String,
        same: bool,
        projects: Packed<ProjectRow>,
        tags: Packed<TagRow>,
        tasks: Packed<TaskRow>,
        events: Packed<EventRow>,
        questions: Packed<QuestionRow>,
    },
}

impl Op {
    /// The operation's name, as it is written in the journal.
    pub fn name(&self) -> &'static str {
        match self {
            Op::Commit { .. } => "commit",
            Op::TaskSet { .. } => "task.set",
            Op::TaskDone { .. } => "task.done",
            Op::TaskDelete { .. } => "task.delete",
            Op::SeriesSet { .. } => "series.set",
            Op::EventSet { .. } => "event.set",
            Op::EventDelete { .. } => "event.delete",
            Op::ProjectSet { .. } => "project.set",
            Op::ProjectMerge { .. } => "project.merge",
            Op::ProjectDelete { .. } => "project.delete",
            Op::TagSet { .. } => "tag.set",
            Op::TagMerge { .. } => "tag.merge",
            Op::TagDelete { .. } => "tag.delete",
            Op::QuestionDrop { .. } => "question.drop",
            Op::QuestionTie { .. } => "question.tie",
            Op::QuestionAnswer { .. } => "question.answer",
            Op::QuestionYes { .. } => "question.yes",
            Op::QuestionPick { .. } => "question.pick",
            Op::ChangeUndo { .. } => "change.undo",
            Op::Reminder { .. } => "reminder",
            Op::MemoDelete { .. } => "memo.delete",
            Op::ZoneReread { .. } => "zone.reread",
            Op::ZoneUndo { .. } => "zone.undo",
            Op::LinkSet { .. } => "link.set",
            Op::LinkDrop { .. } => "link.drop",
            Op::LinkGone { .. } => "link.gone",
            Op::ConnPending { .. } => "conn.pending",
            Op::ConnTrim { .. } => "conn.trim",
            Op::Import { .. } => "import",
        }
    }
}

/// Who made a change: the words of the outlet's `source`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Src {
    /// A memo's organising answer or the user's spoken answer to a question.
    Voice,
    /// The device's own buttons and clock: the Tasks screen, the Questions screen, alarms, the zone.
    Device,
    /// The device's web page.
    Page,
    /// A command that came back from the user's workflow.
    Outlet,
    /// A change read from a calendar or task service, and the connectors' own bookkeeping.
    Connector,
}

impl Src {
    /// The word as it is written in the journal and in the outlet's events.
    pub const fn name(self) -> &'static str {
        match self {
            Src::Voice => "voice",
            Src::Device => "device",
            Src::Page => "page",
            Src::Outlet => "outlet",
            Src::Connector => "connector",
        }
    }
}

impl Op {
    /// The source of an operation whose record does not say (a record from an older firmware):
    /// a memo's commit and a spoken answer are `voice`; the operations only the page makes are `page`;
    /// the rest are `device`. An operation both the page and the buttons can make (`task.done`,
    /// `question.drop`, `question.yes`, `change.undo`, `memo.delete`) can only be a guess here:
    /// `device`.
    pub fn default_source(&self) -> Src {
        match self {
            Op::Commit { .. } | Op::QuestionAnswer { .. } => Src::Voice,
            Op::TaskSet { .. }
            | Op::TaskDelete { .. }
            | Op::SeriesSet { .. }
            | Op::EventSet { .. }
            | Op::EventDelete { .. }
            | Op::ProjectSet { .. }
            | Op::ProjectMerge { .. }
            | Op::ProjectDelete { .. }
            | Op::TagSet { .. }
            | Op::TagMerge { .. }
            | Op::TagDelete { .. }
            | Op::Import { .. } => Src::Page,
            Op::TaskDone { .. }
            | Op::QuestionDrop { .. }
            | Op::QuestionTie { .. }
            | Op::QuestionYes { .. }
            | Op::QuestionPick { .. }
            | Op::ChangeUndo { .. }
            | Op::Reminder { .. }
            | Op::MemoDelete { .. }
            | Op::ZoneReread { .. }
            | Op::ZoneUndo { .. } => Src::Device,
            Op::LinkSet { .. }
            | Op::LinkDrop { .. }
            | Op::LinkGone { .. }
            | Op::ConnPending { .. }
            | Op::ConnTrim { .. } => Src::Connector,
        }
    }
}

/// One line of the journal: when it was made, in which order, and what it did.
///
/// `src` and `cmd` are optional on read, so every older line reads and
/// writes back byte for byte; `src` is written on every new record. An older firmware's reader
/// ignores both (no `deny_unknown_fields`).
#[derive(Clone, PartialEq, Eq)]
pub struct Record {
    /// One more than the record before it; a snapshot that holds a record has `seq` at least this.
    pub seq: u64,
    /// UTC seconds; the stamp the operation's side effects take (`changed`).
    pub at: i64,
    /// Who made the change; `None` only on a record written by an older firmware.
    pub src: Option<Src>,
    /// The command that made it, `"<batch>/<index>"`; only on a record of source `outlet`.
    pub cmd: Option<String>,
    pub op: Op,
}

impl Record {
    /// A new record, its source written.
    pub fn new(seq: u64, at: i64, src: Src, op: Op) -> Record {
        Record {
            seq,
            at,
            src: Some(src),
            cmd: None,
            op,
        }
    }

    /// Who made the change: the record's own word, else the operation's.
    pub fn source(&self) -> Src {
        self.src.unwrap_or_else(|| self.op.default_source())
    }

    /// The `cmd` of a command's record as `(batch, index)`. `None` when the record has none or it is
    /// not of the form `<batch>/<number>`.
    pub fn command(&self) -> Option<(&str, u32)> {
        let (batch, index) = self.cmd.as_deref()?.rsplit_once('/')?;
        Some((batch, index.parse().ok()?)).filter(|(batch, _)| !batch.is_empty())
    }
}

/// The `cmd` of the `index`-th command of `batch`.
pub fn command_ref(batch: &str, index: u32) -> String {
    format!("{batch}/{index}")
}

impl fmt::Debug for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Record #{} {}", self.seq, self.op.name())
    }
}

private_debug!(
    WhenRow,
    OriginRow,
    SourceRow,
    ItemRow,
    RuleRow,
    SeriesRow,
    ReminderSpecRow,
    ReminderStateRow,
    ReminderRow,
    LinkRow,
    SubjectRow,
    LinkSetRow,
    WhatRow,
    GoneRow,
    PendRow,
    EndRow,
    ProjectRow,
    TagRow,
    BodyRow,
    TaskRow,
    EventRow,
    MemoRow,
    ChangeKindRow,
    WholeRow,
    FieldsRow,
    ChangeRow,
    MoreRow,
    PendingRow,
    QuestionRow,
    ReminderAddRow,
    ZonesRow,
    RereadRow,
    Outcome,
    Line,
    NextRow,
    Header,
    End,
);
