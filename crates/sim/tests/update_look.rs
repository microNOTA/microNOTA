// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The update look over days of virtual time. A "wake" builds the `Flow` from the stored `upd.*` keys, asks for a look the way a
//! session's end, web mode or Check now would, and commits what the look wrote; nothing here starts a session by itself, so a day
//! with no session has no request.

use nota_core::params::P_UPD_CHECK;
use nota_core::time::UnixSecs;
use nota_core::transcribe::session::Station;
use nota_core::update::flow::store::{LookFailure, LookStatus, UpdState};
use nota_core::update::flow::{Flow, LookContext, LookReport, Moment, Skip, Verdict};
use nota_core::update::version::Version;
use nota_core::Clock;
use nota_sim::releases::{FakeReleases, MemUpd, Requests};
use nota_sim::{ms, SimClock};

const BASE: i64 = 1_800_000_000;
const HOUR: u64 = 3_600_000;

struct Rig {
    clock: SimClock,
    store: MemUpd,
    source: FakeReleases,
    running: Version,
}

impl Rig {
    fn new() -> Rig {
        Rig {
            clock: SimClock::new(),
            store: MemUpd::new(),
            source: FakeReleases::new(),
            running: Version::parse("0.1.0").expect("version"),
        }
    }

    fn later(&self, hours: u64) {
        self.clock.advance_by(ms(hours * HOUR));
    }

    fn utc(&self) -> UnixSecs {
        UnixSecs::new(BASE + (self.clock.now().get() / 1000) as i64)
    }

    fn flow(&self) -> Flow {
        Flow::new(UpdState::load(&mut self.store.clone()))
    }

    /// One look asked for by `moment`, on `station`, with the clock set; what it wrote is committed.
    fn ask(&self, flow: &mut Flow, moment: Moment, station: Station) -> LookReport {
        let ctx = LookContext {
            moment,
            now: Some(self.utc()),
            station,
            others_pending: false,
            running: &self.running,
            updater: 1,
        };
        let report = flow.look(&ctx, &mut self.source.clone());
        for write in &report.writes {
            // A lost write is the NVS's fault; the boot goes on with what it knows.
            let _ = write.commit(&mut self.store.clone());
        }
        report
    }

    fn session_end(&self) -> LookReport {
        self.ask(&mut self.flow(), Moment::SessionEnd, Station::Joined)
    }
}

#[test]
fn a_session_looks_once_and_a_second_one_within_the_period_does_not() {
    let rig = Rig::new();
    rig.source.publish("v0.2.0", false).expect("a tag");

    let first = rig.session_end();
    assert_eq!(
        first.verdict,
        Verdict::Offer(Version::parse("0.2.0").expect("version"))
    );
    assert_eq!(
        rig.source.requests(),
        Requests {
            lists: 1,
            manifests: 1
        }
    );
    let offers = rig.flow().offers(&rig.running);
    assert!(offers.any(), "Home shows the update mark");
    assert_eq!(
        offers
            .release
            .expect("offered")
            .notes_url
            .as_deref()
            .map(|u| u.starts_with("https://")),
        Some(true)
    );

    // The session ends as before; a second one an hour later makes no request at all.
    rig.later(1);
    assert_eq!(rig.session_end().verdict, Verdict::Skipped(Skip::Recent));
    rig.later(22);
    assert_eq!(rig.session_end().verdict, Verdict::Skipped(Skip::Recent));
    assert_eq!(
        rig.source.requests(),
        Requests {
            lists: 1,
            manifests: 1
        }
    );

    // P_UPD_CHECK after the look the next session looks again.
    rig.later(1);
    assert_eq!(P_UPD_CHECK.get(), 24 * HOUR);
    assert!(matches!(rig.session_end().verdict, Verdict::Offer(_)));
    assert_eq!(rig.source.requests().lists, 2);
}

#[test]
fn a_look_that_fails_is_shown_with_its_time_and_waits_for_the_next_moment() {
    let rig = Rig::new();
    rig.source.list_fails(LookFailure::NoAnswer);
    let failed_at = rig.utc();
    assert_eq!(
        rig.session_end().verdict,
        Verdict::Failed(LookFailure::NoAnswer)
    );
    let state = rig.flow().state().clone();
    assert_eq!(state.look, Some(failed_at));
    assert_eq!(
        state.result,
        Some(LookStatus::Failed(LookFailure::NoAnswer))
    );

    for hours in [1, 5, 10] {
        rig.later(hours);
        assert_eq!(rig.session_end().verdict, Verdict::Skipped(Skip::Recent));
    }
    assert_eq!(rig.source.requests().lists, 1, "never retried in a loop");

    rig.later(24);
    rig.source.list_recovers();
    assert_eq!(rig.session_end().verdict, Verdict::Nothing);
    assert_eq!(rig.flow().state().result, Some(LookStatus::Answered));
}

#[test]
fn no_session_no_look_and_the_hotspot_never_looks() {
    let rig = Rig::new();
    rig.source.publish("v0.2.0", false).expect("a tag");
    rig.later(24 * 10);
    assert_eq!(
        rig.source.requests(),
        Requests::default(),
        "ten idle days: nothing asked"
    );
    for moment in [Moment::SessionEnd, Moment::WebMode] {
        let report = rig.ask(&mut rig.flow(), moment, Station::Hotspot);
        assert_eq!(report.verdict, Verdict::Skipped(Skip::NotHome));
    }
    assert_eq!(rig.source.requests(), Requests::default());
    assert!(
        rig.store.writes().is_empty(),
        "a skipped look writes nothing"
    );
}

#[test]
fn web_mode_looks_once_however_many_sessions_it_runs() {
    let rig = Rig::new();
    rig.source.publish("v0.2.0", false).expect("a tag");
    let mut flow = rig.flow();
    assert!(matches!(
        rig.ask(&mut flow, Moment::WebMode, Station::Joined).verdict,
        Verdict::Offer(_)
    ));
    for _ in 0..3 {
        rig.later(30);
        let got = rig.ask(&mut flow, Moment::SessionEnd, Station::Joined);
        assert_eq!(got.verdict, Verdict::Skipped(Skip::AlreadyLooked));
    }
    assert_eq!(rig.source.requests().lists, 1);
}

#[test]
fn a_lost_write_does_not_make_the_boot_look_twice() {
    let rig = Rig::new();
    rig.store.fail_writes(true);
    let mut flow = rig.flow();
    assert_eq!(
        rig.ask(&mut flow, Moment::WebMode, Station::Joined).verdict,
        Verdict::Nothing
    );
    rig.later(48);
    let again = rig.ask(&mut flow, Moment::WebMode, Station::Joined);
    assert_eq!(again.verdict, Verdict::Skipped(Skip::AlreadyLooked));
    assert_eq!(rig.source.requests().lists, 1);
}

#[test]
fn the_look_waits_for_the_sessions_other_work() {
    let rig = Rig::new();
    let ctx = LookContext {
        moment: Moment::SessionEnd,
        now: Some(rig.utc()),
        station: Station::Joined,
        others_pending: true,
        running: &rig.running,
        updater: 1,
    };
    let mut flow = rig.flow();
    let report = flow.look(&ctx, &mut rig.source.clone());
    assert_eq!(report.verdict, Verdict::Skipped(Skip::OthersPending));
    assert_eq!(rig.source.requests(), Requests::default());
}

#[test]
fn check_now_looks_again_at_once_and_a_failed_manifest_ends_the_look() {
    let rig = Rig::new();
    rig.source.publish("v0.3.0", false).expect("a tag");
    rig.source.publish("v0.2.0", false).expect("a tag");
    rig.source.manifest_silent("v0.3.0").expect("a tag");
    assert_eq!(
        rig.session_end().verdict,
        Verdict::Failed(LookFailure::NoAnswer)
    );
    assert_eq!(
        rig.source.requests(),
        Requests {
            lists: 1,
            manifests: 1
        }
    );

    // The owner presses Check now an hour later: the network is back.
    rig.later(1);
    let source = FakeReleases::new();
    source.publish("v0.3.0", false).expect("a tag");
    let rig = Rig { source, ..rig };
    let got = rig.ask(&mut rig.flow(), Moment::CheckNow, Station::Joined);
    assert!(matches!(got.verdict, Verdict::Offer(_)));
}

#[test]
fn what_the_look_writes_is_the_update_keys_only() {
    let rig = Rig::new();
    rig.source.publish("v0.2.0", false).expect("a tag");
    rig.session_end();
    assert!(rig.store.writes().iter().all(|k| k.starts_with("upd.")));
    assert_eq!(rig.store.names(), ["upd.look", "upd.offer", "upd.res"]);
}
