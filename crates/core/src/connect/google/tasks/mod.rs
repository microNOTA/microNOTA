// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Tasks half of Google for the connectors: the account's task lists to choose from ([`Lists`]), one list's tasks read by
//! the time of the last read ([`Read`]) and written back ([`Write`], which also makes and renames lists).
//!
//! * `read`: `tasks.list` with `updatedMin`, `showDeleted`, `showHidden` and `showCompleted`, the cursor and the place a cut read
//!   goes on from; a read without a cursor lists every live task of the list.
//! * `task`: one task both ways, [`RawTask`] read with borrowed strings, [`map`] to the device's terms, [`body`] for an `insert`
//!   or a `PATCH`. A due date is a date only; there is no priority, tag or reminder.
//! * `write`: `insert` (no id of ours), `PATCH` with our fields, `delete`, a move as a create and a delete, lists.
//! * `lists`: `users/@me/lists`.

mod lists;
mod read;
mod task;
mod write;

pub use lists::Lists;
pub use read::{Read, ReadSpec};
pub use task::{body, deleted, fields, gone, link_of, map, same, Mapped, RawTask, FIELDS};
pub use write::Write;
