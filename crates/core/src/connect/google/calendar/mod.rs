// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar half of Google for the connectors: the account's calendars to choose from ([`Calendars`]), a calendar's events
//! read by the time of the last read ([`Read`]) and written back ([`Write`]); the Tasks row's half is `tasks`'s (it joins
//! `serve`'s arms where they answer `None` for it today).
//!
//! * `read`: `events.list` over the window with `singleEvents`, `updatedMin` and deleted events, the slice for the days that
//!   entered the window, the cursor and the place a cut read goes on from.
//! * `event`: one event both ways, [`RawEvent`] read with borrowed strings, [`map`] to the device's terms, [`body`] for an
//!   `insert` or a `PATCH`.
//! * `write`: `insert` with our id, `PATCH` with our fields, `delete`, each conditional on the linked `etag`.
//! * `calendars`: `calendarList`, the ones that may be written to.

mod calendars;
mod event;
mod read;
mod write;

pub use calendars::Calendars;
pub use event::{
    body, cancelled, fields, gone, id_ok, link_of, map, Home, Mapped, RawEvent, FIELDS,
};
pub use read::{Read, ReadSpec};
pub use write::Write;
