// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device lock's seven `lock.*` keys in the encrypted settings: `lock_raw` reads them as `lock::policy::Raw`,
//! `write_lock` stores the counter and the wait (every setter commits, so a write that returned Ok is in flash: the entry is checked
//! only after it), `store_lock` the whole record (hashes, switches, length, then the counter) and `remove_lock` erases it (hashes and length
//! first). A cut between two of those writes leaves a record `from_raw` calls damaged, which closes the device.

use nota_core::lock::policy::{
    LockRecord, Raw, Writes, KEY_FAIL, KEY_N, KEY_PAT, KEY_PIN, KEY_TITLES, KEY_UNTIL, KEY_WIPE,
};
use nota_core::ports::SettingsError;

use super::{put, storage, PlatformSettings};

/// A hash blob is 48 or 49 bytes; a longer one is not ours and is not read.
const BLOB_MAX: usize = 64;

impl PlatformSettings {
    /// The seven keys as stored. A key of the wrong type reads as absent (NVS answers "not found"), which `from_raw` judges.
    pub fn lock_raw(&mut self) -> Result<Raw, SettingsError> {
        Ok(Raw {
            pat: self.lock_blob(KEY_PAT)?,
            pin: self.lock_blob(KEY_PIN)?,
            n: self.open()?.get_u8(KEY_N).map_err(storage)?,
            fail: self.open()?.get_u8(KEY_FAIL).map_err(storage)?,
            until: self.open()?.get_u32(KEY_UNTIL).map_err(storage)?,
            wipe: self.open()?.get_u8(KEY_WIPE).map_err(storage)?,
            titles: self.open()?.get_u8(KEY_TITLES).map_err(storage)?,
        })
    }

    /// The counter and the wait; a value equal to the stored one is already in flash and is not written again.
    pub fn write_lock(&mut self, writes: &Writes) -> Result<(), SettingsError> {
        if let Some(fail) = writes.fail {
            self.put_lock_u8(KEY_FAIL, fail)?;
        }
        if let Some(until) = writes.until {
            let nvs = self.open()?;
            let changed = put(nvs.get_u32(KEY_UNTIL), until, |v| nvs.set_u32(KEY_UNTIL, v))?;
            self.writes += u32::from(changed);
        }
        Ok(())
    }

    /// A new lock: the counter is the last key, so a cut never leaves a cleared counter beside the old hashes.
    pub fn store_lock(&mut self, record: &LockRecord) -> Result<(), SettingsError> {
        let raw = record.to_raw();
        let (Some(pat), Some(pin)) = (raw.pat.as_deref(), raw.pin.as_deref()) else {
            return Err(SettingsError::Refused);
        };
        self.put_lock_blob(KEY_PAT, pat)?;
        self.put_lock_blob(KEY_PIN, pin)?;
        self.put_lock_u8(KEY_WIPE, raw.wipe.unwrap_or(0))?;
        self.put_lock_u8(KEY_TITLES, raw.titles.unwrap_or(0))?;
        self.put_lock_u8(KEY_N, raw.n.unwrap_or(0))?;
        self.write_lock(&Writes {
            fail: raw.fail,
            until: raw.until,
        })
    }

    /// Erases the seven keys, the hashes and the length first.
    pub fn remove_lock(&mut self) -> Result<(), SettingsError> {
        let mut removed = 0u32;
        for key in [
            KEY_PAT, KEY_PIN, KEY_N, KEY_FAIL, KEY_UNTIL, KEY_WIPE, KEY_TITLES,
        ] {
            removed += u32::from(self.open()?.remove(key).map_err(storage)?);
        }
        self.writes += removed;
        Ok(())
    }

    fn lock_blob(&mut self, key: &str) -> Result<Option<Vec<u8>>, SettingsError> {
        let nvs = self.open()?;
        let Some(len) = nvs.blob_len(key).map_err(storage)? else {
            return Ok(None);
        };
        if len > BLOB_MAX {
            return Err(SettingsError::Corrupt);
        }
        let mut buf = vec![0u8; len];
        let read = nvs.get_blob(key, &mut buf).map_err(storage)?;
        Ok(read.map(<[u8]>::to_vec))
    }

    fn put_lock_blob(&mut self, key: &str, bytes: &[u8]) -> Result<(), SettingsError> {
        if self.lock_blob(key).ok().flatten().as_deref() == Some(bytes) {
            return Ok(());
        }
        self.open()?.set_blob(key, bytes).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn put_lock_u8(&mut self, key: &str, value: u8) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        let changed = put(nvs.get_u8(key), value, |v| nvs.set_u8(key, v))?;
        self.writes += u32::from(changed);
        Ok(())
    }
}
