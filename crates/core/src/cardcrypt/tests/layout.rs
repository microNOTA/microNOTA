// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The volume's place on the card, the mount's choice and the erase pieces.

use super::test_secret;
use crate::cardcrypt::{
    classify, erase_pieces, pick, CardClass, CardSecret, Header, Layout, LayoutError, Picked,
    Refusal, ERASE_PIECE_SECTORS, K_CRYPT_DATA_LBA, MIN_VOLUME_SECTORS, SECTOR_SIZE,
};

/// The spare 8 GB card of the spike: 15 564 800 sectors.
const CARD: u64 = 15_564_800;

fn layout() -> Layout {
    Layout::new_card(CARD).unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn a_new_card_keeps_the_header_area_and_gives_the_rest_to_the_volume() {
    let l = layout();
    assert_eq!(l.data_lba(), 2_048);
    assert_eq!(u64::from(l.volume_sectors()), CARD - 2_048);
    let h = l.header(&test_secret());
    assert_eq!(h.data_lba, K_CRYPT_DATA_LBA);
    assert_eq!(h.sector_count, CARD, "the header counts the whole card");
    assert_eq!(Layout::from_header(&h, CARD), Ok(l));
}

#[test]
fn volume_sectors_map_to_card_sectors_and_back_to_the_tweak() {
    let l = layout();
    let h = l.header(&test_secret());
    assert_eq!(l.card_lba(0, 1), Some(2_048), "the first volume sector");
    assert_eq!(l.card_lba(7, 8), Some(2_055));
    let last = l.volume_sectors() - 1;
    assert_eq!(l.card_lba(last, 1), Some(CARD as u32 - 1));
    for sector in [0u32, 1, 63, 4_095, last] {
        let lba = l.card_lba(sector, 1).unwrap_or(0);
        assert_eq!(
            h.volume_sector(u64::from(lba)),
            Some(u64::from(sector)),
            "the tweak of card sector {lba}"
        );
    }
    assert_eq!(h.volume_sector(2_047), None, "the header area has no tweak");
}

#[test]
fn a_transfer_that_leaves_the_volume_or_is_empty_is_refused() {
    let l = layout();
    let end = l.volume_sectors();
    assert_eq!(l.card_lba(end - 8, 8), Some(CARD as u32 - 8));
    assert_eq!(l.card_lba(end - 8, 9), None);
    assert_eq!(l.card_lba(end, 1), None);
    assert_eq!(l.card_lba(end - 1, 2), None);
    assert_eq!(l.card_lba(u32::MAX, 2), None, "no overflow");
    assert_eq!(l.card_lba(0, 0), None);
}

#[test]
fn small_and_huge_cards_are_refused() {
    let min = u64::from(K_CRYPT_DATA_LBA) + u64::from(MIN_VOLUME_SECTORS);
    assert!(Layout::new_card(min).is_ok());
    assert_eq!(Layout::new_card(min - 1), Err(LayoutError::CardTooSmall));
    assert_eq!(Layout::new_card(0), Err(LayoutError::CardTooSmall));
    assert_eq!(Layout::new_card(2_048), Err(LayoutError::CardTooSmall));
    assert!(Layout::new_card(u64::from(u32::MAX)).is_ok());
    assert_eq!(
        Layout::new_card(u64::from(u32::MAX) + 1 + 2_048),
        Err(LayoutError::CardTooLarge)
    );
    assert_eq!(Layout::new_card(u64::MAX), Err(LayoutError::CardTooLarge));
}

#[test]
fn a_header_is_taken_only_for_this_data_lba_and_a_card_that_holds_it() {
    let secret = test_secret();
    let other_lba = Header::with_data_lba(8, CARD, &secret);
    assert_eq!(
        Layout::from_header(&other_lba, CARD),
        Err(LayoutError::DataLba),
        "the recovery tool reads any, the device only its own"
    );
    let clone_on_smaller = Header::new(CARD, &secret);
    assert_eq!(
        Layout::from_header(&clone_on_smaller, CARD - 1),
        Err(LayoutError::CardShrunk)
    );
    let smaller_volume = Header::new(CARD - 1_000, &secret);
    let l = Layout::from_header(&smaller_volume, CARD).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        u64::from(l.volume_sectors()),
        CARD - 1_000 - 2_048,
        "a larger card than the header's: the volume ends at the header's count"
    );
    let tiny = Header::new(10_000, &secret);
    assert_eq!(
        Layout::from_header(&tiny, CARD),
        Err(LayoutError::CardTooSmall)
    );
}

fn class_of(sector0: &[u8], check: Option<&[u8; 16]>) -> CardClass {
    classify(sector0, check)
}

fn fat_boot() -> [u8; SECTOR_SIZE] {
    let mut s = [0u8; SECTOR_SIZE];
    s[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    s[13] = 64;
    s[510..].copy_from_slice(&[0x55, 0xAA]);
    s
}

#[test]
fn the_mount_picks_by_sector_zero() {
    let secret = test_secret();
    let check = secret.key_check();
    let header = layout().header(&secret).encode();
    let ours = class_of(&header, Some(&check));
    assert_eq!(pick(&ours, CARD, false), Picked::Encrypted(layout()));
    assert_eq!(
        pick(&ours, CARD, true),
        Picked::Encrypted(layout()),
        "an encrypted card is never read as plain"
    );

    let other = CardSecret::from_bytes([9; 16]).key_check();
    let foreign = class_of(&header, Some(&other));
    let no_key = class_of(&header, None);
    for class in [&foreign, &no_key] {
        for allow_plain in [false, true] {
            assert_eq!(
                pick(class, CARD, allow_plain),
                Picked::Refused(Refusal::AnotherDevice)
            );
        }
    }

    let plain = class_of(&fat_boot(), Some(&check));
    assert_eq!(plain, CardClass::PlainFat);
    assert_eq!(pick(&plain, CARD, true), Picked::Plain);
    assert_eq!(
        pick(&plain, CARD, false),
        Picked::Refused(Refusal::PlainCard),
        "encryption on: a plain card counts as missing until the owner chooses"
    );

    let blank = class_of(&[0u8; SECTOR_SIZE], Some(&check));
    for allow_plain in [false, true] {
        assert_eq!(
            pick(&blank, CARD, allow_plain),
            Picked::Refused(Refusal::Unreadable)
        );
    }
}

#[test]
fn our_header_on_a_card_it_does_not_fit_is_refused_by_layout() {
    let secret = test_secret();
    let check = secret.key_check();
    let ours = class_of(&layout().header(&secret).encode(), Some(&check));
    assert_eq!(
        pick(&ours, CARD - 1, true),
        Picked::Refused(Refusal::Layout(LayoutError::CardShrunk))
    );
    let lba8 = Header::with_data_lba(8, CARD, &secret).encode();
    assert_eq!(
        pick(&class_of(&lba8, Some(&check)), CARD, true),
        Picked::Refused(Refusal::Layout(LayoutError::DataLba))
    );
}

#[test]
fn the_erase_covers_the_card_exactly_in_pieces_of_two_gib() {
    let total = CARD as u32;
    let pieces: Vec<(u32, u32)> = erase_pieces(total).collect();
    assert_eq!(
        pieces,
        [
            (0, ERASE_PIECE_SECTORS),
            (ERASE_PIECE_SECTORS, ERASE_PIECE_SECTORS),
            (2 * ERASE_PIECE_SECTORS, ERASE_PIECE_SECTORS),
            (3 * ERASE_PIECE_SECTORS, total - 3 * ERASE_PIECE_SECTORS),
        ],
        "the spike's four pieces for the 8 GB card"
    );
    assert!(pieces
        .iter()
        .all(|&(_, n)| n <= ERASE_PIECE_SECTORS && n > 0));
    for total in [
        1,
        ERASE_PIECE_SECTORS - 1,
        ERASE_PIECE_SECTORS,
        ERASE_PIECE_SECTORS + 1,
        u32::MAX,
    ] {
        let mut next = 0u64;
        for (first, count) in erase_pieces(total) {
            assert_eq!(u64::from(first), next, "no gap, no overlap");
            next += u64::from(count);
        }
        assert_eq!(next, u64::from(total));
    }
    assert_eq!(erase_pieces(0).count(), 0);
}
