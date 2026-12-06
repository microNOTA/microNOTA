// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent settings in NVS.
//!
//! Namespace [`NAMESPACE`],
//! a few small entries, opened on first use. Flash writes stall every other
//! thread that runs from flash for 10 to 61 ms: callers write on pause/stop or about 1 s
//! after the last volume step, never from the `audio` thread, and an unchanged value is not
//! written at all.
//!
//! NVS answers a read of the wrong type with "not found", so an entry of the
//! wrong type reads as never stored and the next write replaces it; `SettingsError::Corrupt` is
//! therefore never returned here.
//!
//! **The partition is encrypted** (`CONFIG_NVS_ENCRYPTION`, HMAC scheme): the first
//! `nvs_flash_init()` of a board whose eFuse key block is empty burns a random HMAC key
//! (irreversible), and every later start derives the XTS keys from it. A start without the key
//! therefore finds only plain pages from before the encryption: [`erase_plain_nvs_once`] erases
//! them first, so `vol` and `tsync_fail` return to their defaults once.

mod card;
mod conn;
mod crash;
mod lock;

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use esp_idf_svc::sys::{
    esp, esp_efuse_block_t_EFUSE_BLK_KEY0, esp_efuse_get_key_purpose,
    esp_efuse_purpose_t_ESP_EFUSE_KEY_PURPOSE_HMAC_UP, nvs_flash_erase, EspError,
    CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID,
};
use nota_core::auth::password::PWH_LEN;
use nota_core::auth::token::APITOK_MAX_LEN;
use nota_core::auth::{stored, PasswordHash, Tokens};
use nota_core::boot::ResetScope;
use nota_core::connect::{ConnSettings, Kind as ConnKind, Secret as ConnSecret, Slot};
use nota_core::outlet::settings::{
    validate_token, OutletForm, OutletSettings, OutletUrl, StoredOutlet,
};
use nota_core::params::{K_OUT_TOKEN_MAX, K_OUT_URL_MAX, K_VOCAB_BYTES, P_TX_KEY_MAX};
use nota_core::ports::{Settings, SettingsError};
use nota_core::settings::{
    blob, validate_key, Networks, Secret, SettingsChange, StoredUi, StoredUiValues, UiSettings,
    Wipe, ZoneName,
};
use nota_core::transcribe::answer::Problem;
use nota_core::update::flow::store::{Key, Kind, Kv, KvError, Value};
use nota_core::update::image::{key_fields_digest, KEY_FIELDS_LEN};
use nota_core::update::keys::OwnerKey;
use nota_core::usage::{Prices, StoredPrices};
use nota_core::vocab::Vocabulary;

/// The namespace of the settings.
pub const NAMESPACE: &str = "nota";
/// `u8`: index into `P_VOLUME_STEPS`.
pub const KEY_VOLUME: &str = "vol";
/// `u32`: system-uptime seconds of the last failed time sync.
pub const KEY_SYNC_FAIL: &str = "tsync_fail";
/// Blob: the saved home networks, `nota_core::settings::blob` (version 2).
pub const KEY_WIFI: &str = "wifi";
/// String: IANA name of the saved time zone; absent = UTC.
pub const KEY_ZONE: &str = "tz";
/// `u16`: the `P_HOLD` setting in milliseconds.
pub const KEY_HOLD: &str = "hold";
/// `u8`: the `P_SLEEP_LIST` setting in seconds.
pub const KEY_SLEEP: &str = "slp";
/// `u8`: 1 = inverted theme, 0 = normal.
pub const KEY_INVERT: &str = "inv";
/// `u8`: the `REFRESH` setting, partial updates between full refreshes.
pub const KEY_REFRESH: &str = "rfr";
/// `u8`: the `RAIL` setting, `RailMode::code` (0 `AUTO`, 1 `SLIM`).
pub const KEY_RAIL: &str = "rail";
/// `u8`: the `A SHORT` Home shortcut, `Shortcut::code` (fixed codes 0 `MENU` … 7 `OFF`).
pub const KEY_SHORTCUT_A: &str = "sha";
/// `u8`: the `B SHORT` Home shortcut, `Shortcut::code`.
pub const KEY_SHORTCUT_B: &str = "shb";
/// `u8`: 1 once the tutorial was seen.
pub const KEY_TUTORIAL: &str = "tut";
/// `u8`: `ADVANCED`, 1 = on; absent = off, also after a reset.
pub const KEY_ADVANCED: &str = "adv";
/// `u8`: `EVENT LENGTH`, the index into `P_EVT_LEN_STEPS`; absent = 1 h.
pub const KEY_EVENT_LEN: &str = "evlen";
/// `u8`: `MORNING`, the index into `P_MORNING_STEPS`; absent = 09:00.
pub const KEY_MORNING: &str = "morn";
/// `u32`: `REMINDERS`, `0` = off, `n` = on since UNIX second `n`; absent = on since ever.
pub const KEY_REMINDERS: &str = "rem";
/// `u8`: `BAT SAVER`, `0` = off, `1` = on; absent = on.
pub const KEY_BATTERY_SAVER: &str = "bsav";
/// `u8`: `DRAW MODE`, 0 `NORMAL`, 1 `FAST`, 2 `SUPER FAST`; absent = `NORMAL`.
pub const KEY_DRAW: &str = "draw";
/// `u8`: `TRANSCRIBE`, 1 = on; absent = off.
pub const KEY_TX_ON: &str = "txon";
/// String: the API key as entered, at most `P_TX_KEY_MAX` characters; absent = not set. Never
/// logged, never read except by the transcription session and the pre-fill.
pub const KEY_TX_KEY: &str = "txkey";
/// `u8`: the pending service problem, [`Problem::code`]; absent or 0 = none.
pub const KEY_TX_PROBLEM: &str = "txprob";
/// `u8`: `ORGANISE`, 1 = on; **absent = on**.
pub const KEY_ORG_ON: &str = "orgon";
/// `u8`: `OUTLET`, 1 = on; absent = off.
pub const KEY_OUT_ON: &str = "outon";
/// String: the outlet URL, at most `K_OUT_URL_MAX` bytes, `https://` only; absent = none.
/// Its path is a secret of the user's: never logged.
pub const KEY_OUT_URL: &str = "outurl";
/// String: the outlet token, at most `K_OUT_TOKEN_MAX` characters; absent = none. Secret like
/// `txkey`: read into a zeroed buffer, never logged, never shown.
pub const KEY_OUT_TOKEN: &str = "outtok";
/// `u16`: bits 0 to 6 the seven event kinds (`EventKind::ALL` order), 7 include transcripts, 8 send
/// audio, 9 pull; absent = `0x2ff` (all kinds, transcripts and pull on, audio off).
pub const KEY_OUT_SWITCHES: &str = "outsw";
/// `u32`: the transcription price in micro-USD per audio minute; absent = the reference price.
/// Stored only when it differs from the reference.
pub const KEY_PRICE_TX: &str = "prtx";
/// `u32`: the language model's price in micro-USD per million input tokens; absent = the
/// reference price.
pub const KEY_PRICE_IN: &str = "prin";
/// `u32`: the language model's price in micro-USD per million output tokens; absent = the
/// reference price.
pub const KEY_PRICE_OUT: &str = "prout";
/// Blob of `PWH_LEN` (53) bytes: the page password's salted hash `{v, iter u32, salt 16, hash 32}`;
/// absent = no password. Secret like `txkey`: read into a zeroed
/// buffer wiped after, never logged, never shown.
pub const KEY_PWH: &str = "pwh";
/// Blob of at most `APITOK_MAX_LEN` (197) bytes: up to three API tokens `{name, SHA-256, made,
/// used}`; absent = no tokens. Secret like `pwh`. The *used* times
/// are written once at web mode's end.
pub const KEY_APITOK: &str = "apitok";
/// `u8`: the pending reset, `ResetScope::code` (1 device, 2 device and card); absent = none. Set
/// by the executor right before the restart, removed by the erase that ends the reset.
pub const KEY_RESET: &str = "rst";
/// `str`: the vocabulary list, one word per line, at most `K_VOCAB_BYTES`; absent = empty. Not a secret, but never logged.
pub const KEY_VOCAB: &str = "vocab";
/// `u32`: the id of the `zone.reread` the page may still undo; absent = none. Removed at the next zone change and after the undo.
pub const KEY_ZONE_REREAD: &str = "zre";
/// `u8`: 1 once the first setup is done (password and zone set);
/// absent = not done. Written once by the page, cleared only by the factory reset's erase.
pub const KEY_SETUP_DONE: &str = "setup.done";
/// Blob of `KEY_FIELDS_LEN` (776) bytes: the owner's public key as a signature block stores it (`n`, `e`, `R²`, `m'`), kept on an
/// open device. Read by [`PlatformSettings::owner_key_digest`]; written by `put_owner_key`.
pub const KEY_OWNER: &str = "key.owner";
// The `dbl` key of the retired double-press timing (before rev 1.13) is no longer read; a device
// that has it keeps the few bytes until the namespace is erased.
/// The longest IANA name of `tzdb` is well below this (at most 40 bytes).
const ZONE_BUF: usize = 48;

/// The eFuse key block of the HMAC key: `CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID` of `sdkconfig.defaults`.
fn key_block() -> u32 {
    esp_efuse_block_t_EFUSE_BLK_KEY0 + CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID
}

/// True once the HMAC key is burned into its block (purpose `HMAC_UP`).
pub fn hmac_key_burned() -> bool {
    // SAFETY: reads the purpose field of one eFuse key block; no pointers, no state.
    let purpose = unsafe { esp_efuse_get_key_purpose(key_block()) };
    purpose == esp_efuse_purpose_t_ESP_EFUSE_KEY_PURPOSE_HMAC_UP
}

/// Erases the NVS partition if the HMAC key is not burned yet: whatever it holds is plain text
/// from before the encryption and the encrypted initialization would misread it. Must run before
/// the partition is taken. Returns true if it erased.
pub fn erase_plain_nvs_once() -> Result<bool, EspError> {
    if hmac_key_burned() {
        return Ok(false);
    }
    log::warn!(
        "settings: no NVS key burned yet, erasing the plain NVS once (volume and sync failure back to defaults)"
    );
    // SAFETY: no NVS handle is open yet (the partition is taken after this call).
    esp!(unsafe { nvs_flash_erase() })?;
    Ok(true)
}

pub struct PlatformSettings {
    partition: Option<EspDefaultNvsPartition>,
    nvs: Option<EspNvs<NvsDefault>>,
    writes: u32,
    damage_logged: bool,
}

impl Default for PlatformSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformSettings {
    /// Nothing is opened until the first read or write; that call takes the default NVS
    /// partition (initializing it) and opens the namespace.
    pub fn new() -> PlatformSettings {
        PlatformSettings {
            partition: None,
            nvs: None,
            writes: 0,
            damage_logged: false,
        }
    }

    /// For code that already holds the partition (the default partition can be taken once; the
    /// holder is responsible for [`erase_plain_nvs_once`]).
    pub fn with_partition(partition: EspDefaultNvsPartition) -> PlatformSettings {
        PlatformSettings {
            partition: Some(partition),
            nvs: None,
            writes: 0,
            damage_logged: false,
        }
    }

    /// A second handle on the same partition for a thread of its own (the Improv reader's reads);
    /// `None` while this one has not been opened, since the default partition can be
    /// taken once.
    pub fn sibling(&self) -> Option<PlatformSettings> {
        self.partition.clone().map(PlatformSettings::with_partition)
    }

    pub fn is_open(&self) -> bool {
        self.nvs.is_some()
    }

    /// The key digest of the owner's key on an open device (`key.owner`: the 776 stored key fields, SHA-256 of them), `None` when
    /// the key is absent or its length is not exactly `KEY_FIELDS_LEN` (damage is no key). The key is public; the digest is
    /// not logged all the same.
    pub fn owner_key_digest(&mut self) -> Result<Option<[u8; 32]>, SettingsError> {
        let nvs = self.open()?;
        match nvs.blob_len(KEY_OWNER).map_err(storage)? {
            Some(KEY_FIELDS_LEN) => {}
            _ => return Ok(None),
        }
        let mut fields = [0u8; KEY_FIELDS_LEN];
        let found = nvs
            .get_blob(KEY_OWNER, &mut fields)
            .map_err(storage)?
            .is_some();
        Ok(found.then(|| key_fields_digest(&fields)))
    }

    /// Flash writes made through this value (a value equal to the stored one is not written).
    pub fn writes(&self) -> u32 {
        self.writes
    }

    fn open(&mut self) -> Result<&EspNvs<NvsDefault>, SettingsError> {
        if self.nvs.is_none() {
            let partition = match &self.partition {
                Some(p) => p.clone(),
                None => {
                    erase_plain_nvs_once().map_err(storage)?;
                    let p = EspDefaultNvsPartition::take().map_err(storage)?;
                    self.partition = Some(p.clone());
                    p
                }
            };
            self.nvs = Some(EspNvs::new(partition, NAMESPACE, true).map_err(storage)?);
        }
        self.nvs.as_ref().ok_or(SettingsError::Storage)
    }
}

/// Writes `value` unless the stored one is equal (a write stalls flash users); true if it
/// wrote.
fn put<T: PartialEq>(
    stored: Result<Option<T>, EspError>,
    value: T,
    write: impl FnOnce(T) -> Result<(), EspError>,
) -> Result<bool, SettingsError> {
    match stored {
        Ok(Some(stored)) if stored == value => Ok(false),
        Ok(_) => write(value).map(|()| true).map_err(storage),
        Err(e) => Err(storage(e)),
    }
}

fn storage(e: EspError) -> SettingsError {
    log::warn!("settings storage: {e}");
    SettingsError::Storage
}

impl Settings for PlatformSettings {
    fn volume(&mut self) -> Result<Option<u8>, SettingsError> {
        self.open()?.get_u8(KEY_VOLUME).map_err(storage)
    }

    fn set_volume(&mut self, level_index: u8) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        match nvs.get_u8(KEY_VOLUME) {
            Ok(Some(stored)) if stored == level_index => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(storage(e)),
        }
        nvs.set_u8(KEY_VOLUME, level_index).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn last_sync_failure(&mut self) -> Result<Option<u64>, SettingsError> {
        let stored = self.open()?.get_u32(KEY_SYNC_FAIL).map_err(storage)?;
        Ok(stored.map(u64::from))
    }

    fn set_last_sync_failure(&mut self, uptime_s: u64) -> Result<(), SettingsError> {
        let value = u32::try_from(uptime_s).unwrap_or(u32::MAX);
        let nvs = self.open()?;
        match nvs.get_u32(KEY_SYNC_FAIL) {
            Ok(Some(stored)) if stored == value => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(storage(e)),
        }
        nvs.set_u32(KEY_SYNC_FAIL, value).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn networks(&mut self) -> Result<Networks, SettingsError> {
        let stored = self.read_wifi()?;
        let Some(bytes) = stored else {
            return Ok(Networks::new());
        };
        match blob::decode(&bytes) {
            Ok(networks) => Ok(networks),
            Err(damage) => {
                if !self.damage_logged {
                    self.damage_logged = true;
                    log::warn!("settings: saved networks unreadable ({damage:?}), treated as none");
                }
                Ok(Networks::new())
            }
        }
    }

    fn set_networks(&mut self, networks: &Networks) -> Result<(), SettingsError> {
        let stored = self.read_wifi()?;
        let nvs = self.open()?;
        if networks.is_empty() {
            if stored.is_some() {
                nvs.remove(KEY_WIFI).map_err(storage)?;
                self.writes += 1;
            }
            return Ok(());
        }
        let bytes = blob::encode(networks);
        if stored.as_deref() == Some(bytes.expose().as_slice()) {
            return Ok(());
        }
        nvs.set_blob(KEY_WIFI, bytes.expose()).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn zone(&mut self) -> Result<Option<ZoneName>, SettingsError> {
        let mut buf = [0u8; ZONE_BUF];
        let stored = self.open()?.get_str(KEY_ZONE, &mut buf).map_err(storage)?;
        Ok(stored.and_then(|name| ZoneName::parse(name).ok()))
    }

    fn ui_settings(&mut self) -> Result<UiSettings, SettingsError> {
        let nvs = self.open()?;
        let values = StoredUiValues {
            hold: nvs.get_u16(KEY_HOLD).map_err(storage)?,
            sleep: nvs.get_u8(KEY_SLEEP).map_err(storage)?,
            invert: nvs.get_u8(KEY_INVERT).map_err(storage)?,
            rail: nvs.get_u8(KEY_RAIL).map_err(storage)?,
            shortcut_a: nvs.get_u8(KEY_SHORTCUT_A).map_err(storage)?,
            shortcut_b: nvs.get_u8(KEY_SHORTCUT_B).map_err(storage)?,
            tutorial: nvs.get_u8(KEY_TUTORIAL).map_err(storage)?,
            refresh: nvs.get_u8(KEY_REFRESH).map_err(storage)?,
            advanced: nvs.get_u8(KEY_ADVANCED).map_err(storage)?,
            event_len: nvs.get_u8(KEY_EVENT_LEN).map_err(storage)?,
            morning: nvs.get_u8(KEY_MORNING).map_err(storage)?,
            reminders: nvs.get_u32(KEY_REMINDERS).map_err(storage)?,
            battery_saver: nvs.get_u8(KEY_BATTERY_SAVER).map_err(storage)?,
            draw: nvs.get_u8(KEY_DRAW).map_err(storage)?,
        };
        Ok(UiSettings::from_stored(values))
    }

    fn set_ui_settings(&mut self, change: &SettingsChange) -> Result<(), SettingsError> {
        let stored = change.stored_ui().ok_or(SettingsError::Refused)?;
        let nvs = self.open()?;
        let changed = match stored {
            StoredUi::Hold(v) => put(nvs.get_u16(KEY_HOLD), v, |v| nvs.set_u16(KEY_HOLD, v)),
            StoredUi::Sleep(v) => put(nvs.get_u8(KEY_SLEEP), v, |v| nvs.set_u8(KEY_SLEEP, v)),
            StoredUi::Invert(v) => put(nvs.get_u8(KEY_INVERT), v, |v| nvs.set_u8(KEY_INVERT, v)),
            StoredUi::Rail(v) => put(nvs.get_u8(KEY_RAIL), v, |v| nvs.set_u8(KEY_RAIL, v)),
            StoredUi::ShortcutA(v) => put(nvs.get_u8(KEY_SHORTCUT_A), v, |v| {
                nvs.set_u8(KEY_SHORTCUT_A, v)
            }),
            StoredUi::ShortcutB(v) => put(nvs.get_u8(KEY_SHORTCUT_B), v, |v| {
                nvs.set_u8(KEY_SHORTCUT_B, v)
            }),
            StoredUi::Tutorial(v) => {
                put(nvs.get_u8(KEY_TUTORIAL), v, |v| nvs.set_u8(KEY_TUTORIAL, v))
            }
            StoredUi::Refresh(v) => put(nvs.get_u8(KEY_REFRESH), v, |v| nvs.set_u8(KEY_REFRESH, v)),
            StoredUi::Advanced(v) => {
                put(nvs.get_u8(KEY_ADVANCED), v, |v| nvs.set_u8(KEY_ADVANCED, v))
            }
            StoredUi::EventLen(v) => put(nvs.get_u8(KEY_EVENT_LEN), v, |v| {
                nvs.set_u8(KEY_EVENT_LEN, v)
            }),
            StoredUi::Morning(v) => put(nvs.get_u8(KEY_MORNING), v, |v| nvs.set_u8(KEY_MORNING, v)),
            StoredUi::Reminders(v) => put(nvs.get_u32(KEY_REMINDERS), v, |v| {
                nvs.set_u32(KEY_REMINDERS, v)
            }),
            StoredUi::BatterySaver(v) => put(nvs.get_u8(KEY_BATTERY_SAVER), v, |v| {
                nvs.set_u8(KEY_BATTERY_SAVER, v)
            }),
            StoredUi::Draw(v) => put(nvs.get_u8(KEY_DRAW), v, |v| nvs.set_u8(KEY_DRAW, v)),
        }?;
        if changed {
            self.writes += 1;
        }
        Ok(())
    }

    fn set_zone(&mut self, zone: ZoneName) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        let mut buf = [0u8; ZONE_BUF];
        if nvs.get_str(KEY_ZONE, &mut buf).map_err(storage)? == Some(zone.as_str()) {
            return Ok(());
        }
        nvs.set_str(KEY_ZONE, zone.as_str()).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn transcribe(&mut self) -> Result<bool, SettingsError> {
        let stored = self.open()?.get_u8(KEY_TX_ON).map_err(storage)?;
        Ok(stored == Some(1))
    }

    fn set_transcribe(&mut self, on: bool) -> Result<(), SettingsError> {
        self.put_flag(KEY_TX_ON, u8::from(on))
    }

    fn api_key(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        let nvs = self.open()?;
        let mut buf = vec![0u8; P_TX_KEY_MAX + 1];
        let stored = nvs.get_str(KEY_TX_KEY, &mut buf).map_err(storage);
        // A stored text that fails the page's check (damage) reads as no key.
        let key = stored.map(|text| text.and_then(|text| validate_key(text).ok()));
        buf.wipe();
        key
    }

    fn set_api_key(&mut self, key: Secret<String>) -> Result<(), SettingsError> {
        validate_key(key.expose()).map_err(|_| SettingsError::Refused)?;
        if self.api_key()?.as_ref() == Some(&key) {
            return Ok(());
        }
        self.open()?
            .set_str(KEY_TX_KEY, key.expose())
            .map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn remove_api_key(&mut self) -> Result<(), SettingsError> {
        if self.open()?.remove(KEY_TX_KEY).map_err(storage)? {
            self.writes += 1;
        }
        Ok(())
    }

    fn tx_problem(&mut self) -> Result<Option<Problem>, SettingsError> {
        let stored = self.open()?.get_u8(KEY_TX_PROBLEM).map_err(storage)?;
        Ok(stored.and_then(Problem::from_code))
    }

    fn set_tx_problem(&mut self, problem: Option<Problem>) -> Result<(), SettingsError> {
        self.put_flag(KEY_TX_PROBLEM, problem.map_or(0, Problem::code))
    }

    fn organise(&mut self) -> Result<bool, SettingsError> {
        let stored = self.open()?.get_u8(KEY_ORG_ON).map_err(storage)?;
        Ok(stored != Some(0))
    }

    fn set_organise(&mut self, on: bool) -> Result<(), SettingsError> {
        self.put_flag_or(KEY_ORG_ON, u8::from(on), 1)
    }

    fn outlet(&mut self) -> Result<OutletSettings, SettingsError> {
        let nvs = self.open()?;
        let on = nvs.get_u8(KEY_OUT_ON).map_err(storage)?;
        let switches = nvs.get_u16(KEY_OUT_SWITCHES).map_err(storage)?;
        // A stored text longer than the limit is damage: it reads as none, as a failed check does.
        let mut url = None;
        if let Some(len) = nvs.str_len(KEY_OUT_URL).map_err(storage)? {
            if len <= K_OUT_URL_MAX + 1 {
                let mut buf = vec![0u8; len];
                url = nvs
                    .get_str(KEY_OUT_URL, &mut buf)
                    .map_err(storage)?
                    .map(str::to_owned);
            }
        }
        let token_set = nvs.str_len(KEY_OUT_TOKEN).map_err(storage)?.is_some();
        Ok(StoredOutlet { on, url, switches }.read(token_set))
    }

    fn set_outlet(&mut self, form: &OutletForm) -> Result<(), SettingsError> {
        let stored = StoredOutlet::of(form);
        let url = stored
            .url
            .as_deref()
            .and_then(|text| OutletUrl::parse(text).ok());
        if stored.url.is_some() && url.is_none() {
            return Err(SettingsError::Refused);
        }
        if let Some(on) = stored.on {
            self.put_flag(KEY_OUT_ON, on)?;
        }
        if let Some(word) = stored.switches {
            let nvs = self.open()?;
            let changed = put(nvs.get_u16(KEY_OUT_SWITCHES), word, |v| {
                nvs.set_u16(KEY_OUT_SWITCHES, v)
            })?;
            if changed {
                self.writes += 1;
            }
        }
        self.put_outlet_url(stored.url.as_deref())
    }

    fn outlet_token(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        let nvs = self.open()?;
        let mut buf = vec![0u8; K_OUT_TOKEN_MAX + 1];
        let stored = nvs.get_str(KEY_OUT_TOKEN, &mut buf).map_err(storage);
        // A stored text that fails the check (damage) reads as no token.
        let token = stored.map(|text| text.and_then(|text| validate_token(text).ok()));
        buf.wipe();
        token
    }

    fn set_outlet_token(&mut self, token: Secret<String>) -> Result<(), SettingsError> {
        validate_token(token.expose()).map_err(|_| SettingsError::Refused)?;
        if self.outlet_token()?.as_ref() == Some(&token) {
            return Ok(());
        }
        self.open()?
            .set_str(KEY_OUT_TOKEN, token.expose())
            .map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn remove_outlet_token(&mut self) -> Result<(), SettingsError> {
        if self.open()?.remove(KEY_OUT_TOKEN).map_err(storage)? {
            self.writes += 1;
        }
        Ok(())
    }

    fn prices(&mut self) -> Result<Prices, SettingsError> {
        let nvs = self.open()?;
        Ok(StoredPrices {
            tx: nvs.get_u32(KEY_PRICE_TX).map_err(storage)?,
            input: nvs.get_u32(KEY_PRICE_IN).map_err(storage)?,
            output: nvs.get_u32(KEY_PRICE_OUT).map_err(storage)?,
        }
        .read())
    }

    fn set_prices(&mut self, prices: &Prices) -> Result<(), SettingsError> {
        let stored = StoredPrices::of(prices);
        let nvs = self.open()?;
        let mut writes = 0u32;
        for (key, word) in [
            (KEY_PRICE_TX, stored.tx),
            (KEY_PRICE_IN, stored.input),
            (KEY_PRICE_OUT, stored.output),
        ] {
            let changed = match word {
                Some(word) => put(nvs.get_u32(key), word, |v| nvs.set_u32(key, v))?,
                None => nvs.remove(key).map_err(storage)?,
            };
            writes += u32::from(changed);
        }
        self.writes += writes;
        Ok(())
    }

    fn password(&mut self) -> Result<Option<PasswordHash>, SettingsError> {
        match self.open()?.blob_len(KEY_PWH).map_err(storage)? {
            None => return Ok(None),
            Some(len) if !stored::pwh_len_ok(len) => return Err(SettingsError::Corrupt),
            Some(_) => {}
        }
        let mut bytes = self.read_secret_blob(KEY_PWH, stored::pwh_len_ok)?;
        let hash = stored::password_read(bytes.as_deref());
        bytes.wipe();
        hash.map_err(|_| SettingsError::Corrupt)
    }

    fn set_password(&mut self, hash: &PasswordHash) -> Result<(), SettingsError> {
        let mut bytes = hash.encode().to_vec();
        let result = self.put_secret_blob(KEY_PWH, Some(&bytes), PWH_LEN);
        bytes.wipe();
        result
    }

    fn remove_password(&mut self) -> Result<(), SettingsError> {
        self.put_secret_blob(KEY_PWH, None, PWH_LEN)
    }

    fn api_tokens(&mut self) -> Result<Tokens, SettingsError> {
        let mut bytes = self.read_secret_blob(KEY_APITOK, stored::apitok_len_ok)?;
        let tokens = stored::tokens_from(bytes.as_deref());
        bytes.wipe();
        Ok(tokens)
    }

    fn set_api_tokens(&mut self, tokens: &Tokens) -> Result<(), SettingsError> {
        let mut bytes = stored::tokens_blob(tokens);
        let result = self.put_secret_blob(KEY_APITOK, bytes.as_deref(), APITOK_MAX_LEN);
        bytes.wipe();
        result
    }

    fn zone_reread(&mut self) -> Result<Option<u32>, SettingsError> {
        self.open()?.get_u32(KEY_ZONE_REREAD).map_err(storage)
    }

    fn set_zone_reread(&mut self, id: Option<u32>) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        match id {
            Some(id) => nvs.set_u32(KEY_ZONE_REREAD, id).map_err(storage)?,
            None => {
                if !nvs.remove(KEY_ZONE_REREAD).map_err(storage)? {
                    return Ok(());
                }
            }
        }
        self.writes += 1;
        Ok(())
    }

    fn setup_done(&mut self) -> Result<bool, SettingsError> {
        Ok(self.open()?.get_u8(KEY_SETUP_DONE).map_err(storage)? == Some(1))
    }

    fn set_setup_done(&mut self) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        if nvs.get_u8(KEY_SETUP_DONE).map_err(storage)? == Some(1) {
            return Ok(());
        }
        nvs.set_u8(KEY_SETUP_DONE, 1).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    fn set_owner_key(&mut self, key: &OwnerKey) -> Result<(), SettingsError> {
        self.put_owner_key(Some(key.fields()))
    }

    fn remove_owner_key(&mut self) -> Result<(), SettingsError> {
        self.put_owner_key(None)
    }

    fn set_connection(
        &mut self,
        slot: Slot,
        settings: Option<&ConnSettings>,
    ) -> Result<(), SettingsError> {
        match settings {
            Some(settings) => self.set_conn_settings(slot, Some(settings)),
            None => self.disconnect(slot),
        }
    }

    fn set_caldav(
        &mut self,
        slot: Slot,
        settings: &ConnSettings,
        password: &Secret<String>,
    ) -> Result<(), SettingsError> {
        let secret =
            ConnSecret::from_text(password.expose()).map_err(|_| SettingsError::Refused)?;
        self.set_conn_secret(slot, &secret)?;
        self.set_conn_settings(slot, Some(settings))
    }

    fn set_connection_secret(
        &mut self,
        slot: Slot,
        secret: &Secret<String>,
    ) -> Result<(), SettingsError> {
        let secret = ConnSecret::from_text(secret.expose()).map_err(|_| SettingsError::Refused)?;
        self.set_conn_secret(slot, &secret)
    }

    fn set_client_app(
        &mut self,
        kind: ConnKind,
        id: &str,
        tenant: &str,
        secret: Option<&Secret<String>>,
    ) -> Result<(), SettingsError> {
        let secret = secret
            .map(|secret| ConnSecret::from_text(secret.expose()))
            .transpose()
            .map_err(|_| SettingsError::Refused)?;
        PlatformSettings::set_client_app(self, kind, id, tenant, secret.as_ref())
    }

    fn vocab(&mut self) -> Result<Vocabulary, SettingsError> {
        let mut buf = vec![0u8; K_VOCAB_BYTES + 1];
        let stored = self.open()?.get_str(KEY_VOCAB, &mut buf).map_err(storage)?;
        Ok(stored.map(Vocabulary::from_stored).unwrap_or_default())
    }

    fn set_vocab(&mut self, vocab: &Vocabulary) -> Result<(), SettingsError> {
        let text = vocab.stored();
        if text.len() > K_VOCAB_BYTES {
            return Err(SettingsError::Refused);
        }
        let nvs = self.open()?;
        let mut buf = vec![0u8; K_VOCAB_BYTES + 1];
        // A read that fails (a damaged, too long entry) is not equal: the write replaces it.
        let stored = nvs.get_str(KEY_VOCAB, &mut buf).ok().flatten();
        let wrote = match (text.is_empty(), stored) {
            (true, None) => false,
            (true, Some(_)) => nvs.remove(KEY_VOCAB).map_err(storage)?,
            (false, Some(stored)) if stored == text => false,
            (false, _) => nvs
                .set_str(KEY_VOCAB, &text)
                .map(|()| true)
                .map_err(storage)?,
        };
        self.writes += u32::from(wrote);
        Ok(())
    }

    fn reset_request(&mut self) -> Result<Option<u8>, SettingsError> {
        self.open()?.get_u8(KEY_RESET).map_err(storage)
    }

    fn set_reset_request(&mut self, scope: ResetScope) -> Result<(), SettingsError> {
        if !scope.restarts() {
            return Err(SettingsError::Refused);
        }
        let nvs = self.open()?;
        nvs.set_u8(KEY_RESET, scope.code()).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }
}

/// The update's `upd.*` keys: the same namespace and the same rules as the settings above (a value of another kind reads as
/// absent, an equal value is not written again). A text is read into the longest the offer encodes.
impl Kv for PlatformSettings {
    fn get(&mut self, key: Key) -> Option<Value> {
        let nvs = self.open().ok()?;
        let name = key.name();
        match key.kind() {
            Kind::U8 => nvs.get_u8(name).ok().flatten().map(Value::U8),
            Kind::U32 => nvs.get_u32(name).ok().flatten().map(Value::U32),
            Kind::Blob => {
                let len = nvs.blob_len(name).ok().flatten()?;
                let mut buf = vec![0u8; len];
                let read = nvs.get_blob(name, &mut buf).ok().flatten()?;
                Some(Value::Blob(read.to_vec()))
            }
            Kind::Str => {
                let mut buf = [0u8; UPD_TEXT_MAX];
                let text = nvs.get_str(name, &mut buf).ok().flatten()?;
                Some(Value::Str(text.to_owned()))
            }
        }
    }

    fn put(&mut self, key: Key, value: Value) -> Result<(), KvError> {
        let stored = self.get(key);
        if stored.as_ref() == Some(&value) {
            return Ok(());
        }
        let nvs = self.open().map_err(|_| KvError)?;
        let name = key.name();
        let written = match value {
            Value::U8(n) => nvs.set_u8(name, n),
            Value::U32(n) => nvs.set_u32(name, n),
            Value::Blob(bytes) => nvs.set_blob(name, &bytes),
            Value::Str(text) => nvs.set_str(name, &text),
        };
        written.map_err(|e| {
            log::warn!("settings storage: {e}");
            KvError
        })?;
        self.writes += 1;
        Ok(())
    }

    fn erase(&mut self, key: Key) -> Result<(), KvError> {
        let nvs = self.open().map_err(|_| KvError)?;
        let removed = nvs.remove(key.name()).map_err(|e| {
            log::warn!("settings storage: {e}");
            KvError
        })?;
        self.writes += u32::from(removed);
        Ok(())
    }
}

/// The longest `upd.offer` text read: a version, a time and a link of at most `MAX_TEXT` bytes.
const UPD_TEXT_MAX: usize = 320;

/// The last step of a reset: closes the settings and erases the whole NVS
/// partition, the request with it. The HMAC key stays in eFuse: the next start derives the keys
/// again, so there is no guard like [`erase_plain_nvs_once`]'s. Call it with nothing else holding
/// the partition (no thread runs yet).
pub fn erase_all(settings: PlatformSettings) -> Result<(), EspError> {
    drop(settings);
    // SAFETY: the only handle on the partition lived in `settings`, which was dropped above.
    esp!(unsafe { nvs_flash_erase() })
}

impl PlatformSettings {
    /// Writes a `u8` whose default is 0: an unchanged value is not written, and 0 over an
    /// absent key is the same as the default (a saved key clears a problem that is not there).
    fn put_flag(&mut self, key: &str, value: u8) -> Result<(), SettingsError> {
        self.put_flag_or(key, value, 0)
    }

    /// [`put_flag`](Self::put_flag) for a `u8` whose default (the value read when absent) is
    /// `default`: `ORGANISE` is on until it is switched off.
    fn put_flag_or(&mut self, key: &str, value: u8, default: u8) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        let changed = put(
            nvs.get_u8(key).map(|s| Some(s.unwrap_or(default))),
            value,
            |v| nvs.set_u8(key, v),
        )?;
        if changed {
            self.writes += 1;
        }
        Ok(())
    }

    /// Writes the outlet URL unless the stored one is equal; `None` removes it. The text is a
    /// secret of the user's (its path), so the compare buffer is wiped like the key's.
    fn put_outlet_url(&mut self, url: Option<&str>) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        let mut buf = vec![0u8; K_OUT_URL_MAX + 1];
        // A read that fails (a damaged, too long entry) is not equal: the write replaces it.
        let unchanged = matches!(nvs.get_str(KEY_OUT_URL, &mut buf), Ok(stored) if stored == url);
        let result = match url {
            _ if unchanged => Ok(false),
            Some(text) => nvs
                .set_str(KEY_OUT_URL, text)
                .map(|()| true)
                .map_err(storage),
            None => nvs.remove(KEY_OUT_URL).map_err(storage),
        };
        buf.wipe();
        if result? {
            self.writes += 1;
        }
        Ok(())
    }

    /// Writes the owner's key fields (`key.owner`, exactly `KEY_FIELDS_LEN` bytes), or removes the key for `None`; an equal value is not
    /// written. The key is public, so this is no secret blob (whose length check ends at 197 bytes), but it is stored beside them in the
    /// encrypted namespace and never logged.
    fn put_owner_key(
        &mut self,
        fields: Option<&[u8; KEY_FIELDS_LEN]>,
    ) -> Result<(), SettingsError> {
        let nvs = self.open()?;
        let Some(fields) = fields else {
            if nvs.remove(KEY_OWNER).map_err(storage)? {
                self.writes += 1;
            }
            return Ok(());
        };
        let mut stored = [0u8; KEY_FIELDS_LEN];
        let same = nvs.blob_len(KEY_OWNER).map_err(storage)? == Some(KEY_FIELDS_LEN)
            && nvs
                .get_blob(KEY_OWNER, &mut stored)
                .map_err(storage)?
                .is_some()
            && stored == *fields;
        if same {
            return Ok(());
        }
        nvs.set_blob(KEY_OWNER, fields).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    /// A secret blob read into a zeroed buffer the caller wipes: `None` when the key is absent or
    /// its length fails `fits` (damage, not read at all). Never logged.
    fn read_secret_blob(
        &mut self,
        key: &str,
        fits: impl Fn(usize) -> bool,
    ) -> Result<Option<Vec<u8>>, SettingsError> {
        let nvs = self.open()?;
        let Some(len) = nvs.blob_len(key).map_err(storage)? else {
            return Ok(None);
        };
        if !fits(len) {
            return Ok(None);
        }
        let mut buf = vec![0u8; len];
        let read = nvs.get_blob(key, &mut buf).map_err(storage)?;
        let found = read.is_some();
        if !found {
            buf.wipe();
        }
        Ok(found.then_some(buf))
    }

    /// Writes a secret blob, or removes the key for `None` (a damaged one too); a value equal to
    /// the stored one is not written, and the read-back copy is wiped.
    fn put_secret_blob(
        &mut self,
        key: &str,
        bytes: Option<&[u8]>,
        max: usize,
    ) -> Result<(), SettingsError> {
        let Some(bytes) = bytes else {
            if self.open()?.remove(key).map_err(storage)? {
                self.writes += 1;
            }
            return Ok(());
        };
        let mut stored = self.read_secret_blob(key, |len| len <= max)?;
        let same = stored.as_deref() == Some(bytes);
        stored.wipe();
        if same {
            return Ok(());
        }
        self.open()?.set_blob(key, bytes).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    /// The raw `wifi` blob (passwords inside: never logged), `None` if the key is absent.
    fn read_wifi(&mut self) -> Result<Option<Vec<u8>>, SettingsError> {
        let nvs = self.open()?;
        let Some(len) = nvs.blob_len(KEY_WIFI).map_err(storage)? else {
            return Ok(None);
        };
        let mut buf = vec![0u8; len];
        let read = nvs.get_blob(KEY_WIFI, &mut buf).map_err(storage)?;
        Ok(read.map(<[u8]>::to_vec))
    }
}
