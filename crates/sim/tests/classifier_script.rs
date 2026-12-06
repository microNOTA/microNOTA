// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gesture classifier (`nota_core::gesture`) driven through scripts in virtual time with
//! `InputRig`: short, long and chord at the times the gesture rules give (no doubles).

use nota_core::gesture::{Classifier, Gesture, GestureKind, Target};
use nota_core::params::{P_CHORD, P_DEBOUNCE, P_HOLD};
use nota_core::{Button, Clock, Millis};
use nota_sim::{ms, InputRig, Log, Reported, Script, SimClock};

type Rig = InputRig<Classifier>;

fn rig(clock: &SimClock) -> Rig {
    InputRig::with_classifier(clock, Classifier::new())
}

fn kinds(reported: &[Reported<Gesture>]) -> Vec<(Target, GestureKind, u64, u64)> {
    reported
        .iter()
        .map(|r| {
            (
                r.gesture.target,
                r.gesture.kind,
                r.gesture.pressed_at.get(),
                r.at.get(),
            )
        })
        .collect()
}

#[test]
fn a_script_of_short_and_long_presses_gives_the_expected_gestures_at_the_expected_times() {
    let clock = SimClock::new();
    let gestures: Log<Gesture> = Log::new(&clock);
    let mut rig = rig(&clock).with_log(&gestures);
    let script = Script::new()
        .wait(ms(1_000))
        .press(Button::B, ms(120))
        .wait(ms(300))
        .press(Button::A, ms(900));

    let reported = rig.run(&script);

    // A short press is reported when the release has been debounced, a long one when P_HOLD
    // elapsed, before the button is let go.
    let debounce = P_DEBOUNCE.get();
    let hold = P_HOLD.get();
    assert_eq!(
        kinds(&reported),
        [
            (Target::B, GestureKind::Short, 1_000, 1_120 + debounce),
            (Target::A, GestureKind::Long, 1_420, 1_420 + hold),
        ]
    );
    assert_eq!(gestures.len(), 2);
    assert_eq!(rig.next_deadline(), None, "nothing armed while idle");
    assert!(
        clock.now() >= Millis::new(2_320),
        "time ran through the script"
    );
}

#[test]
fn two_quick_presses_are_two_shorts_each_at_its_own_release() {
    let clock = SimClock::new();
    let script = Script::new()
        .wait(ms(1_000))
        .press(Button::A, ms(80))
        .wait(ms(200))
        .press(Button::A, ms(80));
    let reported = rig(&clock).run(&script);
    let debounce = P_DEBOUNCE.get();
    assert_eq!(
        kinds(&reported),
        [
            (Target::A, GestureKind::Short, 1_000, 1_080 + debounce),
            (Target::A, GestureKind::Short, 1_280, 1_360 + debounce),
        ]
    );
    assert_eq!(rig(&clock).next_deadline(), None);
}

#[test]
fn both_buttons_inside_p_chord_are_one_chord_and_outside_two_presses() {
    let chord = |gap: u64| {
        let clock = SimClock::new();
        let script = Script::new()
            .wait(ms(1_000))
            .down(Button::A)
            .wait(ms(gap))
            .down(Button::B)
            .wait(ms(150))
            .up(Button::A)
            .up(Button::B);
        kinds(&rig(&clock).run(&script))
    };
    let debounce = P_DEBOUNCE.get();
    let at = 1_000 + P_CHORD.get() + 150;
    assert_eq!(
        chord(P_CHORD.get()),
        [(Target::Chord, GestureKind::Short, 1_000, at + debounce)]
    );
    let singles = chord(P_CHORD.get() + 1);
    assert_eq!(
        singles.iter().map(|s| s.0).collect::<Vec<_>>(),
        [Target::A, Target::B]
    );
}

#[test]
fn a_long_chord_acts_at_p_hold_with_both_still_down() {
    let clock = SimClock::new();
    let script = Script::new()
        .wait(ms(1_000))
        .down(Button::B)
        .wait(ms(30))
        .down(Button::A)
        .wait(ms(1_500))
        .up(Button::A)
        .up(Button::B);
    let reported = rig(&clock).run(&script);
    assert_eq!(
        kinds(&reported),
        [(
            Target::Chord,
            GestureKind::Long,
            1_000,
            1_000 + P_HOLD.get()
        )]
    );
}

#[test]
fn virtual_time_needs_no_real_waiting() {
    let clock = SimClock::new();
    let mut rig = rig(&clock);
    let mut script = Script::new();
    for _ in 0..1_000 {
        script = script.wait(ms(60_000)).press(Button::B, ms(80));
    }
    let started = std::time::Instant::now();
    let reported = rig.run(&script);
    assert_eq!(reported.len(), 1_000);
    assert!(reported
        .iter()
        .all(|r| r.gesture.kind == GestureKind::Short));
    assert!(
        clock.now().get() >= 60_000_000,
        "more than 16 virtual hours"
    );
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn contact_bounce_shorter_than_the_debounce_time_is_one_press() {
    let clock = SimClock::new();
    let script = Script::new()
        .down_bouncing(Button::B, 3, ms(3))
        .wait(ms(100))
        .up(Button::B);
    let reported = rig(&clock).run(&script);
    assert_eq!(
        reported.iter().map(|r| r.gesture.kind).collect::<Vec<_>>(),
        [GestureKind::Short]
    );
}

#[test]
fn a_consumed_wake_press_gives_nothing_when_it_is_let_go() {
    let clock = SimClock::new();
    let mut rig = rig(&clock);
    rig.classifier_mut().seed_consumed(Button::A);
    let script = Script::new()
        .wait(ms(300))
        .up(Button::A)
        .wait(ms(500))
        .press(Button::A, ms(100));
    let reported = rig.run(&script);
    assert_eq!(
        kinds(&reported),
        [(
            Target::A,
            GestureKind::Short,
            800,
            800 + 100 + P_DEBOUNCE.get()
        )]
    );
}

#[test]
fn the_rig_agrees_with_driving_the_classifier_by_hand() {
    let script = Script::new()
        .press(Button::B, ms(50))
        .wait(ms(10))
        .press(Button::A, ms(500));
    let mut by_hand = Classifier::new();
    let mut expected = Vec::new();
    for e in script.events() {
        expected.extend(by_hand.tick(e.at));
        expected.extend(by_hand.level(e.at, e.button, e.level));
    }
    while let Some(d) = by_hand.next_deadline() {
        expected.extend(by_hand.tick(d));
    }
    let clock = SimClock::new();
    let got: Vec<Gesture> = rig(&clock)
        .run(&script)
        .into_iter()
        .map(|r| r.gesture)
        .collect();
    assert_eq!(got, expected);
}
