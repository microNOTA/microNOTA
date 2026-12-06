// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The owner's update in the application: the question over the `UPDATE` card, the run
//! screen and its labels, the job handed to the executor, the join for a release, the buttons that are the owner's until the keeping (the
//! recording gesture and `STOP` halt the shared claim, a halt after the thread took the buttons is refused), and the toasts when the thread
//! ends. The thread itself is `crates/sim/tests/update_install_job.rs`; the sessions around it are `update_install.rs` there.

use super::device::{device, open_row};
use super::tx::joined;
use super::*;
use crate::app::UpdateCmd;
use crate::nav::Label;
use crate::update::flow::card::{CardOffer, CardReport, CardScan};
use crate::update::flow::install::{Ended, Failure, Stop};
use crate::update::flow::ports::{FetchError, Phase};
use crate::update::flow::start::{Busy, Missing};
use crate::update::flow::store::{LookStatus, StoredOffer, UpdState};
use crate::update::job::{InstallEnd, InstallJob, RunEvent, ScanDone, UpdateEvent, Want};
use crate::update::manifest::Relation;
use crate::update::version::Version;
use crate::view::{SettingKey, ToastKind};
use crate::web::NetCmd;

const UTC: i64 = 1_790_000_000;

fn v(major: u32, minor: u32) -> Version {
    Version::new(major, minor, 0)
}

fn state(release: bool) -> UpdState {
    UpdState {
        look: Some(UnixSecs::new(UTC - 600)),
        result: Some(LookStatus::Answered),
        offer: release.then(|| StoredOffer {
            version: v(0, 2),
            published: Some(UnixSecs::new(UTC - 86_400)),
            notes_url: None,
        }),
        ..UpdState::default()
    }
}

/// A device on 80 % with the `UPDATE` card open: a release 0.2.0 on offer, or the owner's file of 0.2.0.
fn card(release: bool) -> Rig {
    card_on(release, 1_950)
}

/// As [`card`], the first battery measurement being `sample` (half the cell's millivolts).
fn card_on(release: bool, sample: u16) -> Rig {
    let mut rig = device();
    rig.send(500, Event::BatterySamples(vec![sample; 21]));
    rig.app.set_update_state(state(release), v(0, 1), Some(1));
    if !release {
        let offer = CardOffer {
            version: v(0, 2),
            data_gen: 1,
            min_updater: 1,
            sha256: [3; 32],
            relation: Relation::Newer,
            failed: false,
        };
        let scanned = ScanDone {
            report: CardReport {
                scan: CardScan::Offered,
                writes: Vec::new(),
            },
            offer: Some(offer),
            previous: None,
        };
        rig.send(600, Event::Update(UpdateEvent::Scanned(Box::new(scanned))));
    }
    open_row(&mut rig, SettingKey::Update, 10_000);
    assert_eq!(rig.app.screen(), Screen::Update);
    rig
}

fn jobs(fx: &[Effect]) -> Vec<InstallJob> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Update(UpdateCmd::Install(job)) => Some((**job).clone()),
            _ => None,
        })
        .collect()
}

fn run_view(rig: &Rig) -> crate::view::UpdateRunView {
    match rig.view() {
        ViewModel::UpdateRun(view) => view,
        other => panic!("expected the run screen, got {other:?}"),
    }
}

fn toast(rig: &Rig) -> Option<ToastKind> {
    match rig.view() {
        ViewModel::Toast { toast, .. } => Some(toast.kind),
        _ => None,
    }
}

/// A short on the card, the question, YES after the guard: the run screen is on and the job went out (the card file needs no network).
fn confirmed(rig: &mut Rig, t: u64) -> Vec<Effect> {
    rig.short(Button::A, t);
    assert!(matches!(rig.view(), ViewModel::InstallDialog(_)));
    rig.short(Button::A, t + 2_000)
}

#[test]
fn the_question_names_the_version_and_yes_shows_the_run_and_hands_the_executor_the_job() {
    let mut rig = card(false);
    let fx = confirmed(&mut rig, 30_000);
    assert_eq!(rig.app.screen(), Screen::UpdateRun);
    let [job] = jobs(&fx).try_into().expect("one job");
    assert!(matches!(job.want, Want::Card(ref o) if o.version == v(0, 2)));
    assert_eq!(
        (job.running.clone(), job.updater, job.busy),
        (v(0, 1), Some(1), Busy::Idle)
    );
    let view = run_view(&rig);
    assert_eq!(
        (view.to, view.running, view.phase),
        (v(0, 2), v(0, 1), Phase::Idle)
    );
    assert_eq!(rig.app.rail(), crate::nav::Rail::Slim);
    let labels = rig.app.labels();
    assert_eq!(labels.a, [None, Some(Label::Rec)]);
    assert_eq!(labels.b, [Some(Label::Stop), None]);
}

#[test]
fn no_and_a_long_leave_the_question_and_nothing_starts() {
    for leave in [Button::B, Button::A] {
        let mut rig = card(false);
        rig.short(Button::A, 30_000);
        let fx = if leave == Button::B {
            rig.short(Button::B, 31_000)
        } else {
            rig.long(Button::A, 31_000)
        };
        assert_eq!(rig.app.screen(), Screen::Update, "{leave:?}");
        assert!(jobs(&fx).is_empty());
        assert!(!matches!(rig.view(), ViewModel::InstallDialog(_)));
    }
}

#[test]
fn a_yes_inside_the_guard_is_no_answer() {
    let mut rig = card(false);
    rig.short(Button::A, 30_000);
    let fx = rig.short(Button::A, 30_300);
    assert!(jobs(&fx).is_empty());
    assert!(matches!(rig.view(), ViewModel::InstallDialog(_)));
}

#[test]
fn a_missing_condition_is_a_toast_and_no_question_opens() {
    let mut rig = card_on(false, 1_650);
    let fx = rig.short(Button::A, 30_000);
    assert_eq!(
        toast(&rig),
        Some(ToastKind::UpdateMissing(Missing::Battery))
    );
    assert_eq!(rig.app.screen(), Screen::Update);
    assert!(jobs(&fx).is_empty());

    let mut rig = device();
    rig.send(500, Event::BatterySamples(vec![1_950; 21]));
    rig.app.set_update_state(state(false), v(0, 1), None);
    rig.send(
        600,
        Event::Update(UpdateEvent::Scanned(Box::new(ScanDone {
            report: CardReport {
                scan: CardScan::Offered,
                writes: Vec::new(),
            },
            offer: Some(CardOffer {
                version: v(0, 2),
                data_gen: 1,
                min_updater: 1,
                sha256: [3; 32],
                relation: Relation::Newer,
                failed: false,
            }),
            previous: None,
        }))),
    );
    open_row(&mut rig, SettingKey::Update, 10_000);
    rig.short(Button::A, 30_000);
    assert_eq!(toast(&rig), Some(ToastKind::UpdateMissing(Missing::Slot)));
}

#[test]
fn the_phases_and_the_tenths_the_thread_tells_reach_the_screen_and_the_labels_follow() {
    let mut rig = card(false);
    confirmed(&mut rig, 30_000);
    rig.send(
        34_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Downloading))),
    );
    let fx = rig.send(
        35_000,
        Event::Update(UpdateEvent::Run(RunEvent::Progress {
            done: 450,
            total: 1_000,
        })),
    );
    assert_eq!(Rig::renders(&fx), 1);
    let view = run_view(&rig);
    assert_eq!(
        (view.phase, view.done, view.total, view.segments()),
        (Phase::Downloading, 450, 1_000, 4)
    );
    assert_eq!(rig.app.labels().b, [Some(Label::Stop), None]);
    rig.send(
        36_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Keeping))),
    );
    assert_eq!(
        rig.app.labels(),
        crate::nav::Labels::NONE,
        "no gesture is labelled from the keeping on"
    );
    rig.send(
        37_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::HandingOver))),
    );
    assert_eq!(run_view(&rig).phase, Phase::HandingOver);
    rig.send(
        38_000,
        Event::Update(UpdateEvent::Installed(InstallEnd::Ended(Ended::HandedOver))),
    );
    assert_eq!(
        rig.app.screen(),
        Screen::UpdateRun,
        "the screen stays for the restart"
    );
}

/// the recording gesture halts the run first and starts the recording at once; the thread's pause is then nobody's news.
#[test]
fn the_recording_gesture_halts_the_run_and_starts_the_recording() {
    let mut rig = card(false);
    let fx = confirmed(&mut rig, 30_000);
    let claim = jobs(&fx)[0].claim.clone();
    rig.send(
        34_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Downloading))),
    );
    let fx = rig.long(Button::A, 36_000);
    assert!(claim.halted(), "the thread stops at its next poll");
    assert!(fx.contains(&Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    assert!(!claim.take(), "and cannot take the buttons afterwards");
    rig.send(
        40_000,
        Event::Update(UpdateEvent::Installed(InstallEnd::Ended(Ended::Paused(
            Stop::Recording,
        )))),
    );
    assert_ne!(rig.app.screen(), Screen::UpdateRun);
    assert_eq!(toast(&rig), None, "nothing over the recording");
}

#[test]
fn a_recording_the_device_refuses_withdraws_the_halt() {
    let mut rig = card(false);
    let fx = confirmed(&mut rig, 30_000);
    let claim = jobs(&fx)[0].claim.clone();
    rig.send(
        34_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Downloading))),
    );
    rig.send(35_000, Event::Store(StoreEvent::NoCard));
    rig.long(Button::A, 36_000);
    assert_eq!(rig.app.screen(), Screen::UpdateRun, "no recording started");
    assert!(!claim.halted(), "so the download goes on");
    assert!(claim.take());
}

/// The gap between the thread's last poll and the keeping: once the thread took the buttons the gesture is the update's to ignore.
#[test]
fn a_gesture_after_the_thread_took_the_buttons_is_ignored() {
    let mut rig = card(false);
    let fx = confirmed(&mut rig, 30_000);
    let claim = jobs(&fx)[0].claim.clone();
    rig.send(
        34_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Downloading))),
    );
    assert!(claim.take());
    let fx = rig.long(Button::A, 36_000);
    assert_eq!(rig.app.screen(), Screen::UpdateRun);
    assert!(!fx.contains(&Effect::Store(StoreCmd::BeginCapture)));
    rig.short(Button::B, 38_000);
    assert!(!claim.halted(), "STOP is refused the same way");
}

#[test]
fn stop_halts_the_download_and_the_pause_is_the_owners() {
    let mut rig = card(false);
    let fx = confirmed(&mut rig, 30_000);
    let claim = jobs(&fx)[0].claim.clone();
    rig.send(
        34_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Downloading))),
    );
    rig.short(Button::B, 36_000);
    assert!(claim.halted());
    assert_eq!(
        rig.app.screen(),
        Screen::UpdateRun,
        "it ends when the thread says so"
    );
    // a halt that ended a read is a cut connection to the thread
    rig.send(
        37_000,
        Event::Update(UpdateEvent::Installed(InstallEnd::Ended(Ended::Paused(
            Stop::Net(FetchError::Cut),
        )))),
    );
    assert_eq!(rig.app.screen(), Screen::Update);
    assert_eq!(toast(&rig), Some(ToastKind::UpdatePaused(Stop::Owner)));
}

#[test]
fn what_the_thread_could_not_do_is_said_over_the_card() {
    let ends = [
        (
            InstallEnd::Cannot(Missing::Room),
            ToastKind::UpdateMissing(Missing::Room),
        ),
        (
            InstallEnd::Ended(Ended::Paused(Stop::TimeUp)),
            ToastKind::UpdatePaused(Stop::TimeUp),
        ),
        (
            InstallEnd::Ended(Ended::Refused(crate::update::check::Refusal::BadSignature)),
            ToastKind::UpdateRefused {
                why: crate::update::check::Refusal::BadSignature,
                stays: v(0, 1),
            },
        ),
        (
            InstallEnd::Ended(Ended::Failed(Failure::Handover)),
            ToastKind::UpdateFailed {
                why: Failure::Handover,
                stays: v(0, 1),
            },
        ),
    ];
    for (end, expected) in ends {
        let mut rig = card(false);
        confirmed(&mut rig, 30_000);
        rig.send(34_000, Event::Update(UpdateEvent::Installed(end)));
        assert_eq!(rig.app.screen(), Screen::Update, "{expected:?}");
        assert_eq!(toast(&rig), Some(expected));
    }
}

/// a release is downloaded over the saved network: the join first (like Check now's), the job when the station is up.
#[test]
fn a_release_joins_first_and_the_job_goes_out_when_the_station_is_up() {
    let mut rig = card(true);
    let fx = confirmed(&mut rig, 30_000);
    assert!(jobs(&fx).is_empty(), "not before the network is there");
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Net(NetCmd::StartSync { .. }))),
        "{fx:?}"
    );
    assert_eq!(rig.app.screen(), Screen::UpdateRun);
    let fx = rig.send(36_000, Event::Net(joined()));
    let [job] = jobs(&fx).try_into().expect("one job");
    assert_eq!(job.want, Want::Release(v(0, 2)));
}

#[test]
fn stop_before_the_join_ended_gives_the_radio_back_and_starts_nothing() {
    let mut rig = card(true);
    confirmed(&mut rig, 30_000);
    let fx = rig.short(Button::B, 33_000);
    assert_eq!(rig.app.screen(), Screen::Update);
    assert!(fx.contains(&Effect::Net(NetCmd::Stop)), "{fx:?}");
    let fx = rig.send(36_000, Event::Net(NetEvent::Stopped));
    assert!(jobs(&fx).is_empty());
}

#[test]
fn a_join_that_fails_pauses_with_no_network_over_the_card() {
    let mut rig = card(true);
    confirmed(&mut rig, 30_000);
    rig.send(
        36_000,
        Event::Net(NetEvent::JoinFailed(crate::web::JoinError::NotFound)),
    );
    assert_eq!(rig.app.screen(), Screen::Update);
    assert_eq!(
        toast(&rig),
        Some(ToastKind::UpdatePaused(Stop::Net(FetchError::Unreachable)))
    );
}

/// A part kept by a pause is what `RESUME` offers, in this boot.
#[test]
fn a_kept_part_turns_start_into_resume() {
    let mut rig = card(true);
    confirmed(&mut rig, 30_000);
    rig.send(36_000, Event::Net(joined()));
    rig.send(
        37_000,
        Event::Update(UpdateEvent::Run(RunEvent::Phase(Phase::Downloading))),
    );
    rig.send(
        38_000,
        Event::Update(UpdateEvent::Run(RunEvent::Progress {
            done: 1_887_436,
            total: 4_587_520,
        })),
    );
    rig.send(
        39_000,
        Event::Update(UpdateEvent::Installed(InstallEnd::Ended(Ended::Paused(
            Stop::Net(FetchError::Cut),
        )))),
    );
    assert_eq!(rig.app.screen(), Screen::Update);
    assert_eq!(rig.app.labels().a, [Some(Label::Resume), Some(Label::Back)]);
}
