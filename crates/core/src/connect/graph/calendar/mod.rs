// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar half of Microsoft Graph: the account's calendars to choose from ([`Calendars`]), a calendar's events read
//! through its windowed delta ([`Read`]) and written back ([`Write`]); the Tasks row's half is `todo`'s.
//!
//! * `read`: `calendarView/delta`, the window with its slack, the margin of events beyond it, the removed entries looked at,
//!   the rebase when the window has slid, the cursor and the page a cut read goes on from.
//! * `margin`: [`Margin`], the ids and start days of what lies beyond the window, as the lines the card holds.
//! * `event`: one event both ways, [`RawEvent`] read with borrowed strings, [`map`] to the device's terms, [`body`] for a
//!   create or a `PATCH`.
//! * `write`: create with `transactionId`, `PATCH` with our fields, `DELETE`, each conditional on the linked version.
//! * `calendars`: `GET calendars`, the ones that may be written to.

mod calendars;
mod event;
mod margin;
mod read;
mod write;

pub use calendars::Calendars;
pub use event::{body, canon, fields, first_day, map, Canon, Mapped, RawEvent};
pub use margin::Margin;
pub use read::{Read, ReadSpec};
pub use write::Write;
