// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The To Do half of Microsoft Graph: the account's lists ([`Lists`]), one list's tasks read through its delta ([`Read`]) and
//! the device's tasks and lists written back ([`Write`]); the Calendar row's half is `calendar`'s.
//!
//! * `lists`: `todo/lists/delta` without a token, the default list first.
//! * `read`: `tasks/delta` with `$expand=linkedResources`, the cursor and the page a cut read goes on from.
//! * `task`: one task both ways, [`RawTask`] read with borrowed strings, [`map`] to the device's terms, [`body`] for a create
//!   or a `PATCH`.
//! * `write`: create with the key as a linked resource, `PATCH` with our fields, `DELETE`, a move as copy and delete, a list
//!   made and renamed.
//! * `look`: what a create of unknown outcome, a move and a list's create look for before they make anything.
//! * `io`: the answer being received and the steps a page is staged into.

mod io;
mod lists;
mod look;
mod read;
mod task;
mod write;

pub use lists::Lists;
pub use read::{Read, ReadSpec};
pub use task::{body, canon, fields, map, Canon, Mapped, RawTask};
pub use write::Write;
