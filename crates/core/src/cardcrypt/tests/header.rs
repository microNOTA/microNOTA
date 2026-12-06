// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The header sector and the classification of a first sector.

use super::{hex, test_secret};
use crate::agenda::journal::Crc32;
use crate::cardcrypt::{
    classify, CardClass, CardSecret, Header, HeaderError, K_CRYPT_DATA_LBA, SECTOR_SIZE,
};

fn header() -> Header {
    Header::new(15_564_800, &test_secret())
}

/// Re-seals a hand-edited header sector so that only the edited field is wrong.
fn reseal(sector: &mut [u8; SECTOR_SIZE]) {
    let crc = Crc32::of(&sector[..SECTOR_SIZE - 4]);
    sector[SECTOR_SIZE - 4..].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn the_bytes_follow_the_layout() {
    let s = header().encode();
    assert_eq!(&s[..8], b"NOTACRYP");
    assert_eq!(&s[8..10], [1, 0], "format 1");
    assert_eq!(&s[10..12], [0, 2], "512, little-endian");
    assert_eq!(&s[12..28], b"AES-128-XTS\0\0\0\0\0");
    assert_eq!(&s[28..32], K_CRYPT_DATA_LBA.to_le_bytes());
    assert_eq!(&s[32..40], 15_564_800u64.to_le_bytes());
    assert_eq!(hex(&s[40..56]), "5a326360c84493189b7da5bbaf7b175d");
    assert!(s[56..508].iter().all(|b| *b == 0));
    assert_eq!(&s[508..], Crc32::of(&s[..508]).to_le_bytes());
    assert_eq!(K_CRYPT_DATA_LBA, 2048);
}

#[test]
fn a_header_reads_back_and_knows_its_secret() {
    let h = header();
    assert_eq!(Header::parse(&h.encode()), Ok(h.clone()));
    let mut longer = h.encode().to_vec();
    longer.extend([0xAA; 100]);
    assert_eq!(
        Header::parse(&longer),
        Ok(h.clone()),
        "only the first sector counts"
    );
    assert!(h.matches(&test_secret()));
    assert!(!h.matches(&CardSecret::from_bytes([1; 16])));
}

#[test]
fn each_damage_is_named() {
    let good = header().encode();
    assert_eq!(Header::parse(&good[..511]), Err(HeaderError::Short));
    let mut s = good;
    s[0] = b'X';
    assert_eq!(Header::parse(&s), Err(HeaderError::Magic));
    let mut s = good;
    s[100] ^= 1;
    assert_eq!(Header::parse(&s), Err(HeaderError::Crc));
    for (at, value, error) in [
        (8, 2, HeaderError::Format),
        (10, 4, HeaderError::SectorSize),
        (12, b'B', HeaderError::Cipher),
        (28, 0, HeaderError::Geometry),
    ] {
        let mut s = good;
        s[at] = value;
        if at == 28 {
            s[28..32].fill(0);
        }
        reseal(&mut s);
        assert_eq!(Header::parse(&s), Err(error), "byte {at}");
    }
    let mut s = Header::with_data_lba(100, 100, &test_secret()).encode();
    assert_eq!(
        Header::parse(&s),
        Err(HeaderError::Geometry),
        "data starts at the end"
    );
    s = Header::with_data_lba(99, 100, &test_secret()).encode();
    assert!(Header::parse(&s).is_ok());
}

#[test]
fn the_tweak_counts_from_the_first_encrypted_sector() {
    let h = header();
    assert_eq!(h.volume_sector(2048), Some(0));
    assert_eq!(h.volume_sector(2049), Some(1));
    assert_eq!(h.volume_sector(2047), None);
    assert_eq!(h.volume_sector(0), None);
}

fn fat_boot_sector() -> [u8; SECTOR_SIZE] {
    let mut s = [0u8; SECTOR_SIZE];
    s[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    s[13] = 8;
    s[510..].copy_from_slice(&[0x55, 0xAA]);
    s
}

fn mbr(kind: u8) -> [u8; SECTOR_SIZE] {
    let mut s = [0u8; SECTOR_SIZE];
    s[446] = 0x80;
    s[450] = kind;
    s[454..458].copy_from_slice(&8192u32.to_le_bytes());
    s[458..462].copy_from_slice(&15_000_000u32.to_le_bytes());
    s[510..].copy_from_slice(&[0x55, 0xAA]);
    s
}

#[test]
fn a_header_with_our_key_is_ours() {
    let own = test_secret().key_check();
    assert_eq!(
        classify(&header().encode(), Some(&own)),
        CardClass::Ours(header())
    );
}

#[test]
fn a_header_of_another_key_or_with_no_key_is_another_devices() {
    let other = CardSecret::from_bytes([3; 16]).key_check();
    assert_eq!(
        classify(&header().encode(), Some(&other)),
        CardClass::AnotherDevice(header())
    );
    assert_eq!(
        classify(&header().encode(), None),
        CardClass::AnotherDevice(header())
    );
}

#[test]
fn plain_cards_are_plain_fat() {
    let own = test_secret().key_check();
    assert_eq!(
        classify(&fat_boot_sector(), Some(&own)),
        CardClass::PlainFat
    );
    for kind in [0x01, 0x04, 0x06, 0x0B, 0x0C, 0x0E] {
        assert_eq!(
            classify(&mbr(kind), None),
            CardClass::PlainFat,
            "type {kind:#x}"
        );
    }
}

#[test]
fn anything_else_is_unreadable() {
    let own = test_secret().key_check();
    let mut ntfs = mbr(0x07);
    ntfs[0] = 0xEB;
    let mut exfat = fat_boot_sector();
    exfat[11..13].fill(0);
    let mut unsigned = fat_boot_sector();
    unsigned[510] = 0;
    let mut empty_part = mbr(0x0C);
    empty_part[458..462].fill(0);
    let mut damaged = header().encode();
    damaged[200] ^= 0xFF;
    let mut newer = header().encode();
    newer[8] = 2;
    reseal(&mut newer);
    for (what, sector) in [
        ("zeros", [0u8; SECTOR_SIZE]),
        ("ones", [0xFF; SECTOR_SIZE]),
        ("an NTFS partition", ntfs),
        ("exFAT", exfat),
        ("no signature", unsigned),
        ("an empty partition", empty_part),
        ("a damaged header", damaged),
        ("a newer format", newer),
    ] {
        assert_eq!(
            classify(&sector, Some(&own)),
            CardClass::Unreadable,
            "{what}"
        );
    }
    assert_eq!(classify(&[], Some(&own)), CardClass::Unreadable);
    assert_eq!(
        classify(&fat_boot_sector()[..511], None),
        CardClass::Unreadable
    );
}
