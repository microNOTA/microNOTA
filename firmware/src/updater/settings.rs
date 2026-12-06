// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B's view of the encrypted settings: `Store` reads `upd.gen` and the owner's key for the image check and implements
//! `UpdSettings` (the failed version goes into `upd.fail`). It opens the NVS only when the HMAC key is already burned: B never makes
//! the key and never erases a plain NVS (A's first start does that); without it B checks with generation 0 and the built-in keys. It also
//! reads the card's keys (`card.on`, `card.key`, `card.plain`) to mount an encrypted card, and writes none of them.

use nota_core::cardcrypt::CardSetting;
use nota_core::update::flow::store::{Key, Kv, UpdState, Value};
use nota_core::update::updater::{Fault, UpdSettings};
use nota_core::update::version::Version;
use nota_platform::imagecheck;
use nota_platform::settings::{self, PlatformSettings};

use super::keys;

pub struct Store {
    settings: Option<PlatformSettings>,
}

impl Store {
    pub fn open() -> Store {
        let burned = settings::hmac_key_burned();
        if !burned {
            log::info!("settings: no NVS key burned, B reads none");
        }
        Store {
            settings: burned.then(PlatformSettings::new),
        }
    }

    /// The highest data generation this device has run (`upd.gen`); 0 when none is stored or the settings are not open.
    pub fn data_gen(&mut self) -> u32 {
        match self.settings.as_mut().and_then(|s| s.get(Key::Gen)) {
            Some(Value::U32(generation)) => generation,
            _ => 0,
        }
    }

    /// The card's keys as stored: without settings, or without a usable key, the card is mounted plain.
    pub fn card_setting(&mut self) -> CardSetting {
        self.settings
            .as_mut()
            .map(PlatformSettings::card_setting)
            .unwrap_or_default()
    }

    /// `Expect::trusted`: the chip's unrevoked eFuse digests when secure boot is on, else the built-in ones and the owner's key. An
    /// eFuse that cannot be read trusts nothing: every image is then refused.
    pub fn trusted(&mut self) -> Vec<[u8; 32]> {
        let owner = self.settings.as_mut().and_then(|s| {
            s.owner_key_digest().unwrap_or_else(|e| {
                log::warn!("owner key unreadable: {e:?}");
                None
            })
        });
        imagecheck::trusted(&keys::BUILT_IN, owner).unwrap_or_else(|e| {
            log::error!("the trusted keys are unreadable: {e}");
            Vec::new()
        })
    }
}

impl UpdSettings for Store {
    fn mark_failed(&mut self, version: &Version) -> Result<(), Fault> {
        let settings = self.settings.as_mut().ok_or(Fault)?;
        let state = UpdState::load(settings);
        if state.failed.contains(version) {
            return Ok(());
        }
        state
            .mark_failed(version.clone())
            .commit(settings)
            .map_err(|_| {
                log::warn!("settings: the failed version was not stored");
                Fault
            })?;
        log::info!("settings: a version marked failed");
        Ok(())
    }
}
