// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The generic other side: items with versions and change times, creates with keys,
//! deletes, conflicts, scripted failures of every class, and the record of every read and push.
//!
//! **What it holds.** Every change (the device's push, or the test acting as the other user through `add`, `edit`, `remove`)
//! takes the next number of one counter: the item's version is `v<n>`, its place in the change feed `n`, and a read's cursor
//! is `c<n>` (the feed up to the read). A read without a cursor lists the live items (a full listing, `Talk::full`), a read
//! with one lists what changed after it, deletions included as `RemoteItem::gone`; `expire_cursors` makes the next cursor read
//! a full one (a server that forgot its token). Change times (`modified`) are the remote's own clock, set with `set_utc`;
//! `timed = false` gives none and `delete_times = false` (the default) gives no time to a delete.
//!
//! **What a push does** (in order, each put answered on its own): a create whose key the other side already holds is refused
//! `Reason::Conflict` (CalDAV's `412`, Google's `409`: the device reads and links); an update or delete with a version that is
//! not the item's is refused `Conflict` (`412`), an update of an item that is gone too (`404`); a delete
//! of an item that is not there is done; text over `item_max` is `TooLong` (`413`); `reject` refuses the next put of a key
//! or id with a reason. A put without a version is unconditional (Graph's and Google's `PATCH`).
//!
//! **What a call can say** ([`Said`], one script per [`Call`], then `down`, then `Ok`): a class (`TryAgain`, `Throttled` with
//! `Retry-After`, `Problem`), a [`Failure`] of the carrier, and the three ways a connection breaks in the middle:
//! `Cut { done, lost }` (the first `done` answered, with `lost` the next one applied but its answer lost), `Dropped` (all
//! applied, nothing answered) and `Hang` (the same after `P_CONN_TIMEOUT`). With `keyless` a create keeps no key and
//! is never refused for it (Google Tasks): a create whose answer was lost leaves an item the device finds by list and title.

use std::collections::{BTreeMap, VecDeque};

use nota_core::connect::conv::{
    Class, Failure, Op, Pushed, Refusal, RemoteFields, RemoteItem, RemoteRef,
};
use nota_core::connect::{Problem, Put, Reason};
use nota_core::params::{K_CONN_ITEM_MAX, P_CONN_TIMEOUT};
use nota_core::{Millis, UnixSecs};

use super::talk::Talk;

mod lists;

use lists::ListTable;

/// The two things the device asks of the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Call {
    Read,
    Push,
    /// A token request: the code redeemed, the access token renewed, the sign-in taken back.
    Token,
}

/// Which token request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TokenCall {
    Redeem,
    Refresh,
    Revoke,
}

/// What the device asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// The items changed after `cursor` (all live ones without), of one list or of every list.
    Read {
        cursor: Option<String>,
        list: Option<String>,
    },
    Push(Vec<Put>),
    /// The account's task lists (counts as a read for the script).
    Lists,
    /// A token request (a `Call` of its own for the script; a `Said::Problem` is the sign-in refused or expired).
    Token(TokenCall),
}

impl Order {
    pub fn read(cursor: Option<&str>) -> Order {
        Order::Read {
            cursor: cursor.map(str::to_owned),
            list: None,
        }
    }

    pub fn call(&self) -> Call {
        match self {
            Order::Read { .. } | Order::Lists => Call::Read,
            Order::Push(_) => Call::Push,
            Order::Token(_) => Call::Token,
        }
    }

    fn op(&self) -> Op {
        match self {
            Order::Read { .. } | Order::Lists => Op::Read,
            Order::Push(_) => Op::Update,
            Order::Token(_) => Op::Token,
        }
    }
}

/// What the other side says to one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// Served whole.
    Ok,
    /// `5xx`, `408`: may clear by itself.
    TryAgain,
    /// `429` or `503` with `Retry-After` in seconds.
    Throttled(u32),
    /// The connection cannot work as set up (`401`, `403`, a gone list).
    Problem(Problem),
    /// The request got no usable answer (DNS, TLS, a lost connection, a body over the limit).
    Fail(Failure),
    /// The connection breaks after `done` items were served (a read) or answered (a push); with `lost` the next put is also
    /// applied but its answer is lost.
    Cut { done: usize, lost: bool },
    /// The other side applied everything and the answer is lost.
    Dropped,
    /// The other side applied everything and never answers: the thread's timeout ends the request.
    Hang,
}

impl Said {
    /// This answer after `delay` instead of the remote's `think_time`.
    pub fn after(self, delay: Millis) -> Reply {
        Reply {
            said: self,
            after: Some(delay),
        }
    }

    /// The class of a call that fails before anything is served.
    fn failed(&self, op: Op) -> Option<Class> {
        match self {
            Said::TryAgain => Some(Class::TRY_AGAIN),
            Said::Throttled(secs) => Some(Class::TryAgain {
                retry_after: Some(*secs),
            }),
            Said::Problem(p) => Some(Class::Problem(*p)),
            Said::Fail(f) => Some(f.class(op)),
            Said::Ok | Said::Cut { .. } | Said::Dropped | Said::Hang => None,
        }
    }
}

/// One scripted answer and, where it differs from the remote's `think_time`, its delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub said: Said,
    pub after: Option<Millis>,
}

impl From<Said> for Reply {
    fn from(said: Said) -> Reply {
        Reply { said, after: None }
    }
}

/// One call the other side got.
#[derive(Debug, Clone)]
pub struct Seen {
    pub at: Millis,
    pub order: Order,
    pub said: Said,
    /// The puts that changed the other side, in order (a refused put, and a delete of what was not there, did not).
    pub applied: Vec<Put>,
    /// The items a read served and the puts a push answered: what the device saw.
    pub answered: usize,
}

/// An item the other side holds, or held (a deleted one stays as a tombstone for the feed).
#[derive(Debug, Clone)]
struct Held {
    key: Option<String>,
    seq: u64,
    modified: Option<UnixSecs>,
    deleted: bool,
    fields: RemoteFields,
}

/// The fake other side of one connection.
#[derive(Debug, Clone)]
pub struct FakeRemote {
    items: BTreeMap<String, Held>,
    /// The last number handed out: version, feed place and cursor.
    counter: u64,
    next_id: u64,
    utc: UnixSecs,
    expired: bool,
    scripts: BTreeMap<Call, VecDeque<Reply>>,
    down: Option<Said>,
    rejects: BTreeMap<String, Reason>,
    seen: Vec<Seen>,
    lists: ListTable,
    /// Items carry a change time (`LAST-MODIFIED`, `lastModifiedDateTime`, `updated`).
    pub timed: bool,
    /// A delete carries one too (CalDAV's sync report and Graph's `@removed` do not).
    pub delete_times: bool,
    /// Items have a CalDAV-style `href`.
    pub hrefs: bool,
    /// Creates keep no key of the device and a create is never refused for its key (Google Tasks): the only way
    /// to tell that a create went through is the item, by its list and title.
    pub keyless: bool,
    /// What an id starts with (the number follows): a scenario that looks for ids in the device's files makes it long.
    pub id_stem: String,
    /// Text over this is refused `TooLong` (`413`).
    pub item_max: usize,
    /// From the request to the answer.
    pub think_time: Millis,
    /// How long a carrier failure takes to show.
    pub failure_time: Millis,
}

impl Default for FakeRemote {
    fn default() -> FakeRemote {
        FakeRemote {
            items: BTreeMap::new(),
            counter: 0,
            next_id: 0,
            utc: UnixSecs::new(1_700_000_000),
            expired: false,
            scripts: BTreeMap::new(),
            down: None,
            rejects: BTreeMap::new(),
            seen: Vec::new(),
            lists: ListTable::default(),
            timed: true,
            delete_times: false,
            hrefs: false,
            keyless: false,
            id_stem: "r".to_owned(),
            item_max: 4 * K_CONN_ITEM_MAX,
            think_time: Millis::new(400),
            failure_time: Millis::new(300),
        }
    }
}

fn cursor_text(n: u64) -> String {
    format!("c{n}")
}

fn parse_cursor(text: &str) -> Option<u64> {
    text.strip_prefix('c')?.parse().ok()
}

impl FakeRemote {
    pub fn new() -> FakeRemote {
        FakeRemote::default()
    }

    // ---- the other user ---------------------------------------------------------------------------------------------

    /// The other side's clock: the change time of what happens next.
    pub fn set_utc(&mut self, utc: UnixSecs) {
        self.utc = utc;
    }

    pub fn utc(&self) -> UnixSecs {
        self.utc
    }

    /// A new item made by the other user.
    pub fn add(&mut self, fields: RemoteFields) -> RemoteRef {
        self.insert(None, fields)
    }

    /// A new item that carries the create key of a device, as if the device's create had gone through.
    pub fn add_keyed(&mut self, key: &str, fields: RemoteFields) -> RemoteRef {
        self.insert(Some(key.to_owned()), fields)
    }

    /// The other user edits an item. `None`: no such live item.
    pub fn edit(&mut self, id: &str, change: impl FnOnce(&mut RemoteFields)) -> Option<RemoteRef> {
        let held = self.items.get(id).filter(|h| !h.deleted)?;
        let mut fields = held.fields.clone();
        change(&mut fields);
        Some(self.replace(id, fields))
    }

    /// The other user deletes an item. `false`: no such live item.
    pub fn remove(&mut self, id: &str) -> bool {
        if self.items.get(id).is_none_or(|h| h.deleted) {
            return false;
        }
        self.tombstone(id);
        true
    }

    /// The next cursor read is answered as a full one (the server no longer knows the token).
    pub fn expire_cursors(&mut self) {
        self.expired = true;
    }

    // ---- the script -------------------------------------------------------------------------------------------------

    /// The next calls of `call` are answered with these, in order.
    pub fn script<R: Into<Reply>>(&mut self, call: Call, replies: impl IntoIterator<Item = R>) {
        self.scripts
            .entry(call)
            .or_default()
            .extend(replies.into_iter().map(Into::into));
    }

    /// While set, every call that has no scripted answer left gets this (a refused password stays refused).
    pub fn set_down(&mut self, said: Option<Said>) {
        self.down = said;
    }

    /// The next put of this create key or item id is refused with `reason`.
    pub fn reject(&mut self, key_or_id: &str, reason: Reason) {
        self.rejects.insert(key_or_id.to_owned(), reason);
    }

    // ---- what it holds ----------------------------------------------------------------------------------------------

    /// The live item `id` as a read would deliver it.
    pub fn item(&self, id: &str) -> Option<RemoteItem> {
        self.items
            .get(id)
            .filter(|h| !h.deleted)
            .map(|h| self.delivered(id, h))
    }

    pub fn fields(&self, id: &str) -> Option<&RemoteFields> {
        self.items.get(id).filter(|h| !h.deleted).map(|h| &h.fields)
    }

    /// The ids of the live items.
    pub fn ids(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter(|(_, h)| !h.deleted)
            .map(|(id, _)| id.as_str())
            .collect()
    }

    /// The live items.
    pub fn live(&self) -> usize {
        self.items.values().filter(|h| !h.deleted).count()
    }

    /// The cursor a read made now would end with.
    pub fn cursor(&self) -> String {
        cursor_text(self.counter)
    }

    /// The live item that carries this create key.
    pub fn id_of_key(&self, key: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|(_, h)| !h.deleted && h.key.as_deref() == Some(key))
            .map(|(id, _)| id.as_str())
    }

    // ---- the record -------------------------------------------------------------------------------------------------

    /// Every call so far, in order.
    pub fn requests(&self) -> &[Seen] {
        &self.seen
    }

    pub fn reads(&self) -> Vec<&Seen> {
        self.calls(Call::Read)
    }

    pub fn pushes(&self) -> Vec<&Seen> {
        self.calls(Call::Push)
    }

    fn calls(&self, call: Call) -> Vec<&Seen> {
        self.seen
            .iter()
            .filter(|s| s.order.call() == call)
            .collect()
    }

    /// Every put that changed the other side, in order (a create applied twice shows twice, so a test can check that nothing is doubled).
    pub fn applied(&self) -> Vec<&Put> {
        self.seen.iter().flat_map(|s| s.applied.iter()).collect()
    }

    /// Scripted answers nobody asked for.
    pub fn unused(&self) -> usize {
        self.scripts.values().map(VecDeque::len).sum()
    }

    // ---- the device's call ------------------------------------------------------------------------------------------

    /// The other side's answer to a call made at `at`: the conversation the device would have, and the time it takes.
    pub fn serve(&mut self, at: Millis, order: &Order) -> Talk {
        let reply = self
            .scripts
            .get_mut(&order.call())
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| self.down.clone().unwrap_or(Said::Ok).into());
        let mut seen = Seen {
            at,
            order: order.clone(),
            said: reply.said.clone(),
            applied: Vec::new(),
            answered: 0,
        };
        let mut talk = Talk::default();
        talk.after = reply.after.unwrap_or(match reply.said {
            Said::Fail(Failure::Net(_)) => self.failure_time,
            Said::Hang => P_CONN_TIMEOUT,
            _ => self.think_time,
        });
        if let Some(class) = reply.said.failed(order.op()) {
            talk.fail(class);
        } else {
            match order {
                Order::Read { cursor, list } => {
                    self.serve_read(&mut talk, &mut seen, cursor.as_deref(), list.as_deref());
                }
                Order::Push(puts) => self.serve_push(&mut talk, &mut seen, puts),
                Order::Lists => self.serve_lists(&mut talk, &mut seen),
                Order::Token(_)
                    if matches!(seen.said, Said::Cut { .. } | Said::Dropped | Said::Hang) =>
                {
                    talk.fail(Class::TRY_AGAIN);
                }
                Order::Token(_) => talk.finish(),
            }
        }
        self.seen.push(seen);
        talk
    }

    fn serve_read(
        &mut self,
        talk: &mut Talk,
        seen: &mut Seen,
        cursor: Option<&str>,
        list: Option<&str>,
    ) {
        let (items, full) = self.changes(cursor, list);
        talk.full = full;
        let lost = matches!(seen.said, Said::Dropped | Said::Hang);
        let cut = match seen.said {
            Said::Cut { done, .. } => Some(done),
            _ => None,
        };
        if !lost {
            for item in items.iter().take(cut.unwrap_or(usize::MAX)) {
                match item.check() {
                    Ok(()) => talk.item(item),
                    Err(reason) => talk.refuse(&item.link.id, reason),
                }
                seen.answered += 1;
            }
        }
        if lost || cut.is_some() {
            talk.fail(Class::TRY_AGAIN);
        } else {
            talk.cursor = Some(cursor_text(self.counter));
            talk.finish();
        }
    }

    fn serve_lists(&mut self, talk: &mut Talk, seen: &mut Seen) {
        let mut lists = self.lists();
        match seen.said {
            Said::Dropped | Said::Hang => lists.clear(),
            Said::Cut { done, .. } => lists.truncate(done),
            _ => {}
        }
        seen.answered = lists.len();
        talk.lists = lists;
        if matches!(seen.said, Said::Cut { .. } | Said::Dropped | Said::Hang) {
            talk.fail(Class::TRY_AGAIN);
        } else {
            talk.finish();
        }
    }

    fn serve_push(&mut self, talk: &mut Talk, seen: &mut Seen, puts: &[Put]) {
        let (answered, lost_next, all_lost) = match seen.said {
            Said::Cut { done, lost } => (done.min(puts.len()), lost, false),
            Said::Dropped | Said::Hang => (0, false, true),
            _ => (puts.len(), false, false),
        };
        for (i, put) in puts.iter().enumerate() {
            let answered_here = !all_lost && i < answered;
            let lost_here = all_lost || (lost_next && i == answered);
            if !answered_here && !lost_here {
                break;
            }
            let result = self.apply(put);
            if matches!(result, Ok((_, true))) {
                seen.applied.push(put.clone());
            }
            if answered_here {
                seen.answered += 1;
                match result {
                    Ok((pushed, _)) => talk.pushed(pushed),
                    Err(refusal) => talk.refused(refusal),
                }
            } else if !all_lost {
                break;
            }
        }
        if all_lost || matches!(seen.said, Said::Cut { .. }) {
            talk.fail(Class::TRY_AGAIN);
        } else {
            talk.finish();
        }
    }

    // ---- the state --------------------------------------------------------------------------------------------------

    fn bump(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    fn stamp(&self, deleted: bool) -> Option<UnixSecs> {
        (self.timed && (!deleted || self.delete_times)).then_some(self.utc)
    }

    fn ref_of(&self, id: &str, held: &Held) -> RemoteRef {
        RemoteRef {
            id: id.to_owned(),
            version: format!("v{}", held.seq),
            href: self.hrefs.then(|| format!("/cal/{id}.ics")),
            occ: None,
        }
    }

    fn delivered(&self, id: &str, held: &Held) -> RemoteItem {
        RemoteItem {
            link: self.ref_of(id, held),
            modified: held.modified,
            deleted: held.deleted,
            key: held.key.clone(),
            fields: if held.deleted {
                RemoteFields::default()
            } else {
                held.fields.clone()
            },
        }
    }

    fn insert(&mut self, key: Option<String>, fields: RemoteFields) -> RemoteRef {
        self.next_id += 1;
        let id = format!("{}{}", self.id_stem, self.next_id);
        let seq = self.bump();
        let held = Held {
            key,
            seq,
            modified: self.stamp(false),
            deleted: false,
            fields,
        };
        let link = self.ref_of(&id, &held);
        self.items.insert(id, held);
        link
    }

    fn replace(&mut self, id: &str, fields: RemoteFields) -> RemoteRef {
        let seq = self.bump();
        let modified = self.stamp(false);
        if let Some(held) = self.items.get_mut(id) {
            held.seq = seq;
            held.modified = modified;
            held.fields = fields;
        }
        self.items
            .get(id)
            .map_or_else(|| RemoteRef::new(id, ""), |held| self.ref_of(id, held))
    }

    fn tombstone(&mut self, id: &str) {
        let seq = self.bump();
        let modified = self.stamp(true);
        if let Some(held) = self.items.get_mut(id) {
            held.seq = seq;
            held.modified = modified;
            held.deleted = true;
        }
    }

    /// The feed after `cursor`, in the order the changes happened, and whether it is a full listing.
    fn changes(&mut self, cursor: Option<&str>, list: Option<&str>) -> (Vec<RemoteItem>, bool) {
        let expired = cursor.is_some() && std::mem::take(&mut self.expired);
        let since = cursor.and_then(parse_cursor).filter(|_| !expired);
        let mut held: Vec<(&String, &Held)> = self
            .items
            .iter()
            .filter(|(_, h)| list.is_none_or(|l| h.fields.list.as_deref() == Some(l)))
            .filter(|(_, h)| match since {
                Some(n) => h.seq > n,
                None => !h.deleted,
            })
            .collect();
        held.sort_by_key(|(_, h)| h.seq);
        let items = held
            .into_iter()
            .map(|(id, h)| self.delivered(id, h))
            .collect();
        (items, since.is_none())
    }

    fn too_long(&self, fields: &RemoteFields) -> bool {
        fields.text_len() > self.item_max
    }

    fn live_held(&self, id: &str) -> Option<&Held> {
        self.items.get(id).filter(|h| !h.deleted)
    }

    /// One put. `Ok((pushed, changed))`: the answer, and whether the other side changed.
    fn apply(&mut self, put: &Put) -> Result<(Pushed, bool), Refusal> {
        let refuse = |id: &str, reason| {
            Err(Refusal {
                id: id.to_owned(),
                reason,
            })
        };
        let key = put.key();
        if let Some(reason) = self.rejects.remove(key) {
            return refuse(key, reason);
        }
        match put {
            Put::Create { key, fields } => {
                if self.too_long(fields) {
                    return refuse(key, Reason::TooLong);
                }
                if !self.keyless && self.items.values().any(|h| h.key.as_deref() == Some(key)) {
                    return refuse(key, Reason::Conflict);
                }
                let kept = (!self.keyless).then(|| key.clone());
                let remote = self.insert(kept, fields.clone());
                Ok((self.confirm(key, Some(remote)), true))
            }
            Put::Update {
                id,
                version,
                fields,
                ..
            } => {
                if self.too_long(fields) {
                    return refuse(id, Reason::TooLong);
                }
                match self.live_held(id) {
                    Some(h) if self.version_ok(id, h, version.as_deref()) => {}
                    _ => return refuse(id, Reason::Conflict),
                }
                let remote = self.replace(id, fields.clone());
                Ok((self.confirm(id, Some(remote)), true))
            }
            Put::MakeList { .. } | Put::RenameList { .. } => self.apply_list(put),
            Put::Delete { id, version, .. } => match self.live_held(id) {
                None => Ok((self.confirm(id, None), false)),
                Some(h) if !self.version_ok(id, h, version.as_deref()) => {
                    refuse(id, Reason::Conflict)
                }
                Some(_) => {
                    self.tombstone(id);
                    Ok((self.confirm(id, None), true))
                }
            },
        }
    }

    fn version_ok(&self, id: &str, held: &Held, version: Option<&str>) -> bool {
        version.is_none_or(|v| v == self.ref_of(id, held).version)
    }

    fn confirm(&self, key: &str, remote: Option<RemoteRef>) -> Pushed {
        Pushed {
            key: key.to_owned(),
            remote,
            occ: None,
        }
    }
}
