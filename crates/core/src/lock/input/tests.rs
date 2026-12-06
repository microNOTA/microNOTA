// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Recorded timelines of the pattern entry and the combination lock, and
//! properties over event streams.

use super::Button::{A, B};
use super::*;
use proptest::prelude::*;
use Level::{Pressed as DN, Released as UP};

type Edge = (u64, Button, Level);

fn ms(n: u64) -> Millis {
    Millis::new(n)
}

fn chord() -> u64 {
    Timings::DEFAULT.chord.get()
}

fn hold() -> u64 {
    Timings::DEFAULT.hold.get()
}

fn clear() -> u64 {
    Timings::DEFAULT.clear.get()
}

/// Runs the entry as the executor does: every deadline due before or at an edge first, the rest after the last edge.
fn run_pattern(entry: &mut PatternEntry, edges: &[Edge]) -> Vec<(u64, PatternEvent)> {
    let mut out = Vec::new();
    for &(t, button, level) in edges {
        while let Some(d) = entry.next_deadline().filter(|d| d.get() <= t) {
            out.extend(entry.tick(d).into_iter().map(|e| (d.get(), e)));
        }
        out.extend(entry.edge(ms(t), button, level).into_iter().map(|e| (t, e)));
    }
    for _ in 0..100 {
        let Some(d) = entry.next_deadline() else {
            return out;
        };
        out.extend(entry.tick(d).into_iter().map(|e| (d.get(), e)));
    }
    panic!("the pattern entry keeps asking for ticks");
}

fn run_pin(entry: &mut PinEntry, edges: &[Edge]) -> Vec<(u64, PinEvent)> {
    let mut out = Vec::new();
    for &(t, button, level) in edges {
        while let Some(d) = entry.next_deadline().filter(|d| d.get() <= t) {
            out.extend(entry.tick(d).into_iter().map(|e| (d.get(), e)));
        }
        out.extend(entry.edge(ms(t), button, level).into_iter().map(|e| (t, e)));
    }
    for _ in 0..100 {
        let Some(d) = entry.next_deadline() else {
            return out;
        };
        out.extend(entry.tick(d).into_iter().map(|e| (d.get(), e)));
    }
    panic!("the PIN entry keeps asking for ticks");
}

fn pattern(n: usize) -> PatternEntry {
    PatternEntry::new(n, Timings::DEFAULT)
}

fn pin(len: usize) -> PinEntry {
    PinEntry::new(len, Timings::DEFAULT)
}

fn tap(button: Button, at: u64) -> Vec<Edge> {
    vec![(at, button, DN), (at + 60, button, UP)]
}

fn both(at: u64, gap: u64) -> Vec<Edge> {
    vec![
        (at, A, DN),
        (at + gap, B, DN),
        (at + 120, A, UP),
        (at + 130, B, UP),
    ]
}

fn both_held(at: u64, gap: u64, held: u64) -> Vec<Edge> {
    vec![
        (at, A, DN),
        (at + gap, B, DN),
        (at + held, A, UP),
        (at + held + 10, B, UP),
    ]
}

fn added(count: usize, symbol: Symbol) -> PatternEvent {
    PatternEvent::Added { count, symbol }
}

fn wheels(e: &PinEntry) -> Vec<u8> {
    (0..e.len())
        .filter_map(|i| e.digit(i).map(Redacted::get))
        .collect()
}

fn completed(events: &[(u64, PinEvent)]) -> Vec<Vec<u8>> {
    events
        .iter()
        .filter_map(|(_, e)| match e {
            PinEvent::Complete(p) => Some(p.digits().to_vec()),
            _ => None,
        })
        .collect()
}

// --- The pattern ----------------------------------------------------------------------------------------------------

#[test]
fn a_symbol_is_taken_when_every_button_is_released() {
    let mut e = pattern(5);
    let mut edges = both(0, 30);
    edges.extend(tap(A, 400));
    let out = run_pattern(&mut e, &edges);
    assert_eq!(
        out,
        vec![(130, added(1, Symbol::Both)), (460, added(2, Symbol::A))]
    );
}

#[test]
fn a_chord_needs_both_down_within_the_window() {
    let mut e = pattern(5);
    let out = run_pattern(&mut e, &both(0, chord()));
    assert_eq!(out, vec![(130, added(1, Symbol::Both))]);
    let mut e = pattern(5);
    let out = run_pattern(&mut e, &both(0, chord() + 1));
    assert_eq!(out, vec![], "a late second button is no symbol");
    let mut e = pattern(2);
    let out = run_pattern(&mut e, &[tap(A, 0), tap(B, 200)].concat());
    assert_eq!(out.len(), 2);
    assert!(
        matches!(&out[1], (_, PatternEvent::Complete(p)) if p.symbols() == [Symbol::A, Symbol::B])
    );
}

#[test]
fn a_tap_that_ended_before_the_other_began_is_not_a_chord() {
    let mut e = pattern(5);
    let edges = [(0, A, DN), (30, A, UP), (50, B, DN), (110, B, UP)];
    let out = run_pattern(&mut e, &edges);
    assert_eq!(
        out,
        vec![(30, added(1, Symbol::A)), (110, added(2, Symbol::B))]
    );
}

#[test]
fn a_third_press_inside_one_stroke_voids_it() {
    let mut e = pattern(5);
    let edges = [
        (0, A, DN),
        (20, B, DN),
        (100, A, UP),
        (150, A, DN),
        (200, A, UP),
        (250, B, UP),
    ];
    assert_eq!(run_pattern(&mut e, &edges), vec![]);
    assert_eq!(e.count(), 0);
}

#[test]
fn the_nth_symbol_completes_without_a_confirm_press() {
    let mut e = pattern(3);
    let edges = [tap(B, 0), tap(B, 200), tap(A, 400)].concat();
    let out = run_pattern(&mut e, &edges);
    assert_eq!(
        out[..2],
        [(60, added(1, Symbol::B)), (260, added(2, Symbol::B))]
    );
    assert!(matches!(&out[2], (460, PatternEvent::Complete(p))
        if p.symbols() == [Symbol::B, Symbol::B, Symbol::A] && p.to_bytes() == [2, 2, 1]));
    assert_eq!(e.count(), 0, "empty again for the next try");
}

#[test]
fn holding_b_clears_the_entry_while_it_is_held() {
    let mut e = pattern(5);
    let mut edges = [tap(A, 0), tap(A, 200)].concat();
    edges.extend([(500, B, DN), (500 + clear() + 400, B, UP)]);
    let out = run_pattern(&mut e, &edges);
    assert_eq!(
        out,
        vec![
            (60, added(1, Symbol::A)),
            (260, added(2, Symbol::A)),
            (500 + clear(), PatternEvent::Cleared)
        ]
    );
    assert_eq!(e.count(), 0);
    let out = run_pattern(&mut e, &tap(A, 3000));
    assert_eq!(
        out,
        vec![(3060, added(1, Symbol::A))],
        "the release after a clear is no symbol"
    );
}

#[test]
fn a_press_held_to_the_hold_time_is_no_symbol() {
    let mut e = pattern(5);
    let out = run_pattern(&mut e, &[(0, B, DN), (hold() - 1, B, UP)]);
    assert_eq!(out, vec![(hold() - 1, added(1, Symbol::B))]);
    let mut e = pattern(5);
    assert_eq!(run_pattern(&mut e, &[(0, B, DN), (hold(), B, UP)]), vec![]);
    let mut e = pattern(5);
    let out = run_pattern(&mut e, &[(0, B, DN), (clear() - 1, B, UP)]);
    assert_eq!(out, vec![], "a long B short of the clear is nothing");
    let mut e = pattern(5);
    let out = run_pattern(&mut e, &[(0, A, DN), (5 * clear(), A, UP)]);
    assert_eq!(out, vec![], "a long A is nothing and never clears");
    assert_eq!(e.count(), 0);
}

#[test]
fn a_release_at_exactly_the_clear_time_clears() {
    let mut e = pattern(5);
    let edges = [(0, B, DN), (clear(), B, UP)];
    assert_eq!(
        run_pattern(&mut e, &edges),
        vec![(clear(), PatternEvent::Cleared)]
    );
}

#[test]
fn the_long_chord_asks_for_the_pin_and_empties_the_entry() {
    let mut e = pattern(5);
    let edges = [tap(A, 0), both_held(200, 10, 3 * clear())].concat();
    let out = run_pattern(&mut e, &edges);
    assert_eq!(
        out,
        vec![
            (60, added(1, Symbol::A)),
            (200 + hold(), PatternEvent::PinRequested)
        ]
    );
    assert_eq!(e.count(), 0);
    let mut e = pattern(5);
    let edges = [
        (0, B, DN),
        (10, A, DN),
        (hold() + 20, B, UP),
        (hold() + 25, A, UP),
    ];
    assert_eq!(
        run_pattern(&mut e, &edges),
        vec![(hold(), PatternEvent::PinRequested)],
        "B first is the same chord, never a clear"
    );
}

#[test]
fn a_chord_whose_one_button_is_held_on_alone_is_nothing() {
    let mut e = pattern(5);
    let edges = [(0, A, DN), (10, B, DN), (120, A, UP), (3 * hold(), B, UP)];
    assert_eq!(run_pattern(&mut e, &edges), vec![]);
}

#[test]
fn no_deadline_runs_while_idle() {
    let mut e = pattern(5);
    assert_eq!(e.next_deadline(), None);
    e.edge(ms(0), A, DN);
    assert_eq!(e.next_deadline(), Some(ms(hold())));
    e.edge(ms(50), A, UP);
    assert_eq!(e.next_deadline(), None);
    e.edge(ms(100), B, DN);
    assert_eq!(e.next_deadline(), Some(ms(100 + hold())));
    e.tick(ms(100 + hold()));
    assert_eq!(e.next_deadline(), Some(ms(100 + clear())));
}

#[test]
fn the_wake_press_is_not_a_symbol() {
    let mut e = pattern(5);
    e.seed_consumed(A);
    assert_eq!(e.next_deadline(), None);
    let edges = [(300, A, UP), (600, A, DN), (660, A, UP)];
    assert_eq!(
        run_pattern(&mut e, &edges),
        vec![(660, added(1, Symbol::A))]
    );
}

#[test]
fn a_press_while_the_wake_press_is_still_down_is_not_a_symbol() {
    let mut e = pattern(5);
    e.seed_consumed(A);
    let edges = [(100, B, DN), (150, B, UP), (300, A, UP)];
    assert_eq!(run_pattern(&mut e, &edges), vec![]);
}

#[test]
fn a_chord_wake_gives_nothing_until_both_are_up() {
    let mut e = pattern(5);
    e.seed_consumed(A);
    e.seed_consumed(B);
    let edges = [(200, A, UP), (2_000, B, UP), (2_300, B, DN), (2_360, B, UP)];
    assert_eq!(
        run_pattern(&mut e, &edges),
        vec![(2_360, added(1, Symbol::B))],
        "a long wake chord is no PIN request"
    );
}

#[test]
fn a_held_wake_b_does_not_clear() {
    let mut e = pattern(5);
    e.seed_consumed(B);
    assert_eq!(e.next_deadline(), None);
}

#[test]
fn bounces_are_ignored() {
    let mut e = pattern(5);
    let edges = [
        (0, A, DN),
        (4, A, UP),
        (9, A, DN),
        (100, A, UP),
        (104, A, DN),
        (108, A, UP),
    ];
    assert_eq!(
        run_pattern(&mut e, &edges),
        vec![(100, added(1, Symbol::A))]
    );
}

#[test]
fn reset_empties_the_entry() {
    let mut e = pattern(5);
    run_pattern(&mut e, &tap(A, 0));
    assert_eq!(e.count(), 1);
    e.reset();
    assert_eq!(e.count(), 0);
}

// --- The combination lock -------------------------------------------------------------------------------------------

#[test]
fn the_wheels_start_at_zero_with_the_first_active() {
    let e = pin(4);
    assert_eq!((wheels(&e), e.active(), e.len()), (vec![0; 4], 0, 4));
    assert_eq!(e.digit(4), None);
    assert_eq!(e.next_deadline(), None);
}

#[test]
fn a_turns_to_the_digit_above_and_b_to_the_one_below_wrapping() {
    let mut e = pin(4);
    let out = run_pin(&mut e, &tap(A, 0));
    assert_eq!(out, vec![(60, PinEvent::Turned { wheel: 0 })]);
    assert_eq!(wheels(&e), [9, 0, 0, 0], "above 0 stands 9");
    run_pin(&mut e, &[tap(B, 200), tap(B, 400)].concat());
    assert_eq!(wheels(&e), [1, 0, 0, 0]);
    let edges: Vec<Edge> = (0..10).flat_map(|i| tap(B, 1_000 + i * 200)).collect();
    run_pin(&mut e, &edges);
    assert_eq!(wheels(&e), [1, 0, 0, 0], "ten steps go round once");
}

#[test]
fn the_short_chord_moves_to_the_next_wheel_and_back_to_the_first() {
    let mut e = pin(4);
    let mut t = 0;
    let mut moved = Vec::new();
    for _ in 0..5 {
        for (_, ev) in run_pin(&mut e, &both(t, 20)) {
            if let PinEvent::Moved { wheel } = ev {
                moved.push(wheel);
            }
        }
        t += 300;
    }
    assert_eq!(moved, [1, 2, 3, 0, 1]);
    run_pin(&mut e, &tap(B, t));
    assert_eq!(
        wheels(&e),
        [0, 1, 0, 0],
        "a turn moves the active wheel only"
    );
}

#[test]
fn the_long_chord_confirms_from_any_wheel_and_the_wheels_go_back_to_zero() {
    let mut e = pin(4);
    let edges = [
        tap(B, 0),
        both(200, 20),
        tap(B, 500),
        tap(B, 700),
        both(900, 20),
        tap(A, 1_200),
        both_held(1_400, 20, 2 * hold()),
    ]
    .concat();
    let out = run_pin(&mut e, &edges);
    assert_eq!(completed(&out), [vec![1, 2, 9, 0]]);
    assert!(out
        .iter()
        .any(|(t, ev)| *t == 1_400 + hold() && matches!(ev, PinEvent::Complete(_))));
    assert_eq!((wheels(&e), e.active()), (vec![0; 4], 0));
}

#[test]
fn a_long_press_turns_nothing_and_b_has_no_clear() {
    let mut e = pin(4);
    let edges = [
        (0, A, DN),
        (3 * hold(), A, UP),
        (4_000, B, DN),
        (4_000 + 3 * clear(), B, UP),
    ];
    assert_eq!(run_pin(&mut e, &edges), vec![]);
    assert_eq!(wheels(&e), [0; 4]);
}

#[test]
fn the_wake_press_is_no_turn() {
    let mut e = pin(4);
    e.seed_consumed(B);
    let edges = [vec![(300, B, UP)], tap(B, 600)].concat();
    run_pin(&mut e, &edges);
    assert_eq!(wheels(&e), [1, 0, 0, 0]);
}

#[test]
fn reset_turns_every_wheel_back() {
    let mut e = pin(4);
    run_pin(&mut e, &[tap(B, 0), both(200, 20), tap(A, 500)].concat());
    assert_eq!((wheels(&e), e.active()), (vec![1, 9, 0, 0], 1));
    e.reset();
    assert_eq!((wheels(&e), e.active()), (vec![0; 4], 0));
}

// --- Secrecy ----------------------------------------------------------------------------------

#[test]
fn secrecy_nothing_entered_shows_in_debug() {
    let p = Pattern::new(&[Symbol::A, Symbol::B, Symbol::Both, Symbol::A]);
    assert_eq!(format!("{p:?}"), "Pattern(len 4)");
    let n = Pin::new(&[4, 2, 7, 1]).expect("digits");
    assert_eq!(format!("{n:?}"), "Pin(len 4)");
    assert_eq!(
        format!("{:?}", PinEvent::Complete(n.clone())),
        "Complete(Pin(len 4))"
    );
    assert_eq!(
        format!("{:?}", PatternEvent::Complete(p)),
        "Complete(Pattern(len 4))"
    );
    assert_eq!(
        format!("{:?}", added(1, Symbol::Both)),
        "Added { count: 1, symbol: Symbol }"
    );
    let mut e = pin(4);
    run_pin(&mut e, &[tap(B, 0), tap(B, 200), tap(B, 400)].concat());
    assert_eq!(format!("{e:?}"), "PinEntry { len: 4, active: 0 }");
    assert_eq!(format!("{:?}", e.digit(0)), "Some(Redacted)");
}

#[test]
fn a_pin_with_a_value_that_is_no_digit_is_refused() {
    assert!(Pin::new(&[1, 10]).is_none());
}

// --- Properties -----------------------------------------------------------------------------------------------------

/// The edges of a clean entry of `symbols`, `gap` ms apart.
fn pattern_edges(symbols: &[Symbol], gap: u64, chord_gap: u64) -> Vec<Edge> {
    let mut edges = Vec::new();
    let mut t = 0;
    for s in symbols {
        match s {
            Symbol::A => edges.extend(tap(A, t)),
            Symbol::B => edges.extend(tap(B, t)),
            Symbol::Both => edges.extend(both(t, chord_gap)),
        }
        t += 200 + gap;
    }
    edges
}

/// The edges that set the wheels to `digits` and confirm: each digit by B taps or by A taps the other way round.
fn pin_edges(digits: &[(u8, bool)], gap: u64) -> Vec<Edge> {
    let mut edges = Vec::new();
    let mut t = 0;
    for (i, (d, by_a)) in digits.iter().enumerate() {
        let (button, taps) = if *by_a { (A, (10 - d) % 10) } else { (B, *d) };
        for _ in 0..taps {
            edges.extend(tap(button, t));
            t += 60 + gap;
        }
        if i + 1 < digits.len() {
            edges.extend(both(t, 10));
            t += 130 + gap;
        }
    }
    edges.extend(both_held(t, 10, hold() + 50));
    edges
}

fn symbol() -> impl Strategy<Value = Symbol> {
    prop_oneof![Just(Symbol::A), Just(Symbol::B), Just(Symbol::Both)]
}

fn button() -> impl Strategy<Value = Button> {
    prop_oneof![Just(A), Just(B)]
}

fn level() -> impl Strategy<Value = Level> {
    prop_oneof![Just(DN), Just(UP)]
}

fn stream() -> impl Strategy<Value = Vec<Edge>> {
    proptest::collection::vec((0u64..2500, button(), level()), 0..120).prop_map(|steps| {
        let mut t = 0;
        steps
            .into_iter()
            .map(|(dt, b, l)| {
                t += dt;
                (t, b, l)
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn a_clean_pattern_is_read_back_exactly(
        symbols in proptest::collection::vec(symbol(), 1..=10),
        gap in 0u64..800,
        chord_gap in 0u64..=80,
    ) {
        let mut e = pattern(symbols.len());
        let out = run_pattern(&mut e, &pattern_edges(&symbols, gap, chord_gap));
        prop_assert_eq!(out.len(), symbols.len());
        match out.last() {
            Some((_, PatternEvent::Complete(p))) => prop_assert_eq!(p.symbols(), symbols.as_slice()),
            other => prop_assert!(false, "no completion: {:?}", other),
        }
        prop_assert_eq!(e.count(), 0);
    }

    #[test]
    fn a_clean_pin_is_read_back_exactly(
        digits in proptest::collection::vec((0u8..10, any::<bool>()), 1..=8),
        gap in 20u64..400,
    ) {
        let mut e = pin(digits.len());
        let out = run_pin(&mut e, &pin_edges(&digits, gap));
        let want: Vec<u8> = digits.iter().map(|(d, _)| *d).collect();
        prop_assert_eq!(completed(&out), vec![want]);
        prop_assert_eq!(wheels(&e), vec![0; digits.len()]);
    }

    #[test]
    fn no_event_stream_breaks_the_pattern_entry(edges in stream(), n in 1usize..=10) {
        let mut e = pattern(n);
        let out = run_pattern(&mut e, &edges);
        for (_, ev) in &out {
            match ev {
                PatternEvent::Added { count, .. } => prop_assert!((1..n).contains(count)),
                PatternEvent::Complete(p) => prop_assert_eq!(p.symbols().len(), n),
                PatternEvent::Cleared | PatternEvent::PinRequested => {}
            }
        }
        prop_assert!(e.count() < n);
    }

    #[test]
    fn no_event_stream_breaks_the_pin_entry(edges in stream(), len in 1usize..=12) {
        let mut e = pin(len);
        let out = run_pin(&mut e, &edges);
        for (_, ev) in &out {
            match ev {
                PinEvent::Turned { wheel } | PinEvent::Moved { wheel } => prop_assert!(*wheel < len),
                PinEvent::Complete(p) => {
                    prop_assert_eq!(p.digits().len(), len);
                    prop_assert!(p.digits().iter().all(|d| *d < 10));
                }
            }
        }
        prop_assert!(e.active() < len);
        prop_assert!(wheels(&e).iter().all(|d| *d < 10));
    }

    #[test]
    fn a_late_tick_changes_nothing(edges in stream(), n in 1usize..=10) {
        let mut punctual = pattern(n);
        let want = run_pattern(&mut punctual, &edges);
        let mut late = pattern(n);
        let mut got = Vec::new();
        for &(t, b, l) in &edges {
            got.extend(late.edge(ms(t), b, l));
        }
        while let Some(d) = late.next_deadline() {
            got.extend(late.tick(d));
        }
        let kinds: Vec<_> = want.into_iter().map(|(_, e)| e).collect();
        prop_assert_eq!(got, kinds);
    }

    #[test]
    fn a_late_tick_changes_nothing_on_the_wheels(edges in stream(), len in 1usize..=6) {
        let mut punctual = pin(len);
        let want = run_pin(&mut punctual, &edges);
        let mut late = pin(len);
        let mut got = Vec::new();
        for &(t, b, l) in &edges {
            got.extend(late.edge(ms(t), b, l));
        }
        while let Some(d) = late.next_deadline() {
            got.extend(late.tick(d));
        }
        let kinds: Vec<_> = want.into_iter().map(|(_, e)| e).collect();
        prop_assert_eq!(got, kinds);
    }
}
