// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Google for the connectors: the Calendar row's events and the Tasks row's lists and tasks.
//!
//! * `calendar`: the calendars to choose from, a calendar's events read by the time of the last read and written back
//!   ([`Calendars`], [`Read`], [`Write`]).
//! * `tasks`: the task lists to choose from, a list's tasks read by the time of the last read and written back
//!   ([`tasks::Lists`], [`tasks::Read`], [`tasks::Write`]).
//! * `serve`: [`Setup`], [`push`], [`read`], [`lists`], the arms the `tx` thread's driver and the sim plug in, one function
//!   each with a branch per row.
//! * `wire`: what the halves share. [`Api`] makes every request (one host, `Auth::Bearer`, the API's root in the path),
//!   [`Special`] is the hook that knows Google's limits and an `updatedMin` that is too old, [`Inbox`] holds one answer,
//!   [`Page`] and [`Staged`] read a page and stage what a read hands on.
//!
//! Both halves read and write through the same `wire` helpers. Nothing here logs or prints a title, an id or a token.

pub mod calendar;
mod serve;
pub mod tasks;
pub mod wire;

#[cfg(test)]
mod tests;

pub use calendar::{Calendars, Read, ReadSpec, Write};
pub use serve::{lists, push, read, Setup};
pub use wire::{Api, Inbox, Page, Special, Staged, API_HOST, CALENDAR, TASKS, TASKS_HOST};
