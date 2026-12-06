// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The crash records' one key in the encrypted settings: `crash.rec`, the blob `nota_core::crash::Records` writes
//! (at most `BLOB_MAX` bytes). The platform keeps the bytes; whether they read back is `Records::append_blob`'s and the page's judgement.

use nota_core::crash::BLOB_MAX;
use nota_core::ports::SettingsError;

use super::{storage, PlatformSettings};

/// The NVS key of the records.
const KEY_CRASH: &str = "crash.rec";

impl PlatformSettings {
    /// The stored blob, `None` when the key is absent (or of another type: NVS answers "not found"). A blob longer than `BLOB_MAX` is
    /// not ours and is `Corrupt`.
    pub fn crash_blob(&mut self) -> Result<Option<Vec<u8>>, SettingsError> {
        let nvs = self.open()?;
        let Some(len) = nvs.blob_len(KEY_CRASH).map_err(storage)? else {
            return Ok(None);
        };
        if len > BLOB_MAX {
            return Err(SettingsError::Corrupt);
        }
        let mut buf = vec![0u8; len];
        let read = nvs.get_blob(KEY_CRASH, &mut buf).map_err(storage)?;
        Ok(read.map(<[u8]>::to_vec))
    }

    /// Replaces the stored blob (one flash write); refused when it is longer than `BLOB_MAX`.
    pub fn store_crash_blob(&mut self, blob: &[u8]) -> Result<(), SettingsError> {
        if blob.len() > BLOB_MAX {
            return Err(SettingsError::Refused);
        }
        self.open()?.set_blob(KEY_CRASH, blob).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }
}
