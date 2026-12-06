// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The USB drive's lifecycle in the application end to end in virtual time: a product build starts the drive by itself once setup is done, the lock
//! is open and nothing runs (and when it ends), the drive screen keeps the device awake and touches no card, the recording gesture says "Eject
//! first", the end mounts the card again, reads the lists again, looks for the card file and returns Home, a repaired card says so, a card that
//! cannot be mounted counts as missing, files the computer put in the device's folders are left alone, and a developer build starts only from the
//! `USB DRIVE` row.

mod common;

use common::*;
use nota_core::app::{AgendaStore, DriveCmd, DriveMode, Effect, Mount, Screen, StoreCmd};
use nota_core::lock::input::{Pattern, Pin, Symbol};
use nota_core::lock::policy::{LockRecord, Wipe, SALT_LEN};
use nota_core::ports::Settings as _;
use nota_core::usbdrive::End;
use nota_core::view::{MemoCount, SettingKey, SettingsLevel, ToastKind, ViewModel};
use nota_core::Button;
use nota_sim::{card_with, home, ms, World};
use nota_storage::Vfs;

const GIB: u64 = 1 << 30;

/// Three memos, the drive offered as `mode`, set up (the stored mark) or not, started and settled.
fn device_with(mode: Option<DriveMode>, set_up: bool) -> World {
    let card = card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ]);
    let mut boot = boot(true, false);
    boot.ui_settings.advanced = true;
    let mut world = World::new(boot, Some(card));
    world.net.in_range = vec![home()];
    world.update_run = Some(nota_core::update::version::Version::new(0, 1, 0));
    world.drive.mode = mode;
    if set_up {
        world.settings.clone().set_setup_done().expect("the mark");
    }
    world.start();
    world.run_for(ms(3_000));
    world
}

fn product() -> World {
    device_with(Some(DriveMode::Automatic), true)
}

fn drive_commands(world: &World) -> Vec<DriveCmd> {
    world
        .asked()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Drive(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

fn started(mut world: World) -> World {
    world.drive_host();
    world.run_for(ms(1_000));
    world
}

fn memos(world: &World) -> MemoCount {
    match last_frame(world) {
        ViewModel::Home(view) => view.memos,
        other => panic!("expected Home, got {other:?}"),
    }
}

fn eject_and_settle(world: &mut World, end: End) {
    world.drive_end(end);
    world.run_for(ms(1_500));
}

#[test]
fn a_computer_starts_the_drive_of_an_idle_set_up_product_build_and_the_screen_stays() {
    let mut world = started(product());
    assert_eq!(drive_commands(&world), [DriveCmd::Start]);
    assert_eq!(world.app.screen(), Screen::Drive);
    match last_frame(&world) {
        ViewModel::Drive(view) => {
            assert_eq!(view.total, 8 * GIB);
            assert_eq!(view.free, world.card().free_bytes());
            assert!(!view.encrypted);
        }
        other => panic!("expected the drive screen, got {other:?}"),
    }
    // awake on the computer's power, no sleep and no card access, however long it runs
    world.run_for(ms(10 * 60_000));
    assert!(world.sleeps.is_empty(), "{:?}", world.sleeps);
    assert_eq!(world.app.screen(), Screen::Drive);
    assert_eq!(world.drive.store_touched, 0);
    assert!(world.app.drive_active());
}

#[test]
fn a_charger_or_a_device_not_set_up_starts_nothing() {
    let mut world = product();
    world.run_for(ms(5_000));
    assert!(drive_commands(&world).is_empty(), "no computer, no drive");
    assert_eq!(world.app.screen(), Screen::Home);

    let world = started(device_with(Some(DriveMode::Automatic), false));
    assert!(drive_commands(&world).is_empty(), "set up first");
    assert_eq!(world.app.screen(), Screen::Home);

    let world = started(device_with(None, true));
    assert!(drive_commands(&world).is_empty(), "a build without a drive");
}

fn locked_world() -> World {
    let record = LockRecord::setup(
        &Pattern::new(&[Symbol::A, Symbol::Both, Symbol::B, Symbol::B]),
        [7; SALT_LEN],
        &Pin::new(&[1, 3, 3, 7]).expect("a pin"),
        [9; SALT_LEN],
        Wipe::OFF,
        false,
    )
    .expect("a lock");
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(true, false), Some(card));
    world.lock = Some(record.to_raw());
    world.drive.mode = Some(DriveMode::Automatic);
    world.settings.clone().set_setup_done().expect("the mark");
    world.start();
    world.run_for(ms(3_000));
    world
}

#[test]
fn a_locked_device_offers_no_drive() {
    let mut world = locked_world();
    world.drive_host();
    world.run_for(ms(5_000));
    assert!(drive_commands(&world).is_empty());
    assert_eq!(world.app.screen(), Screen::Locked);
}

#[test]
fn a_recording_in_progress_holds_the_drive_until_it_ends() {
    let mut world = product();
    start_recording(&mut world);
    world.drive_host();
    world.run_for(ms(3_000));
    assert!(drive_commands(&world).is_empty(), "a recording runs");
    assert_eq!(world.app.screen(), Screen::Recording);
    stop_recording(&mut world);
    world.run_for(ms(3_000));
    assert_eq!(
        drive_commands(&world),
        [DriveCmd::Start],
        "it starts when the recording ends"
    );
    assert_eq!(world.app.screen(), Screen::Drive);
}

#[test]
fn web_mode_holds_the_drive_until_it_ends() {
    let mut world = product();
    combo(&mut world);
    world.run_for(ms(5_000));
    world.drive_host();
    world.run_for(ms(3_000));
    assert!(drive_commands(&world).is_empty(), "web mode runs");
    stop_web(&mut world);
    world.run_for(ms(3_000));
    assert_eq!(drive_commands(&world), [DriveCmd::Start]);
}

#[test]
fn the_recording_gesture_says_eject_first_and_records_nothing() {
    let mut world = started(product());
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Drive);
    assert_eq!(last_toast(&world), Some(ToastKind::EjectFirst));
    assert!(
        !world
            .asked()
            .iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))),
        "no recording"
    );
    // the other presses do nothing: no screen change, no sleep
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Drive);
    assert_eq!(world.drive.store_touched, 0);
}

#[test]
fn an_eject_gives_the_card_back_reads_the_lists_again_and_returns_home() {
    let mut world = started(product());
    // the computer deletes a memo while the card is its own
    world
        .card()
        .clone()
        .remove(nota_core::card_path!("R0000002.WAV"))
        .expect("removed");
    let before = world.asked().len();
    eject_and_settle(&mut world, End::Ejected);

    let after: Vec<Effect> = world.asked().split_off(before);
    let at = |pred: &dyn Fn(&Effect) -> bool| after.iter().position(pred);
    let stop = at(&|e| matches!(e, Effect::Drive(DriveCmd::Stop(End::Ejected)))).expect("a stop");
    let load = at(&|e| matches!(e, Effect::Store(StoreCmd::LoadList { .. }))).expect("a list read");
    let scan = at(&|e| matches!(e, Effect::UpdateScan(_))).expect("the card file looked for");
    assert!(stop < load && load < scan, "{after:?}");
    assert!(
        after
            .iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::Agenda(AgendaStore::Load)))),
        "the agenda is read again: the computer may have changed its files"
    );
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(!world.app.drive_active());
    assert_eq!(
        memos(&world),
        MemoCount::Count(2),
        "the memo deleted on the computer is gone"
    );
    assert_eq!(world.drive.stops, [End::Ejected]);
    assert!(last_toast(&world).is_none());
}

#[test]
fn a_pulled_cable_ends_the_same_way() {
    let mut world = started(product());
    eject_and_settle(&mut world, End::Unplugged);
    assert_eq!(world.drive.stops, [End::Unplugged]);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(memos(&world), MemoCount::Count(3));
}

#[test]
fn the_computer_that_stays_does_not_start_the_drive_again_until_it_is_seen_again() {
    let mut world = started(product());
    eject_and_settle(&mut world, End::Ejected);
    world.run_for(ms(8_000));
    assert_eq!(world.drive.starts, 1, "one start, nothing more");
    world.drive_host();
    world.run_for(ms(1_000));
    assert_eq!(world.drive.starts, 2, "a new computer, a new drive");
}

#[test]
fn a_repaired_card_says_so_after_the_list_and_an_unmountable_one_counts_as_missing() {
    let mut world = started(product());
    world.drive.mount = Mount::Repaired;
    eject_and_settle(&mut world, End::Unplugged);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(last_toast(&world), Some(ToastKind::CardRepaired));
    assert_eq!(memos(&world), MemoCount::Count(3));

    let mut world = started(product());
    world.drive.mount = Mount::Failed;
    eject_and_settle(&mut world, End::Unplugged);
    assert!(world.app.drive_mount_failed());
    // the card counts as missing and the owner is offered the format (`unreadable_card.rs` follows it through)
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(memos(&world), MemoCount::NoCard);
}

#[test]
fn a_start_the_executor_refuses_returns_where_it_was_and_starts_again_only_for_a_new_computer() {
    let mut world = product();
    world.drive.refuse = true;
    let mut world = started(world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(!world.app.drive_active());
    world.run_for(ms(10_000));
    assert_eq!(world.drive.starts, 1);
}

#[test]
fn an_end_that_comes_before_the_start_was_answered_still_gives_the_card_back() {
    let mut world = product();
    world.drive_host();
    world.run_for(ms(20));
    world.drive_end(End::Unplugged);
    world.run_for(ms(2_000));
    assert_eq!(world.drive.stops, [End::Unplugged]);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(!world.app.drive_active());
}

#[test]
fn files_the_computer_put_in_the_devices_folders_are_left_alone() {
    let mut world = started(product());
    let odd: [(&str, &[u8]); 8] = [
        (nota_core::card_path!("R0000009.WAV"), b"not a wave file"),
        (
            nota_core::card_path!("R0000010.TXS"),
            &[0xff, 0xfe, 0, 1, 2],
        ),
        (nota_core::card_path!("NOTES.TXT"), b"my notes"),
        (nota_core::card_path!("DATA/AGENDA.JNL.BAK"), b"{ torn"),
        (nota_core::card_path!("DATA/JUNK.BIN"), &[0; 33]),
        (nota_core::card_path!("CONN/C1.XYZ"), b"???"),
        (nota_core::card_path!("LOG/JUNK.LOG"), b"x"),
        ("PHOTOS/IMG_0001.JPG", &[0xff, 0xd8, 0xff]),
    ];
    for (path, bytes) in odd {
        world.card().put(path, bytes);
    }
    eject_and_settle(&mut world, End::Ejected);
    assert_eq!(
        world.app.screen(),
        Screen::Home,
        "the device did not stop on them"
    );
    assert!(matches!(memos(&world), MemoCount::Count(n) if n >= 3));
    for (path, bytes) in odd {
        assert_eq!(
            world.card().contents(path).as_deref(),
            Some(bytes),
            "{path}"
        );
    }
    // and it goes on: a memo can be recorded afterwards
    start_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Recording);
}

#[test]
fn a_developer_build_ignores_the_computer_and_starts_from_the_row() {
    let mut world = device_with(Some(DriveMode::Row), true);
    world.drive_host();
    world.run_for(ms(3_000));
    assert!(drive_commands(&world).is_empty(), "the console stays");

    open_settings(&mut world);
    to_row(&mut world, SettingKey::Menu(SettingsLevel::Advanced));
    long(&mut world, Button::B);
    to_row(&mut world, SettingKey::UsbDrive);
    long(&mut world, Button::B);
    world.run_for(ms(1_000));
    assert_eq!(drive_commands(&world), [DriveCmd::Start]);
    assert_eq!(world.app.screen(), Screen::Drive);
    eject_and_settle(&mut world, End::Ejected);
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn a_product_build_has_no_usb_drive_row() {
    let mut world = product();
    open_settings(&mut world);
    to_row(&mut world, SettingKey::Menu(SettingsLevel::Advanced));
    long(&mut world, Button::B);
    match last_frame(&world) {
        ViewModel::Settings(view) => {
            assert!(view.rows.iter().all(|row| row.key != SettingKey::UsbDrive));
        }
        other => panic!("expected Settings, got {other:?}"),
    }
}

/// Moves the cursor of the Settings level on show to `key` with B short (it wraps).
fn to_row(world: &mut World, key: SettingKey) {
    for _ in 0..30 {
        match last_frame(world) {
            ViewModel::Settings(view) => {
                if view.rows[view.cursor].key == key {
                    return;
                }
            }
            other => panic!("expected Settings, got {other:?}"),
        }
        short(world, Button::B);
    }
    panic!("{key:?} not reached");
}
