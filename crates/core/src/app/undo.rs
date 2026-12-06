// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The undo of command changes in the App.
//!
//! The App keeps the [`Head`]s of `NOTA/OUT/UNDO.JSL` (at most `K_OUT_UNDO`, no row), loaded with
//! the outbox at a list load. When a command's record is on the card (`Appended`) its line goes to the
//! store (`UndoStore::Add`) **after** the journal line, before `STATE.cmd` moves: a power cut
//! between the record and the line leaves a change that cannot be undone from the page and never a
//! line for a change that is not on the card. The undo is a convenience; nothing waits for it.
//!
//! The page's Undo reads the line from the store (the row stays on the card), queues a page edit
//! built from it ([`crate::outlet::undo::edit`]) and, once that record is on the card, marks the line
//! undone. A cut between the two leaves a line that is not marked: a second Undo then finds the item
//! stamped by the first and asks `Undo anyway?`, which writes the same row again.
//!
//! Nothing here prints a title or a row: heads and lines print numbers only.
//!
//! `UndoBook` keeps the heads; `App::outlet_changes()`, `WebEvent::OutletUndo { ticket, n, anyway }`,
//! `Job::OutletUndo`, `OutletStore::Undo(UndoStore::{Add, Read, Mark})` and `OutletEvent::{Loaded.undo,
//! UndoRead}`.

use super::{App, Effect, OutletStore, StoreCmd, UndoStore};
use crate::outlet::undo::{Draft, Head, Line};
use crate::params::K_OUT_UNDO;
use crate::time::UnixSecs;
use crate::web::{Ticket, WebReply};

/// The undo the page asked for and the store has not answered yet.
#[derive(Debug, Clone, Copy)]
struct Asked {
    ticket: Ticket,
    n: u32,
    anyway: bool,
}

/// The heads of the undo file as the store last said and as this `app` added to them.
#[derive(Debug, Default)]
pub(super) struct UndoBook {
    /// Oldest first.
    heads: Vec<Head>,
    asked: Option<Asked>,
}

impl UndoBook {
    pub(super) fn load(&mut self, heads: Vec<Head>) {
        self.heads = heads;
        let keep = self.heads.len().saturating_sub(K_OUT_UNDO);
        self.heads.drain(..keep);
    }

    fn next(&self) -> u32 {
        self.heads
            .iter()
            .map(|head| head.n)
            .max()
            .map_or(1, |n| n + 1)
    }

    fn add(&mut self, head: Head) {
        self.heads.push(head);
        if self.heads.len() > K_OUT_UNDO {
            self.heads.remove(0);
        }
    }

    fn head_mut(&mut self, n: u32) -> Option<&mut Head> {
        self.heads.iter_mut().find(|head| head.n == n)
    }
}

impl App {
    /// The changes n8n made, newest first (the page's **Changes from n8n**).
    pub fn outlet_changes(&self) -> Vec<Head> {
        self.outlet_flow.undo.heads.iter().rev().cloned().collect()
    }

    /// A command's record is on the card: its line (`cmd` is the command's id) goes to the file.
    pub(super) fn undo_added(&mut self, draft: Draft, cmd: &str, fx: &mut Vec<Effect>) {
        self.undo_line(|n, at| draft.line(n, at, cmd.to_owned()), fx);
    }

    /// A connector's record is on the card: its line (no command id; `lost` for the other side's version that lost)
    /// goes to the same file.
    pub(super) fn undo_added_connector(&mut self, draft: Draft, lost: bool, fx: &mut Vec<Effect>) {
        self.undo_line(|n, at| draft.connector_line(n, at, lost), fx);
    }

    fn undo_line(&mut self, make: impl FnOnce(u32, UnixSecs) -> Line, fx: &mut Vec<Effect>) {
        let at = self.tx_clock(self.last_now).utc.unwrap_or(UnixSecs::new(0));
        let n = self.outlet_flow.undo.next();
        let line = make(n, at);
        if line.encode().is_err() {
            return;
        }
        self.outlet_flow.undo.add(line.head());
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Undo(
            UndoStore::Add(Box::new(line)),
        ))));
    }

    /// The page's **Undo** of change `n`: the line is read from the card first. `Failed` while
    /// another undo is being read or queued; `AlreadyGone` for a change that is not listed or
    /// was undone already.
    pub(super) fn outlet_undo_asked(
        &mut self,
        ticket: Ticket,
        n: u32,
        anyway: bool,
        fx: &mut Vec<Effect>,
    ) {
        let book = &self.outlet_flow.undo;
        let reply = match book.heads.iter().find(|head| head.n == n) {
            None => Some(WebReply::AlreadyGone),
            Some(head) if head.undone => Some(WebReply::AlreadyGone),
            Some(_) if book.asked.is_some() || self.edit_undoing(n) => Some(WebReply::Failed),
            Some(_) => None,
        };
        if let Some(reply) = reply {
            fx.push(Effect::WebReply(ticket, reply));
            return;
        }
        self.outlet_flow.undo.asked = Some(Asked { ticket, n, anyway });
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Undo(
            UndoStore::Read(n),
        ))));
    }

    /// The card's answer to the read: a page edit is queued from the line, or the page is told the
    /// card does not have it (and the head goes).
    pub(super) fn undo_read(&mut self, n: u32, line: Option<Box<Line>>, fx: &mut Vec<Effect>) {
        let Some(asked) = self.outlet_flow.undo.asked.take_if(|asked| asked.n == n) else {
            return;
        };
        match line {
            Some(line) if !line.undone => self.queue_outlet_undo(asked.ticket, line, asked.anyway),
            Some(_) => {
                if let Some(head) = self.outlet_flow.undo.head_mut(n) {
                    head.undone = true;
                }
                fx.push(Effect::WebReply(asked.ticket, WebReply::AlreadyGone));
            }
            None => {
                self.outlet_flow.undo.heads.retain(|head| head.n != n);
                fx.push(Effect::WebReply(asked.ticket, WebReply::Failed));
            }
        }
    }

    /// The undo's record is on the card: the line is marked undone.
    pub(super) fn undo_done(&mut self, n: u32, fx: &mut Vec<Effect>) {
        if let Some(head) = self.outlet_flow.undo.head_mut(n) {
            head.undone = true;
        }
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Undo(
            UndoStore::Mark(n),
        ))));
    }
}
