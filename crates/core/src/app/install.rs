// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The owner's update in the application: A short on the
//! `UPDATE` card checks the conditions that need no card read (a missing one is a toast, nothing opens), asks `Install 0.2.0 now?`
//! and, on YES, shows the run screen (`Screen::UpdateRun`, not on the path) and hands the executor an `InstallJob` once the network is
//! there. The page's start (`WebEvent::UpdateStart`) is the same path. **The run follows the look's rule** (`app/look.rs`): a session
//! that runs, a look or Check now's join make it wait; the join is the saved networks' (the hotspot has no way to a release; web mode's
//! station is used as it is and stays); a session trigger that comes while the thread runs waits, and the radio goes down only after
//! the thread's answer. A kept version or the owner's file needs no radio.
//!
//! **Who has the buttons.** The job's `Claim` is the one word the application and the thread share: A long (the recording
//! gesture) and B short (`STOP`) `halt` it before the keeping, which the download sees at its next poll (a blocked read within about a
//! second); the thread's `take` for the keeping fails after a halt, so a restart never cuts a recording. From the keeping on no gesture
//! is labelled and a halt is refused. A stop that `halt` caused ends as `Paused(Recording)` or `Paused(Net(Cut))`: the application
//! knows which gesture asked and shows `Stop::Recording` (nothing, over the recording) or `Stop::Owner`.
//!
//! **The lock.** `Screen::UpdateRun` is not among the screens a closed lock lets stand, and a start on a closed lock is refused
//! (`Unavailable`), so a run never shows the lock screen over itself; once unlocked a boot stays unlocked.

use super::{App, Effect, Screen, UpdateCmd};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::DialogKind;
use crate::params::P_DIALOG_GUARD;
use crate::time::Millis;
use crate::update::flow::claim::Claim;
use crate::update::flow::install::{Ended, Stop};
use crate::update::flow::ports::{FetchError, Phase};
use crate::update::flow::start::{can_start, Busy, Facts, Missing};
use crate::update::job::{InstallEnd, InstallJob, Pick, RunEvent, Want};
use crate::update::shown::Source;
use crate::update::version::Version;
use crate::view::{InstallDialogView, PlayState, ToastKind, UpdateRunView, ViewModel};
use crate::web::{Ticket, WebReply, WebState};

/// Where an install stands in the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// Shown, but the network or the session in the way: nothing runs.
    Waiting,
    /// The join for the download is under way (Check now's join).
    Joining,
    /// The thread runs.
    Running,
}

/// How a halt was asked for, to name the pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Halt {
    Recording,
    Owner,
}

#[derive(Debug)]
struct Run {
    want: Want,
    to: Version,
    claim: Claim,
    stage: Stage,
    phase: Phase,
    done: u64,
    total: u64,
    halt: Option<Halt>,
}

/// A download that stopped with its part kept: the card says `RESUME`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    version: Version,
    have: u64,
    size: u64,
}

/// What the application keeps of the owner's update.
#[derive(Debug, Default)]
pub(super) struct InstallFlow {
    /// The question on show.
    asking: Option<(Want, Version)>,
    run: Option<Run>,
    kept: Option<Kept>,
}

impl InstallFlow {
    /// A run is on show or waiting.
    pub(super) fn active(&self) -> bool {
        self.run.is_some()
    }
}

/// Why a start is not possible now, for the device's toast and the page's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallBlock {
    Missing(Missing),
    /// The hotspot (or no saved network) has no way to a release.
    NoNetwork,
    /// An update is under way.
    Busy,
    /// Locked, no update state, or the file or kept version is gone.
    Unavailable,
}

impl App {
    fn install_busy_kind(&self) -> Busy {
        if self.rec.is_some() || self.is_recording_screen() {
            Busy::Recording
        } else if self.play_state() == PlayState::Playing {
            Busy::Playing
        } else {
            Busy::Idle
        }
    }

    /// The update's conditions as far as the application can tell: the card's room is the thread's to read (`card_free` is unknown here).
    fn install_facts(&self) -> Facts {
        Facts {
            card_free: Some(u64::MAX),
            battery: self.battery.reading(),
            usb: false,
            busy: self.install_busy_kind(),
            updater_slot: self.update_parts().is_some_and(|p| p.updater.is_some()),
        }
    }

    fn hotspot(&self) -> bool {
        matches!(
            self.web.state(),
            WebState::Hotspot(_) | WebState::SetupJoining
        )
    }

    /// What `pick` means on this device now, or why it cannot start (the page's pick reads this without starting anything).
    pub fn install_check(&self, pick: &Pick) -> Result<Want, InstallBlock> {
        if self.locked() || self.update_parts().is_none() {
            return Err(InstallBlock::Unavailable);
        }
        if self.install.run.is_some() {
            return Err(InstallBlock::Busy);
        }
        let want = self.install_want(pick).ok_or(InstallBlock::Unavailable)?;
        if want.needs_network() && (self.hotspot() || self.no_way_to_a_network()) {
            return Err(InstallBlock::NoNetwork);
        }
        can_start(&self.install_facts(), Ok(())).map_err(InstallBlock::Missing)?;
        Ok(want)
    }

    fn no_way_to_a_network(&self) -> bool {
        self.tx_radio.station.is_none() && self.networks.is_empty()
    }

    fn install_want(&self, pick: &Pick) -> Option<Want> {
        let parts = self.update_parts()?;
        match pick {
            Pick::Release(version) => Some(Want::Release(version.clone())),
            Pick::Card => parts.flow.offers(parts.running).card.map(Want::Card),
            Pick::Previous => parts.previous.is_some().then_some(Want::Previous),
        }
    }

    /// The offer of the `UPDATE` card as a pick.
    fn offered_pick(&self) -> Option<(Pick, Version)> {
        let offer = self.device.update.as_ref()?.offer.as_ref()?;
        let pick = match offer.source {
            Source::CardFile => Pick::Card,
            Source::Release { .. } | Source::Paused { .. } => Pick::Release(offer.version.clone()),
        };
        Some((pick, offer.version.clone()))
    }

    /// A short on the `UPDATE` card: a missing condition is a toast, else the question opens over the card.
    pub(super) fn install_ask(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some((pick, version)) = self.offered_pick() else {
            return;
        };
        match self.install_check(&pick) {
            Ok(want) => {
                self.install.asking = Some((want, version));
                let under = Box::new(self.path.current().clone());
                let kind = DialogKind::Install;
                self.enter_with(now, Screen::Dialog { kind, under }, false, fx);
                fx.push(Effect::Render);
            }
            Err(block) => self.install_blocked(now, block, fx),
        }
    }

    fn install_blocked(&mut self, now: Millis, block: InstallBlock, fx: &mut Vec<Effect>) {
        match block {
            InstallBlock::Missing(missing) => {
                self.show_toast(now, ToastKind::UpdateMissing(missing), fx);
            }
            InstallBlock::NoNetwork => {
                let why = Stop::Net(FetchError::Unreachable);
                self.show_toast(now, ToastKind::UpdatePaused(why), fx);
            }
            InstallBlock::Busy | InstallBlock::Unavailable => {}
        }
    }

    /// The presses on the question: YES after the guard, NO and A long at once.
    pub(super) fn install_dialog_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        fx: &mut Vec<Effect>,
    ) {
        let guarded = gesture.pressed_at.saturating_since(self.entered) >= P_DIALOG_GUARD;
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) if guarded => {
                self.timers.remove(super::Timer::Dialog);
                let Some((want, to)) = self.install.asking.take() else {
                    return self.cancel_dialog(now, fx);
                };
                self.install_begin(now, want, to, fx);
            }
            (Target::B, GestureKind::Short) | (Target::A, GestureKind::Long) => {
                self.install.asking = None;
                self.cancel_dialog(now, fx);
            }
            _ => {}
        }
    }

    /// The question's view: the version, over the card it was opened from.
    pub(super) fn install_dialog_view(&self, under: ViewModel) -> Option<ViewModel> {
        let (_, version) = self.install.asking.as_ref()?;
        Some(ViewModel::InstallDialog(InstallDialogView {
            version: version.clone(),
            under: Box::new(under),
        }))
    }

    /// The owner confirmed: the run screen shows and the thread starts when the way is clear.
    fn install_begin(&mut self, now: Millis, want: Want, to: Version, fx: &mut Vec<Effect>) {
        self.install.run = Some(Run {
            want,
            to,
            claim: Claim::new(),
            stage: Stage::Waiting,
            phase: Phase::Idle,
            done: 0,
            total: 0,
            halt: None,
        });
        self.enter_with(now, Screen::UpdateRun, true, fx);
        fx.push(Effect::Render);
        self.install_settle(now, fx);
    }

    /// The page's start: the same checks again, then the same path. `Saved` means the run began (it may wait for a session).
    pub(super) fn page_update_start(
        &mut self,
        now: Millis,
        ticket: Ticket,
        pick: Pick,
        fx: &mut Vec<Effect>,
    ) {
        let started = self.install_check(&pick).ok().and_then(|want| {
            let to = self.install_version(&want)?;
            Some((want, to))
        });
        let reply = match started {
            Some((want, to)) => {
                self.install_begin(now, want, to, fx);
                WebReply::Saved
            }
            None => WebReply::Failed,
        };
        fx.push(Effect::WebReply(ticket, reply));
    }

    /// The version a pick installs: the release's, the card file's, or the kept one.
    fn install_version(&self, want: &Want) -> Option<Version> {
        match want {
            Want::Release(version) => Some(version.clone()),
            Want::Card(offer) => Some(offer.version.clone()),
            Want::Previous => self.update_parts()?.previous.cloned(),
        }
    }

    /// Runs at the end of every event: a waiting run starts when nothing is in its way; a run screen without a run is left.
    pub(super) fn install_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(run) = self.install.run.as_ref() else {
            if self.screen == Screen::UpdateRun {
                self.show_current(now, fx);
            }
            return;
        };
        if run.stage != Stage::Waiting {
            return;
        }
        if !run.want.needs_network() {
            if !self.look.running() {
                self.install_run(now, fx);
            }
            return;
        }
        if self.tx.is_running() || self.look.running() || self.look.check_pending() {
            return;
        }
        if self.hotspot() || self.no_way_to_a_network() {
            return self.install_over(now, Some(Stop::Net(FetchError::Unreachable)), fx);
        }
        if self.tx_radio.station.is_some() {
            self.install_run(now, fx);
        } else {
            self.tx_join(fx);
            self.look.join_for_install();
            if let Some(run) = self.install.run.as_mut() {
                run.stage = Stage::Joining;
            }
        }
    }

    /// The join Check's machinery made is for the install: the station is up.
    pub(super) fn install_joined(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Some(run) = self.install.run.as_mut() {
            run.stage = Stage::Waiting;
        }
        self.install_settle(now, fx);
    }

    /// The join failed or the radio stopped under it.
    pub(super) fn install_join_failed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self
            .install
            .run
            .as_ref()
            .is_some_and(|r| r.stage == Stage::Joining)
        {
            self.install_over(now, Some(Stop::Net(FetchError::Unreachable)), fx);
        }
    }

    fn install_job(&self, run: &Run) -> Option<Box<InstallJob>> {
        let parts = self.update_parts()?;
        Some(Box::new(InstallJob {
            want: run.want.clone(),
            running: parts.running.clone(),
            updater: parts.updater,
            data_gen: parts.flow.state().data_gen,
            battery: self.battery.reading(),
            busy: self.install_busy_kind(),
            claim: run.claim.clone(),
        }))
    }

    fn install_run(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let job = self
            .install
            .run
            .as_ref()
            .and_then(|run| self.install_job(run));
        let Some(job) = job else {
            return self.install_over(now, None, fx);
        };
        if let Some(run) = self.install.run.as_mut() {
            run.stage = Stage::Running;
        }
        self.look.run_install();
        fx.push(Effect::Update(UpdateCmd::Install(job)));
    }

    /// The run ends without a thread (or after its answer was taken): back to the card, with `stop` as the toast's reason.
    fn install_over(&mut self, now: Millis, stop: Option<Stop>, fx: &mut Vec<Effect>) {
        let joining = self
            .install
            .run
            .as_ref()
            .is_some_and(|r| r.stage == Stage::Joining);
        self.install.run = None;
        if joining {
            self.look.cancel_join();
            self.tx_release(fx);
        }
        self.install_leave(now, fx);
        if let Some(stop) = stop {
            self.show_toast(now, ToastKind::UpdatePaused(stop), fx);
        }
    }

    fn install_leave(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen == Screen::UpdateRun {
            self.show_current(now, fx);
        }
    }

    // --- the buttons of the run screen -------------------------------------------------------

    /// A long is the recording gesture, B short is the owner's stop; both labelled only before the keeping.
    pub(super) fn install_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some(stage) = self.install.run.as_ref().map(|r| r.stage) else {
            return;
        };
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Long) if stage == Stage::Running => {
                self.install_halt_for_recording(now, fx);
            }
            (Target::A, GestureKind::Long) => {
                self.install_over(now, None, fx);
                self.start_capture(now, fx);
            }
            (Target::B, GestureKind::Short) if stage == Stage::Running => {
                if let Some(run) = self.install.run.as_mut() {
                    if run.claim.halt() {
                        run.halt = Some(Halt::Owner);
                    }
                }
            }
            (Target::B, GestureKind::Short) => self.install_over(now, None, fx),
            _ => {}
        }
    }

    /// The halt comes before the recording starts, so the thread cannot take the buttons in the gap; a recording the device refuses
    /// withdraws it.
    fn install_halt_for_recording(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(run) = self.install.run.as_mut() else {
            return;
        };
        if !run.claim.halt() {
            return;
        }
        let before = run.halt.replace(Halt::Recording);
        if !self.begin_capture(now, fx) {
            if let Some(run) = self.install.run.as_mut() {
                run.halt = before;
                if before.is_none() {
                    run.claim.resume();
                }
            }
        }
    }

    // --- what the thread tells -------------------------------------------------------------

    pub(super) fn on_install_run(&mut self, now: Millis, event: RunEvent, fx: &mut Vec<Effect>) {
        let Some(run) = self.install.run.as_mut() else {
            return;
        };
        match event {
            RunEvent::Phase(phase) => run.phase = phase,
            RunEvent::Progress { done, total } => {
                run.done = done;
                run.total = total;
            }
        }
        if self.screen == Screen::UpdateRun {
            self.render_if_ready(now, fx);
        }
    }

    /// The thread has ended: the toast says why when A runs on; a hand-over leaves the screen as it is for the restart.
    pub(super) fn on_installed(&mut self, now: Millis, end: InstallEnd, fx: &mut Vec<Effect>) {
        self.look.install_ended();
        let Some(run) = self.install.run.take() else {
            return self.look_ended(now, fx);
        };
        let stays = self.update_parts().map(|p| p.running.clone());
        let toast = match (end, stays) {
            (InstallEnd::Ended(Ended::HandedOver), _) => {
                self.install.run = Some(Run {
                    phase: Phase::HandingOver,
                    ..run
                });
                return self.look_ended(now, fx);
            }
            (InstallEnd::Cannot(missing), _) => Some(ToastKind::UpdateMissing(missing)),
            (InstallEnd::Ended(Ended::Paused(stop)), _) => {
                self.install.kept = Kept::of(&run, stop);
                self.update_shown(now, fx);
                paused_toast(&run, stop)
            }
            (InstallEnd::Ended(Ended::Refused(why)), Some(stays)) => {
                Some(ToastKind::UpdateRefused { why, stays })
            }
            (InstallEnd::Ended(Ended::Failed(why)), Some(stays)) => {
                Some(ToastKind::UpdateFailed { why, stays })
            }
            _ => None,
        };
        self.install_leave(now, fx);
        if let Some(kind) = toast {
            if !self.quiet_screen() {
                self.show_toast(now, kind, fx);
            }
        }
        self.look_ended(now, fx);
    }

    /// The `UPDATE` card's offer with a kept part marked.
    pub(super) fn install_kept(&self, source: &mut Source, version: &Version) {
        if let Some(kept) = self.install.kept.as_ref().filter(|k| k.version == *version) {
            if matches!(source, Source::Release { .. }) {
                *source = Source::Paused {
                    have: kept.have,
                    size: kept.size,
                };
            }
        }
    }

    /// The run screen's view.
    pub(super) fn install_view(&self) -> Option<UpdateRunView> {
        let run = self.install.run.as_ref()?;
        let parts = self.update_parts()?;
        Some(UpdateRunView {
            phase: run.phase,
            to: run.to.clone(),
            running: parts.running.clone(),
            done: run.done,
            total: run.total,
            battery: self.shown_battery(),
            glyph: Default::default(),
        })
    }

    /// The owner's install is on the way (waiting, joining or running): it needs the card and the radio.
    pub(super) fn install_running(&self) -> bool {
        self.install.run.is_some()
    }

    /// The phase the labels depend on.
    pub(super) fn install_phase(&self) -> Option<Phase> {
        if self.screen != Screen::UpdateRun {
            return None;
        }
        self.install.run.as_ref().map(|r| r.phase)
    }
}

impl Kept {
    fn of(run: &Run, stop: Stop) -> Option<Kept> {
        (run.want.needs_network()
            && run.done > 0
            && !matches!(stop, Stop::Net(FetchError::Refused)))
        .then(|| Kept {
            version: run.to.clone(),
            have: run.done,
            size: run.total,
        })
    }
}

/// The pause as the owner caused it: a halt that ended the read is the gesture, whichever way the thread saw it.
fn paused_toast(run: &Run, stop: Stop) -> Option<ToastKind> {
    let stop = match (run.halt, stop) {
        (Some(Halt::Recording), Stop::Recording | Stop::Net(FetchError::Cut)) => {
            return None;
        }
        (Some(Halt::Owner), Stop::Recording | Stop::Net(FetchError::Cut)) => Stop::Owner,
        _ => stop,
    };
    Some(ToastKind::UpdatePaused(stop))
}
