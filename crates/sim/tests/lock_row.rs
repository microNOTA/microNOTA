// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The `LOCK` row end to end in virtual time: the row is in the tree only after `set_lock`, on = the options card, the pattern twice
//! (each symbol shown), the PIN twice on the wheels (refusals said), `TITLES` and the wipe; change and off need the current pattern
//! or PIN (a wrong one counts a try; the counter is written before the check); the lock's keys go out as `Effect::Lock`; the page's
//! settings carry no lock (the page cannot set, show or clear it).

mod common;

use common::*;
use nota_core::app::{Effect, Event, LockCmd, LockEvent, Screen};
use nota_core::lock::input::{Pattern, Pin, Symbol};
use nota_core::lock::policy::{LockRecord, Raw, Wipe};
use nota_core::lock::setup::{Note, Row, Step};
use nota_core::params::{P_DLOCK_PATTERN_TRIES, P_HOLD};
use nota_core::view::{LockCard, PatternName, PinName, SettingKey, SettingValue, ViewModel};
use nota_core::Button;
use nota_sim::{ms, Script, World};

/// A device on Home that is told about the lock (`raw` as the encrypted settings hold it). A lock that is on closes the device at its
/// start (the wake path): the owner opens it with the pattern, then the application is told the record as `raw` has it (the counter
/// and the wait of the scenario), as the executor holds it after the owner's earlier tries.
fn locked_device(raw: Raw) -> World {
    let card = nota_sim::card_with(&[(1, recording_bytes(30))]);
    let mut world = World::new(boot(true, true), Some(card));
    let on = raw.pat.is_some();
    let mut opening = raw.clone();
    if on {
        (opening.fail, opening.until) = (Some(0), Some(0));
    }
    world.lock = Some(opening);
    world.start();
    world.run_for(ms(1_000));
    if on {
        pattern(&mut world, &FOUR);
        assert_eq!(
            world.app.screen(),
            Screen::Home,
            "the owner opened the lock"
        );
        world
            .app
            .set_lock(LockRecord::from_raw(&raw).ok().flatten());
        world.lock = Some(raw);
    }
    world
}

fn lock_card(world: &World) -> LockCard {
    match last_frame(world) {
        ViewModel::Lock(view) => view.card,
        other => panic!("expected the LOCK screen, got {other:?}"),
    }
}

/// The keys of the Settings level on show.
fn rows(world: &World) -> Vec<SettingKey> {
    match last_frame(world) {
        ViewModel::Settings(view) => view.rows.iter().map(|r| r.key).collect(),
        other => panic!("expected Settings, got {other:?}"),
    }
}

/// Settings opened and the cursor on `LOCK`; B long is the next call.
fn on_lock_row(world: &mut World) {
    open_settings(world);
    world.run_for(ms(4_000));
    let row = rows(world)
        .iter()
        .position(|k| *k == SettingKey::Lock)
        .expect("LOCK is in the tree");
    for _ in 0..row {
        short(world, Button::B);
    }
}

fn open_lock(world: &mut World) {
    on_lock_row(world);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Lock);
}

/// One press of a pattern: A, B or both together, short.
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

/// The long chord (confirms the PIN, asks for it on the current pattern).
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

/// The active wheel turned to `digit` (A one less, B one more).
fn wheel_to(world: &mut World, from: u8, digit: u8) {
    for _ in 0..(digit + 10 - from) % 10 {
        symbol(world, Symbol::B);
    }
}

/// A PIN of four digits on the wheels and the long chord.
fn pin(world: &mut World, digits: [u8; 4]) {
    let mut at = 0;
    for (i, digit) in digits.iter().enumerate() {
        wheel_to(world, at, *digit);
        at = 0;
        if i + 1 < digits.len() {
            symbol(world, Symbol::Both);
        }
    }
    long_chord(world);
}

const FOUR: [Symbol; 4] = [Symbol::A, Symbol::Both, Symbol::B, Symbol::B];
const PIN: [u8; 4] = [1, 3, 3, 7];

/// The form's cursor on `row`.
fn form_to(world: &mut World, row: Row) {
    loop {
        match lock_card(world) {
            LockCard::Form { row: at, .. } if at == row => return,
            LockCard::Form { .. } => short(world, Button::B),
            other => panic!("not the form: {other:?}"),
        }
    }
}

/// The whole setup with the defaults: `CONTINUE`, the pattern twice, the PIN twice.
fn set_up(world: &mut World) {
    open_lock(world);
    form_to(world, Row::Next);
    long(world, Button::B);
    pattern(world, &FOUR);
    world.run_for(ms(1_500));
    pattern(world, &FOUR);
    world.run_for(ms(1_500));
    pin(world, PIN);
    pin(world, PIN);
}

fn made(world: &World) -> Vec<LockCmd> {
    world
        .effects
        .entries_snapshot()
        .into_iter()
        .filter_map(|e| match e.item {
            Effect::Lock(cmd @ LockCmd::Make(_)) => Some(cmd),
            _ => None,
        })
        .collect()
}

fn record(world: &World) -> Option<LockRecord> {
    LockRecord::from_raw(world.lock.as_ref().expect("told")).unwrap()
}

#[test]
fn the_row_is_in_the_tree_only_once_the_application_is_told_about_the_lock() {
    let mut world = World::new(boot(true, true), Some(nota_sim::card_with(&[])));
    world.lock = None;
    world.start();
    world.run_for(ms(1_000));
    open_settings(&mut world);
    assert!(!rows(&world).contains(&SettingKey::Lock));
    let mut told = locked_device(Raw::default());
    open_settings(&mut told);
    let keys = rows(&told);
    let at = keys.iter().position(|k| *k == SettingKey::Lock).unwrap();
    assert_eq!(keys[at + 1], SettingKey::Advanced, "before ADVANCED");
    match last_frame(&told) {
        ViewModel::Settings(view) => {
            let row = view
                .rows
                .iter()
                .find(|r| r.key == SettingKey::Lock)
                .unwrap();
            assert_eq!(row.value, SettingValue::Toggle(false));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn turning_the_lock_on_asks_the_options_then_the_pattern_twice_then_the_pin_twice() {
    let mut world = locked_device(Raw::default());
    open_lock(&mut world);
    assert!(matches!(
        lock_card(&world),
        LockCard::Form {
            change: false,
            row: Row::Pattern,
            ..
        }
    ));
    form_to(&mut world, Row::Next);
    long(&mut world, Button::B);
    match lock_card(&world) {
        LockCard::Pattern {
            name: PatternName::New,
            places: 4,
            shown,
            ..
        } => assert!(shown.is_empty()),
        other => panic!("{other:?}"),
    }
    // each symbol is shown while the pattern is set up
    pattern(&mut world, &FOUR[..2]);
    match lock_card(&world) {
        LockCard::Pattern { shown, .. } => assert_eq!(shown, [Symbol::A, Symbol::Both]),
        other => panic!("{other:?}"),
    }
    pattern(&mut world, &FOUR[2..]);
    // the last press stays on show before the second entry
    match lock_card(&world) {
        LockCard::Pattern { shown, .. } => assert_eq!(shown.len(), 4),
        other => panic!("{other:?}"),
    }
    world.run_for(ms(1_500));
    assert!(matches!(
        lock_card(&world),
        LockCard::Pattern {
            name: PatternName::Again,
            ..
        }
    ));
    pattern(&mut world, &FOUR);
    world.run_for(ms(1_500));
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::New,
            ..
        }
    ));
    pin(&mut world, PIN);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::Again,
            ..
        }
    ));
    assert!(
        made(&world).is_empty(),
        "nothing is made before the second PIN"
    );
    pin(&mut world, PIN);
    assert_eq!(made(&world).len(), 1);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(world.app.lock_on(), Some(true));
    let stored = record(&world).expect("stored");
    assert_eq!((stored.pattern_len(), stored.titles()), (4, false));
    assert_eq!(stored.wipe(), Wipe::OFF);
    match last_frame(&world) {
        ViewModel::Settings(view) => {
            let row = view
                .rows
                .iter()
                .find(|r| r.key == SettingKey::Lock)
                .unwrap();
            assert_eq!(row.value, SettingValue::Toggle(true));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_options_set_the_pattern_length_titles_and_the_wipe() {
    let mut world = locked_device(Raw::default());
    open_lock(&mut world);
    // PATTERN 4 -> 5 -> 3
    long(&mut world, Button::B);
    long(&mut world, Button::B);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    short(&mut world, Button::B);
    long(&mut world, Button::B);
    match lock_card(&world) {
        LockCard::Form { options, .. } => {
            assert_eq!(options.n, 3);
            assert!(options.titles);
            assert_eq!(options.wipe.threshold(), Some(12));
        }
        other => panic!("{other:?}"),
    }
    form_to(&mut world, Row::Next);
    long(&mut world, Button::B);
    let three = [Symbol::A, Symbol::B, Symbol::Both];
    pattern(&mut world, &three);
    world.run_for(ms(1_500));
    pattern(&mut world, &three);
    world.run_for(ms(1_500));
    pin(&mut world, PIN);
    pin(&mut world, PIN);
    let stored = record(&world).expect("stored");
    assert_eq!(stored.pattern_len(), 3);
    assert!(stored.titles());
    assert_eq!(stored.wipe().threshold(), Some(12));
}

#[test]
fn a_trivial_pattern_and_a_trivial_pin_are_refused_and_two_entries_that_differ_start_again() {
    let mut world = locked_device(Raw::default());
    open_lock(&mut world);
    form_to(&mut world, Row::Next);
    long(&mut world, Button::B);
    pattern(&mut world, &[Symbol::A; 4]);
    world.run_for(ms(1_500));
    match lock_card(&world) {
        LockCard::Pattern {
            name: PatternName::New,
            note,
            shown,
            ..
        } => {
            assert_eq!(note, Some(Note::Simple));
            assert!(shown.is_empty());
        }
        other => panic!("{other:?}"),
    }
    pattern(&mut world, &[Symbol::A, Symbol::B, Symbol::A, Symbol::B]);
    world.run_for(ms(1_500));
    assert!(matches!(
        lock_card(&world),
        LockCard::Pattern {
            note: Some(Note::Simple),
            ..
        }
    ));
    pattern(&mut world, &FOUR);
    world.run_for(ms(1_500));
    pattern(&mut world, &[Symbol::A, Symbol::A, Symbol::B, Symbol::B]);
    world.run_for(ms(1_500));
    assert!(matches!(
        lock_card(&world),
        LockCard::Pattern {
            name: PatternName::New,
            note: Some(Note::Differs),
            ..
        }
    ));
    pattern(&mut world, &FOUR);
    world.run_for(ms(1_500));
    pattern(&mut world, &FOUR);
    world.run_for(ms(1_500));
    pin(&mut world, [4, 4, 4, 4]);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::New,
            note: Some(Note::Simple),
            ..
        }
    ));
    pin(&mut world, [1, 2, 3, 4]);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            note: Some(Note::Simple),
            ..
        }
    ));
    pin(&mut world, PIN);
    pin(&mut world, [1, 3, 3, 8]);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::New,
            note: Some(Note::Differs),
            ..
        }
    ));
    assert!(made(&world).is_empty());
    assert!(record(&world).is_none());
    // the pattern stays confirmed: the PIN entered twice now makes the lock
    pin(&mut world, PIN);
    pin(&mut world, PIN);
    assert_eq!(made(&world).len(), 1);
    assert_eq!(record(&world).map(|r| r.pattern_len()), Some(4));
}

#[test]
fn a_wrong_entry_that_starts_a_wait_leaves_the_flow_and_the_next_try_finds_the_wait() {
    // five failures stored: the next wrong PIN is the sixth, which starts the first wait
    let mut record = LockRecord::setup(
        &Pattern::new(&FOUR),
        [1; 16],
        &Pin::new(&PIN).unwrap(),
        [2; 16],
        Wipe::OFF,
        false,
    )
    .unwrap()
    .to_raw();
    record.fail = Some(5);
    record.until = Some(1);
    let mut world = locked_device(record);
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::Current,
            ..
        }
    ));
    pin(&mut world, [9, 9, 9, 9]);
    assert_eq!(world.app.screen(), Screen::SETTINGS, "the flow is left");
    let raw = world.lock.clone().unwrap();
    assert_eq!(raw.fail, Some(6));
    assert!(
        raw.until.unwrap_or(0) > 1,
        "the wait is stored as a clock time"
    );
    assert_eq!(world.app.lock_on(), Some(true));
    // asking again meets the wait: nothing is counted, nothing is checked
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    pin(&mut world, PIN);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(world.lock.clone().unwrap().fail, Some(6));
}

#[test]
fn the_wheels_turn_one_less_on_a_and_one_more_on_b_and_wrap() {
    let mut world = locked_device(Raw::default());
    open_lock(&mut world);
    form_to(&mut world, Row::Next);
    long(&mut world, Button::B);
    pattern(&mut world, &FOUR);
    world.run_for(ms(1_500));
    pattern(&mut world, &FOUR);
    world.run_for(ms(1_500));
    symbol(&mut world, Symbol::A);
    let digits = |world: &World| match lock_card(world) {
        LockCard::Pin { digits, active, .. } => (digits, active),
        other => panic!("{other:?}"),
    };
    assert_eq!(digits(&world), ([9, 0, 0, 0], 0));
    symbol(&mut world, Symbol::B);
    symbol(&mut world, Symbol::B);
    assert_eq!(digits(&world), ([1, 0, 0, 0], 0));
    symbol(&mut world, Symbol::Both);
    symbol(&mut world, Symbol::B);
    assert_eq!(digits(&world), ([1, 1, 0, 0], 1));
    for _ in 0..3 {
        symbol(&mut world, Symbol::Both);
    }
    assert_eq!(
        digits(&world).1,
        0,
        "after the last wheel back to the first"
    );
}

#[test]
fn a_hold_of_the_long_chord_in_the_new_pattern_goes_back_to_the_options() {
    let mut world = locked_device(Raw::default());
    open_lock(&mut world);
    form_to(&mut world, Row::Next);
    long(&mut world, Button::B);
    pattern(&mut world, &FOUR[..2]);
    long_chord(&mut world);
    assert!(matches!(lock_card(&world), LockCard::Form { .. }));
    assert_eq!(world.app.screen(), Screen::Lock);
}

#[test]
fn a_lock_that_is_on_asks_its_pattern_before_the_options_and_turns_off() {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pattern {
            name: PatternName::Current,
            places: 4,
            ..
        }
    ));
    // blind: nothing of the entry shows
    pattern(&mut world, &FOUR[..2]);
    match lock_card(&world) {
        LockCard::Pattern { shown, .. } => assert!(shown.is_empty()),
        other => panic!("{other:?}"),
    }
    pattern(&mut world, &FOUR[2..]);
    assert!(matches!(
        lock_card(&world),
        LockCard::Form { change: true, .. }
    ));
    form_to(&mut world, Row::TurnOff);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(world.app.lock_on(), Some(false));
    assert!(record(&world).is_none());
}

#[test]
fn the_counter_is_written_before_the_current_pattern_is_checked_and_cleared_by_a_right_one() {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    let before = world.effects.entries_snapshot().len();
    pattern(&mut world, &FOUR);
    let fresh = world.effects.entries_snapshot();
    let writes: Vec<_> = fresh[before..]
        .iter()
        .filter_map(|e| match &e.item {
            Effect::Lock(LockCmd::Write(w)) => Some(*w),
            _ => None,
        })
        .collect();
    assert_eq!(
        writes.first().and_then(|w| w.fail),
        Some(1),
        "counted first"
    );
    assert_eq!(
        writes.last().and_then(|w| w.fail),
        Some(0),
        "cleared by the right pattern"
    );
    assert_eq!(world.lock.as_ref().and_then(|r| r.fail), Some(0));
}

#[test]
fn a_wrong_current_pattern_costs_a_try_and_the_second_gives_the_wheels() {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    pattern(&mut world, &[Symbol::B, Symbol::B, Symbol::A, Symbol::Both]);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pattern {
            name: PatternName::Current,
            note: Some(Note::Wrong),
            ..
        }
    ));
    assert_eq!(world.lock.as_ref().and_then(|r| r.fail), Some(1));
    pattern(&mut world, &[Symbol::B, Symbol::B, Symbol::A, Symbol::Both]);
    assert_eq!(world.lock.as_ref().and_then(|r| r.fail), Some(2));
    assert_eq!(P_DLOCK_PATTERN_TRIES, 2);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::Current,
            ..
        }
    ));
    pin(&mut world, [9, 9, 9, 9]);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            note: Some(Note::Wrong),
            ..
        }
    ));
    assert_eq!(world.lock.as_ref().and_then(|r| r.fail), Some(3));
    pin(&mut world, PIN);
    assert!(matches!(
        lock_card(&world),
        LockCard::Form { change: true, .. }
    ));
    assert_eq!(world.lock.as_ref().and_then(|r| r.fail), Some(0));
}

#[test]
fn the_long_chord_on_the_current_pattern_asks_for_the_pin_and_gives_the_patterns_tries_up() {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    long_chord(&mut world);
    assert!(matches!(
        lock_card(&world),
        LockCard::Pin {
            name: PinName::Current,
            ..
        }
    ));
    assert_eq!(
        world.lock.as_ref().and_then(|r| r.fail),
        Some(P_DLOCK_PATTERN_TRIES as u8)
    );
    pin(&mut world, PIN);
    assert!(matches!(
        lock_card(&world),
        LockCard::Form { change: true, .. }
    ));
}

#[test]
fn changing_the_lock_sets_a_new_pattern_and_pin() {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    let old = world.lock.clone();
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    pattern(&mut world, &FOUR);
    open_options_and_change(&mut world);
    assert_ne!(world.lock, old);
    let stored = record(&world).unwrap();
    assert!(stored.titles());
}

fn open_options_and_change(world: &mut World) {
    // TITLES on, then CONTINUE with a new pattern and PIN
    short(world, Button::B);
    long(world, Button::B);
    form_to(world, Row::Next);
    long(world, Button::B);
    let new = [Symbol::B, Symbol::B, Symbol::A, Symbol::Both];
    pattern(world, &new);
    world.run_for(ms(1_500));
    pattern(world, &new);
    world.run_for(ms(1_500));
    pin(world, [2, 4, 6, 8]);
    pin(world, [2, 4, 6, 8]);
}

#[test]
fn a_failed_write_of_the_lock_does_not_check_the_entry_and_a_failed_setup_leaves_the_lock_as_it_was(
) {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    world.lock_write_fails = true;
    pattern(&mut world, &FOUR);
    assert!(
        matches!(
            lock_card(&world),
            LockCard::Pattern {
                note: Some(Note::Wrong),
                ..
            }
        ),
        "the right pattern is not accepted when its counter could not be written"
    );
    world.lock_write_fails = false;
    pattern(&mut world, &FOUR);
    assert!(matches!(lock_card(&world), LockCard::Form { .. }));
    world.lock_write_fails = true;
    form_to(&mut world, Row::TurnOff);
    long(&mut world, Button::B);
    assert_eq!(world.app.lock_on(), Some(true));
    assert_eq!(world.app.screen(), Screen::SETTINGS);
}

#[test]
fn the_wipe_threshold_asks_for_the_reset_of_the_device_and_the_card() {
    use nota_core::boot::ResetScope;
    use nota_core::lock::setup::WIPE_STEPS;
    // the form's first step of the wipe is 12 (the spec's default)
    assert_eq!(WIPE_STEPS[0], 12);
    let mut record = LockRecord::setup(
        &Pattern::new(&FOUR),
        [1; 16],
        &Pin::new(&PIN).unwrap(),
        [2; 16],
        Wipe::at(12).unwrap(),
        false,
    )
    .unwrap();
    // eleven failures stored: the next wrong entry reaches the threshold
    let mut raw = record.to_raw();
    raw.fail = Some(11);
    // the last wait ran out long ago
    raw.until = Some(1);
    record = LockRecord::from_raw(&raw).unwrap().unwrap();
    let mut world = locked_device(record.to_raw());
    on_lock_row(&mut world);
    long(&mut world, Button::B);
    long_chord(&mut world);
    pin(&mut world, [9, 9, 9, 9]);
    assert_eq!(world.reset_requested, Some(ResetScope::DeviceAndCard));
}

#[test]
fn nothing_entered_shows_in_the_views_the_effects_or_the_events() {
    let mut world = locked_device(Raw::default());
    set_up(&mut world);
    let text = format!(
        "{:?}{:?}{:?}",
        world.effects.entries_snapshot(),
        world.events.entries_snapshot(),
        world.frames.items()
    );
    assert!(!text.contains("1337"));
    assert!(!text.contains("[1, 3, 3, 7]"));
    let _ = (
        Pattern::new(&FOUR),
        Pin::new(&PIN),
        Step::Form,
        Event::Tick,
        LockEvent::Removed(Ok(())),
    );
}
