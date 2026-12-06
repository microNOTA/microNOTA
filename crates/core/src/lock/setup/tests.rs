// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `LOCK` flow without the application: the options, the entries twice, the refusals and the current secret.

use super::*;
use crate::gesture::{Button, Level};
use crate::lock::policy::LockRecord;
use crate::params::P_HOLD;

fn at(ms: u64) -> Millis {
    Millis::new(ms)
}

/// A press of `buttons` (A first; two buttons within the chord window) from `t`, released `held` ms later; the flow ticked at the end.
fn press(flow: &mut Flow, t: u64, buttons: &[Button], held: u64) -> (u64, Vec<Out>) {
    let mut out = Vec::new();
    for (i, b) in buttons.iter().enumerate() {
        out.extend(flow.edge(at(t + i as u64 * 20), *b, Level::Pressed));
    }
    out.extend(flow.tick(at(t + held)));
    for (i, b) in buttons.iter().enumerate() {
        out.extend(flow.edge(at(t + held + i as u64 * 10), *b, Level::Released));
    }
    (t + held + 400, out)
}

fn tap(flow: &mut Flow, t: u64, symbol: Symbol) -> (u64, Vec<Out>) {
    match symbol {
        Symbol::A => press(flow, t, &[Button::A], 100),
        Symbol::B => press(flow, t, &[Button::B], 100),
        Symbol::Both => press(flow, t, &[Button::A, Button::B], 100),
    }
}

fn long_chord(flow: &mut Flow, t: u64) -> (u64, Vec<Out>) {
    press(flow, t, &[Button::A, Button::B], P_HOLD.get() + 100)
}

fn tap_all(flow: &mut Flow, mut t: u64, symbols: &[Symbol]) -> (u64, Vec<Out>) {
    let mut out = Vec::new();
    for s in symbols {
        let (next, o) = tap(flow, t, *s);
        t = next;
        out.extend(o);
    }
    (t, out)
}

const FOUR: [Symbol; 4] = [Symbol::A, Symbol::Both, Symbol::B, Symbol::B];
const OTHER: [Symbol; 4] = [Symbol::B, Symbol::B, Symbol::A, Symbol::Both];

/// The form's cursor on `Next` (three lines down) and B long.
fn begin(flow: &mut Flow) {
    for _ in 0..3 {
        flow.down();
    }
    assert_eq!(flow.row(), Row::Next);
    flow.set();
}

/// The wheels turned to `digits` and the long chord.
fn digits(flow: &mut Flow, t: u64, digits: [u8; 4]) -> (u64, Vec<Out>) {
    let mut t = t;
    let mut out = Vec::new();
    for (i, d) in digits.iter().enumerate() {
        for _ in 0..*d {
            let (next, o) = tap(flow, t, Symbol::B);
            t = next;
            out.extend(o);
        }
        if i + 1 < digits.len() {
            let (next, o) = tap(flow, t, Symbol::Both);
            t = next;
            out.extend(o);
        }
    }
    let (t, o) = long_chord(flow, t);
    out.extend(o);
    (t, out)
}

/// The pattern entered twice: the flow stands at the first PIN.
fn set_up_to_the_pin(flow: &mut Flow) -> u64 {
    begin(flow);
    let (t, _) = tap_all(flow, 1_000, &FOUR);
    flow.advance();
    let (t, _) = tap_all(flow, t, &FOUR);
    flow.advance();
    t
}

fn record() -> LockRecord {
    LockRecord::setup(
        &Pattern::new(&FOUR),
        [1; 16],
        &Pin::new(&[1, 3, 3, 7]).expect("a PIN"),
        [2; 16],
        Wipe::at(15).expect("a threshold"),
        true,
    )
    .expect("a lock")
}

#[test]
fn the_form_starts_with_the_defaults_and_steps_each_option_through_its_values() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    assert_eq!(flow.options(), Options::DEFAULT);
    assert_eq!(flow.options().n, 4, "the recommended length");
    assert_eq!(flow.options().wipe, Wipe::OFF);
    assert!(!flow.options().titles);
    assert_eq!(
        flow.rows(),
        [Row::Pattern, Row::Titles, Row::Wipe, Row::Next]
    );
    let lengths: Vec<usize> = (0..3)
        .map(|_| {
            flow.set();
            flow.options().n
        })
        .collect();
    assert_eq!(lengths, [5, 3, 4], "4 to 5 to 3 to 4");
    flow.down();
    flow.set();
    assert!(flow.options().titles);
    flow.set();
    assert!(!flow.options().titles);
    flow.down();
    let steps: Vec<Option<u8>> = (0..WIPE_STEPS.len() + 1)
        .map(|_| {
            flow.set();
            flow.options().wipe.threshold()
        })
        .collect();
    let want: Vec<Option<u8>> = WIPE_STEPS.iter().map(|t| Some(*t)).chain([None]).collect();
    assert_eq!(steps, want, "off, then each step, then off again");
}

#[test]
fn every_wipe_step_is_one_a_lock_may_hold_and_leaves_the_warning_first() {
    for step in WIPE_STEPS {
        assert!(Wipe::at(step).is_some(), "{step}");
        assert!(u32::from(step) >= crate::params::P_DLOCK_WARN);
    }
}

#[test]
fn the_cursor_wraps_both_ways_and_a_lock_that_is_on_has_turn_off_last() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    flow.up();
    assert_eq!(flow.row(), Row::Next);
    flow.down();
    assert_eq!(flow.row(), Row::Pattern);
    let mut on = Flow::change(&record(), Timings::DEFAULT);
    on.unlocked();
    assert_eq!(on.rows().last(), Some(&Row::TurnOff));
    on.up();
    assert_eq!(on.row(), Row::TurnOff);
    assert_eq!(on.set(), [Out::TurnOff]);
}

#[test]
fn the_pattern_is_entered_twice_each_press_shown_and_the_last_stays_until_it_is_advanced() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    begin(&mut flow);
    assert_eq!(flow.step(), Step::Pattern { again: false });
    let (t, _) = tap_all(&mut flow, 1_000, &FOUR[..3]);
    assert_eq!(flow.shown(), &FOUR[..3]);
    let (t, out) = tap(&mut flow, t, FOUR[3]);
    assert!(out.contains(&Out::Show));
    assert_eq!(flow.shown(), &FOUR, "all four are on show");
    assert_eq!(flow.step(), Step::Pattern { again: false });
    flow.advance();
    assert_eq!(flow.step(), Step::Pattern { again: true });
    assert!(flow.shown().is_empty());
    let (_, _) = tap_all(&mut flow, t, &FOUR);
    flow.advance();
    assert_eq!(flow.step(), Step::Pin { again: false });
}

#[test]
fn presses_while_the_last_one_is_on_show_count_for_nothing() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    begin(&mut flow);
    let (t, _) = tap_all(&mut flow, 1_000, &FOUR);
    let (t, _) = tap_all(&mut flow, t, &[Symbol::A, Symbol::A]);
    flow.advance();
    assert!(flow.shown().is_empty());
    let (_, _) = tap_all(&mut flow, t, &FOUR);
    flow.advance();
    assert_eq!(
        flow.step(),
        Step::Pin { again: false },
        "the second entry was clean"
    );
}

#[test]
fn a_trivial_pattern_is_refused_and_two_that_differ_start_again() {
    for trivial in [[Symbol::A; 4], [Symbol::A, Symbol::B, Symbol::A, Symbol::B]] {
        let mut flow = Flow::turn_on(Timings::DEFAULT);
        begin(&mut flow);
        tap_all(&mut flow, 1_000, &trivial);
        flow.advance();
        assert_eq!(flow.note(), Some(Note::Simple), "{trivial:?}");
        assert_eq!(flow.step(), Step::Pattern { again: false });
    }
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    begin(&mut flow);
    let (t, _) = tap_all(&mut flow, 1_000, &FOUR);
    flow.advance();
    tap_all(&mut flow, t, &OTHER);
    flow.advance();
    assert_eq!(flow.note(), Some(Note::Differs));
    assert_eq!(flow.step(), Step::Pattern { again: false });
}

#[test]
fn a_hold_of_the_long_chord_in_the_new_pattern_is_the_way_back_to_the_form() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    begin(&mut flow);
    let (t, _) = tap_all(&mut flow, 1_000, &FOUR[..2]);
    let (_, out) = long_chord(&mut flow, t);
    assert!(out.contains(&Out::Back));
    assert_eq!(flow.step(), Step::Form);
    assert!(flow.shown().is_empty());
    assert!(!flow.takes_edges());
}

#[test]
fn a_pin_that_goes_one_up_one_down_or_is_four_equal_digits_is_refused() {
    for trivial in [[1, 2, 3, 4], [9, 8, 7, 6], [4, 4, 4, 4], [0, 0, 0, 0]] {
        let mut flow = Flow::turn_on(Timings::DEFAULT);
        let t = set_up_to_the_pin(&mut flow);
        assert_eq!(flow.step(), Step::Pin { again: false });
        digits(&mut flow, t, trivial);
        assert_eq!(flow.step(), Step::Pin { again: false }, "{trivial:?}");
        assert_eq!(flow.note(), Some(Note::Simple), "{trivial:?}");
    }
}

#[test]
fn the_first_press_after_a_confirmed_pin_turns_the_first_wheel() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    let t = set_up_to_the_pin(&mut flow);
    let (t, _) = digits(&mut flow, t, [4, 4, 4, 4]);
    tap(&mut flow, t, Symbol::B);
    assert_eq!(flow.wheels().0, [1, 0, 0, 0]);
}

#[test]
fn two_pins_that_differ_start_the_pin_again_and_two_that_match_make_the_lock() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    let t = set_up_to_the_pin(&mut flow);
    let (t, _) = digits(&mut flow, t, [1, 3, 3, 7]);
    assert_eq!(flow.step(), Step::Pin { again: true });
    let (t, out) = digits(&mut flow, t, [1, 3, 3, 8]);
    assert!(!out.iter().any(|o| matches!(o, Out::Make(_))));
    assert_eq!(
        (flow.step(), flow.note()),
        (Step::Pin { again: false }, Some(Note::Differs))
    );
    let (t, _) = digits(&mut flow, t, [1, 3, 3, 7]);
    let (_, out) = digits(&mut flow, t, [1, 3, 3, 7]);
    let made: Vec<_> = out
        .iter()
        .filter_map(|o| match o {
            Out::Make(setup) => Some(setup),
            _ => None,
        })
        .collect();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].pattern, Pattern::new(&FOUR));
    assert_eq!(made[0].pin, Pin::new(&[1, 3, 3, 7]).expect("a PIN"));
    assert_eq!(made[0].options, Options::DEFAULT);
}

#[test]
fn the_options_chosen_go_into_the_setup() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    flow.set();
    flow.down();
    flow.set();
    flow.down();
    flow.set();
    begin_from_wipe(&mut flow);
    let (t, _) = tap_all(
        &mut flow,
        1_000,
        &[Symbol::A, Symbol::B, Symbol::Both, Symbol::A, Symbol::A],
    );
    flow.advance();
    let (t, _) = tap_all(
        &mut flow,
        t,
        &[Symbol::A, Symbol::B, Symbol::Both, Symbol::A, Symbol::A],
    );
    flow.advance();
    let (t, _) = digits(&mut flow, t, [2, 4, 6, 8]);
    let (_, out) = digits(&mut flow, t, [2, 4, 6, 8]);
    let Some(Out::Make(setup)) = out.into_iter().find(|o| matches!(o, Out::Make(_))) else {
        panic!("made");
    };
    assert_eq!(setup.options.n, 5);
    assert!(setup.options.titles);
    assert_eq!(setup.options.wipe.threshold(), Some(12));
}

fn begin_from_wipe(flow: &mut Flow) {
    flow.down();
    assert_eq!(flow.row(), Row::Next);
    flow.set();
}

#[test]
fn a_lock_that_is_on_asks_for_its_own_pattern_or_its_pin_before_the_form() {
    let record = record();
    let mut flow = Flow::change(&record, Timings::DEFAULT);
    assert_eq!(flow.step(), Step::Current);
    assert_eq!(flow.places(), 4);
    assert_eq!(flow.options(), Options::of(&record));
    assert_eq!(flow.options().wipe.threshold(), Some(15));
    assert!(flow.options().titles);
    let (_, out) = tap_all(&mut flow, 1_000, &FOUR);
    assert!(out.contains(&Out::CheckPattern(Pattern::new(&FOUR))));
    assert!(flow.shown().is_empty(), "blind");
    assert_eq!(flow.wrong(), [Out::Draw]);
    assert_eq!(flow.note(), Some(Note::Wrong));
    flow.unlocked();
    assert_eq!((flow.step(), flow.note()), (Step::Form, None));
    assert!(flow.is_change());

    let mut asks = Flow::change(&record, Timings::DEFAULT);
    let (_, out) = long_chord(&mut asks, 1_000);
    assert!(out.contains(&Out::PinRequested));
    asks.to_pin();
    assert_eq!(asks.step(), Step::CurrentPin);
    let (_, out) = digits(&mut asks, 3_000, [1, 3, 3, 7]);
    let checks: Vec<_> = out
        .iter()
        .filter(|o| matches!(o, Out::CheckPin(_)))
        .collect();
    assert_eq!(checks.len(), 1);
    assert!(matches!(checks[0], Out::CheckPin(pin) if pin.digits() == [1, 3, 3, 7]));
}

#[test]
fn a_lock_whose_pattern_is_no_longer_taken_starts_on_the_wheels() {
    let mut record = record();
    record.open_pin();
    let flow = Flow::change(&record, Timings::DEFAULT);
    assert_eq!(flow.step(), Step::CurrentPin);
}

#[test]
fn a_press_that_opened_an_entry_is_no_symbol_of_it() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    for _ in 0..3 {
        flow.down();
    }
    flow.set();
    flow.seed_consumed(Button::B);
    let out = flow.edge(at(5_000), Button::B, Level::Released);
    assert!(out.is_empty());
    assert!(flow.shown().is_empty());
    let (_, _) = tap(&mut flow, 6_000, Symbol::A);
    assert_eq!(flow.shown(), [Symbol::A]);
}

#[test]
fn nothing_entered_shows_in_a_debug_print() {
    let mut flow = Flow::turn_on(Timings::DEFAULT);
    let t = set_up_to_the_pin(&mut flow);
    let (_, _) = digits(&mut flow, t, [1, 3, 3, 7]);
    let printed = format!("{flow:?}");
    assert!(
        !printed.contains("1337") && !printed.contains("[1, 3, 3, 7]"),
        "{printed}"
    );
    let setup = LockSetup {
        pattern: Pattern::new(&FOUR),
        pin: Pin::new(&[1, 3, 3, 7]).expect("a PIN"),
        options: Options::DEFAULT,
    };
    let printed = format!("{setup:?}");
    assert!(!printed.contains("[1, 3, 3, 7]"), "{printed}");
}
