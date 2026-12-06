// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the settings menu's status lines are made of: a few plain values of the device's settings,
//! read in one call and with no card read. No secret is among them: the key is its state, the
//! password a flag, the tokens a count.

use nota_core::settings::KeyState;
use nota_core::settings::ZoneName;
use nota_core::time::Millis;
use nota_core::volume::VolumeLevel;

use super::{OrgStatus, OutletView, SettingsView, TxStatus, WebBackend};

/// The values the side menu's status lines show, one per section that has a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSummary {
    pub volume: VolumeLevel,
    pub sleep: Millis,
    /// The saved home networks (names are not needed).
    pub networks: usize,
    pub zone: Option<ZoneName>,
    pub key: KeyState,
    pub transcribe: bool,
    pub organise: bool,
    pub outlet: bool,
    pub password: bool,
    /// The API tokens; none are counted while there is no password.
    pub tokens: usize,
}

impl SettingsSummary {
    /// The summary from the reads the page makes anyway: the trait's default body and the fake's.
    /// The firmware answers from one read of the application instead.
    pub fn read<B: WebBackend + ?Sized>(backend: &B) -> SettingsSummary {
        let password = backend.password_set();
        SettingsSummary::of(
            &backend.settings(),
            &backend.tx_status(),
            &backend.org_status(),
            &backend.outlet(),
            password,
            if password {
                backend.api_tokens().len()
            } else {
                0
            },
        )
    }

    pub fn of(
        view: &SettingsView,
        tx: &TxStatus,
        org: &OrgStatus,
        out: &OutletView,
        password: bool,
        tokens: usize,
    ) -> SettingsSummary {
        SettingsSummary {
            volume: view.volume,
            sleep: view.ui.sleep,
            networks: view.networks.len(),
            zone: view.zone,
            key: tx.key,
            transcribe: tx.on,
            organise: org.on,
            outlet: out.settings.form.on,
            password,
            tokens: if password { tokens } else { 0 },
        }
    }
}
