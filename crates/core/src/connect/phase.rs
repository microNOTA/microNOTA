// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the session's connector phase and the threads say to each other.
//! Pure values: the machine that
//! uses them is `transcribe::session` (`session/conn.rs`), the `app` carries them to the `store` and `tx` threads.
//!
//! The order of one connection's turn (a connection's first sync reads before it pushes, [`SlotWork::first`]): `Refresh`
//! (OAuth kinds), then pushes (the `app` builds each one, [`Ask::Push`],
//! the `tx` thread sends it, the `app` records what the other side confirmed, [`ConnOut::Settle`]), then reads (the
//! `app` builds each, the `tx` thread yields [`ConnReply::Items`] batches that the `app` applies before the next one is
//! asked for, [`ConnOut::Apply`]; a read's end stores its cursor, [`Store::Read`]), then the turn's end is stored
//! ([`Store::End`]: the read time, or the failure) and the connection is closed. Nothing here holds a password, a
//! token, a URL or an item's words: the `tx` thread's executor adds the secret of the slot when it runs an order, and
//! `Debug` of every type prints a variant, a slot and counts.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::caldav::Table;
use super::conv::{Batch, Class, Pushed, Refusal, RemoteFields};
use super::lists::RemoteList;
use super::oauth::Connect;
use super::{Outcome, ReadCursor, Seen, SignRefusal, Slot, Window, Wire};
use crate::packed::Packed;
use crate::settings::Secret as Wrapped;

/// What one connection has to do in a session, as the `app` knows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlotWork {
    /// Connected, the settings complete, no problem, and a zone saved (a floating time needs one): a connection that is not ready makes no request.
    pub ready: bool,
    /// What `connect::waiting` counts (changes the device has to send).
    pub waiting: u32,
    /// The trigger is a reason to read: the session started for a stale read, web mode's start, **Sync now**.
    /// A session that runs for another reason reads every ready connection anyway,
    /// but a stale read alone is no reason to start one.
    pub read_due: bool,
    /// The kind signs in with OAuth (Microsoft, Google): the turn begins with a `Refresh`.
    pub oauth: bool,
    /// The connection's first sync (`connect::first_read`): the turn reads first and pushes after the read has ended, so the
    /// device's items the other side already holds are linked before anything is sent.
    pub first: bool,
}

impl SlotWork {
    /// A reason to start a session.
    pub const fn starts(self) -> bool {
        self.ready && (self.waiting > 0 || self.read_due)
    }
}

/// What a row's turn is for besides the sync, when the page asked for something else of it (the turn then does only that).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Job {
    /// The ordinary turn: refresh, pushes, reads.
    #[default]
    Sync,
    /// The code the browser brought back is redeemed (the row is made when it is; `Refresh` is not asked for).
    Redeem,
    /// The calendars or lists the account offers, for the choose step (after a `Refresh` for the OAuth kinds).
    List,
    /// The sign-in is taken back at the provider before the row is disconnected (no `Refresh`).
    Revoke,
}

/// What the connectors have to do in a session, per row (`Slot::Cal` first) and the capture gate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConnWork {
    pub slots: [SlotWork; 2],
    /// A row's job besides the sync, per row; a row with a job has a turn although it is not `ready`.
    pub jobs: [Job; 2],
    /// A capture runs while web mode is on: the phase makes no request until it ends, and a request in flight is
    /// dropped without a try.
    pub capture: bool,
}

impl ConnWork {
    pub const fn slot(&self, slot: Slot) -> SlotWork {
        self.slots[slot.number() as usize - 1]
    }

    pub fn set(&mut self, slot: Slot, work: SlotWork) {
        self.slots[slot.number() as usize - 1] = work;
    }

    pub const fn job(&self, slot: Slot) -> Job {
        self.jobs[slot.number() as usize - 1]
    }

    pub fn set_job(&mut self, slot: Slot, job: Job) {
        self.jobs[slot.number() as usize - 1] = job;
    }

    /// Some connection is a reason to start a session.
    pub const fn starts(&self) -> bool {
        self.slots[0].starts()
            || self.slots[1].starts()
            || !matches!(self.jobs[0], Job::Sync)
            || !matches!(self.jobs[1], Job::Sync)
    }

    /// The same work with no reason to start a session: the connections stay ready, so a session that something else
    /// started still gives them their turn (the alarm wake's trigger).
    pub fn quiet(mut self) -> ConnWork {
        for work in &mut self.slots {
            work.waiting = 0;
            work.read_due = false;
        }
        self
    }

    /// Every ready connection has a read due (web mode's start, **Sync now**).
    pub fn reading(mut self) -> ConnWork {
        for work in &mut self.slots {
            work.read_due = work.ready;
        }
        self
    }

    /// A session that runs anyway reaches the phase: a ready connection whose turn is not over.
    pub const fn due(&self, done: [bool; 2]) -> bool {
        (self.has_turn(Slot::Cal) && !done[0]) || (self.has_turn(Slot::Task) && !done[1])
    }

    /// The row has a turn in a session: it is ready, or a job waits for it.
    pub const fn has_turn(&self, slot: Slot) -> bool {
        self.slot(slot).ready || !matches!(self.job(slot), Job::Sync)
    }
}

/// One change the device sends. Its key in a [`Pushed`] is the create key, or the item's id.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Put {
    Create {
        key: String,
        fields: RemoteFields,
    },
    /// `version: None` is unconditional. `occ` names the occurrence of a series (an occurrence's change is its
    /// own push, the series is never changed from the device).
    Update {
        id: String,
        version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occ: Option<String>,
        /// The object's address (CalDAV's link `h`); none elsewhere.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        href: Option<String>,
        fields: RemoteFields,
    },
    Delete {
        id: String,
        version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occ: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        href: Option<String>,
    },
    /// A list for a device project (Tasks row; `key` names the project, the answer's id is the list's).
    MakeList {
        key: String,
        name: String,
    },
    /// The list was renamed on the device.
    RenameList {
        id: String,
        name: String,
    },
}

impl Put {
    /// What [`Pushed::key`] names the change by.
    pub fn key(&self) -> &str {
        match self {
            Put::Create { key, .. } | Put::MakeList { key, .. } => key,
            Put::Update { id, .. } | Put::Delete { id, .. } | Put::RenameList { id, .. } => id,
        }
    }
}

impl fmt::Debug for Put {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Put::Create { .. } => "Put::Create",
            Put::Update { .. } => "Put::Update",
            Put::Delete { .. } => "Put::Delete",
            Put::MakeList { .. } => "Put::MakeList",
            Put::RenameList { .. } => "Put::RenameList",
        })
    }
}

/// One push: at most `K_CONN_BATCH` changes, packed.
pub type Puts = Packed<Put>;

/// What a CalDAV read needs that only the `app` knows: which collection, the days of the read, the days that entered the
/// window since the last one and the links the device holds there (a packed [`Table`], shared by the clones of the order).
#[derive(Clone, PartialEq, Eq)]
pub struct Spot {
    /// The collection's address, a path ending in `/`.
    pub collection: String,
    pub window: Option<Window>,
    pub entered: Option<Window>,
    pub links: Arc<Table>,
}

impl fmt::Debug for Spot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Spot({:?})", self.links)
    }
}

/// Where a read starts: the stored cursor (none: a full listing) and, for a kind that reads each list on its own, the
/// list. `spot` is a CalDAV read's own (the `app` fills it for that kind only).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ReadAsk {
    pub cursor: Option<ReadCursor>,
    pub list: Option<String>,
    pub spot: Option<Spot>,
}

impl ReadAsk {
    pub fn new(cursor: Option<ReadCursor>, list: Option<String>) -> ReadAsk {
        ReadAsk {
            cursor,
            list,
            spot: None,
        }
    }
}

impl fmt::Debug for ReadAsk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ReadAsk(cursor: {}, {:?})",
            self.cursor.is_some(),
            self.spot
        )
    }
}

/// What the `app` is asked to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The next push of the connection's waiting changes; none when nothing (more) can go.
    Push,
    /// The next read (one per list for a kind that reads each list on its own); none when every read is done.
    Read,
}

/// The `app`'s answer to an [`Ask`] (`None`: nothing to do).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Built {
    Push(Puts),
    Read(ReadAsk),
}

/// What the `app` orders the `tx` thread, one conversation at a time over its one TLS client. The
/// executor adds the connection's settings and secret by `slot`.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnOrder {
    /// A fresh access token if the thread holds none; answered `Refreshed` at once if it does.
    Refresh {
        slot: Slot,
    },
    Push {
        slot: Slot,
        puts: Puts,
    },
    /// Starts a read; the thread answers with `Items`/`Listed` one at a time and `ReadDone`.
    Read {
        slot: Slot,
        ask: ReadAsk,
    },
    /// The last `Items` or `Listed` is dealt with: go on with the read.
    Next {
        slot: Slot,
    },
    /// A read that works from a listing: the hrefs (or ids) the other side listed, fetched in one batch like a `Read`'s
    /// (CalDAV's `calendar-multiget` after the listing was stored). Answered like a read: `Items`, then `ReadDone`.
    Fetch {
        slot: Slot,
        hrefs: Vec<String>,
    },
    /// The calendars or lists the account offers (the page's choose step); answered `Lists`.
    List {
        slot: Slot,
    },
    /// Takes the sign-in back at the provider (a disconnect); answered `Revoked` whatever the provider said, since a
    /// disconnect does not wait for it.
    Revoke {
        slot: Slot,
    },
    /// Redeems the accepted code of the sign-in under way (the executor adds the code, its verifier and the client's
    /// registration: nothing of them is in an order); answered `Redeemed` or `SignRefused`, or `Failed` to try again.
    Redeem {
        slot: Slot,
    },
    /// Drops the connection and any conversation; answered `Closed`.
    Close {
        slot: Slot,
    },
}

impl ConnOrder {
    pub const fn slot(&self) -> Slot {
        match self {
            ConnOrder::Refresh { slot }
            | ConnOrder::Push { slot, .. }
            | ConnOrder::Read { slot, .. }
            | ConnOrder::Next { slot }
            | ConnOrder::Fetch { slot, .. }
            | ConnOrder::List { slot }
            | ConnOrder::Revoke { slot }
            | ConnOrder::Redeem { slot }
            | ConnOrder::Close { slot } => *slot,
        }
    }
}

impl ConnOrder {
    /// The report of a thread that runs no conversation (a stand-in without one): a failure to try again, `Closed` for
    /// a `Close`, `Revoked` for a `Revoke`. The phase counts the tries and moves on, so a session never waits for it.
    pub const fn not_run(&self) -> ConnReply {
        match self {
            ConnOrder::Close { slot } => ConnReply::Closed(*slot),
            ConnOrder::Revoke { slot } => ConnReply::Revoked(*slot),
            other => ConnReply::Failed {
                slot: other.slot(),
                class: Class::TRY_AGAIN,
                status: None,
            },
        }
    }
}

impl fmt::Debug for ConnOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnOrder::Refresh { slot } => write!(f, "Refresh({})", slot.number()),
            ConnOrder::Push { slot, puts } => write!(f, "Push({}, {puts:?})", slot.number()),
            ConnOrder::Read { slot, ask } => write!(f, "Read({}, {ask:?})", slot.number()),
            ConnOrder::Next { slot } => write!(f, "Next({})", slot.number()),
            ConnOrder::Fetch { slot, hrefs } => {
                write!(f, "Fetch({}, {} hrefs)", slot.number(), hrefs.len())
            }
            ConnOrder::List { slot } => write!(f, "List({})", slot.number()),
            ConnOrder::Revoke { slot } => write!(f, "Revoke({})", slot.number()),
            ConnOrder::Redeem { slot } => write!(f, "Redeem({})", slot.number()),
            ConnOrder::Close { slot } => write!(f, "Close({})", slot.number()),
        }
    }
}

/// What a push left to record: the changes the other side confirmed (they get their `link.set`) and the
/// items it refused.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Settle {
    pub confirmed: Vec<Pushed>,
    pub refused: Vec<Refusal>,
}

impl Settle {
    pub fn is_empty(&self) -> bool {
        self.confirmed.is_empty() && self.refused.is_empty()
    }
}

impl fmt::Debug for Settle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Settle({} confirmed, {} refused)",
            self.confirmed.len(),
            self.refused.len()
        )
    }
}

/// What the `tx` thread reports of the order in flight. A report for another slot or step is dropped.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnReply {
    Refreshed(Slot),
    /// The push went as far as it did: `end` is `Ok` when every change was answered, else the class that stopped it
    /// (what was confirmed before is in `settle`).
    Pushed {
        slot: Slot,
        settle: Settle,
        end: Class,
        status: Option<u16>,
    },
    /// Remote items, at most `K_CONN_BATCH`; `resume` is the read position after them (a kind that can continue an
    /// unfinished read; stored with the batch, so a cut or a stop at `P_CONN_APPLY_MAX` goes on from here).
    Items {
        slot: Slot,
        batch: Batch,
        resume: Option<ReadCursor>,
    },
    /// Hrefs listed by a read that fetches them in a second step (CalDAV): kept in `Cn.PND` (`ConnStore::Seen`).
    Listed {
        slot: Slot,
        lines: Vec<Seen>,
    },
    /// The read went to its end: the position the next read starts from, whether it listed every live item (a delete
    /// may be concluded from it) and the items it refused.
    ReadDone {
        slot: Slot,
        cursor: Option<ReadCursor>,
        full: bool,
        refused: Vec<Refusal>,
        /// The lines that replace the state's margin (Graph's calendar); `None` leaves it as it is.
        margin: Option<Vec<String>>,
    },
    /// The request failed for good in this try: `TryAgain` or `Problem` (never `Ok` or `ItemRefused`).
    Failed {
        slot: Slot,
        class: Class,
        status: Option<u16>,
    },
    /// The calendars or lists of the account, for the choose step.
    Lists {
        slot: Slot,
        lists: Vec<RemoteList>,
    },
    /// The revoke was tried (its outcome is the provider's and does not hold a disconnect back).
    Revoked(Slot),
    /// The provider accepted the code: the refresh token to store (the access token stays on the `tx` thread) and the
    /// account's label. `connect` says which rows the sign-in is for.
    Redeemed {
        slot: Slot,
        connect: Connect,
        refresh: Wrapped<String>,
        label: Option<String>,
    },
    /// The provider refused the code (consent denied, an administrator's approval needed, a used code, …).
    SignRefused {
        slot: Slot,
        why: SignRefusal,
    },
    /// A renewed refresh token (Microsoft renews it on every use): the application stores it at the end of the phase.
    Rotated {
        slot: Slot,
        refresh: Wrapped<String>,
    },
    Closed(Slot),
    /// What the request just answered cost (bytes, time, status): the `app` hands it to the field log and does nothing
    /// else with it, the `tx` thread logs its line. It comes before the reply it measures.
    Wire(Wire),
}

impl ConnReply {
    pub const fn slot(&self) -> Slot {
        match self {
            ConnReply::Refreshed(slot) | ConnReply::Revoked(slot) | ConnReply::Closed(slot) => {
                *slot
            }
            ConnReply::Redeemed { slot, .. }
            | ConnReply::SignRefused { slot, .. }
            | ConnReply::Rotated { slot, .. } => *slot,
            ConnReply::Wire(wire) => wire.slot,
            ConnReply::Pushed { slot, .. }
            | ConnReply::Items { slot, .. }
            | ConnReply::Listed { slot, .. }
            | ConnReply::Lists { slot, .. }
            | ConnReply::ReadDone { slot, .. }
            | ConnReply::Failed { slot, .. } => *slot,
        }
    }
}

impl fmt::Debug for ConnReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.slot().number();
        match self {
            ConnReply::Refreshed(_) => write!(f, "Refreshed({n})"),
            ConnReply::Pushed { settle, end, .. } => {
                write!(f, "Pushed({n}, {settle:?}, {})", end.word())
            }
            ConnReply::Items { batch, .. } => write!(f, "Items({n}, {batch:?})"),
            ConnReply::Listed { lines, .. } => write!(f, "Listed({n}, {} lines)", lines.len()),
            ConnReply::ReadDone { full, refused, .. } => {
                write!(f, "ReadDone({n}, full: {full}, {} refused)", refused.len())
            }
            ConnReply::Failed { class, status, .. } => {
                write!(f, "Failed({n}, {}, {status:?})", class.word())
            }
            ConnReply::Lists { lists, .. } => write!(f, "Lists({n}, {} lists)", lists.len()),
            ConnReply::Revoked(_) => write!(f, "Revoked({n})"),
            ConnReply::Redeemed { .. } => write!(f, "Redeemed({n}, ***)"),
            ConnReply::SignRefused { why, .. } => write!(f, "SignRefused({n}, {why:?})"),
            ConnReply::Rotated { .. } => write!(f, "Rotated({n}, ***)"),
            ConnReply::Closed(_) => write!(f, "Closed({n})"),
            ConnReply::Wire(wire) => write!(f, "Wire({n}, {})", wire.op.word()),
        }
    }
}

/// How a turn failed, for `ConnState::failed` (the class as a word, the status for the page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fail {
    pub outcome: Outcome,
    pub status: Option<u16>,
}

/// What the `app` stores in the connection's state (`ConnStore::Save`).
#[derive(Clone, PartialEq, Eq)]
pub enum Store {
    /// A read ended: its cursor and the items it refused. The cursor is stored after the batches are applied.
    /// `full`: the read listed every live item.
    Read {
        cursor: Option<ReadCursor>,
        full: bool,
        refused: Vec<Refusal>,
        margin: Option<Vec<String>>,
    },
    /// The turn ended. `read`: every read of it ended without a failure, so the read time is recorded, also with
    /// nothing new; `fail` is the failure that ended it, if any (a `TryAgain` only notes the class, a
    /// problem stops the connection).
    End { read: bool, fail: Option<Fail> },
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Store::Read { full, refused, .. } => {
                write!(f, "Store::Read(full: {full}, {} refused)", refused.len())
            }
            Store::End { read, fail } => write!(f, "Store::End(read: {read}, {fail:?})"),
        }
    }
}

/// One thing the phase wants done besides the `tx` thread's orders. Every one but `Build` is answered with
/// `Sync::conn_done` once the `app` has what it needs on the card (the next step starts after the last
/// record's `Appended`).
#[derive(Clone, PartialEq, Eq)]
pub enum ConnOut {
    /// Build the next push or read for the slot (`Sync::conn_built`).
    Build { slot: Slot, ask: Ask },
    /// Record what a push confirmed and refused: a `link.set` per confirmed change, a refusal on the state.
    Settle { slot: Slot, settle: Settle },
    /// Apply these remote items, one record each, then store `resume` (`Sync::conn_done`).
    Apply {
        slot: Slot,
        batch: Batch,
        resume: Option<ReadCursor>,
    },
    /// Keep these lines of a listing (`ConnStore::Seen`).
    Seen { slot: Slot, lines: Vec<Seen> },
    /// Store (`ConnStore::Save`).
    Store { slot: Slot, store: Store },
    /// The code was redeemed: the connection is made (the refresh token and the settings are written), answered with
    /// `Sync::conn_done`.
    Signed {
        slot: Slot,
        connect: Connect,
        refresh: Wrapped<String>,
        label: Option<String>,
    },
    /// The provider refused the code: the page shows why, answered with `Sync::conn_done`.
    SignFailed { slot: Slot, why: SignRefusal },
    /// The calendars or lists the account offers, for the choose step, answered with `Sync::conn_done`.
    Offered { slot: Slot, lists: Vec<RemoteList> },
    /// The revoke was tried: the row is disconnected next, answered with `Sync::conn_done`.
    Revoked { slot: Slot },
}

impl fmt::Debug for ConnOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnOut::Build { slot, ask } => write!(f, "Build({}, {ask:?})", slot.number()),
            ConnOut::Settle { slot, settle } => write!(f, "Settle({}, {settle:?})", slot.number()),
            ConnOut::Apply { slot, batch, .. } => write!(f, "Apply({}, {batch:?})", slot.number()),
            ConnOut::Seen { slot, lines } => {
                write!(f, "Seen({}, {} lines)", slot.number(), lines.len())
            }
            ConnOut::Store { slot, store } => write!(f, "Store({}, {store:?})", slot.number()),
            ConnOut::Signed { slot, .. } => write!(f, "Signed({}, ***)", slot.number()),
            ConnOut::SignFailed { slot, why } => {
                write!(f, "SignFailed({}, {why:?})", slot.number())
            }
            ConnOut::Offered { slot, lists } => {
                write!(f, "Offered({}, {} lists)", slot.number(), lists.len())
            }
            ConnOut::Revoked { slot } => write!(f, "Revoked({})", slot.number()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(waiting: u32, read_due: bool) -> SlotWork {
        SlotWork {
            ready: true,
            waiting,
            read_due,
            oauth: false,
            first: false,
        }
    }

    #[test]
    fn a_ready_connection_with_changes_waiting_or_a_read_due_starts_a_session() {
        assert!(ready(1, false).starts());
        assert!(ready(0, true).starts());
        assert!(
            !ready(0, false).starts(),
            "a ready connection alone is no reason to start"
        );
        let stopped = SlotWork {
            ready: false,
            ..ready(3, true)
        };
        assert!(
            !stopped.starts(),
            "a connection with a problem makes no request"
        );
    }

    #[test]
    fn a_session_that_runs_anyway_reaches_every_ready_connection_not_yet_done() {
        let mut work = ConnWork::default();
        assert!(!work.due([false, false]));
        work.set(Slot::Task, ready(0, false));
        assert!(work.due([false, false]));
        assert!(!work.due([false, true]));
        assert_eq!(work.slot(Slot::Task), ready(0, false));
        assert!(!work.starts());
    }

    #[test]
    fn quiet_work_is_still_reached_by_a_session_but_starts_none() {
        let mut work = ConnWork::default();
        work.set(Slot::Cal, ready(4, true));
        let quiet = work.quiet();
        assert!(!quiet.starts());
        assert!(quiet.due([false, false]), "the connection stays ready");
        assert_eq!(quiet.slot(Slot::Cal), ready(0, false));
    }

    #[test]
    fn reading_marks_the_ready_connections_only() {
        let mut work = ConnWork::default();
        work.set(Slot::Cal, ready(0, false));
        work.set(
            Slot::Task,
            SlotWork {
                ready: false,
                ..ready(0, false)
            },
        );
        let reading = work.reading();
        assert!(reading.slot(Slot::Cal).read_due);
        assert!(
            !reading.slot(Slot::Task).read_due,
            "a connection with a problem makes no request"
        );
        assert!(reading.starts());
    }

    #[test]
    fn debug_names_the_variant_the_slot_and_counts_only() {
        let order = ConnOrder::Push {
            slot: Slot::Task,
            puts: Puts::from_slice(&[Put::Create {
                key: "secret-key".into(),
                fields: RemoteFields {
                    title: "private title".into(),
                    ..RemoteFields::default()
                },
            }])
            .expect("packs"),
        };
        let reply = ConnReply::Pushed {
            slot: Slot::Cal,
            settle: Settle {
                confirmed: vec![Pushed {
                    key: "secret-key".into(),
                    remote: None,
                    occ: None,
                }],
                refused: Vec::new(),
            },
            end: Class::TRY_AGAIN,
            status: Some(503),
        };
        let text = format!("{order:?} {reply:?}");
        assert!(
            !text.contains("secret") && !text.contains("private"),
            "{text}"
        );
        assert!(
            text.contains("Push(2")
                && text.contains("Pushed(1, Settle(1 confirmed, 0 refused), again)"),
            "{text}"
        );
    }
}
