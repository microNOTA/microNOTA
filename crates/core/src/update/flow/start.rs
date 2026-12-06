// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The conditions of an update's start: `can_start` takes what the caller read (the card, the battery and
//! the supply, what the device is busy with, the second slot, whether the release fits) and names the **first** missing one, in the order of
//! the requirement, for a string-table text (`Strings::cannot_start`). Nothing changes when one is missing. The board has no VBUS sense (docs/hardware.md),
//! so `usb` is the caller's word, `false` where it cannot know.

use super::super::manifest::{Device, Refusal};
use super::card::CardOffer;
use crate::battery::BatteryReading;
use crate::params::{P_UPD_BAT, P_UPD_ROOM};

/// What the device is doing that comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    Idle,
    Recording,
    Playing,
}

/// What the caller knows when the owner asks for an update.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    /// Free bytes of the mounted, readable card; `None` without one.
    pub card_free: Option<u64>,
    pub battery: BatteryReading,
    /// Running on USB power (the battery is then not the limit).
    pub usb: bool,
    pub busy: Busy,
    /// `ota_1` holds the updater: a device installed before the updater existed has no second slot.
    pub updater_slot: bool,
}

/// The first condition that is not met, in the order the owner is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// No card, or one that cannot be read.
    Card,
    /// Less than `P_UPD_ROOM` free.
    Room,
    /// Under `P_UPD_BAT` on battery power (or no reading at all: the update does not guess).
    Battery,
    Recording,
    Playing,
    /// No second slot: one USB install is needed.
    Slot,
    /// The release does not install on this device (board, chip, the updater's version, the data generation).
    Fit(Refusal),
}

/// `Ok` when an update may start; `fit` is whether the release installs here (`Manifest::fit`, `CardOffer::fit`).
pub fn can_start(facts: &Facts, fit: Result<(), Refusal>) -> Result<(), Missing> {
    match facts.card_free {
        None => return Err(Missing::Card),
        Some(free) if free < P_UPD_ROOM.get() => return Err(Missing::Room),
        Some(_) => {}
    }
    if !facts.usb && facts.battery.percent().is_none_or(|p| p < P_UPD_BAT) {
        return Err(Missing::Battery);
    }
    match facts.busy {
        Busy::Idle => {}
        Busy::Recording => return Err(Missing::Recording),
        Busy::Playing => return Err(Missing::Playing),
    }
    if !facts.updater_slot {
        return Err(Missing::Slot);
    }
    fit.map_err(Missing::Fit)
}

impl CardOffer {
    /// The owner's file against the device now: it was checked at the scan, but the updater's version and the generation are the device's.
    pub fn fit(&self, device: &Device<'_>) -> Result<(), Refusal> {
        if self.min_updater > device.updater {
            Err(Refusal::UpdaterTooOld)
        } else if self.data_gen < device.data_gen {
            Err(Refusal::DataGeneration)
        } else {
            Ok(())
        }
    }
}
