// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A's update flow, part 2, over the real card files: the download, the keeping of the old version, the hand-over and the trial, with A's code
//! (`update::flow`) on `nota_storage::updfiles::UpdFiles` over a `MemVfs`, the fake release (`FakeFetch`), the owner's side (`FakeWatch`), and
//! the board's slots and B (`UpdHw`, the real `Updater`) in between. A boot plays the bootloader: B while it is the boot target, then A on
//! trial until the test says it reaches its healthy start or crashes.

use nota_core::card_path;
use nota_core::params::{
    K_BOARD_ID, K_DATA_GEN, K_UPDATER_VERSION, P_UPD_DL_MAX, P_UPD_HEALTHY, P_UPD_ROOM,
};
use nota_core::update::check::{Expect, Refusal, Verifier};
use nota_core::update::flow::card::CardScan;
use nota_core::update::flow::install::{install, Ended, Failure, Job, Ports, Source, Stop};
use nota_core::update::flow::ports::{FetchError, Keep, Phase, Rollback};
use nota_core::update::flow::start::{can_start, Busy, Facts, Missing};
use nota_core::update::flow::store::{Key, Kv, UpdState, Value, Write};
use nota_core::update::flow::trial::{Begun, BootPorts, Healthy, Notice};
use nota_core::update::flow::Flow;
use nota_core::update::image::{ImageError, ImageSource};
use nota_core::update::manifest::Ota;
use nota_core::update::plan::{Outcome, Plan, Step, NO_OLD};
use nota_core::update::updater::{
    Card, Ended as BEnded, Fault, Need, Ota0, Ports as BPorts, UpdSettings, Updater, Wake,
};
use nota_core::update::version::Version;
use nota_core::Clock;
use nota_sim::fetch::{FakeFetch, FakeWatch};
use nota_sim::releases::MemUpd;
use nota_sim::updater::images::{AcceptKey, Image, Signer, OURS};
use nota_sim::updater::{Slot, UpdHw};
use nota_sim::SimClock;
use nota_storage::updfiles::{Part, UpdFiles};
use nota_storage::{MemVfs, Persistence};

const NEW_TMP: &str = card_path!("UPD/NEW.TMP");
const NEW_BIN: &str = card_path!("UPD/NEW.BIN");
const OLD_BIN: &str = card_path!("UPD/OLD.BIN");
const PLAN_TXT: &str = card_path!("UPD/PLAN.TXT");
const FIRMWARE_BIN: &str = card_path!("FIRMWARE.BIN");

/// Long enough for three reads of a 16 KiB buffer and a few of `piece`.
const BODY: usize = 30_000;
const PIECE: usize = 4096;

fn old() -> Image {
    Image::of("0.1.0").body(BODY)
}

fn new() -> Image {
    Image::of("0.2.0").body(BODY)
}

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn ota_of(image: &Image) -> Ota {
    Ota {
        size: image.bytes().len() as u64,
        sha256: image.sha256(),
        data_generation: K_DATA_GEN,
        min_updater: 1,
    }
}

/// B's `upd.fail` is the same NVS A reads.
struct KvSettings(MemUpd);

impl UpdSettings for KvSettings {
    fn mark_failed(&mut self, version: &Version) -> Result<(), Fault> {
        let state = UpdState::load(&mut self.0);
        state
            .mark_failed(version.clone())
            .commit(&mut self.0)
            .map_err(|_| Fault)
    }
}

/// A's slot with calls that can be made to fail.
struct Stubborn {
    hw: UpdHw,
    no_updater: bool,
    no_valid: bool,
}

impl Rollback for Stubborn {
    fn pending(&self) -> Result<bool, Fault> {
        self.hw.pending()
    }
    fn mark_valid(&mut self) -> Result<(), Fault> {
        if self.no_valid {
            return Err(Fault);
        }
        self.hw.mark_valid()
    }
    fn arm_restart(&mut self, after: nota_core::time::Millis) {
        self.hw.arm_restart(after);
    }
    fn cancel_restart(&mut self) {
        self.hw.cancel_restart();
    }
    fn boot_updater(&mut self) -> Result<(), Fault> {
        if self.no_updater {
            return Err(Fault);
        }
        self.hw.boot_updater()
    }
    fn restart(&mut self) {
        Rollback::restart(&mut self.hw);
    }
}

/// An image whose reads fail from `bad` on.
struct Failing<'a> {
    bytes: &'a [u8],
    bad: u64,
}

impl ImageSource for Failing<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        if offset + buf.len() as u64 > self.bad {
            return Err(ImageError::Read);
        }
        self.bytes.read_at(offset, buf)
    }
}

#[derive(Default)]
struct Settled {
    /// Every A that started, in order.
    ran: Vec<Version>,
    notices: Vec<Notice>,
    asleep: Option<Need>,
}

struct Rig {
    clock: SimClock,
    hw: UpdHw,
    vfs: MemVfs,
    files: UpdFiles<MemVfs>,
    store: MemUpd,
    watch: FakeWatch,
    trusted: Vec<[u8; 32]>,
}

impl Rig {
    /// A runs version 0.1.0 and is valid; the card is empty.
    fn new() -> Rig {
        let hw = UpdHw::new();
        hw.install_a(&old());
        let vfs = MemVfs::new();
        Rig {
            clock: SimClock::new(),
            hw,
            files: UpdFiles::new(vfs.clone()),
            vfs,
            store: MemUpd::new(),
            watch: FakeWatch::new(),
            trusted: vec![OURS.digest()],
        }
    }

    fn fetch_of(image: &Image) -> FakeFetch {
        let fetch = FakeFetch::serving(&image.bytes());
        fetch.piece(PIECE);
        fetch
    }

    fn run(
        &mut self,
        source: Source<'_>,
        own: &dyn ImageSource,
        rollback: &mut dyn Rollback,
    ) -> Ended {
        let trusted = self.trusted.clone();
        let running = v("0.1.0");
        let verifier = AcceptKey(true);
        let job = Job {
            running: &running,
            own,
            expect: Expect {
                board: K_BOARD_ID,
                device_gen: K_DATA_GEN,
                updater_version: K_UPDATER_VERSION,
                trusted: &trusted,
                manifest: None,
            },
            verifier: &verifier as &dyn Verifier,
        };
        let mut watch = self.watch.clone();
        let mut ports = Ports {
            files: &mut self.files,
            watch: &mut watch,
            clock: &self.clock,
            rollback,
        };
        install(source, job, &mut ports)
    }

    fn download_ota(&mut self, fetch: &mut FakeFetch, ota: &Ota) -> Ended {
        let own = old().bytes();
        let mut hw = self.hw.clone();
        self.run(Source::Download { ota, fetch }, &own, &mut hw)
    }

    fn download(&mut self, fetch: &mut FakeFetch, image: &Image) -> Ended {
        self.download_ota(fetch, &ota_of(image))
    }

    fn plan(&self) -> Option<Plan> {
        self.files
            .read_plan()
            .unwrap()
            .map(|bytes| Plan::decode(&bytes).unwrap())
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.vfs.contents(path)
    }

    fn commit(&self, writes: &[Write]) {
        for write in writes {
            write.commit(&mut self.store.clone()).unwrap();
        }
    }

    fn state(&self) -> UpdState {
        UpdState::load(&mut self.store.clone())
    }

    fn run_b(&mut self) -> BEnded {
        let trusted = self.trusted.clone();
        let expect = Expect {
            board: K_BOARD_ID,
            device_gen: K_DATA_GEN,
            updater_version: K_UPDATER_VERSION,
            trusted: &trusted,
            manifest: None,
        };
        let verifier = AcceptKey(true);
        let (mut flash, mut otadata, mut power, mut screens) = (
            self.hw.clone(),
            self.hw.clone(),
            self.hw.clone(),
            self.hw.clone(),
        );
        let mut settings = KvSettings(self.store.clone());
        let ports = BPorts {
            flash: &mut flash,
            otadata: &mut otadata,
            card: &mut self.files,
            power: &mut power,
            screens: &mut screens,
            settings: &mut settings,
        };
        Updater::new(ports, expect, &verifier).run(Wake::Power)
    }

    /// A starts: its flow is built from the NVS and reads the slot and the plan.
    fn boot_a(&mut self, rollback: &mut dyn Rollback) -> (Flow, Version, Begun) {
        let version = self.hw.flash_version();
        let mut flow = Flow::new(self.state());
        let mut watch = self.watch.clone();
        let begun = flow.begin_boot(
            &mut BootPorts {
                files: &mut self.files,
                rollback,
                watch: &mut watch,
            },
            &version,
        );
        self.commit(&begun.writes);
        (flow, version, begun)
    }

    fn healthy(
        &mut self,
        flow: &mut Flow,
        version: &Version,
        rollback: &mut dyn Rollback,
    ) -> Healthy {
        let mut watch = self.watch.clone();
        let healthy = flow.healthy_start(
            &mut BootPorts {
                files: &mut self.files,
                rollback,
                watch: &mut watch,
            },
            version,
            K_DATA_GEN,
        );
        self.commit(&healthy.writes);
        healthy
    }

    /// The bootloader's loop until an A is healthy or B sleeps; `works` says which versions reach their healthy start.
    fn settle(&mut self, works: &dyn Fn(&Version) -> bool) -> Settled {
        let mut out = Settled::default();
        for _ in 0..12 {
            match self.hw.boot_slot() {
                Slot::Updater => {
                    if let BEnded::Slept(need) = self.run_b() {
                        out.asleep = Some(need);
                        return out;
                    }
                }
                Slot::Ota0 => {
                    let mut hw = self.hw.clone();
                    let (mut flow, version, begun) = self.boot_a(&mut hw);
                    out.ran.push(version.clone());
                    out.notices.extend(begun.notice);
                    if !works(&version) {
                        self.hw.crash_in_trial();
                        continue;
                    }
                    let healthy = self.healthy(&mut flow, &version, &mut hw);
                    out.notices.extend(healthy.notice);
                    return out;
                }
            }
        }
        panic!("the device never settled");
    }

    /// Power returns after a cut: what the card kept becomes the card.
    fn reboot(&mut self, keep: Persistence) {
        self.vfs = self.vfs.reboot(keep);
        self.files = UpdFiles::new(self.vfs.clone());
        self.hw.restore_power();
    }
}

fn all_work(_: &Version) -> bool {
    true
}

fn first_run_phases(watch: &FakeWatch) -> Vec<Phase> {
    watch.phases()
}

// ---- the whole way ----

#[test]
fn a_download_is_kept_checked_installed_and_proves_itself() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);

    assert_eq!(fetch.requests(), vec![0], "one fresh request");
    assert_eq!(fetch.closed(), 1, "the radio is not needed after the body");
    assert_eq!(rig.file(NEW_TMP), None, "the temp became NEW.BIN");
    assert_eq!(rig.file(NEW_BIN), Some(new().bytes()));
    assert_eq!(rig.file(OLD_BIN), Some(old().bytes()), "X is kept, whole");
    let plan = rig.plan().expect("a plan");
    assert_eq!(plan.step, Step::CopyNew);
    assert_eq!((plan.tries, &plan.outcome), (0, &Outcome::Ok));
    assert_eq!(
        (plan.new.clone(), plan.new_sha),
        (v("0.2.0"), new().sha256())
    );
    assert_eq!(
        (plan.old.clone(), plan.old_sha),
        (v("0.1.0"), old().sha256())
    );
    assert_eq!(rig.hw.boot_slot(), Slot::Updater);
    assert_eq!(rig.hw.restarts(), 1);
    assert_eq!(
        first_run_phases(&rig.watch),
        [
            Phase::Downloading,
            Phase::Checking,
            Phase::Keeping,
            Phase::HandingOver
        ]
    );

    // B installs Y, which starts on trial.
    assert_eq!(rig.run_b(), BEnded::Restarted);
    assert!(rig.hw.flash_holds(&new()));
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
    let mut hw = rig.hw.clone();
    let (mut flow, version, begun) = rig.boot_a(&mut hw);
    assert_eq!(version, v("0.2.0"));
    assert_eq!(begun.notice, None, "nothing is announced before it works");
    assert!(
        flow.trial_pending() && !flow.may_sleep(),
        "no sleep on trial"
    );
    assert_eq!(rig.watch.phase(), Phase::Trial);
    assert_eq!(rig.hw.trial_timer(), Some(P_UPD_HEALTHY));
    assert_eq!(rig.file(NEW_BIN), Some(new().bytes()), "kept until valid");
    let settled = rig.healthy(&mut flow, &version, &mut hw);
    assert!(settled.valid);
    assert_eq!(settled.notice, Some(Notice::Updated(v("0.2.0"))));
    assert!(flow.may_sleep() && !flow.trial_pending());
    assert_eq!(rig.hw.trial_timer(), None, "the timer is cancelled");
    assert_eq!(rig.hw.ota0_state(), Ota0::Valid);
    assert_eq!(rig.file(NEW_BIN), None, "the download is gone");
    assert_eq!(rig.file(OLD_BIN), Some(old().bytes()), "X's file stays");
    assert_eq!(rig.plan().unwrap().step, Step::Done);
    assert_eq!(rig.plan().unwrap().outcome, Outcome::Ok);
    assert_eq!(rig.state().data_gen, K_DATA_GEN, "upd.gen written");
    assert_eq!(rig.watch.phase(), Phase::Idle);

    // The next start finds the finished line and removes it without a word.
    let mut hw = rig.hw.clone();
    let (flow, _, begun) = rig.boot_a(&mut hw);
    assert_eq!(begun.notice, None, "shown once");
    assert_eq!(rig.plan(), None);
    assert!(flow.may_sleep());
    assert_eq!(rig.file(NEW_BIN), None);
}

#[test]
fn only_upd_keys_are_written_and_only_gen_by_a_good_update() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    rig.download(&mut fetch, &new());
    rig.settle(&all_work);
    assert_eq!(rig.store.writes(), vec!["upd.gen"]);
}

// ---- an A that crashes before its healthy start ----

#[test]
fn a_version_that_never_proves_itself_gives_the_old_one_back_and_is_not_offered() {
    let mut rig = Rig::new();
    // The look offered it earlier.
    let release_z = Image::of("0.3.0").body(BODY);
    let offered = Write::Offer(Some(
        nota_core::update::flow::store::StoredOffer::decode("0.3.0|1800000000|").unwrap(),
    ));
    rig.commit(&[offered]);
    let mut fetch = Rig::fetch_of(&release_z);
    assert_eq!(rig.download(&mut fetch, &release_z), Ended::HandedOver);
    let timer_seen = {
        assert_eq!(rig.run_b(), BEnded::Restarted);
        let mut hw = rig.hw.clone();
        let (_, version, _) = rig.boot_a(&mut hw);
        assert_eq!(version, v("0.3.0"));
        rig.hw.trial_timer()
    };
    assert_eq!(timer_seen, Some(P_UPD_HEALTHY));
    // It restarts before Home is drawn: the bootloader marks it aborted.
    rig.hw.crash_in_trial();

    let settled = rig.settle(&|version| *version == v("0.1.0"));
    assert_eq!(settled.ran, vec![v("0.1.0")], "B put X back by itself");
    assert_eq!(
        settled.notices,
        vec![Notice::Failed {
            failed: v("0.3.0"),
            back_on: v("0.1.0")
        }],
        "'Update to Z failed, back on X'"
    );
    assert!(rig.hw.flash_holds(&old()));
    assert_eq!(rig.state().failed.versions(), [v("0.3.0")]);
    assert_eq!(rig.plan(), None, "the line was shown once and removed");
    assert_eq!(rig.file(OLD_BIN), Some(old().bytes()));

    let mut hw = rig.hw.clone();
    let (flow, _, begun) = rig.boot_a(&mut hw);
    assert_eq!(begun.notice, None, "once");
    assert!(
        !flow.offers(&v("0.1.0")).any(),
        "Z is not offered again, though the look stored it"
    );
}

#[test]
fn a_failed_result_left_for_a_valid_a_is_shown_once_and_removed() {
    // B found the new image unusable before it erased anything: ota_0 still held X, the line says `done|failed:Z`.
    let mut rig = Rig::new();
    let plan = Plan {
        outcome: Outcome::Failed(v("0.2.0")),
        ..Plan::new(
            Step::Done,
            v("0.2.0"),
            new().sha256(),
            v("0.1.0"),
            old().sha256(),
        )
    };
    rig.files.write_plan(&plan.encode()).unwrap();
    let mut hw = rig.hw.clone();
    let (flow, _, begun) = rig.boot_a(&mut hw);
    assert_eq!(
        begun.notice,
        Some(Notice::Failed {
            failed: v("0.2.0"),
            back_on: v("0.1.0")
        })
    );
    assert_eq!(rig.plan(), None);
    assert_eq!(rig.state().failed.versions(), [v("0.2.0")]);
    assert!(flow.may_sleep());
}

#[test]
fn the_trial_that_cannot_mark_itself_valid_keeps_its_timer_and_stays_awake() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    rig.download(&mut fetch, &new());
    rig.run_b();
    let mut stubborn = Stubborn {
        hw: rig.hw.clone(),
        no_updater: false,
        no_valid: true,
    };
    let (mut flow, version, _) = rig.boot_a(&mut stubborn);
    let healthy = rig.healthy(&mut flow, &version, &mut stubborn);
    assert!(!healthy.valid);
    assert_eq!((healthy.notice, healthy.writes), (None, vec![]));
    assert!(flow.trial_pending() && !flow.may_sleep());
    assert_eq!(rig.hw.trial_timer(), Some(P_UPD_HEALTHY), "B is next");
    assert_eq!(rig.file(NEW_BIN), Some(new().bytes()), "nothing is deleted");
    assert_eq!(rig.plan().unwrap().step, Step::TrialNew);
}

#[test]
fn a_cut_after_the_slot_became_valid_finishes_the_plan_at_the_next_start() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    rig.download(&mut fetch, &new());
    rig.run_b();
    // A marked itself valid and the power went before the plan, NEW.BIN and upd.gen were done.
    rig.hw.set_ota0(Ota0::Valid);
    assert_eq!(rig.plan().unwrap().step, Step::TrialNew);
    let mut hw = rig.hw.clone();
    let (flow, _, begun) = rig.boot_a(&mut hw);
    assert_eq!(begun.notice, Some(Notice::Updated(v("0.2.0"))));
    assert_eq!(rig.plan().unwrap().step, Step::Done);
    assert_eq!(rig.file(NEW_BIN), None);
    assert!(flow.may_sleep(), "a valid slot is no trial");
}

#[test]
fn a_plan_that_is_not_about_the_running_image_is_removed_and_says_nothing() {
    for (step, new_v, old_v) in [
        (Step::CopyNew, "0.2.0", "0.1.0"),
        (Step::Stuck, "0.2.0", "0.1.0"),
        (Step::CopyOld, "0.2.0", "0.1.0"),
        (Step::TrialNew, "0.9.0", "0.8.0"),
        (Step::TrialOld, "0.9.0", "0.8.0"),
    ] {
        let mut rig = Rig::new();
        let plan = Plan::new(step, v(new_v), [3; 32], v(old_v), NO_OLD);
        rig.files.write_plan(&plan.encode()).unwrap();
        let mut hw = rig.hw.clone();
        let (flow, _, begun) = rig.boot_a(&mut hw);
        assert_eq!(begun, Begun::default(), "{step:?}");
        assert_eq!(rig.plan(), None, "{step:?}");
        assert!(flow.may_sleep(), "{step:?}");
    }
}

#[test]
fn a_damaged_plan_line_is_no_plan_and_never_a_panic() {
    for bytes in [
        &b"1|copy-new|0.2.0|zz"[..],
        &[0xff, 0xfe, 0x00][..],
        &[b'a'; 400][..],
    ] {
        let mut rig = Rig::new();
        rig.vfs.put(PLAN_TXT, bytes);
        let mut hw = rig.hw.clone();
        let (flow, _, begun) = rig.boot_a(&mut hw);
        assert_eq!(begun, Begun::default());
        assert!(flow.may_sleep());
    }
}

/// Rule 4: `PLAN.TXT` is outside bytes. Every cut and every flipped byte of a real line, on a slot that is valid and one that is on trial,
/// is read, acted on or ignored, never a panic, and a healthy start still follows.
#[test]
fn every_cut_and_flipped_byte_of_a_plan_line_is_survived() {
    let line = Plan {
        outcome: Outcome::Failed(v("0.2.0")),
        ..Plan::new(
            Step::TrialOld,
            v("0.2.0"),
            new().sha256(),
            v("0.1.0"),
            old().sha256(),
        )
    }
    .encode();
    let mut samples: Vec<Vec<u8>> = (0..=line.len()).map(|n| line[..n].to_vec()).collect();
    for at in 0..line.len() {
        for flip in [0x01u8, 0x80, 0xff] {
            let mut bytes = line.clone();
            bytes[at] ^= flip;
            samples.push(bytes);
        }
    }
    for bytes in samples {
        for trial in [false, true] {
            let mut rig = Rig::new();
            rig.hw.set_ota0(if trial { Ota0::New } else { Ota0::Valid });
            rig.vfs.put(PLAN_TXT, &bytes);
            let mut hw = rig.hw.clone();
            let (mut flow, version, _) = rig.boot_a(&mut hw);
            let healthy = rig.healthy(&mut flow, &version, &mut hw);
            assert!(healthy.valid, "{bytes:?}");
            assert!(flow.may_sleep(), "{bytes:?}");
        }
    }
}

#[test]
fn upd_gen_only_rises() {
    let mut rig = Rig::new();
    rig.commit(&[Write::Gen(5)]);
    let mut hw = rig.hw.clone();
    let (mut flow, version, _) = rig.boot_a(&mut hw);
    let healthy = rig.healthy(&mut flow, &version, &mut hw);
    assert_eq!(
        healthy.writes,
        vec![],
        "a build that runs generation 1 keeps 5"
    );
    assert_eq!(rig.state().data_gen, 5);

    let mut fresh = Rig::new();
    let mut hw = fresh.hw.clone();
    let (mut flow, version, _) = fresh.boot_a(&mut hw);
    let healthy = fresh.healthy(&mut flow, &version, &mut hw);
    assert_eq!(healthy.writes, vec![Write::Gen(K_DATA_GEN)]);
    let again = fresh.healthy(&mut flow, &version, &mut hw);
    assert_eq!(again.writes, vec![], "a second call changes nothing");
}

// ---- the conditions ----

#[test]
fn a_start_that_lacks_a_condition_changes_nothing() {
    let rig = Rig::new();
    let events = rig.vfs.events();
    let battery = nota_core::battery::BatteryReading::new(3_600, 12).unwrap();
    let fine = Facts {
        card_free: Some(P_UPD_ROOM.get()),
        battery: nota_core::battery::BatteryReading::new(4_000, 90).unwrap(),
        usb: false,
        busy: Busy::Idle,
        updater_slot: true,
    };
    assert_eq!(can_start(&fine, Ok(())), Ok(()));
    for (facts, want) in [
        (Facts { battery, ..fine }, Missing::Battery),
        (
            Facts {
                card_free: Some(P_UPD_ROOM.get() - 1),
                ..fine
            },
            Missing::Room,
        ),
        (
            Facts {
                busy: Busy::Recording,
                ..fine
            },
            Missing::Recording,
        ),
        (
            Facts {
                updater_slot: false,
                ..fine
            },
            Missing::Slot,
        ),
    ] {
        assert_eq!(can_start(&facts, Ok(())), Err(want));
    }
    assert_eq!(rig.vfs.events(), events, "the card was not touched");
    assert_eq!(rig.watch.phases(), vec![], "no screen of the update");
    assert_eq!(rig.hw.restarts(), 0);
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
}

// ---- the download ----

#[test]
fn an_interrupted_download_resumes_from_the_part_on_the_card() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    fetch.cut_at(2 * PIECE + 100);
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Paused(Stop::Net(FetchError::Cut))
    );
    assert_eq!(fetch.closed(), 1);
    let part = rig.file(NEW_TMP).expect("the part is kept");
    assert_eq!(part.len(), 2 * PIECE + 100);
    assert_eq!(part[..], new().bytes()[..part.len()]);
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0, "A runs on unchanged");
    assert_eq!(rig.plan(), None);
    assert_eq!(rig.watch.phase(), Phase::Idle);

    fetch.heal();
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    assert_eq!(fetch.requests(), vec![0, part.len() as u64], "a Range");
    assert_eq!(rig.file(NEW_BIN), Some(new().bytes()));
    let settled = rig.settle(&all_work);
    assert_eq!(settled.ran, vec![v("0.2.0")]);
}

#[test]
fn a_server_that_ignores_range_restarts_the_part() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    fetch.cut_at(PIECE);
    rig.download(&mut fetch, &new());
    fetch.heal();
    fetch.ignore_range();
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    assert_eq!(rig.file(NEW_BIN), Some(new().bytes()), "no doubled prefix");
}

#[test]
fn a_body_that_ends_short_keeps_the_part_and_one_that_is_too_long_is_refused() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    fetch.ends_at(3 * PIECE);
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Paused(Stop::Net(FetchError::Cut))
    );
    assert_eq!(rig.file(NEW_TMP).unwrap().len(), 3 * PIECE);

    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    fetch.too_long(10);
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Refused(Refusal::Size)
    );
    assert_eq!(
        rig.file(NEW_TMP),
        None,
        "a file the manifest does not describe goes"
    );
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
}

#[test]
fn a_refused_request_leaves_nothing_on_the_card() {
    for error in [FetchError::Unreachable, FetchError::Refused] {
        let mut rig = Rig::new();
        let mut fetch = Rig::fetch_of(&new());
        fetch.refuse(error);
        assert_eq!(
            rig.download(&mut fetch, &new()),
            Ended::Paused(Stop::Net(error))
        );
        assert_eq!(rig.file(NEW_TMP), None);
        assert_eq!(fetch.closed(), 1);
        assert_eq!(rig.watch.phase(), Phase::Idle);
    }
}

#[test]
fn the_download_stops_at_p_upd_dl_max_and_keeps_the_part() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    // Six reads take exactly P_UPD_DL_MAX: the seventh is not made.
    let per_read = P_UPD_DL_MAX.get() / 6;
    fetch.slow(&rig.clock, per_read);
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Paused(Stop::TimeUp)
    );
    assert_eq!(fetch.reads(), 6);
    assert_eq!(
        rig.file(NEW_TMP).unwrap().len(),
        6 * PIECE,
        "the part stays"
    );
    assert_eq!(fetch.closed(), 1, "the radio ends with the download");
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);

    // The next start has its own ten minutes and resumes.
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    assert_eq!(fetch.requests(), vec![0, 6 * PIECE as u64]);
}

#[test]
fn a_download_that_is_fast_enough_is_not_stopped() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    fetch.slow(&rig.clock, P_UPD_DL_MAX.get() / 12);
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    assert!(rig.clock.now() < P_UPD_DL_MAX);
}

// ---- recording first ----

#[test]
fn the_recording_gesture_stops_the_download_at_once_and_the_next_start_resumes() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    rig.watch.record_at(2 * PIECE as u64);
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Paused(Stop::Recording)
    );
    assert_eq!(
        rig.file(NEW_TMP).unwrap().len(),
        2 * PIECE,
        "not one piece more than the gesture met"
    );
    assert_eq!(fetch.reads(), 2);
    assert_eq!(fetch.closed(), 1);
    let phases = rig.watch.phases();
    assert!(
        phases.iter().all(|p| !p.owns_buttons()),
        "the buttons stayed the owner's, so the gesture reached the recorder: {phases:?}"
    );
    assert_eq!(rig.watch.phase(), Phase::Idle);
    assert_eq!(rig.plan(), None, "nothing was kept or handed over");
    assert_eq!(rig.file(OLD_BIN), None);
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
    assert_eq!(rig.hw.restarts(), 0);

    // The recording is over; the next start resumes.
    rig.watch.recording_over();
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    assert_eq!(fetch.requests(), vec![0, 2 * PIECE as u64]);
}

#[test]
fn a_gesture_during_the_last_piece_keeps_the_whole_part_and_hands_over_nothing() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    let size = new().bytes().len() as u64;
    rig.watch.record_at(size);
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Paused(Stop::Recording)
    );
    assert_eq!(rig.file(NEW_TMP).unwrap().len() as u64, size);
    assert_eq!(rig.file(OLD_BIN), None);
    rig.watch.recording_over();
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    assert_eq!(fetch.requests(), vec![0], "the whole part needs no request");
}

#[test]
fn a_recording_wanted_when_the_image_is_ready_is_not_interrupted_by_a_hand_over() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    rig.vfs.put(NEW_BIN, &new().bytes());
    rig.watch.record_now();
    assert_eq!(
        rig.download(&mut fetch, &new()),
        Ended::Paused(Stop::Recording)
    );
    assert_eq!(
        fetch.requests(),
        Vec::<u64>::new(),
        "a checked NEW.BIN needs no download"
    );
    assert_eq!(rig.file(OLD_BIN), None, "nothing is kept while it records");
    assert_eq!(rig.plan(), None);
    assert!(!rig.watch.phases().iter().any(|p| p.owns_buttons()));
    assert_eq!(rig.hw.restarts(), 0);
}

#[test]
fn the_buttons_are_the_updates_from_the_keeping_to_the_healthy_start() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    rig.download(&mut fetch, &new());
    let phases = rig.watch.phases();
    let owned: Vec<Phase> = phases
        .iter()
        .copied()
        .filter(|p| p.owns_buttons())
        .collect();
    assert_eq!(owned, [Phase::Keeping, Phase::HandingOver]);
    assert_eq!(
        phases.last(),
        Some(&Phase::HandingOver),
        "not released by the restart"
    );
    let first_owned = phases.iter().position(|p| p.owns_buttons()).unwrap();
    assert!(phases[..first_owned]
        .iter()
        .all(|p| matches!(p, Phase::Downloading | Phase::Checking)));
    rig.settle(&all_work);
    assert_eq!(rig.watch.phases().last(), Some(&Phase::Idle));
    assert!(rig.watch.phases().contains(&Phase::Trial));
}

// ---- a failed check deletes the file ----

#[test]
fn a_download_that_fails_its_check_is_deleted_and_says_why() {
    let cases: [(&str, Image, Option<Ota>, Refusal); 5] = [
        (
            "other bytes than the manifest",
            new().body(BODY + 5_000),
            None,
            Refusal::Size,
        ),
        (
            "same size, other hash",
            new(),
            Some(Ota {
                sha256: [9; 32],
                ..ota_of(&new())
            }),
            Refusal::Hash,
        ),
        (
            "an unknown signer",
            new().signed_by(Signer(7)),
            None,
            Refusal::UnknownKey,
        ),
        (
            "another board",
            new().for_board("some-other-board"),
            None,
            Refusal::OtherBoard,
        ),
        (
            "an older data generation",
            Image {
                data_gen: 0,
                ..new()
            },
            None,
            Refusal::OlderData,
        ),
    ];
    for (label, served, ota, want) in cases {
        let mut rig = Rig::new();
        rig.commit(&[Write::Gen(K_DATA_GEN)]);
        let ota = ota.unwrap_or_else(|| match want {
            Refusal::Size => ota_of(&new()),
            _ => ota_of(&served),
        });
        let mut fetch = Rig::fetch_of(&served);
        assert_eq!(
            rig.download_ota(&mut fetch, &ota),
            Ended::Refused(want),
            "{label}"
        );
        assert_eq!(rig.file(NEW_TMP), None, "{label}: deleted");
        assert_eq!(rig.file(NEW_BIN), None, "{label}");
        assert_eq!(
            rig.file(OLD_BIN),
            None,
            "{label}: nothing kept for a bad image"
        );
        assert_eq!(rig.plan(), None, "{label}");
        assert_eq!(rig.hw.boot_slot(), Slot::Ota0, "{label}: A runs on");
        assert_eq!(rig.watch.phase(), Phase::Idle, "{label}");
    }
}

// ---- keeping the old version ----

#[test]
fn a_running_image_that_cannot_be_read_stops_the_update_and_keeps_nothing() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    let own = old().bytes();
    let broken = Failing {
        bytes: &own,
        bad: 5_000,
    };
    let mut hw = rig.hw.clone();
    let ota = ota_of(&new());
    let got = rig.run(
        Source::Download {
            ota: &ota,
            fetch: &mut fetch,
        },
        &broken,
        &mut hw,
    );
    assert_eq!(got, Ended::Failed(Failure::Keep(Keep::Source)));
    assert_eq!(rig.file(OLD_BIN), None, "a half copy is removed");
    assert_eq!(rig.plan(), None);
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
    assert_eq!(rig.hw.restarts(), 0);
    assert_eq!(rig.watch.phase(), Phase::Idle, "the buttons are free again");
    assert_eq!(
        rig.file(NEW_BIN),
        Some(new().bytes()),
        "the checked image stays"
    );

    // The retry needs no second download.
    let mut again = Rig::fetch_of(&new());
    assert_eq!(rig.download(&mut again, &new()), Ended::HandedOver);
    assert_eq!(again.requests(), Vec::<u64>::new());
}

#[test]
fn a_card_that_does_not_hold_what_was_written_stops_the_update() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    let own = old().bytes();
    // A flash image with a different SHA-256 than its read: the source changes between the hash and the copy.
    struct Changing<'a> {
        bytes: &'a [u8],
        calls: std::cell::Cell<u32>,
    }
    impl ImageSource for Changing<'_> {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
            self.bytes.read_at(offset, buf)?;
            self.calls.set(self.calls.get() + 1);
            // The hash reads 1 KiB at a time and sees the image; the copy reads in `K_DL_CHUNK` pieces and sees one bit flipped.
            if buf.len() > 1024 && offset == 0 {
                buf[0] ^= 1;
            }
            Ok(())
        }
    }
    let changing = Changing {
        bytes: &own,
        calls: std::cell::Cell::new(0),
    };
    let mut hw = rig.hw.clone();
    let ota = ota_of(&new());
    let got = rig.run(
        Source::Download {
            ota: &ota,
            fetch: &mut fetch,
        },
        &changing,
        &mut hw,
    );
    assert_eq!(got, Ended::Failed(Failure::Keep(Keep::Mismatch)));
    assert_eq!(rig.file(OLD_BIN), None);
    assert_eq!(rig.plan(), None);
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
}

#[test]
fn a_boot_target_that_will_not_change_takes_the_plan_back() {
    let mut rig = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    let own = old().bytes();
    let mut stubborn = Stubborn {
        hw: rig.hw.clone(),
        no_updater: true,
        no_valid: false,
    };
    let ota = ota_of(&new());
    let got = rig.run(
        Source::Download {
            ota: &ota,
            fetch: &mut fetch,
        },
        &own,
        &mut stubborn,
    );
    assert_eq!(got, Ended::Failed(Failure::Handover));
    assert_eq!(rig.plan(), None, "B must not find a line A did not follow");
    assert_eq!(rig.hw.restarts(), 0);
    assert_eq!(rig.watch.phase(), Phase::Idle);
}

// ---- one path for a card file ----

fn scan(rig: &mut Rig, bytes: &[u8]) -> (Flow, nota_core::update::flow::card::CardOffer) {
    rig.vfs.put(FIRMWARE_BIN, bytes);
    let mut flow = Flow::new(rig.state());
    let src = rig.files.source(Part::Firmware).unwrap().unwrap();
    let verifier = AcceptKey(true);
    let trusted = rig.trusted.clone();
    let report = flow.scan_card(
        &src,
        &v("0.1.0"),
        &Expect {
            board: K_BOARD_ID,
            device_gen: K_DATA_GEN,
            updater_version: K_UPDATER_VERSION,
            trusted: &trusted,
            manifest: None,
        },
        &verifier,
    );
    assert_eq!(report.scan, CardScan::Offered);
    let offer = flow.offers(&v("0.1.0")).card.expect("on offer");
    (flow, offer)
}

#[test]
fn a_card_file_takes_the_same_path_as_a_download() {
    let mut downloaded = Rig::new();
    let mut fetch = Rig::fetch_of(&new());
    assert_eq!(downloaded.download(&mut fetch, &new()), Ended::HandedOver);

    let mut owned = Rig::new();
    let (_flow, offer) = scan(&mut owned, &new().bytes());
    let own = old().bytes();
    let mut hw = owned.hw.clone();
    let got = owned.run(Source::Card(&offer), &own, &mut hw);
    assert_eq!(got, Ended::HandedOver);

    assert_eq!(owned.file(FIRMWARE_BIN), None, "moved, not copied");
    for path in [NEW_BIN, OLD_BIN, PLAN_TXT] {
        assert_eq!(owned.file(path), downloaded.file(path), "{path}");
    }
    assert_eq!(owned.hw.boot_slot(), Slot::Updater);
    assert_eq!(
        owned.watch.phases(),
        [Phase::Checking, Phase::Keeping, Phase::HandingOver]
    );
    let settled = owned.settle(&all_work);
    assert_eq!(settled.ran, vec![v("0.2.0")]);
    assert_eq!(settled.notices, vec![Notice::Updated(v("0.2.0"))]);
}

#[test]
fn a_card_file_that_changed_since_the_scan_is_refused_and_left() {
    let mut rig = Rig::new();
    let (_flow, offer) = scan(&mut rig, &new().bytes());
    let other = Image::of("0.3.0").body(BODY).bytes();
    rig.vfs.put(FIRMWARE_BIN, &other);
    let own = old().bytes();
    let mut hw = rig.hw.clone();
    assert_eq!(
        rig.run(Source::Card(&offer), &own, &mut hw),
        Ended::Refused(Refusal::Hash)
    );
    assert_eq!(
        rig.file(FIRMWARE_BIN),
        Some(other),
        "the owner's file stays"
    );
    assert_eq!(rig.file(NEW_BIN), None);
    assert_eq!(rig.plan(), None);
}

#[test]
fn a_card_file_that_is_gone_stops_the_update() {
    let mut rig = Rig::new();
    let (_flow, offer) = scan(&mut rig, &new().bytes());
    rig.files.remove(Part::Firmware).unwrap();
    let own = old().bytes();
    let mut hw = rig.hw.clone();
    assert_eq!(
        rig.run(Source::Card(&offer), &own, &mut hw),
        Ended::Failed(Failure::Card)
    );
    assert_eq!(rig.hw.boot_slot(), Slot::Ota0);
}

// ---- a cut at any moment ----

#[test]
fn a_power_cut_at_any_card_change_of_the_update_leaves_a_device_that_updates_next_time() {
    let total = {
        let mut rig = Rig::new();
        let mut fetch = Rig::fetch_of(&new());
        let before = rig.vfs.events();
        assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
        rig.vfs.events() - before
    };
    assert!(total >= 10, "the update changes the card often: {total}");
    for n in 0..total {
        for torn in [false, true] {
            for keep in [Persistence::Synced, Persistence::Written] {
                let label = format!("cut after {n} of {total}, torn {torn}, {keep:?}");
                let mut rig = Rig::new();
                let mut fetch = Rig::fetch_of(&new());
                rig.vfs.cut_power_after(n, torn);
                let first = rig.download(&mut fetch, &new());
                assert_ne!(first, Ended::HandedOver, "{label}");
                assert!(rig.hw.flash_holds(&old()), "{label}: A's slot is untouched");
                rig.reboot(keep);

                // The device starts again, as A (the boot target never changed or B finds the plan).
                let mut settled = Settled::default();
                if rig.hw.boot_slot() == Slot::Updater {
                    settled = rig.settle(&all_work);
                } else {
                    let mut hw = rig.hw.clone();
                    let (_, _, begun) = rig.boot_a(&mut hw);
                    assert_eq!(begun.notice, None, "{label}");
                    fetch.heal();
                    let mut ended = Ended::Failed(Failure::Card);
                    for _ in 0..2 {
                        ended = rig.download(&mut fetch, &new());
                        if ended == Ended::HandedOver {
                            break;
                        }
                    }
                    assert_eq!(ended, Ended::HandedOver, "{label}");
                    let again = rig.settle(&all_work);
                    settled.ran.extend(again.ran);
                    settled.notices.extend(again.notices);
                }
                assert_eq!(settled.ran.last(), Some(&v("0.2.0")), "{label}");
                assert!(rig.hw.flash_holds(&new()), "{label}");
            }
        }
    }
}

// ---- rule 3: no address or token ever reaches the card or the NVS ----

#[test]
fn nothing_the_flow_writes_holds_the_address_the_image_came_from() {
    let mut rig = Rig::new();
    let secret = "https://objects.example.invalid/dl?token=SECRET-TOKEN-1234";
    let mut fetch = Rig::fetch_of(&new());
    fetch.from_url(secret);
    assert_eq!(rig.download(&mut fetch, &new()), Ended::HandedOver);
    rig.settle(&all_work);
    for path in [NEW_TMP, NEW_BIN, OLD_BIN, PLAN_TXT] {
        if let Some(bytes) = rig.file(path) {
            assert!(
                !bytes.windows(6).any(|w| w == b"SECRET"),
                "{path} holds the address"
            );
        }
    }
    for key in Key::ALL {
        if let Some(value) = rig.store.clone().get(key) {
            let text = match value {
                Value::Str(s) => s,
                Value::Blob(b) => String::from_utf8_lossy(&b).into_owned(),
                other => format!("{other:?}"),
            };
            assert!(!text.contains("SECRET"), "{key:?} holds the address");
        }
    }
    assert!(!format!("{:?}", rig.watch.phases()).contains("SECRET"));
}

#[test]
fn the_update_touches_only_its_own_files_on_the_card() {
    let mut rig = Rig::new();
    let memo = card_path!("MEMO/KEEP.WAV");
    rig.vfs.put(memo, b"a memo");
    let before = rig.vfs.snapshot();
    let mut fetch = Rig::fetch_of(&new());
    rig.download(&mut fetch, &new());
    rig.settle(&all_work);
    let after = rig.vfs.snapshot();
    let others = |snap: &nota_storage::CardSnapshot| -> Vec<(String, Vec<u8>)> {
        snap.files
            .iter()
            .filter(|(path, _, _)| !path.starts_with(nota_core::params::K_UPD_DIR))
            .map(|(path, live, _)| (path.clone(), live.clone()))
            .collect()
    };
    assert_eq!(others(&after), others(&before), "memos and the rest stay");
    let mut ours: Vec<&str> = after
        .files
        .iter()
        .filter(|(path, _, _)| path.starts_with(nota_core::params::K_UPD_DIR))
        .map(|(path, _, _)| path.as_str())
        .collect();
    ours.sort_unstable();
    assert_eq!(
        ours,
        [OLD_BIN, PLAN_TXT],
        "X and the finished line stay, nothing else"
    );
}
