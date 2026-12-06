// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the data file reads of the application: the device's name and the non-secret settings as the application runs with them. The
//! application holds no key, token, password or Wi-Fi password (they live in the settings
//! storage and are read where they are used), and [`ExportSettings`] has no field for the outlet's
//! address, so nothing here can hand one over.
//!
//! `App::{export_device, export_settings}`.

use super::App;
use crate::connect::Slot;
use crate::data::export::{ExportSettings, OutletChoices};

impl App {
    /// The device's name, by which a merge knows a file is its own.
    pub fn export_device(&self) -> &str {
        self.web.host_name()
    }

    /// The settings of the data file.
    pub fn export_settings(&self) -> ExportSettings {
        ExportSettings {
            zone: self.saved_zone,
            volume: self.volume,
            ui: self.ui,
            transcribe: self.tx_cfg.transcribe,
            organise: self.organise,
            outlet: OutletChoices::of(&self.outlet.form),
            prices: self.prices,
            vocab: self.vocab.clone(),
            connections: Slot::ALL.map(|slot| self.connection(slot).cloned()),
        }
    }
}
