// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Requests of the page: a delete from the page, a settings change, the clock from
//! the browser, and the clock sync of a home join; also the queue actions (`app/tx.rs`).
//!
//! The application is the only authority on the device's state: it refuses a delete of what the
//! device uses, answers a delete of what is gone, and applies a setting only after the executor
//! wrote it. Every request is answered once, with its ticket.

use super::{App, Effect, Screen, StoreEvent};
use crate::list::Select;
use crate::ports::{RtcError, SettingsError, TimeSyncError};
use crate::recording::RecordingId;
use crate::settings::{SettingsChange, ZoneName};
use crate::time::{ClockState, Millis, UnixSecs};
use crate::web::{HotspotReason, Ticket, WebEvent, WebReply, WebState};

/// Who asked the store for a delete; the store answers in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Deleter {
    /// The delete prompt on the device.
    Device,
    Page(Ticket, RecordingId),
    /// An answer recording that went with its question: nobody waits for it.
    Quiet,
}

impl App {
    pub(super) fn on_page(&mut self, now: Millis, event: WebEvent, fx: &mut Vec<Effect>) {
        self.conn_sign_expire(now);
        match event {
            WebEvent::DeleteRequested { ticket, id } => self.page_delete(now, ticket, id, None, fx),
            WebEvent::Settings {
                ticket,
                change: SettingsChange::SetOwnerKey(_) | SettingsChange::RemoveOwnerKey,
            } if self.chip_locked() => fx.push(Effect::WebReply(ticket, WebReply::Failed)),
            WebEvent::Settings { ticket, change } => {
                self.pending_settings
                    .push_back((Some(ticket), change.clone()));
                fx.push(Effect::PersistSettings(change));
            }
            WebEvent::SetClock { ticket, utc } => self.page_set_clock(ticket, utc, fx),
            WebEvent::ProcessAgain { ticket, id } => self.page_again(now, ticket, id, fx),
            WebEvent::Vocab { ticket, edit } => self.vocab_asked(ticket, &edit, fx),
            WebEvent::TranscribeAll { ticket, count } => {
                self.page_transcribe_all(now, ticket, count, fx);
            }
            WebEvent::Retry { ticket } => {
                let change = SettingsChange::TxProblem(None);
                self.pending_settings
                    .push_back((Some(ticket), change.clone()));
                fx.push(Effect::PersistSettings(change));
            }
            WebEvent::CheckKey { ticket } => self.page_check_key(ticket, fx),
            WebEvent::OutletClear { ticket } => self.outlet_cleared(ticket, fx),
            WebEvent::OutletTest { ticket } => self.outlet_test_asked(now, ticket, fx),
            WebEvent::ConnSyncNow { ticket } => self.conn_sync_now(now, ticket, fx),
            WebEvent::Conn { ticket, slot, ask } => {
                self.conn_page_asked(ticket, slot, ask, fx);
            }
            WebEvent::ConnSetup {
                ticket,
                slot,
                ask,
                epoch,
            } => self.conn_setup_asked(now, ticket, slot, *ask, epoch, fx),
            WebEvent::ConnConnect {
                ticket,
                connect,
                host,
                own,
                seeds,
            } => self.conn_connect_asked(now, ticket, connect, host.as_deref(), &own, &seeds, fx),
            WebEvent::ConnFinish {
                ticket,
                state,
                back,
            } => self.conn_finish_asked(now, ticket, state.expose(), back, fx),
            WebEvent::Card { ticket, ask } => self.page_card(now, ticket, ask, fx),
            WebEvent::UpdateCheck { ticket } => self.page_update_check(now, ticket, fx),
            WebEvent::UpdateStart { ticket, pick } => {
                self.page_update_start(now, ticket, pick, fx);
            }
            WebEvent::UpdateChannel { ticket, channel } => {
                self.page_update_channel(now, ticket, channel, fx);
            }
            WebEvent::OutletExisting {
                ticket,
                lines,
                audio,
            } => self.outlet_existing_asked(now, ticket, lines, audio, fx),
            WebEvent::OutletUndo { ticket, n, anyway } => {
                self.outlet_undo_asked(ticket, n, anyway, fx)
            }
            WebEvent::Import {
                ticket,
                plan,
                settings,
            } => self.import_asked(ticket, plan, settings, fx),
            WebEvent::Reset { ticket, scope } => self.page_reset(now, ticket, scope, fx),
            WebEvent::Activity(activity) => {
                self.web_step(now, fx, |web| web.activity(now, activity));
            }
            other => self.on_edit_page(now, other, fx),
        }
    }

    /// What the device uses is refused, what is gone is answered as
    /// such, anything else is deleted like on the device.
    pub(super) fn page_delete(
        &mut self,
        now: Millis,
        ticket: Ticket,
        id: RecordingId,
        keep: Option<bool>,
        fx: &mut Vec<Effect>,
    ) {
        let reply = if self.in_use(id) {
            Some(WebReply::InUse)
        } else if self.answer_recordings().contains(&id) {
            // an answer recording is no memo: it goes with its question
            Some(WebReply::AlreadyGone)
        } else if !self.list.contains(id) || self.deleting_from_page(id) || self.edit_deleting(id) {
            if self.shows_list() {
                self.load_list(now, Select::Keep, fx);
            }
            Some(WebReply::AlreadyGone)
        } else {
            None
        };
        match reply {
            Some(reply) => fx.push(Effect::WebReply(ticket, reply)),
            None => self.delete_files(id, Deleter::Page(ticket, id), keep, fx),
        }
    }

    /// The device opens, shows, plays, pauses or prompts to delete this recording, or records it.
    fn in_use(&self, id: RecordingId) -> bool {
        let opening = self.screen == Screen::PlayStarting && self.list.selected_id() == Some(id);
        let showing = self.play.as_ref().is_some_and(|p| p.id == id);
        let recording = self.rec.as_ref().is_some_and(|r| r.id == id);
        let asked = self.dialog_subject == Some(id);
        let deleting = self.deleting.is_some_and(|(deleting, _)| deleting == id);
        opening || showing || recording || asked || deleting
    }

    fn deleting_from_page(&self, id: RecordingId) -> bool {
        self.store_deletes
            .iter()
            .any(|d| matches!(d, Deleter::Page(_, x) if *x == id))
    }

    /// A delete answer of the store that belongs to the page: answered here (`true`). The
    /// device's own delete answers are left to the delete flow.
    pub(super) fn page_delete_done(
        &mut self,
        now: Millis,
        event: &StoreEvent,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if !matches!(event, StoreEvent::Deleted(_) | StoreEvent::DeleteFailed) {
            return false;
        }
        let (ticket, id) = match self.store_deletes.pop_front() {
            Some(Deleter::Page(ticket, id)) => (ticket, id),
            Some(Deleter::Quiet) => {
                if let StoreEvent::Deleted(id) = event {
                    self.list.remove(*id);
                }
                return true;
            }
            _ => return false,
        };
        if *event == StoreEvent::DeleteFailed {
            fx.push(Effect::WebReply(ticket, WebReply::Failed));
            return true;
        }
        fx.push(Effect::WebReply(ticket, WebReply::Deleted));
        // a shown list is reloaded (the neighbor rule when the selection went); on any
        // other screen the list follows without a card access
        if self.shows_list() {
            let select = if self.list.selected_id() == Some(id) {
                Select::Neighbor(id)
            } else {
                Select::Keep
            };
            self.load_list(now, select, fx);
        } else {
            self.list.remove(id);
        }
        true
    }

    /// The executor wrote (or could not write) the oldest pending change. Only a written change
    /// is applied. A write of the Settings screen (no ticket) is already applied; it
    /// only becomes the stored value, and a failure leaves it unsaved for the next flush.
    pub(super) fn settings_written(
        &mut self,
        now: Millis,
        written: Result<(), SettingsError>,
        fx: &mut Vec<Effect>,
    ) {
        let Some((ticket, change)) = self.pending_settings.pop_front() else {
            return;
        };
        if ticket.is_none() && self.conn_sign_written(now, &change, written.is_ok(), fx) {
            return;
        }
        let Some(ticket) = ticket else {
            if written.is_ok() {
                self.note_stored(&change);
            }
            return;
        };
        if written.is_err() {
            if let SettingsChange::ConnectCalDav { slot, .. } = change {
                self.conn_caldav_unsaved(slot);
            }
            fx.push(Effect::WebReply(ticket, WebReply::Failed));
            return;
        }
        fx.push(Effect::WebReply(ticket, WebReply::Saved));
        self.first_run_stored(&change, fx);
        match change {
            // a running web mode keeps its network; in setup mode the join starts
            SettingsChange::SaveNetwork(input) => {
                let ssid = input.ssid().clone();
                if self.networks.save(input).is_ok() {
                    let saved = self.networks.get(&ssid).cloned();
                    if let Some(network) = saved {
                        let zone_saved = self.saved_zone.is_some();
                        if self.web.state() == WebState::Hotspot(HotspotReason::Setup) && zone_saved
                        {
                            self.setup_join = Some(ssid);
                        }
                        self.web_step(now, fx, |web| web.network_saved(&network, zone_saved));
                    }
                }
            }
            // the session goes on, the next start is setup mode
            SettingsChange::RemoveNetwork(ssid) => {
                self.networks.remove(&ssid);
            }
            SettingsChange::SetZone(zone) => self.zone_applied(now, zone, fx),
            SettingsChange::SetOwnerKey(key) => self.owner_key_stored(now, Some(key.digest()), fx),
            SettingsChange::RemoveOwnerKey => self.owner_key_stored(now, None, fx),
            SettingsChange::Connection { slot, settings } => {
                self.conn_row_stored(now, slot, settings.map(|settings| *settings), fx);
            }
            SettingsChange::ConnectCalDav { slot, settings, .. } => {
                self.conn_caldav_stored(now, slot, *settings, fx);
            }
            SettingsChange::ClientApp {
                kind,
                id,
                tenant,
                secret,
            } => self.client_app_stored(kind, &id, &tenant, secret.is_some()),
            // the page's device settings take effect at once, within `P_WEB_SYNC`; a
            // value of the Settings screen that was not stored yet gives way to it
            device => {
                self.note_stored(&device);
                self.apply_setting(now, &device, fx);
            }
        }
    }

    /// The zone is saved, by the page or by an import: everything that depends on it follows.
    pub(super) fn zone_applied(&mut self, now: Millis, zone: ZoneName, fx: &mut Vec<Effect>) {
        let before = self.saved_zone;
        let pending = self.first_run_pending();
        self.tz = zone.rule();
        self.org_zone_changed(zone);
        self.first_run_zone_saved(pending, fx);
        self.agenda_zone_changed(now, fx);
        self.zone_saved(before, zone, fx);
        if self.shows_local_time() {
            self.render_if_ready(now, fx);
        }
    }

    /// The screens that show a local time: the date of Home, the dates of the rows,
    /// the detail and the dialog about a memo.
    fn shows_local_time(&self) -> bool {
        matches!(
            self.screen,
            Screen::Home | Screen::Memos | Screen::MemoDetail | Screen::Dialog { .. }
        )
    }

    /// only a clock that is not set takes the browser's time.
    fn page_set_clock(&mut self, ticket: Ticket, utc: UnixSecs, fx: &mut Vec<Effect>) {
        if self.clock == ClockState::Set || self.pending_clock.is_some() {
            fx.push(Effect::WebReply(ticket, WebReply::Failed));
            return;
        }
        self.pending_clock = Some(ticket);
        fx.push(Effect::SetClock(utc));
    }

    pub(super) fn clock_written(
        &mut self,
        now: Millis,
        written: Result<(), RtcError>,
        fx: &mut Vec<Effect>,
    ) {
        let Some(ticket) = self.pending_clock.take() else {
            return;
        };
        match written {
            Ok(()) => {
                fx.push(Effect::WebReply(ticket, WebReply::Saved));
                self.clock_synced = true;
                self.clock_now_set(now, fx);
            }
            Err(_) => fx.push(Effect::WebReply(ticket, WebReply::Failed)),
        }
    }

    /// The sync after a home join: it sets a clock that was not set; its failure
    /// keeps web mode and stores nothing (it is not the boot sync).
    pub(super) fn web_sync_done(
        &mut self,
        now: Millis,
        result: Result<(), TimeSyncError>,
        fx: &mut Vec<Effect>,
    ) {
        self.web_sync_pending = false;
        if result.is_ok() {
            self.clock_now_set(now, fx);
        }
    }

    /// Home loses its "clock not set" date.
    fn clock_now_set(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let changed = self.clock != ClockState::Set;
        self.clock = ClockState::Set;
        if changed && self.shows_local_time() {
            self.render_if_ready(now, fx);
        }
    }
}
