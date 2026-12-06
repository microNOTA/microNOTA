// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo list: loading, metadata, the card, and the presses on the Memos screen.

use super::{App, Effect, Screen, StoreCmd, StoreEvent, Timer};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::list::Select;
use crate::params::K_CARD_POLL;
use crate::ports::TimeSyncError;
use crate::stats::SyncKind;
use crate::time::{ClockState, Millis};
use crate::view::MemosKind;

impl App {
    /// Asks the store for the list; presses wait until it arrived.
    pub(super) fn load_list(&mut self, _now: Millis, select: Select, fx: &mut Vec<Effect>) {
        self.pending_list = true;
        self.load_select = select;
        fx.push(Effect::Store(StoreCmd::LoadList { select }));
    }

    pub(super) fn on_store(&mut self, now: Millis, event: StoreEvent, fx: &mut Vec<Effect>) {
        if let StoreEvent::Deleted(id) = &event {
            self.outlet_deleted(*id, fx);
        }
        match event {
            StoreEvent::ListLoaded { ids } => {
                self.pending_list = false;
                self.card_ok = true;
                self.trouble_forget();
                self.drive_mount_seen();
                self.list.load(ids, self.load_select);
                self.hide_answers_quietly();
                self.list_ready(now, fx);
                self.trial_card(true, fx);
                self.tx_after_list(now, fx);
                self.want_agenda_after_frame();
                self.drive_list_loaded(now, fx);
            }
            StoreEvent::NoCard => {
                if !self.drive_mount_failed() {
                    self.trouble_forget();
                }
                self.no_card(now, fx);
            }
            StoreEvent::CardRefused(case) => self.card_refused(now, case, fx),
            StoreEvent::TxStates(_)
            | StoreEvent::TranscriptWritten(_)
            | StoreEvent::TxWriteFailed(_)
            | StoreEvent::Preview(..) => self.on_tx_store(now, &event, fx),
            StoreEvent::AgendaLoaded { .. }
            | StoreEvent::Appended { .. }
            | StoreEvent::Compacted
            | StoreEvent::AgendaFailed(_)
            | StoreEvent::OrgCard(_)
            | StoreEvent::OrgStates(_)
            | StoreEvent::Index(_) => self.on_agenda_store(now, event, fx),
            StoreEvent::Outlet(outlet) => self.on_outlet_store(now, outlet, fx),
            StoreEvent::Conn(conn) => self.on_conn_store(now, conn, fx),
            StoreEvent::Card(event) => self.on_card_store(now, event, fx),
            StoreEvent::MemoRead {
                id,
                recorded_at,
                transcript,
                audio,
            } => self.org_memo_read(now, id, recorded_at, transcript, audio, fx),
            StoreEvent::MetaLoaded { found, unusable } => {
                let was_waiting = self.awaiting_meta;
                self.fetching = false;
                for meta in found {
                    self.list.insert_meta(meta);
                }
                let removed = !unusable.is_empty();
                for id in unusable {
                    self.list.remove(id);
                }
                self.settle_fetch(fx);
                if (was_waiting && self.screen == Screen::Memos) || (removed && self.shows_list()) {
                    self.render_if_ready(now, fx);
                }
            }
            StoreEvent::CardLost => {
                self.card_ok = false;
                self.trouble_forget();
                self.agenda_reset();
                self.org_card_lost(now, fx);
                if self.shows_list() {
                    fx.push(Effect::Render);
                }
            }
            StoreEvent::CardAppeared
                if !self.card_ok && matches!(self.screen, Screen::Home | Screen::Memos) =>
            {
                self.load_list(now, Select::Keep, fx);
            }
            StoreEvent::Transcript(..) => self.on_transcript_read(now, &event, fx),
            StoreEvent::Stats(stats) => self.on_stats_read(now, &stats, fx),
            StoreEvent::Last(card) => self.last_loaded(card),
            ref other if self.page_delete_done(now, other, fx) => {}
            ref other => {
                self.on_capture_store(now, other, fx);
                self.on_playback_store(now, other, fx);
                self.on_delete_store(now, other, fx);
            }
        }
    }

    /// The card is missing or not mounted: nothing of it is read, Home counts it as missing.
    pub(super) fn no_card(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.pending_list = false;
        self.card_ok = false;
        self.agenda_reset();
        self.org_card_lost(now, fx);
        self.list.load([], Select::First);
        self.list_ready(now, fx);
        self.trial_card(false, fx);
        self.tx_wake_pending = false;
        self.tx_recording_pending = false;
    }

    /// The screens that show something of the list: the memo count or the rows.
    pub(super) fn shows_list(&self) -> bool {
        matches!(self.screen, Screen::Home | Screen::Menu | Screen::Memos)
    }

    /// The card poll (`K_CARD_POLL`, only on Home and Memos): a present card is
    /// probed, a missing one is mounted again. The next poll is armed either way.
    pub(super) fn poll_card(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.timers
            .set(Timer::CardPoll, now.saturating_add(K_CARD_POLL));
        if self.pending_list || self.card_working() {
            return;
        }
        fx.push(Effect::Store(if self.card_ok {
            StoreCmd::Probe
        } else {
            StoreCmd::Mount
        }));
    }

    /// The time sync ended (or the safety net fired). A failure stores its time for the cool-down
    /// gate, except when only the clock chip write failed (the next boot tries
    /// again) and when there was nothing to try. Home follows either way.
    pub(super) fn on_time_sync(
        &mut self,
        now: Millis,
        result: Result<(), TimeSyncError>,
        fx: &mut Vec<Effect>,
    ) {
        if !self.sync_pending {
            return;
        }
        self.sync_pending = false;
        self.timers.remove(Timer::TimeSync);
        let mut synced = false;
        match result {
            Ok(()) => {
                self.clock = ClockState::Set;
                self.clock_synced = true;
                synced = true;
            }
            Err(TimeSyncError::Rtc | TimeSyncError::NoCredentials) => {}
            Err(_) => fx.push(Effect::RecordSyncFailure),
        }
        self.load_list(now, Select::First, fx);
        if synced {
            // after the load, which mounts the card the stamp is written to
            self.sync_stamped(now, SyncKind::Clock, fx);
        }
    }

    /// The list data changed: fetch what the visible rows need, leave the boot screens, draw
    /// once the screen can be shown.
    pub(super) fn list_ready(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.settle_fetch(fx);
        if self.screen == Screen::Boot && self.reminder_holds() {
            // the first frame of an alarm wake is the alert, or none
            return;
        }
        if matches!(self.screen, Screen::Boot | Screen::TimeSync) && !self.waits_for_setup() {
            self.path.clear();
            self.enter(now, Screen::Home, fx);
        }
        if self.shows_list() {
            self.render_if_ready(now, fx);
        }
    }

    /// Requests the metadata that is missing; the list is not drawn while a visible row lacks it
    /// (window fetch before render).
    pub(super) fn settle_fetch(&mut self, fx: &mut Vec<Effect>) {
        let missing = self.list.missing_meta();
        let window = self.list.window().rows;
        self.awaiting_meta = missing.iter().any(|id| window.contains(id));
        if !missing.is_empty() && !self.fetching {
            self.fetching = true;
            fx.push(Effect::Store(StoreCmd::Fetch(missing)));
        }
    }

    pub(super) fn list_kind(&self) -> MemosKind {
        if !self.card_ok {
            MemosKind::NoCard
        } else if self.list.is_empty() {
            MemosKind::Empty
        } else {
            MemosKind::Normal
        }
    }

    /// The presses on the Memos screen: A short = row up, B short = row down,
    /// B long = open the memo (delete is the detail's `DELETE` item).
    pub(super) fn memos_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.move_row(false, fx),
            (Target::B, GestureKind::Short) => self.move_row(true, fx),
            (Target::B, GestureKind::Long) if self.list_kind() == MemosKind::Normal => {
                self.open_memo(now, fx);
            }
            _ => {}
        }
    }

    /// Moves the selection one row down (`forward`) or up, wrapping; nothing changes on an empty
    /// or one-row list, so nothing is drawn.
    fn move_row(&mut self, forward: bool, fx: &mut Vec<Effect>) {
        if self.list_kind() != MemosKind::Normal {
            return;
        }
        let moved = if forward {
            self.list.select_next()
        } else {
            self.list.select_previous()
        };
        if moved {
            self.settle_fetch(fx);
            if !self.busy() {
                fx.push(Effect::Render);
            }
        }
    }
}
