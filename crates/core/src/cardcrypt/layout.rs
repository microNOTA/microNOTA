// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where an encrypted card's volume lies, and what the device does with a card whose sector 0 it has read. Pure: the platform's disk driver asks it for every card sector it touches.
//!
//! * [`Layout`]: the volume starts at `data_lba` ([`K_CRYPT_DATA_LBA`]); volume sector `n` is card sector `data_lba + n` and its
//!   XTS tweak is `n` ([`super::Header::volume_sector`] is the inverse). A header whose `data_lba` is another number is refused
//!   (the device only ever writes 2 048; the recovery tool honours any, a card from another tool is not ours to mount) and so is
//!   one that claims more sectors than the real card has (a clone on a smaller card); fewer is fine, the volume then ends at the
//!   header's count.
//! * [`pick`]: sector 0's class and the card's size → the driver (encrypted, plain) or the reason for touching nothing.
//! * [`erase_pieces`]: the card's erase in pieces of [`ERASE_PIECE_SECTORS`], because IDF computes the command's timeout in 32 bits.

use super::{CardClass, CardSecret, Header, K_CRYPT_DATA_LBA};

/// CMD38 over the card in pieces of 2²² sectors (2 GiB): `sdmmc_erase_sectors` wraps its timeout above 4 GiB.
pub const ERASE_PIECE_SECTORS: u32 = 1 << 22;
/// `f_mkfs`'s cluster: 32 KiB, which is also the erase block FatFs aligns the data area to.
pub const CLUSTER_SECTORS: u32 = 64;
/// The smallest volume `f_mkfs` can make as FAT32 with [`CLUSTER_SECTORS`] clusters: 65 525 clusters (FAT32's lower bound) and
/// room for the reserved sectors, two FATs and the alignment.
pub const MIN_VOLUME_SECTORS: u32 = 65_525 * CLUSTER_SECTORS + 4_096;

/// Why a card cannot carry an encrypted volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutError {
    /// Too small for a FAT32 volume of 32 KiB clusters behind the header area.
    CardTooSmall,
    /// More sectors than FatFs's 32-bit sector numbers reach.
    CardTooLarge,
    /// The header's first data sector is not [`K_CRYPT_DATA_LBA`].
    DataLba,
    /// The header counts more sectors than this card has.
    CardShrunk,
}

/// The mapping between a card's sectors and its encrypted volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    data_lba: u32,
    volume_sectors: u32,
}

impl Layout {
    /// The layout for formatting a card of `card_sectors` sectors.
    ///
    /// # Errors
    /// [`LayoutError::CardTooSmall`] or [`LayoutError::CardTooLarge`].
    pub fn new_card(card_sectors: u64) -> Result<Layout, LayoutError> {
        Layout::of(K_CRYPT_DATA_LBA, card_sectors)
    }

    /// The layout a card's header describes, on a card that really has `card_sectors` sectors.
    ///
    /// # Errors
    /// [`LayoutError::DataLba`], [`LayoutError::CardShrunk`], or a size error of [`Layout::new_card`] for the header's count.
    pub fn from_header(header: &Header, card_sectors: u64) -> Result<Layout, LayoutError> {
        if header.data_lba != K_CRYPT_DATA_LBA {
            return Err(LayoutError::DataLba);
        }
        if header.sector_count > card_sectors {
            return Err(LayoutError::CardShrunk);
        }
        Layout::of(header.data_lba, header.sector_count)
    }

    fn of(data_lba: u32, sectors: u64) -> Result<Layout, LayoutError> {
        let volume = sectors.saturating_sub(u64::from(data_lba));
        let volume_sectors = u32::try_from(volume).map_err(|_| LayoutError::CardTooLarge)?;
        if volume_sectors < MIN_VOLUME_SECTORS {
            return Err(LayoutError::CardTooSmall);
        }
        if data_lba.checked_add(volume_sectors).is_none() {
            return Err(LayoutError::CardTooLarge);
        }
        Ok(Layout {
            data_lba,
            volume_sectors,
        })
    }

    /// The header for this layout and `secret`: its sector count is where the volume ends.
    #[must_use]
    pub fn header(&self, secret: &CardSecret) -> Header {
        Header::with_data_lba(
            self.data_lba,
            u64::from(self.data_lba) + u64::from(self.volume_sectors),
            secret,
        )
    }

    /// The first encrypted card sector.
    #[must_use]
    pub fn data_lba(&self) -> u32 {
        self.data_lba
    }

    /// The sectors FatFs and the USB drive see.
    #[must_use]
    pub fn volume_sectors(&self) -> u32 {
        self.volume_sectors
    }

    /// The card sector of volume sector `sector` for a transfer of `count` sectors, `None` when it leaves the volume. The XTS
    /// tweak of the first sector is `sector` itself.
    #[must_use]
    pub fn card_lba(&self, sector: u32, count: u32) -> Option<u32> {
        let end = sector.checked_add(count)?;
        if count == 0 || end > self.volume_sectors {
            return None;
        }
        self.data_lba.checked_add(sector)
    }
}

/// Why the device mounts nothing of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A plain card while encryption is on and the owner has not chosen "use plain for now".
    PlainCard,
    /// A header of another key (or this device holds none).
    AnotherDevice,
    /// Neither ours nor FAT.
    Unreadable,
    /// Ours by key, but the volume does not fit this card.
    Layout(LayoutError),
}

/// What the mount does with a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picked {
    /// The XTS driver with this mapping.
    Encrypted(Layout),
    /// IDF's plain driver, unchanged.
    Plain,
    /// Nothing is mounted and nothing is written; the card counts as missing.
    Refused(Refusal),
}

/// The driver for a card whose sector 0 classified as `class`, on a card of `card_sectors` sectors. `allow_plain` is true while
/// encryption is off or the owner chose "use plain for now".
#[must_use]
pub fn pick(class: &CardClass, card_sectors: u64, allow_plain: bool) -> Picked {
    match class {
        CardClass::Ours(header) => match Layout::from_header(header, card_sectors) {
            Ok(layout) => Picked::Encrypted(layout),
            Err(e) => Picked::Refused(Refusal::Layout(e)),
        },
        CardClass::AnotherDevice(_) => Picked::Refused(Refusal::AnotherDevice),
        CardClass::PlainFat if allow_plain => Picked::Plain,
        CardClass::PlainFat => Picked::Refused(Refusal::PlainCard),
        CardClass::Unreadable => Picked::Refused(Refusal::Unreadable),
    }
}

/// The `(first sector, count)` of each CMD38 command that erases a card of `total` sectors.
pub fn erase_pieces(total: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..total)
        .step_by(ERASE_PIECE_SECTORS as usize)
        .map(move |first| (first, ERASE_PIECE_SECTORS.min(total - first)))
}
