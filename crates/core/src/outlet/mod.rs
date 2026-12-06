// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet: what the device tells the user's n8n and what n8n asks back. Pure: no I/O; the platform sends, the store keeps the outbox.
//!
//! * [`derive`]: the events of a journal record and of a memo's own changes.
//! * [`wire`]: the published shapes (`docs/outlet/`): the request envelope, events, the records
//!   of tasks, events, memos and questions (the API's and the data file's shapes too), the gap,
//!   the command batch and its results. `K_OUT_FORMAT` is in every top-level shape.
//! * [`settings`]: the Outlet group's settings, the URL and token rules, the `outsw` word and the
//!   question a changed URL asks.
//! * [`audio`]: the audio request's multipart body and its deadline.
//! * [`answer`], [`state`]: the answer classes and the log line, and the outbox's state and the
//!   status line.
//! * [`batch`]: the lines of the next request and its body, from the index and the state.
//! * [`command`]: a pull's commands checked and their targets found, before the agenda's rules plan them.
//! * [`line`], [`index`]: the outbox's lines on the card and the store's index of the pending ones
//!   (`nota-storage::outbox` keeps the file).
//! * [`http`]: the headers of an outlet request and the rule that tells a certificate that does
//!   not verify from a clock that is wrong.
//! * [`sendtest`]: where the page's Send test stands and how it ended.
//! * [`existing`]: **Send existing data**: the event each memo gets, the counts the confirmation names, the
//!   audio box's total and the slices of 50.
//! * [`undo`]: the lines of `UNDO.JSL`, a command change's before-row and the page edit that undoes it.
//! * [`webdelay`]: the short delay of web mode before a delivery.
//! * [`phase`]: the values the session's outlet phase passes between the machine, the `store` and
//!   the `tx` thread.

pub mod answer;
pub mod audio;
pub mod batch;
pub mod command;
pub mod derive;
pub mod existing;
pub mod http;
pub mod index;
pub mod line;
pub mod phase;
pub mod sendtest;
pub mod settings;
pub mod state;
pub mod undo;
pub mod webdelay;
pub mod wire;

#[cfg(test)]
mod tests;
