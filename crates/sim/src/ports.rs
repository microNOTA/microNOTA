// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fake ports: each keeps its state behind a shared handle, can be told to fail, and
//! records its calls in a [`PortLog`] when one is attached.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_core::{
    BatterySensor, Frame, Millis, Panel, PanelError, Power, RefreshMode, Rtc, RtcError, RtcReading,
    SensorError, Settings, SettingsError, SleepOutcome, TimeSync, TimeSyncError, UnixSecs,
    WakeReason,
};

use nota_core::auth::{stored, PasswordHash, Tokens};
use nota_core::boot::ResetScope;
use nota_core::frame::RowRange;
use nota_core::ink::Fast;
use nota_core::outlet::settings::{validate_token, OutletForm, OutletSettings, StoredOutlet};
use nota_core::settings::{
    blob, Networks, Secret, SettingsChange, StoredUi, StoredUiValues, UiSettings, ZoneName,
};
use nota_core::transcribe::answer::Problem;
use nota_core::update::keys::OwnerKey;
use nota_core::usage::{Prices, StoredPrices};
use nota_core::vocab::Vocabulary;

use crate::log::Log;

/// What a fake port was asked to do, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortCall {
    RtcRead,
    RtcWrite(UnixSecs),
    BatterySample(usize),
    SetVolume(u8),
    SetSyncFailure(u64),
    /// The whole list; an empty one removes the entry.
    SetNetworks(Networks),
    SetZone(ZoneName),
    /// One of the device settings (`Hold`, `Double`, `Sleep`, `Invert`).
    SetUi(SettingsChange),
    SetTranscribe(bool),
    SetOrganise(bool),
    /// A key was stored; the call never carries it.
    SetApiKey,
    RemoveApiKey,
    SetTxProblem(Option<Problem>),
    /// A save of the Outlet group (its content is the page's; nothing secret is in it).
    SetOutlet,
    /// A save of the Prices group (the three prices, or the reference ones for a reset).
    SetPrices,
    /// A write of the vocabulary list; the call never carries a word.
    SetVocab,
    /// A token was stored or removed; the calls never carry it.
    SetOutletToken,
    RemoveOutletToken,
    /// The page password's hash was stored or erased, the API tokens stored or erased; the calls
    /// never carry a byte.
    SetPassword,
    RemovePassword,
    SetApiTokens,
    Present(RefreshMode),
    /// The panel's fast session was ended on purpose (`P_DRAW_HOLD`, the sleep).
    Settle,
    DeepSleep(SleepOutcome),
    TimeSyncRun(Millis),
}

pub type PortLog = Log<PortCall>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct Calls(Option<PortLog>);

impl Calls {
    fn note(&self, call: PortCall) {
        if let Some(log) = &self.0 {
            log.record(call);
        }
    }
}

#[derive(Debug)]
struct RtcState {
    reading: RtcReading,
    fail: bool,
    writes: Vec<UnixSecs>,
    calls: Calls,
}

/// The clock chip. Starts `Stopped`, like a chip that lost power.
#[derive(Debug, Clone)]
pub struct SimRtc {
    state: Arc<Mutex<RtcState>>,
}

impl Default for SimRtc {
    fn default() -> Self {
        SimRtc {
            state: Arc::new(Mutex::new(RtcState {
                reading: RtcReading::Stopped,
                fail: false,
                writes: Vec::new(),
                calls: Calls::default(),
            })),
        }
    }
}

impl SimRtc {
    pub fn new(reading: RtcReading) -> SimRtc {
        let rtc = SimRtc::default();
        lock(&rtc.state).reading = reading;
        rtc
    }

    pub fn attach(self, log: &PortLog) -> SimRtc {
        lock(&self.state).calls = Calls(Some(log.clone()));
        self
    }

    pub fn set_reading(&self, reading: RtcReading) {
        lock(&self.state).reading = reading;
    }

    /// While set, reads and writes fail with `RtcError::Bus`.
    pub fn set_failing(&self, fail: bool) {
        lock(&self.state).fail = fail;
    }

    pub fn reading(&self) -> RtcReading {
        lock(&self.state).reading
    }

    /// Every time written to the chip.
    pub fn writes(&self) -> Vec<UnixSecs> {
        lock(&self.state).writes.clone()
    }
}

impl Rtc for SimRtc {
    fn read(&mut self) -> Result<RtcReading, RtcError> {
        let state = lock(&self.state);
        state.calls.note(PortCall::RtcRead);
        if state.fail {
            Err(RtcError::Bus)
        } else {
            Ok(state.reading)
        }
    }

    fn write_utc(&mut self, t: UnixSecs) -> Result<(), RtcError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::RtcWrite(t));
        if state.fail {
            return Err(RtcError::Bus);
        }
        state.writes.push(t);
        state.reading = RtcReading::Valid(t);
        Ok(())
    }
}

#[derive(Debug)]
struct BatteryState {
    mv: Option<u16>,
    fail: bool,
    samples_taken: usize,
    calls: Calls,
}

/// The battery divider: every sample reads the same pin voltage until it is changed.
#[derive(Debug, Clone)]
pub struct SimBattery {
    state: Arc<Mutex<BatteryState>>,
}

impl SimBattery {
    /// `pin_mv` is the raw reading at the ADC pin (the estimator applies the divider).
    pub fn new(pin_mv: u16) -> SimBattery {
        SimBattery {
            state: Arc::new(Mutex::new(BatteryState {
                mv: Some(pin_mv),
                fail: false,
                samples_taken: 0,
                calls: Calls::default(),
            })),
        }
    }

    pub fn attach(self, log: &PortLog) -> SimBattery {
        lock(&self.state).calls = Calls(Some(log.clone()));
        self
    }

    pub fn set_pin_mv(&self, pin_mv: u16) {
        lock(&self.state).mv = Some(pin_mv);
    }

    /// While set, sampling fails with `SensorError::Failed`.
    pub fn set_failing(&self, fail: bool) {
        lock(&self.state).fail = fail;
    }

    /// Makes the converter unavailable (`SensorError::Unavailable`) until `set_pin_mv`.
    pub fn make_unavailable(&self) {
        lock(&self.state).mv = None;
    }

    pub fn samples_taken(&self) -> usize {
        lock(&self.state).samples_taken
    }
}

impl BatterySensor for SimBattery {
    fn sample_mv(&mut self, samples: usize) -> Result<Vec<u16>, SensorError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::BatterySample(samples));
        if state.fail {
            return Err(SensorError::Failed);
        }
        let mv = state.mv.ok_or(SensorError::Unavailable)?;
        state.samples_taken += samples;
        Ok(vec![mv; samples])
    }
}

/// Stored secret bytes: equal by value, printed as `<hidden>`.
#[derive(Clone, PartialEq, Eq)]
struct Hidden(Vec<u8>);

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<hidden>")
    }
}

#[derive(Debug, Default)]
struct SettingsState {
    volume: Option<u8>,
    sync_failure: Option<u64>,
    /// The `wifi` entry as the device stores it.
    wifi: Option<Vec<u8>>,
    /// The `tz` entry.
    tz: Option<String>,
    /// The device entries as the device stores them (`hold`, `slp`, `inv`, `rail`, `sha`, `shb`,
    /// `tut`, `rfr`).
    ui: StoredUiValues,
    /// `txon`, `txkey` and `txprob`.
    txon: Option<bool>,
    /// `orgon`: absent reads as on.
    orgon: Option<bool>,
    txkey: Option<Secret<String>>,
    txprob: Option<Problem>,
    /// `rst`: the pending reset, `ResetScope::code`.
    rst: Option<u8>,
    /// `zre`: the re-read the page may undo.
    zre: Option<u32>,
    /// `setup.done`.
    setup_done: bool,
    /// `key.owner`: the owner's own signing key.
    owner_key: Option<OwnerKey>,
    /// `outon`, `outurl` and `outsw`, and `outtok` apart.
    outlet: StoredOutlet,
    outtok: Option<Secret<String>>,
    /// `prtx`, `prin` and `prout`.
    prices: StoredPrices,
    /// `vocab`: one word per line; absent = empty.
    vocab: Option<String>,
    /// `pwh` and `apitok` as the device stores them (the blobs `auth::stored` reads).
    pwh: Option<Hidden>,
    apitok: Option<Hidden>,
    fail: bool,
    volume_writes: usize,
    settings_writes: usize,
    calls: Calls,
}

/// NVS: like the real one it does not write a value equal to the stored one. The network is kept
/// as the device's blob and the zone as its name, so a damaged entry reads as not set up.
#[derive(Debug, Clone, Default)]
pub struct SimSettings {
    state: Arc<Mutex<SettingsState>>,
}

impl SimSettings {
    pub fn new() -> SimSettings {
        SimSettings::default()
    }

    pub fn attach(self, log: &PortLog) -> SimSettings {
        lock(&self.state).calls = Calls(Some(log.clone()));
        self
    }

    pub fn with_volume(self, index: u8) -> SimSettings {
        lock(&self.state).volume = Some(index);
        self
    }

    pub fn with_sync_failure(self, uptime_s: u64) -> SimSettings {
        lock(&self.state).sync_failure = Some(uptime_s);
        self
    }

    pub fn with_networks(self, networks: &Networks) -> SimSettings {
        lock(&self.state).wifi = Some(blob::encode(networks).expose().clone());
        self
    }

    /// The device settings `ui` as stored: what differs from the defaults (so a reboot of the
    /// world reads back the settings it booted with, the tutorial flag among them).
    pub fn with_ui(self, ui: &UiSettings) -> SimSettings {
        {
            let mut state = lock(&self.state);
            for change in UiSettings::DEFAULT.changes_to(ui) {
                match change.stored_ui() {
                    Some(StoredUi::Hold(v)) => state.ui.hold = Some(v),
                    Some(StoredUi::Sleep(v)) => state.ui.sleep = Some(v),
                    Some(StoredUi::Invert(v)) => state.ui.invert = Some(v),
                    Some(StoredUi::Rail(v)) => state.ui.rail = Some(v),
                    Some(StoredUi::ShortcutA(v)) => state.ui.shortcut_a = Some(v),
                    Some(StoredUi::ShortcutB(v)) => state.ui.shortcut_b = Some(v),
                    Some(StoredUi::Tutorial(v)) => state.ui.tutorial = Some(v),
                    Some(StoredUi::Refresh(v)) => state.ui.refresh = Some(v),
                    Some(StoredUi::Advanced(v)) => state.ui.advanced = Some(v),
                    Some(StoredUi::EventLen(v)) => state.ui.event_len = Some(v),
                    Some(StoredUi::Morning(v)) => state.ui.morning = Some(v),
                    Some(StoredUi::Reminders(v)) => state.ui.reminders = Some(v),
                    Some(StoredUi::BatterySaver(v)) => state.ui.battery_saver = Some(v),
                    Some(StoredUi::Draw(v)) => state.ui.draw = Some(v),
                    None => {}
                }
            }
        }
        self
    }

    pub fn with_transcribe(self, on: bool) -> SimSettings {
        lock(&self.state).txon = Some(on);
        self
    }

    /// The stored `ORGANISE` value; a device that never stored one reads it as on.
    pub fn with_organise(self, on: bool) -> SimSettings {
        lock(&self.state).orgon = Some(on);
        self
    }

    /// The outlet entries as stored, from the settings a test wants to boot with.
    pub fn with_outlet(self, form: &OutletForm) -> SimSettings {
        lock(&self.state).outlet = StoredOutlet::of(form);
        self
    }

    /// The price entries as stored, for a test that boots with them (any word, damage included).
    pub fn with_stored_prices(self, stored: StoredPrices) -> SimSettings {
        lock(&self.state).prices = stored;
        self
    }

    /// The `vocab` entry as stored, for a test that boots with a list (any text, damage included).
    pub fn with_vocab_text(self, text: &str) -> SimSettings {
        lock(&self.state).vocab = Some(text.to_string());
        self
    }

    pub fn with_outlet_token(self, token: &str) -> SimSettings {
        lock(&self.state).outtok = Some(Secret::new(token.to_string()));
        self
    }

    /// A password hash as the `pwh` entry, for a test that boots with a password set.
    pub fn with_password_hash(self, hash: &PasswordHash) -> SimSettings {
        lock(&self.state).pwh = Some(Hidden(hash.encode().to_vec()));
        self
    }

    /// The tokens as the `apitok` entry.
    pub fn with_api_tokens(self, tokens: &Tokens) -> SimSettings {
        lock(&self.state).apitok = stored::tokens_blob(tokens).map(Hidden);
        self
    }

    /// Any bytes as `pwh` or `apitok`, for damage tests.
    pub fn with_auth_blobs(self, pwh: Option<&[u8]>, apitok: Option<&[u8]>) -> SimSettings {
        let mut state = lock(&self.state);
        state.pwh = pwh.map(|b| Hidden(b.to_vec()));
        state.apitok = apitok.map(|b| Hidden(b.to_vec()));
        drop(state);
        self
    }

    pub fn with_api_key(self, key: &str) -> SimSettings {
        lock(&self.state).txkey = Some(Secret::new(key.to_string()));
        self
    }

    pub fn with_tx_problem(self, problem: Problem) -> SimSettings {
        lock(&self.state).txprob = Some(problem);
        self
    }

    /// Any bytes as the `wifi` entry, for damage tests.
    pub fn with_wifi_blob(self, bytes: &[u8]) -> SimSettings {
        lock(&self.state).wifi = Some(bytes.to_vec());
        self
    }

    /// Any text as the `tz` entry (a name an older table knew, for example).
    pub fn with_zone_text(self, name: &str) -> SimSettings {
        lock(&self.state).tz = Some(name.to_string());
        self
    }

    /// The erase that ends a reset: every entry goes, the request with them.
    /// The failure switch and the call log are the test's, not the flash's, and stay.
    pub fn erase_all(&self) {
        let mut state = lock(&self.state);
        let (fail, calls) = (state.fail, std::mem::take(&mut state.calls));
        *state = SettingsState::default();
        state.fail = fail;
        state.calls = calls;
    }

    /// The stored owner's key (`key.owner`).
    pub fn owner_key(&self) -> Option<OwnerKey> {
        lock(&self.state).owner_key.clone()
    }

    /// Whether any entry is stored (a new device holds none).
    pub fn is_blank(&self) -> bool {
        let state = lock(&self.state);
        state.volume.is_none()
            && state.sync_failure.is_none()
            && state.wifi.is_none()
            && state.tz.is_none()
            && state.ui == StoredUiValues::default()
            && state.txon.is_none()
            && state.orgon.is_none()
            && state.txkey.is_none()
            && state.txprob.is_none()
            && state.rst.is_none()
            && state.zre.is_none()
            && !state.setup_done
            && state.owner_key.is_none()
            && state.outlet == StoredOutlet::default()
            && state.outtok.is_none()
            && state.prices == StoredPrices::default()
            && state.vocab.is_none()
            && state.pwh.is_none()
            && state.apitok.is_none()
    }

    /// While set, every call fails with `SettingsError::Storage`.
    pub fn set_failing(&self, fail: bool) {
        lock(&self.state).fail = fail;
    }

    /// Volume writes that reached the (fake) flash.
    pub fn volume_writes(&self) -> usize {
        lock(&self.state).volume_writes
    }

    pub fn stored_volume(&self) -> Option<u8> {
        lock(&self.state).volume
    }

    pub fn stored_sync_failure(&self) -> Option<u64> {
        lock(&self.state).sync_failure
    }

    pub fn stored_wifi_blob(&self) -> Option<Vec<u8>> {
        lock(&self.state).wifi.clone()
    }

    /// The device entries as stored.
    pub fn stored_ui(&self) -> StoredUiValues {
        lock(&self.state).ui
    }

    /// Stores raw entries, as an older firmware or a damaged flash could have left them.
    pub fn store_ui_raw(&self, values: StoredUiValues) {
        lock(&self.state).ui = values;
    }

    pub fn stored_zone_text(&self) -> Option<String> {
        lock(&self.state).tz.clone()
    }

    /// The `outon`, `outurl` and `outsw` entries as stored.
    pub fn stored_outlet(&self) -> StoredOutlet {
        lock(&self.state).outlet.clone()
    }

    /// The `prtx`, `prin` and `prout` entries as stored.
    pub fn stored_vocab_text(&self) -> Option<String> {
        lock(&self.state).vocab.clone()
    }

    pub fn stored_prices(&self) -> StoredPrices {
        lock(&self.state).prices
    }

    pub fn stored_outlet_token(&self) -> Option<String> {
        lock(&self.state)
            .outtok
            .as_ref()
            .map(|k| k.expose().clone())
    }

    /// The stored `pwh` bytes (the hash, never the password).
    pub fn stored_pwh(&self) -> Option<Vec<u8>> {
        lock(&self.state).pwh.as_ref().map(|h| h.0.clone())
    }

    /// The stored `apitok` bytes.
    pub fn stored_apitok(&self) -> Option<Vec<u8>> {
        lock(&self.state).apitok.as_ref().map(|h| h.0.clone())
    }

    pub fn stored_api_key(&self) -> Option<String> {
        lock(&self.state).txkey.as_ref().map(|k| k.expose().clone())
    }

    /// Network and zone writes that reached the (fake) flash.
    pub fn settings_writes(&self) -> usize {
        lock(&self.state).settings_writes
    }

    /// Every stored entry and the write counters as one text: equal texts mean nothing was
    /// written in between (the calls are not part of it; a refused write leaves no trace).
    pub fn snapshot(&self) -> String {
        let state = lock(&self.state);
        format!(
            "volume {:?} sync_failure {:?} wifi {:?} tz {:?} ui {:?} tx {:?} {} {:?} org {:?} rst {:?} zre {:?} done {} owner {:?} out {:?} {} prices {:?} auth {} {} writes {} {}",
            state.volume,
            state.sync_failure,
            state.wifi,
            state.tz,
            state.ui,
            state.txon,
            state.txkey.is_some(),
            state.txprob,
            state.orgon,
            state.rst,
            state.zre,
            state.setup_done,
            state.owner_key,
            state.outlet,
            state.outtok.is_some(),
            state.prices,
            state.pwh.is_some(),
            state.apitok.is_some(),
            state.volume_writes,
            state.settings_writes,
        )
    }
}

impl SettingsState {
    fn check(&self) -> Result<(), SettingsError> {
        if self.fail {
            Err(SettingsError::Storage)
        } else {
            Ok(())
        }
    }
}

impl Settings for SimSettings {
    fn volume(&mut self) -> Result<Option<u8>, SettingsError> {
        let state = lock(&self.state);
        if state.fail {
            return Err(SettingsError::Storage);
        }
        Ok(state.volume)
    }

    fn set_volume(&mut self, level_index: u8) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetVolume(level_index));
        if state.fail {
            return Err(SettingsError::Storage);
        }
        if state.volume != Some(level_index) {
            state.volume = Some(level_index);
            state.volume_writes += 1;
        }
        Ok(())
    }

    fn last_sync_failure(&mut self) -> Result<Option<u64>, SettingsError> {
        let state = lock(&self.state);
        if state.fail {
            return Err(SettingsError::Storage);
        }
        Ok(state.sync_failure)
    }

    fn set_last_sync_failure(&mut self, uptime_s: u64) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetSyncFailure(uptime_s));
        if state.fail {
            return Err(SettingsError::Storage);
        }
        state.sync_failure = Some(uptime_s);
        Ok(())
    }

    fn networks(&mut self) -> Result<Networks, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state
            .wifi
            .as_deref()
            .and_then(|b| blob::decode(b).ok())
            .unwrap_or_default())
    }

    fn set_networks(&mut self, networks: &Networks) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetNetworks(networks.clone()));
        state.check()?;
        if networks.is_empty() {
            if state.wifi.take().is_some() {
                state.settings_writes += 1;
            }
            return Ok(());
        }
        let bytes = blob::encode(networks).expose().clone();
        if state.wifi.as_ref() != Some(&bytes) {
            state.wifi = Some(bytes);
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn zone(&mut self) -> Result<Option<ZoneName>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.tz.as_deref().and_then(|t| ZoneName::parse(t).ok()))
    }

    fn ui_settings(&mut self) -> Result<UiSettings, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(UiSettings::from_stored(state.ui))
    }

    fn set_ui_settings(&mut self, change: &SettingsChange) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetUi(change.clone()));
        state.check()?;
        let stored = change.stored_ui().ok_or(SettingsError::Refused)?;
        let changed = match stored {
            StoredUi::Hold(v) => state.ui.hold.replace(v) != Some(v),
            StoredUi::Sleep(v) => state.ui.sleep.replace(v) != Some(v),
            StoredUi::Invert(v) => state.ui.invert.replace(v) != Some(v),
            StoredUi::Rail(v) => state.ui.rail.replace(v) != Some(v),
            StoredUi::ShortcutA(v) => state.ui.shortcut_a.replace(v) != Some(v),
            StoredUi::ShortcutB(v) => state.ui.shortcut_b.replace(v) != Some(v),
            StoredUi::Tutorial(v) => state.ui.tutorial.replace(v) != Some(v),
            StoredUi::Refresh(v) => state.ui.refresh.replace(v) != Some(v),
            StoredUi::Advanced(v) => state.ui.advanced.replace(v) != Some(v),
            StoredUi::EventLen(v) => state.ui.event_len.replace(v) != Some(v),
            StoredUi::Morning(v) => state.ui.morning.replace(v) != Some(v),
            StoredUi::Reminders(v) => state.ui.reminders.replace(v) != Some(v),
            StoredUi::BatterySaver(v) => state.ui.battery_saver.replace(v) != Some(v),
            StoredUi::Draw(v) => state.ui.draw.replace(v) != Some(v),
        };
        if changed {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn transcribe(&mut self) -> Result<bool, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.txon == Some(true))
    }

    fn set_transcribe(&mut self, on: bool) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetTranscribe(on));
        state.check()?;
        if state.txon.replace(on) != Some(on) {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn organise(&mut self) -> Result<bool, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.orgon != Some(false))
    }

    fn set_organise(&mut self, on: bool) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetOrganise(on));
        state.check()?;
        if state.orgon.replace(on).unwrap_or(true) != on {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn outlet(&mut self) -> Result<OutletSettings, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.outlet.read(state.outtok.is_some()))
    }

    fn set_outlet(&mut self, form: &OutletForm) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetOutlet);
        state.check()?;
        let stored = StoredOutlet::of(form);
        if state.outlet != stored {
            state.outlet = stored;
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn outlet_token(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.outtok.clone())
    }

    fn set_outlet_token(&mut self, token: Secret<String>) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetOutletToken);
        state.check()?;
        validate_token(token.expose()).map_err(|_| SettingsError::Refused)?;
        if state.outtok.as_ref() != Some(&token) {
            state.outtok = Some(token);
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn remove_outlet_token(&mut self) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::RemoveOutletToken);
        state.check()?;
        if state.outtok.take().is_some() {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn prices(&mut self) -> Result<Prices, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.prices.read())
    }

    fn set_prices(&mut self, prices: &Prices) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetPrices);
        state.check()?;
        let stored = StoredPrices::of(prices);
        if state.prices != stored {
            state.prices = stored;
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn vocab(&mut self) -> Result<Vocabulary, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state
            .vocab
            .as_deref()
            .map(Vocabulary::from_stored)
            .unwrap_or_default())
    }

    fn set_vocab(&mut self, vocab: &Vocabulary) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetVocab);
        state.check()?;
        let text = Some(vocab.stored()).filter(|text| !text.is_empty());
        if state.vocab != text {
            state.vocab = text;
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn password(&mut self) -> Result<Option<PasswordHash>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        stored::password_read(state.pwh.as_ref().map(|h| h.0.as_slice()))
            .map_err(|_| SettingsError::Corrupt)
    }

    fn set_password(&mut self, hash: &PasswordHash) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetPassword);
        state.check()?;
        let bytes = Hidden(hash.encode().to_vec());
        if state.pwh.as_ref() != Some(&bytes) {
            state.pwh = Some(bytes);
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn remove_password(&mut self) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::RemovePassword);
        state.check()?;
        if state.pwh.take().is_some() {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn api_tokens(&mut self) -> Result<Tokens, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(stored::tokens_from(
            state
                .apitok
                .as_ref()
                .map(|h| h.0.as_slice())
                .filter(|bytes| stored::apitok_len_ok(bytes.len())),
        ))
    }

    fn set_api_tokens(&mut self, tokens: &Tokens) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetApiTokens);
        state.check()?;
        let bytes = stored::tokens_blob(tokens).map(Hidden);
        if state.apitok != bytes {
            state.apitok = bytes;
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn reset_request(&mut self) -> Result<Option<u8>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.rst)
    }

    fn set_reset_request(&mut self, scope: ResetScope) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.check()?;
        if !scope.restarts() {
            return Err(SettingsError::Refused);
        }
        state.rst = Some(scope.code());
        state.settings_writes += 1;
        Ok(())
    }

    fn zone_reread(&mut self) -> Result<Option<u32>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.zre)
    }

    fn set_zone_reread(&mut self, id: Option<u32>) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.check()?;
        if state.zre != id {
            state.zre = id;
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn setup_done(&mut self) -> Result<bool, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.setup_done)
    }

    fn set_setup_done(&mut self) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.check()?;
        if !state.setup_done {
            state.setup_done = true;
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn set_owner_key(&mut self, key: &OwnerKey) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.check()?;
        if state.owner_key.as_ref() != Some(key) {
            state.owner_key = Some(key.clone());
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn remove_owner_key(&mut self) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.check()?;
        if state.owner_key.take().is_some() {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn api_key(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.txkey.clone())
    }

    fn set_api_key(&mut self, key: Secret<String>) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetApiKey);
        state.check()?;
        if state.txkey.as_ref() != Some(&key) {
            state.txkey = Some(key);
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn remove_api_key(&mut self) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::RemoveApiKey);
        state.check()?;
        if state.txkey.take().is_some() {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn tx_problem(&mut self) -> Result<Option<Problem>, SettingsError> {
        let state = lock(&self.state);
        state.check()?;
        Ok(state.txprob)
    }

    fn set_tx_problem(&mut self, problem: Option<Problem>) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetTxProblem(problem));
        state.check()?;
        if std::mem::replace(&mut state.txprob, problem) != problem {
            state.settings_writes += 1;
        }
        Ok(())
    }

    fn set_zone(&mut self, zone: ZoneName) -> Result<(), SettingsError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::SetZone(zone));
        state.check()?;
        if state.tz.as_deref() != Some(zone.as_str()) {
            state.tz = Some(zone.as_str().to_string());
            state.settings_writes += 1;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct PanelState {
    shown: Vec<(Frame, RefreshMode)>,
    fail_next: usize,
    failed: usize,
    calls: Calls,
    /// The picture the drive model leaves on the panel (what the masks of the fast scans did).
    image: Frame,
    fast: Fast,
    held: bool,
    drive: DriveCounts,
}

/// What the fast flow did, summed over the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DriveCounts {
    /// Fast sessions opened (rail and analog supply on).
    pub sessions: u32,
    /// Sessions ended by [`Panel::settle`] or by a `Full` or `Partial` update.
    pub ended: u32,
    /// Scans with at least one pixel driven.
    pub scans: u32,
    /// Closing scans (empty masks).
    pub closing: u32,
    /// Pixel drives over all scans.
    pub pixels: u64,
}

/// The e-paper panel. Like the real driver it refuses a first partial refresh (the previous image
/// is unknown), and a failed `present` shows nothing.
#[derive(Debug, Clone)]
pub struct SimPanel {
    state: Arc<Mutex<PanelState>>,
}

impl Default for SimPanel {
    fn default() -> Self {
        SimPanel {
            state: Arc::new(Mutex::new(PanelState {
                shown: Vec::new(),
                fail_next: 0,
                failed: 0,
                calls: Calls::default(),
                image: Frame::white(),
                fast: Fast::new(),
                held: false,
                drive: DriveCounts::default(),
            })),
        }
    }
}

impl SimPanel {
    pub fn new() -> SimPanel {
        SimPanel::default()
    }

    pub fn attach(self, log: &PortLog) -> SimPanel {
        lock(&self.state).calls = Calls(Some(log.clone()));
        self
    }

    /// The next `n` presents fail with `PanelError::Timeout`.
    pub fn fail_next(&self, n: usize) {
        lock(&self.state).fail_next = n;
    }

    /// Frames shown so far with the mode used.
    pub fn shown(&self) -> Vec<(Frame, RefreshMode)> {
        lock(&self.state).shown.clone()
    }

    pub fn modes(&self) -> Vec<RefreshMode> {
        lock(&self.state).shown.iter().map(|(_, m)| *m).collect()
    }

    pub fn presents(&self) -> usize {
        lock(&self.state).shown.len()
    }

    /// Presents that returned an error.
    pub fn failures(&self) -> usize {
        lock(&self.state).failed
    }

    pub fn last_frame(&self) -> Option<Frame> {
        lock(&self.state).shown.last().map(|(f, _)| f.clone())
    }

    /// What the fast flow did so far.
    pub fn drive(&self) -> DriveCounts {
        lock(&self.state).drive
    }

    /// The picture the model panel shows: after a `Fast` update it is what the masks drew, which
    /// must equal the frame (the check that the scans reach the target).
    pub fn image(&self) -> Frame {
        lock(&self.state).image.clone()
    }
}

impl PanelState {
    fn end_session(&mut self) {
        if std::mem::take(&mut self.held) {
            self.drive.ended += 1;
        }
    }

    /// One fast update: a session is opened when none is held, the drive is seeded with the
    /// picture shown, every scan applies its masks to the model.
    fn fast(&mut self, frame: &Frame, scans: u8) {
        if !self.held {
            self.held = true;
            self.drive.sessions += 1;
            self.fast.seed(self.image.as_bytes());
        }
        let image = &mut self.image;
        let drove = self
            .fast
            .show::<()>(frame.as_bytes(), scans, |black, white| {
                apply_masks(image.as_bytes_mut(), black, white);
                Ok(())
            });
        if let Ok(drove) = drove {
            self.drive.scans += drove.scans;
            self.drive.pixels += drove.pixels;
            self.drive.closing += u32::from(drove.closed);
        }
    }
}

/// A black mask bit sets a pixel black, a white mask bit sets it white; neither leaves it.
fn apply_masks(image: &mut [u8], black: &[u8], white: &[u8]) {
    for ((pixel, b), w) in image.iter_mut().zip(black).zip(white) {
        *pixel = (*pixel & !b) | w;
    }
}

impl Panel for SimPanel {
    fn present(
        &mut self,
        frame: &Frame,
        mode: RefreshMode,
        _window: Option<RowRange>,
    ) -> Result<(), PanelError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::Present(mode));
        if state.fail_next > 0 {
            state.fail_next -= 1;
            state.failed += 1;
            return Err(PanelError::Timeout);
        }
        if state.shown.is_empty() && mode != RefreshMode::Full {
            state.failed += 1;
            return Err(PanelError::Bus);
        }
        match mode {
            RefreshMode::Fast { scans } => state.fast(frame, scans),
            RefreshMode::Full | RefreshMode::Partial => {
                state.end_session();
                state.image = frame.clone();
            }
        }
        state.shown.push((frame.clone(), mode));
        Ok(())
    }

    fn settle(&mut self) -> Result<(), PanelError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::Settle);
        state.end_session();
        Ok(())
    }

    fn is_held(&self) -> bool {
        lock(&self.state).held
    }
}

#[derive(Debug)]
struct PowerState {
    reason: WakeReason,
    a_held: bool,
    sleeps: usize,
    refused: usize,
    calls: Calls,
}

/// Latch and deep sleep. A sleep is refused while button A is held; otherwise it
/// returns `Resumed`, the stand-in sleep of the fakes.
#[derive(Debug, Clone)]
pub struct SimPower {
    state: Arc<Mutex<PowerState>>,
}

impl SimPower {
    pub fn new(reason: WakeReason) -> SimPower {
        SimPower {
            state: Arc::new(Mutex::new(PowerState {
                reason,
                a_held: false,
                sleeps: 0,
                refused: 0,
                calls: Calls::default(),
            })),
        }
    }

    pub fn attach(self, log: &PortLog) -> SimPower {
        lock(&self.state).calls = Calls(Some(log.clone()));
        self
    }

    pub fn set_a_held(&self, held: bool) {
        lock(&self.state).a_held = held;
    }

    /// Sleeps entered (not refused).
    pub fn sleeps(&self) -> usize {
        lock(&self.state).sleeps
    }

    pub fn refusals(&self) -> usize {
        lock(&self.state).refused
    }
}

impl Power for SimPower {
    fn wake_reason(&self) -> WakeReason {
        lock(&self.state).reason
    }

    fn button_a_held(&self) -> bool {
        lock(&self.state).a_held
    }

    fn enter_deep_sleep(&mut self) -> SleepOutcome {
        let mut state = lock(&self.state);
        let outcome = if state.a_held {
            state.refused += 1;
            SleepOutcome::Refused
        } else {
            state.sleeps += 1;
            SleepOutcome::Resumed
        };
        state.calls.note(PortCall::DeepSleep(outcome));
        outcome
    }
}

#[derive(Debug)]
struct SyncState {
    result: Result<UnixSecs, TimeSyncError>,
    runs: Vec<Millis>,
    calls: Calls,
}

/// Wi-Fi + NTP, answering with a fixed result.
#[derive(Debug, Clone)]
pub struct SimTimeSync {
    state: Arc<Mutex<SyncState>>,
}

impl SimTimeSync {
    pub fn new(result: Result<UnixSecs, TimeSyncError>) -> SimTimeSync {
        SimTimeSync {
            state: Arc::new(Mutex::new(SyncState {
                result,
                runs: Vec::new(),
                calls: Calls::default(),
            })),
        }
    }

    pub fn attach(self, log: &PortLog) -> SimTimeSync {
        lock(&self.state).calls = Calls(Some(log.clone()));
        self
    }

    pub fn set_result(&self, result: Result<UnixSecs, TimeSyncError>) {
        lock(&self.state).result = result;
    }

    /// The deadline of every `run`.
    pub fn runs(&self) -> Vec<Millis> {
        lock(&self.state).runs.clone()
    }
}

impl TimeSync for SimTimeSync {
    fn run(&mut self, deadline: Millis) -> Result<UnixSecs, TimeSyncError> {
        let mut state = lock(&self.state);
        state.calls.note(PortCall::TimeSyncRun(deadline));
        state.runs.push(deadline);
        state.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{ms, SimClock};

    fn t(secs: i64) -> UnixSecs {
        UnixSecs::new(secs)
    }

    #[test]
    fn rtc_write_makes_the_reading_valid_and_failures_are_buses() {
        let mut rtc = SimRtc::default();
        let handle = rtc.clone();
        assert_eq!(rtc.read(), Ok(RtcReading::Stopped));
        assert_eq!(rtc.write_utc(t(1_760_000_000)), Ok(()));
        assert_eq!(handle.reading(), RtcReading::Valid(t(1_760_000_000)));
        assert_eq!(handle.writes(), [t(1_760_000_000)]);
        handle.set_failing(true);
        assert_eq!(rtc.read(), Err(RtcError::Bus));
        assert_eq!(rtc.write_utc(t(1)), Err(RtcError::Bus));
        assert_eq!(handle.writes().len(), 1);
    }

    #[test]
    fn ui_settings_are_stored_as_numbers_and_an_unchanged_value_is_not_written() {
        let mut settings = SimSettings::new();
        let handle = settings.clone();
        assert_eq!(settings.ui_settings(), Ok(UiSettings::DEFAULT));
        let hold = SettingsChange::Hold(Millis::new(800));
        assert_eq!(settings.apply(hold.clone()), Ok(()));
        assert_eq!(settings.apply(hold), Ok(()));
        assert_eq!(
            settings.apply(SettingsChange::Sleep(Millis::from_secs(60))),
            Ok(())
        );
        assert_eq!(settings.apply(SettingsChange::Invert(true)), Ok(()));
        assert_eq!(settings.apply(SettingsChange::Refresh(50)), Ok(()));
        assert_eq!(
            handle.stored_ui(),
            StoredUiValues {
                hold: Some(800),
                sleep: Some(60),
                invert: Some(1),
                refresh: Some(50),
                ..StoredUiValues::default()
            }
        );
        assert_eq!(
            handle.settings_writes(),
            4,
            "the second hold write was equal"
        );
        let ui = settings.ui_settings().expect("settings");
        assert_eq!(
            (ui.hold, ui.sleep, ui.invert, ui.refresh),
            (Millis::new(800), Millis::from_secs(60), true, 50)
        );
    }

    #[test]
    fn a_stored_ui_value_outside_its_list_reads_as_the_default_and_a_bad_write_is_refused() {
        let mut settings = SimSettings::new();
        settings.store_ui_raw(StoredUiValues {
            hold: Some(777),
            sleep: Some(25),
            invert: Some(9),
            rail: Some(5),
            shortcut_a: Some(9),
            shortcut_b: Some(200),
            tutorial: Some(3),
            refresh: Some(16),
            advanced: Some(2),
            event_len: Some(3),
            morning: Some(4),
            reminders: None,
            battery_saver: Some(2),
            draw: Some(3),
        });
        assert_eq!(settings.ui_settings(), Ok(UiSettings::DEFAULT));
        assert_eq!(
            settings.set_ui_settings(&SettingsChange::Hold(Millis::new(777))),
            Err(SettingsError::Refused)
        );
        assert_eq!(settings.stored_ui().hold, Some(777), "nothing was written");
        assert_eq!(
            settings.set_ui_settings(&SettingsChange::SetZone(
                ZoneName::parse("UTC").expect("zone")
            )),
            Err(SettingsError::Refused)
        );
    }

    #[test]
    fn ui_writes_are_logged_and_a_failing_store_fails_them() {
        let log = PortLog::new(&SimClock::new());
        let mut settings = SimSettings::new().attach(&log);
        let change = SettingsChange::Invert(true);
        assert_eq!(settings.apply(change.clone()), Ok(()));
        assert_eq!(log.items().last(), Some(&PortCall::SetUi(change.clone())));
        settings.set_failing(true);
        assert_eq!(settings.ui_settings(), Err(SettingsError::Storage));
        assert_eq!(settings.apply(change), Err(SettingsError::Storage));
    }

    #[test]
    fn battery_reports_the_pin_voltage_and_its_failures() {
        let mut battery = SimBattery::new(1_900);
        let handle = battery.clone();
        assert_eq!(battery.sample_mv(3), Ok(vec![1_900; 3]));
        handle.set_pin_mv(1_700);
        assert_eq!(battery.sample_mv(1), Ok(vec![1_700]));
        assert_eq!(handle.samples_taken(), 4);
        handle.set_failing(true);
        assert_eq!(battery.sample_mv(1), Err(SensorError::Failed));
        handle.set_failing(false);
        handle.make_unavailable();
        assert_eq!(battery.sample_mv(1), Err(SensorError::Unavailable));
    }

    #[test]
    fn settings_skip_a_write_of_the_stored_value() {
        let mut settings = SimSettings::new().with_volume(3);
        let handle = settings.clone();
        assert_eq!(settings.volume(), Ok(Some(3)));
        assert_eq!(settings.set_volume(3), Ok(()));
        assert_eq!(handle.volume_writes(), 0);
        assert_eq!(settings.set_volume(4), Ok(()));
        assert_eq!(
            (handle.volume_writes(), handle.stored_volume()),
            (1, Some(4))
        );
        assert_eq!(settings.last_sync_failure(), Ok(None));
        assert_eq!(settings.set_last_sync_failure(90), Ok(()));
        assert_eq!(handle.stored_sync_failure(), Some(90));
        handle.set_failing(true);
        assert_eq!(settings.volume(), Err(SettingsError::Storage));
        assert_eq!(settings.set_volume(0), Err(SettingsError::Storage));
    }

    fn homes(pass: &str) -> Networks {
        crate::net::saved(&[("Home", pass), ("Work", "")]).expect("valid networks")
    }

    #[test]
    fn settings_keep_the_networks_as_the_device_blob_and_the_zone_by_name() {
        let mut settings = SimSettings::new();
        let handle = settings.clone();
        assert_eq!(
            (settings.networks(), settings.zone()),
            (Ok(Networks::new()), Ok(None))
        );
        assert_eq!(settings.set_networks(&homes("12345678")), Ok(()));
        assert_eq!(settings.set_networks(&homes("12345678")), Ok(()));
        assert_eq!(handle.settings_writes(), 1, "the same value is not written");
        assert_eq!(settings.networks(), Ok(homes("12345678")));
        assert_eq!(handle.stored_wifi_blob().map(|b| b[0]), Some(blob::VERSION));
        let berlin = ZoneName::parse("Europe/Berlin").ok();
        assert_eq!(settings.set_zone(berlin.unwrap()), Ok(()));
        assert_eq!(settings.zone(), Ok(berlin));
        assert_eq!(handle.stored_zone_text().as_deref(), Some("Europe/Berlin"));
        assert_eq!(settings.set_networks(&Networks::new()), Ok(()));
        assert_eq!(settings.set_networks(&Networks::new()), Ok(()));
        assert_eq!(
            handle.settings_writes(),
            3,
            "an empty list erases the entry once"
        );
        assert_eq!(handle.stored_wifi_blob(), None);
        assert_eq!(settings.networks(), Ok(Networks::new()));
        handle.set_failing(true);
        assert_eq!(settings.networks(), Err(SettingsError::Storage));
        assert_eq!(
            settings.set_networks(&homes("")),
            Err(SettingsError::Storage)
        );
    }

    #[test]
    fn a_damaged_network_or_an_unknown_zone_reads_as_not_saved() {
        let mut settings = SimSettings::new()
            .with_wifi_blob(&[2, 1, 4, b'H', b'o', b'm'])
            .with_zone_text("Mars/Olympus");
        assert_eq!(
            (settings.networks(), settings.zone()),
            (Ok(Networks::new()), Ok(None))
        );
    }

    #[test]
    fn panel_needs_a_full_refresh_first_and_can_fail() {
        let mut panel = SimPanel::new();
        let handle = panel.clone();
        let frame = Frame::default();
        assert_eq!(
            panel.present(&frame, RefreshMode::Partial, None),
            Err(PanelError::Bus)
        );
        assert_eq!(panel.present(&frame, RefreshMode::Full, None), Ok(()));
        handle.fail_next(1);
        assert_eq!(
            panel.present(&frame, RefreshMode::Partial, None),
            Err(PanelError::Timeout)
        );
        assert_eq!(panel.present(&frame, RefreshMode::Partial, None), Ok(()));
        assert_eq!(handle.modes(), [RefreshMode::Full, RefreshMode::Partial]);
        assert_eq!((handle.presents(), handle.failures()), (2, 2));
        assert!(handle.last_frame().is_some());
    }

    fn striped(period: usize) -> Frame {
        use nota_core::frame::Color;
        let mut frame = Frame::default();
        for y in 0..200 {
            for x in 0..200 {
                if (x / period + y / period) % 2 == 0 {
                    frame.set(x, y, Color::Black);
                }
            }
        }
        frame
    }

    /// A fast update is `scans` scans of masks plus a closing scan, ends on the
    /// target picture, and leaves the session open until it is settled or a full refresh comes.
    #[test]
    fn a_fast_update_drives_scans_plus_a_closing_scan_and_holds_the_session() {
        let mut panel = SimPanel::new();
        let handle = panel.clone();
        assert_eq!(
            panel.present(&striped(8), RefreshMode::Fast { scans: 5 }, None),
            Err(PanelError::Bus),
            "the first picture is a full refresh"
        );
        assert_eq!(
            panel.present(&Frame::default(), RefreshMode::Full, None),
            Ok(())
        );
        assert!(!panel.is_held());
        let target = striped(8);
        assert_eq!(
            panel.present(&target, RefreshMode::Fast { scans: 5 }, None),
            Ok(())
        );
        let counts = handle.drive();
        assert_eq!((counts.sessions, counts.scans, counts.closing), (1, 5, 1));
        let black = (0..200)
            .flat_map(|y| (0..200).map(move |x| (x, y)))
            .filter(|&(x, y)| target.get(x, y) == nota_core::frame::Color::Black)
            .count() as u64;
        assert_eq!(counts.pixels, black * 5, "each changed pixel five times");
        assert!(handle.image() == target, "the masks drew the target");
        assert!(panel.is_held());

        // a second update in the same session: no second session, only the changed pixels
        assert_eq!(
            panel.present(&striped(16), RefreshMode::Fast { scans: 8 }, None),
            Ok(())
        );
        let again = handle.drive();
        assert_eq!((again.sessions, again.scans, again.closing), (1, 5 + 8, 2));
        assert!(handle.image() == striped(16));

        // a frame equal to the shown one drives nothing
        assert_eq!(
            panel.present(&striped(16), RefreshMode::Fast { scans: 8 }, None),
            Ok(())
        );
        assert_eq!(handle.drive().scans, 13);
    }

    #[test]
    fn settle_and_a_full_or_partial_refresh_end_the_held_session() {
        let mut panel = SimPanel::new();
        let handle = panel.clone();
        let _ = panel.present(&Frame::default(), RefreshMode::Full, None);
        let _ = panel.present(&striped(8), RefreshMode::Fast { scans: 5 }, None);
        assert!(panel.is_held());
        assert_eq!(panel.settle(), Ok(()));
        assert!(!panel.is_held());
        assert_eq!(panel.settle(), Ok(()), "nothing to end");
        assert_eq!(handle.drive().ended, 1);

        let _ = panel.present(&striped(16), RefreshMode::Fast { scans: 5 }, None);
        assert_eq!(
            handle.drive().sessions,
            2,
            "a settled session is opened again"
        );
        let _ = panel.present(&striped(4), RefreshMode::Full, None);
        assert!(!panel.is_held(), "a full refresh ends it first");
        let _ = panel.present(&striped(8), RefreshMode::Fast { scans: 5 }, None);
        let _ = panel.present(&striped(4), RefreshMode::Partial, None);
        assert!(!panel.is_held(), "so does a partial one");
        assert_eq!(handle.drive().ended, 3);
        assert!(handle.image() == striped(4));
    }

    #[test]
    fn power_refuses_to_sleep_while_the_button_is_held() {
        let mut power = SimPower::new(WakeReason::ButtonA);
        let handle = power.clone();
        assert_eq!(power.wake_reason(), WakeReason::ButtonA);
        handle.set_a_held(true);
        assert!(power.button_a_held());
        assert_eq!(power.enter_deep_sleep(), SleepOutcome::Refused);
        handle.set_a_held(false);
        assert_eq!(power.enter_deep_sleep(), SleepOutcome::Resumed);
        assert_eq!((handle.sleeps(), handle.refusals()), (1, 1));
    }

    #[test]
    fn time_sync_returns_its_result_and_remembers_the_deadlines() {
        let mut sync = SimTimeSync::new(Ok(t(1_760_000_000)));
        let handle = sync.clone();
        assert_eq!(sync.run(ms(20_000)), Ok(t(1_760_000_000)));
        handle.set_result(Err(TimeSyncError::Timeout));
        assert_eq!(sync.run(ms(50_000)), Err(TimeSyncError::Timeout));
        assert_eq!(handle.runs(), [ms(20_000), ms(50_000)]);
    }

    #[test]
    fn attached_fakes_record_their_calls_in_order_with_virtual_time() {
        let clock = SimClock::new();
        let log = PortLog::new(&clock);
        let mut rtc = SimRtc::default().attach(&log);
        let mut panel = SimPanel::new().attach(&log);
        let mut power = SimPower::new(WakeReason::PowerOn).attach(&log);
        let _ = rtc.read();
        clock.advance_to(ms(30));
        let _ = panel.present(&Frame::default(), RefreshMode::Full, None);
        clock.advance_to(ms(2_000));
        let _ = power.enter_deep_sleep();
        let seen: Vec<_> = log
            .entries_snapshot()
            .into_iter()
            .map(|e| (e.at.get(), e.item))
            .collect();
        assert_eq!(
            seen,
            [
                (0, PortCall::RtcRead),
                (30, PortCall::Present(RefreshMode::Full)),
                (2_000, PortCall::DeepSleep(SleepOutcome::Resumed)),
            ]
        );
    }

    #[test]
    fn organise_reads_as_on_until_stored_and_an_unchanged_value_is_no_write() {
        let mut settings = SimSettings::new();
        assert_eq!(settings.organise(), Ok(true), "absent is on");
        assert_eq!(settings.apply(SettingsChange::Organise(true)), Ok(()));
        assert_eq!(settings.settings_writes(), 0, "on is what absent means");
        assert_eq!(settings.apply(SettingsChange::Organise(false)), Ok(()));
        assert_eq!(settings.apply(SettingsChange::Organise(false)), Ok(()));
        assert_eq!(settings.settings_writes(), 1);
        assert_eq!(settings.organise(), Ok(false));
        settings.set_failing(true);
        assert_eq!(settings.organise(), Err(SettingsError::Storage));
        assert_eq!(
            settings.apply(SettingsChange::Organise(true)),
            Err(SettingsError::Storage)
        );
    }

    #[test]
    fn the_zone_reread_id_is_stored_removed_and_never_written_twice() {
        let mut settings = SimSettings::new();
        assert_eq!(settings.zone_reread(), Ok(None));
        assert_eq!(settings.apply(SettingsChange::ZoneReread(None)), Ok(()));
        assert_eq!(settings.settings_writes(), 0, "absent is none");
        assert_eq!(settings.apply(SettingsChange::ZoneReread(Some(7))), Ok(()));
        assert_eq!(settings.apply(SettingsChange::ZoneReread(Some(7))), Ok(()));
        assert_eq!(settings.settings_writes(), 1);
        assert_eq!(settings.zone_reread(), Ok(Some(7)));
        assert_eq!(settings.apply(SettingsChange::ZoneReread(None)), Ok(()));
        assert_eq!(settings.zone_reread(), Ok(None));
        assert_eq!(settings.settings_writes(), 2);
        settings.set_failing(true);
        assert_eq!(settings.zone_reread(), Err(SettingsError::Storage));
    }

    #[test]
    fn the_owners_key_is_stored_once_removed_and_goes_with_the_reset_erase() {
        let key = OwnerKey::parse(include_str!("../../core/tests/fixtures/sig/key1.pub.pem"))
            .expect("a key");
        let mut settings = SimSettings::new();
        assert_eq!(settings.owner_key(), None);
        assert_eq!(settings.apply(SettingsChange::RemoveOwnerKey), Ok(()));
        assert_eq!(
            settings.settings_writes(),
            0,
            "an absent key is not removed"
        );
        assert_eq!(
            settings.apply(SettingsChange::SetOwnerKey(key.clone())),
            Ok(())
        );
        assert_eq!(
            settings.apply(SettingsChange::SetOwnerKey(key.clone())),
            Ok(())
        );
        assert_eq!(settings.settings_writes(), 1, "an equal key is not written");
        assert_eq!(settings.owner_key(), Some(key.clone()));
        assert!(!settings.is_blank());
        settings.set_failing(true);
        assert_eq!(
            settings.apply(SettingsChange::RemoveOwnerKey),
            Err(SettingsError::Storage)
        );
        settings.set_failing(false);
        assert_eq!(settings.apply(SettingsChange::RemoveOwnerKey), Ok(()));
        assert_eq!(settings.owner_key(), None);
        settings
            .apply(SettingsChange::SetOwnerKey(key))
            .expect("stored");
        settings.erase_all();
        assert_eq!(settings.owner_key(), None);
    }

    #[test]
    fn the_setup_done_mark_is_stored_once_and_goes_with_the_reset_erase() {
        let mut settings = SimSettings::new();
        assert_eq!(settings.setup_done(), Ok(false));
        assert!(settings.is_blank());
        assert_eq!(settings.apply(SettingsChange::SetupDone), Ok(()));
        assert_eq!(settings.apply(SettingsChange::SetupDone), Ok(()));
        assert_eq!(
            settings.settings_writes(),
            1,
            "an equal value is not written"
        );
        assert_eq!(settings.setup_done(), Ok(true));
        assert!(!settings.is_blank());
        settings.set_failing(true);
        assert_eq!(settings.setup_done(), Err(SettingsError::Storage));
        assert_eq!(
            settings.apply(SettingsChange::SetupDone),
            Err(SettingsError::Storage)
        );
        settings.set_failing(false);
        settings.erase_all();
        assert_eq!(settings.setup_done(), Ok(false));
    }

    #[test]
    fn the_transcription_entries_are_not_written_when_unchanged_and_the_key_is_not_logged() {
        use nota_core::settings::validate_key;
        let clock = SimClock::new();
        let log = PortLog::new(&clock);
        let mut settings = SimSettings::new().attach(&log);
        assert_eq!(settings.transcribe(), Ok(false));
        assert_eq!(settings.api_key(), Ok(None));
        let key = || SettingsChange::SetApiKey(validate_key("sk-test-key").expect("valid"));
        assert_eq!(settings.apply(SettingsChange::Transcribe(true)), Ok(()));
        assert_eq!(settings.apply(SettingsChange::Transcribe(true)), Ok(()));
        assert_eq!(settings.apply(key()), Ok(()));
        assert_eq!(settings.apply(key()), Ok(()));
        assert_eq!(settings.settings_writes(), 2, "the repeats reach no flash");
        assert_eq!(settings.stored_api_key().as_deref(), Some("sk-test-key"));
        let problem = Some(Problem::NoCredit);
        assert_eq!(settings.apply(SettingsChange::TxProblem(problem)), Ok(()));
        assert_eq!(settings.settings_writes(), 3);
        assert_eq!(settings.apply(key()), Ok(()));
        assert_eq!(settings.tx_problem(), Ok(None), "a saved key clears it");
        assert_eq!(settings.settings_writes(), 4);
        assert_eq!(settings.apply(SettingsChange::RemoveApiKey), Ok(()));
        assert_eq!(settings.apply(SettingsChange::RemoveApiKey), Ok(()));
        assert_eq!(settings.stored_api_key(), None);
        assert_eq!(settings.settings_writes(), 5);
        let calls = format!("{:?} {}", log.entries_snapshot(), settings.snapshot());
        assert!(!calls.contains("sk-test"), "{calls}");
        settings.set_failing(true);
        assert_eq!(settings.transcribe(), Err(SettingsError::Storage));
        assert_eq!(
            settings.apply(SettingsChange::Transcribe(false)),
            Err(SettingsError::Storage)
        );
    }
}
