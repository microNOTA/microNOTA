// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's look and card scan in the `World`: the application's `Effect::UpdateLook` runs the job over
//! `releases` (the fake GitHub) and answers `UpdateEvent::Looked` after `LOOK_TIME` of virtual time, holding one TLS client meanwhile (so
//! `tls.overlaps()` and `tls.stopped_under()` tell a look beside another client or a radio stopped under it); `UpdateScan` answers with
//! `update_card` (the file on the card as the check found it, none by default); `UpdateWrite` goes to `upd_kv`. `update_run` (A's
//! version) switches the sim from the picture (`World.update`) to the real update state: `start` hands the application `upd.*` as `upd_kv` holds them.

use std::collections::VecDeque;

use nota_core::app::{Effect, TrialStep, UpdateCmd};
use nota_core::params::K_DATA_GEN;
use nota_core::update::flow::card::{CardReport, CardScan};
use nota_core::update::flow::claim::Claim;
use nota_core::update::flow::install::{Ended, Stop};
use nota_core::update::flow::ports::Phase;
use nota_core::update::flow::trial::BootPorts;
use nota_core::update::flow::Moment;
use nota_core::update::job::{
    InstallEnd, InstallJob, LookJob, RunEvent, ScanDone, ScanJob, UpdateEvent, Want,
};
use nota_core::Millis;

use nota_storage::memvfs::MemVfs;
use nota_storage::updfiles::UpdFiles;

use super::{Event, World};
use crate::fetch::FakeWatch;

/// What a look takes on the virtual clock by default: the join is the net's, this is the list and a manifest.
pub(super) const LOOK_TIME: Millis = Millis::new(1_500);
/// What a scan of the card file takes.
const SCAN_TIME: Millis = Millis::new(2_000);

/// One job the application handed out, for a test to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateJobLog {
    Look(Moment),
    Scan,
    /// An install: what was wanted and the claim the application shares with the thread.
    Install(Want, Claim),
}

/// What the install thread of the simulation does once the application started it: tells these events, spaced `step` apart in virtual
/// time, then ends. A halt on the claim before an event stops the run there (`Paused(Recording)`), as the thread's next poll would.
#[derive(Debug, Clone)]
pub struct InstallScript {
    pub events: Vec<RunEvent>,
    pub end: InstallEnd,
    pub step: Millis,
}

impl Default for InstallScript {
    fn default() -> InstallScript {
        InstallScript {
            events: vec![
                RunEvent::Phase(Phase::Downloading),
                RunEvent::Progress {
                    done: 100,
                    total: 1_000,
                },
                RunEvent::Phase(Phase::Checking),
                RunEvent::Phase(Phase::Keeping),
                RunEvent::Phase(Phase::HandingOver),
            ],
            end: InstallEnd::Ended(Ended::HandedOver),
            step: Millis::new(1_000),
        }
    }
}

impl World {
    /// Runs an update effect.
    pub(super) fn update_effect(&mut self, effect: Effect) {
        match effect {
            Effect::Update(UpdateCmd::Install(job)) => self.update_install(*job),
            Effect::Update(UpdateCmd::Trial(step)) => self.update_trial(step),
            Effect::UpdateLook(job) => self.update_look(*job),
            Effect::UpdateScan(job) => self.update_scan(*job),
            Effect::UpdateWrite(writes) => {
                for write in writes {
                    // a lost write is the NVS's fault; the application goes on with what it knows
                    let _ = write.commit(&mut self.upd_kv.clone());
                }
            }
            _ => {}
        }
    }

    /// The executor's trial step: the card's files and `trial_hw` as ports; a card that is out reads as a card with nothing on it.
    fn update_trial(&mut self, step: TrialStep) {
        let card = if self.store.present {
            self.store.card.clone()
        } else {
            MemVfs::new()
        };
        let (mut files, mut rollback, mut watch) =
            (UpdFiles::new(card), self.trial_hw.clone(), FakeWatch::new());
        let mut ports = BootPorts {
            files: &mut files,
            rollback: &mut rollback,
            watch: &mut watch,
        };
        let fx = self
            .app
            .update_trial(self.now(), step, &mut ports, K_DATA_GEN);
        self.execute(fx);
    }

    fn update_look(&mut self, job: LookJob) {
        self.update_jobs.push(UpdateJobLog::Look(job.moment));
        self.tls.open();
        let done = job.run(&mut self.releases.clone());
        let at = self.now().saturating_add(self.look_time);
        self.schedule(at, Event::Update(UpdateEvent::Looked(Box::new(done))));
    }

    fn update_scan(&mut self, job: ScanJob) {
        self.update_jobs.push(UpdateJobLog::Scan);
        let mut done = match self.update_card.clone() {
            Some(offer) => ScanDone {
                report: CardReport {
                    scan: CardScan::Offered,
                    writes: Vec::new(),
                },
                offer: Some(offer),
                previous: None,
            },
            None => job.absent(),
        };
        done.previous.clone_from(&self.update_previous);
        let at = self.now().saturating_add(SCAN_TIME);
        self.schedule(at, Event::Update(UpdateEvent::Scanned(Box::new(done))));
    }
}

/// The script being played for one install.
#[derive(Debug)]
pub(super) struct InstallPlay {
    claim: Claim,
    rest: VecDeque<RunEvent>,
    end: InstallEnd,
    step: Millis,
}

impl World {
    /// The install thread: it holds a TLS client for a download and plays the script one event at a time, asking the claim before each, as
    /// the thread polls before every read: a halt ends the run as `Paused(Recording)`, and the keeping `take`s the buttons or ends the same way.
    fn update_install(&mut self, job: InstallJob) {
        self.update_jobs
            .push(UpdateJobLog::Install(job.want.clone(), job.claim.clone()));
        if job.want.needs_network() {
            self.tls.open();
            self.install_client = true;
        }
        let script = self.install_script.clone();
        self.install_play = Some(InstallPlay {
            claim: job.claim,
            rest: script.events.into(),
            end: script.end,
            step: script.step,
        });
        self.install_next();
    }

    /// Schedules the script's next event (or its end), once the previous one was delivered.
    pub(super) fn install_next(&mut self) {
        let now = self.now();
        let Some(play) = self.install_play.as_mut() else {
            return;
        };
        let at = now.saturating_add(play.step);
        let stopped = Event::Update(UpdateEvent::Installed(InstallEnd::Ended(Ended::Paused(
            Stop::Recording,
        ))));
        let event = match play.rest.pop_front() {
            Some(RunEvent::Phase(Phase::Keeping)) if !play.claim.take() => stopped,
            Some(_) if play.claim.halted() => stopped,
            Some(event) => Event::Update(UpdateEvent::Run(event)),
            None => Event::Update(UpdateEvent::Installed(play.end)),
        };
        if matches!(event, Event::Update(UpdateEvent::Installed(_))) {
            self.install_play = None;
        }
        self.schedule(at, event);
    }
}
