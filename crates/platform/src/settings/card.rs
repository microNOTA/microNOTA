// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card's three keys `card.on`, `card.key` and `card.plain` in the encrypted settings: the `cardcrypt::SettingKv`
//! port over the NVS handle, with a value of another kind or length read as absent (core's `CardSetting::load` decodes the rest). A put of a
//! value equal to the stored one is not written again; every setter commits. The key's bytes are never logged. Call only from a thread whose
//! stack is in internal RAM: an NVS read or write turns the cache off.

use nota_core::cardcrypt::{
    CardSetting, SettingKey, SettingKv, SettingKvError, SettingValue, SettingWrite,
};

use super::PlatformSettings;

/// The key blob is exactly the secret's 16 bytes; a longer blob is not read.
const KEY_BYTES: usize = 16;

impl SettingKv for PlatformSettings {
    fn get(&mut self, key: SettingKey) -> Option<SettingValue> {
        let nvs = self.open().ok()?;
        let name = key.name();
        match key {
            SettingKey::On | SettingKey::Plain => {
                nvs.get_u8(name).ok().flatten().map(SettingValue::U8)
            }
            SettingKey::Key => {
                if nvs.blob_len(name).ok().flatten()? != KEY_BYTES {
                    return None;
                }
                let mut buf = [0u8; KEY_BYTES];
                let read = nvs.get_blob(name, &mut buf).ok().flatten()?;
                Some(SettingValue::Blob(read.to_vec()))
            }
        }
    }

    fn put(&mut self, key: SettingKey, value: SettingValue) -> Result<(), SettingKvError> {
        if SettingKv::get(self, key).as_ref() == Some(&value) {
            return Ok(());
        }
        let nvs = self.open().map_err(|_| SettingKvError)?;
        let name = key.name();
        let written = match value {
            SettingValue::U8(n) => nvs.set_u8(name, n),
            SettingValue::Blob(bytes) => nvs.set_blob(name, &bytes),
        };
        written.map_err(|e| {
            log::warn!("settings storage: {e}");
            SettingKvError
        })?;
        self.writes += 1;
        Ok(())
    }

    fn erase(&mut self, key: SettingKey) -> Result<(), SettingKvError> {
        let nvs = self.open().map_err(|_| SettingKvError)?;
        let removed = nvs.remove(key.name()).map_err(|e| {
            log::warn!("settings storage: {e}");
            SettingKvError
        })?;
        self.writes += u32::from(removed);
        Ok(())
    }
}

impl PlatformSettings {
    /// What the card's keys hold, decoded (encryption off without a usable key).
    pub fn card_setting(&mut self) -> CardSetting {
        CardSetting::load(self)
    }

    /// Stores `writes` in their order, stopping at the first that fails; `setting` follows each write that was stored.
    pub fn card_commit(
        &mut self,
        setting: &mut CardSetting,
        writes: &[SettingWrite],
    ) -> Result<(), SettingKvError> {
        setting.commit(writes, self)
    }

    /// Destroys the card key (the reset's first card step, before the card is touched); no key is no error.
    pub fn destroy_card_key(&mut self) -> Result<(), SettingKvError> {
        SettingWrite::Key(None).commit(self)
    }
}
