// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The conditions of an update's start are checked in the order of the requirement and the first
//! missing one is named, whatever else is missing; the buttons are the update's from the keeping of the old version.

use super::flow::v;
use crate::battery::BatteryReading;
use crate::params::{P_UPD_BAT, P_UPD_ROOM};
use crate::update::flow::card::CardOffer;
use crate::update::flow::ports::Phase;
use crate::update::flow::start::{can_start, Busy, Facts, Missing};
use crate::update::manifest::{Device, Refusal, Relation};

fn battery(percent: u8) -> BatteryReading {
    BatteryReading::new(3_900, percent).expect("a percent")
}

fn fine() -> Facts {
    Facts {
        card_free: Some(P_UPD_ROOM.get() + 1),
        battery: battery(80),
        usb: false,
        busy: Busy::Idle,
        updater_slot: true,
    }
}

#[test]
fn everything_in_order_starts() {
    assert_eq!(can_start(&fine(), Ok(())), Ok(()));
}

#[test]
fn each_condition_alone_is_named() {
    let cases: [(Facts, Result<(), Refusal>, Missing); 8] = [
        (
            Facts {
                card_free: None,
                ..fine()
            },
            Ok(()),
            Missing::Card,
        ),
        (
            Facts {
                card_free: Some(P_UPD_ROOM.get() - 1),
                ..fine()
            },
            Ok(()),
            Missing::Room,
        ),
        (
            Facts {
                battery: battery(P_UPD_BAT - 1),
                ..fine()
            },
            Ok(()),
            Missing::Battery,
        ),
        (
            Facts {
                busy: Busy::Recording,
                ..fine()
            },
            Ok(()),
            Missing::Recording,
        ),
        (
            Facts {
                busy: Busy::Playing,
                ..fine()
            },
            Ok(()),
            Missing::Playing,
        ),
        (
            Facts {
                updater_slot: false,
                ..fine()
            },
            Ok(()),
            Missing::Slot,
        ),
        (fine(), Err(Refusal::Board), Missing::Fit(Refusal::Board)),
        (
            fine(),
            Err(Refusal::UpdaterTooOld),
            Missing::Fit(Refusal::UpdaterTooOld),
        ),
    ];
    for (facts, fit, want) in cases {
        assert_eq!(can_start(&facts, fit), Err(want), "{facts:?}");
    }
}

/// The requirement's order: the card, its room, the battery, the busy device, the second slot, the fit; with every subset of them missing
/// at once, the earliest of the subset is the one named.
#[test]
fn the_first_missing_condition_is_named_whatever_else_is_missing() {
    let order = [
        Missing::Card,
        Missing::Room,
        Missing::Battery,
        Missing::Recording,
        Missing::Slot,
        Missing::Fit(Refusal::Chip),
    ];
    for subset in 1u32..(1 << order.len()) {
        let has = |bit: usize| subset & (1 << bit) != 0;
        let mut facts = fine();
        if has(1) {
            facts.card_free = Some(0);
        }
        if has(0) {
            facts.card_free = None;
        }
        if has(2) {
            facts.battery = BatteryReading::none();
        }
        if has(3) {
            facts.busy = Busy::Recording;
        }
        if has(4) {
            facts.updater_slot = false;
        }
        let fit = if has(5) { Err(Refusal::Chip) } else { Ok(()) };
        let first = (0..order.len()).find(|bit| has(*bit)).map(|bit| order[bit]);
        assert_eq!(
            can_start(&facts, fit).err(),
            first,
            "subset {subset:#08b}: {facts:?}"
        );
    }
}

#[test]
fn recording_is_named_before_playing_is_possible_and_both_before_the_slot() {
    let busy = |busy| Facts {
        busy,
        updater_slot: false,
        ..fine()
    };
    assert_eq!(
        can_start(&busy(Busy::Recording), Ok(())),
        Err(Missing::Recording)
    );
    assert_eq!(
        can_start(&busy(Busy::Playing), Ok(())),
        Err(Missing::Playing)
    );
}

#[test]
fn the_room_and_the_battery_are_floors_not_ceilings() {
    let at = |free, percent| Facts {
        card_free: Some(free),
        battery: battery(percent),
        ..fine()
    };
    assert_eq!(
        can_start(&at(P_UPD_ROOM.get(), P_UPD_BAT), Ok(())),
        Ok(()),
        "exactly the limits is enough"
    );
    assert_eq!(
        can_start(&at(P_UPD_ROOM.get() - 1, 100), Ok(())),
        Err(Missing::Room)
    );
    assert_eq!(
        can_start(&at(u64::MAX, P_UPD_BAT - 1), Ok(())),
        Err(Missing::Battery)
    );
}

#[test]
fn usb_power_stands_in_for_the_battery_but_for_nothing_else() {
    let low = Facts {
        battery: battery(2),
        usb: true,
        ..fine()
    };
    assert_eq!(can_start(&low, Ok(())), Ok(()));
    let unknown = Facts {
        battery: BatteryReading::none(),
        usb: true,
        ..fine()
    };
    assert_eq!(can_start(&unknown, Ok(())), Ok(()));
    let on_battery = Facts {
        usb: false,
        ..unknown
    };
    assert_eq!(
        can_start(&on_battery, Ok(())),
        Err(Missing::Battery),
        "no reading on battery power is no permission"
    );
    let no_card = Facts {
        card_free: None,
        ..low
    };
    assert_eq!(can_start(&no_card, Ok(())), Err(Missing::Card));
}

fn offer(min_updater: u32, data_gen: u32) -> CardOffer {
    CardOffer {
        version: v("0.2.0"),
        data_gen,
        min_updater,
        sha256: [1; 32],
        relation: Relation::Newer,
        failed: false,
    }
}

#[test]
fn a_card_file_fits_when_the_updater_and_the_data_generation_do() {
    let device = Device::this(2, 3);
    assert_eq!(offer(2, 3).fit(&device), Ok(()));
    assert_eq!(offer(3, 3).fit(&device), Err(Refusal::UpdaterTooOld));
    assert_eq!(offer(2, 2).fit(&device), Err(Refusal::DataGeneration));
    assert_eq!(offer(1, 9).fit(&device), Ok(()));
}

#[test]
fn only_the_keeping_the_handing_over_and_the_trial_own_the_buttons() {
    let owns = |phase: Phase| phase.owns_buttons();
    assert!(!owns(Phase::Idle));
    assert!(!owns(Phase::Downloading), "the recording gesture must pass");
    assert!(!owns(Phase::Checking));
    assert!(owns(Phase::Keeping));
    assert!(owns(Phase::HandingOver));
    assert!(owns(Phase::Trial));
}
