// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' model: pure data, no I/O.
//!
//! * [`Slot`], [`Kind`], [`Epoch`]: the two rows, the three providers, the identity of one Connect (`slot`).
//! * [`ConnSettings`], [`ClientIds`], [`Defect`]: the `c1`/`c2` blob and the client ids `gcid`, `mcid` (`settings`).
//! * [`Secret`]: the one type for passwords and tokens, with no `Debug`, `Display` or `Serialize` (`secret`).
//! * [`ConnState`]: `Cn.JSN` on the card; [`Problem`], [`Outcome`], [`Reason`] the words it holds (`state`, `problem`).
//! * [`Status`], [`Line`], [`Kinds`]: what the page and `SENDING ›` show, and the providers the toast names (`status`).
//! * [`Wire`], [`WireOp`]: one request's numbers and the `Conn s=… k=…` log line made of them (`wire`).
//! * [`ConnStore`], [`ConnEvent`]: the `store` thread's commands and answers for `NOTA/CONN/` (`store`).
//!
//! * [`endpoints`]: where Microsoft's requests go (its own hosts, or a developer build's LAN stand-in).
//! * [`conv`]: the requests, answers, classes and hosts every provider's conversation shares.
//! * [`apply`]: a remote item's plan, the conflict rule and the keep rule.
//! * [`Link`], [`Gone`], [`Pending`]: a synced item's link and the tombstone and pending-create tables (`link`).
//! * [`Remind`], [`own`], [`merge_other`]: the reminders switches and the reminders of the other side (`remind`).
//! * [`waiting`], [`Waiting`]: what a connection has to send, from the agenda and the state (`scope`).
//! * [`phase`]: the session's connector phase: [`ConnWork`] and the orders, replies and steps the machine, the `app`
//!   and the `tx` thread say to each other.
//! * [`reconcile`], [`Step`], [`moves`], [`recognise`]: the lists as projects, renames and task moves (`lists`).
//! * [`push`]: the next push from what waits, the create key, and the records an answer comes to.
//! * [`window`]: the read's window, the clean-up of events that left it and the capacity rule.
//! * [`first_read`], [`ConnState::again`], `apply::first`: the first sync, reading before pushing and linking what the other
//!   side already holds, and the old items that go out again after *Only new items*.
//!
//! * [`SetupAsk`], [`SetupView`], [`Pick`], [`Offer`]: the page's CalDAV set-up and choose step (`setup`).
//! * [`run`]: the `tx` thread's driver of one conversation at a time over a carrier, and the seam a kind plugs into.
//!
//! * [`Seeds`], [`Back`], [`Redeem`], [`SignView`], [`SignRefusal`]: what the page and the App say about a sign-in (`signin`).
//! * [`oauth`]: signing in to Google and Microsoft, the device's half: PKCE, the state of a Connect, the token requests and
//!   what they answer.
//! * [`graph`]: Microsoft Graph, the Calendar row's windowed delta read and writes.
//! * [`google`]: Google Calendar, the Calendar row's read by the time of the last read, its slice for the days that entered
//!   the window and its writes.
//!
//! The providers follow in this module.

pub mod apply;
pub mod caldav;
pub mod conv;
pub mod endpoints;
pub mod google;
pub mod graph;
mod link;
mod lists;
pub mod oauth;
pub mod phase;
mod problem;
pub mod push;
mod remind;
pub mod run;
mod scope;
mod secret;
mod settings;
mod setup;
mod signin;
mod slot;
mod state;
mod status;
mod store;
pub mod window;
mod wire;

#[cfg(test)]
mod tests;

pub use link::{Gone, Link, Pending, Subject, What, LINK_MAX};
pub use lists::{
    list_for, moves, project_for, recognise, reconcile, Merge, Moved, RemoteList, Step,
};
pub use phase::{ConnWork, Job, Put, Puts, SlotWork};
pub use problem::{Outcome, Problem, Reason};
pub use remind::{merge_other, own, Remind};
pub use scope::{waiting, waiting_at, Waiting};
pub use secret::{basic_authorization, Secret, SecretError};
pub use settings::{
    ClientIdError, ClientIds, ConnSettings, Defect, Field, BLOB_MAX, BLOB_VERSION, CLIENT_ID_MAX,
    LABEL_MAX, TENANT_MAX,
};
pub use setup::{address_ok, password_ok, user_ok, Offer, Pick, SetupAsk, SetupStage, SetupView};
pub use signin::{Back, Redeem, Seeds, SignRefusal, SignView};
pub use slot::{Epoch, Kind, Slot};
pub use state::{
    first_read, Chosen, ConnState, First, Last, ListChoice, ProblemNote, ReadCursor, Refused,
    Unreadable, Window, AGAIN_MAX, CURSOR_MAX, ID_MAX, MARGIN_MAX, NAME_MAX, REFUSED_MAX,
    STATE_MAX, STATE_VERSION,
};
pub use status::{Kinds, Line, Status};
pub use store::{ConnEvent, ConnOp, ConnStore, Fresh, Seen};
pub use wire::{Wire, WireOp};
