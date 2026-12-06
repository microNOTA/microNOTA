// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The bookkeeping of deletes outside one item's plan: [`confirmed`] turns the
//! deletes a push got an answer to into the `link.gone` that takes their tombstones away, and [`missing`] the linked items
//! a full listing no longer holds into the deletions a read concludes from it. Pure; the App sends the record and plans the
//! items like any others.

use super::RemoteItem;
use crate::agenda::journal::{ConfirmRow, Op};
use crate::agenda::model::{Agenda, TaskId};
use crate::connect::conv::{Pushed, RemoteRef};
use crate::connect::{Epoch, Slot};
use crate::pause;

/// Items looked at between two [`pause::point`]s.
const PAUSE_EVERY: usize = 200;

/// Disconnect's record for one row: every link of the connection goes, with its tombstones and
/// pending creates; every item stays as it is and nothing is deleted on the other side. The `other` reminders of the dropped
/// links stay on their items and stop ringing (an unlinked item has no connection with a switch). A voice-deleted
/// item that is brought back later comes back unlinked (`change::put_back`).
pub fn disconnect(slot: Slot, epoch: Epoch) -> Op {
    Op::LinkDrop {
        c: slot.number(),
        e: epoch,
        list: None,
    }
}

/// The `link.gone` of the deletes among `pushed` that the other side confirmed (a `404` or `410` counts, the class table
/// says so: what is not there is what was asked); `None` when there are none. A create or an update confirmed has a link
/// in its answer, a delete has none. A delete of one occurrence confirms that occurrence's tombstone only (`Pushed::occ`).
pub fn confirmed(slot: Slot, pushed: &[Pushed]) -> Option<Op> {
    let deletes = pushed.iter().filter(|p| p.remote.is_none());
    let (mut ids, mut occ) = (Vec::new(), Vec::new());
    for p in deletes {
        match p.occ.as_deref().filter(|o| !o.is_empty()) {
            Some(o) => occ.push(ConfirmRow {
                id: p.key.clone(),
                o: o.to_owned(),
            }),
            None => ids.push(p.key.clone()),
        }
    }
    (!ids.is_empty() || !occ.is_empty()).then_some(Op::LinkGone {
        c: slot.number(),
        ids,
        occ,
        renew: Vec::new(),
    })
}

/// The tasks that share a link with an older one: the second record of a task that moved to another list did not reach the
/// card (a cut between the older task taking the new one's link and the new one being removed), so the new one goes now,
/// whatever the other side says. One walk, in the order of the agenda; the oldest of a link is kept.
pub fn duplicates(agenda: &Agenda, slot: Slot, epoch: Epoch) -> Vec<TaskId> {
    let mut linked: Vec<(&str, &str, TaskId)> = Vec::new();
    for (n, task) in agenda.tasks().enumerate() {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        if let Some(link) = task.link.filter(|l| l.slot == slot && l.epoch == epoch) {
            linked.push((agenda.text(link.id), agenda.text(link.occ), task.id));
        }
    }
    crate::sorted::by_key(&mut linked, |&(id, occ, task)| (id, occ, task.get()));
    linked
        .windows(2)
        .filter(|pair| (pair[0].0, pair[0].1) == (pair[1].0, pair[1].1))
        .map(|pair| pair[1].2)
        .collect()
}

/// The linked items of `slot` and `epoch` (of one list for the Tasks row, `list` naming it by the project's link) that a
/// listing of everything the other side holds no longer has: `listed(id, href, occ)` says whether an item is in it. They
/// come as deletions, to be planned like any other, so an item the device changed since is a conflict and the device's
/// version wins an unknown time.
///
/// **Only a listing that is known to be whole concludes anything** (`ReadDone.full`, and the card kept the listing:
/// `Kept { full: false }`): a short or failed listing calls this with nothing.
pub fn missing(
    agenda: &Agenda,
    slot: Slot,
    epoch: Epoch,
    list: Option<&str>,
    listed: &dyn Fn(&str, &str, &str) -> bool,
) -> Vec<RemoteItem> {
    let mut out = Vec::new();
    let mut visit = |n: usize, link: Option<crate::connect::Link>, project: Option<_>| {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        let Some(link) = link.filter(|l| l.slot == slot && l.epoch == epoch) else {
            return;
        };
        let in_list = list.is_none_or(|list| {
            project
                .and_then(|p| agenda.project(p)?.link)
                .is_some_and(|l| agenda.text(l.id) == list)
        });
        let (id, href, occ) = (
            agenda.text(link.id),
            agenda.text(link.href),
            agenda.text(link.occ),
        );
        if in_list && !listed(id, href, occ) {
            out.push(RemoteItem::gone(RemoteRef {
                id: id.to_owned(),
                version: agenda.text(link.version).to_owned(),
                href: (!href.is_empty()).then(|| href.to_owned()),
                occ: (!occ.is_empty()).then(|| occ.to_owned()),
            }));
        }
    };
    match slot {
        Slot::Task => agenda
            .tasks()
            .enumerate()
            .for_each(|(n, t)| visit(n, t.link, Some(t.body.project))),
        Slot::Cal => agenda
            .events()
            .enumerate()
            .for_each(|(n, e)| visit(n, e.link, None)),
    }
    out
}
