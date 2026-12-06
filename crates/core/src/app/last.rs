// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The status view's last times and failures across deep sleep.
//!
//! The values live where they are set (`Sync::last_done`, `Sync::last_failure`,
//! `OrgFlow::last_failure`); this is the card side: `StoreEvent::Last` (sent with every list
//! load) fills what this boot has not set, and a session's end and web mode's end write
//! `StatsStore::Last` when RAM says more than the card was known to hold. One small write per
//! session, none per memo.

use super::{App, Effect, StatsStore, StoreCmd};
use crate::stats::LastStatus;

impl App {
    fn last_now(&self) -> LastStatus {
        LastStatus {
            tx_done: self.tx.last_done(),
            tx_failure: self.tx.last_failure(),
            org_failure: self.org_flow.last_failure,
        }
    }

    /// The card's `last`: this boot's own values win.
    pub(super) fn last_loaded(&mut self, card: LastStatus) {
        self.tx.restore_last(card.tx_done, card.tx_failure);
        self.org_flow.last_failure = self.org_flow.last_failure.or(card.org_failure);
        self.last_saved = card;
    }

    /// Writes the status when it is not what the card holds (a session or web mode ended).
    pub(super) fn last_persist(&mut self, fx: &mut Vec<Effect>) {
        let now = self.last_now();
        if now != self.last_saved && !now.is_empty() {
            self.last_saved = now;
            fx.push(Effect::Store(StoreCmd::Stats(StatsStore::Last(now))));
        }
    }
}
