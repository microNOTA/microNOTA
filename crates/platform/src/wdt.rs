// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The task watchdog for threads that block indefinitely while idle.
//!
//! The watchdog is enabled in `sdkconfig.defaults` for 10 s, with a panic (restart) on timeout, and
//! watches the idle tasks of both cores. Threads that sleep until an event must not wake up just to
//! feed it, so they subscribe only while they work: create a [`BusyGuard`] when work
//! starts, call [`BusyGuard::feed`] inside long loops, drop it when back at the idle wait. A work
//! step that hangs for `K_WDT` ends in a restart.

use core::marker::PhantomData;
use std::cell::Cell;
use std::time::{Duration, Instant};

use esp_idf_svc::sys::{self, EspError};
use nota_core::params::K_WDT;

// The settings this module relies on are checked when the firmware is built: a changed
// `sdkconfig.defaults` that disables the watchdog, drops the panic or moves the timeout fails here.
const _: () = assert!(sys::CONFIG_ESP_TASK_WDT_EN == 1);
const _: () = assert!(sys::CONFIG_ESP_TASK_WDT_PANIC == 1);
const _: () = assert!(sys::CONFIG_ESP_TASK_WDT_TIMEOUT_S as u64 * 1000 == K_WDT.get());

/// How long a thread works between two breaks of [`pass_point`].
const PASS_RUN: Duration = Duration::from_millis(200);
/// The break: a whole tick at `CONFIG_FREERTOS_HZ` 100 (a shorter sleep is zero ticks and spins).
const PASS_BREAK: Duration = Duration::from_millis(10);

/// The function `nota_core::pause::install` gets: called from the long passes
/// of the core, once per record. After `PASS_RUN` of work it feeds the watchdog of a task that is
/// subscribed (the `app` thread is, while it handles an event) and sleeps one tick, so the idle
/// task of the core runs: a pass over a thousand records takes seconds on this chip and would
/// restart it otherwise. About 5 % of the time is the price.
// The initializer is already `const`; the `esp` toolchain's clippy asks for it anyway (an attribute on
// the macro call is refused, so the function carries it).
#[allow(clippy::missing_const_for_thread_local)]
pub fn pass_point() {
    thread_local! {
        static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    let now = Instant::now();
    let since = SINCE.get().unwrap_or(now);
    if now.duration_since(since) < PASS_RUN {
        SINCE.set(Some(since));
        return;
    }
    if BusyGuard::is_subscribed() {
        // SAFETY: only valid for a subscribed task, which was just checked.
        let _ = unsafe { sys::esp_task_wdt_reset() };
    }
    std::thread::sleep(PASS_BREAK);
    SINCE.set(Some(Instant::now()));
}

/// While this value lives, the calling task must call [`BusyGuard::feed`] at least once every
/// `K_WDT`, or the chip restarts. It belongs to the task that created it.
pub struct BusyGuard {
    not_send: PhantomData<*const ()>,
}

impl BusyGuard {
    /// Subscribes the calling task. Fails if it is subscribed already (one guard per task).
    pub fn new() -> Result<BusyGuard, EspError> {
        // SAFETY: a null handle means the calling task, which exists.
        sys::esp!(unsafe { sys::esp_task_wdt_add(core::ptr::null_mut()) })?;
        Ok(BusyGuard {
            not_send: PhantomData,
        })
    }

    /// Tells the watchdog that this task is alive; the time to the next deadline starts again.
    pub fn feed(&self) {
        // SAFETY: only valid for a subscribed task, which `self` guarantees.
        let _ = unsafe { sys::esp_task_wdt_reset() };
    }

    /// Whether the calling task is subscribed right now.
    pub fn is_subscribed() -> bool {
        // SAFETY: a null handle means the calling task.
        unsafe { sys::esp_task_wdt_status(core::ptr::null_mut()) == sys::ESP_OK }
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        // SAFETY: a null handle means the calling task, which `self` subscribed.
        if let Err(e) = sys::esp!(unsafe { sys::esp_task_wdt_delete(core::ptr::null_mut()) }) {
            log::error!("task watchdog unsubscribe failed: {e}");
        }
    }
}
