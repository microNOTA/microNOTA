// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The master copy's records: tasks, events, projects, tags, memo results, questions and change
//! records, with Vikunja's field names.
//!
//! Every record is `Copy` and owns no heap: text is a [`TextRef`] and a list is a [`List`] into the
//! [`Agenda`]'s arena and pools (see `arena`). Ids are stable and never reused. Dates are the local
//! values the speaker meant with the zone they were meant in ([`When`]); instants
//! ([`UnixSecs`]) are UTC. Field names follow Vikunja where a field exists there.
//!
//! A task, event or project may hold a [`Link`] to the other side of a connection, the
//! agenda two small tables of unconfirmed deletes and creates about to be sent (`links`).
//!
//! The records print offsets, never text, in `Debug` (a transcript's words are private).
//!
//! `Inbox` is `ProjectId::INBOX`, not counted in the project limit. A record is built by pushing
//! its texts and lists (`add_text`, `add_ids`, `add_texts`, `add_reminders`) and then
//! `add_task(|id| Task::new(..))`, whose closure gets the new id; beyond `P_CAPACITY` that is
//! `Error::Full(kind)`. `restore_*` and `set_next_ids` are for the snapshot and the journal.

mod compact;
pub mod image;
mod links;
mod store;

pub use store::{Agenda, Error, Footprint, Kind, NextIds, Slots, BLOCKS, LEGS_MAX};

/// Most reminders one task or event is given (a round-1 answer is cut to it, an answer's reminder
/// is refused beyond it).
pub(crate) const REMINDERS_MAX: usize = 5;

/// The start of the memo note that says an item the memo named is on the list already:
/// `organise::commit` writes `Already on the list: <title>`, the workbench shows
/// every note that starts with it. A plain line of the memo's `notes`, so an older card and
/// firmware read it as any other note.
pub const NOTE_ALREADY_LISTED: &str = "Already on the list: ";

use crate::agenda::arena::{Id, List, TextRef};
use crate::agenda::series::Rule;
use crate::connect::Link;
use crate::date::{CivilDate, Clock};
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::usage::MemoUsage;

macro_rules! ids {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u32);

        impl $name {
            /// `None` for 0, which no item ever has.
            pub const fn new(raw: u32) -> Option<$name> {
                if raw == 0 { None } else { Some($name(raw)) }
            }

            pub const fn get(self) -> u32 {
                self.0
            }
        }

        impl Id for $name {
            fn raw(self) -> u32 {
                self.0
            }

            fn from_raw(raw: u32) -> $name {
                $name(raw)
            }
        }
    )+};
}

ids! {
    TaskId,
    EventId,
    ProjectId,
    TagId,
    QuestionId,
    ChangeId,
    /// The group of tasks one repeat rule made.
    SeriesId,
}

impl ProjectId {
    /// `Inbox`: always there, cannot be deleted or archived.
    pub const INBOX: ProjectId = ProjectId(1);
}

/// A zone name or a model id, kept once and shared by the records that use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sym(pub(crate) u16);

/// A local date with an optional time of day and the zone they were meant in. A date
/// without a time is a whole day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct When {
    pub date: CivilDate,
    pub clock: Option<Clock>,
    pub zone: Sym,
}

/// How sure a date is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Origin {
    Explicit,
    Relative,
    #[default]
    Unknown,
}

/// Where an item came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Made on the page.
    Page,
    Memo(RecordingId),
    /// Made from a memo that was deleted while the item was kept: shown as `source deleted`.
    Deleted,
}

/// A task or an event (a candidate of a change, a question's subject).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemRef {
    Task(TaskId),
    Event(EventId),
}

/// When a reminder fires: a local moment of its own, or a number of minutes before the
/// item's own time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReminderSpec {
    At {
        date: CivilDate,
        clock: Clock,
        zone: Sym,
    },
    Before(u32),
}

/// Where a reminder stands; the rules that move it are `agenda::reminder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReminderState {
    #[default]
    Pending,
    /// Alerts again at this instant.
    Snoozed(UnixSecs),
    Dismissed,
    Alerted,
    Missed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reminder {
    pub spec: ReminderSpec,
    pub state: ReminderState,
    /// Came from the other side of a connection: rings only while the connection's switch is on.
    pub other: bool,
}

impl Reminder {
    pub const fn new(spec: ReminderSpec) -> Reminder {
        Reminder {
            spec,
            state: ReminderState::Pending,
            other: false,
        }
    }
}

/// Why a task repeats: the group and its rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Series {
    pub id: SeriesId,
    pub rule: Rule,
}

/// What a task is, apart from its bookkeeping: also what a withheld series holds until its question
/// is answered (`Pending::Series`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskBody {
    pub title: TextRef,
    /// May be empty.
    pub description: TextRef,
    pub project: ProjectId,
    pub tags: List<TagId>,
    /// 0 unset, 1 low … 5 do now (Vikunja's scale).
    pub priority: u8,
    pub due: Option<When>,
    /// The speaker's words for the date, kept even when no date survived the check.
    pub date_phrase: TextRef,
    pub date_origin: Origin,
    pub reminders: List<Reminder>,
}

impl TaskBody {
    /// A task with a title in `project` and nothing else.
    pub const fn new(title: TextRef, project: ProjectId) -> TaskBody {
        TaskBody {
            title,
            description: TextRef::EMPTY,
            project,
            tags: List::EMPTY,
            priority: 0,
            due: None,
            date_phrase: TextRef::EMPTY,
            date_origin: Origin::Unknown,
            reminders: List::EMPTY,
        }
    }
}

/// A task. Marking it done never deletes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Task {
    pub id: TaskId,
    pub body: TaskBody,
    pub done: bool,
    /// Cleared when the task is reopened; `None` too for a task done with no clock.
    pub done_at: Option<UnixSecs>,
    pub series: Option<Series>,
    pub source: Source,
    pub created: UnixSecs,
    /// Every change sets it; an undo compares it.
    pub changed: UnixSecs,
    /// The slot for feature 007.
    pub remote_id: TextRef,
    /// The other side's identity of it, set by a connection.
    pub link: Option<Link>,
}

impl Task {
    pub const fn new(id: TaskId, body: TaskBody, source: Source, at: UnixSecs) -> Task {
        Task {
            id,
            body,
            done: false,
            done_at: None,
            series: None,
            source,
            created: at,
            changed: at,
            remote_id: TextRef::EMPTY,
            link: None,
        }
    }
}

/// How an event ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum End {
    /// No end and no length: a point in the day, never an invented end.
    #[default]
    Point,
    Until {
        date: CivilDate,
        clock: Option<Clock>,
    },
    /// Minutes.
    Length(u32),
}

/// An event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub id: EventId,
    pub title: TextRef,
    /// `None` is an undated event: kept, listed apart, never on a calendar day.
    pub start: Option<When>,
    pub end: End,
    pub place: TextRef,
    pub people: List<TextRef>,
    pub notes: TextRef,
    pub reminders: List<Reminder>,
    pub date_phrase: TextRef,
    pub date_origin: Origin,
    pub source: Source,
    pub created: UnixSecs,
    pub changed: UnixSecs,
    /// The slot for feature 008.
    pub remote_id: TextRef,
    /// The other side's identity of it.
    pub link: Option<Link>,
}

impl Event {
    /// An undated point event with a title and nothing else.
    pub const fn new(id: EventId, title: TextRef, source: Source, at: UnixSecs) -> Event {
        Event {
            id,
            title,
            start: None,
            end: End::Point,
            place: TextRef::EMPTY,
            people: List::EMPTY,
            notes: TextRef::EMPTY,
            reminders: List::EMPTY,
            date_phrase: TextRef::EMPTY,
            date_origin: Origin::Unknown,
            source,
            created: at,
            changed: at,
            remote_id: TextRef::EMPTY,
            link: None,
        }
    }

    /// No start time; an undated event is not all-day.
    pub fn all_day(&self) -> bool {
        matches!(self.start, Some(When { clock: None, .. }))
    }

    pub fn is_undated(&self) -> bool {
        self.start.is_none()
    }
}

/// A project. One level of nesting at most, `Inbox` neither parent nor child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub title: TextRef,
    /// `normalise::key` of the title: how a spoken name finds it.
    pub key: TextRef,
    pub description: TextRef,
    /// Up to `P_ALIASES_MAX` other names a memo may use for it; their keys are
    /// made when compared, so a list costs no second copy.
    pub aliases: List<TextRef>,
    pub archived: bool,
    pub order: u32,
    pub changed: UnixSecs,
    /// The project it is a sub-project of; a parent has none of its own.
    pub parent: Option<ProjectId>,
    /// The other side's list it is synced with; its `id` is the list's.
    pub link: Option<Link>,
}

/// A tag, Vikunja's label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    pub id: TagId,
    pub name: TextRef,
    pub key: TextRef,
    pub changed: UnixSecs,
}

/// A memo's result. People are names kept here and on events, nothing more.
/// Lists name what the memo made; an item deleted since is skipped by the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoRecord {
    pub memo: RecordingId,
    pub title: TextRef,
    /// Up to `P_SUMMARY_MAX` bullets.
    pub summary: List<TextRef>,
    pub tags: List<TagId>,
    pub people: List<TextRef>,
    pub projects: List<ProjectId>,
    /// The tasks and events it created.
    pub tasks: List<TaskId>,
    pub events: List<EventId>,
    pub changes: List<ChangeId>,
    /// What was cut, dropped or not found, one line each.
    pub notes: List<TextRef>,
    pub model: Sym,
    pub schema: u32,
    pub at: UnixSecs,
    /// What the memo cost; `None` for a result committed by an older firmware.
    pub usage: Option<MemoUsage>,
}

/// What a change does to an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Done,
    Reopen,
    RescheduleTask,
    RescheduleEvent,
    /// Takes the item out of the agenda; its change record keeps all of it.
    Delete,
}

/// The fields a change sets, before or after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fields {
    Done {
        done: bool,
        done_at: Option<UnixSecs>,
    },
    Due(Option<When>),
    /// An event keeps its length when rescheduled.
    Span {
        start: Option<When>,
        end: End,
    },
    /// The `before` of a delete: the whole item, which the agenda holds as the record's
    /// [`Kept`] (a record stays `Copy` and small; only a delete pays for the item).
    Whole,
    /// The `after` of a delete.
    Gone,
}

/// The task or event a voice delete took out, kept under the id of the change that did it.
/// An undo puts it back as it was, `changed` stamp and reminder states included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptItem {
    Task(Task),
    Event(Event),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    pub change: ChangeId,
    /// 0 for the record's own item, else the [`Part`]'s index.
    pub index: u8,
    pub item: KeptItem,
}

/// One further item of a change that several candidates were chosen for ("both"):
/// the record's own `item`, `before`, `after` and `stamp` are leg 0, the parts are legs 1, 2, … of
/// the same change, undone together. A part is `Copy` and holds no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub change: ChangeId,
    /// From 1, in the order the record lists them.
    pub index: u8,
    pub item: ItemRef,
    pub before: Fields,
    pub after: Fields,
    pub stamp: UnixSecs,
}

/// One item of a change: the record's own (index 0) or a [`Part`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leg {
    pub index: u8,
    pub item: ItemRef,
    pub before: Fields,
    pub after: Fields,
    pub stamp: UnixSecs,
}

/// A change a memo applied, with what it needs to be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeRecord {
    pub id: ChangeId,
    pub memo: RecordingId,
    pub kind: ChangeKind,
    pub item: ItemRef,
    /// The item's title when it was changed, for the workbench once the item is gone.
    pub title: TextRef,
    /// The speaker's words for the item.
    pub phrase: TextRef,
    pub before: Fields,
    pub after: Fields,
    pub at: UnixSecs,
    /// The item's `changed` stamp right after this change: an undo made when it differs asks first.
    pub stamp: UnixSecs,
    pub undone: bool,
}

/// The word of the small hours' question: which relative day the speaker used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayWord {
    Tomorrow,
    DayAfter,
}

/// What a question holds until it is answered, dropped or expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// A change with several possible candidates.
    Change {
        kind: ChangeKind,
        phrase: TextRef,
        new_date: Option<CivilDate>,
        new_clock: Option<Clock>,
        origin: Origin,
    },
    /// A repeating task not yet created; `rule` is `None` where the device could not read it.
    Series { task: TaskBody, rule: Option<Rule> },
    /// The item exists, without this reminder.
    Reminder { item: ItemRef, phrase: TextRef },
    /// Which day "tomorrow" meant for a memo recorded in the small hours: its
    /// candidates were placed on `began`, the day that has just begun; `other` is the day after it.
    Day {
        word: DayWord,
        began: CivilDate,
        other: CivilDate,
    },
}

/// A question waiting for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Question {
    pub id: QuestionId,
    pub memo: RecordingId,
    /// In the memo's language; or empty where the device words it.
    pub text: TextRef,
    pub pending: Pending,
    pub candidates: List<ItemRef>,
    /// The recording of the user's answer, deleted with the question.
    pub answer: Option<RecordingId>,
    pub asked: UnixSecs,
    /// The moment the question is about; once it has passed the question drops.
    pub moment: Option<UnixSecs>,
}
