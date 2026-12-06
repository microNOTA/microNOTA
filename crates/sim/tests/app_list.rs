// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo list with a thousand recordings, the toasts and the sleep sequence, end to end: the
//! real `App` and `Library` on an in-memory card in virtual time.

use nota_core::app::{BootInfo, Effect, Screen, SleepReason, StoreCmd};
use nota_core::nav::Shortcut;
use nota_core::tz::UTC;
use nota_core::view::{MemoCount, MemosKind, MemosView, ToastKind, ViewModel};
use nota_core::{Button, ClockState, VolumeLevel};
use nota_sim::{card_with, home_network, ms, World};
use nota_storage::MemVfs;

mod common;
use common::{last_frame, last_toast, long, short};

fn boot() -> BootInfo {
    BootInfo {
        clock: ClockState::Set,
        sync_allowed: false,
        networks: home_network(),
        wake: nota_core::app::Wake::PowerOn,
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        // the tutorial of the first boot has its own scenario (app_map)
        ui_settings: nota_core::settings::UiSettings {
            tutorial_seen: true,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    }
}

fn card(n: u32) -> MemVfs {
    card_with(&(1..=n).map(|i| (i, 64)).collect::<Vec<_>>())
}

/// The memo list frames, a toast taken off; Home and the other screens are skipped.
fn lists(world: &World) -> Vec<MemosView> {
    world
        .frames
        .items()
        .into_iter()
        .filter_map(|f| match f {
            ViewModel::Memos(v) => Some(v),
            ViewModel::Toast { under, .. } => match *under {
                ViewModel::Memos(v) => Some(v),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The Memos screen through the Menu: B long on Home, then B long on the `Memos` row.
fn open_memos(world: &mut World) {
    long(world, Button::B);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
}

fn asked_to_record(world: &World) -> bool {
    world
        .asked()
        .iter()
        .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture)))
}

fn selected_numbers(world: &World) -> Vec<u32> {
    lists(world)
        .iter()
        .filter_map(|v| v.cursor.map(|r| v.rows[r].id.number()))
        .collect()
}

#[test]
fn a_thousand_recordings_are_walked_down_with_a_wrap_at_the_end() {
    let mut world = World::new(boot(), Some(card(1_000)));
    world.start();
    world.run_for(ms(1_000));
    let first = world.frames.entries_snapshot().remove(0);
    assert!(first.at.get() <= 20, "first Home at {} ms", first.at.get());
    assert!(matches!(first.item, ViewModel::Home(_)));
    assert!(lists(&world).is_empty(), "the list is not drawn on Home");
    open_memos(&mut world);
    assert_eq!(selected_numbers(&world), [1_000]);

    // 1000 B shorts: 999 steps down to the oldest, the 1000th wraps to the newest
    for _ in 0..1_000 {
        short(&mut world, Button::B);
    }
    let seen = selected_numbers(&world);
    // one frame per step, and one for the rail that collapses after its three seconds
    assert_eq!(seen.len(), 1 + 1_000 + 1, "one frame per step");
    let mut steps = seen.clone();
    steps.dedup();
    let down: Vec<u32> = (1..=1_000).rev().collect();
    assert_eq!(
        &steps[..1_000],
        &down[..],
        "newest to oldest, one row at a time"
    );
    assert_eq!(steps[1_000], 1_000, "the wrap went to the newest");

    // and down again from the newest
    for _ in 0..3 {
        short(&mut world, Button::B);
    }
    let mut steps = selected_numbers(&world);
    steps.dedup();
    assert_eq!(
        &steps[1_001..],
        [999, 998, 997],
        "down from the newest after the wrap"
    );

    // every frame that was drawn had the metadata of every visible row, and the position is
    // right
    for view in lists(&world) {
        assert!(view.rows.iter().all(|r| r.meta.is_some()));
        let (position, total) = view.position.unwrap();
        assert_eq!(total, 1_000);
        let row = view.cursor.unwrap();
        assert_eq!(position, 1_001 - view.rows[row].id.number() as usize);
    }
}

#[test]
fn the_store_is_asked_for_at_most_a_window_of_rows_at_a_time() {
    let mut world = World::new(boot(), Some(card(40)));
    world.start();
    world.run_for(ms(1_000));
    open_memos(&mut world);
    // 40 steps down and over the wrap: the window jumps from the oldest rows to the newest
    for _ in 0..41 {
        short(&mut world, Button::B);
    }
    assert_eq!(world.selected(), Some(39));
    let fetches: Vec<usize> = world
        .asked()
        .iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Fetch(ids)) => Some(ids.len()),
            _ => None,
        })
        .collect();
    assert!(fetches.len() >= 2);
    assert!(fetches.iter().all(|&n| n <= 12), "{fetches:?}");
}

#[test]
fn a_home_shortcut_opens_the_memos_and_a_long_comes_back() {
    let mut boot = boot();
    boot.ui_settings.shortcuts = [Shortcut::Off, Shortcut::Memos];
    let mut world = World::new(boot, Some(card(3)));
    world.start();
    world.run_for(ms(1_000));
    short(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(
        lists(&world).last().map(|v| v.kind),
        Some(MemosKind::Normal)
    );
    assert_eq!(
        world.app.path().depth(),
        2,
        "over Home, not through the Menu"
    );
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(matches!(last_frame(&world), ViewModel::Home(_)));
}

#[test]
fn a_long_a_on_home_without_a_card_shows_the_toast_and_it_goes_by_itself() {
    let mut world = World::new(boot(), None);
    world.start();
    world.run_for(ms(1_000));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.app.toast(), Some(&ToastKind::NoCard));
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    assert!(!asked_to_record(&world), "no recording without a card");

    // P_TOAST (5 s) after it appeared: still up at 4 s, gone at 5.7 s
    world.run_for(ms(3_000));
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    world.run_for(ms(1_500));
    assert_eq!(last_toast(&world), None);
    assert_eq!(world.app.toast(), None);
    assert!(matches!(last_frame(&world), ViewModel::Home(_)));
}

#[test]
fn a_long_a_on_home_without_a_card_shows_the_toast_over_home() {
    let mut world = World::new(boot(), None);
    world.start();
    world.run_for(ms(1_000));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    assert!(
        matches!(last_frame(&world), ViewModel::Home(v) if v.memos == MemoCount::NoCard),
        "the toast is over the no-card Home"
    );
    assert!(!asked_to_record(&world));
}

#[test]
fn a_long_a_on_the_list_without_a_card_goes_back_and_records_nothing() {
    let mut world = World::new(boot(), None);
    world.start();
    world.run_for(ms(1_000));
    open_memos(&mut world);
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Menu, "A long is BACK");
    assert_eq!(last_toast(&world), None);
    assert!(!asked_to_record(&world));
}

#[test]
fn a_short_a_dismisses_the_toast_and_does_not_also_act() {
    let mut world = World::new(boot(), None);
    world.start();
    world.run_for(ms(1_000));
    long(&mut world, Button::A);
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    let frames = world.frames.len();
    world.press(Button::A, ms(100));
    world.run_for(ms(500));
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.frames.len(), frames + 1, "one frame: Home again");
    assert_eq!(last_toast(&world), None);
}

#[test]
fn a_b_gesture_dismisses_the_toast_and_does_not_also_act() {
    let mut world = World::new(boot(), None);
    world.start();
    world.run_for(ms(1_000));
    long(&mut world, Button::A);
    assert_eq!(last_toast(&world), Some(ToastKind::NoCard));
    let frames = world.frames.len();
    // a long B would open the Menu: with a toast up it only takes the toast away
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Home, "no Menu");
    assert_eq!(world.app.path().depth(), 1);
    assert_eq!(world.frames.len(), frames + 1, "one frame: Home again");
    assert_eq!(last_toast(&world), None);

    // the next one acts as usual
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu);
}

#[test]
fn home_sleeps_after_twenty_seconds_and_a_held_wake_button_delays_it() {
    let mut world = World::new(boot(), Some(card(3)));
    world.power.set_a_held(true);
    world.start();
    world.run_for(ms(20_100));
    assert_eq!(world.power.refusals(), 1);
    assert_eq!(
        world.app.screen(),
        Screen::Home,
        "back on Home after the refusal"
    );
    world.power.set_a_held(false);
    world.run_for(ms(2_100));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert!(
        world.sleeps[0].0.get() >= 22_000,
        "retried after K_SLEEP_RETRY"
    );
    assert_eq!(world.app.screen(), Screen::Standby);
    assert!(
        matches!(world.frames.items().last(), Some(ViewModel::Standby(_))),
        "the frame that stays on the panel is the Standby screen"
    );
    let frames = world.frames.len();
    world.run_for(ms(3_600_000));
    assert_eq!(world.frames.len(), frames, "nothing happens while asleep");
    assert_eq!(world.app.next_deadline(), None);
}

#[test]
fn unsupported_hardware_shows_its_screen_once_and_sleeps_for_good() {
    let mut world = World::new(
        BootInfo {
            supported: false,
            ..boot()
        },
        Some(card(3)),
    );
    world.start();
    world.press(Button::A, ms(100));
    world.run_for(ms(3_600_000));
    assert_eq!(world.frames.items(), [ViewModel::Unsupported]);
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Unsupported);
    assert!(
        world.asked().iter().all(|e| !matches!(e, Effect::Store(_))),
        "the card is not touched"
    );
}
