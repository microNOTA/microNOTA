// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which cards the device mounts and which it only offers a format for, and what the reset does
//! with each class of card: from sector 0's bytes through `classify` and `pick` to the owner's case, and `wipe_of`.

use super::test_secret;
use crate::cardcrypt::{
    classify, pick, wipe_of, CardSecret, Header, Layout, Picked, Unreadable, Wipe,
    K_CRYPT_DATA_LBA, SECTOR_SIZE,
};

/// 8 GB: 15 564 800 sectors.
const CARD: u64 = 15_564_800;

fn ours() -> [u8; SECTOR_SIZE] {
    Layout::new_card(CARD)
        .expect("an 8 GB card has a layout")
        .header(&test_secret())
        .encode()
}

fn another_devices() -> [u8; SECTOR_SIZE] {
    Header::new(CARD, &CardSecret::from_bytes([9; 16])).encode()
}

fn plain() -> [u8; SECTOR_SIZE] {
    let mut s = [0u8; SECTOR_SIZE];
    s[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    s[13] = 64;
    s[510..].copy_from_slice(&[0x55, 0xAA]);
    s
}

fn blank() -> [u8; SECTOR_SIZE] {
    [0; SECTOR_SIZE]
}

/// What the device does with a card whose sector 0 is `sector0`: the case it is refused for, `None` when it is mounted.
fn refused(sector0: &[u8], key: bool, allow_plain: bool) -> Option<Unreadable> {
    let check = test_secret().key_check();
    let class = classify(sector0, key.then_some(&check));
    match pick(&class, CARD, allow_plain) {
        Picked::Refused(why) => Some(Unreadable::of(why)),
        Picked::Encrypted(_) | Picked::Plain => None,
    }
}

#[test]
fn with_encryption_on_only_its_own_card_mounts_and_a_chosen_plain_one() {
    // no choice made
    assert_eq!(refused(&ours(), true, false), None);
    assert_eq!(refused(&plain(), true, false), Some(Unreadable::Plain));
    assert_eq!(
        refused(&another_devices(), true, false),
        Some(Unreadable::AnotherDevice)
    );
    assert_eq!(refused(&blank(), true, false), Some(Unreadable::Unknown));
    // "Use plain for now": the plain card mounts, nothing else changes
    assert_eq!(refused(&plain(), true, true), None);
    assert_eq!(
        refused(&another_devices(), true, true),
        Some(Unreadable::AnotherDevice),
        "another device's card cannot be used plain"
    );
    assert_eq!(refused(&blank(), true, true), Some(Unreadable::Unknown));
    assert_eq!(
        refused(&ours(), true, true),
        None,
        "its own is never read as plain"
    );
}

#[test]
fn with_encryption_off_a_plain_card_mounts_and_an_encrypted_one_is_only_offered_a_format() {
    assert_eq!(refused(&plain(), false, true), None);
    for header in [ours(), another_devices()] {
        assert_eq!(
            refused(&header, false, true),
            Some(Unreadable::AnotherDevice),
            "no key: every header is another's, read only with the recovery code"
        );
    }
    assert_eq!(refused(&blank(), false, true), Some(Unreadable::Unknown));
}

#[test]
fn a_header_that_does_not_fit_this_card_is_another_devices_too() {
    // another first data sector, or more sectors than this card has (a clone)
    let mut odd = Header::new(CARD, &test_secret());
    odd.data_lba = K_CRYPT_DATA_LBA + 1;
    assert_eq!(
        refused(&odd.encode(), true, false),
        Some(Unreadable::AnotherDevice)
    );
    let big = Header::new(CARD * 2, &test_secret()).encode();
    assert_eq!(refused(&big, true, false), Some(Unreadable::AnotherDevice));
}

#[test]
fn the_reset_decides_by_the_card_and_never_by_the_key() {
    let check = test_secret().key_check();
    for key in [Some(&check), None] {
        assert_eq!(
            wipe_of(&classify(&ours(), key)),
            Wipe::EraseAndFormat,
            "key {key:?}: the key is destroyed first, a cut reset must still erase at its repeat"
        );
        assert_eq!(
            wipe_of(&classify(&another_devices(), key)),
            Wipe::EraseAndFormat
        );
        assert_eq!(wipe_of(&classify(&plain(), key)), Wipe::Files);
        assert_eq!(wipe_of(&classify(&blank(), key)), Wipe::Skip);
    }
}
