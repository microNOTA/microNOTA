// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's jobs: a look that ran on a copy of the state is taken over by the application's flow with the
//! keys the owner's other changes do not touch, the list the source answered is kept for the page, and a card scan's offer follows.

use super::flow::{at, ctx, v, Source, T0};
use crate::params::{UpdateChannel, P_UPD_CHECK};
use crate::transcribe::session::Station;
use crate::update::flow::card::{CardReport, CardScan};
use crate::update::flow::store::{LookFailure, LookStatus, UpdState, Write};
use crate::update::flow::{Flow, Moment, Skip, Verdict};
use crate::update::job::{LookJob, ScanJob};

fn job(moment: Moment, now: i64, state: UpdState) -> LookJob {
    LookJob {
        state,
        moment,
        now: at(now),
        running: v("0.1.0"),
        updater: 1,
    }
}

#[test]
fn a_look_on_a_copy_is_taken_over_and_keeps_the_list_for_the_page() {
    let mut flow = Flow::new(UpdState::default());
    let done = job(Moment::SessionEnd, T0, flow.state().clone())
        .run(&mut Source::with(&[("v0.2.0", false), ("v0.1.5", false)]));
    assert_eq!(done.report.verdict, Verdict::Offer(v("0.2.0")));
    assert_eq!(done.releases.len(), 2, "the page lists what the look read");
    assert!(
        flow.state().look.is_none(),
        "the application's flow has not moved yet"
    );
    flow.absorb_look(&done.report.writes);
    assert_eq!(flow.state().look, at(T0));
    assert_eq!(flow.state().result, Some(LookStatus::Answered));
    let offers = flow.offers(&v("0.1.0"));
    assert_eq!(offers.release.map(|o| o.version), Some(v("0.2.0")));
}

#[test]
fn a_look_over_nothing_keeps_an_empty_list_and_writes_the_failure() {
    let mut source = Source::with(&[]);
    source.list = Err(LookFailure::NoAnswer);
    let done = job(Moment::CheckNow, T0, UpdState::default()).run(&mut source);
    assert_eq!(done.report.verdict, Verdict::Failed(LookFailure::NoAnswer));
    assert!(done.releases.is_empty());
    assert!(done
        .report
        .writes
        .contains(&Write::Result(LookStatus::Failed(LookFailure::NoAnswer))));
}

#[test]
fn the_owners_channel_chosen_meanwhile_survives_the_look() {
    let mut flow = Flow::new(UpdState::default());
    let done = job(Moment::SessionEnd, T0, flow.state().clone())
        .run(&mut Source::with(&[("v0.2.0", false)]));
    let writes = flow.set_channel(UpdateChannel::Preview);
    assert_eq!(writes, [Write::Chan(UpdateChannel::Preview)]);
    flow.absorb_look(&done.report.writes);
    assert_eq!(flow.state().channel, UpdateChannel::Preview);
    assert_eq!(flow.state().look, at(T0));
}

#[test]
fn once_absorbed_the_flow_looks_no_more_in_this_boot_and_not_before_the_period() {
    let mut flow = Flow::new(UpdState::default());
    let done = job(Moment::SessionEnd, T0, flow.state().clone()).run(&mut Source::with(&[]));
    flow.absorb_look(&done.report.writes);
    let running = v("0.1.0");
    let soon = ctx(Moment::SessionEnd, at(T0 + 60), Station::Joined, &running);
    assert_eq!(flow.due(&soon), Err(Skip::AlreadyLooked));
    let mut next_boot = Flow::new(flow.state().clone());
    assert_eq!(next_boot.due(&soon), Err(Skip::Recent));
    let late = ctx(
        Moment::SessionEnd,
        at(T0 + (P_UPD_CHECK.get() / 1000) as i64 + 1),
        Station::Joined,
        &running,
    );
    assert_eq!(next_boot.due(&late), Ok(()));
    next_boot.absorb_look(&[]);
    assert_eq!(next_boot.due(&late), Err(Skip::AlreadyLooked));
}

#[test]
fn a_scan_with_no_file_clears_the_card_offer() {
    let mut flow = Flow::new(UpdState::default());
    let done = ScanJob {
        state: flow.state().clone(),
        running: v("0.1.0"),
    }
    .absent();
    assert_eq!(
        done.report,
        CardReport {
            scan: CardScan::Absent,
            writes: Vec::new()
        }
    );
    flow.absorb_card(done.offer, &done.report.writes);
    assert!(flow.offers(&v("0.1.0")).card.is_none());
}
