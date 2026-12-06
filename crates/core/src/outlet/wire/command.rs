// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pull's shapes: the command batch n8n answers with and the results the device reports.
//!
//! A command is named by its batch and its position: `b-18/2` is the third item of batch `b-18`
//! (the results, `STATE.cmd` and the `command` of an event all use it). The item's own `id` is
//! n8n's label and is never interpreted. Reading is lenient: an item that does not parse stays in its
//! place as [`Item::Malformed`], so the numbering holds and it is reported `refused/malformed`;
//! a batch that has no `batch` or no `items` list does not parse.

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::record::{private_debug, End, ItemKind, Local, NewReminder};
use crate::params::K_OUT_FORMAT;

/// `b-18/2`.
pub fn cmd_id(batch: &str, index: u32) -> String {
    format!("{batch}/{index}")
}

/// The batch and the position of a command id; `None` without a `/` and a number after it.
pub fn split_cmd(cmd: &str) -> Option<(&str, u32)> {
    let (batch, index) = cmd.rsplit_once('/')?;
    Some((batch, index.parse().ok()?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOp {
    Create,
    Change,
    Done,
    Reopen,
    Delete,
    /// Sets or, with `""`, clears the external reference.
    SetRef,
}

impl CommandOp {
    pub const ALL: [CommandOp; 6] = [
        CommandOp::Create,
        CommandOp::Change,
        CommandOp::Done,
        CommandOp::Reopen,
        CommandOp::Delete,
        CommandOp::SetRef,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            CommandOp::Create => "create",
            CommandOp::Change => "change",
            CommandOp::Done => "done",
            CommandOp::Reopen => "reopen",
            CommandOp::Delete => "delete",
            CommandOp::SetRef => "set_ref",
        }
    }
}

/// A field of a command: left alone (absent), cleared (`null`) or set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Patch<T> {
    #[default]
    Keep,
    Clear,
    Set(T),
}

impl<T> Patch<T> {
    pub fn is_keep(&self) -> bool {
        matches!(self, Patch::Keep)
    }
}

impl<T: Serialize> Serialize for Patch<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Patch::Keep | Patch::Clear => s.serialize_none(),
            Patch::Set(v) => v.serialize(s),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Patch<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Patch<T>, D::Error> {
        Ok(match Option::<T>::deserialize(d)? {
            Some(v) => Patch::Set(v),
            None => Patch::Clear,
        })
    }
}

/// The fields a `create` sets and a `change` lays over the item: the ones the item has, named as
/// its record names them. A date is in the device's zone. Absent fields are left alone; where
/// `Patch` is used, `null` clears.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// A task's due date.
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub due: Patch<Local>,
    /// An event's start.
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub start: Patch<Local>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub end: Patch<End>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub people: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    /// A project by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Tags by name: the whole list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// The whole list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminders: Option<Vec<NewReminder>>,
}

/// The item a command names: by the device's id or by the external reference. Both
/// or neither is malformed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// One command.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// n8n's label for it; the device does not read it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub op: CommandOp,
    pub item: ItemKind,
    /// Absent for `create`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// The item's `changed` as n8n last saw it (UTC); an item changed since is refused as stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<CommandFields>,
    /// The external reference of a `create` or a `set_ref`.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// A place in a batch: a command, or something that is none (reported `refused/malformed`).
#[derive(Clone, PartialEq, Eq)]
pub enum Item {
    Command(Box<Command>),
    Malformed,
}

impl Serialize for Item {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Item::Command(c) => c.serialize(s),
            Item::Malformed => s.serialize_none(),
        }
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Item, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Any {
            Command(Box<Command>),
            Other(IgnoredAny),
        }
        Ok(match Any::deserialize(d)? {
            Any::Command(c) => Item::Command(c),
            Any::Other(_) => Item::Malformed,
        })
    }
}

/// What a pull brings: one batch, in order.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandBatch {
    /// n8n's id for the batch; the device reports it back (`pull.after`).
    pub batch: String,
    pub items: Vec<Item>,
}

fn current_format() -> u32 {
    K_OUT_FORMAT
}

/// The body of an answer that carries commands: `{"format":1,"commands":{…}}`. A missing `format`
/// reads as the current one; the check of a newer one is the classifier's.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullAnswer {
    #[serde(default = "current_format")]
    pub format: u32,
    pub commands: CommandBatch,
}

/// The `commands` of an answer are there and are not a batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadCommands;

impl PullAnswer {
    pub fn new(commands: CommandBatch) -> PullAnswer {
        PullAnswer {
            format: K_OUT_FORMAT,
            commands,
        }
    }

    /// Reads an answer's body: `None` when it is not JSON or holds no `commands` (a plain
    /// acknowledgement), `Err` when it holds `commands` that are not a batch.
    pub fn read(body: &[u8]) -> Result<Option<PullAnswer>, BadCommands> {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
            return Ok(None);
        };
        if value.get("commands").is_none() {
            return Ok(None);
        }
        serde_json::from_value(value)
            .map(Some)
            .map_err(|_| BadCommands)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOutcome {
    Applied,
    Unchanged,
    /// The item changed on the device after `seen`; its snapshot follows.
    Stale,
    Refused,
}

/// Why a command was refused (`class` of a `refused` result).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalClass {
    /// No item, or the id does not exist.
    Unknown,
    /// Two items carry the reference.
    Ambiguous,
    /// A rule of the device (a date it refuses, an end not after the start, a project or tag it
    /// does not know). A field too long is `Limit`.
    Invalid,
    /// A limit (`P_PULL_MAX`, capacity).
    Limit,
    Malformed,
}

impl CommandOutcome {
    pub const ALL: [CommandOutcome; 4] = [
        CommandOutcome::Applied,
        CommandOutcome::Unchanged,
        CommandOutcome::Stale,
        CommandOutcome::Refused,
    ];
}

impl RefusalClass {
    pub const ALL: [RefusalClass; 5] = [
        RefusalClass::Unknown,
        RefusalClass::Ambiguous,
        RefusalClass::Invalid,
        RefusalClass::Limit,
        RefusalClass::Malformed,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResultKind {
    #[serde(rename = "command.result")]
    CommandResult,
}

/// The outcome of one command.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    /// `b-18/2`.
    pub cmd: String,
    pub outcome: CommandOutcome,
    /// Only of a `refused` command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<RefusalClass>,
}

/// One record per batch, at the head of the next delivery.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResults {
    pub kind: ResultKind,
    pub format: u32,
    pub batch: String,
    pub results: Vec<CommandResult>,
}

impl CommandResults {
    pub fn new(batch: &str, results: Vec<CommandResult>) -> CommandResults {
        CommandResults {
            kind: ResultKind::CommandResult,
            format: K_OUT_FORMAT,
            batch: batch.to_owned(),
            results,
        }
    }
}

private_debug!(
    CommandFields,
    Target,
    Command,
    Item,
    CommandBatch,
    PullAnswer,
    CommandResult,
    CommandResults,
);
