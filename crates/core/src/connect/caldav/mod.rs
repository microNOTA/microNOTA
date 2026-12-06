// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! CalDAV, the connection that needs no sign-in page.
//!
//! * [`Discovery`]: the address the user typed to the calendars and task lists they may pick, as a
//!   [`Conversation`](super::conv::Conversation) (`discover`). Ask it with [`Want::of`] the slot; a result is
//!   [`Found::Collections`] (only collections of that kind that the user may write to), [`Found::Moved`] (another host, for the
//!   page to confirm: start a new `Discovery` at [`Moved::url`] with the host as `confirmed`) or a [`Cause`] (`found`).
//! * [`Probe`], [`Probed`]: the page's look at a server with the typed password, a job for a thread of its own (`probe`).
//! * [`Setup`], [`push`], [`read`], [`lists`], [`layout_of`]: the conversations of an order for the `tx` thread's driver (`serve`).
//! * `scan` keeps what the `multistatus` events say; nothing else of a provider's text is read.

mod discover;
mod found;
mod probe;
mod read;
mod scan;
mod serve;
mod write;

#[cfg(test)]
mod tests;

pub use discover::Discovery;
pub use found::{Cause, Collection, Found, Moved, Want};
pub use probe::{Probe, Probed};
pub use read::{Known, KnownLink, NoLinks, Read, ReadSpec, Table, Versions, LISTING_ONLY};
pub use serve::{layout_of, lists, push, read, Setup};
pub use write::{Layout, Write};
