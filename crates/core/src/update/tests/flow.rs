// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The look's rule one condition at a time, what a look writes
//! whatever the answer, the offer it finds, Check now, the stored offer going stale, and that no download address is ever kept.

use super::manifest::{manifest_of, releases};
use crate::params::{UpdateChannel, P_UPD_CHECK};
use crate::time::UnixSecs;
use crate::transcribe::session::Station;
use crate::update::flow::store::{
    Key, Kv, KvError, LookFailure, LookStatus, StoredOffer, UpdState, Value, Write,
};
use crate::update::flow::{Flow, LookContext, Moment, ReleaseSource, Skip, Verdict};
use crate::update::manifest::releases::Release;
use crate::update::manifest::{Manifest, Unreachable};
use crate::update::version::Version;
use std::collections::BTreeMap;

pub(super) fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}

/// The NVS of the update, in memory; `fail_writes` makes every write fail.
#[derive(Default)]
pub(super) struct Mem {
    pub map: BTreeMap<&'static str, Value>,
    pub fail_writes: bool,
}

impl Kv for Mem {
    fn get(&mut self, key: Key) -> Option<Value> {
        self.map.get(key.name()).cloned()
    }

    fn put(&mut self, key: Key, value: Value) -> Result<(), KvError> {
        if self.fail_writes {
            return Err(KvError);
        }
        self.map.insert(key.name(), value);
        Ok(())
    }

    fn erase(&mut self, key: Key) -> Result<(), KvError> {
        if self.fail_writes {
            return Err(KvError);
        }
        self.map.remove(key.name());
        Ok(())
    }
}

/// A release source that counts what it is asked.
pub(super) struct Source {
    pub list: Result<Vec<Release>, LookFailure>,
    pub unreachable_on: Option<Version>,
    pub ignored: Vec<Version>,
    pub data_generation: u32,
    pub lists: u32,
    pub manifests: Vec<Version>,
}

impl Source {
    pub fn with(items: &[(&str, bool)]) -> Source {
        Source {
            list: Ok(releases(items)),
            unreachable_on: None,
            ignored: Vec::new(),
            data_generation: 1,
            lists: 0,
            manifests: Vec::new(),
        }
    }
}

impl ReleaseSource for Source {
    fn list(&mut self) -> Result<Vec<Release>, LookFailure> {
        self.lists += 1;
        self.list.clone()
    }

    fn manifest(&mut self, release: &Release) -> Result<Option<Manifest>, Unreachable> {
        self.manifests.push(release.version.clone());
        if self.unreachable_on.as_ref() == Some(&release.version) {
            return Err(Unreachable);
        }
        if self.ignored.contains(&release.version) {
            return Ok(None);
        }
        let mut manifest = manifest_of(release);
        manifest.ota.data_generation = self.data_generation;
        Ok(Some(manifest))
    }
}

const HOUR: i64 = 3600;
pub(super) const T0: i64 = 1_800_000_000;

pub(super) fn at(secs: i64) -> Option<UnixSecs> {
    Some(UnixSecs::new(secs))
}

pub(super) fn ctx(
    moment: Moment,
    now: Option<UnixSecs>,
    station: Station,
    running: &Version,
) -> LookContext<'_> {
    LookContext {
        moment,
        now,
        station,
        others_pending: false,
        running,
        updater: 1,
    }
}

fn session_end(now: i64, running: &Version) -> LookContext<'_> {
    ctx(Moment::SessionEnd, at(now), Station::Joined, running)
}

fn flow_looked_at(secs: i64) -> Flow {
    Flow::new(UpdState {
        look: at(secs),
        ..UpdState::default()
    })
}

fn skipped(flow: &mut Flow, ctx: &LookContext<'_>, source: &mut Source) -> Option<Skip> {
    match flow.look(ctx, source).verdict {
        Verdict::Skipped(skip) => Some(skip),
        _ => None,
    }
}

// --- the rule -------------------------------------------------------------------------------------

#[test]
fn a_never_looked_device_looks_at_the_end_of_a_session() {
    let running = v("0.1.0");
    let mut source = Source::with(&[("v0.2.0", false)]);
    let report = Flow::new(UpdState::default()).look(&session_end(T0, &running), &mut source);
    assert_eq!(report.verdict, Verdict::Offer(v("0.2.0")));
    assert_eq!(source.lists, 1);
}

#[test]
fn the_period_is_a_floor_not_a_ceiling() {
    let running = v("0.1.0");
    let period = (P_UPD_CHECK.get() / 1000) as i64;
    for (age, due) in [
        (0, false),
        (period - 1, false),
        (period, true),
        (period + 1, true),
    ] {
        let mut source = Source::with(&[("v0.2.0", false)]);
        let mut flow = flow_looked_at(T0 - age);
        let got = skipped(&mut flow, &session_end(T0, &running), &mut source);
        assert_eq!(got.is_none(), due, "a look {age} s old");
        assert_eq!(source.lists, u32::from(due), "requests at {age} s");
        if !due {
            assert_eq!(got, Some(Skip::Recent));
        }
    }
}

#[test]
fn a_look_stamped_in_the_future_does_not_block_looking() {
    let running = v("0.1.0");
    let mut source = Source::with(&[]);
    let mut flow = flow_looked_at(T0 + 40 * HOUR);
    assert_eq!(
        skipped(&mut flow, &session_end(T0, &running), &mut source),
        None
    );
}

#[test]
fn never_the_hotspot_never_without_a_network() {
    let running = v("0.1.0");
    for station in [Station::Hotspot, Station::Down] {
        for moment in [Moment::SessionEnd, Moment::WebMode, Moment::CheckNow] {
            let mut source = Source::with(&[("v0.2.0", false)]);
            let mut flow = Flow::new(UpdState::default());
            let report = flow.look(&ctx(moment, at(T0), station, &running), &mut source);
            assert_eq!(report.verdict, Verdict::Skipped(Skip::NotHome));
            assert!(report.writes.is_empty(), "a skipped look writes nothing");
            assert_eq!(source.lists, 0, "{station:?} {moment:?}: no request");
        }
    }
}

#[test]
fn the_look_is_the_last_step_of_the_session() {
    let running = v("0.1.0");
    let mut source = Source::with(&[]);
    let mut flow = Flow::new(UpdState::default());
    let busy = LookContext {
        others_pending: true,
        ..session_end(T0, &running)
    };
    assert_eq!(
        skipped(&mut flow, &busy, &mut source),
        Some(Skip::OthersPending)
    );
    assert_eq!(
        skipped(&mut flow, &session_end(T0, &running), &mut source),
        None
    );
}

#[test]
fn a_clock_that_is_not_set_makes_no_periodic_look() {
    let running = v("0.1.0");
    let mut source = Source::with(&[]);
    let mut flow = Flow::new(UpdState::default());
    for moment in [Moment::SessionEnd, Moment::WebMode] {
        let none = ctx(moment, None, Station::Joined, &running);
        assert_eq!(
            skipped(&mut flow, &none, &mut source),
            Some(Skip::ClockNotSet)
        );
    }
    assert_eq!(source.lists, 0);
}

#[test]
fn one_look_per_boot_even_when_the_period_passes_or_the_write_is_lost() {
    let running = v("0.1.0");
    let mut source = Source::with(&[]);
    let mut flow = Flow::new(UpdState::default());
    assert_eq!(
        skipped(&mut flow, &session_end(T0, &running), &mut source),
        None
    );
    let later = session_end(T0 + 30 * HOUR, &running);
    assert_eq!(
        skipped(&mut flow, &later, &mut source),
        Some(Skip::AlreadyLooked)
    );
    assert_eq!(source.lists, 1);
}

#[test]
fn web_mode_looks_once_and_a_second_session_within_the_period_makes_no_look() {
    let running = v("0.1.0");
    let mut source = Source::with(&[("v0.2.0", false)]);
    let mut kv = Mem::default();
    let mut flow = Flow::new(UpdState::load(&mut kv));
    let web = ctx(Moment::WebMode, at(T0), Station::Joined, &running);
    let report = flow.look(&web, &mut source);
    for write in &report.writes {
        write.commit(&mut kv).expect("stored");
    }
    // The next wake, an hour later: the state comes back from the NVS.
    let mut next = Flow::new(UpdState::load(&mut kv));
    let again = session_end(T0 + HOUR, &running);
    assert_eq!(
        next.look(&again, &mut source).verdict,
        Verdict::Skipped(Skip::Recent)
    );
    assert_eq!(source.lists, 1);
}

// --- what a look writes ---------------------------------------------------------------------------------

#[test]
fn a_look_writes_its_time_and_result_whatever_the_answer() {
    let running = v("0.1.0");
    let answers: [(Result<Vec<Release>, LookFailure>, Verdict); 3] = [
        (
            Err(LookFailure::NoAnswer),
            Verdict::Failed(LookFailure::NoAnswer),
        ),
        (
            Err(LookFailure::BadAnswer),
            Verdict::Failed(LookFailure::BadAnswer),
        ),
        (Ok(releases(&[("v0.1.0", false)])), Verdict::Nothing),
    ];
    for (list, verdict) in answers {
        let mut source = Source::with(&[]);
        source.list = list;
        let mut flow = Flow::new(UpdState::default());
        let report = flow.look(&session_end(T0, &running), &mut source);
        assert_eq!(report.verdict, verdict);
        assert_eq!(report.writes[0], Write::Look(at(T0)));
        let status = match verdict {
            Verdict::Failed(f) => LookStatus::Failed(f),
            _ => LookStatus::Answered,
        };
        assert_eq!(report.writes[1], Write::Result(status));
        assert_eq!(flow.state().look, at(T0));
        assert_eq!(flow.state().result, Some(status));
    }
}

#[test]
fn a_failed_look_is_not_retried_before_the_next_moment_and_keeps_the_old_offer() {
    let running = v("0.1.0");
    let mut kv = Mem::default();
    let mut flow = Flow::new(UpdState::default());
    let mut good = Source::with(&[("v0.2.0", false)]);
    for w in flow.look(&session_end(T0, &running), &mut good).writes {
        w.commit(&mut kv).expect("stored");
    }
    let mut down = Source::with(&[]);
    down.list = Err(LookFailure::NoAnswer);
    let mut flow = Flow::new(UpdState::load(&mut kv));
    let later = session_end(T0 + 25 * HOUR, &running);
    let report = flow.look(&later, &mut down);
    assert_eq!(report.verdict, Verdict::Failed(LookFailure::NoAnswer));
    assert!(
        !report.writes.iter().any(|w| matches!(w, Write::Offer(_))),
        "no answer says nothing about the offer"
    );
    for w in report.writes {
        w.commit(&mut kv).expect("stored");
    }
    let mut again = Flow::new(UpdState::load(&mut kv));
    assert_eq!(
        again.state().result,
        Some(LookStatus::Failed(LookFailure::NoAnswer))
    );
    assert_eq!(again.state().look, at(T0 + 25 * HOUR));
    assert_eq!(
        again.offers(&running).release.map(|o| o.version),
        Some(v("0.2.0"))
    );
    let soon = session_end(T0 + 26 * HOUR, &running);
    assert_eq!(skipped(&mut again, &soon, &mut down), Some(Skip::Recent));
    assert_eq!(down.lists, 1, "no retry");
}

#[test]
fn an_answer_with_nothing_new_clears_the_offer_and_a_repeat_does_not_rewrite_it() {
    let running = v("0.1.0");
    let mut flow = Flow::new(UpdState::default());
    let mut source = Source::with(&[("v0.2.0", false)]);
    let first = flow.look(&session_end(T0, &running), &mut source);
    assert!(first
        .writes
        .iter()
        .any(|w| matches!(w, Write::Offer(Some(_)))));
    let mut flow = Flow::new(flow.state().clone());
    let second = flow.look(&session_end(T0 + 30 * HOUR, &running), &mut source);
    assert!(
        !second.writes.iter().any(|w| matches!(w, Write::Offer(_))),
        "the same offer is not written again"
    );
    let mut flow = Flow::new(flow.state().clone());
    let mut empty = Source::with(&[("v0.1.0", false)]);
    let third = flow.look(&session_end(T0 + 60 * HOUR, &running), &mut empty);
    assert!(third.writes.contains(&Write::Offer(None)));
    assert_eq!(flow.offers(&running).release, None);
}

// --- what is offered ----------------------------------------------------------------------------------------

#[test]
fn the_newest_release_that_fits_is_offered_with_its_date_and_notes() {
    let running = v("0.1.0");
    let mut source = Source::with(&[("v0.2.0", false), ("v0.3.0", false), ("v0.1.5", false)]);
    let mut flow = Flow::new(UpdState::default());
    let report = flow.look(&session_end(T0, &running), &mut source);
    assert_eq!(report.verdict, Verdict::Offer(v("0.3.0")));
    assert_eq!(
        source.manifests,
        vec![v("0.3.0")],
        "the newest first: one fetch"
    );
    let offered = flow.offers(&running).release.expect("offered");
    assert_eq!(offered.version, v("0.3.0"));
}

#[test]
fn the_channel_decides_what_the_look_sees_and_changes_at_the_next_look() {
    let running = v("0.1.0");
    let list = [("v0.2.0-rc.1", true), ("v0.1.5", false)];
    let mut stable = Flow::new(UpdState::default());
    let got = stable.look(&session_end(T0, &running), &mut Source::with(&list));
    assert_eq!(got.verdict, Verdict::Offer(v("0.1.5")));

    let mut flow = Flow::new(stable.state().clone());
    let writes = flow.set_channel(UpdateChannel::Preview);
    assert_eq!(writes, vec![Write::Chan(UpdateChannel::Preview)]);
    assert!(flow.offers(&running).release.is_some(), "no look is forced");
    let mut source = Source::with(&list);
    let next = flow.look(&session_end(T0 + 30 * HOUR, &running), &mut source);
    assert_eq!(next.verdict, Verdict::Offer(v("0.2.0-rc.1")));
}

#[test]
fn going_back_to_stable_drops_a_pre_release_offer() {
    let running = v("0.1.0");
    let mut flow = Flow::new(UpdState {
        channel: UpdateChannel::Preview,
        offer: Some(StoredOffer {
            version: v("0.2.0-rc.1"),
            published: None,
            notes_url: None,
        }),
        ..UpdState::default()
    });
    let writes = flow.set_channel(UpdateChannel::Stable);
    assert_eq!(
        writes,
        vec![Write::Chan(UpdateChannel::Stable), Write::Offer(None)]
    );
    assert_eq!(flow.offers(&running).release, None);
}

#[test]
fn a_failed_version_is_not_offered_again_and_a_misfit_gives_way() {
    let running = v("0.1.0");
    let mut flow = Flow::new(UpdState::default());
    let writes = flow.mark_failed(v("0.3.0"));
    assert_eq!(writes.len(), 1);
    let mut source = Source::with(&[("v0.2.0", false), ("v0.3.0", false)]);
    let report = flow.look(&session_end(T0, &running), &mut source);
    assert_eq!(report.verdict, Verdict::Offer(v("0.2.0")));
    assert!(
        !source.manifests.contains(&v("0.3.0")),
        "a failed version costs no fetch"
    );
}

#[test]
fn a_release_that_cannot_read_the_devices_data_is_not_offered() {
    let running = v("0.1.0");
    let mut flow = Flow::new(UpdState {
        data_gen: 2,
        ..UpdState::default()
    });
    let mut source = Source::with(&[("v0.2.0", false)]);
    source.data_generation = 1;
    let report = flow.look(&session_end(T0, &running), &mut source);
    assert_eq!(report.verdict, Verdict::Nothing);
}

#[test]
fn a_manifest_with_no_answer_ends_the_look_and_a_bad_one_is_skipped() {
    let running = v("0.1.0");
    let mut source = Source::with(&[("v0.3.0", false), ("v0.2.0", false)]);
    source.unreachable_on = Some(v("0.3.0"));
    let report = Flow::new(UpdState::default()).look(&session_end(T0, &running), &mut source);
    assert_eq!(report.verdict, Verdict::Failed(LookFailure::NoAnswer));
    assert_eq!(source.manifests, vec![v("0.3.0")], "the look stops");

    let mut source = Source::with(&[("v0.3.0", false), ("v0.2.0", false)]);
    source.ignored = vec![v("0.3.0")];
    let report = Flow::new(UpdState::default()).look(&session_end(T0, &running), &mut source);
    assert_eq!(report.verdict, Verdict::Offer(v("0.2.0")));
}

#[test]
fn a_stored_offer_goes_stale_when_the_device_is_that_version_or_it_failed() {
    let stored = StoredOffer {
        version: v("0.2.0"),
        published: at(T0),
        notes_url: Some("https://github.com/microNOTA/microNOTA/releases/tag/v0.2.0".into()),
    };
    let mut flow = Flow::new(UpdState {
        offer: Some(stored.clone()),
        ..UpdState::default()
    });
    assert!(flow.offers(&v("0.1.0")).any());
    assert!(!flow.offers(&v("0.2.0")).any(), "installed since the look");
    assert!(!flow.offers(&v("0.3.0")).any());
    let writes = flow.mark_failed(v("0.2.0"));
    assert!(writes.contains(&Write::Offer(None)));
    assert!(!flow.offers(&v("0.1.0")).any());
}

// --- Check now ------------------------------------------------------------------------------------------------------

#[test]
fn check_now_looks_when_the_period_the_clock_and_the_session_would_forbid_it() {
    let running = v("0.1.0");
    let mut flow = flow_looked_at(T0);
    let mut source = Source::with(&[("v0.2.0", false)]);
    let busy = LookContext {
        others_pending: true,
        ..ctx(Moment::CheckNow, None, Station::Joined, &running)
    };
    let report = flow.check_now(&busy, &mut source, None);
    assert_eq!(report.look.verdict, Verdict::Offer(v("0.2.0")));
    assert_eq!(
        report.look.writes[0],
        Write::Look(None),
        "no clock: no time to store"
    );
    assert!(report.card.is_none());
    let again = flow.check_now(&busy, &mut source, None);
    assert_eq!(
        again.look.verdict,
        Verdict::Offer(v("0.2.0")),
        "asked twice, looks twice"
    );
    assert_eq!(source.lists, 2);
}

#[test]
fn check_now_asks_for_the_home_network() {
    let running = v("0.1.0");
    let mut source = Source::with(&[]);
    let hotspot = ctx(Moment::CheckNow, at(T0), Station::Hotspot, &running);
    let report = Flow::new(UpdState::default()).check_now(&hotspot, &mut source, None);
    assert_eq!(report.look.verdict, Verdict::Skipped(Skip::NotHome));
}

// --- secrecy ---------------------------------------------------------------------------------------

#[test]
fn no_download_address_is_stored_or_printed() {
    let running = v("0.1.0");
    let mut list = releases(&[("v0.2.0", false)]);
    list[0].firmware.url = "https://objects.example/signed?token=SECRETSECRET".into();
    list[0].manifest.url = "https://objects.example/m?token=SECRETSECRET".into();
    let mut source = Source::with(&[]);
    source.list = Ok(list);
    let mut kv = Mem::default();
    let mut flow = Flow::new(UpdState::default());
    let report = flow.look(&session_end(T0, &running), &mut source);
    for write in &report.writes {
        write.commit(&mut kv).expect("stored");
    }
    let stored: String = kv
        .map
        .values()
        .map(|value| match value {
            Value::Str(text) => text.clone(),
            Value::Blob(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            other => format!("{other:?}"),
        })
        .collect();
    assert!(stored.contains("0.2.0"), "the offer is there: {stored}");
    assert!(!stored.contains("SECRET"), "{stored}");
    assert!(!format!("{report:?}").contains("SECRET"));
}
