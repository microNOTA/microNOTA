// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The master copy on the card as data: the snapshot's lines, the journal's records and the fold
//! that makes the agenda from them. Pure: no I/O; `nota-storage` reads and writes
//! the files.
//!
//! * `wire`: the serde rows (`TaskRow`, …) and [`Op`] / [`Record`]. `export` makes rows from the
//!   agenda, `import` checks and stores them.
//! * `codec`: a record is one line `<json> <crc32 hex>`; a snapshot is a header line, one line per
//!   item (`{"t":"task",…}`) and an end line with the line count and the CRC-32 of the lines
//!   before it. A line or a file that does not check is an error, never a guess.
//! * [`validate`] then [`apply`]: the record is checked against the agenda *before* it is
//!   appended, so a record on the card always applies; [`apply`] is the only change of the agenda
//!   after a snapshot, live and at load. One memo's whole result is one `commit` record, which is
//!   why a power cut leaves all of it or none.
//! * [`fold`]: the snapshot plus the records after its `seq`.
//! * [`result_json`]: a memo's open copy, `R0000123.ORG`.
//!
//! Connector links add a field to the rows, five bookkeeping ops (`link.set`, `link.drop`, `link.gone`, `conn.pending`,
//! `conn.trim`) and two snapshot tables.
//!
//! A series' id counter is kept above every stored series id (`keep_series`).

mod apply;
mod codec;
mod export;
mod import;
mod op_serde;
mod result;
mod validate;
mod wire;
mod zone;

#[cfg(test)]
mod tests;

use std::fmt;

pub use apply::{apply, fold, Folded, Snapshot};
pub use codec::{
    decode_record, encode_record, read_snapshot, seal, snapshot_image, snapshot_lines,
    snapshot_tie, unseal, Crc32, SnapshotLines,
};
pub use export::rule as rule_row;
pub use result::result_json;
pub use validate::validate;
pub use wire::command_ref;
pub use wire::{
    BodyRow, ChangeKindRow, ChangeRow, ConfirmRow, DayWordRow, End, EndRow, EstRow, EventRow,
    FieldsRow, GoneRow, Header, ItemRow, Line, LinkRow, LinkSetRow, MemoRow, MoreRow, NextRow, Op,
    OriginRow, Outcome, PendRow, PendingRow, ProjectRow, QuestionRow, Record, ReminderAddRow,
    ReminderRow, ReminderSpecRow, ReminderStateRow, RenewRow, RereadRow, RuleRow, SeriesRow,
    SourceRow, Src, SubjectRow, TagRow, TaskRow, UsageRow, WhatRow, WhenRow, WholeRow, ZonesRow,
};

use crate::agenda::model::Error as ModelError;

/// The snapshot format this code reads and writes.
pub const SNAPSHOT_SCHEMA: u32 = 1;

/// The `kind` of a snapshot's header.
pub const SNAPSHOT_KIND: &str = "nota-agenda";

/// Why a line, a file or a record was refused. None carries text from the data: a transcript's
/// words are private.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not JSON of the expected shape.
    Syntax,
    /// The checksum of a line or of the snapshot does not match.
    Checksum,
    /// The snapshot has no end line, or the count in it is wrong: it was not written whole.
    Truncated,
    /// Another kind of file, or a schema this firmware does not know.
    Unsupported,
    /// Well formed, but a value the agenda cannot store (a date that does not exist, an id 0).
    Bad,
    /// The agenda refuses it: full, exists, missing.
    Agenda(ModelError),
}

impl From<ModelError> for Error {
    fn from(e: ModelError) -> Error {
        Error::Agenda(e)
    }
}

/// A packed list of rows that does not read back is a record that is not well formed.
impl From<crate::packed::Unpackable> for Error {
    fn from(_: crate::packed::Unpackable) -> Error {
        Error::Syntax
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax => f.write_str("not a valid line"),
            Error::Checksum => f.write_str("checksum does not match"),
            Error::Truncated => f.write_str("not written whole"),
            Error::Unsupported => f.write_str("unknown kind or schema"),
            Error::Bad => f.write_str("a value that cannot be stored"),
            Error::Agenda(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}
