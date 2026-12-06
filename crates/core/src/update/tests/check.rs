// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The image check's order and each refusal, with a fake `Verifier`; the real
//! signatures (good, one bit flipped, an unknown key, the development key) are the `espsecure` fixtures, whose RSA is judged by
//! the `py` step (`tools/release/tests/test_sig_fixtures.py`) and on the board.

use super::build::Build;
use crate::params::{K_BOARD_ID, K_DATA_GEN, K_UPDATER_VERSION};
use crate::update::check::{check, Checked, Expect, Refusal, Verifier};
use crate::update::image::{inspect, ImageError, ImageSource, Kind, SigBlock};
use crate::update::manifest::Ota;
use crate::update::version::Version;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};

pub(super) enum Accept {
    All,
    Nothing,
    Key([u8; 32]),
}

/// A `Verifier` that judges by the block's key digest and remembers every block it was asked about.
pub(super) struct Fake {
    pub accept: Accept,
    pub asked: RefCell<Vec<[u8; 32]>>,
}

impl Fake {
    pub fn new(accept: Accept) -> Fake {
        Fake {
            accept,
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl Verifier for Fake {
    fn verify(&self, block: &SigBlock, _digest: &[u8; 32]) -> bool {
        self.asked.borrow_mut().push(block.key_digest);
        match self.accept {
            Accept::All => true,
            Accept::Nothing => false,
            Accept::Key(key) => block.key_digest == key,
        }
    }
}

/// The flash of the update: the caller erases only after `check` said yes (the check has no write port at all).
struct Flash {
    erases: Cell<u32>,
}

impl Flash {
    fn install(
        &self,
        image: &[u8],
        expect: &Expect<'_>,
        verifier: &dyn Verifier,
    ) -> Result<Checked, Refusal> {
        let checked = check(image, expect, verifier)?;
        self.erases.set(self.erases.get() + 1);
        Ok(checked)
    }
}

pub(super) fn digest_of(image: &[u8]) -> [u8; 32] {
    inspect(image).expect("parses").blocks[0].key_digest
}

fn expect<'a>(trusted: &'a [[u8; 32]], manifest: Option<&'a Ota>) -> Expect<'a> {
    Expect {
        board: K_BOARD_ID,
        device_gen: K_DATA_GEN,
        updater_version: K_UPDATER_VERSION,
        trusted,
        manifest,
    }
}

fn ota_of(image: &[u8]) -> Ota {
    Ota {
        size: image.len() as u64,
        sha256: Sha256::digest(image).into(),
        data_generation: K_DATA_GEN,
        min_updater: 1,
    }
}

/// `check` through the flash: the refusal, and no erase.
fn refused(image: &[u8], expect: &Expect<'_>, verifier: &Fake) -> Refusal {
    let flash = Flash {
        erases: Cell::new(0),
    };
    let why = flash
        .install(image, expect, verifier)
        .expect_err("the image is refused");
    assert_eq!(flash.erases.get(), 0, "a refusal comes before any erase");
    why
}

#[test]
fn a_good_image_passes_and_only_then_the_flash_is_erased() {
    let image = Build::a().signed(1);
    let trusted = [digest_of(&image)];
    let ota = ota_of(&image);
    let flash = Flash {
        erases: Cell::new(0),
    };
    let fake = Fake::new(Accept::All);
    let got = flash
        .install(&image, &expect(&trusted, Some(&ota)), &fake)
        .expect("passes");
    assert_eq!(flash.erases.get(), 1);
    assert_eq!(
        got,
        Checked {
            version: Version::parse("0.1.0-test").expect("version"),
            data_gen: K_DATA_GEN,
            min_updater: 1,
            key_digest: trusted[0],
        }
    );
    assert_eq!(fake.asked.borrow().as_slice(), &trusted);
}

#[test]
fn a_card_file_has_no_manifest_and_passes_on_its_signature() {
    let image = Build::a().signed(1);
    let trusted = [digest_of(&image)];
    assert!(check(
        image.as_slice(),
        &expect(&trusted, None),
        &Fake::new(Accept::All)
    )
    .is_ok());
}

// A wrong hash, a wrong signature, another board, an unknown key, an older data generation.

#[test]
fn a_wrong_hash_or_size_is_refused_before_the_image_is_read() {
    let image = Build::a().signed(1);
    let trusted = [digest_of(&image)];
    let fake = Fake::new(Accept::All);
    let mut ota = ota_of(&image);
    ota.sha256[7] ^= 1;
    assert_eq!(
        refused(&image, &expect(&trusted, Some(&ota)), &fake),
        Refusal::Hash
    );
    let mut ota = ota_of(&image);
    ota.size += 1;
    assert_eq!(
        refused(&image, &expect(&trusted, Some(&ota)), &fake),
        Refusal::Size
    );
    let mut ota = ota_of(&image);
    ota.size -= 1;
    assert_eq!(
        refused(&image, &expect(&trusted, Some(&ota)), &fake),
        Refusal::Size,
        "a cut file is a size mismatch, not a hash one"
    );
    assert!(fake.asked.borrow().is_empty(), "the RSA step never ran");
}

#[test]
fn a_wrong_signature_is_refused() {
    let image = Build::a().signed(1);
    let trusted = [digest_of(&image)];
    let fake = Fake::new(Accept::Nothing);
    assert_eq!(
        refused(&image, &expect(&trusted, None), &fake),
        Refusal::BadSignature
    );
    assert_eq!(fake.asked.borrow().len(), 1, "the verifier said no");
}

#[test]
fn a_block_that_names_another_image_is_refused_without_the_rsa_step() {
    let mut image = Build::a().signed(1);
    let trusted = [digest_of(&image)];
    image[0x300] ^= 0x10;
    let fake = Fake::new(Accept::All);
    assert_eq!(
        refused(&image, &expect(&trusted, None), &fake),
        Refusal::BadSignature
    );
    assert!(fake.asked.borrow().is_empty());
}

#[test]
fn another_board_is_refused() {
    for board in ["waveshare-esp32-s3-epaper-1.54-v1", "x"] {
        let mut build = Build::a();
        build.descriptor.board = board.into();
        let image = build.signed(1);
        let trusted = [digest_of(&image)];
        let fake = Fake::new(Accept::All);
        assert_eq!(
            refused(&image, &expect(&trusted, None), &fake),
            Refusal::OtherBoard,
            "{board}"
        );
    }
}

#[test]
fn an_unknown_key_is_refused_without_the_rsa_step() {
    let image = Build::a().signed(2);
    let other = [[0x42u8; 32]];
    let fake = Fake::new(Accept::All);
    assert_eq!(
        refused(&image, &expect(&other, None), &fake),
        Refusal::UnknownKey
    );
    assert_eq!(
        refused(&image, &expect(&[], None), &fake),
        Refusal::UnknownKey,
        "no trusted key at all trusts nothing"
    );
    assert!(fake.asked.borrow().is_empty());
}

#[test]
fn an_older_data_generation_is_refused_and_an_equal_one_is_not() {
    let mut build = Build::a();
    build.descriptor.data_gen = 4;
    let image = build.signed(1);
    let trusted = [digest_of(&image)];
    let fake = Fake::new(Accept::All);
    for (device_gen, ok) in [(3, true), (4, true), (5, false)] {
        let mut want = expect(&trusted, None);
        want.device_gen = device_gen;
        let got = check(image.as_slice(), &want, &fake);
        if ok {
            assert_eq!(got.expect("passes").data_gen, 4, "upd.gen {device_gen}");
        } else {
            assert_eq!(got, Err(Refusal::OlderData), "upd.gen {device_gen}");
        }
    }
}

#[test]
fn an_image_that_needs_a_newer_updater_is_refused_and_an_equal_one_is_not() {
    let mut build = Build::a();
    build.descriptor.kind = Kind::A { min_updater: 3 };
    let image = build.signed(1);
    let trusted = [digest_of(&image)];
    let fake = Fake::new(Accept::All);
    for (updater_version, ok) in [(2, false), (3, true), (4, true)] {
        let mut want = expect(&trusted, None);
        want.updater_version = updater_version;
        let got = check(image.as_slice(), &want, &fake);
        if ok {
            assert_eq!(got.expect("passes").min_updater, 3);
        } else {
            assert_eq!(got, Err(Refusal::UpdaterTooOld), "B {updater_version}");
        }
    }
}

#[test]
fn an_updater_image_is_not_an_application() {
    let image = Build::b().signed(1);
    let trusted = [digest_of(&image)];
    assert_eq!(
        refused(&image, &expect(&trusted, None), &Fake::new(Accept::All)),
        Refusal::WrongKind
    );
}

// What is not an image of ours.

#[test]
fn what_is_not_an_s3_image_with_our_descriptor_is_refused_with_its_reason() {
    let good = Build::a().signed(1);
    let trusted = [digest_of(&good)];
    let fake = Fake::new(Accept::All);
    let want = expect(&trusted, None);
    let mut text = good.clone();
    text[0] = b'#';
    assert_eq!(refused(&text, &want, &fake), Refusal::NotAnImage);
    assert_eq!(refused(&good[..300], &want, &fake), Refusal::NotAnImage);
    assert_eq!(refused(&[], &want, &fake), Refusal::NotAnImage);
    let mut build = Build::a();
    build.chip_id = 5;
    assert_eq!(refused(&build.signed(1), &want, &fake), Refusal::WrongChip);
    let mut build = Build::a();
    build.first_len = 0x100;
    assert_eq!(
        refused(&build.signed(1), &want, &fake),
        Refusal::NoDescriptor,
        "the first segment ends before the descriptor"
    );
    let mut nameless = good.clone();
    nameless[0x120] = b'X';
    assert_eq!(refused(&nameless, &want, &fake), Refusal::NoDescriptor);
    let mut no_app_desc = good;
    no_app_desc[0x20] = 0;
    assert_eq!(refused(&no_app_desc, &want, &fake), Refusal::NoDescriptor);
    assert!(fake.asked.borrow().is_empty());
}

#[test]
fn an_image_without_a_usable_signature_sector_is_unsigned() {
    let unsigned = Build::a().unsigned();
    let mut padded = unsigned.clone();
    padded.resize(unsigned.len().next_multiple_of(4096) + 4096, 0xFF);
    let trusted = [[1u8; 32]];
    let fake = Fake::new(Accept::All);
    let want = expect(&trusted, None);
    assert_eq!(refused(&padded, &want, &fake), Refusal::Unsigned, "blank");
    assert_eq!(
        refused(&unsigned, &want, &fake),
        Refusal::Unsigned,
        "no sector"
    );
    let mut cut = Build::a().signed(1);
    cut.pop();
    assert_eq!(refused(&cut, &want, &fake), Refusal::Unsigned, "unaligned");
    let mut bad_crc = Build::a().signed(1);
    let sector = bad_crc.len() - 4096;
    bad_crc[sector + 1196] ^= 1;
    assert_eq!(refused(&bad_crc, &want, &fake), Refusal::Unsigned, "CRC");
}

struct Broken(u64);

impl ImageSource for Broken {
    fn len(&self) -> u64 {
        self.0
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> Result<(), ImageError> {
        Err(ImageError::Read)
    }
}

#[test]
fn a_card_that_cannot_be_read_is_unreadable_not_a_bad_image() {
    let trusted = [[1u8; 32]];
    let fake = Fake::new(Accept::All);
    let ota = Ota {
        size: 8192,
        sha256: [0; 32],
        data_generation: 1,
        min_updater: 1,
    };
    for manifest in [None, Some(&ota)] {
        assert_eq!(
            check(&Broken(8192), &expect(&trusted, manifest), &fake),
            Err(Refusal::Unreadable)
        );
    }
}

// The order: a defect further down is not reported while one further up exists.

#[test]
fn the_first_failure_is_the_one_named() {
    let mut build = Build::a();
    build.descriptor.board = "other".into();
    build.descriptor.data_gen = 0;
    build.descriptor.kind = Kind::A { min_updater: 9 };
    let image = build.signed(1);
    let fake = Fake::new(Accept::Nothing);
    let mut want = expect(&[], None);
    want.device_gen = 5;
    assert_eq!(refused(&image, &want, &fake), Refusal::OtherBoard);
    let mut right_board = Build::a();
    right_board.descriptor.data_gen = 0;
    right_board.descriptor.kind = Kind::A { min_updater: 9 };
    let image = right_board.signed(1);
    assert_eq!(
        refused(&image, &want, &fake),
        Refusal::OlderData,
        "the data before the updater"
    );
    want.device_gen = 0;
    assert_eq!(
        refused(&image, &want, &fake),
        Refusal::UpdaterTooOld,
        "the updater before the signature"
    );
    want.updater_version = 9;
    assert_eq!(
        refused(&image, &want, &fake),
        Refusal::UnknownKey,
        "the key before the signature"
    );
    let trusted = [digest_of(&image)];
    want.trusted = &trusted;
    assert_eq!(refused(&image, &want, &fake), Refusal::BadSignature);

    let mut unsigned = Build::a();
    unsigned.descriptor.board = "other".into();
    assert_eq!(
        refused(&unsigned.unsigned(), &expect(&[], None), &fake),
        Refusal::OtherBoard,
        "the descriptor before the signature sector"
    );

    let mut b = Build::b();
    b.descriptor.board = "other".into();
    let image = b.signed(1);
    assert_eq!(
        refused(&image, &expect(&[], None), &fake),
        Refusal::WrongKind,
        "the kind before the board"
    );
    let mut ota = ota_of(&image);
    ota.sha256[0] ^= 1;
    assert_eq!(
        refused(&image, &expect(&[], Some(&ota)), &fake),
        Refusal::Hash,
        "the hash before everything in the file"
    );
    let mut chip = Build::a();
    chip.chip_id = 1;
    chip.descriptor.board = "other".into();
    assert_eq!(
        refused(&chip.signed(1), &expect(&[], None), &fake),
        Refusal::WrongChip,
        "the header before the descriptor"
    );
}

// Several blocks.

#[test]
fn one_trusted_block_that_verifies_is_enough_whatever_the_others_are() {
    let image = Build::a().signed(3);
    let blocks = inspect(image.as_slice()).expect("parses").blocks;
    let keys: Vec<_> = blocks.iter().map(|b| b.key_digest).collect();
    assert_eq!(keys.len(), 3);
    let fake = Fake::new(Accept::Key(keys[1]));
    let got = check(image.as_slice(), &expect(&keys[1..], None), &fake).expect("passes");
    assert_eq!(got.key_digest, keys[1]);
    assert_eq!(
        fake.asked.borrow().as_slice(),
        &[keys[1]],
        "only trusted blocks are handed to the verifier"
    );
    let fake = Fake::new(Accept::Key(keys[2]));
    let got = check(image.as_slice(), &expect(&keys[1..], None), &fake).expect("passes");
    assert_eq!(
        got.key_digest, keys[2],
        "the first trusted block fails, the next passes"
    );
    assert_eq!(fake.asked.borrow().as_slice(), &[keys[1], keys[2]]);
}

// The espsecure fixtures: real images and key digests, the RSA answer faked by key.

mod real {
    use super::*;

    const GOOD: &[u8] = include_bytes!("../../../tests/fixtures/sig/good.bin");
    const FLIPPED: &[u8] = include_bytes!("../../../tests/fixtures/sig/flipped.bin");
    const FORGED: &[u8] = include_bytes!("../../../tests/fixtures/sig/forged-signature.bin");
    const UNKNOWN: &[u8] = include_bytes!("../../../tests/fixtures/sig/unknown-key.bin");
    const DEV: &[u8] = include_bytes!("../../../tests/fixtures/sig/dev-key.bin");
    const BOTH: &[u8] = include_bytes!("../../../tests/fixtures/sig/stranger-then-standin.bin");
    const TWO_KEYS: &[u8] = include_bytes!("../../../tests/fixtures/sig/app-0.1.0-two-keys.bin");
    const STANDIN: [u8; 32] = *include_bytes!("../../../tests/fixtures/sig/standin.digest");
    const STRANGER: [u8; 32] = *include_bytes!("../../../tests/fixtures/sig/stranger.digest");
    const DEVKEY: [u8; 32] = *include_bytes!("../../../tests/fixtures/sig/dev.digest");
    const KEY2: [u8; 32] = *include_bytes!("../../../tests/fixtures/sig/key2.digest");

    fn run(
        image: &[u8],
        trusted: &[[u8; 32]],
        signer: [u8; 32],
    ) -> (Result<Checked, Refusal>, usize) {
        let fake = Fake::new(Accept::Key(signer));
        let got = check(image, &expect(trusted, None), &fake);
        let asked = fake.asked.borrow().len();
        (got, asked)
    }

    #[test]
    fn the_good_image_passes_with_its_stand_in_key() {
        let (got, asked) = run(GOOD, &[STANDIN], STANDIN);
        let got = got.expect("passes");
        assert_eq!(got.key_digest, STANDIN);
        assert_eq!(got.version, Version::new(0, 1, 0));
        assert_eq!(asked, 1);
    }

    #[test]
    fn one_bit_flipped_in_the_signed_part_is_refused_without_the_rsa_step() {
        assert_eq!(
            run(FLIPPED, &[STANDIN], STANDIN),
            (Err(Refusal::BadSignature), 0)
        );
    }

    #[test]
    fn a_forged_signature_reaches_the_rsa_step_which_is_the_boards_job() {
        // A bit of the signature flipped and the block's CRC made valid again: only RSA can tell.
        assert_eq!(run(FORGED, &[STANDIN], STANDIN).1, 1);
        assert_eq!(
            run(FORGED, &[STANDIN], STRANGER),
            (Err(Refusal::BadSignature), 1)
        );
    }

    #[test]
    fn an_unknown_key_is_refused_before_the_rsa_step() {
        assert_eq!(
            run(UNKNOWN, &[STANDIN], STRANGER),
            (Err(Refusal::UnknownKey), 0)
        );
    }

    #[test]
    fn the_development_key_counts_only_when_it_is_trusted() {
        assert_eq!(run(DEV, &[STANDIN], DEVKEY), (Err(Refusal::UnknownKey), 0));
        let (got, _) = run(DEV, &[STANDIN, DEVKEY], DEVKEY);
        assert_eq!(got.expect("passes with dev-console").key_digest, DEVKEY);
    }

    #[test]
    fn the_trusted_block_may_be_the_second() {
        let (got, asked) = run(BOTH, &[STANDIN], STANDIN);
        assert_eq!(got.expect("passes").key_digest, STANDIN);
        assert_eq!(asked, 1);
        let (got, asked) = run(TWO_KEYS, &[KEY2], KEY2);
        assert_eq!(got.expect("passes").key_digest, KEY2);
        assert_eq!(asked, 1);
    }

    #[test]
    fn the_owners_stored_key_fields_have_the_digest_of_their_block() {
        use crate::update::image::{key_fields_digest, KEY_FIELDS_LEN};
        // The first block of the signature sector holds the key fields at byte 36.
        let sector = &GOOD[GOOD.len() - 4096..];
        let fields: [u8; KEY_FIELDS_LEN] = sector[36..36 + KEY_FIELDS_LEN]
            .try_into()
            .expect("776 bytes");
        assert_eq!(KEY_FIELDS_LEN, 776);
        assert_eq!(key_fields_digest(&fields), STANDIN);
    }

    #[test]
    fn an_image_signed_with_the_owners_added_key_passes_and_one_signed_by_a_stranger_does_not() {
        use crate::chip::{ChipState, Fuses};
        use crate::update::check::trusted_digests;
        use crate::update::keys::OwnerKey;
        let open = ChipState::from_fuses(&Fuses::default());
        let owner = OwnerKey::parse(include_str!("../../../tests/fixtures/sig/standin.pub.pem"))
            .expect("a key");
        let before = trusted_digests(&open, &[KEY2], None);
        assert_eq!(run(GOOD, &before, STANDIN).0, Err(Refusal::UnknownKey));
        let after = trusted_digests(&open, &[KEY2], Some(owner.digest()));
        assert_eq!(after, [KEY2, STANDIN]);
        let (got, _) = run(GOOD, &after, STANDIN);
        assert_eq!(got.expect("passes").key_digest, STANDIN);
        assert_eq!(run(UNKNOWN, &after, STRANGER).0, Err(Refusal::UnknownKey));
    }

    #[test]
    fn every_fixture_is_otherwise_a_good_image_of_ours() {
        for image in [GOOD, FLIPPED, FORGED, UNKNOWN, DEV, BOTH] {
            let seen = inspect(image).expect("parses");
            assert_eq!(seen.descriptor.board, K_BOARD_ID);
            assert_eq!(seen.descriptor.kind, Kind::A { min_updater: 1 });
        }
    }
}

// The hashing hook and the list of trusted digests (the board's verifier overrides the first, the second feeds `Expect`).

/// Hashes like the board's accelerator would, but through its own function; counts what it was asked for.
struct Hashing {
    asked: RefCell<Vec<u64>>,
    lie: bool,
}

impl Verifier for Hashing {
    fn verify(&self, _block: &SigBlock, _digest: &[u8; 32]) -> bool {
        true
    }

    fn sha256(
        &self,
        len: u64,
        read: &mut crate::update::image::ReadAt<'_>,
    ) -> Result<[u8; 32], ImageError> {
        self.asked.borrow_mut().push(len);
        if self.lie {
            return Ok([0x5a; 32]);
        }
        let mut all = vec![0u8; len as usize];
        read(0, &mut all)?;
        Ok(Sha256::digest(&all).into())
    }
}

#[test]
fn the_verifiers_hash_is_the_one_the_manifest_and_the_signature_are_judged_by() {
    let image = Build::a().signed(1);
    let trusted = [digest_of(&image)];
    let ota = ota_of(&image);
    let honest = Hashing {
        asked: RefCell::new(Vec::new()),
        lie: false,
    };
    check(image.as_slice(), &expect(&trusted, Some(&ota)), &honest).expect("passes");
    // The whole file for the manifest, then the part before the signature sector.
    assert_eq!(
        honest.asked.borrow().as_slice(),
        &[image.len() as u64, image.len() as u64 - 4096]
    );
    let liar = Hashing {
        asked: RefCell::new(Vec::new()),
        lie: true,
    };
    assert_eq!(
        check(image.as_slice(), &expect(&trusted, Some(&ota)), &liar),
        Err(Refusal::Hash)
    );
    assert_eq!(
        check(image.as_slice(), &expect(&trusted, None), &liar),
        Err(Refusal::BadSignature),
        "the signed digest came from the verifier's hash too"
    );
}

mod trusted_list {
    use crate::chip::{ChipState, Fuses, KeyBlock, PURPOSE_DIGEST0};
    use crate::update::check::trusted_digests;

    const PROJECT: [u8; 32] = [1; 32];
    const BACKUP: [u8; 32] = [2; 32];
    const DEV: [u8; 32] = [3; 32];
    const OWNER: [u8; 32] = [4; 32];

    fn digest_block(slot: u8, digest: [u8; 32]) -> KeyBlock {
        KeyBlock {
            purpose: PURPOSE_DIGEST0 + slot,
            digest: Some(digest),
        }
    }

    fn locked(slots: &[(u8, [u8; 32])], revoked: [bool; 3]) -> ChipState {
        let mut fuses = Fuses {
            secure_boot_en: true,
            digest_revoked: revoked,
            ..Fuses::default()
        };
        for (block, (slot, digest)) in fuses.key_blocks.iter_mut().zip(slots) {
            *block = digest_block(*slot, *digest);
        }
        ChipState::from_fuses(&fuses)
    }

    #[test]
    fn an_open_chip_trusts_the_built_in_digests_and_the_owners() {
        let chip = ChipState::from_fuses(&Fuses::default());
        let list = trusted_digests(&chip, &[PROJECT, BACKUP, DEV], Some(OWNER));
        assert_eq!(list, [PROJECT, BACKUP, DEV, OWNER]);
        assert_eq!(
            trusted_digests(&chip, &[PROJECT, BACKUP], None),
            [PROJECT, BACKUP]
        );
        assert_eq!(
            trusted_digests(&chip, &[PROJECT], Some(PROJECT)),
            [PROJECT],
            "no duplicate"
        );
    }

    #[test]
    fn a_chip_with_secure_boot_trusts_its_unrevoked_slots_and_nothing_built_in() {
        let chip = locked(&[(0, PROJECT), (1, BACKUP), (2, OWNER)], [false; 3]);
        assert_eq!(
            trusted_digests(&chip, &[DEV], Some([9; 32])),
            [PROJECT, BACKUP, OWNER]
        );
        let revoked = locked(&[(0, PROJECT), (1, BACKUP)], [true, false, false]);
        assert_eq!(trusted_digests(&revoked, &[PROJECT], None), [BACKUP]);
    }

    #[test]
    fn a_secure_boot_chip_with_no_digest_trusts_nothing() {
        let chip = locked(&[], [false; 3]);
        assert!(trusted_digests(&chip, &[PROJECT], Some(OWNER)).is_empty());
    }
}
