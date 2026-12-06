// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `usbwatch` thread: turns the first start-of-frame of a connected computer into
//! `Event::Drive(Host)` in a product build, and says which mode the application runs the drive in.
//!
//! The thread owns the `SofWatch` (it cannot be sent to another thread), sleeps on its notification and wakes only for a frame: no
//! timer, no polling. After the drive's end the `app` thread tells it how the drive ended: an eject leaves the computer connected
//! (the frames go on), so the watch is not armed again before the next wake; a pulled cable arms it again unless the host is still
//! there. A developer build (`dev-console`) has no watch: the console stays and the `USB DRIVE` row starts the drive. A device
//! whose first setup is not reached has none either (the Improv reader holds the console's interrupt until then).

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};

use nota_core::app::{DriveEvent, DriveMode};
use nota_core::usbdrive::End;
use nota_core::Event;
use nota_platform::sysinfo;
use nota_platform::usbdrive::{host_present, SofWatch};

use crate::runtime::spawn_psram_thread;

const THREAD_NAME: &std::ffi::CStr = c"usbwatch";
/// Below every thread that does work.
const THREAD_PRIORITY: u8 = 2;
/// In PSRAM: the thread never writes to flash. The stack is for the logger and the channel; not measured yet, the thread logs its
/// margin when it ends.
const THREAD_STACK: usize = 4 * 1024;

/// What the build offers the application (`App::set_drive`): the drive by itself in a product build, the row in a developer build.
pub const fn mode() -> DriveMode {
    if cfg!(feature = "dev-console") {
        DriveMode::Row
    } else {
        DriveMode::Automatic
    }
}

/// The way to the watch thread.
#[derive(Clone)]
pub struct Watch {
    ended: Sender<End>,
}

impl Watch {
    /// Tells the watch that the drive is over and the card is back (after the application has the `Stopped` event).
    pub fn drive_over(&self, end: End) {
        // a watch that is not coming back has ended: nothing to tell
        let _ = self.ended.send(end);
    }
}

/// Starts the watch for a product build whose console is free; `None` for a developer build or when the thread cannot start.
pub fn spawn(events: SyncSender<Event>) -> Option<Watch> {
    if mode() != DriveMode::Automatic {
        return None;
    }
    let (ended, orders) = mpsc::channel();
    let spawned = spawn_psram_thread(THREAD_NAME, THREAD_PRIORITY, THREAD_STACK, move || {
        run(&events, &orders);
        log::info!(
            "usb drive: the watch ends, stack never below {} B free",
            sysinfo::current_task().stack_min_free
        );
    });
    match spawned {
        Ok(()) => Some(Watch { ended }),
        Err(e) => {
            log::error!("usb drive: {e}");
            None
        }
    }
}

fn run(events: &SyncSender<Event>, orders: &Receiver<End>) {
    let watch = match SofWatch::arm() {
        Ok(watch) => watch,
        Err(e) => return log::warn!("usb drive: the start-of-frame wait is not armed: {e}"),
    };
    log::info!("usb drive: waiting for a computer");
    loop {
        watch.wait(None);
        log::info!("usb drive: a computer sends frames");
        if events.send(Event::Drive(DriveEvent::Host)).is_err() {
            return;
        }
        let Ok(end) = orders.recv() else { return };
        if end == End::Ejected || host_present() {
            log::info!("usb drive: over ({end:?}) and the computer is still connected: not armed again until the next wake");
            return;
        }
        watch.rearm();
        log::info!("usb drive: over ({end:?}), waiting for a computer again");
    }
}
