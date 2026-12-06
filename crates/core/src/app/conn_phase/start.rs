// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! When a connector session starts. The session machine (`Sync::trigger`) already applies the transcription session's
//! conditions (battery, saver, network, cool-down, the hotspot); this file decides *which* connector work is a reason to
//! ask it, and keeps the one timer web mode has:
//!
//! * **A button wake with a stale read** ([`App::conn_wake_check`]): once the boot's first list is here and the
//!   rows' states and the agenda are loaded, a `Wake` trigger carries `read_due` for each ready row whose last read
//!   (the RTC memory's value, [`App::set_conn_read`], `Effect::ConnRead`) is at least `P_CONN_STALE` old; no value
//!   (a power-up) is stale. Only a chord wake counts as a button wake; an alarm wake, a recording wake (its session
//!   comes after the memo) and the wakes the wake gate sends straight back to sleep (the app never starts) trigger no
//!   read. Changes waiting start a session at the other wakes too, never at an alarm wake. The transcription session's
//!   own wake trigger carries the connectors quiet (`ConnWork::quiet`), so it never starts one for them.
//! * **Web mode** (home network): the start reads every ready row (`tx_web_home`); a change on the device arms
//!   `P_CONN_WEB_DELAY` for its row (the outlet's [`WebDelay`], re-armed up to twice), at whose end a `WebMode` session
//!   pushes and reads; **Sync now** reads both. Nothing reads on a timer: the delay exists only for a group of
//!   changes, and there is no timed wake or polling.

use super::{ix, App};
use crate::app::{Effect, Wake};
use crate::connect::Slot;
use crate::outlet::webdelay::WebDelay;
use crate::params::{P_CONN_STALE, P_CONN_WEB_DELAY};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::session::{Conditions, TriggerKind};
use crate::web::{Ticket, WebReply, WebState};

/// What the start rules keep between events.
#[derive(Debug, Default)]
pub(super) struct Start {
    /// When each row was last read without a failure, as the RTC memory holds it (zero after a power-up: `None`).
    rtc: [Option<UnixSecs>; 2],
    /// The boot's connector wake trigger is still to come: `Some(true)` after a chord wake (a stale read counts),
    /// `Some(false)` after a wake that only counts changes waiting, `None` after an alarm or recording wake and once it
    /// ran.
    wake: Option<bool>,
    /// Web mode's delay per row.
    delays: [WebDelay; 2],
    /// **Sync now** was asked while a session ran: one follows when it has ended.
    sync_owed: bool,
    /// A developer build's shorter stale time ([`App::set_conn_stale`]); `None`: `P_CONN_STALE`.
    stale: Option<Millis>,
}

impl Start {
    pub(super) fn at_boot(wake: Wake) -> Start {
        let wake = match wake {
            Wake::Chord => Some(true),
            Wake::PowerOn | Wake::Reset | Wake::Hello => Some(false),
            Wake::Record | Wake::Alarm => None,
        };
        Start {
            wake,
            ..Start::default()
        }
    }
}

impl App {
    /// The RTC memory's last-read times at boot (call before `start`, with the executor's `rtc_mem` values).
    pub fn set_conn_read(&mut self, read: [Option<UnixSecs>; 2]) {
        self.conns.start.rtc = read;
    }

    /// A developer build's shorter `P_CONN_STALE` (the firmware hands it over only in a `fake-service` build); a time at or
    /// over the parameter is ignored, so no build can lengthen the interval.
    pub fn set_conn_stale(&mut self, stale: Millis) {
        self.conns.start.stale = (stale < P_CONN_STALE).then_some(stale);
    }

    /// A row's last-read time as the stale rule holds it.
    pub fn conn_read_stamp(&self, slot: Slot) -> Option<UnixSecs> {
        self.conns.start.rtc[ix(slot)]
    }

    /// A read ended without a failure (a read that failed does not count): the RTC memory follows the card's state.
    pub(super) fn conn_read_stamped(&mut self, slot: Slot, at: UnixSecs, fx: &mut Vec<Effect>) {
        self.conns.start.rtc[ix(slot)] = Some(at);
        fx.push(Effect::ConnRead(slot, Some(at)));
    }

    /// A row is another connection or gone: its last read means nothing now, the next button wake reads.
    pub(super) fn conn_read_forgotten(&mut self, slot: Slot, fx: &mut Vec<Effect>) {
        if self.conns.start.rtc[ix(slot)].take().is_some() {
            fx.push(Effect::ConnRead(slot, None));
        }
        self.conns.start.delays[ix(slot)].clear();
    }

    fn conn_stale_after(&self) -> Millis {
        self.conns.start.stale.unwrap_or(P_CONN_STALE)
    }

    /// The last read is `P_CONN_STALE` old or older, or there is none, or the clock went back behind it.
    fn conn_stale(&self, slot: Slot, utc: UnixSecs) -> bool {
        self.conns.start.rtc[ix(slot)].is_none_or(|at| {
            u64::try_from(utc.get().saturating_sub(at.get())).map_or(true, |age| {
                age.saturating_mul(1000) >= self.conn_stale_after().get()
            })
        })
    }

    // --- the wake ------------------------------------------------------------------------------------------------

    /// Runs at the end of every event: the boot's connector trigger, once what it needs is loaded (the first list, each
    /// row's state, the agenda for the count of changes waiting). A card that is gone drops it.
    pub(super) fn conn_wake_check(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(stale_counts) = self.conns.start.wake else {
            return;
        };
        if self.tx_wake_pending {
            return;
        }
        if !self.card_ok {
            self.conns.start.wake = None;
            return;
        }
        let rows_known = self
            .conns
            .rows
            .iter()
            .flatten()
            .all(|row| row.state.is_some() || row.failed);
        if !rows_known || (self.agenda().is_none() && self.agenda_failure().is_none()) {
            return;
        }
        self.conns.start.wake = None;
        let mut work = self.conn_work();
        if let Some(utc) = self.tx_clock(now).utc.filter(|_| stale_counts) {
            for slot in Slot::ALL {
                let due = self.conn_stale(slot, utc);
                let one = &mut work.slots[ix(slot)];
                one.read_due = one.ready && due;
            }
        }
        if work.starts() {
            self.tx_trigger_with(now, TriggerKind::Wake, |c| c.conn = work, fx);
        }
    }

    // --- web mode ------------------------------------------------------------------------------------------------

    /// A change on the device made a row's count of changes waiting grow while web mode runs on the home network: its
    /// delay is armed, or armed again for more changes of the same action.
    pub(super) fn conn_web_changed(&mut self, now: Millis, before: [u32; 2]) {
        if self.web.state() != WebState::Home {
            return;
        }
        let work = self.conn_work();
        for slot in Slot::ALL {
            let one = work.slot(slot);
            if one.ready && one.waiting > before[ix(slot)] {
                self.conns.start.delays[ix(slot)].event_after(now, P_CONN_WEB_DELAY);
            }
        }
    }

    /// When the earliest delay ends. The only timer of the connectors: it exists while web mode runs on the home
    /// network and a group of changes waits, never otherwise (no timed wake or polling).
    pub fn conn_delay_deadline(&self) -> Option<Millis> {
        self.conns
            .start
            .delays
            .iter()
            .filter_map(WebDelay::deadline)
            .min()
            .filter(|_| self.web.state() == WebState::Home)
    }

    /// Runs at the end of every event: a delay that ended, or a **Sync now** that waited for the running session, makes a
    /// `WebMode` session start (the outlet's pattern). It waits while a capture runs and while a session
    /// runs; the delay is settled when the session starts, so a session that failed is not asked for again by itself.
    pub(super) fn conn_web_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let home = self.web.state() == WebState::Home;
        self.conn_job_settle(now, home, fx);
        if !home {
            self.setup_left_home();
            self.conns.start.delays = Default::default();
            self.conns.start.sync_owed = false;
            return;
        }
        let work = self.conn_work();
        let mut owed = false;
        for slot in Slot::ALL {
            let one = work.slot(slot);
            let delay = &mut self.conns.start.delays[ix(slot)];
            delay.ended(now);
            if delay.is_owed() && !(one.ready && one.waiting > 0) {
                delay.settled();
            }
            owed |= delay.is_owed();
        }
        let sync = self.conns.start.sync_owed;
        if !(owed || sync) || work.capture || self.tx.is_running() {
            return;
        }
        for delay in &mut self.conns.start.delays {
            delay.settled();
        }
        self.conns.start.sync_owed = false;
        let adjust = |c: &mut Conditions| {
            if sync {
                c.conn = c.conn.reading();
            }
        };
        self.tx_trigger_with(now, TriggerKind::WebMode, adjust, fx);
    }

    /// The page's **Sync now** (page button): on the home network with a ready connection, a `WebMode`
    /// session reads both rows (one that runs now gets another after it, unless it has not reached the connectors yet).
    pub(in crate::app) fn conn_sync_now(
        &mut self,
        now: Millis,
        ticket: Ticket,
        fx: &mut Vec<Effect>,
    ) {
        let work = self.conn_work();
        let possible = self.web.state() == WebState::Home && work.slots.iter().any(|s| s.ready);
        if !possible {
            return fx.push(Effect::WebReply(ticket, WebReply::Failed));
        }
        let mut reply = WebReply::Saved;
        if self.tx.is_running() {
            self.conns.start.sync_owed = true;
        } else {
            let adjust = |c: &mut Conditions| c.conn = c.conn.reading();
            self.tx_trigger_with(now, TriggerKind::WebMode, adjust, fx);
            if self.tx.last_skip().is_some() {
                reply = WebReply::Failed;
            }
        }
        fx.push(Effect::WebReply(ticket, reply));
    }
}
