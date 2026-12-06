// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's published shapes: what the device sends (the request
//! [`Envelope`], [`Event`]s, a [`Gap`], the [`CommandResults`] of a pull) and what n8n answers (a
//! [`PullAnswer`] holding a [`CommandBatch`]).
//!
//! * [`AudioMeta`]: the `meta` part of an audio request.
//! * `record`: the item records (`TaskRecord`, `EventRecord`, `MemoRecord`, `QuestionRecord`),
//!   built from the journal's rows; the device API and the data file show the same shapes.
//! * `json`: the device API's JSON writer, `serde_json` behind core.
//! * `text`: the instants as text (`utc`, `local`, `parse_utc`).
//!
//! Every top-level shape carries `format`, [`K_OUT_FORMAT`], and each constructor sets it. What is
//! read is lenient where the sender is n8n (an unknown field is ignored, a command that does not
//! parse stays in its place as [`Item::Malformed`]) and strict where the sender is the device.
//! `docs/outlet/schema/*.json` is generated from these types' field table. `Debug`
//! prints the type only: the words of a user are private.
//!
//! The records `TaskRecord`, `EventRecord`, `MemoRecord` and `QuestionRecord` are built from the journal's
//! rows with `of` and `from_row`; `K_OUT_FORMAT` is in every top-level shape.
//!
//! A record is built from a journal row: `TaskRecord::from_row(&Agenda, &TaskRow)` (the agenda only
//! names the project and the tags), so a before-row or an import row has one too. Reading is
//! lenient where n8n sends (`Item::Malformed` keeps a bad command's place, `PullAnswer.format`
//! defaults) and strict where the device did.

mod command;
pub mod json;
mod record;
pub mod text;

#[cfg(test)]
pub(crate) mod tests;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

pub use command::{
    cmd_id, split_cmd, BadCommands, Command, CommandBatch, CommandFields, CommandOp,
    CommandOutcome, CommandResult, CommandResults, Item, Patch, PullAnswer, RefusalClass,
    ResultKind, Target,
};
pub use record::{
    change_id, AudioNote, ChangeKind, ChangeNote, Connection, DateOrigin, Day, End, EventRecord,
    ItemKind, ItemRef, ItemSource, Local, MemoFacts, MemoRecord, MemoStates, NewReminder,
    OrganiseState, Pending, PendingKind, QuestionOutcome, QuestionRecord, Reminder, ReminderState,
    RemoteLink, Rule, Series, TaskRecord, TranscribeState, Usage, When,
};

use crate::params::K_OUT_FORMAT;
use crate::time::UnixSecs;
use record::private_debug;

/// What a request is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    /// Events (and perhaps the pull flag).
    Delivery,
    /// A pull alone: no events.
    Pull,
    /// **Send test**.
    Test,
}

impl RequestKind {
    pub const ALL: [RequestKind; 3] = [RequestKind::Delivery, RequestKind::Pull, RequestKind::Test];

    pub const fn as_str(self) -> &'static str {
        match self {
            RequestKind::Delivery => "delivery",
            RequestKind::Pull => "pull",
            RequestKind::Test => "test",
        }
    }
}

/// The kinds of event, each with its own switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    #[serde(rename = "memo.recorded")]
    MemoRecorded,
    #[serde(rename = "memo.transcribed")]
    MemoTranscribed,
    #[serde(rename = "memo.organised")]
    MemoOrganised,
    #[serde(rename = "memo.deleted")]
    MemoDeleted,
    #[serde(rename = "task.changed")]
    TaskChanged,
    #[serde(rename = "event.changed")]
    EventChanged,
    #[serde(rename = "question.settled")]
    QuestionSettled,
}

impl EventKind {
    pub const ALL: [EventKind; 7] = [
        EventKind::MemoRecorded,
        EventKind::MemoTranscribed,
        EventKind::MemoOrganised,
        EventKind::MemoDeleted,
        EventKind::TaskChanged,
        EventKind::EventChanged,
        EventKind::QuestionSettled,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            EventKind::MemoRecorded => "memo.recorded",
            EventKind::MemoTranscribed => "memo.transcribed",
            EventKind::MemoOrganised => "memo.organised",
            EventKind::MemoDeleted => "memo.deleted",
            EventKind::TaskChanged => "task.changed",
            EventKind::EventChanged => "event.changed",
            EventKind::QuestionSettled => "question.settled",
        }
    }
}

/// What happened to the item of a `task.changed` or `event.changed` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Created,
    Changed,
    Done,
    Reopened,
    Deleted,
    /// A change was undone: the item is as it was.
    Undone,
    /// The item as it is now: **Send existing data**, or the device's answer to a stale command.
    Snapshot,
}

impl Operation {
    pub const ALL: [Operation; 7] = [
        Operation::Created,
        Operation::Changed,
        Operation::Done,
        Operation::Reopened,
        Operation::Deleted,
        Operation::Undone,
        Operation::Snapshot,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Operation::Created => "created",
            Operation::Changed => "changed",
            Operation::Done => "done",
            Operation::Reopened => "reopened",
            Operation::Deleted => "deleted",
            Operation::Undone => "undone",
            Operation::Snapshot => "snapshot",
        }
    }
}

/// Who made a change: the speaker, the device's own buttons, the page, a command, or the other
/// side of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Voice,
    Device,
    Page,
    Outlet,
    Connector,
}

impl Source {
    pub const ALL: [Source; 5] = [
        Source::Voice,
        Source::Device,
        Source::Page,
        Source::Outlet,
        Source::Connector,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Source::Voice => "voice",
            Source::Device => "device",
            Source::Page => "page",
            Source::Outlet => "outlet",
            Source::Connector => "connector",
        }
    }
}

/// The data of an event; the event's kind says which.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Data {
    Task(TaskRecord),
    Event(EventRecord),
    Memo(MemoRecord),
    Question(QuestionRecord),
}

impl Data {
    /// Whether this data is what an event of `kind` carries.
    pub fn fits(&self, kind: EventKind) -> bool {
        matches!(
            (kind, self),
            (EventKind::TaskChanged, Data::Task(_))
                | (EventKind::EventChanged, Data::Event(_))
                | (EventKind::QuestionSettled, Data::Question(_))
                | (
                    EventKind::MemoRecorded
                        | EventKind::MemoTranscribed
                        | EventKind::MemoOrganised
                        | EventKind::MemoDeleted,
                    Data::Memo(_)
                )
        )
    }
}

/// When, where and by whom an event was made: what [`Event::new`] needs besides the data.
#[derive(Clone, Copy, Debug)]
pub struct Head<'a> {
    pub id: &'a str,
    /// The moment it happened.
    pub at: UnixSecs,
    /// The device's zone name, and how far its wall clock was ahead of UTC then.
    pub zone: &'a str,
    pub east_secs: i32,
    pub device: &'a str,
    pub source: Source,
}

/// `<epoch>-<n>`: an event's stable id: the epoch is 8 hex digits.
pub fn event_id(epoch: u32, n: u64) -> String {
    format!("{epoch:08x}-{n}")
}

/// One fact the device tells the outlet: the item **after** the change, in full.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Event {
    /// The same on every retry.
    pub id: String,
    pub kind: EventKind,
    pub format: u32,
    /// UTC.
    pub at: String,
    /// The device's zone name and the same moment on its wall clock.
    pub zone: String,
    pub local: String,
    pub device: String,
    pub source: Source,
    /// The command (`b-18/2`) that made a change of source `outlet`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The voice change (`ch-12`) this item's event belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    /// Of `task.changed` and `event.changed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<Operation>,
    pub data: Data,
}

impl Event {
    pub fn new(head: Head<'_>, kind: EventKind, data: Data) -> Event {
        debug_assert!(data.fits(kind), "an event's data is its kind's");
        Event {
            id: head.id.to_owned(),
            kind,
            format: K_OUT_FORMAT,
            at: text::utc(head.at),
            zone: head.zone.to_owned(),
            local: text::local(head.at, head.east_secs),
            device: head.device.to_owned(),
            source: head.source,
            command: None,
            change: None,
            op: None,
            data,
        }
    }

    pub fn with_op(mut self, op: Operation) -> Event {
        self.op = Some(op);
        self
    }

    /// Names the command of `outlet` (`b-18/2`).
    pub fn with_command(mut self, cmd: &str) -> Event {
        self.command = Some(cmd.to_owned());
        self
    }

    /// Names the change of the voice (`ch-12`).
    pub fn with_change(mut self, change: &str) -> Event {
        self.change = Some(change.to_owned());
        self
    }
}

impl<'de> Deserialize<'de> for Event {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Event, D::Error> {
        use serde::de::Error;

        #[derive(Deserialize)]
        struct Raw {
            id: String,
            kind: EventKind,
            format: u32,
            at: String,
            zone: String,
            local: String,
            device: String,
            source: Source,
            #[serde(default)]
            command: Option<String>,
            #[serde(default)]
            change: Option<String>,
            #[serde(default)]
            op: Option<Operation>,
            data: serde_json::Value,
        }

        let raw = Raw::deserialize(d)?;
        let data = match raw.kind {
            EventKind::TaskChanged => serde_json::from_value(raw.data).map(Data::Task),
            EventKind::EventChanged => serde_json::from_value(raw.data).map(Data::Event),
            EventKind::QuestionSettled => serde_json::from_value(raw.data).map(Data::Question),
            _ => serde_json::from_value(raw.data).map(Data::Memo),
        };
        Ok(Event {
            id: raw.id,
            kind: raw.kind,
            format: raw.format,
            at: raw.at,
            zone: raw.zone,
            local: raw.local,
            device: raw.device,
            source: raw.source,
            command: raw.command,
            change: raw.change,
            op: raw.op,
            data: data.map_err(|_| D::Error::custom("data does not fit the kind"))?,
        })
    }
}

/// Events were dropped from a full outbox: how many and the span they covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GapKind {
    #[serde(rename = "gap")]
    Gap,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    pub kind: GapKind,
    pub format: u32,
    pub dropped: u32,
    /// The times (UTC) of the oldest and the newest event dropped.
    pub from: String,
    pub to: String,
}

impl Gap {
    pub fn new(dropped: u32, from: UnixSecs, to: UnixSecs) -> Gap {
        Gap {
            kind: GapKind::Gap,
            format: K_OUT_FORMAT,
            dropped,
            from: text::utc(from),
            to: text::utc(to),
        }
    }
}

/// An entry of a request's `events`: an event, a gap, or the results of a command batch (the last
/// two are sent at the head of a delivery, `K_OUT_PRIORITY`). Told apart by `kind`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outgoing {
    Gap(Gap),
    Results(CommandResults),
    Event(Box<Event>),
}

/// The pull flag of a request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullAsk {
    /// The id of the last command batch the device applied; `null` before any.
    pub after: Option<String>,
}

/// A request to the outlet (`POST <url>`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub format: u32,
    #[serde(rename = "type")]
    pub kind: RequestKind,
    pub device: String,
    /// UTC.
    pub sent: String,
    /// `null` where this request does not ask for commands.
    pub pull: Option<PullAsk>,
    pub events: Vec<Outgoing>,
}

impl Envelope {
    pub fn new(
        kind: RequestKind,
        device: &str,
        sent: UnixSecs,
        pull: Option<PullAsk>,
        events: Vec<Outgoing>,
    ) -> Envelope {
        Envelope {
            format: K_OUT_FORMAT,
            kind,
            device: device.to_owned(),
            sent: text::utc(sent),
            pull,
            events,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioKind {
    #[serde(rename = "audio")]
    Audio,
}

/// The `meta` part of an audio request: which memo and which `memo.recorded` event
/// the recording belongs to. The `audio` part is the WAV.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioMeta {
    pub format: u32,
    #[serde(rename = "type")]
    pub kind: AudioKind,
    pub device: String,
    /// The recording's file name without the extension: `R0000123`.
    pub memo: String,
    /// The id of the memo's `memo.recorded` event; empty where that kind is switched off.
    pub event: String,
    pub length_s: u32,
}

impl AudioMeta {
    pub fn new(device: &str, memo: u32, event: &str, length_s: u32) -> AudioMeta {
        AudioMeta {
            format: K_OUT_FORMAT,
            kind: AudioKind::Audio,
            device: device.to_owned(),
            memo: format!("R{memo:07}"),
            event: event.to_owned(),
            length_s,
        }
    }

    /// The part's JSON text (the `store` builds it, the `tx` thread frames it).
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }
}

private_debug!(Event, Envelope, Gap, Outgoing, Data, PullAsk);

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
