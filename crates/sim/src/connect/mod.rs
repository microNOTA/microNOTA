// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The other side of a connection in the simulation:
//! [`FakeRemote`] is a generic scripted calendar or task list that speaks `nota_core::connect::conv`'s words:
//! it answers a read with `RemoteItem`s in `Batch`es and a push with `Pushed` and `Refusal` steps, or fails with a
//! `Class`, through a [`Talk`] that is a `Conversation`, so the phase and the App are tested before any protocol exists.
//!
//! `remote` holds the other side (items with versions and change times, creates with keys, deletes, conflicts, throttling,
//! oversized items, an answer lost after the other side applied it, and the record of every read and push; `remote/lists` its task
//! lists); `talk` the
//! conversation it hands out. `World.remotes` holds one per slot. CalDAV's, Microsoft's and Google's fakes (`FakeDav`,
//! `FakeGraph` in `graph`, `FakeGoogle` in `google`) come with their protocols and answer at the byte level; this one never builds a request.

mod dav;
pub mod google;
pub mod graph;
mod remote;
mod talk;

#[cfg(test)]
mod tests;

pub use dav::{
    sample_event, sample_todo, Comp, FakeDav, Fault, Late, Layout, Report, Sent, Stored, Style,
    Target, Tokens,
};
pub use google::FakeGoogle;
pub use graph::FakeGraph;
pub use nota_core::connect::Put;
pub use remote::{Call, FakeRemote, Order, Reply, Said, Seen, TokenCall};
pub use talk::{Settled, Talk};
