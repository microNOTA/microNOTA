// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The wake path behind the device lock end to end in virtual time: after a wake a device with a lock stays on the lock screen (Standby drawn as the
//! lock, the lock mark changes once, no press drawn), a right pattern opens Home, two wrong ones bring the combination lock (which stays after a
//! restart), three wrong PINs are free and the fourth starts a wait shown once while the device sleeps with no timer; the counter is written before
//! an entry is checked; a hold of A records without the lock and the memos stay behind it; a reminder rings and hides its title unless `TITLES` is on
//! and no entry failed; web mode, setup mode and the settings are not reachable before an unlock.

mod common;

use common::org::{org_device, reminded, reminder_utc, seed, task_op, MONDAY};
use common::*;
use nota_core::app::{Effect, LockCmd, Screen};
use nota_core::auth::PasswordHash;
use nota_core::lock::input::{Pattern, Pin, Symbol};
use nota_core::lock::policy::{LockRecord, Raw, Wipe, SALT_LEN};
use nota_core::lock::setup::Note;
use nota_core::params::{K_AUTH_SALT, P_DLOCK_PATTERN_TRIES, P_HOLD, P_SLEEP_LIST};
use nota_core::sleep::SleepReason;
use nota_core::view::{LockCard, LockMark, SettingKey, SettingsLevel, ViewModel};
use nota_core::{Button, Millis, UnixSecs};
use nota_sim::{card_with, ms, Script, World};
use nota_storage::Persistence;

const FOUR: [Symbol; 4] = [Symbol::A, Symbol::Both, Symbol::B, Symbol::B];
const WRONG: [Symbol; 4] = [Symbol::B, Symbol::B, Symbol::A, Symbol::Both];
const PIN: [u8; 4] = [1, 3, 3, 7];
const WRONG_PIN: [u8; 4] = [2, 4, 6, 8];
const T0: i64 = 1_760_000_000;

fn record(titles: bool, wipe: Wipe) -> LockRecord {
    LockRecord::setup(
        &Pattern::new(&FOUR),
        [7; SALT_LEN],
        &Pin::new(&PIN).expect("a pin"),
        [9; SALT_LEN],
        wipe,
        titles,
    )
    .expect("a lock")
}

/// A set-up device with the lock on, asleep: a chord wake of it is `wake`.
fn asleep(raw: Raw) -> World {
    let card = card_with(&[(1, recording_bytes(30)), (2, recording_bytes(30))]);
    let mut world = World::new(boot(true, false), Some(card));
    world.lock = Some(raw);
    world
}

fn started(mut world: World) -> World {
    world.start();
    world.run_for(ms(1_000));
    world
}

/// The device after a short-chord wake, the wake press let go.
fn woken(from: &World, utc_after: i64) -> World {
    let mut world = from.wake(Persistence::Written);
    world.utc_at_boot = Some(UnixSecs::new(T0 + utc_after));
    let mut world = started(world);
    world.play(&Script::new().up(Button::A));
    world.run_for(ms(300));
    world
}

fn card_of(world: &World) -> LockCard {
    match last_frame(world) {
        ViewModel::Lock(view) => view.card,
        other => panic!("expected the lock screen, got {other:?}"),
    }
}

fn mark_of(world: &World) -> LockMark {
    match card_of(world) {
        LockCard::Screen { mark, .. } => mark,
        other => panic!("expected Standby as the lock, got {other:?}"),
    }
}

fn raw(world: &World) -> Raw {
    world.lock.clone().expect("the lock's keys")
}

fn fails(world: &World) -> u8 {
    raw(world).fail.unwrap_or(0)
}

fn symbol(world: &mut World, s: Symbol) {
    let script = match s {
        Symbol::A => Script::new().down(Button::A).wait(ms(100)).up(Button::A),
        Symbol::B => Script::new().down(Button::B).wait(ms(100)).up(Button::B),
        Symbol::Both => Script::new()
            .down(Button::A)
            .wait(ms(20))
            .down(Button::B)
            .wait(ms(100))
            .up(Button::A)
            .up(Button::B),
    };
    world.play(&script);
    world.run_for(ms(300));
}

fn pattern(world: &mut World, symbols: &[Symbol]) {
    for s in symbols {
        symbol(world, *s);
    }
}

fn long_chord(world: &mut World) {
    world.play(
        &Script::new()
            .down(Button::A)
            .wait(ms(20))
            .down(Button::B)
            .wait(ms(P_HOLD.get() + 200))
            .up(Button::A)
            .up(Button::B),
    );
    world.run_for(ms(1_200));
}

/// A PIN of four digits on the wheels (B turns one more) and the long chord.
fn pin(world: &mut World, digits: [u8; 4]) {
    for (i, digit) in digits.iter().enumerate() {
        for _ in 0..*digit {
            symbol(world, Symbol::B);
        }
        if i + 1 < digits.len() {
            symbol(world, Symbol::Both);
        }
    }
    long_chord(world);
}

fn lock_asked(world: &World) -> Vec<LockCmd> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Lock(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

/// Seconds of the world's own clock since its boot, as the clock chip counts them.
fn secs(world: &World) -> i64 {
    (world.now().get() / 1000) as i64
}

fn shows_content(frame: &ViewModel) -> bool {
    !matches!(
        frame,
        ViewModel::Lock(_) | ViewModel::Recording(_) | ViewModel::Reminder(_)
    )
}

/// The lock with the counter at `fail` already.
fn with_fails(fail: u8) -> Raw {
    let mut raw = record(false, Wipe::OFF).to_raw();
    raw.fail = Some(fail);
    raw
}

// --- The lock screen ---------------------------------------------------------------------------------

#[test]
fn a_wake_stays_on_the_lock_screen_and_the_mark_changes_once() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let world = woken(&base, 0);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(
        !world.frames.items().iter().any(shows_content),
        "nothing of the device is drawn: {:?}",
        world.frames.items()
    );
    assert_eq!(mark_of(&world), LockMark::Ready, "the device takes presses");
    assert_eq!(world.frames.len(), 1, "one refresh for the mark");
    let LockCard::Screen { hidden, .. } = card_of(&world) else {
        panic!("a lock screen");
    };
    assert!(hidden, "TITLES is off");
}

#[test]
fn presses_are_blind_and_a_right_pattern_opens_home() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    let frames = world.frames.len();
    pattern(&mut world, &FOUR[..3]);
    assert_eq!(world.frames.len(), frames, "no press is drawn");
    assert_eq!(world.app.screen(), Screen::Locked);
    symbol(&mut world, FOUR[3]);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(fails(&world), 0, "a right entry clears the counter");
}

#[test]
fn the_counter_is_written_before_the_entry_is_checked_and_a_failed_write_checks_nothing() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    let before = world.asked().len();
    pattern(&mut world, &FOUR);
    let writes = lock_asked(&world);
    assert!(
        matches!(&writes[0], LockCmd::Write(w) if w.fail == Some(1)),
        "the first write counts the try: {writes:?}"
    );
    let asked = world.asked();
    let write = asked[before..]
        .iter()
        .position(|e| matches!(e, Effect::Lock(LockCmd::Write(_))))
        .expect("a write");
    let home = asked[before..]
        .iter()
        .rposition(|e| *e == Effect::Render)
        .expect("a frame");
    assert!(write < home, "the write goes out before Home is drawn");

    // a write that fails: the right pattern is not accepted (fail closed)
    let mut closed = woken(&base, 0);
    closed.lock_write_fails = true;
    pattern(&mut closed, &FOUR);
    assert_eq!(closed.app.screen(), Screen::Locked);
    assert_eq!(mark_of(&closed), LockMark::Wrong);
}

#[test]
fn a_wrong_pattern_says_so_two_bring_the_combination_lock_and_it_stays_after_a_restart() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    pattern(&mut world, &WRONG);
    assert_eq!(mark_of(&world), LockMark::Wrong);
    assert_eq!(fails(&world), 1);
    pattern(&mut world, &WRONG);
    assert!(
        matches!(card_of(&world), LockCard::Pin { note: None, .. }),
        "{:?}",
        card_of(&world)
    );
    assert_eq!(fails(&world), P_DLOCK_PATTERN_TRIES as u8);
    // the right pattern is no longer taken: the wheels stay
    pattern(&mut world, &FOUR);
    assert!(matches!(card_of(&world), LockCard::Pin { .. }));
    assert_eq!(
        fails(&world),
        P_DLOCK_PATTERN_TRIES as u8,
        "nothing was counted"
    );

    // a restart: the combination lock is the first frame
    let again = woken(&world, 60);
    assert!(matches!(card_of(&again), LockCard::Pin { .. }));
    assert_eq!(again.frames.len(), 1);
}

#[test]
fn the_long_chord_asks_for_the_pin_and_gives_the_pattern_s_tries_up() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    long_chord(&mut world);
    assert!(matches!(card_of(&world), LockCard::Pin { .. }));
    assert_eq!(fails(&world), P_DLOCK_PATTERN_TRIES as u8);
    pin(&mut world, PIN);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(fails(&world), 0);
}

#[test]
fn three_wrong_pins_are_free_the_fourth_starts_a_wait_shown_once_while_the_device_sleeps() {
    let base = asleep(with_fails(2));
    let mut world = woken(&base, 0);
    for _ in 0..3 {
        pin(&mut world, WRONG_PIN);
        assert!(
            matches!(
                card_of(&world),
                LockCard::Pin {
                    note: Some(Note::Wrong),
                    ..
                }
            ),
            "{:?}",
            card_of(&world)
        );
        assert!(world.sleeps.is_empty());
    }
    assert_eq!(fails(&world), 5);
    pin(&mut world, WRONG_PIN);
    match card_of(&world) {
        LockCard::Wait { left, failures } => {
            assert_eq!(left, Millis::from_secs(60));
            assert_eq!(failures, 6);
        }
        other => panic!("the wait: {other:?}"),
    }
    assert_eq!(world.sleeps.last().map(|s| s.1), Some(SleepReason::Locked));
    let failed_at = secs(&world);
    let frames = world.frames.len();
    world.run_for(ms(3_600_000));
    assert_eq!(
        world.frames.len(),
        frames,
        "no refresh, no timer while it waits"
    );
    assert_eq!(world.app.next_deadline(), None);
    assert_ne!(
        raw(&world).until,
        Some(0),
        "the wait is stored as a clock time"
    );

    // a button wake during the wait shows it again and sleeps again
    let mut during = woken(&world, failed_at + 30);
    match card_of(&during) {
        LockCard::Wait { left, .. } => assert!(left <= Millis::from_secs(31), "{left:?}"),
        other => panic!("the wait again: {other:?}"),
    }
    assert_eq!(during.sleeps.last().map(|s| s.1), Some(SleepReason::Locked));
    during.run_for(ms(60_000));
    assert_eq!(during.frames.len(), 1);

    // after it the combination lock comes back; a right PIN opens Home and resets the counter
    let mut after = woken(&world, failed_at + 90);
    assert!(matches!(card_of(&after), LockCard::Pin { .. }));
    pin(&mut after, PIN);
    assert_eq!(after.app.screen(), Screen::Home);
    assert_eq!(fails(&after), 0);
    assert_eq!(raw(&after).until, Some(0));
}

#[test]
fn a_clock_that_is_not_set_means_the_full_wait_again() {
    let mut base = asleep(with_fails(6));
    base.lock = Some({
        let mut r = with_fails(6);
        r.until = Some((T0 + 5) as u32);
        r
    });
    let mut info = boot(true, false);
    info.clock = nota_core::ClockState::NotSet;
    let mut world = World::new(info, Some(card_with(&[(1, recording_bytes(30))])));
    world.lock = base.lock.take();
    let world = started(world);
    match card_of(&world) {
        LockCard::Wait { left, .. } => assert_eq!(left, Millis::from_secs(60)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn tries_left_show_from_the_ninth_failure_while_the_wipe_is_on_and_the_twelfth_wipes() {
    let mut raw = record(false, Wipe::at(12).expect("a wipe")).to_raw();
    raw.fail = Some(8);
    // the wait of the eighth failure is over
    raw.until = Some((T0 - 1) as u32);
    let mut world = woken(&asleep(raw), 0);
    // failure 9 starts a wait of an hour: the next wake after it
    pin(&mut world, WRONG_PIN);
    let mut failed_at = secs(&world);
    for failure in 9..12 {
        let at = failed_at + 3_700;
        world = woken(&world, at);
        match card_of(&world) {
            LockCard::Pin {
                note: Some(Note::TriesLeft(n)),
                ..
            } => {
                assert_eq!(n, 12 - failure, "failure {failure}");
            }
            other => panic!("tries left: {other:?}"),
        }
        pin(&mut world, WRONG_PIN);
        failed_at = at + secs(&world);
    }
    assert!(
        world
            .asked()
            .contains(&Effect::Reset(nota_core::boot::ResetScope::DeviceAndCard)),
        "the twelfth failure asks for the reset of the device and the card"
    );
}

// --- Recording while locked -------------------------------------------------------------------------

#[test]
fn a_hold_of_a_on_the_lock_screen_records_and_the_memos_stay_behind_the_lock() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    world.press(Button::A, ms(700));
    world.run_for(ms(1_300));
    assert_eq!(world.app.screen(), Screen::Recording);
    world.run_for(ms(3_000));
    stop_recording(&mut world);
    assert_eq!(
        world.app.screen(),
        Screen::Locked,
        "back to the lock screen"
    );
    assert!(
        !world.frames.items().iter().any(shows_content),
        "no frame shows what the device holds: {:?}",
        world.frames.items()
    );
    assert_eq!(fails(&world), 0, "recording is no entry");
    assert_eq!(
        world.app.list().len(),
        3,
        "the new memo is in the list behind the lock"
    );
}

#[test]
fn a_hold_of_a_through_the_wake_records_without_the_lock_and_the_device_sleeps_after() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = base.wake_to_record(Persistence::Written);
    world.start();
    world.run_for(ms(1_500));
    assert_eq!(world.app.screen(), Screen::Recording);
    world.play(&Script::new().up(Button::A));
    world.run_for(ms(3_000));
    stop_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(!world.frames.items().iter().any(shows_content));
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1, "the device sleeps again");
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert!(matches!(
        last_frame(&world),
        ViewModel::Lock(v) if matches!(v.card, LockCard::Screen { mark: LockMark::Asleep, .. })
    ));
}

// --- A reminder while locked ------------------------------------------------------------------------

fn asleep_with_a_reminder(titles: bool, fail: u8) -> World {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(
        &mut card,
        [reminded(
            task_op(1, "Call the dentist", None),
            vec![reminder_utc("2025-10-06", "09:10")],
        )],
    );
    let mut world = org_device(card, MONDAY, true, false);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
    let mut raw = record(titles, Wipe::OFF).to_raw();
    raw.fail = Some(fail);
    world.lock = Some(raw);
    world
}

fn alarm_wake(asleep: &World) -> World {
    let mut world = asleep.wake_alarm(Persistence::Synced, UnixSecs::new(MONDAY + 601));
    world.start();
    world.run_for(ms(1_500));
    world
}

#[test]
fn a_reminder_rings_and_shows_its_title_only_while_titles_is_on_and_no_entry_failed() {
    for (titles, fail, shown) in [(false, 0, false), (true, 1, false), (true, 0, true)] {
        let world = alarm_wake(&asleep_with_a_reminder(titles, fail));
        assert_eq!(world.app.screen(), Screen::Reminder { event: false });
        assert!(
            world
                .tones
                .iter()
                .any(|(_, kind)| *kind == nota_core::params::ToneKind::Reminder),
            "it rings"
        );
        let frame = last_frame(&world);
        match (&frame, shown) {
            (ViewModel::Reminder(view), true) => assert_eq!(view.title, "Call the dentist"),
            (ViewModel::Lock(view), false) => match &view.card {
                LockCard::Reminder(v) => {
                    assert_eq!(v.title, "");
                    assert!(v.at.is_some(), "its time stays");
                }
                other => panic!("{other:?}"),
            },
            other => panic!("titles {titles}, fails {fail}: {other:?}"),
        }
    }
}

#[test]
fn after_a_reminder_the_lock_screen_shows_never_home() {
    let mut world = alarm_wake(&asleep_with_a_reminder(false, 0));
    short(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(!world.frames.items().iter().any(shows_content));
}

#[test]
fn the_sleep_frame_shows_a_hidden_title_unless_titles_is_on_and_no_entry_failed() {
    for (titles, fail, hidden) in [(false, 0, true), (true, 0, false), (true, 1, true)] {
        let mut world = alarm_wake(&asleep_with_a_reminder(titles, fail));
        world.run_for(ms(2 * P_SLEEP_LIST.get()));
        let ViewModel::Lock(view) = last_frame(&world) else {
            panic!("the sleep frame is the lock screen");
        };
        let LockCard::Screen {
            mark,
            standby,
            hidden: bar,
        } = view.card
        else {
            panic!("Standby as the lock");
        };
        assert_eq!(mark, LockMark::Asleep);
        assert_eq!(bar, hidden, "titles {titles}, fails {fail}");
        let title = standby.next_event.map(|e| match e {
            nota_core::view::NextEvent::Reminder { title, .. }
            | nota_core::view::NextEvent::Event { title, .. } => title,
        });
        assert_eq!(title.as_deref() == Some(""), hidden, "{title:?}");
    }
}

// --- What needs an unlock ---------------------------------------------------------------------------

#[test]
fn the_chords_and_the_settings_do_nothing_before_an_unlock() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    let asked = world.asked().len();
    chord_short(&mut world);
    chord_long(&mut world);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(
        world.asked()[asked..]
            .iter()
            .all(|e| !matches!(e, Effect::Net(_) | Effect::Audio(_))),
        "no web mode, no setup mode: {:?}",
        &world.asked()[asked..]
    );
    assert!(!world.frames.items().iter().any(shows_content));
}

/// The cursor of the Settings level on show to `key`; `false` when the screen is not Settings (a locked device) or has no such row.
fn to_row(world: &mut World, key: SettingKey) -> bool {
    for _ in 0..30 {
        let ViewModel::Settings(view) = last_frame(world) else {
            return false;
        };
        if view.rows[view.cursor].key == key {
            return true;
        }
        short(world, Button::B);
    }
    false
}

/// B long on `PAGE PASSWORD` in `RESET ›`, then YES: the long chord opens Settings, the cursor goes to `RESET ›` and to its row. Stops
/// where the device does not follow (the lock screen takes the presses as its own).
fn ask_to_clear_the_page_password(world: &mut World) {
    chord_long(world);
    world.run_for(ms(4_000));
    if !to_row(world, SettingKey::Menu(SettingsLevel::Reset)) {
        return;
    }
    long(world, Button::B);
    if !to_row(world, SettingKey::ResetPassword) {
        return;
    }
    long(world, Button::B);
    world.run_for(ms(700));
    short(world, Button::A);
}

#[test]
fn the_page_password_cannot_be_cleared_before_an_unlock_and_can_after_it() {
    let hash = PasswordHash::new("correct horse", [3; K_AUTH_SALT], 2).expect("a hash");
    let base = asleep(record(false, Wipe::OFF).to_raw());
    base.settings.clone().with_password_hash(&hash);
    let mut world = woken(&base, 0);
    ask_to_clear_the_page_password(&mut world);
    assert_eq!(world.app.screen(), Screen::Locked, "no way into Settings");
    assert_eq!(world.password_resets, 0);
    assert!(world.settings.stored_pwh().is_some(), "the password stays");
    assert!(!world.frames.items().iter().any(shows_content));
    let mut world = woken(&base, 0);
    pattern(&mut world, &FOUR);
    assert_eq!(world.app.screen(), Screen::Home, "the owner unlocked");
    ask_to_clear_the_page_password(&mut world);
    assert_eq!(world.password_resets, 1);
    assert_eq!(world.settings.stored_pwh(), None, "now it goes");
}

/// B long on `USB FLASH` in `RESET ›`, then YES. Stops where the device does not follow (the lock screen takes the presses as its own).
fn ask_usb_flash(world: &mut World) {
    chord_long(world);
    world.run_for(ms(4_000));
    if !to_row(world, SettingKey::Menu(SettingsLevel::Reset)) {
        return;
    }
    long(world, Button::B);
    if !to_row(world, SettingKey::UsbFlash) {
        return;
    }
    long(world, Button::B);
    world.run_for(ms(700));
    short(world, Button::A);
}

/// The restart into the ROM's download mode is behind the unlock like every other row.
#[test]
fn usb_flash_cannot_be_asked_before_an_unlock_and_can_after_it() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    ask_usb_flash(&mut world);
    assert_eq!(world.app.screen(), Screen::Locked, "no way into Settings");
    assert_eq!(world.download_restarts, 0, "no restart");
    assert!(!world.frames.items().iter().any(shows_content));
    let mut world = woken(&base, 0);
    pattern(&mut world, &FOUR);
    assert_eq!(world.app.screen(), Screen::Home, "the owner unlocked");
    ask_usb_flash(&mut world);
    assert_eq!(world.download_restarts, 1, "now it goes");
    assert_eq!(world.frames.items().last(), Some(&ViewModel::UsbFlash));
}

#[test]
fn a_locked_power_on_without_a_network_starts_no_setup_mode_and_no_tutorial() {
    let mut info = boot(false, true);
    info.ui_settings.tutorial_seen = false;
    let mut world = World::new(info, Some(card_with(&[(1, recording_bytes(30))])));
    world.lock = Some(record(false, Wipe::OFF).to_raw());
    let world = started(world);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(world.asked().iter().all(|e| !matches!(e, Effect::Net(_))));
    assert!(!world.frames.items().iter().any(shows_content));
}

#[test]
fn a_device_without_a_lock_wakes_to_home_as_before() {
    let card = card_with(&[(1, recording_bytes(30))]);
    let base = World::new(boot(true, false), Some(card));
    let world = woken(&base, 0);
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn the_lock_screen_sleeps_after_the_idle_time_on_the_asleep_frame() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert_eq!(mark_of(&world), LockMark::Asleep);
}

// --- The compare off the `app` thread, a damaged record -----------------------------------------------

#[test]
fn the_compare_is_its_own_effect_between_the_counter_and_the_outcome() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    pattern(&mut world, &FOUR);
    let cmds = lock_asked(&world);
    assert!(
        matches!(
            cmds.as_slice(),
            [LockCmd::Write(count), LockCmd::Verify(_), LockCmd::Write(clear)]
                if count.fail == Some(1) && clear.fail == Some(0)
        ),
        "the counter, the compare, then the cleared counter: {cmds:?}"
    );
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn an_entry_is_decided_only_when_the_compare_answers_and_presses_meanwhile_count_for_nothing() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    world.lock_compare_held = true;
    pattern(&mut world, &FOUR);
    assert_eq!(world.app.screen(), Screen::Locked, "no answer, no unlock");
    assert_eq!(fails(&world), 1, "the try is counted before the compare");
    let asked = lock_asked(&world).len();
    pattern(&mut world, &WRONG);
    long_chord(&mut world);
    assert_eq!(
        lock_asked(&world).len(),
        asked,
        "the presses were not taken"
    );
    assert_eq!(fails(&world), 1);
    world.release_compare();
    world.run_for(ms(300));
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(fails(&world), 0);
}

#[test]
fn a_wrong_answer_of_a_held_compare_costs_the_try_and_the_pattern_is_taken_again() {
    let base = asleep(record(false, Wipe::OFF).to_raw());
    let mut world = woken(&base, 0);
    world.lock_compare_held = true;
    pattern(&mut world, &WRONG);
    world.release_compare();
    world.run_for(ms(300));
    assert_eq!(mark_of(&world), LockMark::Wrong);
    assert_eq!(fails(&world), 1);
    world.lock_compare_held = false;
    pattern(&mut world, &FOUR);
    assert_eq!(world.app.screen(), Screen::Home);
}

#[test]
fn a_damaged_record_closes_the_device_and_no_entry_opens_it() {
    let mut damaged = record(false, Wipe::OFF).to_raw();
    damaged.pin = None;
    let base = asleep(damaged);
    let mut world = woken(&base, 0);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(
        matches!(card_of(&world), LockCard::Pin { .. }),
        "the wheels only: {:?}",
        card_of(&world)
    );
    // the owner's own PIN and pattern of the lock that was there
    pin(&mut world, PIN);
    pattern(&mut world, &FOUR);
    long_chord(&mut world);
    pin(&mut world, PIN);
    assert_eq!(world.app.screen(), Screen::Locked);
    assert!(!world.frames.items().iter().any(shows_content));
    // and after a restart it is still closed
    let again = woken(&world, 600);
    assert_eq!(again.app.screen(), Screen::Locked);
}
