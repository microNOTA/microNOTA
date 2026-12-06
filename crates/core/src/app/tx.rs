// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transcription inside the application: the triggers, the page's queue actions, the
//! session machine's outputs applied, and the radio arbiter that lets a sync session and web mode
//! share one Wi-Fi connection.
//!
//! [`crate::transcribe::session::Sync`] decides; this file turns its wishes into effects. The
//! arbiter sits between the two radio users and the `net` thread: a session starts a
//! join-only station (`StartSync`), web mode starts the server on a station that is up already
//! (`OpenWeb`) and gives it back without stopping the radio (`CloseWeb`); `Net(Stop)` goes out
//! only when neither of them needs the radio.
//!
//! The page's queue actions are `Transcribe`, `TranscribeAll` and `Retry`; the arbiter is
//! `web_net_cmd` and `on_net`. `capture_finished` returns to Home with the new memo selected and
//! queues `tx_recording_pending` (there is no Processing screen); `tx_after_list` starts the
//! session once the reloaded list has drawn Home. The executor passes `TxBoot`
//! through `App::set_transcription` before `start`.

use core::net::Ipv4Addr;

use super::{App, Effect, Screen, StoreCmd, StoreEvent, TxEvent};
use crate::connect::phase::ConnReply;
#[cfg(feature = "fieldlog")]
use crate::fieldlog::Note;
use crate::organise::queue::OrgState;
use crate::params::P_TX_AWAKE_MAX;
use crate::recording::RecordingId;
use crate::settings::sending::{Hm, Stops};
use crate::settings::{KeyState, SettingsChange, Ssid};
use crate::stats::SyncKind;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{KeyOutcome, Problem};
use crate::transcribe::session::{
    Conditions, Glyph, Now, Station, SyncOutput, TriggerKind, TxCmd, TxStore,
};
use crate::transcribe::state::MemoState;
use crate::view::{Preview, ToastKind, TxStatusView};
use crate::web::{NetCmd, NetEvent, Ticket, WebReply, WebState};

/// What the application knows about transcription at boot, from the settings storage and the RTC
/// memory (the executor passes it in before `start`, so `BootInfo` stays as it is).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxBoot {
    pub transcribe: bool,
    pub key_set: bool,
    pub problem: Option<Problem>,
    /// `TX_COOLDOWN_UNTIL` of the RTC memory.
    pub cooldown_until: Option<UnixSecs>,
}

/// The settings that decide whether a session may start, as the application holds
/// them; the key itself is never here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxConfig {
    pub transcribe: bool,
    pub key_set: bool,
    pub problem: Option<Problem>,
}

/// The radio as the two users share it.
#[derive(Debug, Clone, Default)]
pub(super) struct TxRadio {
    /// The station that is joined now, whoever joined it.
    pub(super) station: Option<(Ipv4Addr, Ssid)>,
    /// A `StartSync` is out, or the join of web mode is the one the session waits for.
    sync_joining: bool,
    /// Web mode wants the server on a station of the session (`OpenWeb` not yet answered, or the
    /// join not yet done).
    web_opening: bool,
    /// The clock sync that the session asked for runs.
    sync_clock: bool,
    /// Web mode joins on a station the session holds: its clock sync is not repeated.
    reusing: bool,
    /// The radio was released while the `org` thread may hold a connection: it goes down when that
    /// thread has ended.
    stop_after_org: bool,
}

impl App {
    /// The transcription settings at boot (call before `start`); without it transcription is off.
    pub fn set_transcription(&mut self, boot: TxBoot) {
        self.tx_cfg = TxConfig {
            transcribe: boot.transcribe,
            key_set: boot.key_set,
            problem: boot.problem,
        };
        self.stored_transcribe = boot.transcribe;
        self.tx.set_cooldown(boot.cooldown_until);
    }

    /// The session machine and the queue, for the status and for checks.
    pub fn tx(&self) -> &crate::transcribe::session::Sync {
        &self.tx
    }

    pub fn tx_config(&self) -> TxConfig {
        self.tx_cfg
    }

    /// The time as the session reads it: the UTC time of the last `set_utc`, carried on to `now`.
    pub(super) fn tx_clock(&self, now: Millis) -> Now {
        let utc = self.utc_ref.map(|(at, utc)| {
            let secs = now.saturating_since(at).get() / 1000;
            UnixSecs::new(utc.get().saturating_add(i64::try_from(secs).unwrap_or(0)))
        });
        Now {
            mono: now,
            utc,
            synced: self.clock_synced,
        }
    }

    pub(super) fn tx_conditions(&self) -> Conditions {
        let station = match self.web.state() {
            WebState::Home => Station::Joined,
            WebState::Hotspot(_) | WebState::SetupJoining => Station::Hotspot,
            _ => Station::Down,
        };
        Conditions {
            transcribe: self.tx_cfg.transcribe,
            key_set: self.tx_cfg.key_set,
            problem: self.tx_cfg.problem,
            networks_saved: !self.networks.is_empty(),
            organise: self.org_work_waiting(),
            battery: self.battery.reading().percent(),
            saver: self.battery_saver(),
            station,
            outlet: self.outlet_work(),
            conn: self.conn_work(),
        }
    }

    pub(super) fn tx_trigger(&mut self, now: Millis, kind: TriggerKind, fx: &mut Vec<Effect>) {
        self.tx_trigger_with(now, kind, |_| {}, fx);
    }

    /// A trigger whose conditions the caller adjusts (web mode's start, **Sync now**, the wake).
    pub(super) fn tx_trigger_with(
        &mut self,
        now: Millis,
        kind: TriggerKind,
        adjust: impl FnOnce(&mut Conditions),
        fx: &mut Vec<Effect>,
    ) {
        if self.drive_active() {
            return;
        }
        if self.look.running() {
            self.look.defer(kind);
            return;
        }
        let mut conditions = self.tx_conditions();
        adjust(&mut conditions);
        let outputs = self.tx.trigger(kind, &conditions, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// A kept recording joins the queue while `TRANSCRIBE` is on. The state line
    /// goes to the store before the list is loaded again, so the rebuilt queue still holds the
    /// memo. `true` when it was queued: [`App::tx_after_list`] follows the list.
    pub(super) fn tx_recording_kept(
        &mut self,
        now: Millis,
        id: RecordingId,
        fx: &mut Vec<Effect>,
    ) -> bool {
        if self.tx_cfg.transcribe {
            self.org_since_ensure(now, fx);
            if let Some(line) = self.tx.enqueue(id, &self.tx_clock(now)) {
                fx.push(Effect::Store(StoreCmd::Tx(line)));
            }
        }
        // the outlet's `memo.recorded` is a reason for a session too
        self.tx_cfg.transcribe || self.outlet_work().ready
    }

    /// A queued recording starts a session. With the station already up the upload
    /// starts at once, and the store only finds the new file once the list was scanned.
    pub(super) fn tx_recording_trigger(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.tx_trigger(now, TriggerKind::AfterRecording, fx);
    }

    /// The first list of a boot that was not a recording wake: a memo waiting from before starts
    /// a session, after the first Home frame was asked for.
    pub(super) fn tx_wake(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if std::mem::take(&mut self.tx_wake_pending) {
            // the connectors have their own wake trigger once their states are loaded (`conn_wake_check`); an alarm
            // wake never starts a session for them
            let quiet = |c: &mut Conditions| c.conn = c.conn.quiet();
            self.tx_trigger_with(now, TriggerKind::Wake, quiet, fx);
        }
    }

    /// The list is here and its screen was asked to draw (the picture goes first).
    /// A kept recording's session starts now (Home waits for the reloaded list, so the
    /// session comes after Home's frame and after the scan that finds the new file); else the
    /// wake trigger may fire.
    pub(super) fn tx_after_list(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.look_list_ready(fx);
        if std::mem::take(&mut self.tx_recording_pending) {
            self.tx_recording_trigger(now, fx);
        } else {
            self.tx_wake(now, fx);
        }
    }

    /// Web mode reached the home network: the queue is worked off over that connection,
    /// the outlet's pull runs even with nothing waiting and each ready connection reads once.
    pub(super) fn tx_web_home(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let start = |c: &mut Conditions| {
            c.outlet.web_start = true;
            c.conn = c.conn.reading();
        };
        self.tx_trigger_with(now, TriggerKind::WebMode, start, fx);
        self.look_web_home(now, fx);
    }

    /// A memo is deleted on the device or from the page: its upload ends and its answer is
    /// dropped. The store removes the three files with the delete.
    pub(super) fn tx_deleted(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        let now = self.last_now;
        self.org_deleted(now, id, fx);
        let outputs = self.tx.deleted(id, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// Every battery measurement.
    pub(super) fn tx_battery(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Some(percent) = self.battery.reading().percent() {
            let outputs = self.tx.battery(percent);
            self.apply_tx(now, outputs, fx);
        }
    }

    pub(super) fn on_tx_event(&mut self, now: Millis, event: TxEvent, fx: &mut Vec<Effect>) {
        let at = self.tx_clock(now);
        let outputs = match event {
            // nothing shows the upload's progress since the Processing screen went
            TxEvent::Progress { .. } => Vec::new(),
            TxEvent::Answer {
                id,
                part,
                parts,
                outcome,
                usage,
            } => {
                self.usage_counted(now, usage, fx);
                self.tx_answered(now, fx);
                self.tx.counted(id, &usage);
                self.tx.answer(id, part, parts, outcome, &at)
            }
            TxEvent::Cancelled(_) => self.tx.cancelled(&at),
            TxEvent::Closed => self.tx.tx_closed(&at),
            TxEvent::Outlet(reply) => self.tx.outlet_replied(reply, &at),
            // a request's numbers are for the field log, which reads the event itself
            TxEvent::Conn(ConnReply::Wire(_)) => Vec::new(),
            TxEvent::Conn(ConnReply::Rotated { slot, refresh }) => {
                self.conn_rotated_kept(slot, refresh);
                Vec::new()
            }
            TxEvent::Conn(reply) => self.tx.conn_replied(reply, &at),
            TxEvent::CertTime => {
                self.tx.cert_time_error();
                Vec::new()
            }
            TxEvent::Ended => {
                self.tx_checking = false;
                self.tx.tx_ended(&at)
            }
            TxEvent::KeyCheck(outcome) => return self.tx_key_checked(outcome, fx),
        };
        self.apply_tx(now, outputs, fx);
    }

    /// The store's part of a transcription: the states of the card, and the transcript write.
    pub(super) fn on_tx_store(&mut self, now: Millis, event: &StoreEvent, fx: &mut Vec<Effect>) {
        let at = self.tx_clock(now);
        let outputs = match event {
            StoreEvent::TxStates(entries) => {
                // a reload comes after a card that may have swallowed an answer
                self.tx_preview_asked = None;
                self.tx.rebuild(entries.iter().cloned());
                Vec::new()
            }
            StoreEvent::Preview(id, text) => {
                if self.tx_preview_asked == Some(*id) {
                    self.tx_preview_asked = None;
                }
                self.tx_preview = Some((*id, text.clone()));
                let shown = self.screen == Screen::MemoDetail
                    && self.play.as_ref().is_some_and(|play| play.id == *id);
                if shown {
                    self.render_if_ready(now, fx);
                }
                return;
            }
            StoreEvent::TranscriptWritten(id) => {
                let owed = self.org_transcript_stored(now, *id, fx);
                let mut outputs = self.tx.transcript_written(*id, true, &at);
                self.org_queued_with_done(*id, owed, &mut outputs, fx);
                self.tx_preview_changed(*id, fx);
                outputs
            }
            StoreEvent::TxWriteFailed(id) => self.tx.transcript_written(*id, false, &at),
            _ => return,
        };
        self.apply_tx(now, outputs, fx);
    }

    /// The memo detail of `id` opened: a transcript on the card is read for the preview. The text is read once per opening, not per frame.
    pub(super) fn tx_detail_opened(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        if self
            .tx_preview
            .as_ref()
            .is_some_and(|(held, _)| *held != id)
        {
            self.tx_preview = None;
        }
        self.tx_preview_wanted(id, fx);
    }

    /// The transcript of `id` was just written: a preview held for it is stale, and the detail
    /// that is open on it asks for the new one.
    fn tx_preview_changed(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        if self
            .tx_preview
            .as_ref()
            .is_some_and(|(held, _)| *held == id)
        {
            self.tx_preview = None;
        }
        if self.play.as_ref().is_some_and(|play| play.id == id) {
            self.tx_preview_wanted(id, fx);
        }
    }

    pub(super) fn tx_preview_wanted(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        let held = self
            .tx_preview
            .as_ref()
            .is_some_and(|(held, _)| *held == id);
        if !held
            && self.tx_preview_asked != Some(id)
            && self.tx.queue().state(id) == MemoState::Done
        {
            self.tx_preview_asked = Some(id);
            fx.push(Effect::Store(StoreCmd::Tx(TxStore::Preview(id))));
        }
    }

    /// The idle time ran out while a session runs: the device stays awake and, once per session,
    /// `P_TX_AWAKE_MAX` is counted from now. A press restarts the idle time as usual
    /// and leaves this alone; when the session ends the idle period starts again.
    pub(super) fn tx_stays_awake(&mut self, now: Millis) -> bool {
        if !self.tx.is_running() {
            return self.look.busy();
        }
        self.tx_awake_at
            .get_or_insert(now.saturating_add(P_TX_AWAKE_MAX));
        true
    }

    /// `P_TX_AWAKE_MAX` ran out: the request is cancelled and the session ends; the usual sleep
    /// rules follow when it has.
    pub(super) fn tx_awake_deadline(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.tx_awake_at.is_some_and(|at| at <= now) {
            self.tx_awake_at = None;
            let outputs = self.tx.awake_max(&self.tx_clock(now));
            self.apply_tx(now, outputs, fx);
        }
    }

    /// The deadline of a retry wait, called when the application's time moves.
    pub(super) fn tx_deadline(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.tx.next_deadline().is_some_and(|at| at <= now) {
            let outputs = self.tx.deadline(&self.tx_clock(now));
            self.apply_tx(now, outputs, fx);
        }
    }

    /// A setting that concerns transcription was applied (written by the page or changed on the
    /// device): the session follows, and what resumes the queue starts it again.
    pub(super) fn tx_setting(
        &mut self,
        now: Millis,
        change: &SettingsChange,
        fx: &mut Vec<Effect>,
    ) {
        let mut resumes = false;
        match change {
            SettingsChange::Transcribe(on) => {
                self.tx_cfg.transcribe = *on;
                resumes = *on;
            }
            SettingsChange::SetApiKey(_) => {
                self.tx_cfg.key_set = true;
                self.tx_cfg.problem = None;
                resumes = true;
            }
            SettingsChange::RemoveApiKey => self.tx_cfg.key_set = false,
            SettingsChange::TxProblem(problem) => {
                self.tx_cfg.problem = *problem;
                resumes = problem.is_none();
            }
            _ => return,
        }
        if !self.tx_cfg.transcribe {
            let outputs = self.tx.setting_off();
            self.apply_tx(now, outputs, fx);
        } else if resumes {
            self.tx_trigger(now, self.tx_resume_kind(), fx);
        }
    }

    /// The trigger of work the user asked for: over web mode's connection when it runs on the
    /// home network (no cooldown), else a session of its own.
    pub(super) fn tx_resume_kind(&self) -> TriggerKind {
        if self.web.state() == WebState::Home {
            TriggerKind::WebMode
        } else {
            TriggerKind::AfterRecording
        }
    }

    /// The page's **transcribe all not yet transcribed**: every *not queued* memo,
    /// one trigger. The page named `count` in its confirmation; when the number is another now,
    /// nothing is queued (each send costs money).
    pub(super) fn page_transcribe_all(
        &mut self,
        now: Millis,
        ticket: Ticket,
        count: u32,
        fx: &mut Vec<Effect>,
    ) {
        let waiting: Vec<RecordingId> = self
            .list
            .ids()
            .iter()
            .copied()
            .filter(|id| self.tx.queue().state(*id) == MemoState::NotQueued)
            .collect();
        let reply = if u32::try_from(waiting.len()) == Ok(count) {
            self.tx_queue_up(now, &waiting, fx);
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    /// The page's **check key**: one free request to the service over the station
    /// that is up (a session's or web mode's). `Failed` when there is no key, no station, or a
    /// check is out already.
    pub(super) fn page_check_key(&mut self, ticket: Ticket, fx: &mut Vec<Effect>) {
        let reply = if self.tx_cfg.key_set
            && self.tx_radio.station.is_some()
            && !std::mem::replace(&mut self.tx_checking, true)
        {
            fx.push(Effect::Tx(TxCmd::CheckKey));
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    /// The service answered the key check: a refused key is a pending problem like one found by
    /// a transcription, an accepted one clears a `KeyRejected` found before, and any other answer
    /// says nothing about the key. No toast: the page shows the result.
    fn tx_key_checked(&mut self, outcome: KeyOutcome, fx: &mut Vec<Effect>) {
        self.tx_checking = false;
        let change = match (outcome, self.tx_cfg.problem) {
            (KeyOutcome::Rejected, None | Some(Problem::NoCredit)) => {
                Some(SettingsChange::TxProblem(Some(Problem::KeyRejected)))
            }
            (KeyOutcome::Accepted, Some(Problem::KeyRejected)) => {
                Some(SettingsChange::TxProblem(None))
            }
            _ => None,
        };
        if let Some(change) = change {
            if let SettingsChange::TxProblem(problem) = &change {
                self.tx_cfg.problem = *problem;
            }
            self.pending_settings.push_back((None, change.clone()));
            fx.push(Effect::PersistSettings(change));
        }
    }

    pub(super) fn tx_queue_up(&mut self, now: Millis, ids: &[RecordingId], fx: &mut Vec<Effect>) {
        self.tx_enqueue(now, ids, fx);
        if !ids.is_empty() {
            self.tx_trigger(now, self.tx_resume_kind(), fx);
        }
    }

    /// The memos join the queue and their state lines go to the store; no session is asked for.
    pub(super) fn tx_enqueue(&mut self, now: Millis, ids: &[RecordingId], fx: &mut Vec<Effect>) {
        let at = self.tx_clock(now);
        self.org_since_ensure(now, fx);
        for &id in ids {
            if let Some(line) = self.tx.enqueue(id, &at) {
                fx.push(Effect::Store(StoreCmd::Tx(line)));
            }
        }
    }

    pub(super) fn apply_tx(&mut self, now: Millis, outputs: Vec<SyncOutput>, fx: &mut Vec<Effect>) {
        for output in outputs {
            match output {
                SyncOutput::JoinHome => self.tx_join(fx),
                SyncOutput::SyncClock => self.tx_sync_clock(fx),
                SyncOutput::ReleaseRadio => self.tx_release(fx),
                SyncOutput::Tx(cmd) => {
                    #[cfg(feature = "fieldlog")]
                    if let TxCmd::Upload { id, .. } = &cmd {
                        self.field_notes.push(Note::Fails {
                            step: crate::fieldlog::Step::Tx,
                            memo: id.number(),
                            fs: self.tx.queue().fails(*id),
                        });
                    }
                    let begun = cmd == TxCmd::Begin;
                    fx.push(Effect::Tx(cmd));
                    if begun {
                        self.org_tx_begun(fx);
                    }
                }
                SyncOutput::CloseOrg => self.org_close(now, fx),
                SyncOutput::Outlet(out) => self.outlet_phase_out(now, out, fx),
                SyncOutput::Conn(out) => self.conn_phase_out(now, out, fx),
                SyncOutput::Look => self.look_for_session(now, fx),
                SyncOutput::Store(store) => {
                    if let TxStore::WriteTranscript(id, text) = &store {
                        self.outlet_transcribed(now, *id, text, fx);
                    }
                    fx.push(Effect::Store(StoreCmd::Tx(store)));
                }
                SyncOutput::Persist(change) => {
                    if let SettingsChange::TxProblem(problem) = &change {
                        self.tx_cfg.problem = *problem;
                    }
                    self.pending_settings.push_back((None, change.clone()));
                    fx.push(Effect::PersistSettings(change));
                }
                SyncOutput::Toast(problem) => self.tx_toast(now, problem, fx),
                SyncOutput::SetCooldown(until) => fx.push(Effect::TxCooldown(until)),
                SyncOutput::Ended(reason) => {
                    #[cfg(feature = "fieldlog")]
                    if reason == crate::transcribe::session::EndReason::JoinFailed {
                        self.field_notes.push(Note::Off {
                            why: crate::fieldlog::JOIN_FAILED,
                        });
                    }
                    self.tx_awake_at = None;
                    self.outlet_session_ended(reason);
                    self.conn_session_ended(fx);
                    self.org_session_ended(now, fx);
                    self.last_persist(fx);
                    self.rearm_idle(now);
                }
                // the field log's `k=off`
                #[cfg(feature = "fieldlog")]
                SyncOutput::Skipped(reason) => self.field_notes.push(Note::Off {
                    why: crate::fieldlog::skip_word(reason),
                }),
                #[cfg(not(feature = "fieldlog"))]
                SyncOutput::Skipped(_) => {}
            }
        }
    }

    /// One toast per new service problem, not over a capture.
    fn tx_toast(&mut self, now: Millis, problem: Problem, fx: &mut Vec<Effect>) {
        if self.is_recording_screen() {
            return;
        }
        let kind = match problem {
            Problem::KeyRejected => ToastKind::TxKeyRejected,
            Problem::NoCredit => ToastKind::TxNoCredit,
        };
        self.show_toast(now, kind, fx);
    }

    // --- the radio arbiter ---------------------------------------------------------------

    /// The session wants a station. While web mode joins, its join is the one that counts: the
    /// result reaches both.
    pub(super) fn tx_join(&mut self, fx: &mut Vec<Effect>) {
        let joining_for_check = self.look.joining();
        self.tx_radio.sync_joining = true;
        if self.web.state() != WebState::Joining && !joining_for_check {
            fx.push(Effect::Net(NetCmd::StartSync {
                networks: self.networks.clone(),
            }));
        }
    }

    fn tx_sync_clock(&mut self, fx: &mut Vec<Effect>) {
        let running = self.tx_radio.sync_clock || self.web_sync_pending;
        self.tx_radio.sync_clock = true;
        if !running {
            fx.push(Effect::Net(NetCmd::SyncClock));
        }
    }

    /// The radio is released: it goes down now, or, while the `org` thread may hold a TLS
    /// connection, when that thread has ended. A socket closed after the
    /// Wi-Fi netif is destroyed frees a receive buffer through the freed netif and jumps to a
    /// garbage address (the field log's `CRASH` of 2026-11-14).
    pub(super) fn radio_down(&mut self, fx: &mut Vec<Effect>) {
        if self.org_holds_connection() {
            self.tx_radio.stop_after_org = true;
            self.org_end(fx);
        } else if self.look.running() {
            self.look.hold_radio();
        } else {
            fx.push(Effect::Net(NetCmd::Stop));
        }
    }

    /// The `org` thread has ended: a stop that waited for it goes out, unless web mode or a new
    /// session wants the radio now.
    pub(super) fn radio_down_after_org(&mut self, fx: &mut Vec<Effect>) {
        if !std::mem::take(&mut self.tx_radio.stop_after_org) {
            return;
        }
        if self.org_holds_connection() || self.web.is_on() || self.tx_radio.sync_joining_or_up() {
            return;
        }
        if self.look.running() {
            self.look.hold_radio();
        } else {
            fx.push(Effect::Net(NetCmd::Stop));
        }
    }

    /// The session needs no radio any more: it goes down unless web mode holds it.
    pub(super) fn tx_release(&mut self, fx: &mut Vec<Effect>) {
        self.tx_radio.sync_joining = false;
        self.tx_radio.sync_clock = false;
        if !self.web.is_on() {
            self.tx_radio.station = None;
            self.tx_radio.web_opening = false;
            self.joined = None;
            self.radio_down(fx);
        }
    }

    /// A command of web mode on its way to the `net` thread (`WebOutput::Net`).
    pub(super) fn web_net_cmd(&mut self, now: Millis, cmd: NetCmd, fx: &mut Vec<Effect>) {
        match cmd {
            NetCmd::SyncClock => {
                if self.tx_radio.reusing && self.clock_synced {
                    return;
                }
                let running = self.tx_radio.sync_clock || self.web_sync_pending;
                self.web_sync_pending = true;
                if !running {
                    fx.push(Effect::Net(NetCmd::SyncClock));
                }
            }
            NetCmd::StartHome { .. } if self.tx.is_running() => {
                self.tx_radio.web_opening = true;
                if self.tx_radio.station.is_some() {
                    fx.push(Effect::Net(NetCmd::OpenWeb));
                }
            }
            NetCmd::Stop if self.tx.is_running() && self.tx_radio.sync_joining_or_up() => {
                self.tx_radio.web_opening = false;
                if self.tx_radio.station.is_some() {
                    fx.push(Effect::Net(NetCmd::CloseWeb));
                } else {
                    self.web_net(now, NetEvent::Stopped, fx);
                }
            }
            NetCmd::Stop => {
                self.tx_radio.station = None;
                self.radio_down(fx);
            }
            other => fx.push(Effect::Net(other)),
        }
    }

    /// What the `net` thread reports, to web mode and to the session.
    pub(super) fn on_net(&mut self, now: Millis, event: NetEvent, fx: &mut Vec<Effect>) {
        match &event {
            NetEvent::WebUp => return self.web_up(now, fx),
            NetEvent::WebDown => return self.web_net(now, NetEvent::Stopped, fx),
            NetEvent::Joined { ip, ssid } => {
                self.tx_radio.station = Some((*ip, ssid.clone()));
            }
            NetEvent::Stopped | NetEvent::JoinFailed(_) => {
                self.tx_radio.station = None;
                self.tx_radio.sync_joining = false;
                self.tx_radio.sync_clock = false;
            }
            _ => {}
        }
        let web_waits = self.tx_radio.web_opening;
        let joined = matches!(event, NetEvent::Joined { .. });
        if matches!(event, NetEvent::Stopped | NetEvent::JoinFailed(_)) {
            self.tx_radio.web_opening = false;
        }
        self.web_net(now, event.clone(), fx);
        let outputs = self.tx.net(&event, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
        if joined && web_waits {
            fx.push(Effect::Net(NetCmd::OpenWeb));
        }
        self.look_net(now, &event, fx);
    }

    /// The server runs on the session's station: web mode sees a join.
    fn web_up(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if !std::mem::take(&mut self.tx_radio.web_opening) {
            return;
        }
        if let Some((ip, ssid)) = self.tx_radio.station.clone() {
            self.tx_radio.reusing = true;
            self.web_net(now, NetEvent::Joined { ip, ssid }, fx);
            self.tx_radio.reusing = false;
        }
    }

    /// The result of a clock sync that web mode or the session asked for.
    pub(super) fn on_sync_result(
        &mut self,
        now: Millis,
        result: Result<(), crate::ports::TimeSyncError>,
        fx: &mut Vec<Effect>,
    ) {
        if result.is_ok() {
            self.clock_synced = true;
            self.sync_stamped(now, SyncKind::Clock, fx);
        }
        if self.web_sync_pending {
            self.web_sync_done(now, result, fx);
        }
        if std::mem::take(&mut self.tx_radio.sync_clock) {
            let outputs = self.tx.net(&NetEvent::Sync(result), &self.tx_clock(now));
            self.apply_tx(now, outputs, fx);
        }
    }
}

// --- what the screens and the page show --------------------------------------------------

impl App {
    /// The header glyph and its count.
    pub(super) fn tx_glyph(&self) -> Glyph {
        self.tx.glyph_of(
            self.tx_cfg.transcribe,
            self.tx_cfg.problem,
            self.waiting_memos(),
        )
    }

    pub fn tx_key_state(&self) -> KeyState {
        KeyState::of(self.tx_cfg.key_set, self.tx_cfg.problem)
    }

    /// What stops sending now, from the conditions the session asks: the
    /// card's and the page's one source.
    pub fn sending_stops(&self) -> Stops {
        let now = self.last_now;
        let at = self.tx_clock(now);
        let end = self
            .tx
            .cooldown_until()
            .and_then(|until| self.tz.local_from_utc(until))
            .map(|local| Hm {
                hour: local.hour(),
                minute: local.minute(),
            });
        let skips = self.tx.stops(&self.tx_conditions(), &at);
        Stops::of_skips(skips.into_iter(), self.shown_step(), end)
    }

    /// What the status page shows of transcription.
    pub fn tx_status(&self) -> TxStatusView {
        TxStatusView {
            sending: self.sending_stops(),
            transcribe: self.tx_cfg.transcribe,
            key: self.tx_key_state(),
            counts: self.tx.counts(),
            last_done: self.tx.last_done(),
            last_failure: self.tx.last_failure(),
            last_skip: self.tx.last_skip(),
        }
    }

    /// The transcript's start or the state in words, for the memo detail of `id`. A *done* memo whose transcript is not read yet, or cannot be read, says
    /// `Done`; a memo whose organising failed says why.
    pub(super) fn tx_preview_of(&self, id: RecordingId) -> Preview {
        if let OrgState::Failed(reason) | OrgState::SetAside(reason) = self.org.state(id) {
            return Preview::OrganiseFailed(reason);
        }
        let state = self.tx.queue().state(id);
        match (&self.tx_preview, state) {
            (Some((held, text)), MemoState::Done) if *held == id && !text.is_empty() => {
                Preview::Text(text.clone())
            }
            (_, MemoState::Queued) if self.battery_saver() && !self.tx.is_running() => {
                Preview::BatterySaver
            }
            (_, MemoState::Queued) => match self.tx_retry_class(id) {
                Some(class) => Preview::WillRetry(class),
                None => Preview::State(state),
            },
            _ => Preview::State(state),
        }
    }
}

impl TxRadio {
    pub(super) fn sync_joining_or_up(&self) -> bool {
        self.sync_joining || self.station.is_some()
    }
}
