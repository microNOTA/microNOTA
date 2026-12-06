// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda: tasks, events, projects and their rules. `series`, the master copy's records and their memory (`model`, `arena`),
//! the journal (`journal`), page edits and the device's undo, drop, `YES` and memo delete as records (`edit`),
//! voice changes (`change`), the screens' rows (`screens`), reminders (`reminder`), questions (`question`),
//! the wake path's summary (`index`) and the one day rule (`days`).

pub mod arena;
pub mod change;
pub mod days;
pub mod edit;
pub mod index;
pub mod journal;
pub mod model;
pub mod question;
pub mod reminder;
pub mod screens;
pub mod series;

#[cfg(test)]
pub(crate) mod tests;
