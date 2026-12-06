// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The USB drive on the `store` thread: the thread that owns the card unmounts the FAT, opens the card layer, maps
//! the volume, starts the drive over it and takes the card back after it, then answers the application with an `Event::Drive`.
//!
//! A plain card goes through `CardLayer::map_plain`, an encrypted one through `map_encrypted` with the key of the settings (the computer
//! sees the decrypted volume); either comes back by dropping the layer and mounting as usual (`PlatformCard`), which reads
//! sector 0 again. While the drive runs the thread serves nothing else: commands are ignored and the page's queries find no card.

use std::sync::mpsc::Sender;

use nota_core::app::{DriveCard, DriveEvent, DriveStart, Mount};
use nota_core::cardcrypt::{CardSecret, CardSetting, Picked};
use nota_core::usbdrive::End;
use nota_platform::cryptdisk::{self, CardLayer};
use nota_platform::usbdrive::Drive;
use nota_storage::Card;

use super::{Store, StoreMsg};

const SECTOR: u64 = 512;

/// What the thread is told about the drive.
pub(super) enum DriveMsg {
    /// `ended` is where the end rule's hook reports (it runs in the `esp_timer` task and must not block, so the channel is the
    /// unbounded one of this thread).
    Start {
        ended: Sender<StoreMsg>,
    },
    Stop(End),
    /// The platform's end, passed on to the application from this thread so that it follows the start's answer.
    Ended(End),
}

impl Store {
    /// Runs one order of the drive and returns the events for the application, in order.
    pub(super) fn drive(&mut self, msg: DriveMsg) -> Vec<DriveEvent> {
        match msg {
            DriveMsg::Start { ended } => vec![DriveEvent::Started(self.drive_start(ended))],
            DriveMsg::Stop(end) => self.drive_stop(end).into_iter().collect(),
            DriveMsg::Ended(end) if self.drive.is_some() => vec![DriveEvent::Ended(end)],
            DriveMsg::Ended(end) => {
                log::warn!("usb drive: an end ({end:?}) came without a running drive");
                Vec::new()
            }
        }
    }

    /// The card to the computer. Any failure gives the card back mounted (or reports that it cannot be) in the refusal.
    fn drive_start(&mut self, ended: Sender<StoreMsg>) -> DriveStart {
        if self.drive.is_some() {
            log::warn!("usb drive: a start while the drive runs, refused");
            return DriveStart::Refused(Mount::Ok);
        }
        self.ensure_keys();
        if self.card.mount().is_err() {
            log::warn!("usb drive: no card to offer");
            return DriveStart::Refused(Mount::Failed);
        }
        // read while the FAT is mounted; an unreadable FAT shows as no free space
        let free = self.card.free_bytes().unwrap_or_else(|e| {
            log::warn!("usb drive: free space not read: {e}");
            0
        });
        let setting = self.keys.setting();
        self.unmount();
        match Self::drive_over_card(ended, &setting) {
            Ok((drive, encrypted)) => {
                let total = u64::from(cryptdisk::volume_sectors()) * SECTOR;
                self.drive = Some(drive);
                log::info!("usb drive: started over {total} B, encrypted {encrypted}");
                DriveStart::Running(DriveCard {
                    free,
                    total,
                    encrypted,
                })
            }
            Err(()) => DriveStart::Refused(self.remount_after_drive()),
        }
    }

    /// Opens the card layer, maps the volume and starts the drive; the layer is dropped (the card released) on any failure.
    fn drive_over_card(
        ended: Sender<StoreMsg>,
        setting: &CardSetting,
    ) -> Result<(Drive, bool), ()> {
        let layer =
            CardLayer::open().map_err(|e| log::warn!("usb drive: the card did not open: {e}"))?;
        let encrypted = Self::map_volume(&layer, setting)?;
        let hook = move |end: End| {
            // the thread may have ended with the program; nothing to tell then
            let _ = ended.send(StoreMsg::Drive(DriveMsg::Ended(end)));
        };
        match Drive::start(layer, hook) {
            Ok(drive) => Ok((drive, encrypted)),
            Err(refused) => {
                log::warn!("usb drive: not started: {}", refused.error);
                Err(())
            }
        }
    }

    /// Maps what the computer will see; whether it is encrypted. The card is read the way the mount reads it: by the key of the
    /// settings and the plain choice.
    fn map_volume(layer: &CardLayer, setting: &CardSetting) -> Result<bool, ()> {
        let check = setting.secret().map(CardSecret::key_check);
        match layer.pick(check.as_ref(), setting.allow_plain()) {
            Ok(Picked::Plain) => layer
                .map_plain()
                .map(|()| false)
                .map_err(|e| log::warn!("usb drive: the volume was not mapped: {e}")),
            Ok(Picked::Encrypted(layout)) => {
                let secret = setting.secret().ok_or_else(|| {
                    log::warn!("usb drive: an encrypted card and no card key");
                })?;
                layer
                    .map_encrypted(layout, secret)
                    .map(|()| true)
                    .map_err(|e| log::warn!("usb drive: the volume was not mapped: {e}"))
            }
            Ok(Picked::Refused(reason)) => {
                log::warn!("usb drive: the card is refused: {reason:?}");
                Err(())
            }
            Err(e) => {
                log::warn!("usb drive: sector 0 not read: {e}");
                Err(())
            }
        }
    }

    /// The card back: the drive stops, the PHY goes to the console again, the files are mounted and checked. The run's numbers go
    /// to the log (the console is back by the time the mount is done).
    fn drive_stop(&mut self, end: End) -> Option<DriveEvent> {
        let Some(drive) = self.drive.take() else {
            log::warn!("usb drive: a stop ({end:?}) without a running drive");
            return None;
        };
        let stopped = drive.stop();
        let report = stopped.report;
        log::info!(
            "usb drive: stopped after {end:?}: install {} ms, uninstall {} ms, TinyUSB task stack never below {} B free, {} transfer(s) refused, CPU raised {}, {:?}",
            report.install_ms,
            report.uninstall_ms,
            report.task_stack_free,
            report.refused,
            report.cpu_boosted,
            report.stats
        );
        if let Some(e) = stopped.error {
            log::warn!("usb drive: {e}");
        }
        drop(stopped.layer);
        Some(DriveEvent::Stopped(self.remount_after_drive()))
    }

    /// Mounts the card as the device does and says what the check found: the recordings' own repair is the check (a recording the
    /// computer left half-written is patched), a card that cannot be mounted or whose folder cannot be read is `Failed`.
    fn remount_after_drive(&mut self) -> Mount {
        match self.open_checked() {
            Some(true) => Mount::Repaired,
            Some(false) => Mount::Ok,
            None => Mount::Failed,
        }
    }
}
