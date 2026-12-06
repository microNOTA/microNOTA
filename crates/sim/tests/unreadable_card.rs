// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A card the device cannot read, "Use plain for now", the reset and the wipe with the card key: a plain or foreign card is not touched and counts as
//! missing until a confirmed format or "Use plain for now" (which survives a wake and leaves Home's mark); with encryption off an encrypted card is
//! offered the plain format; a reset with the card destroys the key first, then erases and formats plain, and a cut after any step is finished by the
//! next start; without the card the card stays encrypted and is offered the format afterwards; a card the device cannot read is never wiped; a drive
//! that ends on a card that does not mount offers the format.

mod common;

use common::*;
use nota_core::app::{DriveMode, Effect, Mount, Screen, StoreCmd};
use nota_core::boot::{reset_plan, ResetScope, ResetStep};
use nota_core::cardcrypt::{
    CardFailure, CardFormat, CardJob, CardSecret, CardSetting, SettingWrite, Unreadable,
};
use nota_core::nav::Label;
use nota_core::ports::Settings as _;
use nota_core::usbdrive::End;
use nota_core::view::{MemoCount, ToastKind, ViewModel};
use nota_core::web::{Ticket, WebEvent};
use nota_core::Button;
use nota_sim::{card_with, ms, World};
use nota_storage::{MemVfs, Persistence};

const T: Ticket = Ticket::new(8);

fn secret() -> CardSecret {
    CardSecret::from_bytes([7; 16])
}

fn memos_card() -> MemVfs {
    card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ])
}

/// A set-up device with three memos on its card; `encrypted` turns encryption on in the settings, `case` says what the card in the slot is.
fn device(encrypted: bool, case: Option<Unreadable>) -> World {
    let mut world = World::new(boot(true, false), Some(memos_card()));
    nota_core::ports::Settings::set_setup_done(&mut world.settings.clone()).expect("the mark");
    if encrypted {
        for write in CardSetting::turn_on(secret()) {
            world.card_setting.apply(&write);
        }
        world.card_header = case.is_none();
    }
    world.card_case = case;
    world.start();
    world.run_for(ms(3_000));
    world
}

fn card_jobs(world: &World) -> Vec<CardJob> {
    world
        .asked()
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Store(StoreCmd::Card(job)) => Some(job),
            _ => None,
        })
        .collect()
}

fn memos(world: &World) -> MemoCount {
    match last_frame(world) {
        ViewModel::Home(view) => view.memos,
        other => panic!("expected Home, got {other:?}"),
    }
}

fn home_mark(world: &World) -> bool {
    match last_frame(world) {
        ViewModel::Home(view) => view.plain_card,
        other => panic!("expected Home, got {other:?}"),
    }
}

/// The three memos' audio as the card holds it.
fn memo_files(world: &World) -> Vec<Option<Vec<u8>>> {
    [
        nota_core::card_path!("R0000001.WAV"),
        nota_core::card_path!("R0000002.WAV"),
        nota_core::card_path!("R0000003.WAV"),
    ]
    .map(|path| world.card().contents(path))
    .to_vec()
}

fn labels(world: &World) -> nota_core::nav::Labels {
    world.app.labels()
}

/// YES, past the dialog's guard.
fn yes(world: &mut World) {
    world.run_for(ms(700));
    short(world, Button::A);
    world.run_for(ms(500));
}

/// The page's reset, then the next start (the reset boot) as the executor does it.
fn reset(world: &mut World, scope: ResetScope) {
    world.request(WebEvent::Reset { ticket: T, scope });
    world.run_for(ms(200));
    assert_eq!(world.reset_requested, Some(scope));
}

#[test]
fn a_plain_card_with_encryption_on_is_not_touched_and_counts_as_missing() {
    let mut world = device(true, Some(Unreadable::Plain));
    let before = world.card().snapshot();
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
    assert_eq!(
        labels(&world).b[0],
        Some(Label::Plain),
        "a plain card can be used for now"
    );
    // a long stay and the poll's repeated mounts change nothing on the card
    world.run_for(ms(30_000));
    assert_eq!(world.card().snapshot(), before);
    assert!(card_jobs(&world).is_empty());
    assert_eq!(world.card_erases, 0);
    // BACK: Home counts it as missing and no recording starts on it
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(memos(&world), MemoCount::NoCard);
    world.run_for(ms(12_000));
    assert_eq!(
        world.app.screen(),
        Screen::Home,
        "not opened again for this card"
    );
    assert_eq!(world.card().snapshot(), before);
}

#[test]
fn format_encrypted_erases_the_card_clears_the_plain_choice_and_keeps_the_stored_key() {
    // a card of no known kind, with a plain choice left over from an earlier card
    let mut world = device(true, Some(Unreadable::Unknown));
    world.card_setting.apply(&SettingWrite::Plain(true));
    world.app.set_card_plain_chosen(true);
    short(&mut world, Button::A);
    assert!(matches!(
        last_frame(&world),
        ViewModel::CardDialog(ref view) if view.kind == CardFormat::Encrypted
    ));
    assert_eq!(world.card_erases, 0, "the question comes first");
    yes(&mut world);
    world.run_for(ms(2_000));
    assert_eq!(card_jobs(&world), [CardJob::FormatEncrypted]);
    assert_eq!(world.card_erases, 1);
    assert!(world.card_header);
    assert_eq!(world.card_case, None);
    assert!(!world.card_setting.plain_chosen());
    assert_eq!(
        world.card_setting.secret(),
        Some(&secret()),
        "the key is the one the owner has the code of"
    );
    assert!(world
        .card()
        .contents(nota_core::card_path!("R0000001.WAV"))
        .is_none());
    assert_eq!(
        last_toast(&world),
        Some(ToastKind::CardReady(CardFormat::Encrypted))
    );
    assert_eq!(memos(&world), MemoCount::Count(0));
    assert_ne!(world.app.screen(), Screen::CardNotReadable);
}

#[test]
fn use_plain_keeps_the_files_and_the_choice_survives_a_wake() {
    let mut world = device(true, Some(Unreadable::Plain));
    let before = memo_files(&world);
    short(&mut world, Button::B);
    world.run_for(ms(3_000));
    assert_eq!(card_jobs(&world), [CardJob::UsePlain]);
    assert!(world.card_setting.plain_chosen());
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(memos(&world), MemoCount::Count(3), "the memos are listed");
    assert!(home_mark(&world), "until the owner formats");
    assert_eq!(memo_files(&world), before, "no memo on it was changed");

    // the next wake mounts the plain card with no question
    let mut woken = world.wake(Persistence::Written);
    woken.start();
    woken.run_for(ms(3_000));
    assert_eq!(woken.app.screen(), Screen::Home);
    assert_eq!(memos(&woken), MemoCount::Count(3));
    assert!(home_mark(&woken));
    assert!(card_jobs(&woken).is_empty());
}

#[test]
fn use_plain_that_fails_changes_nothing_and_says_why() {
    let mut world = device(true, Some(Unreadable::Plain));
    world.card_fails = Some(CardFailure::Gone);
    short(&mut world, Button::B);
    world.run_for(ms(1_000));
    assert!(!world.card_setting.plain_chosen());
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
    assert_eq!(
        last_toast(&world),
        Some(ToastKind::CardFailed(CardFailure::Gone))
    );
}

#[test]
fn turning_encryption_off_from_the_page_ends_the_plain_choice() {
    let mut world = device(true, Some(Unreadable::Plain));
    short(&mut world, Button::B);
    world.run_for(ms(3_000));
    assert!(world.card_setting.plain_chosen());
    // the owner turns encryption off on the page: the card is formatted plain and the choice means nothing any more
    world.card_job(CardJob::TurnOff);
    world.run_for(ms(500));
    assert!(!world.card_setting.plain_chosen());
    assert!(!world.card_setting.encrypted());
}

#[test]
fn another_devices_card_offers_only_the_format() {
    let mut world = device(true, Some(Unreadable::AnotherDevice));
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
    assert_eq!(labels(&world).b[0], None, "it cannot be used plain");
    short(&mut world, Button::B);
    world.run_for(ms(500));
    assert!(card_jobs(&world).is_empty());
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
}

#[test]
fn with_encryption_off_an_encrypted_card_is_offered_the_plain_format_or_left() {
    let mut world = device(false, Some(Unreadable::AnotherDevice));
    let before = world.card().snapshot();
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
    assert_eq!(labels(&world).a, [Some(Label::Format), Some(Label::Back)]);
    // leaving it: nothing is written, the card counts as missing
    long(&mut world, Button::A);
    assert_eq!(memos(&world), MemoCount::NoCard);
    assert_eq!(world.card().snapshot(), before);

    // formatting it: the card is erased and formatted plain, empty
    let mut world = device(false, Some(Unreadable::AnotherDevice));
    short(&mut world, Button::A);
    yes(&mut world);
    world.run_for(ms(2_000));
    assert_eq!(card_jobs(&world), [CardJob::TurnOff]);
    assert_eq!(world.card_erases, 1);
    assert!(!world.card_header);
    assert_eq!(
        last_toast(&world),
        Some(ToastKind::CardReady(CardFormat::Plain))
    );
    assert_eq!(memos(&world), MemoCount::Count(0));
}

#[test]
fn a_format_that_cannot_hold_the_layout_says_so() {
    for (why, tag) in [
        (CardFailure::TooSmall, "small"),
        (CardFailure::TooLarge, "large"),
    ] {
        let mut world = device(true, Some(Unreadable::Plain));
        world.card_fails = Some(why);
        short(&mut world, Button::A);
        yes(&mut world);
        world.run_for(ms(2_000));
        assert_eq!(
            last_toast(&world),
            Some(ToastKind::CardFailed(why)),
            "{tag}"
        );
    }
}

// --- the reset and the wipe ----------------------------------------------------------------------

/// The device with encryption on and its encrypted card (a memo on it).
fn encrypted_device() -> World {
    device(true, None)
}

#[test]
fn the_reset_plan_destroys_the_key_before_it_touches_the_card_and_only_with_the_card() {
    let with = reset_plan(Some(ResetScope::DeviceAndCard.code()));
    let at = |step: ResetStep| with.iter().position(|s| *s == step).expect("a step");
    assert!(at(ResetStep::DestroyCardKey) < at(ResetStep::WipeCard));
    assert!(at(ResetStep::WipeCard) < at(ResetStep::EraseSettings));
    let without = reset_plan(Some(ResetScope::Device.code()));
    assert!(!without.contains(&ResetStep::DestroyCardKey));
    assert!(!without.contains(&ResetStep::WipeCard));
}

#[test]
fn a_reset_with_the_card_destroys_the_key_then_erases_and_formats_plain() {
    let mut world = encrypted_device();
    assert!(world.card_setting.encrypted());
    reset(&mut world, ResetScope::DeviceAndCard);

    // cut after the key was destroyed: the card is still encrypted and still holds its files, the request is still stored
    let cut = world.reset_boot(Persistence::Written, Some(2));
    assert_eq!(cut.card_setting.secret(), None, "the key went first");
    assert_eq!(cut.card_erases, 0, "the card was not touched yet");
    assert!(cut.card_header);
    assert_eq!(
        cut.card_case,
        Some(Unreadable::AnotherDevice),
        "nothing reads it now"
    );
    assert!(cut
        .settings
        .clone()
        .reset_request()
        .expect("read")
        .is_some());

    // the next start finishes: the card is erased with its own command and plain, the settings are gone
    let mut done = cut.reset_boot(Persistence::Written, None);
    assert_eq!(done.card_erases, 1);
    assert!(!done.card_header);
    assert_eq!(done.card_case, None);
    assert!(!done.card_setting.encrypted());
    assert!(done.settings.is_blank());
    assert!(done
        .card()
        .contents(nota_core::card_path!("R0000001.WAV"))
        .is_none());
    done.start();
    done.run_for(ms(1_000));
    assert_eq!(done.app.screen(), Screen::Hello);
}

#[test]
fn a_cut_after_any_step_of_the_reset_with_the_card_ends_with_the_key_gone_and_the_card_erased() {
    let steps = reset_plan(Some(ResetScope::DeviceAndCard.code())).len();
    for cut in 0..=steps {
        let mut world = encrypted_device();
        reset(&mut world, ResetScope::DeviceAndCard);
        let partly = world.reset_boot(Persistence::Written, Some(cut));
        let done = partly.reset_boot(Persistence::Written, None);
        assert_eq!(done.card_setting.secret(), None, "cut {cut}");
        assert!(!done.card_header, "cut {cut}");
        assert_eq!(done.card_case, None, "cut {cut}");
        assert!(done.settings.is_blank(), "cut {cut}");
    }
}

#[test]
fn a_reset_without_the_card_leaves_it_encrypted_and_the_next_start_offers_the_format() {
    let mut world = encrypted_device();
    let files = world.card().snapshot();
    reset(&mut world, ResetScope::Device);
    let next = world.reset_boot(Persistence::Written, None);
    assert_eq!(
        next.card_setting.secret(),
        None,
        "the key is in the settings and went with them"
    );
    assert_eq!(next.card().snapshot(), files, "the card was not touched");
    assert_eq!(next.card_erases, 0);
    assert!(next.card_header);
    assert_eq!(next.card_case, Some(Unreadable::AnotherDevice));

    // the new device finds an encrypted card it cannot read: encryption is off, so the format or leaving it is offered
    let mut woken = next.wake(Persistence::Written);
    woken.start();
    woken.run_for(ms(3_000));
    assert_eq!(woken.app.card_unreadable(), Some(Unreadable::AnotherDevice));
    assert!(!woken.app.card_encrypted());
    assert_eq!(woken.card().snapshot(), files, "still untouched");
}

#[test]
fn the_reset_with_the_card_never_wipes_a_card_it_cannot_read() {
    let mut world = device(false, Some(Unreadable::Unknown));
    let before = world.card().snapshot();
    reset(&mut world, ResetScope::DeviceAndCard);
    let next = world.reset_boot(Persistence::Written, None);
    assert_eq!(
        next.card().snapshot(),
        before,
        "a card that is not the device's is left alone"
    );
    assert_eq!(next.card_erases, 0);
    assert_eq!(next.card_case, Some(Unreadable::Unknown));
    assert!(next.settings.is_blank(), "the settings still go");
}

#[test]
fn the_reset_with_the_card_of_a_plain_device_deletes_the_files_without_the_erase_command() {
    let mut world = device(false, None);
    reset(&mut world, ResetScope::DeviceAndCard);
    let next = world.reset_boot(Persistence::Written, None);
    assert_eq!(next.card_erases, 0);
    assert!(next
        .card()
        .contents(nota_core::card_path!("R0000001.WAV"))
        .is_none());
}

// --- the drive -------------------------------------------------------------------------

#[test]
fn a_drive_that_ends_on_a_card_that_does_not_mount_offers_the_format() {
    let mut world = {
        let mut world = World::new(boot(true, false), Some(memos_card()));
        nota_core::ports::Settings::set_setup_done(&mut world.settings.clone()).expect("the mark");
        world.drive.mode = Some(DriveMode::Automatic);
        world.update_run = Some(nota_core::update::version::Version::new(0, 1, 0));
        world.start();
        world.run_for(ms(3_000));
        world
    };
    world.drive_host();
    world.run_for(ms(1_000));
    world.drive.mount = Mount::Failed;
    world.drive_end(End::Unplugged);
    world.run_for(ms(1_500));
    assert!(world.app.drive_mount_failed());
    assert_eq!(world.app.screen(), Screen::CardNotReadable);
    assert_eq!(world.app.card_unreadable(), Some(Unreadable::Unknown));
    // the owner formats it
    short(&mut world, Button::A);
    yes(&mut world);
    world.run_for(ms(2_000));
    assert_eq!(card_jobs(&world), [CardJob::TurnOff]);
    assert_eq!(memos(&world), MemoCount::Count(0));
    assert!(world.app.card_unreadable().is_none());
}
