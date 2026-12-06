// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors in the App: a read's batch applied item by item through the edit queue.
//!
//! [`App::conn_apply`] queues one [`ConnApply`] (what the provider's conversation yielded: `Batch`, slot, kind, epoch, and the
//! list → project table of the Tasks row) as `Job::Remote` in `app/edit.rs`. The job runs when the agenda is in memory, **one
//! record in flight**: each item is planned by `connect::apply::act` against the agenda as it is *then*, sent as one record
//! with `src: connector` and counted only after `Appended`; the next item follows. A tag the item names and the
//! agenda lacks is its own record first. An item the device refuses (the agenda's rules, `check_task_row`) is *not synced* with the
//! reason; an item that needs no record (the same version again, a change the push sends) is passed by.
//!
//! When the last item is settled the [`Applied`] report is ready ([`App::conn_applied`]): the phase asks for the next batch
//! only then, and moves the read's cursor only if `complete` (a refused append gives the batch up: what was applied stays,
//! the rest comes with the next read, where an equal version is `Nothing`). `Applied::settle` notes the refusals in the
//! connection's `ConnState`. After `Appended` of a change the undo line goes to `OUT/UNDO.JSL` (`undo_added_connector`):
//! the device's row for a remote win, the other side's version with `lost` for a device win; the page lists them with
//! the outlet's (`App::outlet_changes`) and undoes them as a pulled command's.
//!
//! **Deletes.** The other side's delete of a linked item is one record without a tombstone and
//! the undo line `Deleted`; a task's is held until the read ends (`ConnApply.ends`: the last batch of the connection's
//! read, every list), because Microsoft To Do and Google Tasks show a task that moved to another list as a delete and a
//! create. At the end `connect::recognise` pairs the held deletes with the tasks the read created: the older task takes the
//! new one's link and project and the new one is removed (two records; a cut between leaves two tasks with one link, and
//! the next `ends` removes the newer one, which shares the link: `apply::duplicates`). What is not paired is deleted
//! then, planned again against the agenda as it is then. A read that ends any other way (a failure, the budget) must still
//! send `ends`, with no items, or the held deletes are given up with the batch (the cursor was stored already: they come
//! back only with a full read).
//!
//! **The window and the capacity.** A Calendar batch that carries the read's `window`
//! first removes, by one `conn.trim` record, the connection's linked events that were not changed on the device and ended
//! before it; an event it would newly make that lies outside the window is passed by (`Applied::outside`). A
//! create the agenda refuses as full is not given up at once: if a linked, unchanged event is farther from today than the
//! new one (an open task: a done one), one record removes it and the item is planned again; else it is counted in
//! `Applied::full` (*device full*). The device's own changes are never touched.
//!
//! Nothing here prints an id, a name or a title: `Debug` of the types prints counts.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use super::agenda::CommitError;
use super::edit::Step;
use super::{App, Effect};
use crate::agenda::journal::{Op, TaskRow};
use crate::agenda::model::TaskId;
use crate::connect::apply::{act, duplicates, find, Act, Did, Env, Write};
use crate::connect::conv::{Batch, RemoteItem};
use crate::connect::window::{room, today, trim, Incoming, Span};
use crate::connect::{recognise, ConnState, Epoch, Kind, Merge, Reason, Slot, Window};
use crate::outlet::undo::{Draft, Item, Prior, What};
use crate::time::{Millis, UnixSecs};

/// How many task deletes one read holds back for the pairing with its creates; more are followed at once (a move between
/// lists is then not recognised, and the task is deleted and made again).
const HELD_MAX: usize = 256;
/// How many tasks a read made are noted for the pairing.
const CREATED_MAX: usize = 4096;

/// One read's batch for the App to apply.
pub struct ConnApply {
    pub slot: Slot,
    pub kind: Kind,
    pub epoch: Epoch,
    /// The Tasks row: the remote id of each chosen list and the device project it is matched to; a task of another
    /// list, or of none, goes to Inbox (a linked one stays where it is).
    pub lists: Vec<(String, u32)>,
    pub items: Batch,
    /// The last batch of the connection's read in this turn (every list of the Tasks row): the held task deletes are
    /// settled after its items. An empty batch with `ends` settles them when the read stopped any other way.
    pub ends: bool,
    /// The Calendar row: the window of this read (`connect::window::window`), also kept in `ConnState` by `begin_read`.
    /// With it the batch cleans up first and makes no event outside it; without it neither happens.
    pub window: Option<Window>,
    /// The connection's first read (`connect::first_read`): an item with no link is matched with an unlinked
    /// device item of the same title and start or list, and the device's version wins.
    pub first: bool,
    /// Records written before the items, one at a time (`push::settle`: the `link.set` and `link.gone` of a push the other
    /// side answered); a refused one is passed by.
    pub records: Vec<Op>,
}

impl ConnApply {
    fn project(&self, item: &RemoteItem) -> Option<u32> {
        let list = item.fields.list.as_deref()?;
        self.lists
            .iter()
            .find(|(id, _)| id == list)
            .map(|(_, p)| *p)
    }
}

impl fmt::Debug for ConnApply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ConnApply({} {}, {} items{})",
            self.slot.number(),
            self.kind.word(),
            self.items.len(),
            if self.ends { ", ends" } else { "" }
        )
    }
}

/// What a batch did. Counted after the card had the record.
#[derive(Clone, PartialEq, Eq)]
pub struct Applied {
    pub slot: Slot,
    /// Every item was settled. `false`: the card or the agenda failed and the rest was given up; the read's cursor must stay.
    pub complete: bool,
    pub created: u32,
    /// The other side's version replaced the device's (also a conflict it won).
    pub changed: u32,
    /// Only the link was set.
    pub linked: u32,
    /// The device's version won a conflict; the other side's is in the undo list.
    pub lost: u32,
    /// The other side's deletes the device followed.
    pub deleted: u32,
    /// Plans a record could not carry (the item they name was not there).
    pub deferred: u32,
    /// Items the agenda had no room for (`P_CAPACITY`) and no farther item gave its place.
    pub full: u32,
    /// Events outside the read's window that were not made.
    pub outside: u32,
    /// Items that did not read back from the batch.
    pub unreadable: u32,
    /// *Not synced*: the device's name for the item (`t12`) or the remote id of one it never had, and why.
    pub refused: Vec<(String, Reason)>,
    /// Names that were refused before and applied now.
    pub fine: Vec<String>,
    /// Items (`t12`) the device's version won over the other side's delete: they go out again as new items.
    pub again: Vec<String>,
}

impl Applied {
    pub(crate) fn new(slot: Slot) -> Applied {
        Applied {
            slot,
            complete: false,
            created: 0,
            changed: 0,
            linked: 0,
            lost: 0,
            deleted: 0,
            deferred: 0,
            full: 0,
            outside: 0,
            unreadable: 0,
            refused: Vec::new(),
            fine: Vec::new(),
            again: Vec::new(),
        }
    }

    /// The items the other side changed on the device (the toast's count).
    pub fn changes(&self) -> u32 {
        self.created + self.changed + self.deleted
    }

    /// Notes the refusals and the items that went through in the connection's state and adds the items the
    /// device had no room for to its *device full* count (`ConnState::begin_read` starts it over).
    pub fn settle(&self, state: &mut ConnState) {
        state.add_full(self.full);
        for name in &self.fine {
            state.unrefuse(name);
        }
        for (name, why) in &self.refused {
            state.refuse(name, *why);
        }
        for name in &self.again {
            state.send_again(name);
        }
    }
}

impl fmt::Debug for Applied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Applied(complete {}, +{} ~{} -{} link {} lost {} deferred {} full {} refused {})",
            self.complete,
            self.created,
            self.changed,
            self.deleted,
            self.linked,
            self.lost,
            self.deferred,
            self.full,
            self.refused.len()
        )
    }
}

/// A connector's record on its way: what it did and the line it leaves.
pub(super) struct Sent {
    did: Option<Did>,
    draft: Option<Draft>,
    names: Vec<String>,
}

impl Sent {
    /// The record removes an item (the page's questions about it go with it).
    pub(super) fn deletes(&self) -> bool {
        self.did == Some(Did::Deleted)
    }
}

impl fmt::Debug for Sent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sent({:?})", self.did)
    }
}

#[derive(Debug)]
struct Run {
    order: Arc<ConnApply>,
    next: usize,
    /// Records of `order.records` sent.
    sent: usize,
    report: Applied,
    /// The window's clean-up is done (or there is none).
    trimmed: bool,
}

/// The end of a read: the pairing of held deletes with created tasks, then what is left of the deletes.
#[derive(Debug)]
struct Tail {
    merges: VecDeque<Merge>,
    /// The task a merge made redundant, to be removed after the record that gave its link to the older one.
    second: Option<TaskId>,
    /// Tasks that share a link with an older one (a cut between the two records of a move): removed.
    dupes: VecDeque<TaskId>,
    replay: VecDeque<RemoteItem>,
}

#[derive(Debug, Default)]
pub(super) struct ConnFlow {
    /// The batches queued, the one being applied first (their jobs are in the edit queue in the same order).
    runs: VecDeque<Run>,
    done: VecDeque<Applied>,
    /// Keys of tags that could not be made for the item in hand: left off, the item goes on.
    skipped: Vec<String>,
    /// The deletes of linked tasks this read has seen, until it ends (`HELD_MAX`).
    held: Vec<RemoteItem>,
    /// The numbers of the tasks this read has made (`CREATED_MAX`).
    created: Vec<u32>,
    tail: Option<Tail>,
}

/// Where the loop of a batch goes on.
enum Flow {
    On,
    Wait,
    Done,
}

impl App {
    /// Queues a read's batch (the agenda is asked for if it is not here). The report follows through [`App::conn_applied`].
    pub fn conn_apply(&mut self, now: Millis, order: ConnApply, fx: &mut Vec<Effect>) {
        let report = Applied::new(order.slot);
        self.conn_flow.runs.push_back(Run {
            order: Arc::new(order),
            next: 0,
            sent: 0,
            report,
            trimmed: false,
        });
        self.queue_remote();
        self.edit_settle(now, fx);
    }

    /// The oldest finished batch's report.
    pub fn conn_applied(&mut self) -> Option<Applied> {
        self.conn_flow.done.pop_front()
    }

    /// Whether a batch is queued or being applied (the phase does not ask for the next before the report).
    pub fn conn_applying(&self) -> bool {
        !self.conn_flow.runs.is_empty()
    }

    /// The front batch: its items one record at a time. `Wait` while a record is on its way, `Done` when the batch is.
    pub(super) fn run_remote(&mut self, now: Millis, fx: &mut Vec<Effect>) -> Step {
        loop {
            if self.edit_busy() {
                return Step::Wait;
            }
            let Some(run) = self.conn_flow.runs.front() else {
                return Step::Done;
            };
            let order = Arc::clone(&run.order);
            let flow = if !run.trimmed && order.slot == Slot::Cal && order.window.is_some() {
                self.conn_trim(now, &order, fx)
            } else if run.sent < order.records.len() {
                self.conn_record(now, &order, fx)
            } else if run.next < order.items.len() {
                self.conn_item(now, &order, fx)
            } else {
                self.conn_tail(now, &order, fx)
            };
            match flow {
                Flow::On => {}
                Flow::Wait => return Step::Wait,
                Flow::Done => return Step::Done,
            }
        }
    }

    /// The batch's next item, planned against the agenda as it is now.
    fn conn_item(&mut self, now: Millis, order: &Arc<ConnApply>, fx: &mut Vec<Effect>) -> Flow {
        let next = self.conn_flow.runs.front().map_or(0, |run| run.next);
        match order.items.get(next) {
            Err(_) => {
                self.conn_step(|report| report.unreadable += 1);
                Flow::On
            }
            Ok(item) => match self.conn_plan(now, order, &item) {
                Some(act) if outside(order, &act) => {
                    self.conn_step(|report| report.outside += 1);
                    Flow::On
                }
                Some(act) => self.conn_act(act, Some(item), true, fx),
                None => self.conn_stop(),
            },
        }
    }

    /// The next of the batch's own records (a push's links).
    fn conn_record(&mut self, now: Millis, order: &Arc<ConnApply>, fx: &mut Vec<Effect>) -> Flow {
        let Some(at) = self.tx_clock(now).utc else {
            return self.conn_stop();
        };
        let sent = self.conn_flow.runs.front().map_or(0, |run| run.sent);
        let Some(op) = order.records.get(sent) else {
            return Flow::On;
        };
        match self.conn_send(Write::bare(op.clone(), at), fx) {
            Err(CommitError::Busy) => return Flow::Wait,
            Err(CommitError::NotLoaded) => return self.conn_stop(),
            Ok(()) | Err(CommitError::Refused(_)) => {}
        }
        if let Some(run) = self.conn_flow.runs.front_mut() {
            run.sent += 1;
        }
        Flow::On
    }

    /// The clean-up of a Calendar batch with a window: one `conn.trim` for the events that left it.
    fn conn_trim(&mut self, now: Millis, order: &Arc<ConnApply>, fx: &mut Vec<Effect>) -> Flow {
        let Some(at) = self.tx_clock(now).utc else {
            return self.conn_stop();
        };
        let Some(agenda) = self.agenda() else {
            return self.conn_stop();
        };
        let op = order.window.and_then(|w| trim(agenda, order.epoch, &w));
        let Some(op) = op else {
            self.conn_trimmed();
            return Flow::On;
        };
        match self.conn_send(Write::bare(op, at), fx) {
            Err(CommitError::Busy) => return Flow::Wait,
            Err(CommitError::NotLoaded) => return self.conn_stop(),
            Ok(()) | Err(CommitError::Refused(_)) => {}
        }
        self.conn_trimmed();
        Flow::On
    }

    fn conn_trimmed(&mut self) {
        if let Some(run) = self.conn_flow.runs.front_mut() {
            run.trimmed = true;
        }
    }

    /// The record that gives up the place of a farther item for `incoming`, sent; `None` when nothing may go.
    fn conn_make_room(
        &mut self,
        incoming: Incoming,
        at: UnixSecs,
        fx: &mut Vec<Effect>,
    ) -> Option<Result<(), CommitError>> {
        let epoch = self.conn_flow.runs.front()?.order.epoch;
        let today = today(at, self.zone_name)?;
        let op = room(self.agenda()?, epoch, incoming, today)?;
        Some(self.conn_send(Write::bare(op, at), fx))
    }

    /// What to do with `item`; `None` when the device has no clock or no agenda (the batch is given up).
    fn conn_plan(&mut self, now: Millis, order: &ConnApply, item: &RemoteItem) -> Option<Act> {
        let at = self.tx_clock(now).utc?;
        let agenda = self.agenda()?;
        let env = Env {
            slot: order.slot,
            kind: order.kind,
            epoch: order.epoch,
            zone: self.zone_name,
            now: at,
            project: order.project(item),
            first: order.first,
        };
        Some(match item.check() {
            Err(why) => Act::Refuse {
                name: item.link.id.clone(),
                why,
            },
            Ok(()) => act(agenda, item, &env, &self.conn_flow.skipped),
        })
    }

    fn conn_stop(&mut self) -> Flow {
        self.conn_give_up();
        Flow::Done
    }

    /// Carries out what [`act`] said. `advance` is false for what the end of a read does beyond the batch's items.
    fn conn_act(
        &mut self,
        act: Act,
        item: Option<RemoteItem>,
        advance: bool,
        fx: &mut Vec<Effect>,
    ) -> Flow {
        let tally = |app: &mut App, f: &dyn Fn(&mut Applied)| {
            if advance {
                app.conn_step(f);
            } else if let Some(run) = app.conn_flow.runs.front_mut() {
                f(&mut run.report);
            }
        };
        match act {
            Act::Nothing => tally(self, &|_| {}),
            Act::Deferred => tally(self, &|report| report.deferred += 1),
            Act::Refuse { name, why } => {
                tally(self, &|report| report.refused.push((name.clone(), why)));
            }
            Act::Delete(write) => return self.conn_delete(write, item, advance, fx),
            Act::Tag(key, write) => match self.conn_send(write, fx) {
                Ok(()) => {}
                Err(CommitError::Busy) => return Flow::Wait,
                Err(CommitError::NotLoaded) => return self.conn_stop(),
                Err(CommitError::Refused(_)) => self.conn_flow.skipped.push(key),
            },
            Act::Write(write) => return self.conn_write(write, advance, fx),
        }
        Flow::On
    }

    /// A task's delete is held until the read ends (it may be a move); anything else is followed now.
    fn conn_delete(
        &mut self,
        write: Write,
        item: Option<RemoteItem>,
        advance: bool,
        fx: &mut Vec<Effect>,
    ) -> Flow {
        let is_task = matches!(write.op, Op::TaskDelete { .. });
        match item {
            Some(item) if is_task && advance && self.conn_flow.held.len() < HELD_MAX => {
                self.conn_flow.held.push(item);
                self.conn_step(|_| {});
                Flow::On
            }
            _ => self.conn_write(write, advance, fx),
        }
    }

    fn conn_write(&mut self, write: Write, advance: bool, fx: &mut Vec<Effect>) -> Flow {
        let (name, did, at) = (write.name.clone(), write.did, write.at);
        let incoming = Incoming::of_op(&write.op).filter(|_| did == Some(Did::Created));
        let settle = |app: &mut App, f: &dyn Fn(&mut Applied)| {
            if advance {
                app.conn_step(f);
            } else if let Some(run) = app.conn_flow.runs.front_mut() {
                f(&mut run.report);
            }
        };
        match self.conn_send(write, fx) {
            Ok(()) => settle(self, &|_| {}),
            Err(CommitError::Busy) => return Flow::Wait,
            Err(CommitError::NotLoaded) => return self.conn_stop(),
            Err(refused) if refused.is_full() && did == Some(Did::Created) => {
                match incoming.and_then(|incoming| self.conn_make_room(incoming, at, fx)) {
                    // the item is planned again once the card has the record that made room
                    Some(Ok(())) => {}
                    Some(Err(CommitError::Busy)) => return Flow::Wait,
                    _ => settle(self, &|report| report.full += 1),
                }
            }
            Err(_) => settle(self, &|report| {
                report.refused.push((name.clone(), Reason::Malformed));
            }),
        }
        Flow::On
    }

    /// After the batch's items: for the batch that ends the read, the held deletes (merges first, then the rest).
    fn conn_tail(&mut self, now: Millis, order: &Arc<ConnApply>, fx: &mut Vec<Effect>) -> Flow {
        if !order.ends {
            self.conn_finish();
            return Flow::Done;
        }
        if self.conn_flow.tail.is_none() {
            let Some(tail) = self.conn_tail_start(now, order) else {
                return self.conn_stop();
            };
            self.conn_flow.tail = Some(tail);
        }
        let Some(tail) = self.conn_flow.tail.as_mut() else {
            return self.conn_stop();
        };
        // a step that has to wait for the card is put back and tried again
        if let Some(created) = tail.second.take() {
            let at = self.tx_clock(now).utc.unwrap_or(UnixSecs::new(0));
            let write = Write {
                op: Op::TaskDelete { id: created.get() },
                at,
                did: None,
                draft: None,
                names: Vec::new(),
                name: String::new(),
            };
            let flow = self.conn_write(write, false, fx);
            return self.conn_retry(flow, |tail| tail.second = Some(created));
        }
        if let Some(merge) = tail.merges.pop_front() {
            let (keep, created) = (merge.keep, merge.created);
            let write = self
                .agenda()
                .and_then(|agenda| merge_write(agenda, keep, created));
            let Some(write) = write else { return Flow::On };
            let flow = self.conn_write(write, false, fx);
            let flow = self.conn_retry(flow, |tail| tail.merges.push_front(merge));
            // the older task is the one the user knows: the new one goes only once the card has the move
            if matches!(flow, Flow::On) && self.edit_busy() {
                if let Some(tail) = self.conn_flow.tail.as_mut() {
                    tail.second = Some(created);
                }
            }
            return flow;
        }
        if let Some(dupe) = tail.dupes.pop_front() {
            let at = self.tx_clock(now).utc.unwrap_or(UnixSecs::new(0));
            let flow = self.conn_write(
                Write::bare(Op::TaskDelete { id: dupe.get() }, at),
                false,
                fx,
            );
            return self.conn_retry(flow, |tail| tail.dupes.push_front(dupe));
        }
        if let Some(item) = tail.replay.pop_front() {
            let Some(act) = self.conn_plan(now, order, &item) else {
                return self.conn_stop();
            };
            let flow = self.conn_act(act, Some(item.clone()), false, fx);
            return self.conn_retry(flow, |tail| tail.replay.push_front(item));
        }
        self.conn_finish();
        Flow::Done
    }

    fn conn_retry(&mut self, flow: Flow, put_back: impl FnOnce(&mut Tail)) -> Flow {
        if let (Flow::Wait, Some(tail)) = (&flow, self.conn_flow.tail.as_mut()) {
            put_back(tail);
        }
        flow
    }

    /// The pairing of the read's held deletes with the tasks it made.
    fn conn_tail_start(&mut self, now: Millis, order: &ConnApply) -> Option<Tail> {
        let held = std::mem::take(&mut self.conn_flow.held);
        let created = std::mem::take(&mut self.conn_flow.created);
        let at = self.tx_clock(now).utc?;
        let agenda = self.agenda()?;
        let env = Env {
            slot: order.slot,
            kind: order.kind,
            epoch: order.epoch,
            zone: self.zone_name,
            now: at,
            project: None,
            first: false,
        };
        let deleted: Vec<TaskId> = held
            .iter()
            .filter_map(|item| TaskId::new(find(agenda, &env, item).task()?))
            .collect();
        let created: Vec<TaskId> = created
            .into_iter()
            .filter_map(TaskId::new)
            .filter(|id| agenda.task(*id).is_some())
            .collect();
        Some(Tail {
            merges: recognise(agenda, &deleted, &created).into(),
            second: None,
            dupes: duplicates(agenda, order.slot, order.epoch).into(),
            replay: held.into(),
        })
    }

    fn conn_send(&mut self, write: Write, fx: &mut Vec<Effect>) -> Result<(), CommitError> {
        let Write {
            op,
            at,
            did,
            draft,
            names,
            ..
        } = write;
        self.edit_send_connector(op, at, Sent { did, draft, names }, fx)
    }

    /// The item in hand is settled: counted by `f`, the next one is up.
    fn conn_step(&mut self, f: impl FnOnce(&mut Applied)) {
        if let Some(run) = self.conn_flow.runs.front_mut() {
            f(&mut run.report);
            run.next += 1;
        }
        self.conn_flow.skipped.clear();
    }

    /// A record is on the card: the item counts, its line goes to the undo file.
    pub(super) fn conn_appended(&mut self, sent: Sent, fx: &mut Vec<Effect>) {
        let lost = sent.did == Some(Did::Lost);
        if let (
            Some(Did::Created),
            Some(Draft {
                item: Item::Task(id),
                ..
            }),
        ) = (sent.did, &sent.draft)
        {
            if self.conn_flow.created.len() < CREATED_MAX {
                self.conn_flow.created.push(*id);
            }
        }
        if let Some(run) = self.conn_flow.runs.front_mut() {
            let report = &mut run.report;
            match sent.did {
                Some(Did::Created) => report.created += 1,
                Some(Did::Changed) => report.changed += 1,
                Some(Did::Linked) => report.linked += 1,
                Some(Did::Lost) => report.lost += 1,
                Some(Did::Remade) => {
                    report.lost += 1;
                    report.again.extend(sent.names.iter().cloned());
                }
                Some(Did::Deleted) => report.deleted += 1,
                Some(Did::Confirmed) | None => {}
            }
            report.fine.extend(sent.names);
        }
        if let Some(draft) = sent.draft {
            self.undo_added_connector(draft, lost, fx);
        }
    }

    fn conn_finish(&mut self) {
        self.conn_flow.tail = None;
        if let Some(mut run) = self.conn_flow.runs.pop_front() {
            run.report.complete = true;
            self.conn_flow.done.push_back(run.report);
        }
    }

    /// The batch is given up where it stands (the job leaves the queue by itself or is dropped by the caller).
    pub(super) fn conn_give_up(&mut self) {
        self.conn_flow.tail = None;
        self.conn_flow.held.clear();
        self.conn_flow.created.clear();
        if let Some(run) = self.conn_flow.runs.pop_front() {
            self.conn_flow.done.push_back(run.report);
        }
        self.conn_flow.skipped.clear();
    }

    /// A record failed (the card refused it, the agenda did not follow): the batch is given up and its job dropped.
    pub(super) fn conn_abort(&mut self) {
        self.conn_give_up();
        self.edit_drop_remote();
    }
}

/// A new event the batch would make that lies outside the read's window (the other side's query is the window; CalDAV's is
/// blind, and a provider may slip one in): passed by, counted in `Applied::outside`. A linked event stays.
fn outside(order: &ConnApply, act: &Act) -> bool {
    let (Some(window), Act::Write(write)) = (&order.window, act) else {
        return false;
    };
    if order.slot != Slot::Cal || write.did != Some(Did::Created) {
        return false;
    }
    let Op::EventSet { event } = &write.op else {
        return false;
    };
    Span::of_row(event).is_some_and(|span| !window.holds(span))
}

/// The older task takes the link and project of the one the read made for a task that moved to another list. A line in
/// the undo list says what it was before.
fn merge_write(
    agenda: &crate::agenda::model::Agenda,
    keep: TaskId,
    created: TaskId,
) -> Option<Write> {
    let (old, new) = (agenda.task(keep)?, agenda.task(created)?);
    let before = TaskRow::of(agenda, old);
    let mut row = before.clone();
    let made = TaskRow::of(agenda, new);
    (row.link, row.body.project_id) = (made.link, made.body.project_id);
    let at = old.changed;
    let title = row.body.title.clone();
    let name = format!("t{}", keep.get());
    Some(Write {
        op: Op::TaskSet { task: row },
        at,
        did: Some(Did::Changed),
        draft: Some(Draft::connector(
            Item::Task(keep.get()),
            What::Changed,
            &title,
            at,
            Some(Prior::Task(before)),
        )),
        names: vec![name.clone()],
        name,
    })
}
