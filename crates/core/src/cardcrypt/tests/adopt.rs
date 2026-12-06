// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A recovery code against the header of a card: only the card's own code passes, a plain or damaged first
//! sector has nothing to open, and the code typed with its dashes and in lower case is the same code.

use super::test_secret;
use crate::cardcrypt::{adopt_check, AdoptError, CardSecret, Header, SECTOR_SIZE};

const CARD: u64 = 15_564_800;

fn sector0() -> [u8; SECTOR_SIZE] {
    Header::new(CARD, &test_secret()).encode()
}

#[test]
fn the_cards_own_code_passes() {
    let header = adopt_check(&sector0(), &test_secret()).expect("the card's secret opens it");
    assert!(header.matches(&test_secret()));
}

#[test]
fn a_typed_code_is_the_same_secret() {
    let typed = test_secret()
        .recovery_text()
        .to_lowercase()
        .replace('-', " ");
    let secret = CardSecret::from_recovery_text(&typed).expect("a code in lower case");
    assert!(adopt_check(&sector0(), &secret).is_ok());
}

#[test]
fn another_cards_code_is_refused_whatever_its_bytes() {
    for byte in [0u8, 1, 0x5a, 0xff] {
        let other = CardSecret::from_bytes([byte; 16]);
        assert_eq!(
            adopt_check(&sector0(), &other).unwrap_err(),
            AdoptError::WrongCode,
            "{byte:#x}"
        );
    }
}

#[test]
fn a_flipped_key_check_byte_is_a_wrong_code() {
    let mut s = sector0();
    s[40] ^= 1;
    let crc = crate::agenda::journal::Crc32::of(&s[..SECTOR_SIZE - 4]);
    s[SECTOR_SIZE - 4..].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(
        adopt_check(&s, &test_secret()).unwrap_err(),
        AdoptError::WrongCode
    );
}

#[test]
fn a_first_sector_without_a_header_has_nothing_to_open() {
    let mut plain = [0u8; SECTOR_SIZE];
    plain[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    plain[11..13].copy_from_slice(&512u16.to_le_bytes());
    plain[13] = 64;
    plain[510..].copy_from_slice(&[0x55, 0xAA]);
    for (what, bytes) in [
        ("plain FAT", plain.to_vec()),
        ("blank", vec![0; SECTOR_SIZE]),
        ("erased", vec![0xff; SECTOR_SIZE]),
        ("short", vec![0; 10]),
    ] {
        assert_eq!(
            adopt_check(&bytes, &test_secret()).unwrap_err(),
            AdoptError::NoHeader,
            "{what}"
        );
    }
}

#[test]
fn a_damaged_header_has_nothing_to_open() {
    let mut s = sector0();
    s[100] = 1;
    assert_eq!(
        adopt_check(&s, &test_secret()).unwrap_err(),
        AdoptError::NoHeader
    );
}
