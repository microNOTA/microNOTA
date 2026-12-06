// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Boot, the deferral queue and the wake press.

use super::*;
use crate::params::P_SLEEP_LIST;

fn ids(n: u32) -> Vec<RecordingId> {
    (1..=n).rev().map(id).collect()
}

#[test]
fn boot_asks_the_store_for_the_list_and_shows_home_when_it_arrived() {
    let mut rig = Rig::new(boot());
    let fx = rig.start(0);
    assert_eq!(
        fx,
        [Effect::Store(StoreCmd::LoadList {
            select: Select::First
        })]
    );
    assert_eq!(rig.app.screen(), Screen::Boot);
    let fx = rig.store(400, StoreEvent::ListLoaded { ids: ids(3) });
    assert_eq!(
        fx,
        [
            Effect::Store(StoreCmd::Fetch(vec![id(3), id(2), id(1)])),
            Effect::Render,
        ],
        "Home waits for the scan, not for the rows' metadata"
    );
    assert_eq!(
        rig.frame_done(450),
        [Effect::Store(StoreCmd::Agenda(AgendaStore::Load))],
        "the agenda follows the frame the panel has"
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.selected(), Some(3));
}

#[test]
fn a_press_that_began_before_the_screen_was_entered_is_dropped() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.send(900, Event::Level(Button::B, Level::Pressed));
    rig.store(950, StoreEvent::ListLoaded { ids: ids(3) });
    rig.deliver_meta(950);
    assert_eq!(rig.app.screen(), Screen::Home);
    rig.advance_to(1_500);
    rig.send(1_600, Event::Level(Button::B, Level::Released));
    rig.advance_to(2_000);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "the long B began before Home was entered: no Menu"
    );
    assert_eq!(rig.app.path().depth(), 1);
}

#[test]
fn a_press_after_the_screen_was_entered_acts() {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = rig.long(Button::B, 1_200);
    assert_eq!(rig.app.screen(), Screen::Menu);
    assert_eq!(Rig::renders(&fx), 1);
}

#[test]
fn a_young_press_made_during_a_transition_is_replayed_once() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.press(Button::B, 200, 800);
    assert_eq!(rig.app.screen(), Screen::Boot);
    rig.store(1_000, StoreEvent::ListLoaded { ids: ids(3) });
    assert_eq!(
        rig.app.screen(),
        Screen::Menu,
        "the long B of the boot is replayed on Home"
    );
    rig.deliver_meta(1_050);
    rig.advance_to(5_000);
    assert_eq!(rig.app.screen(), Screen::Menu, "and only once");
    assert_eq!(rig.app.path().depth(), 2);
}

#[test]
fn an_old_press_made_during_a_transition_is_dropped() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.press(Button::B, 200, 800);
    rig.store(1_800, StoreEvent::ListLoaded { ids: ids(3) });
    rig.deliver_meta(1_800);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "the press waited more than K_DEFER_MAX_AGE"
    );
}

/// A long B (600 ms), a B short (865 ms) and a third B short (1 415 ms) during the boot.
fn boot_with_three_presses_waiting() -> Rig {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.press(Button::B, 100, 650);
    rig.press(Button::B, 750, 850);
    rig.press(Button::B, 1_300, 1_400);
    assert_eq!(rig.app.screen(), Screen::Boot);
    rig
}

#[test]
fn the_deferral_queue_has_two_slots() {
    let mut rig = boot_with_three_presses_waiting();
    rig.store(1_500, StoreEvent::ListLoaded { ids: ids(3) });
    rig.deliver_meta(1_500);
    assert_eq!(rig.app.screen(), Screen::Menu, "the first was replayed");
    assert_eq!(
        rig.app.path().current().cursor,
        1,
        "the second moved the cursor, the third had no slot (it would wrap to 0)"
    );
}

#[test]
fn one_event_never_asks_for_two_renders() {
    let mut rig = boot_with_three_presses_waiting();
    let fx = rig.store(1_500, StoreEvent::ListLoaded { ids: ids(3) });
    assert_eq!(Rig::renders(&fx), 1, "Menu and cursor step: one draw");
}

#[test]
fn the_wake_press_is_consumed_and_its_release_does_nothing() {
    let mut rig = Rig::new(BootInfo {
        wake_press: vec![Button::A],
        ..boot()
    });
    rig.start(0);
    rig.load(100, 3);
    rig.advance_to(1_000);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "held past P_HOLD it is not a long A (no recording)"
    );
    rig.send(1_500, Event::Level(Button::A, Level::Released));
    rig.advance_to(1_900);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(!rig.effects.contains(&Effect::Store(StoreCmd::BeginCapture)));
    let fx = rig.long(Button::A, 2_000);
    assert!(
        fx.contains(&Effect::Store(StoreCmd::BeginCapture)),
        "the next press is a new gesture"
    );
}

#[test]
fn a_chord_wake_is_spent_whatever_the_hold_and_the_order_of_release() {
    let mut rig = Rig::new(BootInfo {
        wake: Wake::Chord,
        wake_press: vec![Button::A, Button::B],
        ..boot()
    });
    rig.start(0);
    rig.load(100, 3);
    rig.advance_to(1_500);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "both held far past P_HOLD: no Settings"
    );
    rig.send(1_600, Event::Level(Button::A, Level::Released));
    rig.advance_to(2_000);
    rig.send(2_100, Event::Level(Button::B, Level::Released));
    rig.advance_to(2_500);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(rig
        .effects
        .iter()
        .all(|e| *e != Effect::Store(StoreCmd::BeginCapture)));
    rig.long(Button::B, 3_000);
    assert_eq!(
        rig.app.screen(),
        Screen::Menu,
        "the next press is a new gesture"
    );
}

#[test]
fn no_deadline_is_armed_in_a_state_without_one() {
    let mut rig = Rig::new(boot());
    assert_eq!(rig.app.next_deadline(), None, "before start");
    rig.start(0);
    assert_eq!(rig.app.next_deadline(), None, "Boot has no timer");
    rig.load(100, 3);
    let armed: Vec<_> = rig.app.timers.armed.iter().map(|&(t, _)| t).collect();
    assert_eq!(armed.len(), 2, "{armed:?}");
    assert!(armed.contains(&Timer::Idle) && armed.contains(&Timer::CardPoll));
    assert_eq!(
        rig.app.timers.get(Timer::Idle),
        Some(at(100).saturating_add(P_SLEEP_LIST))
    );
}

#[test]
fn a_press_in_progress_arms_only_its_own_deadlines() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    assert_eq!(rig.app.next_deadline(), None);
    rig.send(10, Event::Level(Button::B, Level::Pressed));
    assert_eq!(rig.app.next_deadline(), Some(at(25)), "debounce");
    rig.send(30, Event::Level(Button::B, Level::Released));
    rig.advance_to(100);
    assert_eq!(rig.app.next_deadline(), None);
}
