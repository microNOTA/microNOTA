// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `check` never panics on outside bytes, and no edit of a signed image gets through.

use super::check::{digest_of, Accept, Fake};
use crate::params::{K_BOARD_ID, K_DATA_GEN, K_UPDATER_VERSION};
use crate::update::check::{check, Expect};
use crate::update::manifest::Ota;
use proptest::prelude::*;

const GOOD: &[u8] = include_bytes!("../../../tests/fixtures/sig/good.bin");
const STANDIN: [u8; 32] = *include_bytes!("../../../tests/fixtures/sig/standin.digest");
/// The signed part and the first block up to its CRC: every byte of them is covered by the signature, the key digest or the CRC.
const COVERED: usize = GOOD.len() - 4096 + 1200;

fn expect<'a>(trusted: &'a [[u8; 32]], manifest: Option<&'a Ota>) -> Expect<'a> {
    Expect {
        board: K_BOARD_ID,
        device_gen: K_DATA_GEN,
        updater_version: K_UPDATER_VERSION,
        trusted,
        manifest,
    }
}

proptest! {
    #[test]
    fn arbitrary_bytes_are_refused_or_checked_never_a_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..9000),
        size in 0u64..9000,
        with_manifest in any::<bool>(),
    ) {
        let ota = Ota { size, sha256: [0; 32], data_generation: 1, min_updater: 1 };
        let trusted = [STANDIN];
        let want = expect(&trusted, with_manifest.then_some(&ota));
        let _ = check(bytes.as_slice(), &want, &Fake::new(Accept::All));
    }

    #[test]
    fn a_good_image_with_edits_and_cuts_never_panics(
        edits in proptest::collection::vec((0..GOOD.len(), any::<u8>()), 0..6),
        cut in 0..=GOOD.len(),
    ) {
        let mut image = GOOD.to_vec();
        for (at, byte) in edits {
            image[at] = byte;
        }
        image.truncate(cut);
        let trusted = [STANDIN];
        let _ = check(image.as_slice(), &expect(&trusted, None), &Fake::new(Accept::Key(STANDIN)));
    }

    #[test]
    fn no_single_bit_of_the_covered_bytes_can_change_unnoticed(at in 0..COVERED, bit in 0u8..8) {
        let mut image = GOOD.to_vec();
        image[at] ^= 1 << bit;
        let trusted = [STANDIN];
        let got = check(image.as_slice(), &expect(&trusted, None), &Fake::new(Accept::All));
        prop_assert!(got.is_err(), "bit {bit} of byte {at}");
    }

    #[test]
    fn a_verifier_that_says_no_makes_every_image_a_refusal(
        edits in proptest::collection::vec((0..GOOD.len(), any::<u8>()), 0..4),
    ) {
        let mut image = GOOD.to_vec();
        for (at, byte) in edits {
            image[at] = byte;
        }
        let trusted = [STANDIN, digest_of(GOOD)];
        prop_assert!(check(image.as_slice(), &expect(&trusted, None), &Fake::new(Accept::Nothing)).is_err());
    }
}
