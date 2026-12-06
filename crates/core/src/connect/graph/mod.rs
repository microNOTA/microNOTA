// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Microsoft Graph for the connectors: the Calendar row's events ([`calendar`]) and the Tasks row's To Do ([`todo`]).
//!
//! * `calendar`: the calendars to choose from, a calendar's windowed delta read and its events written back ([`Calendars`],
//!   [`Read`], [`Write`], [`Margin`]).
//! * `todo`: the To Do lists, one list's tasks read through its delta and written back ([`todo::Lists`], [`todo::Read`],
//!   [`todo::Write`]).
//! * `serve`: [`Setup`], [`push`], [`read`], [`lists`], the arms the `tx` thread's driver and the sim plug in, one function
//!   each with a branch per row.
//! * `wire`: what the halves share. [`Api`] makes every request (one host, `Auth::Bearer`, one `Prefer` header, links
//!   asked as Graph gave them), [`Special`] is the hook that knows an expired delta, [`Text`] and [`Page`] read an answer
//!   whose strings borrow from its buffer, [`Wall`] and `iso` are the date texts Graph writes.
//! * `zones`: Windows time zone names to the device's IANA names and back ([`zones::iana`], [`zones::windows`]).
//!
//! `todo` is the To Do half: the lists, one list's tasks read through its delta and the tasks and lists written back; it
//! reads and writes through the same `wire` helpers. Nothing here logs or prints a title, an id or a link.

pub mod calendar;
mod serve;
pub mod todo;
pub mod wire;
pub mod zones;

#[cfg(test)]
mod tests;

pub use calendar::{Calendars, Margin, Read, ReadSpec, Write};
pub use serve::{lists, push, read, Setup};
pub use wire::{Api, Page, Special, Text, Wall, API_HOST};
