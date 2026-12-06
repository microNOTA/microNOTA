// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sector 0 of an encrypted card and what a first sector says about a card.
//!
//! The header is one plain 512-byte sector, little-endian:
//!
//! | bytes | field |
//! |-------|-------|
//! | 0..8 | magic `NOTACRYP` |
//! | 8..10 | format, 1 |
//! | 10..12 | sector size, 512 |
//! | 12..28 | cipher name `AES-128-XTS`, zero padded |
//! | 28..32 | `data_lba`: the first encrypted sector (`K_CRYPT_DATA_LBA`; a tool reads it from here) |
//! | 32..40 | the card's sector count |
//! | 40..56 | key check, `HMAC-SHA256(secret, "nota-card-check")[..16]` |
//! | 56..508 | zero |
//! | 508..512 | CRC-32 (IEEE) of bytes 0..508 |

use super::{CardSecret, K_CRYPT_DATA_LBA, SECTOR_SIZE};
use crate::agenda::journal::Crc32;
use crate::auth::hash::ct_eq;

const MAGIC: &[u8; 8] = b"NOTACRYP";
const FORMAT: u16 = 1;
const CIPHER: &[u8; 16] = b"AES-128-XTS\0\0\0\0\0";
const CRC_AT: usize = SECTOR_SIZE - 4;

/// Why a sector 0 with our magic is no valid header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// Fewer than 512 bytes.
    Short,
    /// The magic is not ours.
    Magic,
    /// A format other than 1 (a newer version wrote it).
    Format,
    /// A cipher other than `AES-128-XTS`.
    Cipher,
    /// A sector size other than 512.
    SectorSize,
    /// `data_lba` is 0 or not below the sector count.
    Geometry,
    /// The CRC-32 does not match.
    Crc,
}

/// A parsed header of this device family. The key check is not secret (it is a 16-byte MAC of a 128-bit secret).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The first encrypted sector; encrypted sector numbers count from here.
    pub data_lba: u32,
    /// All sectors of the card.
    pub sector_count: u64,
    /// `CardSecret::key_check` of the secret the card was formatted with.
    pub key_check: [u8; 16],
}

impl Header {
    /// The header of a card of `sector_count` sectors formatted for `secret`, data from [`K_CRYPT_DATA_LBA`].
    #[must_use]
    pub fn new(sector_count: u64, secret: &CardSecret) -> Self {
        Header::with_data_lba(K_CRYPT_DATA_LBA, sector_count, secret)
    }

    /// As [`Header::new`] with another first data sector (small test images).
    #[must_use]
    pub fn with_data_lba(data_lba: u32, sector_count: u64, secret: &CardSecret) -> Self {
        Header {
            data_lba,
            sector_count,
            key_check: secret.key_check(),
        }
    }

    /// The 512 bytes of sector 0.
    #[must_use]
    pub fn encode(&self) -> [u8; SECTOR_SIZE] {
        let mut out = [0u8; SECTOR_SIZE];
        out[..8].copy_from_slice(MAGIC);
        out[8..10].copy_from_slice(&FORMAT.to_le_bytes());
        out[10..12].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
        out[12..28].copy_from_slice(CIPHER);
        out[28..32].copy_from_slice(&self.data_lba.to_le_bytes());
        out[32..40].copy_from_slice(&self.sector_count.to_le_bytes());
        out[40..56].copy_from_slice(&self.key_check);
        let crc = Crc32::of(&out[..CRC_AT]);
        out[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// Reads sector 0 (its first 512 bytes) as a header.
    ///
    /// # Errors
    /// `HeaderError` when the sector is short, is not ours, is of another format or is damaged.
    pub fn parse(sector: &[u8]) -> Result<Header, HeaderError> {
        let sector: &[u8; SECTOR_SIZE] = sector
            .get(..SECTOR_SIZE)
            .and_then(|s| s.try_into().ok())
            .ok_or(HeaderError::Short)?;
        if &sector[..8] != MAGIC {
            return Err(HeaderError::Magic);
        }
        let crc = u32::from_le_bytes(word(sector, CRC_AT));
        if Crc32::of(&sector[..CRC_AT]) != crc {
            return Err(HeaderError::Crc);
        }
        if u16::from_le_bytes([sector[8], sector[9]]) != FORMAT {
            return Err(HeaderError::Format);
        }
        if u16::from_le_bytes([sector[10], sector[11]]) as usize != SECTOR_SIZE {
            return Err(HeaderError::SectorSize);
        }
        if &sector[12..28] != CIPHER {
            return Err(HeaderError::Cipher);
        }
        let data_lba = u32::from_le_bytes(word(sector, 28));
        let mut count = [0u8; 8];
        count.copy_from_slice(&sector[32..40]);
        let sector_count = u64::from_le_bytes(count);
        if data_lba == 0 || u64::from(data_lba) >= sector_count {
            return Err(HeaderError::Geometry);
        }
        let mut key_check = [0u8; 16];
        key_check.copy_from_slice(&sector[40..56]);
        Ok(Header {
            data_lba,
            sector_count,
            key_check,
        })
    }

    /// Whether `secret` is the one this card was formatted with (constant time).
    #[must_use]
    pub fn matches(&self, secret: &CardSecret) -> bool {
        ct_eq(&self.key_check, &secret.key_check())
    }

    /// The number of card sector `lba` counted from the first encrypted sector, the XTS tweak; `None` in the header area.
    #[must_use]
    pub fn volume_sector(&self, lba: u64) -> Option<u64> {
        lba.checked_sub(u64::from(self.data_lba))
    }
}

fn word(sector: &[u8; SECTOR_SIZE], at: usize) -> [u8; 4] {
    [sector[at], sector[at + 1], sector[at + 2], sector[at + 3]]
}

/// What a card's sector 0 says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardClass {
    /// A valid header whose key check matches the device's key: readable.
    Ours(Header),
    /// A valid header of another key (another device, or this one before a reset that kept the card), or this device
    /// holds no key: not touched; its recovery code reads it on a computer.
    AnotherDevice(Header),
    /// A FAT boot sector or an MBR with a FAT partition: a plain card.
    PlainFat,
    /// Anything else, a damaged or newer header included.
    Unreadable,
}

/// Classifies the first sector. `own_check` is [`CardSecret::key_check`] of the key in the settings, `None` when there is
/// none (encryption off); never panics, whatever the bytes.
#[must_use]
pub fn classify(sector0: &[u8], own_check: Option<&[u8; 16]>) -> CardClass {
    match Header::parse(sector0) {
        Ok(header) => match own_check {
            Some(check) if ct_eq(&header.key_check, check) => CardClass::Ours(header),
            _ => CardClass::AnotherDevice(header),
        },
        Err(HeaderError::Magic | HeaderError::Short) if is_plain_fat(sector0) => {
            CardClass::PlainFat
        }
        Err(_) => CardClass::Unreadable,
    }
}

/// The 0x55 0xAA signature and either a FAT boot sector (jump, a sane BPB) or an MBR whose first partition is FAT.
fn is_plain_fat(s: &[u8]) -> bool {
    if s.len() < SECTOR_SIZE || s[510] != 0x55 || s[511] != 0xAA {
        return false;
    }
    let bytes_per_sector = u16::from_le_bytes([s[11], s[12]]);
    let boot_sector = matches!(s[0], 0xEB | 0xE9)
        && matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096)
        && s[13].is_power_of_two();
    let boot_flag = matches!(s[446], 0x00 | 0x80);
    let fat_type = matches!(s[450], 0x01 | 0x04 | 0x06 | 0x0B | 0x0C | 0x0E);
    let sectors = u32::from_le_bytes([s[458], s[459], s[460], s[461]]);
    boot_sector || (boot_flag && fat_type && sectors > 0)
}
