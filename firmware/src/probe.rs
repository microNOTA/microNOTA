// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's look at a CalDAV server on a thread of its own: the application's `Effect::ConnProbe` runs `Probe::run` over a TLS client made here, after the session's other
//! clients are gone and while the radio is held for it, and answers with one `Event::ConnProbe` whatever the outcome (a client or
//! a thread that cannot start answers as a server nobody reached). The stack is in PSRAM on core 1 at the `tx` thread's priority;
//! the thread logs its stack margin. The typed password lives in the job and the connector until the answer; nothing here logs an
//! address, a user name, a header or a password.

use std::ffi::CStr;
use std::sync::mpsc::SyncSender;

use esp_idf_svc::hal::cpu::Core;
use nota_core::app::Event;
use nota_core::connect::caldav::{Cause, Probe, Probed};
use nota_core::connect::Secret;
use nota_platform::https::Trust;
use nota_platform::sysinfo;

use crate::runtime::spawn_psram_on;
use crate::tx::Link;

const NAME: &CStr = c"connlook";
const PRIORITY: u8 = 4;
/// The `tx` thread's 12 KiB held a full CalDAV read; discovery is smaller, the look's 16 KiB is the same margin the update's look has.
const STACK: usize = 16 * 1024;

#[cfg(feature = "fake-service")]
const fn trust() -> Trust {
    Trust::BundlePlusTestCa
}

#[cfg(not(feature = "fake-service"))]
const fn trust() -> Trust {
    Trust::Bundle
}

/// The handle the executor starts the look with.
#[derive(Clone)]
pub struct Probes {
    events: SyncSender<Event>,
}

impl Probes {
    pub fn new(events: SyncSender<Event>) -> Probes {
        Probes { events }
    }

    /// Starts the look; `own` is a connected row's password (none when the job carries the typed one).
    pub fn run(&self, job: Probe, own: Option<Secret>) {
        let slot = job.slot;
        let started = spawn_psram_on(Core::Core1, NAME, PRIORITY, STACK, {
            let events = self.events.clone();
            move || {
                let done = look(&job, own.as_ref());
                log::info!(
                    "conn: look ended, stack never below {} B free",
                    sysinfo::current_task().stack_min_free
                );
                send(&events, done);
            }
        });
        if let Err(e) = started {
            log::error!("conn: the look's thread did not start: {e}");
            send(&self.events, unreached(slot));
        }
    }
}

fn look(job: &Probe, own: Option<&Secret>) -> Probed {
    match Link::new(trust()) {
        Ok(mut link) => job.run(&mut link, own),
        Err(e) => {
            log::warn!("conn: the look's client did not start: {e}");
            unreached(job.slot)
        }
    }
}

fn unreached(slot: nota_core::connect::Slot) -> Probed {
    Probed {
        slot,
        result: Err(Cause::Unreachable),
    }
}

fn send(events: &SyncSender<Event>, done: Probed) {
    if events.send(Event::ConnProbe(Box::new(done))).is_err() {
        log::error!("conn: the application is gone, the look's answer is lost");
    }
}
