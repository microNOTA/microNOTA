// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A file on the card is checked without a manifest, offered like a download, and a failing
//! one is reported once (its SHA-256 kept); found at start, after the drive and on Check now.

use super::build::Build;
use super::check::{digest_of, Accept, Fake};
use super::flow::{at, ctx, v, Source, T0};
use crate::params::{K_BOARD_ID, K_DATA_GEN, K_UPDATER_VERSION};
use crate::transcribe::session::Station;
use crate::update::check::{Expect, Refusal};
use crate::update::flow::card::{digest, CardScan};
use crate::update::flow::store::{UpdState, Write};
use crate::update::flow::{Flow, Moment};
use crate::update::image::{ImageError, ImageSource};
use crate::update::manifest::{Ota, Relation};
use crate::update::version::Version;
use sha2::{Digest, Sha256};

fn image(version: &str) -> Vec<u8> {
    Build {
        version: version.into(),
        ..Build::a()
    }
    .signed(1)
}

fn expect(trusted: &[[u8; 32]]) -> Expect<'_> {
    Expect {
        board: K_BOARD_ID,
        device_gen: 0,
        updater_version: K_UPDATER_VERSION,
        trusted,
        manifest: None,
    }
}

fn running() -> Version {
    v("0.1.0")
}

#[test]
fn a_good_file_is_offered_with_its_hash_and_relation() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let mut flow = Flow::new(UpdState::default());
    let report = flow.scan_card(
        &bytes[..],
        &running(),
        &expect(&trusted),
        &Fake::new(Accept::All),
    );
    assert_eq!(report.scan, CardScan::Offered);
    assert!(report.writes.is_empty());
    let offered = flow.offers(&running());
    assert!(offered.any());
    let card = offered.card.expect("on offer");
    assert_eq!(card.version, v("0.2.0"));
    assert_eq!(card.sha256, <[u8; 32]>::from(Sha256::digest(&bytes)));
    assert_eq!(card.relation, Relation::Newer);
    assert_eq!((card.data_gen, card.min_updater), (K_DATA_GEN, 1));
}

#[test]
fn an_older_file_is_a_downgrade_and_the_running_version_is_nothing_to_install() {
    let older = image("0.0.9");
    let same = image("0.1.0");
    let mut flow = Flow::new(UpdState::default());
    let trusted = [digest_of(&older)];
    let all = Fake::new(Accept::All);
    assert_eq!(
        flow.scan_card(&older[..], &running(), &expect(&trusted), &all)
            .scan,
        CardScan::Offered
    );
    assert_eq!(
        flow.offers(&running()).card.expect("card").relation,
        Relation::Older
    );
    assert_eq!(
        flow.scan_card(&same[..], &running(), &expect(&trusted), &all)
            .scan,
        CardScan::Running
    );
    assert_eq!(
        flow.offers(&running()).card,
        None,
        "the old offer goes with the scan"
    );
}

#[test]
fn a_failing_file_is_reported_once_then_left_alone() {
    let bytes = image("0.2.0");
    let sha = <[u8; 32]>::from(Sha256::digest(&bytes));
    let none: [[u8; 32]; 0] = [];
    let mut flow = Flow::new(UpdState::default());
    let all = Fake::new(Accept::All);
    let first = flow.scan_card(&bytes[..], &running(), &expect(&none), &all);
    assert_eq!(first.scan, CardScan::Reported(Refusal::UnknownKey));
    assert_eq!(first.writes.len(), 1);
    assert!(matches!(&first.writes[0], Write::Bad(list) if list.contains(&sha)));
    assert_eq!(flow.offers(&running()).card, None);

    // The next start: the same file, the state read back.
    let mut next = Flow::new(flow.state().clone());
    let verifier = Fake::new(Accept::All);
    let second = next.scan_card(&bytes[..], &running(), &expect(&none), &verifier);
    assert_eq!(second.scan, CardScan::Known);
    assert!(second.writes.is_empty());
    assert!(verifier.asked.borrow().is_empty());

    // Another file is a new report.
    let other = image("0.3.0");
    let third = next.scan_card(&other[..], &running(), &expect(&none), &all);
    assert_eq!(third.scan, CardScan::Reported(Refusal::UnknownKey));
}

#[test]
fn a_new_trusted_key_lets_a_reported_file_pass_once_the_list_is_forgotten() {
    let bytes = image("0.2.0");
    let none: [[u8; 32]; 0] = [];
    let all = Fake::new(Accept::All);
    let mut flow = Flow::new(UpdState::default());
    flow.scan_card(&bytes[..], &running(), &expect(&none), &all);
    let forget = flow.state().forget_bad_files().expect("one was kept");
    let mut state = flow.state().clone();
    state.apply(&forget);
    let mut flow = Flow::new(state);
    let trusted = [digest_of(&bytes)];
    let got = flow.scan_card(&bytes[..], &running(), &expect(&trusted), &all);
    assert_eq!(got.scan, CardScan::Offered);
}

#[test]
fn the_check_is_the_cards_without_a_manifest() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let wrong = Ota {
        size: 1,
        sha256: [0; 32],
        data_generation: 1,
        min_updater: 1,
    };
    let with_manifest = Expect {
        manifest: Some(&wrong),
        ..expect(&trusted)
    };
    let mut flow = Flow::new(UpdState::default());
    let got = flow.scan_card(
        &bytes[..],
        &running(),
        &with_manifest,
        &Fake::new(Accept::All),
    );
    assert_eq!(got.scan, CardScan::Offered);
}

#[test]
fn a_file_the_device_cannot_read_the_data_of_or_another_board_is_refused_by_the_same_check() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let all = Fake::new(Accept::All);
    let newer_data = Expect {
        device_gen: K_DATA_GEN + 1,
        ..expect(&trusted)
    };
    let got = Flow::new(UpdState::default()).scan_card(&bytes[..], &running(), &newer_data, &all);
    assert_eq!(got.scan, CardScan::Reported(Refusal::OlderData));
    let other_board = Expect {
        board: "other",
        ..expect(&trusted)
    };
    let got = Flow::new(UpdState::default()).scan_card(&bytes[..], &running(), &other_board, &all);
    assert_eq!(got.scan, CardScan::Reported(Refusal::OtherBoard));
}

#[test]
fn a_version_marked_failed_is_still_the_owners_to_install() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let mut flow = Flow::new(UpdState::default());
    flow.mark_failed(v("0.2.0"));
    flow.scan_card(
        &bytes[..],
        &running(),
        &expect(&trusted),
        &Fake::new(Accept::All),
    );
    assert!(flow.offers(&running()).card.expect("offered").failed);
}

/// A file held in memory, as a trait object.
struct Held(Vec<u8>);

impl ImageSource for Held {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        self.0.read_at(offset, buf)
    }
}

/// A card that fails to read.
struct Glitch;

impl ImageSource for Glitch {
    fn len(&self) -> u64 {
        4096
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<(), ImageError> {
        Err(ImageError::Read)
    }
}

#[test]
fn a_read_error_is_shown_but_not_remembered() {
    let none: [[u8; 32]; 0] = [];
    let mut flow = Flow::new(UpdState::default());
    let all = Fake::new(Accept::All);
    for _ in 0..2 {
        let got = flow.scan_card(&Glitch, &running(), &expect(&none), &all);
        assert_eq!(got.scan, CardScan::Reported(Refusal::Unreadable));
        assert!(got.writes.is_empty(), "the card's fault, not the file's");
    }
    assert!(digest(&Glitch).is_err());
}

#[test]
fn the_files_gone_means_no_offer() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let mut flow = Flow::new(UpdState::default());
    flow.scan_card(
        &bytes[..],
        &running(),
        &expect(&trusted),
        &Fake::new(Accept::All),
    );
    assert_eq!(flow.card_absent().scan, CardScan::Absent);
    assert!(!flow.offers(&running()).any());
}

#[test]
fn check_now_looks_and_scans_the_card_file() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let expect = expect(&trusted);
    let fake = Fake::new(Accept::All);
    let run = running();
    let context = ctx(Moment::CheckNow, at(T0), Station::Joined, &run);
    let mut source = Source::with(&[("v0.3.0", false)]);
    let mut flow = Flow::new(UpdState::default());
    let file = Held(bytes);
    let report = flow.check_now(&context, &mut source, Some((&file, &expect, &fake)));
    assert_eq!(source.lists, 1);
    assert_eq!(report.card.expect("scanned").scan, CardScan::Offered);
    let offers = flow.offers(&run);
    assert_eq!(offers.release.expect("release").version, v("0.3.0"));
    assert_eq!(offers.card.expect("card").version, v("0.2.0"));
}

#[test]
fn a_hotspot_check_now_still_scans_the_card() {
    let bytes = image("0.2.0");
    let trusted = [digest_of(&bytes)];
    let expect = expect(&trusted);
    let fake = Fake::new(Accept::All);
    let run = running();
    let context = ctx(Moment::CheckNow, at(T0), Station::Down, &run);
    let mut source = Source::with(&[]);
    let mut flow = Flow::new(UpdState::default());
    let file = Held(bytes);
    let report = flow.check_now(&context, &mut source, Some((&file, &expect, &fake)));
    assert_eq!(source.lists, 0, "no network, no look");
    assert_eq!(report.card.expect("scanned").scan, CardScan::Offered);
}
