// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Organising a memo with the language model: the answer types and their JSON
//! Schemas, the request bodies and the answer's failure classes and the organise
//! state with its queue, the rounds and the verdicts of the follow-up and the answer.
//! `dayparts` reads vague times and `small_hours` the memos recorded after midnight.

pub mod answer;
pub mod answered;
pub mod commit;
pub mod dayparts;
pub mod limits;
pub mod queue;
pub mod request;
pub mod resolve;
pub mod rounds;
pub mod schema;
pub mod small_hours;

#[cfg(test)]
mod tests;
