// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The USB drive in the `World`: the application's `Effect::Drive(Start)` hands the card to a computer after `START_TIME`
//! of virtual time (the volume's size is `drive.total`, the free space is the card's), `Stop` mounts it again after `STOP_TIME` with the outcome the
//! test set (`drive.mount`). A test plays the computer: `drive_host()` is its first frame, `drive_end(end)` the eject or the pulled cable, and it
//! may change the files on `World::card()` meanwhile. Every command the store gets while the drive runs is counted (`drive.store_touched`): the
//! application must send none.

use nota_core::app::{DriveCard, DriveCmd, DriveEvent, DriveMode, DriveStart, Mount};
use nota_core::usbdrive::End;
use nota_core::Millis;

use super::{Event, World};

/// From the start command to the answer.
const START_TIME: Millis = Millis::new(150);
/// From the stop command to the card mounted again.
const STOP_TIME: Millis = Millis::new(300);

/// The drive's side of the simulation.
#[derive(Debug, Clone)]
pub struct DriveSim {
    /// What `start` tells the application the build offers (`None`: no drive).
    pub mode: Option<DriveMode>,
    /// The volume's size in bytes, as the computer sees it.
    pub total: u64,
    pub encrypted: bool,
    /// How the card comes back after the end or a refused start; `Failed` leaves it unreadable.
    pub mount: Mount,
    /// The next start is refused (the card never left).
    pub refuse: bool,
    /// The card is the computer's now.
    pub running: bool,
    /// Commands the store got while the card was the computer's.
    pub store_touched: usize,
    /// The starts the application asked for.
    pub starts: usize,
    /// The ends it passed on, in order.
    pub stops: Vec<End>,
}

impl Default for DriveSim {
    fn default() -> DriveSim {
        DriveSim {
            mode: None,
            total: 8 << 30,
            encrypted: false,
            mount: Mount::Ok,
            refuse: false,
            running: false,
            store_touched: 0,
            starts: 0,
            stops: Vec::new(),
        }
    }
}

impl World {
    /// The computer's first frame (the executor's start-of-frame wait fired).
    pub fn drive_host(&mut self) {
        self.schedule(self.now(), Event::Drive(DriveEvent::Host));
    }

    /// The platform's end rule fired: an eject or a pulled cable.
    pub fn drive_end(&mut self, end: End) {
        self.schedule(self.now(), Event::Drive(DriveEvent::Ended(end)));
    }

    pub(super) fn drive_command(&mut self, cmd: DriveCmd) {
        let at = self.now();
        match cmd {
            DriveCmd::Start => {
                self.drive.starts += 1;
                let start = if self.drive.refuse {
                    self.drive.refuse = false;
                    DriveStart::Refused(self.drive.mount)
                } else {
                    self.drive.running = true;
                    DriveStart::Running(DriveCard {
                        free: self.store.card.free_bytes(),
                        total: self.drive.total,
                        encrypted: self.drive.encrypted,
                    })
                };
                if matches!(start, DriveStart::Refused(Mount::Failed)) {
                    self.store.present = false;
                }
                let at = Millis::new(at.get() + START_TIME.get());
                self.schedule(at, Event::Drive(DriveEvent::Started(start)));
            }
            DriveCmd::Stop(end) => {
                self.drive.stops.push(end);
                self.drive.running = false;
                if self.drive.mount == Mount::Failed {
                    self.store.present = false;
                }
                let at = Millis::new(at.get() + STOP_TIME.get());
                self.schedule(at, Event::Drive(DriveEvent::Stopped(self.drive.mount)));
            }
        }
    }
}
