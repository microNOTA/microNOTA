// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's data file: the settings it holds, the agenda a test put in
//! (`set_api_agenda`) read through the same pure functions as the firmware's (`device::export`),
//! and the usage a test sets. Without an agenda the export is a 503, as on the device.
//!
//! `FakeBackend::set_usage`.

use nota_core::data::export::{ExportSettings, OutletChoices};
use nota_core::outlet::wire::MemoRecord;
use nota_core::recording::Meta;
use nota_core::transcribe::state::MemoState;
use nota_core::usage::Months;

use super::FakeBackend;
use crate::backend::TaskDate;
use crate::backend::WebBackend;
use crate::device::{export, stats};

impl FakeBackend {
    /// What `STATS.JSN` holds of the usage.
    pub fn set_usage(&self, months: Months) {
        *self.api.usage.lock().unwrap_or_else(|e| e.into_inner()) = months;
    }

    /// The settings of the data file, from what the fake holds: it holds a Wi-Fi password, a
    /// key, a token and an address, and none of them has a place in the result.
    fn export_settings(&self) -> ExportSettings {
        let organise = self.org_status().on;
        let outlet = OutletChoices::of(&self.outlet().settings.form);
        let state = self.state();
        ExportSettings {
            zone: state.zone,
            volume: state.volume,
            ui: state.ui,
            transcribe: state.tx_on,
            organise,
            outlet,
            prices: state.prices,
            vocab: state.vocab.clone(),
            connections: state.conn_settings(),
        }
    }

    pub(super) fn export_front_bytes(&self) -> Option<Vec<u8>> {
        let settings = self.export_settings();
        let device = self.state().host.clone().unwrap_or_default();
        self.api
            .read(|r| export::front(r, &device, &settings).ok())
            .flatten()
    }

    pub(super) fn export_record_list(
        &self,
        memos: &[(Meta, MemoState)],
    ) -> Option<Vec<MemoRecord>> {
        self.api.read(|r| export::records(r, memos))
    }

    /// The dates of the tasks of the agenda a test put in.
    pub(super) fn stats_task_dates(&self) -> Option<Vec<TaskDate>> {
        self.api.read(stats::task_dates)
    }

    pub(super) fn export_months(&self) -> Option<Months> {
        self.state().card.then(|| {
            self.api
                .usage
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        })
    }
}
