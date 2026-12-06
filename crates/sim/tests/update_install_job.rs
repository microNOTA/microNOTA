// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The install thread's job, end to end over fakes: `InstallJob::run` with the list and the manifest of `FakeReleases`, the image of
//! `FakeFetch`, the card files of `UpdFiles` over a `MemVfs` and A's slots of `UpdHw`. The buttons are the job's `Claim`: a halt before the
//! keeping stops the run with the part kept and nothing handed over, and the keeping takes the buttons first. The conditions come before any
//! request.

use nota_core::battery::BatteryReading;
use nota_core::card_path;
use nota_core::params::{K_DATA_GEN, K_UPDATER_VERSION};
use nota_core::update::flow::card::CardOffer;
use nota_core::update::flow::claim::Claim;
use nota_core::update::flow::install::{Ended, Stop};
use nota_core::update::flow::ports::{Fetch, FetchError, Phase};
use nota_core::update::flow::start::{Busy, Missing};
use nota_core::update::flow::ReleaseSource;
use nota_core::update::job::{InstallEnd, InstallEnv, InstallJob, Net, RunEvent, Want};
use nota_core::update::manifest::{Refusal, Relation};
use nota_core::update::plan::{Plan, Step};
use nota_core::update::version::Version;
use nota_sim::fetch::FakeFetch;
use nota_sim::releases::FakeReleases;
use nota_sim::updater::images::{AcceptKey, Image, OURS};
use nota_sim::updater::UpdHw;
use nota_sim::SimClock;
use nota_storage::updfiles::UpdFiles;
use nota_storage::MemVfs;

const NEW_TMP: &str = card_path!("UPD/NEW.TMP");
const NEW_BIN: &str = card_path!("UPD/NEW.BIN");
const OLD_BIN: &str = card_path!("UPD/OLD.BIN");
const PLAN_TXT: &str = card_path!("UPD/PLAN.TXT");
const FIRMWARE_BIN: &str = card_path!("FIRMWARE.BIN");
const BODY: usize = 60_000;
const PIECE: usize = 4_096;

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn old() -> Image {
    Image::of("0.1.0").body(BODY)
}

fn new() -> Image {
    Image::of("0.2.0").body(BODY)
}

struct FakeNet {
    releases: FakeReleases,
    fetch: FakeFetch,
}

impl Net for FakeNet {
    fn releases(&mut self) -> Box<dyn ReleaseSource + '_> {
        Box::new(self.releases.clone())
    }

    fn image<'a>(&'a mut self, _url: &'a str, _size: u64) -> Box<dyn Fetch + 'a> {
        Box::new(self.fetch.clone())
    }
}

struct Rig {
    clock: SimClock,
    hw: UpdHw,
    vfs: MemVfs,
    files: UpdFiles<MemVfs>,
    net: FakeNet,
    claim: Claim,
    battery: u8,
    updater: Option<u32>,
    card_free: Option<u64>,
}

impl Rig {
    /// A runs 0.1.0; 0.2.0 is published with its real size and hash; the card is empty.
    fn new() -> Rig {
        let hw = UpdHw::new();
        hw.install_a(&old());
        let vfs = MemVfs::new();
        let releases = FakeReleases::new();
        let image = new();
        releases
            .publish_image("v0.2.0", false, image.bytes().len() as u64, image.sha256())
            .unwrap();
        let fetch = FakeFetch::serving(&image.bytes());
        fetch.piece(PIECE);
        Rig {
            clock: SimClock::new(),
            hw,
            files: UpdFiles::new(vfs.clone()),
            vfs,
            net: FakeNet { releases, fetch },
            claim: Claim::new(),
            battery: 80,
            updater: Some(K_UPDATER_VERSION),
            card_free: Some(u64::MAX),
        }
    }

    fn job(&self, want: Want) -> InstallJob {
        InstallJob {
            want,
            running: v("0.1.0"),
            updater: self.updater,
            data_gen: K_DATA_GEN,
            battery: BatteryReading::new(3_900, self.battery).unwrap(),
            busy: Busy::Idle,
            claim: self.claim.clone(),
        }
    }

    /// Runs the job; `on` sees every event the thread tells (and may act as the owner would).
    fn run(
        &mut self,
        want: Want,
        mut on: impl FnMut(&RunEvent, &Claim),
    ) -> (InstallEnd, Vec<RunEvent>) {
        let job = self.job(want);
        let own = old().bytes();
        let mut rollback = self.hw.clone();
        let verifier = AcceptKey(true);
        let trusted = vec![OURS.digest()];
        let claim = self.claim.clone();
        let mut told = Vec::new();
        let mut tell = |event: RunEvent| {
            on(&event, &claim);
            told.push(event);
        };
        let env = InstallEnv {
            net: &mut self.net,
            files: &mut self.files,
            rollback: &mut rollback,
            clock: &self.clock,
            own: &own,
            verifier: &verifier,
            trusted: &trusted,
            card_free: self.card_free,
        };
        let end = job.run(env, &mut tell);
        (end, told)
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.vfs.contents(path)
    }

    fn lists(&self) -> u32 {
        self.net.releases.requests().lists
    }
}

fn phases(told: &[RunEvent]) -> Vec<Phase> {
    told.iter()
        .filter_map(|e| match e {
            RunEvent::Phase(p) => Some(*p),
            RunEvent::Progress { .. } => None,
        })
        .collect()
}

fn nothing(_: &RunEvent, _: &Claim) {}

#[test]
fn a_release_is_downloaded_checked_kept_and_handed_over_telling_each_phase_and_each_tenth() {
    let mut rig = Rig::new();
    let (end, told) = rig.run(Want::Release(v("0.2.0")), nothing);
    assert_eq!(end, InstallEnd::Ended(Ended::HandedOver));
    assert_eq!(
        phases(&told),
        [
            Phase::Downloading,
            Phase::Checking,
            Phase::Keeping,
            Phase::HandingOver
        ]
    );
    let tenths: Vec<_> = told
        .iter()
        .filter_map(|e| match e {
            RunEvent::Progress { done, total } => Some((*done, *total)),
            RunEvent::Phase(_) => None,
        })
        .collect();
    assert!(
        (10..=12).contains(&tenths.len()),
        "a redraw per tenth, not per piece: {} for {} pieces",
        tenths.len(),
        new().bytes().len() / PIECE
    );
    assert!(tenths
        .iter()
        .all(|(_, total)| *total == new().bytes().len() as u64));
    assert_eq!(rig.file(NEW_BIN), Some(new().bytes()));
    assert_eq!(rig.file(OLD_BIN), Some(old().bytes()), "A kept itself");
    assert_eq!(rig.file(NEW_TMP), None);
    let plan = Plan::decode(&rig.file(PLAN_TXT).expect("a plan")).unwrap();
    assert_eq!(plan.step, Step::CopyNew);
    assert_eq!(rig.hw.restarts(), 1);
    assert_eq!(rig.net.fetch.closed(), 1, "the request is closed");
}

#[test]
fn the_conditions_come_before_any_request() {
    type Change = Box<dyn Fn(&mut Rig)>;
    let cases: [(&str, Change, Missing); 4] = [
        ("battery", Box::new(|r| r.battery = 20), Missing::Battery),
        ("no card", Box::new(|r| r.card_free = None), Missing::Card),
        (
            "no room",
            Box::new(|r| r.card_free = Some(1)),
            Missing::Room,
        ),
        (
            "no second slot",
            Box::new(|r| r.updater = None),
            Missing::Slot,
        ),
    ];
    for (name, change, missing) in cases {
        let mut rig = Rig::new();
        change(&mut rig);
        let (end, told) = rig.run(Want::Release(v("0.2.0")), nothing);
        assert_eq!(end, InstallEnd::Cannot(missing), "{name}");
        assert_eq!(rig.lists(), 0, "{name}: nothing was requested");
        assert!(told.is_empty(), "{name}");
        assert_eq!(rig.file(NEW_TMP), None, "{name}");
        assert_eq!(rig.file(PLAN_TXT), None, "{name}");
    }
}

#[test]
fn a_release_that_is_not_listed_or_not_usable_does_not_fit_and_a_silent_manifest_pauses() {
    let mut rig = Rig::new();
    let (end, _) = rig.run(Want::Release(v("0.9.0")), nothing);
    assert_eq!(
        end,
        InstallEnd::Cannot(Missing::Fit(Refusal::Inconsistent)),
        "not in the list"
    );

    let mut rig = Rig::new();
    rig.net.releases.manifest_ignored("v0.2.0").unwrap();
    let (end, _) = rig.run(Want::Release(v("0.2.0")), nothing);
    assert_eq!(end, InstallEnd::Cannot(Missing::Fit(Refusal::Inconsistent)));

    let mut rig = Rig::new();
    rig.net.releases.manifest_silent("v0.2.0").unwrap();
    let (end, _) = rig.run(Want::Release(v("0.2.0")), nothing);
    assert_eq!(
        end,
        InstallEnd::Ended(Ended::Paused(Stop::Net(FetchError::Unreachable)))
    );

    let mut rig = Rig::new();
    rig.net.releases.set_data_generation(0);
    let (end, _) = rig.run(Want::Release(v("0.2.0")), nothing);
    assert_eq!(
        end,
        InstallEnd::Cannot(Missing::Fit(Refusal::DataGeneration))
    );
    assert_eq!(rig.file(NEW_TMP), None, "no byte was downloaded");
}

/// The recording gesture during the download stops it at the next poll, the part stays, nothing is kept or handed over.
#[test]
fn a_halt_during_the_download_keeps_the_part_and_hands_nothing_over() {
    let mut rig = Rig::new();
    let (end, told) = rig.run(Want::Release(v("0.2.0")), |event, claim| {
        if matches!(event, RunEvent::Progress { done, .. } if *done >= 20_000) {
            assert!(claim.halt());
        }
    });
    assert_eq!(end, InstallEnd::Ended(Ended::Paused(Stop::Recording)));
    let part = rig.file(NEW_TMP).expect("the part is kept");
    assert!(
        (20_000..20_000 + 2 * (BODY as u64 / 10) as usize).contains(&part.len()),
        "stopped within a tenth of the halt: {}",
        part.len()
    );
    assert_eq!(rig.file(OLD_BIN), None);
    assert_eq!(rig.file(PLAN_TXT), None);
    assert_eq!(rig.hw.restarts(), 0);
    assert!(
        !phases(&told).contains(&Phase::Keeping),
        "the buttons were never the update's"
    );
    let last = told.last().expect("an event");
    assert!(
        matches!(last, RunEvent::Progress { done, .. } if *done == part.len() as u64),
        "the exact part is told at a pause: {last:?}"
    );
    // the next start resumes from the part
    rig.claim = Claim::new();
    let (end, _) = rig.run(Want::Release(v("0.2.0")), nothing);
    assert_eq!(end, InstallEnd::Ended(Ended::HandedOver));
    let requests = rig.net.fetch.requests();
    assert_eq!(requests, [0, part.len() as u64]);
}

/// The gap between the last poll and the keeping: a recording asked for after the image is checked wins, nothing is kept or handed over.
#[test]
fn a_halt_between_the_check_and_the_keeping_wins_over_the_restart() {
    let mut rig = Rig::new();
    let (end, told) = rig.run(Want::Release(v("0.2.0")), |event, claim| {
        if *event == RunEvent::Phase(Phase::Checking) {
            assert!(claim.halt());
        }
    });
    assert_eq!(end, InstallEnd::Ended(Ended::Paused(Stop::Recording)));
    assert_eq!(
        rig.file(NEW_BIN),
        Some(new().bytes()),
        "the image stays for the retry"
    );
    assert_eq!(rig.file(OLD_BIN), None);
    assert_eq!(rig.file(PLAN_TXT), None);
    assert_eq!(rig.hw.restarts(), 0);
    assert!(!phases(&told).contains(&Phase::Keeping));
}

/// From the keeping on the buttons are the update's: a halt then is refused and the hand-over goes on.
#[test]
fn a_halt_after_the_keeping_began_is_refused() {
    let mut rig = Rig::new();
    let refused = std::cell::Cell::new(false);
    let (end, _) = rig.run(Want::Release(v("0.2.0")), |event, claim| {
        if *event == RunEvent::Phase(Phase::Keeping) {
            refused.set(!claim.halt());
        }
    });
    assert!(refused.get(), "the claim was taken");
    assert_eq!(end, InstallEnd::Ended(Ended::HandedOver));
    assert_eq!(rig.hw.restarts(), 1);
}

#[test]
fn the_kept_previous_version_and_the_owners_file_install_without_the_network() {
    // the previous version: OLD.BIN becomes NEW.BIN and A's own image becomes the new OLD.BIN (the two swap)
    let mut rig = Rig::new();
    let previous = Image::of("0.0.9").body(BODY);
    rig.vfs.put(OLD_BIN, &previous.bytes());
    let (end, told) = rig.run(Want::Previous, nothing);
    assert_eq!(end, InstallEnd::Ended(Ended::HandedOver));
    assert_eq!(rig.lists(), 0);
    assert_eq!(rig.file(NEW_BIN), Some(previous.bytes()));
    assert_eq!(rig.file(OLD_BIN), Some(old().bytes()));
    assert_eq!(
        phases(&told),
        [Phase::Checking, Phase::Keeping, Phase::HandingOver]
    );
    let plan = Plan::decode(&rig.file(PLAN_TXT).unwrap()).unwrap();
    assert_eq!(plan.new, v("0.0.9"));

    // no previous version on the card
    let mut rig = Rig::new();
    let (end, _) = rig.run(Want::Previous, nothing);
    assert_eq!(
        end,
        InstallEnd::Ended(Ended::Failed(
            nota_core::update::flow::install::Failure::Card
        ))
    );
    assert_eq!(rig.file(PLAN_TXT), None);

    // the owner's file
    let mut rig = Rig::new();
    let file = Image::of("0.3.0").body(BODY);
    rig.vfs.put(FIRMWARE_BIN, &file.bytes());
    let offer = CardOffer {
        version: v("0.3.0"),
        data_gen: K_DATA_GEN,
        min_updater: 1,
        sha256: file.sha256(),
        relation: Relation::Newer,
        failed: false,
    };
    let (end, _) = rig.run(Want::Card(offer), nothing);
    assert_eq!(end, InstallEnd::Ended(Ended::HandedOver));
    assert_eq!(rig.file(NEW_BIN), Some(file.bytes()));
    assert_eq!(rig.file(FIRMWARE_BIN), None, "moved");
}
