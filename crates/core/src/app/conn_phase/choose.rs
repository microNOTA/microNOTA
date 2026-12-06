// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The choose step of a row that signed in with OAuth:
//! the page's `SetupAsk` of a Microsoft or Google row, answered from what the `List` job brought instead of from a server look.
//!
//! * **Change** asks for the account's calendars or lists (the `List` job of the next session); **Cancel** forgets the offer.
//! * **The offer** is the page's [`SetupView`]: *Working* while the session has not answered, *Failed* when it ended without the
//!   lists, else the names with what is chosen now. A row with no calendar (Calendar) or no list (Tasks) chosen is the page's
//!   *new connection*: the first-sync question comes with the choice and the row does not sync before it.
//! * **The pick** stores the choice in the row's state the way a CalDAV row's change does (a calendar or default list that
//!   changed drops the links, every item stays) and the first-sync answer of a row that has not read yet.

use super::setup::chosen_of;
use super::App;
use crate::app::Effect;
use crate::connect::caldav::Cause;
use crate::connect::{Chosen, Pick, RemoteList, SetupAsk, SetupStage, SetupView, Slot};
use crate::time::Millis;

impl App {
    /// The step of the choose route for a connected OAuth row; whether it was taken.
    pub(super) fn conn_choose_asked(
        &mut self,
        now: Millis,
        slot: Slot,
        ask: SetupAsk,
        fx: &mut Vec<Effect>,
    ) -> bool {
        match ask {
            SetupAsk::Change => self.conn_list_begin(slot),
            SetupAsk::Cancel => {
                let jobs = &mut self.conns.jobs;
                if jobs.list == Some(slot) {
                    return false;
                }
                jobs.offered = jobs.offered.take().filter(|offered| offered.slot != slot);
                jobs.failed = jobs.failed.take().filter(|failed| *failed != slot);
                true
            }
            SetupAsk::Pick(pick) => self.conn_pick(now, slot, &pick, fx),
            SetupAsk::Probe { .. } | SetupAsk::Confirm => false,
        }
    }

    fn conn_pick(&mut self, now: Millis, slot: Slot, pick: &Pick, fx: &mut Vec<Effect>) -> bool {
        if self.conn_page_busy() {
            return false;
        }
        let Some(offered) = self
            .conns
            .jobs
            .offered
            .as_ref()
            .filter(|offered| offered.slot == slot)
        else {
            return false;
        };
        let lists = &offered.lists;
        let own = |n: usize| {
            lists.get(n).map(|list| Chosen {
                id: list.id.clone(),
                name: list.name.clone(),
            })
        };
        let Some(chosen) = chosen_of(slot, &own, pick) else {
            return false;
        };
        let first_choice = self.conn_choosing(slot);
        let Some(state) = self.conn_state_mut(slot) else {
            return false;
        };
        if first_choice && state.is_first_read() {
            state.first = pick.sync.or(state.first);
        }
        let done = self.setup_changed(now, slot, &chosen, fx);
        if done {
            self.conns.jobs.offered = None;
        }
        done
    }

    /// What the page shows of the choose step of an OAuth row: the lists asked for, the offer, or why there is none.
    pub(super) fn conn_choose_view(&self) -> Option<SetupView> {
        let jobs = &self.conns.jobs;
        let slot = jobs
            .list
            .or(jobs.offered.as_ref().map(|offered| offered.slot))
            .or(jobs.failed)?;
        let settings = self.connection(slot)?;
        let offered = jobs.offered.as_ref().filter(|offered| offered.slot == slot);
        let (stage, change) = match (jobs.list == Some(slot), offered) {
            (true, _) => (SetupStage::Working, true),
            (false, Some(offered)) => (
                SetupStage::Offered(
                    self.conn_offer(
                        slot,
                        offered
                            .lists
                            .iter()
                            .map(|list: &RemoteList| (list.id.as_str(), list.name.as_str())),
                    ),
                ),
                !self.conn_choosing(slot),
            ),
            (false, None) => (SetupStage::Failed(Cause::Unreachable), true),
        };
        Some(SetupView {
            slot,
            address: String::new(),
            user: settings.label.clone(),
            change,
            stage,
        })
    }
}
