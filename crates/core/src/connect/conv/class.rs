// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an answer or a failure means: one table shared by the
//! three kinds, with a [`Hook`] per kind that looks first (Google's `403 rateLimitExceeded`, Graph's `invalid_grant`).
//!
//! A [`Class`] is *try again* (clears by itself, the connection waits for the next session), a *problem* (the connection
//! stops until the user fixes it) or *one item refused* (only that item is marked, the others carry on). A status the
//! table does not know is never `Ok` and never a panic: on a read it is a problem of the server, on an item it is that
//! item's refusal. The card keeps the coarser [`Outcome`](super::super::Outcome) (`Class::outcome`).

use super::super::{Kind, Outcome, Problem, Reason};
use crate::params::{K_CONN_BODY_MAX, K_CONN_PIECE};
use crate::transcribe::answer::NetKind;

/// The status and the headers of an answer that matter (`https::Reply` without its counts).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Head {
    pub status: u16,
    pub location: Option<String>,
    pub etag: Option<String>,
    /// `Retry-After` in seconds, when the server sent a number.
    pub retry_after: Option<u32>,
}

impl Head {
    pub fn status(status: u16) -> Head {
        Head {
            status,
            ..Head::default()
        }
    }
}

/// Whether the carrier goes on delivering the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Read,
    /// Enough: the carrier cancels the rest of the body (`Control::Cancel`).
    Stop,
}

/// What a request was for: the same status means different things for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    /// The first contact with an address (CalDAV's well-known, principal and home).
    Discover,
    /// The sign-in's token and refresh requests.
    Token,
    /// A listing or a read of the calendars, the lists and their items.
    Read,
    /// A create of an item or a list.
    Create,
    /// A change of an item or a list.
    Update,
    /// A delete.
    Delete,
}

impl Op {
    /// One item (or list) is the subject of the request: a refusal marks that item, not the connection.
    pub const fn is_item(self) -> bool {
        matches!(self, Op::Create | Op::Update | Op::Delete)
    }
}

/// The context of a classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ctx {
    pub kind: Kind,
    pub op: Op,
}

/// How a request ended. `Outcome` is the word the card keeps; this is what the phase acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Ok,
    /// May clear by itself: tried again up to `P_CONN_TRIES` times in the session. `retry_after` is the
    /// server's `Retry-After` in seconds.
    TryAgain {
        retry_after: Option<u32>,
    },
    /// The connection cannot work as set up.
    Problem(Problem),
    /// The other side refused this one item.
    ItemRefused(Reason),
}

impl Class {
    pub const TRY_AGAIN: Class = Class::TryAgain { retry_after: None };

    /// What `last.result` records. A refused item does not fail the try: the others went through.
    pub const fn outcome(self) -> Outcome {
        match self {
            Class::Ok | Class::ItemRefused(_) => Outcome::Ok,
            Class::TryAgain { .. } => Outcome::TryAgain,
            Class::Problem(p) => Outcome::Problem(p),
        }
    }

    /// The word for the log's `cls=`: states only.
    pub const fn word(self) -> &'static str {
        match self {
            Class::ItemRefused(r) => r.name(),
            other => other.outcome().name(),
        }
    }
}

/// A kind's first look at an answer, with the start of its body (at most `K_CONN_PIECE` bytes, an error answer's only).
pub trait Hook {
    /// `Some` decides; `None` leaves it to the table.
    fn special(&self, ctx: &Ctx, head: &Head, body: &[u8]) -> Option<Class>;
}

/// The table alone.
pub struct NoHook;

impl Hook for NoHook {
    fn special(&self, _: &Ctx, _: &Head, _: &[u8]) -> Option<Class> {
        None
    }
}

/// An answer's class: the hook first, then the shared table.
pub fn classify(ctx: Ctx, head: &Head, body: &[u8], hook: &dyn Hook) -> Class {
    hook.special(&ctx, head, body)
        .unwrap_or_else(|| by_status(ctx, head))
}

fn by_status(ctx: Ctx, head: &Head) -> Class {
    let again = Class::TryAgain {
        retry_after: head.retry_after,
    };
    let item = ctx.op.is_item();
    let refused = |reason| {
        if item {
            Class::ItemRefused(reason)
        } else {
            Class::Problem(Problem::Server)
        }
    };
    match head.status {
        200..=299 => Class::Ok,
        300..=399 if ctx.op == Op::Discover => Class::Ok,
        // A redirect is never followed here: the address is not what was set up.
        300..=399 => Class::Problem(Problem::Server),
        408 | 425 | 429 => again,
        // Insufficient storage on the server: that item only.
        507 => refused(Reason::Rejected),
        501 => refused(Reason::Rejected),
        500..=599 => again,
        400 | 401 | 403 if ctx.op == Op::Token => Class::Problem(Problem::Revoked),
        401 if ctx.kind == Kind::CalDav => Class::Problem(Problem::Password),
        401 => Class::Problem(Problem::Revoked),
        403 => Class::Problem(Problem::Permission),
        404 | 410 => gone(ctx.op),
        409 | 412 => refused(Reason::Conflict),
        413 | 414 => refused(Reason::TooLong),
        400..=499 => refused(Reason::Rejected),
        // 1xx, 0 and 6xx are not answers a server gives to a finished request.
        _ => Class::TRY_AGAIN,
    }
}

fn gone(op: Op) -> Class {
    match op {
        // Deleting what is not there is what was asked.
        Op::Delete => Class::Ok,
        // The item went from the other side: the next read settles it.
        Op::Update => Class::ItemRefused(Reason::Conflict),
        Op::Read | Op::Create => Class::Problem(Problem::Gone),
        Op::Discover | Op::Token => Class::Problem(Problem::Server),
    }
}

/// A request that got no answer, or one that cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The carrier's failure (`https::Error`'s kind).
    Net(NetKind),
    /// The request was meant for a host the connection does not use; it was not sent.
    Host,
    /// The body is over `K_CONN_BODY_MAX`.
    TooLarge,
    /// The body does not read as the shape the request expects.
    Malformed,
}

impl Failure {
    /// The class of a failure. A certificate that does not verify is a problem; a clock that makes it look expired is not
    /// (the clock is set by the next sync); a name that does not resolve is a problem only on first contact, where the
    /// address is the user's (later it is the network); a request to another host stops the connection.
    pub const fn class(self, op: Op) -> Class {
        match self {
            Failure::Net(NetKind::CertVerify) => Class::Problem(Problem::Certificate),
            Failure::Net(NetKind::Dns) if matches!(op, Op::Discover) => {
                Class::Problem(Problem::Server)
            }
            Failure::Host => Class::Problem(Problem::Server),
            Failure::Net(_) | Failure::TooLarge | Failure::Malformed => Class::TRY_AGAIN,
        }
    }
}

/// Collects what [`classify`] needs from an answer in pieces, and bounds the body: a 2xx body is only counted
/// (the conversation's scanner reads it), an error body is kept up to `K_CONN_PIECE` and then cancelled, and a body over
/// `K_CONN_BODY_MAX` (or the bound [`Probe::bounded`] was given) is a [`Failure::TooLarge`].
#[derive(Debug)]
pub struct Probe {
    head: Option<Head>,
    body: Vec<u8>,
    seen: u64,
    over: bool,
    max: u64,
}

impl Default for Probe {
    fn default() -> Probe {
        Probe::new()
    }
}

impl Probe {
    pub fn new() -> Probe {
        Probe::bounded(K_CONN_BODY_MAX)
    }

    /// A probe for an answer that is scanned in pieces and never held, so its bound can be larger than a held body's.
    pub fn bounded(max: usize) -> Probe {
        Probe {
            head: None,
            body: Vec::new(),
            seen: 0,
            over: false,
            max: max as u64,
        }
    }

    /// Whether the body went over the probe's bound.
    pub fn exceeded(&self) -> bool {
        self.seen > self.max
    }

    pub fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        Flow::Read
    }

    pub fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.seen += bytes.len() as u64;
        if self.exceeded() {
            self.over = true;
            return Flow::Stop;
        }
        let ok = self
            .head
            .as_ref()
            .is_some_and(|h| (200..300).contains(&h.status));
        if ok {
            return Flow::Read;
        }
        let room = K_CONN_PIECE.saturating_sub(self.body.len());
        self.body.extend_from_slice(&bytes[..bytes.len().min(room)]);
        if self.body.len() >= K_CONN_PIECE {
            Flow::Stop
        } else {
            Flow::Read
        }
    }

    /// Body bytes delivered so far (not counting those after a `Stop`).
    pub fn seen(&self) -> u64 {
        self.seen
    }

    /// The status and headers, once they came.
    pub fn answered(&self) -> Option<&Head> {
        self.head.as_ref()
    }

    /// The class of the answer; no head, or a body over the limit, is a request that failed.
    pub fn class(&self, ctx: Ctx, hook: &dyn Hook) -> Class {
        match (&self.head, self.over) {
            (_, true) => Failure::TooLarge.class(ctx.op),
            (None, _) => Failure::Malformed.class(ctx.op),
            (Some(head), false) => classify(ctx, head, &self.body, hook),
        }
    }
}
