// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The traits through which the firmware executor talks to the hardware.
//!
//! `nota-platform` implements them on ESP-IDF; fakes implement them on the host. Nothing here
//! knows about a bus, a pin or a driver. Storage and audio ports live in `nota-storage` and
//! `nota-audio`.

use std::fmt;

use crate::auth::{PasswordHash, Tokens};
use crate::boot::ResetScope;
use crate::connect::{ConnSettings, Kind, Slot};
use crate::frame::{Frame, RowRange};
use crate::outlet::settings::{OutletForm, OutletSettings};
use crate::settings::{KeyState, Networks, Secret, SettingsChange, UiSettings, ZoneName};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::Problem;
use crate::update::keys::OwnerKey;
use crate::usage::Prices;
use crate::vocab::Vocabulary;

macro_rules! error_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self {
                    $($name::$variant => $text),+
                })
            }
        }

        impl std::error::Error for $name {}
    };
}

/// Monotonic time since boot. The only way core code learns the time: the executor reads it and
/// passes it into events.
pub trait Clock {
    fn now(&self) -> Millis;
}

/// What the clock chip holds. The chip keeps UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtcReading {
    /// Oscillator running, valid calendar date, year within `P_RTC_YEAR`.
    Valid(UnixSecs),
    /// The chip reports that its oscillator stopped (power was lost): the value means nothing.
    Stopped,
    /// Running, but the fields are not a plausible date (invalid BCD, impossible date, year outside
    /// `P_RTC_YEAR`).
    Implausible,
}

error_enum! {
    /// Why the clock chip could not be read or written.
    RtcError {
        /// The bus transfer failed (the chip answers badly on back-to-back reads).
        Bus => "clock chip bus error",
        /// The value read back after a write differs from what was written.
        Verify => "clock chip read-back differs",
    }
}

/// The PCF85063.
pub trait Rtc {
    /// A reading the chip itself judged `Stopped`/`Implausible` is `Ok`; only a failed transfer is
    /// an error. The caller treats an error like `Stopped`.
    fn read(&mut self) -> Result<RtcReading, RtcError>;

    fn write_utc(&mut self, t: UnixSecs) -> Result<(), RtcError>;
}

error_enum! {
    /// Why a sensor gave no samples.
    SensorError {
        /// The converter is not available (not initialised, eFuse calibration missing and no fallback).
        Unavailable => "sensor unavailable",
        /// A conversion failed.
        Failed => "sensor conversion failed",
    }
}

/// The battery voltage divider on the ADC.
pub trait BatterySensor {
    /// `samples` raw readings of the cell side of the divider, in millivolts at the ADC pin
    /// (the estimator takes the median and applies the divider).
    fn sample_mv(&mut self, samples: usize) -> Result<Vec<u16>, SensorError>;
}

error_enum! {
    /// Why a setting could not be read or written.
    SettingsError {
        /// The flash store failed.
        Storage => "settings storage error",
        /// The stored entry has an unexpected type or size.
        Corrupt => "settings entry corrupt",
        /// The store does not keep this value (no password in unencrypted flash).
        Refused => "settings storage refuses this value",
    }
}

/// The few persistent settings in NVS. Values are returned
/// as stored: the caller validates them (`VolumeLevel::new`) and falls back to the default. The
/// networks and the zone are validated by the store: a damaged or unknown entry reads as `None`
/// (not set up, UTC).
pub trait Settings {
    /// `None` if never stored.
    fn volume(&mut self) -> Result<Option<u8>, SettingsError>;

    /// Index into `P_VOLUME_STEPS`. Writing flash stalls other flash users for up to 61 ms.
    fn set_volume(&mut self, level_index: u8) -> Result<(), SettingsError>;

    /// System-uptime seconds of the last failed time sync, `None` if there was none.
    fn last_sync_failure(&mut self) -> Result<Option<u64>, SettingsError>;

    fn set_last_sync_failure(&mut self, uptime_s: u64) -> Result<(), SettingsError>;

    /// The saved home networks; empty when none is saved (the device is not set up).
    fn networks(&mut self) -> Result<Networks, SettingsError>;

    /// Replaces the saved list; an empty list removes it. One flash write (from the
    /// `app` thread, never the audio threads).
    fn set_networks(&mut self, networks: &Networks) -> Result<(), SettingsError>;

    /// The saved time zone; `None` means UTC.
    fn zone(&mut self) -> Result<Option<ZoneName>, SettingsError>;

    fn set_zone(&mut self, zone: ZoneName) -> Result<(), SettingsError>;

    /// The device settings; a value never stored, or outside its step list, reads
    /// as the default ([`UiSettings::from_stored`]).
    fn ui_settings(&mut self) -> Result<UiSettings, SettingsError>;

    /// Writes a device setting ([`SettingsChange::is_ui`]); an unchanged value is not written.
    /// Any other change is `Refused` (the volume goes through [`Settings::set_volume`], the
    /// page's changes through [`Settings::apply`]).
    fn set_ui_settings(&mut self, change: &SettingsChange) -> Result<(), SettingsError>;

    /// `TRANSCRIBE`; off when never stored. The transcription methods (down to
    /// `set_tx_problem`) are provided, so an adapter that does not store them yet reads as off,
    /// no key, no problem, and refuses writes.
    fn transcribe(&mut self) -> Result<bool, SettingsError> {
        Ok(false)
    }

    fn set_transcribe(&mut self, _on: bool) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The API key, `None` when not set. Only the transcription session reads it.
    fn api_key(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        Ok(None)
    }

    /// Stores the key, replacing a stored one. The caller validated it ([`crate::settings::validate_key`]).
    fn set_api_key(&mut self, _key: Secret<String>) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Erases the key; a missing key is not an error.
    fn remove_api_key(&mut self) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The pending service problem, `None` when there is none.
    fn tx_problem(&mut self) -> Result<Option<Problem>, SettingsError> {
        Ok(None)
    }

    fn set_tx_problem(&mut self, _problem: Option<Problem>) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// `ORGANISE`; **on** when never stored. Provided like the transcription
    /// methods: an adapter that does not store it yet reads as on and refuses writes.
    fn organise(&mut self) -> Result<bool, SettingsError> {
        Ok(true)
    }

    fn set_organise(&mut self, _on: bool) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The outlet's settings (`outon`, `outurl`, `outtok`, `outsw`): a key never
    /// stored reads as the default, so an older device reads unchanged. Provided:
    /// an adapter that does not store them reads the defaults and refuses writes.
    fn outlet(&mut self) -> Result<OutletSettings, SettingsError> {
        Ok(OutletSettings::DEFAULT)
    }

    fn set_outlet(&mut self, _form: &OutletForm) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The outlet token, `None` when not set. Only the outlet's requests read it.
    fn outlet_token(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        Ok(None)
    }

    /// Stores the token, replacing a stored one. The caller checked it (`outlet::settings::validate_token`).
    fn set_outlet_token(&mut self, _token: Secret<String>) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Erases the token; a missing token is not an error.
    fn remove_outlet_token(&mut self) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The page password's hash (`pwh`): `None` when no password is set. A
    /// damaged key is `Err(Corrupt)`, never `None` (`auth::stored::password_read`): web mode then
    /// keeps the page closed. Only web mode's start reads it. Provided: an adapter that
    /// does not store it reads as no password and refuses writes.
    fn password(&mut self) -> Result<Option<PasswordHash>, SettingsError> {
        Ok(None)
    }

    /// Stores the hash, replacing a stored one. The caller made it from a password under the rule.
    fn set_password(&mut self, _hash: &PasswordHash) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Erases `pwh` only; a missing key is not an error. A page password's removal is
    /// `apply(SettingsChange::RemovePassword)`, which also erases the tokens.
    fn remove_password(&mut self) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The API tokens (`apitok`); none when absent or damaged.
    fn api_tokens(&mut self) -> Result<Tokens, SettingsError> {
        Ok(Tokens::new())
    }

    /// Stores the tokens, their *used* times included; an empty set removes the key. An equal
    /// stored value is not written.
    fn set_api_tokens(&mut self, _tokens: &Tokens) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The prices the costs are computed with (`prtx`, `prin`, `prout`): a key
    /// never stored reads as the reference price (`usage::StoredPrices`). Provided: an adapter
    /// that does not store them reads the reference and refuses writes.
    fn prices(&mut self) -> Result<Prices, SettingsError> {
        Ok(Prices::REFERENCE)
    }

    /// Stores the prices; a price equal to the reference removes its key.
    fn set_prices(&mut self, _prices: &Prices) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The vocabulary list (`vocab`): empty when the key is absent; a line that
    /// breaks the rules reads as less ([`Vocabulary::from_stored`]), a failed read is an error and
    /// the boot runs with an empty list. Provided: an adapter that does not store it reads as
    /// empty and refuses writes.
    fn vocab(&mut self) -> Result<Vocabulary, SettingsError> {
        Ok(Vocabulary::new())
    }

    /// Stores the list; an empty list removes the key, an equal one is not written.
    fn set_vocab(&mut self, _vocab: &Vocabulary) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The pending reset (`rst`): the stored code, `None` when there is none.
    /// Provided: an adapter that cannot reset reads as none and refuses the write.
    fn reset_request(&mut self) -> Result<Option<u8>, SettingsError> {
        Ok(None)
    }

    /// Asks for a reset at the next start; one flash write, made by the executor right before
    /// the restart.
    fn set_reset_request(&mut self, _scope: ResetScope) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// The `zone.reread` the page may still undo (`zre`): its id, `None` when
    /// there is none. Provided: an adapter that does not store it reads as none and refuses writes.
    fn zone_reread(&mut self) -> Result<Option<u32>, SettingsError> {
        Ok(None)
    }

    /// Stores the id of the re-read the page may undo; `None` removes it.
    fn set_zone_reread(&mut self, _id: Option<u32>) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// `setup.done`: whether the first setup was done; a key never
    /// stored reads as `false`, so an older device reads unchanged. Provided: an adapter
    /// that does not store it reads as not done and refuses the write.
    fn setup_done(&mut self) -> Result<bool, SettingsError> {
        Ok(false)
    }

    /// Marks the first setup done; one write, an equal stored value is not written again.
    fn set_setup_done(&mut self) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Stores the owner's key (`key.owner`); a store that keeps no such key refuses.
    fn set_owner_key(&mut self, _key: &OwnerKey) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Removes the owner's key; removing an absent one is no error.
    fn remove_owner_key(&mut self) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Stores a connection row's settings, or for `None` removes the row with its own secret; a store that
    /// keeps no connections refuses.
    fn set_connection(
        &mut self,
        _slot: Slot,
        _settings: Option<&ConnSettings>,
    ) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Stores a CalDAV row's app password and then its settings; a store that keeps no connections refuses.
    fn set_caldav(
        &mut self,
        _slot: Slot,
        _settings: &ConnSettings,
        _password: &Secret<String>,
    ) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Stores a connection made by a sign-in: the refresh token, then the owning row's settings, then the Tasks row's when one sign-in
    /// serves both. A cut leaves a secret with no row, never a row with no secret.
    fn set_signed_in(
        &mut self,
        slot: Slot,
        settings: &ConnSettings,
        refresh: &Secret<String>,
        tasks: Option<&ConnSettings>,
    ) -> Result<(), SettingsError> {
        self.set_caldav(slot, settings, refresh)?;
        match tasks {
            Some(tasks) => self.set_connection(Slot::Task, Some(tasks)),
            None => Ok(()),
        }
    }

    /// Replaces a row's secret (a renewed refresh token); a store that keeps no connections refuses.
    fn set_connection_secret(
        &mut self,
        _slot: Slot,
        _secret: &Secret<String>,
    ) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// Stores a provider's client app: see `SettingsChange::ClientApp`; a store that keeps no connections
    /// refuses.
    fn set_client_app(
        &mut self,
        _kind: Kind,
        _id: &str,
        _tenant: &str,
        _secret: Option<&Secret<String>>,
    ) -> Result<(), SettingsError> {
        Err(SettingsError::Refused)
    }

    /// What the key row shows, derived from the key and the problem.
    fn key_state(&mut self) -> Result<KeyState, SettingsError> {
        let key_set = self.api_key()?.is_some();
        Ok(KeyState::of(key_set, self.tx_problem()?))
    }

    /// Writes a change from the page (`Effect::PersistSettings`). A network is saved into the
    /// saved list ([`Networks::save`]): an empty password for a saved name keeps the saved
    /// password, a new name when the list is full is refused.
    fn apply(&mut self, change: SettingsChange) -> Result<(), SettingsError> {
        match change {
            SettingsChange::SaveNetwork(input) => {
                let mut networks = self.networks()?;
                networks.save(input).map_err(|_| SettingsError::Refused)?;
                self.set_networks(&networks)
            }
            SettingsChange::RemoveNetwork(ssid) => {
                let mut networks = self.networks()?;
                if networks.remove(&ssid) {
                    self.set_networks(&networks)
                } else {
                    Ok(())
                }
            }
            SettingsChange::SetZone(zone) => self.set_zone(zone),
            SettingsChange::Volume(level) => self.set_volume(level.index()),
            SettingsChange::Transcribe(on) => self.set_transcribe(on),
            SettingsChange::SetApiKey(key) => {
                self.set_api_key(key)?;
                self.set_tx_problem(None)
            }
            SettingsChange::RemoveApiKey => self.remove_api_key(),
            SettingsChange::TxProblem(problem) => self.set_tx_problem(problem),
            SettingsChange::Organise(on) => self.set_organise(on),
            SettingsChange::ZoneReread(id) => self.set_zone_reread(id),
            SettingsChange::Outlet(form) => self.set_outlet(&form),
            SettingsChange::SetOutletToken(token) => self.set_outlet_token(token),
            SettingsChange::RemoveOutletToken => self.remove_outlet_token(),
            SettingsChange::SetPassword(hash) => self.set_password(&hash),
            // The tokens first: a cut between the two leaves a password without tokens, never
            // tokens without a password.
            SettingsChange::RemovePassword => {
                self.set_api_tokens(&Tokens::new())?;
                self.remove_password()
            }
            SettingsChange::ApiTokens(tokens) => self.set_api_tokens(&tokens),
            SettingsChange::Prices(prices) => self.set_prices(&prices),
            SettingsChange::Vocab(vocab) => self.set_vocab(&vocab),
            SettingsChange::SetupDone => self.set_setup_done(),
            SettingsChange::SetOwnerKey(key) => self.set_owner_key(&key),
            SettingsChange::RemoveOwnerKey => self.remove_owner_key(),
            SettingsChange::Connection { slot, settings } => {
                self.set_connection(slot, settings.as_deref())
            }
            SettingsChange::ConnectCalDav {
                slot,
                settings,
                password,
            } => self.set_caldav(slot, &settings, &password),
            SettingsChange::ConnectOAuth {
                slot,
                settings,
                refresh,
                tasks,
            } => self.set_signed_in(slot, &settings, &refresh, tasks.as_deref()),
            SettingsChange::ConnSecret { slot, secret } => {
                self.set_connection_secret(slot, &secret)
            }
            SettingsChange::ClientApp {
                kind,
                id,
                tenant,
                secret,
            } => self.set_client_app(kind, &id, &tenant, secret.as_ref()),
            ui if ui.is_ui() => self.set_ui_settings(&ui),
            _ => Err(SettingsError::Refused),
        }
    }
}

/// Why the processor started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeReason {
    /// A start somebody caused and nothing failed: power-up, reset key or USB reset
    /// (`wake::classify_wake`).
    PowerOn,
    /// Woken from deep sleep by button A, the only wake source in release builds.
    ButtonA,
    /// Woken by the debug standby timer (never in release builds).
    Timer,
    /// Woken by the clock's alarm for a reminder, button A not involved.
    Alarm,
    /// A panic, watchdog, brown-out or software restart, or a wake from a source we never armed.
    Reset,
}

/// What `Power::enter_deep_sleep` reports when it returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepOutcome {
    /// The wake button was down at the final check; nothing was changed and the device is awake.
    Refused,
    /// A stand-in sleep (debug `dev-stay-awake` build, fakes) ended. Real deep sleep never returns.
    Resumed,
}

/// Battery latch, wake source and deep sleep.
pub trait Power {
    fn wake_reason(&self) -> WakeReason;

    /// Whether button A (the wake button) is down right now.
    fn button_a_held(&self) -> bool;

    /// Parks pins, arms the wake source and sleeps. On real hardware it returns only if it refused.
    fn enter_deep_sleep(&mut self) -> SleepOutcome;
}

/// How the panel updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshMode {
    /// Full waveform: about 1.5 s, clears ghosting.
    Full,
    /// Differential update: about 0.6 s.
    Partial,
    /// A partial update of the fast draw modes: every changed pixel is
    /// driven `scans` times, an unchanged one never; the panel's analog supply may stay on after
    /// it. About 0.28 s for 8 scans, 0.18 s for 5.
    Fast { scans: u8 },
}

error_enum! {
    /// Why a refresh failed.
    PanelError {
        /// The controller did not finish within its time limit.
        Timeout => "display did not finish refreshing",
        /// A bus transfer to the controller failed.
        Bus => "display bus error",
    }
}

/// The SSD1681 e-paper panel.
pub trait Panel {
    /// Blocks until the image is shown. The panel rail is off again when it returns, also on error.
    /// The first call after a boot must be `Full` (the previous image is unknown). A `Fast` update
    /// leaves the panel's session open (rail and analog supply on) for [`Panel::settle`] to end;
    /// a `Full` or `Partial` ends it first.
    ///
    /// `window` names the rows that differ from the frame shown before (`Frame::changed_rows`):
    /// a `Partial` then uploads only those rows of the new image.
    /// `None`, or any window with a `Full`, uploads the whole frame. The frame is in the
    /// renderer's orientation; the driver turns it for the board.
    fn present(
        &mut self,
        frame: &Frame,
        mode: RefreshMode,
        window: Option<RowRange>,
    ) -> Result<(), PanelError>;

    /// Ends a session a `Fast` update left open: the analog supply off, the rail off (`P_DRAW_HOLD`). Does nothing when none is open.
    fn settle(&mut self) -> Result<(), PanelError> {
        Ok(())
    }

    /// Whether a `Fast` update left the session open (the rail is on).
    fn is_held(&self) -> bool {
        false
    }
}

error_enum! {
    /// Why the time sync failed; all of them leave the clock not set.
    TimeSyncError {
        /// The build configuration has no Wi-Fi credentials.
        NoCredentials => "no Wi-Fi credentials configured",
        /// Connecting to the network or getting an address failed.
        Wifi => "Wi-Fi connection failed",
        /// No time server answered.
        Ntp => "no time server answered",
        /// `P_TIMESYNC_TIMEOUT` ran out.
        Timeout => "time sync timed out",
        /// The time was obtained but writing it to the clock chip failed (set by the caller).
        Rtc => "clock chip not set",
    }
}

/// Wi-Fi + NTP, run once per boot with the clock not set.
pub trait TimeSync {
    /// Brings Wi-Fi up, asks the time servers, brings Wi-Fi **fully** down in every outcome (also
    /// on error and timeout). `deadline` is the monotonic time by which it must be finished.
    /// Returns the UTC time it obtained; writing it to the clock chip is the caller's job.
    fn run(&mut self, deadline: Millis) -> Result<UnixSecs, TimeSyncError>;
}
