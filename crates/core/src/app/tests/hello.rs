// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hello screen for a new owner: due at a power-on with the tutorial unseen and no network, drawn once, then the board
//! sleeps; the chord starts the tutorial and setup mode.

use super::*;
use crate::sleep::SleepReason;

fn new_board() -> BootInfo {
    BootInfo {
        networks: Networks::new(),
        ui_settings: UiSettings {
            tutorial_seen: false,
            ..UiSettings::DEFAULT
        },
        ..boot()
    }
}

fn has_net(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Net(_)))
}

fn has_store(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Store(_)))
}

#[test]
fn a_new_board_at_a_power_on_draws_the_hello_screen_once_and_sleeps() {
    let mut rig = Rig::new(new_board());
    let fx = rig.start(0);
    assert_eq!(rig.app.screen(), Screen::Hello);
    assert_eq!(rig.view(), ViewModel::Hello);
    assert_eq!(
        fx,
        [Effect::Render, Effect::EnterDeepSleep(SleepReason::Hello)]
    );
    assert!(!has_net(&fx), "no setup mode");
    assert!(!has_store(&fx), "the card is not read");
    assert_eq!(rig.app.next_deadline(), None, "nothing else is scheduled");
}

#[test]
fn the_hello_screen_takes_a_full_refresh_to_stay_on_the_panel() {
    let mut rig = Rig::new(new_board());
    rig.start(0);
    assert!(rig.app.take_change().full);
}

/// The due rule, with its controls: `tut` and the networks both absent, at a power-on only.
#[test]
fn it_is_due_only_with_the_tutorial_unseen_and_no_network_at_a_power_on() {
    let seen = UiSettings {
        tutorial_seen: true,
        ..UiSettings::DEFAULT
    };
    let cases = [
        // (networks, tutorial seen, wake, due)
        (Networks::new(), false, Wake::PowerOn, true),
        // the tutorial was seen: never
        (Networks::new(), true, Wake::PowerOn, false),
        (home(), true, Wake::PowerOn, false),
        // networks saved without the flag (the tutorial never left): no setup to start, no hello
        (home(), false, Wake::PowerOn, false),
        // only a power-on: a reset or a panic on a new board shows Home as before
        (Networks::new(), false, Wake::Reset, false),
        (Networks::new(), false, Wake::Chord, false),
        (Networks::new(), false, Wake::Alarm, false),
    ];
    for (networks, tutorial_seen, wake, due) in cases {
        let mut info = new_board();
        info.networks = networks;
        info.ui_settings = UiSettings {
            tutorial_seen,
            ..seen
        };
        info.wake = wake;
        let mut rig = Rig::new(info);
        rig.start(0);
        assert_eq!(
            rig.app.screen() == Screen::Hello,
            due,
            "{tutorial_seen} {wake:?}"
        );
    }
}

#[test]
fn the_chord_from_the_sleeping_hello_screen_starts_the_tutorial_then_setup() {
    let mut info = new_board();
    info.wake = Wake::Hello;
    info.wake_press = vec![Button::A, Button::B];
    let mut rig = Rig::new(info);
    let fx = rig.start(0);
    assert_eq!(rig.app.screen(), Screen::Tutorial);
    assert!(has_net(&fx), "setup mode starts under the tutorial: {fx:?}");
    assert!(has_store(&fx), "the boot goes on underneath: {fx:?}");
    assert!(!fx.contains(&Effect::EnterDeepSleep(SleepReason::Hello)));
    // the press that woke the device is consumed: nothing leaves the tutorial
    rig.send(300, Event::Level(Button::A, Level::Released));
    rig.send(320, Event::Level(Button::B, Level::Released));
    assert_eq!(rig.app.screen(), Screen::Tutorial);
}

#[test]
fn the_chord_while_the_hello_screen_is_still_up_does_the_same_and_cancels_the_sleep() {
    let mut rig = Rig::new(new_board());
    rig.start(0);
    let fx = rig.chord_short(500);
    assert_eq!(rig.app.screen(), Screen::Tutorial);
    assert!(fx.contains(&Effect::CancelSleep), "{fx:?}");
    assert!(has_net(&fx), "{fx:?}");
}

#[test]
fn no_other_press_on_the_hello_screen_does_anything() {
    for (i, press) in ["a_short", "b_short", "a_long", "b_long", "chord_long"]
        .into_iter()
        .enumerate()
    {
        let mut rig = Rig::new(new_board());
        rig.start(0);
        let t = 1_000 + i as u64 * 10_000;
        let fx = match press {
            "a_short" => rig.short(Button::A, t),
            "b_short" => rig.short(Button::B, t),
            "a_long" => rig.long(Button::A, t),
            "b_long" => rig.long(Button::B, t),
            _ => rig.chord_long(t),
        };
        assert_eq!(rig.app.screen(), Screen::Hello, "{press}");
        assert!(
            !fx.iter().any(|e| matches!(
                e,
                Effect::Store(_) | Effect::Audio(_) | Effect::Net(_) | Effect::Render
            )),
            "{press}: {fx:?}"
        );
    }
}

#[test]
fn a_sleep_refused_for_a_held_button_is_tried_again_on_the_hello_screen() {
    let mut rig = Rig::new(new_board());
    rig.start(0);
    rig.send(100, Event::SleepRefused);
    assert_eq!(rig.app.screen(), Screen::Hello);
    let deadline = rig.app.next_deadline().expect("a retry");
    let before = rig.effects.len();
    rig.advance_to(deadline.get());
    assert_eq!(
        rig.effects[before..],
        [Effect::EnterDeepSleep(SleepReason::Hello)]
    );
}

#[test]
fn a_reset_boot_counts_as_a_power_on_so_a_reset_board_shows_the_hello_screen() {
    let mut info = new_board();
    info.wake = crate::boot::wake_of_restart(true);
    let mut rig = Rig::new(info);
    rig.start(0);
    assert_eq!(rig.app.screen(), Screen::Hello);
}
