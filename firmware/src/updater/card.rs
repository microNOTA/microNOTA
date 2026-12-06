// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B's card: the files of `NOTA/UPD/` and the owner's file through `UpdFiles` over the FAT mount, or `Absent` when the card
//! cannot be mounted (no card, or one B does not mount: another key, a plain card while encryption is on). The mount is A's: with the card
//! key of the settings `cryptdisk::mount` reads sector 0 and mounts an encrypted card through the XTS driver (B writes only `upd.*` files,
//! the layer is the same), without one IDF's plain mount runs directly.

use nota_core::cardcrypt::CardSetting;
use nota_core::update::updater::{Card, CardError, File};
use nota_platform::cryptdisk::{self, CryptError, Mounted};
use nota_platform::fatvfs::FatVfs;
use nota_platform::sdcard::SdCard;
use nota_storage::updfiles::UpdFiles;

/// Mounts the card as A does: by the card key (`allow_plain` is the plain choice, `card.plain`, so that a card A mounts plain is B's too).
pub fn mount(setting: &CardSetting) -> Result<Mounted, CryptError> {
    match setting.secret() {
        Some(key) => cryptdisk::mount(Some(key), setting.allow_plain()),
        None => SdCard::mount()
            .map(Mounted::Plain)
            .map_err(CryptError::Card),
    }
}

/// The files on a mounted card.
pub fn files() -> UpdFiles<FatVfs> {
    UpdFiles::new(FatVfs::new())
}

/// No card: nothing is there and nothing can be written.
pub struct Absent;

impl Card for Absent {
    fn present(&self) -> bool {
        false
    }

    fn read_plan(&self) -> Result<Option<Vec<u8>>, CardError> {
        Err(CardError::NoCard)
    }

    fn write_plan(&mut self, _line: &[u8]) -> Result<(), CardError> {
        Err(CardError::NoCard)
    }

    fn len(&self, _file: File) -> Result<Option<u64>, CardError> {
        Err(CardError::NoCard)
    }

    fn read_at(&self, _file: File, _offset: u64, _buf: &mut [u8]) -> Result<(), CardError> {
        Err(CardError::NoCard)
    }

    fn adopt_firmware(&mut self) -> Result<(), CardError> {
        Err(CardError::NoCard)
    }
}
