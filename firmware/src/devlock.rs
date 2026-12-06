// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device lock on the board: what the executor does for `Effect::Lock`. The keys are read once at start
//! (`read`: a record that is damaged or cannot be read closes the device, it never opens it); the counter and the wait are written on the
//! `app` thread, because a write that returned is in flash before the entry is checked; the PBKDF2 compare (`verify`) and the making of a
//! lock (`make`: two salted hashes) run on a short-lived worker, `lockchk`, which only computes: core 1, priority 4, a PSRAM stack (it writes
//! no flash), and `nota_core::pause::point` in the hash's loop lets the idle task run. The worker posts its answer as an event; the stored
//! lock is written by the `app` thread when it sees a made record (`Executor::handle`), never by the worker. A thread that cannot start
//! is a compare run on the `app` thread, slower but the same answer. The salts come from `esp_random`: a salt needs to differ, not to be secret.

use std::ffi::CStr;
use std::sync::mpsc::SyncSender;
use std::time::Instant;

use esp_idf_svc::hal::cpu::Core;
use nota_core::app::{Event, LockEvent};
use nota_core::lock::policy::{Check, LockRecord, Salt, SALT_LEN};
use nota_core::lock::setup::LockSetup;
use nota_core::ports::SettingsError;
use nota_platform::settings::PlatformSettings;
use nota_platform::sysinfo;

use crate::runtime::spawn_psram_on;

const WORKER_NAME: &CStr = c"lockchk";
const WORKER_PRIORITY: u8 = 4;
/// PBKDF2-HMAC-SHA-256 keeps an HMAC state and its clones (a few hundred bytes), SHA-256's 64-word schedule (256 B) and the job
/// (under 200 B), plus the pthread overhead and one log line: about 4 KiB at most, so 8 KiB with a margin, in PSRAM. The worker logs the
/// margin it measured.
const WORKER_STACK: usize = 8 * 1024;

/// The lock as the settings hold it, for `App::set_lock`: `None` is no lock, a damaged or unreadable record is a lock that never opens.
pub fn read(settings: &mut PlatformSettings) -> Option<LockRecord> {
    let read = settings.lock_raw();
    if let Err(e) = &read {
        log::error!("lock: the keys were not read, the device stays closed: {e}");
    }
    let record = LockRecord::at_start(read);
    match &record {
        Some(record) if record.is_sealed() => {
            log::error!("lock: the record is damaged, the device stays closed");
        }
        Some(_) => log::info!("lock: on"),
        None => {}
    }
    record
}

/// Starts the compare of an entry whose counter is stored. `Some` is the answer when it is known at once (the worker could not start).
pub fn verify(events: &SyncSender<Event>, check: Check) -> Option<LockEvent> {
    let spare = check.clone();
    let tx = events.clone();
    let started = spawn_psram_on(Core::Core1, WORKER_NAME, WORKER_PRIORITY, WORKER_STACK, {
        move || {
            let started = Instant::now();
            let checked = check.run();
            log::info!(
                "lock: compare ended in {} ms, stack never below {} B free",
                started.elapsed().as_millis(),
                sysinfo::current_task().stack_min_free
            );
            post(&tx, LockEvent::Checked(checked));
        }
    });
    match started {
        Ok(()) => None,
        Err(e) => {
            log::error!("lock: the compare thread did not start ({e}), running it here");
            Some(LockEvent::Checked(spare.run()))
        }
    }
}

/// Starts the making of a lock from the owner's entries; the answer is `LockEvent::Made(Ok(record))` **not yet stored** (the executor
/// stores it), or `Made(Err)` for a refused entry. `Some` as for [`verify`].
pub fn make(events: &SyncSender<Event>, setup: LockSetup) -> Option<LockEvent> {
    let salts = (salt(), salt());
    let spare = setup.clone();
    let tx = events.clone();
    let started = spawn_psram_on(Core::Core1, WORKER_NAME, WORKER_PRIORITY, WORKER_STACK, {
        move || {
            let started = Instant::now();
            let made = made(&setup, salts);
            log::info!(
                "lock: made in {} ms, stack never below {} B free",
                started.elapsed().as_millis(),
                sysinfo::current_task().stack_min_free
            );
            post(&tx, LockEvent::Made(made));
        }
    });
    match started {
        Ok(()) => None,
        Err(e) => {
            log::error!("lock: the making thread did not start ({e}), running it here");
            Some(LockEvent::Made(made(&spare, salts)))
        }
    }
}

fn made(
    setup: &LockSetup,
    (pattern_salt, pin_salt): (Salt, Salt),
) -> Result<Box<LockRecord>, SettingsError> {
    LockRecord::setup(
        &setup.pattern,
        pattern_salt,
        &setup.pin,
        pin_salt,
        setup.options.wipe,
        setup.options.titles,
    )
    .map(Box::new)
    .map_err(|_| SettingsError::Refused)
}

fn salt() -> Salt {
    let mut salt = [0u8; SALT_LEN];
    for part in salt.chunks_mut(8) {
        part.copy_from_slice(&sysinfo::random_u64().to_le_bytes()[..part.len()]);
    }
    salt
}

fn post(events: &SyncSender<Event>, event: LockEvent) {
    if events.send(Event::Lock(event)).is_err() {
        log::error!("lock: the application is gone, the answer is lost");
    }
}
