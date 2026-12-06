// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card's keys and the on/off jobs on the `store` thread the thread that owns the card reads
//! `card.on`, `card.key` and `card.plain` once, mounts by them (`PlatformCard::set_keys`), and runs the application's `CardJob`s, announcing
//! each `Step` before it starts.
//!
//! The thread's stack is in PSRAM, so it never touches the settings itself (an NVS read or write turns the cache off): every access runs on a
//! short-lived thread with an internal stack and the thread waits for it. The settings are written in a fixed order: the turn-on
//! stores the plain choice, the key and the flag before the erase (a cut then shows "Card not readable" with `Format encrypted` the way on),
//! the turn-off after the format, "Format encrypted" clears the plain choice first.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::sys;
use nota_core::auth::random_array;
use nota_core::cardcrypt::{
    adopt_check, CardEvent, CardFailure, CardFormat, CardJob, CardSecret, CardSetting, Layout,
    LayoutError, Refusal, SettingWrite, Step,
};
use nota_platform::cryptdisk::{self, CardLayer, CryptError, Mounted};
use nota_platform::settings::PlatformSettings;
use nota_platform::sysinfo;
use nota_platform::wdt::BusyGuard;
use nota_storage::Card;

use super::{feed, Store};
use crate::runtime::spawn_on;

const NVS_THREAD: &std::ffi::CStr = c"cardkeys";
/// One read or a few writes of the encrypted namespace; internal RAM, since it writes to flash.
const NVS_STACK: usize = 8 * 1024;
const NVS_PRIORITY: u8 = 5;

/// The settings' side of the card, reached through a helper thread with an internal stack.
pub(super) struct Keys {
    /// `None` when the partition was not open at the start: the card is then mounted plain, with an error in the log.
    settings: Option<Arc<Mutex<PlatformSettings>>>,
    loaded: Option<CardSetting>,
}

impl Keys {
    pub(super) fn new(settings: Option<PlatformSettings>) -> Keys {
        if settings.is_none() {
            log::error!("card: no settings handle, the card key cannot be read");
        }
        Keys {
            settings: settings.map(|settings| Arc::new(Mutex::new(settings))),
            loaded: None,
        }
    }

    /// The keys as stored, read on the first call and kept (only this thread writes them).
    pub(super) fn setting(&mut self) -> CardSetting {
        if self.loaded.is_none() {
            let read = self
                .settings
                .as_ref()
                .and_then(|settings| on_nvs_stack(settings, PlatformSettings::card_setting));
            self.loaded = Some(read.unwrap_or_default());
        }
        self.loaded.clone().unwrap_or_default()
    }

    /// Stores `writes` in their order; the kept copy follows each write that was stored. `false` when one failed.
    fn commit(&mut self, writes: Vec<SettingWrite>) -> bool {
        let mut setting = self.setting();
        let Some(settings) = &self.settings else {
            return false;
        };
        let done = on_nvs_stack(settings, move |settings| {
            let stored = settings.card_commit(&mut setting, &writes).is_ok();
            (setting, stored)
        });
        match done {
            Some((setting, stored)) => {
                self.loaded = Some(setting);
                stored
            }
            None => false,
        }
    }
}

/// Runs `work` on a thread with an internal stack and waits for its result.
fn on_nvs_stack<R: Send + 'static>(
    settings: &Arc<Mutex<PlatformSettings>>,
    work: impl FnOnce(&mut PlatformSettings) -> R + Send + 'static,
) -> Option<R> {
    let (answer, result) = mpsc::channel();
    let settings = Arc::clone(settings);
    let spawned = spawn_on(
        Core::Core0,
        NVS_THREAD,
        NVS_PRIORITY,
        NVS_STACK,
        move || {
            let mut settings = settings.lock().unwrap_or_else(PoisonError::into_inner);
            let done = work(&mut settings);
            log::info!(
                "card: settings thread, stack never below {} B free of {NVS_STACK}",
                sysinfo::current_task().stack_min_free
            );
            // the thread that asked has waited; nothing to do when it is gone
            let _ = answer.send(done);
        },
    );
    if let Err(e) = spawned {
        log::error!("card: the settings thread did not start: {e}");
        return None;
    }
    result.recv().ok()
}

/// Why a card operation failed, in the words of the application's toast.
fn failure_of(e: CryptError) -> CardFailure {
    match e {
        CryptError::Layout(LayoutError::CardTooSmall) => CardFailure::TooSmall,
        CryptError::Layout(LayoutError::CardTooLarge) => CardFailure::TooLarge,
        CryptError::Refused(Refusal::Layout(layout)) => failure_of(CryptError::Layout(layout)),
        CryptError::NoCard => CardFailure::Gone,
        CryptError::Card(e)
            if matches!(e.code(), sys::ESP_ERR_TIMEOUT | sys::ESP_ERR_NOT_FOUND) =>
        {
            CardFailure::Gone
        }
        other => {
            log::warn!("card job: {other}");
            CardFailure::Failed
        }
    }
}

impl Store {
    /// Reads the card's keys once and hands them to the card's mount.
    pub(super) fn ensure_keys(&mut self) {
        if !self.keys_synced {
            self.sync_keys();
        }
    }

    fn sync_keys(&mut self) {
        let setting = self.keys.setting();
        self.card
            .set_keys(setting.secret().cloned(), setting.allow_plain());
        self.keys_synced = true;
    }

    /// Runs one job of the application. `tell` takes the `Step` announcements while it runs; the returned event ends the job.
    pub(super) fn card_job(
        &mut self,
        job: CardJob,
        guard: Option<&BusyGuard>,
        tell: &mut dyn FnMut(CardEvent),
    ) -> CardEvent {
        if self.drive.is_some() {
            log::warn!("card: a job is refused while the USB drive runs");
            return self.card_failed(CardFailure::Gone);
        }
        let began = Instant::now();
        let mut step = |step: Step| {
            feed(guard);
            log::info!(
                "card job: {step:?} begins at {} ms",
                began.elapsed().as_millis()
            );
            tell(CardEvent::Step(step));
        };
        let done = match job {
            CardJob::Draw => {
                let bytes = random_array(&mut sysinfo::random_u64);
                return CardEvent::Drawn(Box::new(CardSecret::from_bytes(bytes)));
            }
            CardJob::TurnOn(secret) => self.format_encrypted_job(Some(*secret), &mut step),
            CardJob::FormatEncrypted => self.format_encrypted_job(None, &mut step),
            CardJob::TurnOff => self.turn_off_job(&mut step),
            CardJob::UsePlain => self.use_plain_job(),
            CardJob::Adopt(secret) => self.adopt_job(*secret),
        };
        // the mount of the next wake follows the settings as they stand, whatever the job did
        self.sync_keys();
        log::info!(
            "card job: ended after {} ms, store stack never below {} B free",
            began.elapsed().as_millis(),
            sysinfo::current_task().stack_min_free
        );
        match done {
            Ok(event) => event,
            Err(why) => self.card_failed(why),
        }
    }

    fn card_failed(&mut self, why: CardFailure) -> CardEvent {
        CardEvent::Failed {
            why,
            on: self.keys.setting().encrypted(),
        }
    }

    fn commit_keys(&mut self, writes: Vec<SettingWrite>) -> Result<(), CardFailure> {
        if self.keys.commit(writes) {
            Ok(())
        } else {
            log::warn!("card: the settings were not written");
            Err(CardFailure::Failed)
        }
    }

    /// The turn-on (`new_secret` is the drawn secret) or "Format encrypted" on the stored key (`None`). The card must take the layout
    /// before anything is written: a card that is too small or too large changes nothing.
    fn format_encrypted_job(
        &mut self,
        new_secret: Option<CardSecret>,
        step: &mut dyn FnMut(Step),
    ) -> Result<CardEvent, CardFailure> {
        self.unmount();
        let layer = CardLayer::open().map_err(failure_of)?;
        Layout::new_card(layer.card_sectors()).map_err(|e| failure_of(CryptError::Layout(e)))?;
        let (secret, writes) = match new_secret {
            Some(secret) => (secret.clone(), CardSetting::turn_on(secret).to_vec()),
            None => {
                let secret = self.keys.setting().secret().cloned();
                (
                    secret.ok_or(CardFailure::Failed)?,
                    CardSetting::format_kept().to_vec(),
                )
            }
        };
        self.commit_keys(writes)?;
        let began = Instant::now();
        layer.format_encrypted(&secret, step).map_err(failure_of)?;
        log::info!(
            "card: formatted encrypted in {} ms",
            began.elapsed().as_millis()
        );
        self.card.adopt(Mounted::Encrypted(layer.into_encrypted()));
        Ok(CardEvent::Done(CardFormat::Encrypted))
    }

    /// The turn-off: erase, IDF's plain format, the plain mount, then the settings (`card.on` first, the key after it).
    fn turn_off_job(&mut self, step: &mut dyn FnMut(Step)) -> Result<CardEvent, CardFailure> {
        self.unmount();
        let layer = CardLayer::open().map_err(failure_of)?;
        let began = Instant::now();
        let pieces = layer.erase_and_format_plain(step).map_err(failure_of)?;
        log::info!(
            "card: erased in pieces of {pieces:?} ms and formatted plain, {} ms in all",
            began.elapsed().as_millis()
        );
        self.card.set_keys(None, true);
        self.card.mount().map_err(|e| {
            log::warn!("card: the plain card did not mount after the format: {e}");
            CardFailure::Failed
        })?;
        self.commit_keys(CardSetting::turn_off().to_vec())?;
        Ok(CardEvent::Done(CardFormat::Plain))
    }

    /// "Use plain for now": the choice is stored, then the plain card is mounted (nothing on it is written).
    fn use_plain_job(&mut self) -> Result<CardEvent, CardFailure> {
        self.commit_keys(CardSetting::use_plain().to_vec())?;
        self.sync_keys();
        self.unmount();
        self.card.mount().map_err(|e| {
            log::warn!("card: the plain card did not mount: {e}");
            CardFailure::Failed
        })?;
        Ok(CardEvent::PlainChosen)
    }

    /// Opens the card in the slot with a recovery code, as it is: sector 0 is read without a mount and checked with
    /// the mount's own key check; a wrong code writes nothing. A match is mounted first (the layout is checked there) and only a card that
    /// mounted gets its key stored, so a failure at any point leaves the settings as they were.
    fn adopt_job(&mut self, secret: CardSecret) -> Result<CardEvent, CardFailure> {
        self.unmount();
        let layer = CardLayer::open().map_err(failure_of)?;
        let sector0 = layer.sector0().map_err(failure_of)?;
        if adopt_check(&sector0, &secret).is_err() {
            return Ok(CardEvent::WrongCode);
        }
        drop(layer);
        let mounted = cryptdisk::mount(Some(&secret), true).map_err(failure_of)?;
        if let Err(why) = self.commit_keys(CardSetting::turn_on(secret).to_vec()) {
            drop(mounted);
            return Err(why);
        }
        self.card.adopt(mounted);
        Ok(CardEvent::Adopted)
    }
}
