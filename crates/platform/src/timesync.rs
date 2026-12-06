// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One SNTP query over a joined station.
//!
//! The join and the teardown belong to the `net` thread: it joins with
//! [`crate::wifi::Radio`], calls [`query`] and stops the radio in every outcome. There are no
//! polling loops: the wait is on a condition variable with the real deadline.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use esp_idf_svc::sntp::{EspSntp, OperatingMode, SntpConf, SyncMode};
use esp_idf_svc::sys::{EspError, ESP_ERR_TIMEOUT};
use nota_core::format::is_plausible_time;
use nota_core::{Clock, Millis, TimeSyncError, UnixSecs};

use crate::clock::UptimeClock;

/// Kept free at the end of the deadline for the teardown (measured at 26 ms).
pub const TEARDOWN_RESERVE: Duration = Duration::from_millis(1000);

type Answer = Arc<(Mutex<bool>, Condvar)>;

/// Asks the time servers (the first three of `servers`, the last one repeated) until one
/// answers or `deadline` (uptime) passes. The station must be joined.
pub fn query(servers: &[String], deadline: Millis) -> Result<UnixSecs, TimeSyncError> {
    let answer: Answer = Arc::default();
    let signal = Arc::clone(&answer);
    let mut names: [&str; 3] = [""; 3];
    for (i, slot) in names.iter_mut().enumerate() {
        *slot = servers
            .get(i)
            .or(servers.last())
            .map_or("pool.ntp.org", String::as_str);
    }
    let sntp = EspSntp::new_with_callback(
        &SntpConf {
            servers: names,
            operating_mode: OperatingMode::Poll,
            sync_mode: SyncMode::Immediate,
        },
        move |_| {
            if let Ok(mut done) = signal.0.lock() {
                *done = true;
                signal.1.notify_all();
            }
        },
    )
    .map_err(ntp_error)?;
    let outcome = wait_for_answer(&answer, deadline);
    drop(sntp);
    outcome?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| TimeSyncError::Ntp)?;
    let utc = UnixSecs::new(i64::try_from(now.as_secs()).map_err(|_| TimeSyncError::Ntp)?);
    if is_plausible_time(utc) {
        Ok(utc)
    } else {
        Err(TimeSyncError::Ntp)
    }
}

fn ntp_error(e: EspError) -> TimeSyncError {
    if e.code() == ESP_ERR_TIMEOUT {
        TimeSyncError::Timeout
    } else {
        TimeSyncError::Ntp
    }
}

fn wait_for_answer(answer: &Answer, deadline: Millis) -> Result<(), TimeSyncError> {
    let (lock, condvar) = &**answer;
    let mut done = lock.lock().map_err(|_| TimeSyncError::Ntp)?;
    loop {
        if *done {
            return Ok(());
        }
        let left = Duration::from_millis(deadline.saturating_since(UptimeClock.now()).get());
        if left.is_zero() {
            return Err(TimeSyncError::Timeout);
        }
        let (next, result) = condvar
            .wait_timeout(done, left)
            .map_err(|_| TimeSyncError::Ntp)?;
        done = next;
        if result.timed_out() && !*done {
            return Err(TimeSyncError::Timeout);
        }
    }
}
