// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The trial and the healthy start of a new A, and a finished plan's notice: `Flow::begin_boot` reads
//! `PLAN.TXT` and A's slot at every start; a slot on trial arms the one-shot restart at `P_UPD_HEALTHY` and the device does not sleep
//! (`may_sleep`) or answer other buttons (`Phase::Trial`) until `healthy_start` (Home drawn, the card mounted, the settings read): it marks
//! the slot valid, cancels the timer, deletes `NEW.BIN`, writes `done|ok`, raises `upd.gen` and returns "Updated to Y" once. A plan that says
//! `failed:X` (B put the previous version back) is shown once as "Update to X failed, back on Y", X goes to `upd.fail`, the plan is removed.
//! **A plan at `trial-*` with a valid slot** (A validated itself and the power went before the line was finished) is finished at the start;
//! any other plan seen by a valid A is stale and removed. A `done|ok` line is removed quietly (its notice was the healthy start's).

use super::super::plan::{Outcome, Plan, Step};
use super::super::version::Version;
use super::ports::{Part, Phase, Rollback, Staging, Watch};
use super::store::Write;
use super::Flow;
use crate::params::P_UPD_HEALTHY;

/// What the owner is told once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// "Updated to Y".
    Updated(Version),
    /// "Update to X failed, back on Y".
    Failed { failed: Version, back_on: Version },
}

/// The ports of a start.
pub struct BootPorts<'a> {
    pub files: &'a mut dyn Staging,
    pub rollback: &'a mut dyn Rollback,
    pub watch: &'a mut dyn Watch,
}

/// A new A on trial; its plan when `PLAN.TXT` names this very version.
#[derive(Debug, Clone)]
pub(super) struct Trial {
    plan: Option<Plan>,
}

/// What `begin_boot` found: a notice to show now and the NVS writes to store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Begun {
    pub notice: Option<Notice>,
    pub writes: Vec<Write>,
}

/// What `healthy_start` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Healthy {
    /// The slot is valid (a refused mark leaves the trial running, and the timer ends it in B).
    pub valid: bool,
    pub notice: Option<Notice>,
    pub writes: Vec<Write>,
}

impl Flow {
    /// The slot is on trial and has not reached its healthy start: no sleep, and the buttons are the update's.
    pub fn trial_pending(&self) -> bool {
        self.trial.is_some()
    }

    pub fn may_sleep(&self) -> bool {
        self.trial.is_none()
    }

    /// First thing at a start of A, after the card is readable: the trial's timer and the plan's leftovers.
    pub fn begin_boot(&mut self, ports: &mut BootPorts<'_>, running: &Version) -> Begun {
        self.trial = None;
        let plan = match ports.files.read_plan() {
            Ok(Some(bytes)) => Plan::decode(&bytes).ok(),
            _ => None,
        };
        let mut begun = Begun::default();
        // An unreadable slot counts as a trial: the timer is harmless on a valid one, and a missing one is not.
        let pending = ports.rollback.pending().unwrap_or(true);
        let plan = match plan {
            Some(plan) if plan.step == Step::Done => {
                self.done(&plan, running, ports.files, &mut begun);
                None
            }
            other => other,
        };
        if pending {
            let own = plan.filter(|p| ours(p, running));
            self.trial = Some(Trial { plan: own });
            ports.rollback.arm_restart(P_UPD_HEALTHY);
            ports.watch.phase(Phase::Trial);
        } else if let Some(plan) = plan {
            if ours(&plan, running) {
                let (writes, notice) = self.finish(&plan, running, ports.files);
                begun.writes.extend(writes);
                begun.notice = notice;
            } else {
                let _ = ports.files.remove_plan();
            }
        }
        begun
    }

    /// Home is drawn, the card is mounted, the settings are read. Safe to call at every start: without a trial it only raises
    /// `upd.gen` to `data_gen`, the generation this build runs.
    pub fn healthy_start(
        &mut self,
        ports: &mut BootPorts<'_>,
        running: &Version,
        data_gen: u32,
    ) -> Healthy {
        let mut healthy = Healthy {
            valid: true,
            notice: None,
            writes: Vec::new(),
        };
        if let Some(trial) = self.trial.take() {
            if ports.rollback.mark_valid().is_err() {
                self.trial = Some(trial);
                healthy.valid = false;
                return healthy;
            }
            ports.rollback.cancel_restart();
            ports.watch.phase(Phase::Idle);
            if let Some(plan) = trial.plan {
                let (writes, notice) = self.finish(&plan, running, ports.files);
                healthy.writes = writes;
                healthy.notice = notice;
            }
        }
        if let Some(write) = self.state.raise_gen(data_gen) {
            self.state.apply(&write);
            healthy.writes.push(write);
        }
        healthy
    }

    /// A finished plan: `ok` goes quietly, `failed:X` is shown once.
    fn done(&mut self, plan: &Plan, running: &Version, files: &mut dyn Staging, begun: &mut Begun) {
        if let Outcome::Failed(failed) = &plan.outcome {
            begun.writes.extend(self.fail(failed));
            begun.notice = Some(Notice::Failed {
                failed: failed.clone(),
                back_on: running.clone(),
            });
        }
        let _ = files.remove_plan();
    }

    /// The trial ended well or badly and A is the proof: what is left to do, in order. A cut anywhere leaves a plan at
    /// `trial-*` with a valid slot, which the next start finishes again.
    fn finish(
        &mut self,
        plan: &Plan,
        running: &Version,
        files: &mut dyn Staging,
    ) -> (Vec<Write>, Option<Notice>) {
        match (plan.step, &plan.outcome) {
            (Step::TrialNew, Outcome::Ok) => {
                let _ = files.remove(Part::New);
                let _ = files.write_plan(&plan.with(Step::Done, 0).encode());
                (Vec::new(), Some(Notice::Updated(running.clone())))
            }
            (_, Outcome::Failed(failed)) => {
                let writes = self.fail(failed);
                let _ = files.remove_plan();
                let notice = Notice::Failed {
                    failed: failed.clone(),
                    back_on: running.clone(),
                };
                (writes, Some(notice))
            }
            _ => {
                let _ = files.remove_plan();
                (Vec::new(), None)
            }
        }
    }

    /// X failed: B already added it to `upd.fail`, so nothing is written again.
    fn fail(&mut self, failed: &Version) -> Vec<Write> {
        if self.state.failed.contains(failed) {
            return Vec::new();
        }
        self.mark_failed(failed.clone())
    }
}

/// Whether a trial's plan is about the version that runs.
fn ours(plan: &Plan, running: &Version) -> bool {
    match plan.step {
        Step::TrialNew => plan.new == *running,
        Step::TrialOld => plan.old == *running,
        _ => false,
    }
}
