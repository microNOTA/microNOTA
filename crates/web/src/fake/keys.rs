// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's signing keys: the `ABOUT` facts a test sets, the owner's key the page stores,
//! and what the application does with a change on a locked chip (refuses it).
//!
//! `FakeBackend::{set_about, set_open_device, owner_key}`.

use std::sync::Mutex;

use nota_core::about::{trusted_keys, AboutFacts, KeyName};
use nota_core::chip::{ChipState, Fuses};
use nota_core::settings::SettingsChange;
use nota_core::update::keys::OwnerKey;
use nota_core::web::WebReply;

use super::FakeBackend;

#[derive(Debug, Default)]
pub(super) struct KeysFake {
    about: Mutex<Option<AboutFacts>>,
    owner: Mutex<Option<OwnerKey>>,
}

fn held<T>(cell: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    cell.lock().unwrap_or_else(|e| e.into_inner())
}

impl FakeBackend {
    /// What `ABOUT ›` shows; `None` is a device without the facts.
    pub fn set_about(&self, about: Option<AboutFacts>) {
        *held(&self.keys.about) = about;
    }

    /// An open chip that trusts a project and a backup key (made-up digests), as the desk and the secrecy sweeps show it.
    pub fn set_open_device(&self) {
        let chip = ChipState::from_fuses(&Fuses::default());
        let built_in = [
            (KeyName::Project, [0x3F; 32]),
            (KeyName::Backup, [0x91; 32]),
        ];
        self.set_about(Some(AboutFacts {
            keys: trusted_keys(Some(&chip), &built_in, None),
            chip: Some(chip),
            firmware: "0.1.0",
            updater: Some(1),
        }));
    }

    /// The owner's key the page stored.
    pub fn owner_key(&self) -> Option<OwnerKey> {
        held(&self.keys.owner).clone()
    }

    pub(super) fn about_facts(&self) -> Option<AboutFacts> {
        held(&self.keys.about).clone()
    }

    /// The application's rule: a chip with secure boot on takes no change of the owner's key; the list follows a stored one.
    pub(super) fn owner_key_change(&self, change: SettingsChange) -> WebReply {
        let mut about = held(&self.keys.about);
        let Some(about) = about.as_mut() else {
            return WebReply::Failed;
        };
        if about.chip.as_ref().is_some_and(|chip| chip.secure_boot) {
            return WebReply::Failed;
        }
        let mut owner = held(&self.keys.owner);
        match change {
            SettingsChange::SetOwnerKey(key) => {
                about.set_owner(Some(key.digest()));
                *owner = Some(key);
            }
            _ => {
                about.set_owner(None);
                *owner = None;
            }
        }
        WebReply::Saved
    }
}
