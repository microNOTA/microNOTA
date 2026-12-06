// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The small encrypted card image the recovery tool's tests read: a header, zeros, and a
//! 64 KiB FAT12 volume with two files, encrypted sector by sector. The committed files in `tests/fixtures/cardcrypt/` are
//! checked against a fresh build on every run; regenerate them (after a deliberate format change, which also raises
//! `K_DATA_GEN`) with `UPDATE_CARDCRYPT_FIXTURE=1 cargo test -p nota-core cardcrypt::tests::image`.
//!
//! The fixture's secret is the test secret (bytes 0 to 15), a value that protects nothing; its code is in `RECOVERY-CODE.txt`.

use super::{test_secret, SoftAes};
use crate::cardcrypt::{
    classify, CardClass, CardSecret, Header, Xts, K_CRYPT_DATA_LBA, SECTOR_SIZE,
};
use std::path::PathBuf;

/// The fixture's first encrypted sector: small, to keep the files small (the header says so; the real card uses 2048).
const SMALL_DATA_LBA: u32 = 8;
const VOLUME_SECTORS: usize = 128;
const FILES: [(&str, usize); 2] = [("HELLO   TXT", 1300), ("DATA    BIN", 700)];

fn content(name: &str, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(name.as_bytes()[0]))
        .collect()
}

fn set_fat12(fat: &mut [u8], n: usize, value: u16) {
    let at = n * 3 / 2;
    if n % 2 == 0 {
        fat[at] = value as u8;
        fat[at + 1] = (fat[at + 1] & 0xF0) | (value >> 8) as u8;
    } else {
        fat[at] = (fat[at] & 0x0F) | ((value & 0xF) << 4) as u8;
        fat[at + 1] = (value >> 4) as u8;
    }
}

/// A FAT12 volume of 128 sectors (1 sector a cluster, 2 FATs, 32 root entries) holding `FILES`.
fn fat12_volume() -> Vec<u8> {
    let mut v = vec![0u8; VOLUME_SECTORS * SECTOR_SIZE];
    let boot = &mut v[..SECTOR_SIZE];
    boot[..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    boot[3..11].copy_from_slice(b"NOTATEST");
    boot[11..13].copy_from_slice(&512u16.to_le_bytes());
    boot[13] = 1;
    boot[14..16].copy_from_slice(&1u16.to_le_bytes());
    boot[16] = 2;
    boot[17..19].copy_from_slice(&32u16.to_le_bytes());
    boot[19..21].copy_from_slice(&(VOLUME_SECTORS as u16).to_le_bytes());
    boot[21] = 0xF8;
    boot[22..24].copy_from_slice(&1u16.to_le_bytes());
    boot[24..26].copy_from_slice(&32u16.to_le_bytes());
    boot[26..28].copy_from_slice(&2u16.to_le_bytes());
    boot[38] = 0x29;
    boot[39..43].copy_from_slice(&0x4E4F_5441u32.to_le_bytes());
    boot[43..54].copy_from_slice(b"NO NAME    ");
    boot[54..62].copy_from_slice(b"FAT12   ");
    boot[510..].copy_from_slice(&[0x55, 0xAA]);
    let (fat_at, root_at, data_at) = (SECTOR_SIZE, 3 * SECTOR_SIZE, 5 * SECTOR_SIZE);
    let mut fat = vec![0u8; SECTOR_SIZE];
    set_fat12(&mut fat, 0, 0xFF8);
    set_fat12(&mut fat, 1, 0xFFF);
    let mut cluster = 2usize;
    for (i, (name, len)) in FILES.iter().enumerate() {
        let body = content(name, *len);
        let count = len.div_ceil(SECTOR_SIZE);
        let first = cluster;
        for c in 0..count {
            let next = if c + 1 == count {
                0xFFF
            } else {
                (cluster + 1) as u16
            };
            set_fat12(&mut fat, cluster, next);
            let from = c * SECTOR_SIZE;
            let part = &body[from..body.len().min(from + SECTOR_SIZE)];
            let at = data_at + (cluster - 2) * SECTOR_SIZE;
            v[at..at + part.len()].copy_from_slice(part);
            cluster += 1;
        }
        let entry = &mut v[root_at + i * 32..root_at + (i + 1) * 32];
        entry[..11].copy_from_slice(name.as_bytes());
        entry[11] = 0x20;
        let date: u16 = ((2026 - 1980) << 9) | (11 << 5) | 7;
        entry[16..18].copy_from_slice(&date.to_le_bytes());
        entry[24..26].copy_from_slice(&date.to_le_bytes());
        entry[26..28].copy_from_slice(&(first as u16).to_le_bytes());
        entry[28..32].copy_from_slice(&(*len as u32).to_le_bytes());
    }
    v[fat_at..fat_at + SECTOR_SIZE].copy_from_slice(&fat);
    v[fat_at + SECTOR_SIZE..fat_at + 2 * SECTOR_SIZE].copy_from_slice(&fat);
    v
}

/// The whole card image: sector 0 the header, zeros up to `data_lba`, then the encrypted volume.
fn encrypted_image(secret: &CardSecret, data_lba: u32, volume: &[u8]) -> Vec<u8> {
    let sectors = u64::from(data_lba) + (volume.len() / SECTOR_SIZE) as u64;
    let mut image = vec![0u8; data_lba as usize * SECTOR_SIZE];
    image[..SECTOR_SIZE]
        .copy_from_slice(&Header::with_data_lba(data_lba, sectors, secret).encode());
    let mut body = volume.to_vec();
    assert_eq!(
        Xts::<SoftAes>::new(&secret.keys()).encrypt_run(0, &mut body),
        Ok(())
    );
    image.extend(body);
    image
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cardcrypt")
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture_dir().join(name)).unwrap_or_default()
}

fn readme(code: &str) -> String {
    format!(
        "Small encrypted card image for the recovery tool's tests.\n\n\
         encrypted.img    the card: sector 0 header, zeros to sector {SMALL_DATA_LBA}, then the XTS-encrypted volume\n\
         plain-volume.img the volume as the computer should see it: FAT12, 128 sectors, files HELLO.TXT (1300 bytes) and DATA.BIN (700 bytes)\n\
         recovery code    {code}\n\n\
         The secret is bytes 0 to 15, a test value that protects nothing. The files are built by\n\
         crates/core/src/cardcrypt/tests/image.rs; regenerate after a deliberate format change with\n\
         UPDATE_CARDCRYPT_FIXTURE=1 cargo test -p nota-core cardcrypt::tests::image\n\
         HELLO.TXT byte i is (i * 31 + 72) mod 256; DATA.BIN byte i is (i * 31 + 68) mod 256 (first letter of the name added).\n"
    )
}

#[test]
fn the_committed_fixture_is_what_the_code_builds() {
    let secret = test_secret();
    let volume = fat12_volume();
    let image = encrypted_image(&secret, SMALL_DATA_LBA, &volume);
    let text = readme(&secret.recovery_text());
    if std::env::var_os("UPDATE_CARDCRYPT_FIXTURE").is_some() {
        let dir = fixture_dir();
        assert!(std::fs::create_dir_all(&dir).is_ok());
        assert!(std::fs::write(dir.join("encrypted.img"), &image).is_ok());
        assert!(std::fs::write(dir.join("plain-volume.img"), &volume).is_ok());
        assert!(std::fs::write(dir.join("README.txt"), &text).is_ok());
    }
    assert!(
        read("encrypted.img") == image,
        "encrypted.img is stale: UPDATE_CARDCRYPT_FIXTURE=1"
    );
    assert!(
        read("plain-volume.img") == volume,
        "plain-volume.img is stale"
    );
    assert_eq!(String::from_utf8_lossy(&read("README.txt")), text);
}

#[test]
fn the_image_decrypts_with_its_code_and_not_with_another() {
    let image = read("encrypted.img");
    let Ok(secret) = CardSecret::from_recovery_text("000g 40r4 0m30 e209 185g r38e 1w0") else {
        unreachable!("the fixture's code is valid");
    };
    let CardClass::Ours(header) = classify(&image, Some(&secret.key_check())) else {
        unreachable!("the image is ours with its own code");
    };
    assert_eq!(
        (header.data_lba, header.sector_count),
        (SMALL_DATA_LBA, 136)
    );
    let mut volume = image[header.data_lba as usize * SECTOR_SIZE..].to_vec();
    let xts = Xts::<SoftAes>::new(&secret.keys());
    assert_eq!(xts.decrypt_run(0, &mut volume), Ok(()));
    assert!(volume == read("plain-volume.img"));
    assert_eq!(&volume[510..512], [0x55, 0xAA]);
    for (name, len) in FILES {
        let at = 5 * SECTOR_SIZE
            + if name.starts_with('H') {
                0
            } else {
                3 * SECTOR_SIZE
            };
        assert_eq!(&volume[at..at + 64], &content(name, len)[..64], "{name}");
    }
    let other = CardSecret::from_bytes([5; 16]);
    assert!(matches!(
        classify(&image, Some(&other.key_check())),
        CardClass::AnotherDevice(_)
    ));
    let mut wrong = image[header.data_lba as usize * SECTOR_SIZE..].to_vec();
    assert_eq!(
        Xts::<SoftAes>::new(&other.keys()).decrypt_run(0, &mut wrong),
        Ok(())
    );
    assert!(wrong != read("plain-volume.img"));
}

#[test]
fn the_real_layout_starts_the_volume_at_sector_2048() {
    let secret = test_secret();
    let volume = fat12_volume();
    let image = encrypted_image(&secret, K_CRYPT_DATA_LBA, &volume);
    assert_eq!(image.len(), (2048 + VOLUME_SECTORS) * SECTOR_SIZE);
    assert!(
        image[SECTOR_SIZE..2048 * SECTOR_SIZE]
            .iter()
            .all(|b| *b == 0),
        "sectors 1 to 2047 are zero"
    );
    let CardClass::Ours(header) = classify(&image, Some(&secret.key_check())) else {
        unreachable!("ours");
    };
    assert_eq!(header.volume_sector(2048 + 3), Some(3));
    let mut body = image[2048 * SECTOR_SIZE..].to_vec();
    assert_eq!(
        Xts::<SoftAes>::new(&secret.keys()).decrypt_run(0, &mut body),
        Ok(())
    );
    assert!(body == volume);
}
