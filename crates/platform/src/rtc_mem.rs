// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Values that survive deep sleep without a flash write: the end of the transcription join
//! cool-down, whether the clock chip holds a reminder alarm (the wake gate's sleep-again must
//! keep waking for it), the battery level the screens show, whether the hello screen is on the
//! panel, and when each connection was last read (the stale rule at a button wake).
//!
//! `.rtc.data` is loaded by the bootloader after every start but a deep-sleep wake, so a value
//! starts at 0 after a power-up or reset and survives each sleep. Its presence keeps the RTC slow
//! memory powered during deep sleep (ESP-IDF `sleep_modes.c`): that is a standby cost of every
//! image that links this module.

use core::sync::atomic::{AtomicU32, Ordering};

use nota_core::time::UnixSecs;

/// `TX_COOLDOWN_UNTIL`: UTC seconds, 0 = none. A `u32` because Xtensa has no 64-bit atomics
/// (good until 2106, [`UnixSecs::to_stamp`]).
#[link_section = ".rtc.data.nota_tx_cooldown"]
static TX_COOLDOWN_UNTIL: AtomicU32 = AtomicU32::new(0);

/// The end of the cool-down a failed join set, `None` after a power-up or when none was set.
pub fn tx_cooldown_until() -> Option<UnixSecs> {
    UnixSecs::from_stamp(TX_COOLDOWN_UNTIL.load(Ordering::Relaxed))
}

/// Remembers the end of the cool-down (`Effect::TxCooldown`); a later call replaces it.
pub fn set_tx_cooldown_until(until: UnixSecs) {
    TX_COOLDOWN_UNTIL.store(until.to_stamp(), Ordering::Relaxed);
}

/// `CONN_READ`: UTC seconds of each connection row's last read without a failure, 0 = none (the stale rule at a
/// button wake). Two words beside the others: no new standby cost.
#[link_section = ".rtc.data.nota_conn_read"]
static CONN_READ: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// When a connection row (0 calendar, 1 tasks) was last read, `None` after a power-up (read as stale).
pub fn conn_read(row: usize) -> Option<UnixSecs> {
    CONN_READ
        .get(row)
        .and_then(|word| UnixSecs::from_stamp(word.load(Ordering::Relaxed)))
}

/// Remembers a read (`Effect::ConnRead`); `None` forgets it (the connection is another one or gone).
pub fn set_conn_read(row: usize, at: Option<UnixSecs>) {
    if let Some(word) = CONN_READ.get(row) {
        word.store(at.map_or(0, UnixSecs::to_stamp), Ordering::Relaxed);
    }
}

/// `ALARM_ARMED`: 1 when the last sleep sequence left an alarm in the clock chip, 0 after a
/// power-up or when it left none.
#[link_section = ".rtc.data.nota_alarm_armed"]
static ALARM_ARMED: AtomicU32 = AtomicU32::new(0);

/// Whether the last deep sleep armed the clock's alarm: the wake gate sleeps again with GPIO5
/// armed too, or a pocket press would drop the reminder.
pub fn alarm_armed() -> bool {
    ALARM_ARMED.load(Ordering::Relaxed) != 0
}

/// Remembers what the sleep sequence armed, before the chip sleeps.
pub fn set_alarm_armed(armed: bool) {
    ALARM_ARMED.store(u32::from(armed), Ordering::Relaxed);
}

/// `BAT_SHOWN`: the four bytes of `ShownLevel::retain`, little endian in
/// one word; 0 is `ShownLevel::EMPTY`, which a power-up leaves. One `u32` beside the cool-down
/// stamp, so no new standby cost; an atomic needs no `unsafe`.
#[link_section = ".rtc.data.nota_bat_shown"]
static BAT_SHOWN: AtomicU32 = AtomicU32::new(0);

/// The level the screens showed when the board last went to sleep.
pub fn bat_shown() -> [u8; 4] {
    BAT_SHOWN.load(Ordering::Relaxed).to_le_bytes()
}

/// Remembers the level to show after the next wake, written by the sleep sequence.
pub fn set_bat_shown(level: [u8; 4]) {
    BAT_SHOWN.store(u32::from_le_bytes(level), Ordering::Relaxed);
}

/// `HELLO`: 1 while the hello screen is on the panel. The wake gate
/// reads it before any NVS access: A held is then a pocket press, only the chord boots. Lost at a
/// power-up, which is right: the power-on reads the truth from the NVS and draws the screen again
/// when it is due. One word beside the others, so no new standby cost.
#[link_section = ".rtc.data.nota_hello"]
static HELLO: AtomicU32 = AtomicU32::new(0);

/// Whether the last sleep left the hello screen on the panel.
pub fn hello() -> bool {
    HELLO.load(Ordering::Relaxed) != 0
}

/// Set by the sleep sequence when the reason is the hello screen, cleared by the wake gate when
/// the chord starts the device.
pub fn set_hello(on: bool) {
    HELLO.store(u32::from(on), Ordering::Relaxed);
}

/// `AFTER_RESET`: `AFTER_RESET_MAGIC` when the reset boot is about to restart
/// the chip. `.rtc_noinit` is the one RTC section the bootloader leaves alone at a software
/// restart (`.rtc.data` is loaded again), so the next start can tell this restart from a crash
/// (the chip's reset reason says only "software").
#[link_section = ".rtc_noinit.nota_after_reset"]
static AFTER_RESET: AtomicU32 = AtomicU32::new(0);

/// Not 0, and not a value the memory is likely to hold at random after a power-up.
const AFTER_RESET_MAGIC: u32 = 0x5253_5421;

/// Left by the reset boot just before its restart.
pub fn mark_after_reset() {
    AFTER_RESET.store(AFTER_RESET_MAGIC, Ordering::Relaxed);
}

/// Whether the last restart was the reset boot's; read once, then gone. The wake gate asks only
/// after a software restart: after a power-up the memory holds anything.
pub fn take_after_reset() -> bool {
    AFTER_RESET.swap(0, Ordering::Relaxed) == AFTER_RESET_MAGIC
}

/// Back to the values of a power-up (the reset): no cool-down, no alarm armed,
/// no shown battery level, no hello screen on the panel, no connection read.
pub fn clear() {
    TX_COOLDOWN_UNTIL.store(0, Ordering::Relaxed);
    for word in &CONN_READ {
        word.store(0, Ordering::Relaxed);
    }
    ALARM_ARMED.store(0, Ordering::Relaxed);
    BAT_SHOWN.store(0, Ordering::Relaxed);
    HELLO.store(0, Ordering::Relaxed);
}
