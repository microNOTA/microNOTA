// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update look in the application: the application owns the
//! update's `Flow` (`set_update_state`, from the `upd.*` keys the executor read) and the page's release list, decides when a look is due
//! and hands a thread a copy of what it needs (`UpdateLook`, `UpdateScan`); the answer is an `Event::Update` that it applies to its own
//! `Flow`, writes through `Effect::UpdateWrite` and shows (`UpdateShown`, which Home's mark, the `UPDATE ›` row and its card read).
//!
//! **Three moments, one thread at a time.** The end of a sync session is the session machine's last phase (`session/look.rs`: after the
//! connectors and the outlet, with the other connections closed); web mode at home looks when it started no session (a session of its
//! own does it at its end); **Check now** (the card's B short, the page's button) joins the home network for the look alone, like the
//! time sync, and turns the radio off after it, or, with a session running, asks the session's end to look. Never on the hotspot, never a
//! session of its own, once per boot but Check now. A look is a job on a thread that makes its own TLS client, so a session's trigger that
//! comes while it runs waits for its end, and the radio goes down only after it (a socket closed after the Wi-Fi netif is destroyed is a crash). The card file is scanned at start, after the drive and on Check now (`scan`), never in the same step as a look's answer.

use super::{App, Effect, Screen};
use crate::time::Millis;
use crate::transcribe::session::{Station, TriggerKind};
use crate::update::flow::card::CardScan;
use crate::update::flow::store::UpdState;
use crate::update::flow::{Flow, LookContext, Moment, Skip};
use crate::update::job::{LookJob, ScanJob, UpdateEvent};
use crate::update::manifest::releases::Release;
use crate::update::shown::UpdateShown;
use crate::update::version::Version;
use crate::view::ToastKind;
use crate::web::{NetEvent, Ticket, WebReply, WebState};

/// The `Flow` and what the page shows beside it.
#[derive(Debug)]
struct Own {
    flow: Flow,
    running: Version,
    /// B's version; `None` without a second slot.
    updater: Option<u32>,
    /// The release list of the last look that read it (`UpdateView::releases`).
    releases: Vec<Release>,
    /// The kept previous version (`OLD.BIN`) as the last card scan read it.
    previous: Option<Version>,
}

/// Where Check now stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Check {
    #[default]
    Idle,
    /// The home network is joining for the look alone.
    Joining,
    /// A session runs: its end looks (the session holds the radio).
    Queued,
}

/// Whether a look was due when the application last asked, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookSeen {
    Due,
    /// The update state was never set (A's version did not parse).
    NoState,
    /// A look thread is running.
    Running,
    Skip(Skip),
}

/// What the application keeps of the look.
#[derive(Debug, Default)]
pub(super) struct LookFlow {
    own: Option<Own>,
    /// A look thread holds a TLS client until its answer.
    running: bool,
    /// A card scan is on the store thread.
    scanning: bool,
    check: Check,
    /// What `look_due` said at the last event while a session ran (the executor logs it where the session's radio goes down).
    seen: Option<LookSeen>,
    /// The radio is released and goes down when the look thread has ended.
    stop_after: bool,
    /// A session trigger that came while the look ran.
    deferred: Option<TriggerKind>,
    /// The join in progress is the owner's install's, not Check now's (`app/install.rs`).
    for_install: bool,
    /// The trigger waits for the radio's `Stopped` (the look released it): the old stop's answer would end the new session's join.
    after_stop: Option<TriggerKind>,
    /// The card file was scanned at start (once, when the first list is here: the card is readable).
    scanned_at_start: bool,
    /// Where the start stands on the new A's trial (`app/trial.rs`).
    pub(super) trial: super::trial::Ask,
}

impl LookFlow {
    /// The device stays awake: a look runs, or Check now waits for its join.
    pub(super) fn busy(&self) -> bool {
        self.running || self.check == Check::Joining
    }

    pub(super) fn running(&self) -> bool {
        self.running
    }

    /// The card file's scan is on the store thread.
    pub(super) fn scanning(&self) -> bool {
        self.scanning
    }

    /// The radio is held for the look; it goes down after the thread's answer.
    pub(super) fn hold_radio(&mut self) {
        self.stop_after = true;
    }

    /// A session trigger waits for the look's end.
    pub(super) fn defer(&mut self, kind: TriggerKind) {
        self.deferred = Some(kind);
    }

    /// A join for Check now is under way.
    pub(super) fn joining(&self) -> bool {
        self.check == Check::Joining
    }

    /// Check now waits for a join or a session.
    pub(super) fn check_pending(&self) -> bool {
        self.check != Check::Idle
    }

    /// The join that starts now is for the install.
    pub(super) fn join_for_install(&mut self) {
        self.check = Check::Joining;
        self.for_install = true;
    }

    /// The install's join is given up.
    pub(super) fn cancel_join(&mut self) {
        self.check = Check::Idle;
        self.for_install = false;
    }

    /// The install thread holds a TLS client (or the card) until its answer: sessions wait and the radio stays up, as for a look.
    pub(super) fn run_install(&mut self) {
        self.running = true;
    }

    pub(super) fn install_ended(&mut self) {
        self.running = false;
    }

    /// The page's CalDAV look holds a TLS client until its answer: sessions wait and the radio stays up, as for a look.
    pub(super) fn probe_started(&mut self) {
        self.running = true;
    }

    pub(super) fn probe_ended(&mut self) {
        self.running = false;
    }

    /// The flow and the running version, for the trial's two steps.
    pub(super) fn trial_flow(&mut self) -> Option<(&mut Flow, &Version)> {
        self.own.as_mut().map(|own| (&mut own.flow, &own.running))
    }

    /// The slot is on trial and has not proved itself: no sleep, no buttons.
    pub(super) fn trial_pending(&self) -> bool {
        self.own
            .as_ref()
            .is_some_and(|own| own.flow.trial_pending())
    }

    /// There is an update state to run the trial's steps on.
    pub(super) fn has_update(&self) -> bool {
        self.own.is_some()
    }
}

/// What the page and the executor read of the update.
#[derive(Debug, Clone, Copy)]
pub struct UpdateParts<'a> {
    pub flow: &'a Flow,
    pub running: &'a Version,
    pub updater: Option<u32>,
    pub releases: &'a [Release],
    /// The version of the kept `OLD.BIN`, `None` until the card scan found one.
    pub previous: Option<&'a Version>,
}

impl App {
    /// The update's state at start (the `upd.*` keys), A's version and B's (`None` without a second slot): the `UPDATE ›` row joins the
    /// tree and Home's mark follows the offer. It draws nothing by itself. `set_update` remains for a caller that has only the picture.
    pub fn set_update_state(&mut self, state: UpdState, running: Version, updater: Option<u32>) {
        let flow = Flow::new(state);
        self.device.update = Some(UpdateShown::of(&flow, running.clone()));
        self.look.own = Some(Own {
            flow,
            running,
            updater,
            releases: Vec::new(),
            previous: None,
        });
    }

    /// The flow and the list for the page's view and the executor's work.
    pub fn update_parts(&self) -> Option<UpdateParts<'_>> {
        self.look.own.as_ref().map(|own| UpdateParts {
            flow: &own.flow,
            running: &own.running,
            updater: own.updater,
            releases: &own.releases,
            previous: own.previous.as_ref(),
        })
    }

    fn station(&self) -> Station {
        if self.tx_radio.station.is_some() {
            Station::Joined
        } else {
            Station::Down
        }
    }

    /// A look is due for `moment`: on the home network, the clock set, not looked in this boot, the last look older than
    /// `P_UPD_CHECK`; Check now needs only the network.
    fn look_due_for(&self, now: Millis, moment: Moment) -> bool {
        self.look_verdict_for(now, moment) == LookSeen::Due
    }

    fn look_verdict_for(&self, now: Millis, moment: Moment) -> LookSeen {
        let Some(own) = self.look.own.as_ref() else {
            return LookSeen::NoState;
        };
        let ctx = LookContext {
            moment,
            now: self.tx_clock(now).utc,
            station: self.station(),
            others_pending: false,
            running: &own.running,
            updater: own.updater.unwrap_or(0),
        };
        match own.flow.due(&ctx) {
            Ok(()) => LookSeen::Due,
            Err(skip) => LookSeen::Skip(skip),
        }
    }

    /// What `look_due` last said while a session ran.
    pub fn look_seen(&self) -> Option<LookSeen> {
        self.look.seen
    }

    /// What the session machine is told before every event: the look is due at the end of a session (an owner's Check now that waited for
    /// the session counts).
    pub(super) fn look_due(&mut self, now: Millis, session: bool) -> bool {
        let moment = if self.look.check == Check::Queued {
            Moment::CheckNow
        } else {
            Moment::SessionEnd
        };
        let seen = if self.look.running {
            LookSeen::Running
        } else {
            self.look_verdict_for(now, moment)
        };
        if session {
            self.look.seen = Some(seen);
        }
        seen == LookSeen::Due
    }

    fn look_job(&self, now: Millis, moment: Moment) -> Option<Box<LookJob>> {
        let own = self.look.own.as_ref()?;
        Some(Box::new(LookJob {
            state: own.flow.state().clone(),
            moment,
            now: self.tx_clock(now).utc,
            running: own.running.clone(),
            updater: own.updater.unwrap_or(0),
        }))
    }

    /// The session machine reached its look phase: the job goes out, or (nothing to look with) the phase is answered at once.
    pub(super) fn look_for_session(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let moment = if std::mem::take(&mut self.look.check) == Check::Queued {
            Moment::CheckNow
        } else {
            Moment::SessionEnd
        };
        match self.look_job(now, moment) {
            Some(job) => {
                self.look.running = true;
                fx.push(Effect::UpdateLook(job));
            }
            None => {
                let outputs = self.tx.look_done(&self.tx_clock(now));
                self.apply_tx(now, outputs, fx);
            }
        }
    }

    /// Web mode reached the home network and the session trigger started none: the look runs once, over the web mode's station.
    pub(super) fn look_web_home(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.tx.is_running() || self.look.running || !self.look_due_for(now, Moment::WebMode) {
            return;
        }
        if let Some(job) = self.look_job(now, Moment::WebMode) {
            self.look.running = true;
            fx.push(Effect::UpdateLook(job));
        }
    }

    /// Check now: the card file is scanned and the look runs on the home network, joined for it alone when the radio is
    /// down. `false`: not possible now (no update state, the hotspot, no saved network).
    pub(super) fn look_check_now(&mut self, now: Millis, fx: &mut Vec<Effect>) -> bool {
        if self.look.own.is_none() {
            return false;
        }
        let station = self.tx_radio.station.is_some();
        let hotspot = matches!(
            self.web.state(),
            WebState::Hotspot(_) | WebState::SetupJoining
        );
        if hotspot || (!station && self.networks.is_empty()) {
            return false;
        }
        self.scan_card(fx);
        if self.look.running || self.look.check != Check::Idle {
            return true;
        }
        if self.tx.is_running() {
            self.look.check = Check::Queued;
        } else if station {
            if let Some(job) = self.look_job(now, Moment::CheckNow) {
                self.look.running = true;
                fx.push(Effect::UpdateLook(job));
            }
        } else {
            self.tx_join(fx);
            self.look.check = Check::Joining;
        }
        true
    }

    /// The page's **Check now**.
    pub(super) fn page_update_check(&mut self, now: Millis, ticket: Ticket, fx: &mut Vec<Effect>) {
        let reply = if self.look_check_now(now, fx) {
            WebReply::Saved
        } else {
            WebReply::Failed
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    /// The page's channel: effective at the next look.
    pub(super) fn page_update_channel(
        &mut self,
        now: Millis,
        ticket: Ticket,
        channel: crate::params::UpdateChannel,
        fx: &mut Vec<Effect>,
    ) {
        let Some(own) = self.look.own.as_mut() else {
            return fx.push(Effect::WebReply(ticket, WebReply::Failed));
        };
        let writes = own.flow.set_channel(channel);
        fx.push(Effect::UpdateWrite(writes));
        self.update_shown(now, fx);
        fx.push(Effect::WebReply(ticket, WebReply::Saved));
    }

    /// A new owner key may make a reported card file pass: the list of reported files is forgotten and the file is scanned
    /// again.
    pub(super) fn forget_bad_card_files(&mut self, fx: &mut Vec<Effect>) {
        let Some(own) = self.look.own.as_mut() else {
            return;
        };
        let writes = own.flow.forget_bad_files();
        if !writes.is_empty() {
            fx.push(Effect::UpdateWrite(writes));
        }
        self.scan_card(fx);
    }

    /// The card file is checked on the store thread: at start (call it once the card is readable), after the drive ends and on
    /// Check now. One scan at a time.
    pub fn scan_card(&mut self, fx: &mut Vec<Effect>) {
        let Some(own) = self.look.own.as_ref() else {
            return;
        };
        if std::mem::replace(&mut self.look.scanning, true) {
            return;
        }
        fx.push(Effect::UpdateScan(Box::new(ScanJob {
            state: own.flow.state().clone(),
            running: own.running.clone(),
        })));
    }

    /// The first list of the boot is here: the card is readable, the file on it is checked once.
    pub(super) fn look_list_ready(&mut self, fx: &mut Vec<Effect>) {
        if !std::mem::replace(&mut self.look.scanned_at_start, true) {
            self.scan_card(fx);
        }
    }

    /// The join Check now waited for.
    pub(super) fn look_net(&mut self, now: Millis, event: &NetEvent, fx: &mut Vec<Effect>) {
        if *event == NetEvent::Stopped {
            if let Some(kind) = self.look.after_stop.take() {
                self.session_trigger(now, kind, fx);
            }
        }
        if self.look.check != Check::Joining {
            return;
        }
        if self.look.for_install {
            match event {
                NetEvent::Joined { .. } => {
                    self.look.cancel_join();
                    self.install_joined(now, fx);
                }
                NetEvent::Stopped | NetEvent::JoinFailed(_) => {
                    self.look.cancel_join();
                    self.install_join_failed(now, fx);
                }
                _ => {}
            }
            return;
        }
        match event {
            NetEvent::Joined { .. } if self.tx.is_running() => self.look.check = Check::Queued,
            NetEvent::Joined { .. } => {
                self.look.check = Check::Idle;
                if let Some(job) = self.look_job(now, Moment::CheckNow) {
                    self.look.running = true;
                    fx.push(Effect::UpdateLook(job));
                }
            }
            NetEvent::Stopped | NetEvent::JoinFailed(_) => self.look.check = Check::Idle,
            _ => {}
        }
    }

    /// What a thread of the update answered.
    pub(super) fn on_update_event(
        &mut self,
        now: Millis,
        event: UpdateEvent,
        fx: &mut Vec<Effect>,
    ) {
        match event {
            UpdateEvent::Looked(done) => self.looked(now, *done, fx),
            UpdateEvent::Run(event) => self.on_install_run(now, event, fx),
            UpdateEvent::Installed(end) => self.on_installed(now, end, fx),
            UpdateEvent::Scanned(done) => {
                let done = *done;
                self.look.scanning = false;
                let Some(own) = self.look.own.as_mut() else {
                    return;
                };
                own.previous = done.previous;
                own.flow.absorb_card(done.offer, &done.report.writes);
                let stays = own.running.clone();
                fx.push(Effect::UpdateWrite(done.report.writes));
                if let CardScan::Reported(why) = done.report.scan {
                    self.show_toast(now, ToastKind::UpdateRefused { why, stays }, fx);
                }
                self.update_shown(now, fx);
            }
        }
    }

    fn looked(&mut self, now: Millis, done: crate::update::job::LookDone, fx: &mut Vec<Effect>) {
        self.look.running = false;
        if let Some(own) = self.look.own.as_mut() {
            own.flow.absorb_look(&done.report.writes);
            if !done.releases.is_empty() {
                own.releases = done.releases;
            }
        }
        fx.push(Effect::UpdateWrite(done.report.writes));
        self.update_shown(now, fx);
        if self.tx.in_look() {
            let outputs = self.tx.look_done(&self.tx_clock(now));
            self.apply_tx(now, outputs, fx);
        }
        self.look_ended(now, fx);
    }

    /// The thread is gone: the radio goes down when it was released meanwhile or Check now joined it alone, and a session that waited starts.
    pub(super) fn look_ended(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let released = std::mem::take(&mut self.look.stop_after);
        let alone = !self.tx.is_running() && !self.web.is_on() && self.tx_radio.station.is_some();
        let before = fx.len();
        if (released || alone) && !self.tx.is_running() && !self.web.is_on() {
            self.tx_release(fx);
        }
        let stopping = fx[before..]
            .iter()
            .any(|e| *e == Effect::Net(crate::web::NetCmd::Stop));
        if let Some(kind) = self.look.deferred.take() {
            if stopping {
                self.look.after_stop = Some(kind);
            } else {
                self.session_trigger(now, kind, fx);
            }
        }
    }

    fn session_trigger(&mut self, now: Millis, kind: TriggerKind, fx: &mut Vec<Effect>) {
        if kind == TriggerKind::WebMode {
            self.tx_web_home(now, fx);
        } else {
            self.tx_trigger(now, kind, fx);
        }
    }

    /// The row, the card and Home's mark follow the flow; a screen that shows them is drawn again.
    pub(super) fn update_shown(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(own) = self.look.own.as_ref() else {
            return;
        };
        let mut shown = UpdateShown::of(&own.flow, own.running.clone());
        if let Some(offer) = shown.offer.as_mut() {
            self.install_kept(&mut offer.source, &offer.version);
        }
        if self.device.update.as_ref() == Some(&shown) {
            return;
        }
        self.device.update = Some(shown);
        if matches!(
            self.screen,
            Screen::Home | Screen::Settings(_) | Screen::Update
        ) {
            self.render_if_ready(now, fx);
        }
    }
}
