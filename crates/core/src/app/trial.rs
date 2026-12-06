// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The new A's trial in the application: the application owns the `Flow`, so it asks for the two
//! steps and the executor runs them over the card's files and the slot (`Effect::Update(UpdateCmd::Trial)`, `App::update_trial`). **Boot** goes
//! out with the first answer of the card (readable or not; once more when the first was a missing card): the plan's leftovers are dealt with and
//! a slot on trial arms the restart at `P_UPD_HEALTHY`. **Healthy** goes out once Home (or the lock screen, which a locked device shows
//! instead) was drawn and the card is mounted; the settings are read before the application starts. **While the trial is pending** the idle sleep
//! does not run (a deep-sleep wake would start the same A again, still on trial) and the buttons are dropped: the start is about the screens only.
//! The notice ("Updated to Y", "Update to X failed, back on Y") is shown once, over Home.

use super::{same_picture, App, Effect, Screen, TrialStep, UpdateCmd};
use crate::time::Millis;
use crate::update::flow::trial::{BootPorts, Notice};
use crate::view::ToastKind;

/// What `Boot` has seen of the card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Seen {
    #[default]
    Nothing,
    /// The first answer was "no card": the plan could not be read.
    NoCard,
    Card,
}

/// Where the start stands on the trial.
#[derive(Debug, Default)]
pub(super) struct Ask {
    seen: Seen,
    /// The frame of Home (or of the lock screen) is on the panel.
    drawn: bool,
    /// `Healthy` went out.
    healthy: bool,
    notice: Option<Notice>,
}

impl App {
    /// The first list of the boot answered (`readable`) or found no card.
    pub(super) fn trial_card(&mut self, readable: bool, fx: &mut Vec<Effect>) {
        let seen = match (self.look.trial.seen, readable) {
            (Seen::Card, _) | (Seen::NoCard, false) => return,
            (_, true) => Seen::Card,
            (_, false) => Seen::NoCard,
        };
        self.look.trial.seen = seen;
        if self.look.has_update() {
            fx.push(Effect::Update(UpdateCmd::Trial(TrialStep::Boot)));
        }
    }

    /// The panel finished a frame: the one on show is Home's or the lock screen's.
    pub(super) fn trial_frame_done(&mut self) {
        if matches!(self.screen, Screen::Home | Screen::Locked)
            && same_picture(&self.drawn, &self.screen)
        {
            self.look.trial.drawn = true;
        }
    }

    /// After every event: the healthy start when Home was drawn and the card is mounted; the notice when Home is on show.
    pub(super) fn trial_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let ask = &self.look.trial;
        if ask.seen == Seen::Card && ask.drawn && !ask.healthy && self.card_ok {
            self.look.trial.healthy = true;
            if self.look.has_update() {
                fx.push(Effect::Update(UpdateCmd::Trial(TrialStep::Healthy)));
            }
        }
        self.trial_notice(now, fx);
    }

    /// The slot is on trial and has not proved itself.
    pub(super) fn trial_pending(&self) -> bool {
        self.look.trial_pending()
    }

    fn trial_notice(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen != Screen::Home || self.pending_list {
            return;
        }
        if let Some(notice) = self.look.trial.notice.take() {
            self.show_toast(now, ToastKind::UpdateNotice(notice), fx);
        }
    }

    /// The executor ran a step of the trial over its ports (`data_gen` is the generation this build runs): the writes to store, the notice
    /// and the idle sleep that was held back come back as effects.
    pub fn update_trial(
        &mut self,
        now: Millis,
        step: TrialStep,
        ports: &mut BootPorts<'_>,
        data_gen: u32,
    ) -> Vec<Effect> {
        let mut fx = Vec::new();
        let Some((flow, running)) = self.look.trial_flow() else {
            return fx;
        };
        let held = flow.trial_pending();
        let (notice, writes, valid) = match step {
            TrialStep::Boot => {
                let begun = flow.begin_boot(ports, running);
                (begun.notice, begun.writes, false)
            }
            TrialStep::Healthy => {
                let healthy = flow.healthy_start(ports, running, data_gen);
                (healthy.notice, healthy.writes, healthy.valid)
            }
        };
        if !writes.is_empty() {
            fx.push(Effect::UpdateWrite(writes));
        }
        if notice.is_some() {
            self.look.trial.notice = notice;
        }
        self.update_shown(now, &mut fx);
        if held && valid {
            self.rearm_idle(now);
        }
        self.trial_notice(now, &mut fx);
        fx
    }
}
