// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B's `Power` port: the restart into the boot target, and deep sleep with A's pin as the only wake source.
//! B waits for the press that woke it to end first, since the pin wakes on a low level and a held button would wake it again at once.

use std::time::{Duration, Instant};

use nota_core::update::updater::{Power, Wake};
use nota_core::SleepWakeSource;
use nota_platform::{power, sysinfo};

/// How long a held A is waited for; a button stuck for longer is a fault, not a press.
const RELEASE_WAIT: Duration = Duration::from_secs(30);
/// At least a tick of the 100 Hz scheduler (a shorter sleep spins).
const POLL: Duration = Duration::from_millis(20);

pub struct Board;

/// Why this boot started: the press of A's pin that woke the deep sleep of B, or anything else.
pub fn wake() -> Wake {
    match power::sleep_wake_source() {
        SleepWakeSource::ButtonA => Wake::Button,
        _ => Wake::Power,
    }
}

impl Power for Board {
    fn restart(&mut self) {
        log::info!(
            "restarting into the boot target, stack never below {} B",
            sysinfo::current_task().stack_min_free
        );
        power::restart()
    }

    fn deep_sleep(&mut self) {
        let since = Instant::now();
        while power::button_a_held() && since.elapsed() < RELEASE_WAIT {
            std::thread::sleep(POLL);
        }
        log::info!(
            "sleeping until A's pin, stack never below {} B",
            sysinfo::current_task().stack_min_free
        );
        match power::deep_sleep_until_button_a() {
            Ok(never) => match never {},
            Err(e) => log::error!("deep sleep not entered: {e}"),
        }
    }
}
