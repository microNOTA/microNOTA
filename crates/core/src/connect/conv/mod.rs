// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The seam between a provider's protocol and the thread that carries its bytes:
//! the same for CalDAV, Microsoft and Google, so the sim's
//! fakes and the `tx` thread run the same conversations.
//!
//! * [`Request`], [`Verb`], [`Host`], [`Body`]: what leaves the device, built so that only an `https` host, typed headers
//!   and a path can be named (`request`); [`Hosts`] are the hosts a connection may use and [`exchange`] refuses any other
//!   before it sends (`hosts`).
//! * [`Head`], [`Probe`], [`classify`], [`Class`], [`Failure`], [`Hook`]: an answer as status, headers and pieces, bounded,
//!   and the one table that says *try again*, *problem* or *one item refused* (`class`).
//! * [`RemoteItem`], [`RemoteFields`], [`Batch`]: what the other side holds, ≤ `K_CONN_BATCH` per packed batch (`item`).
//! * [`Conversation`] yields [`Step`]s (a request, a batch, a push confirmed, an item refused, a failure, the end) and takes
//!   the answer; a [`Transport`] sends one request and feeds the answer to it.

mod class;
mod hosts;
mod item;
mod request;

#[cfg(test)]
mod tests;

pub use class::{classify, Class, Ctx, Failure, Flow, Head, Hook, NoHook, Op, Probe};
pub use hosts::{HostRefused, Hosts, HostsError};
pub use item::{
    Batch, Batcher, Refusal, RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When,
};
pub use request::{
    Auth, Body, HeaderName, Host, Piece, Request, RequestError, Verb, HEADERS_MAX, PATH_MAX,
    VALUE_MAX,
};

use crate::transcribe::answer::NetKind;

/// A push the other side confirmed (sent counts only after the other side answered): `key` is the text the
/// order named the item by, `remote` its link now (`None` after a delete), `occ` the occurrence a change or delete was
/// about (an occurrence is pushed on its own; `None` for an item that is none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pushed {
    pub key: String,
    pub remote: Option<RemoteRef>,
    pub occ: Option<String>,
}

/// What a conversation wants next.
#[derive(Debug)]
pub enum Step {
    /// Send this and feed the answer back (`exchange`), then ask again.
    Send(Request),
    /// Items read, at most `K_CONN_BATCH`: the App applies them; ask again only after the last record is journaled.
    Items(Batch),
    Pushed(Pushed),
    /// One item the other side or the device refused: mark it and ask again.
    Refused(Refusal),
    /// The request failed in a way that ends this try: `TryAgain` (the phase may ask again, which repeats the request, up
    /// to `P_CONN_TRIES`) or `Problem` (the conversation is over). Never `Ok` or `ItemRefused`.
    Failed(Class),
    /// Everything asked for was read or sent.
    Done,
}

/// An answer in pieces: the status and headers, then the body.
pub trait Answer {
    /// The status and headers. `Stop` cancels the body.
    fn head(&mut self, head: &Head) -> Flow;
    /// A piece of the body, `K_CONN_PIECE` bytes at most. `Stop` cancels the rest.
    fn piece(&mut self, bytes: &[u8]) -> Flow;
}

/// A provider's protocol as a state machine over requests and answers (no I/O, no clock, no secret).
pub trait Conversation: Answer {
    /// The next step. After `Send` the answer must be fed back (`Answer`, then `end` or `failed`) before this is asked again.
    fn step(&mut self) -> Step;
    /// The body ended (or was cancelled): the answer is complete.
    fn end(&mut self);
    /// The request got no usable answer.
    fn failed(&mut self, failure: Failure);
}

/// Sends one request over the connection and delivers its answer.
pub trait Transport {
    /// Calls `answer.head`, then `answer.piece` until the body ends or a call says `Stop`. `Err` is a request that got
    /// no complete answer; nothing is delivered after it.
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind>;
}

/// One round: the host check, the send and the delivery to the conversation. A request for a host the connection does not
/// use is never sent; the conversation sees [`Failure::Host`].
pub fn exchange(
    conv: &mut dyn Conversation,
    hosts: &Hosts,
    net: &mut dyn Transport,
    request: &Request,
) {
    if hosts.check(request).is_err() {
        conv.failed(Failure::Host);
        return;
    }
    match net.send(request, conv) {
        Ok(()) => conv.end(),
        Err(kind) => conv.failed(Failure::Net(kind)),
    }
}
