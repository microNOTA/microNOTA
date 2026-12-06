// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recorded timelines (there are no doubles) and the properties of

use super::Button::{A, B};
use super::*;
use proptest::prelude::*;
use GestureKind::{Long, Short};
use Level::{Pressed as DN, Released as UP};

type Out = Vec<(u64, Gesture)>;
type Edge = (u64, Button, Level);

fn ms(n: u64) -> Millis {
    Millis::new(n)
}

fn hold() -> u64 {
    P_HOLD.get()
}

fn g(target: Target, kind: GestureKind, at: u64) -> Gesture {
    Gesture::new(target, kind, ms(at))
}

fn ga(kind: GestureKind, at: u64) -> Gesture {
    g(Target::A, kind, at)
}

fn gb(kind: GestureKind, at: u64) -> Gesture {
    g(Target::B, kind, at)
}

fn gc(kind: GestureKind, at: u64) -> Gesture {
    g(Target::Chord, kind, at)
}

/// Runs every deadline up to and including `until` (all of them if `None`).
fn run_deadlines(c: &mut Classifier, until: Option<u64>, out: &mut Out) {
    for _ in 0..1000 {
        let Some(d) = c.next_deadline() else { return };
        if until.is_some_and(|u| d.get() > u) {
            return;
        }
        out.extend(c.tick(d).into_iter().map(|g| (d.get(), g)));
    }
    panic!("the classifier keeps asking for ticks");
}

/// One raw edge, after the deadlines due before or at it, as the executor does.
fn drive(c: &mut Classifier, now: u64, button: Button, level: Level, out: &mut Out) {
    run_deadlines(c, Some(now), out);
    out.extend(
        c.level(ms(now), button, level)
            .into_iter()
            .map(|g| (now, g)),
    );
}

/// Raw edges in time order, then every deadline; the gestures with the time they were reported.
fn script(edges: &[Edge]) -> (Out, Classifier) {
    let mut c = Classifier::new();
    let mut out = Vec::new();
    for &(t, button, level) in edges {
        drive(&mut c, t, button, level, &mut out);
    }
    run_deadlines(&mut c, None, &mut out);
    (out, c)
}

fn gestures(edges: &[Edge]) -> Out {
    let (out, c) = script(edges);
    assert_eq!(c.next_deadline(), None, "nothing may stay armed");
    out
}

const D: u64 = 15;

// --- single buttons ---------------------------------------------------------------------

#[test]
fn a_short_press_is_reported_at_the_settled_release_with_no_wait() {
    let out = gestures(&[(100, A, DN), (200, A, UP)]);
    assert_eq!(out, [(200 + D, ga(Short, 100))]);
    let out = gestures(&[(100, B, DN), (200, B, UP)]);
    assert_eq!(out, [(200 + D, gb(Short, 100))]);
}

#[test]
fn a_long_press_is_reported_exactly_at_p_hold_and_not_again_on_release() {
    let out = gestures(&[(100, A, DN), (2000, A, UP)]);
    assert_eq!(out, [(100 + hold(), ga(Long, 100))]);
}

#[test]
fn p_hold_minus_1_is_short_and_p_hold_is_long() {
    let out = gestures(&[(0, B, DN), (hold() - 1, B, UP)]);
    assert_eq!(out, [(hold() - 1 + D, gb(Short, 0))]);
    let out = gestures(&[(0, B, DN), (hold(), B, UP)]);
    assert_eq!(out, [(hold(), gb(Long, 0))]);
}

#[test]
fn a_late_tick_gives_the_same_result_as_an_exact_one() {
    let mut c = Classifier::new();
    assert!(c.level(ms(0), A, DN).is_empty());
    let late = c.tick(ms(hold() + 300));
    assert_eq!(late, [ga(Long, 0)]);
    assert!(c.level(ms(hold() + 400), A, UP).is_empty());
    assert_eq!(c.tick(ms(9000)), []);
}

#[test]
fn a_press_shorter_than_the_debounce_time_is_a_bounce() {
    assert_eq!(gestures(&[(0, A, DN), (D - 1, A, UP)]), []);
}

#[test]
fn bounce_at_the_release_does_not_split_a_press() {
    let out = gestures(&[
        (0, A, DN),
        (100, A, UP),
        (105, A, DN),
        (110, A, UP),
        (112, A, DN),
        (200, A, UP),
    ]);
    assert_eq!(out, [(200 + D, ga(Short, 0))]);
}

#[test]
fn two_quick_presses_of_one_button_are_two_shorts() {
    let out = gestures(&[(0, B, DN), (40, B, UP), (80, B, DN), (120, B, UP)]);
    assert_eq!(out, [(40 + D, gb(Short, 0)), (120 + D, gb(Short, 80))]);
    let out = gestures(&[(0, A, DN), (40, A, UP), (80, A, DN), (120, A, UP)]);
    assert_eq!(out, [(40 + D, ga(Short, 0)), (120 + D, ga(Short, 80))]);
}

#[test]
fn a_tap_then_a_hold_of_the_same_button_are_a_short_and_a_long() {
    let out = gestures(&[(0, B, DN), (40, B, UP), (80, B, DN), (3000, B, UP)]);
    assert_eq!(out, [(40 + D, gb(Short, 0)), (80 + hold(), gb(Long, 80))]);
}

#[test]
fn repeated_levels_change_nothing() {
    let out = gestures(&[
        (0, A, DN),
        (10, A, DN),
        (50, A, DN),
        (200, A, UP),
        (300, A, UP),
    ]);
    assert_eq!(out, [(200 + D, ga(Short, 0))]);
}

// --- chords -----------------------------------------------------------------------------

#[test]
fn a_short_chord_is_reported_when_both_are_up() {
    let out = gestures(&[(0, A, DN), (30, B, DN), (200, A, UP), (250, B, UP)]);
    assert_eq!(out, [(250 + D, gc(Short, 0))]);
}

#[test]
fn the_second_button_at_p_chord_makes_a_chord_and_one_ms_later_it_does_not() {
    let p = P_CHORD.get();
    let out = gestures(&[(0, A, DN), (p, B, DN), (200, A, UP), (200, B, UP)]);
    assert_eq!(out, [(200 + D, gc(Short, 0))]);
    let out = gestures(&[(0, A, DN), (p + 1, B, DN), (200, A, UP), (200, B, UP)]);
    assert_eq!(out, [(200 + D, ga(Short, 0)), (200 + D, gb(Short, p + 1))]);
}

#[test]
fn the_second_button_p_chord_plus_50_after_the_first_is_a_separate_press() {
    let p = P_CHORD.get() + 50;
    let out = gestures(&[(0, A, DN), (p, B, DN), (2000, A, UP), (2000, B, UP)]);
    assert_eq!(out, [(hold(), ga(Long, 0)), (p + hold(), gb(Long, p))]);
}

#[test]
fn a_chord_whose_first_button_is_let_go_before_the_second_is_debounced_still_counts() {
    let out = gestures(&[(0, A, DN), (50, B, DN), (55, A, UP), (100, B, UP)]);
    assert_eq!(out, [(100 + D, gc(Short, 0))]);
}

#[test]
fn a_press_that_ended_before_the_other_went_down_is_no_chord() {
    let out = gestures(&[(0, A, DN), (40, A, UP), (50, B, DN), (100, B, UP)]);
    assert_eq!(out, [(40 + D, ga(Short, 0)), (100 + D, gb(Short, 50))]);
}

#[test]
fn a_long_chord_acts_p_hold_after_the_first_press_while_both_are_down() {
    let out = gestures(&[(0, B, DN), (20, A, DN), (3000, A, UP), (3000, B, UP)]);
    assert_eq!(out, [(hold(), gc(Long, 0))]);
}

#[test]
fn a_chord_released_one_ms_before_p_hold_is_short_and_at_p_hold_it_is_long() {
    let out = gestures(&[
        (0, A, DN),
        (0, B, DN),
        (hold() - 1, A, UP),
        (hold() + 50, B, UP),
    ]);
    assert_eq!(out, [(hold() + 50 + D, gc(Short, 0))]);
    let out = gestures(&[
        (0, A, DN),
        (0, B, DN),
        (hold(), A, UP),
        (hold() + 50, B, UP),
    ]);
    assert_eq!(out, [(hold(), gc(Long, 0))]);
}

#[test]
fn a_chord_member_let_go_and_pressed_again_never_makes_a_long_chord() {
    let out = gestures(&[
        (0, A, DN),
        (20, B, DN),
        (100, A, UP),
        (200, A, DN),
        (2000, A, UP),
        (2000, B, UP),
    ]);
    assert_eq!(out, [(2000 + D, gc(Short, 0))]);
}

#[test]
fn after_a_chord_nothing_is_reported_until_both_buttons_are_up() {
    let out = gestures(&[
        (0, A, DN),
        (0, B, DN),
        (hold() + 100, A, UP),
        (hold() + 200, A, DN),
        (hold() + 600, A, UP),
        (hold() + 700, B, UP),
        (hold() + 800, A, DN),
        (hold() + 850, A, UP),
    ]);
    assert_eq!(
        out,
        [
            (hold(), gc(Long, 0)),
            (hold() + 850 + D, ga(Short, hold() + 800))
        ]
    );
}

#[test]
fn bounce_at_every_edge_of_a_chord_changes_nothing() {
    let out = gestures(&[
        (0, A, DN),
        (3, A, UP),
        (5, A, DN),
        (20, B, DN),
        (22, B, UP),
        (24, B, DN),
        (200, A, UP),
        (203, A, DN),
        (206, A, UP),
        (250, B, UP),
    ]);
    assert_eq!(
        out,
        [(250 + D, gc(Short, 5))],
        "the press starts at its last edge"
    );
}

// --- the wake press and the settings -------------------------------------------------------

#[test]
fn the_wake_press_gives_nothing_whether_short_or_long() {
    for release in [50, 3000] {
        let mut c = Classifier::new();
        c.seed_consumed(A);
        let mut out = Vec::new();
        drive(&mut c, release, A, UP, &mut out);
        run_deadlines(&mut c, None, &mut out);
        assert_eq!(out, [], "release at {release}");
    }
}

#[test]
fn a_new_press_after_the_wake_press_is_a_normal_gesture() {
    let mut c = Classifier::new();
    c.seed_consumed(A);
    let mut out = Vec::new();
    drive(&mut c, 100, A, UP, &mut out);
    drive(&mut c, 300, A, DN, &mut out);
    drive(&mut c, 400, A, UP, &mut out);
    run_deadlines(&mut c, None, &mut out);
    assert_eq!(out, [(400 + D, ga(Short, 300))]);
}

#[test]
fn the_wake_press_never_joins_a_chord() {
    let mut c = Classifier::new();
    c.seed_consumed(A);
    let mut out = Vec::new();
    drive(&mut c, 10, B, DN, &mut out);
    drive(&mut c, 100, B, UP, &mut out);
    drive(&mut c, 150, A, UP, &mut out);
    run_deadlines(&mut c, None, &mut out);
    assert_eq!(out, [(100 + D, gb(Short, 10))]);
}

#[test]
fn a_chord_wake_holds_everything_back_until_both_are_up() {
    let mut c = Classifier::new();
    c.seed_consumed(A);
    c.seed_consumed(B);
    let mut out = Vec::new();
    drive(&mut c, 100, A, UP, &mut out);
    drive(&mut c, 200, A, DN, &mut out);
    drive(&mut c, 300, A, UP, &mut out);
    drive(&mut c, 400, B, UP, &mut out);
    drive(&mut c, 500, A, DN, &mut out);
    drive(&mut c, 600, A, UP, &mut out);
    run_deadlines(&mut c, None, &mut out);
    assert_eq!(out, [(600 + D, ga(Short, 500))]);
}

#[test]
fn a_timing_change_applies_to_the_next_press_and_not_to_the_one_down() {
    let mut c = Classifier::new();
    let mut out = Vec::new();
    drive(&mut c, 0, A, DN, &mut out);
    c.set_timings(ms(800));
    run_deadlines(&mut c, None, &mut out);
    drive(&mut c, 1000, A, UP, &mut out);
    drive(&mut c, 2000, A, DN, &mut out);
    run_deadlines(&mut c, None, &mut out);
    drive(&mut c, 4000, A, UP, &mut out);
    run_deadlines(&mut c, None, &mut out);
    assert_eq!(out, [(hold(), ga(Long, 0)), (2800, ga(Long, 2000))]);
}

// --- deadlines ---------------------------------------------------------------------------

#[test]
fn no_deadline_while_idle_or_while_a_hold_continues() {
    let mut c = Classifier::new();
    assert_eq!(c.next_deadline(), None);
    c.level(ms(0), A, DN);
    assert_eq!(c.next_deadline(), Some(ms(D)));
    c.tick(ms(D));
    assert_eq!(c.next_deadline(), Some(ms(hold())));
    c.tick(ms(hold()));
    assert_eq!(c.next_deadline(), None, "a long that acted arms nothing");
    c.level(ms(hold() + 100), A, UP);
    assert_eq!(c.next_deadline(), Some(ms(hold() + 100 + D)));
    c.tick(ms(hold() + 100 + D));
    assert_eq!(c.next_deadline(), None);
}

#[test]
fn a_released_short_leaves_nothing_armed() {
    let mut c = Classifier::new();
    c.level(ms(0), A, DN);
    c.tick(ms(D));
    c.level(ms(100), A, UP);
    assert_eq!(c.tick(ms(100 + D)), [ga(Short, 0)]);
    assert_eq!(c.next_deadline(), None);
}

#[test]
fn a_chord_that_stays_down_arms_one_deadline_until_the_long() {
    let mut c = Classifier::new();
    c.level(ms(0), A, DN);
    c.level(ms(10), B, DN);
    c.tick(ms(D));
    c.tick(ms(10 + D));
    assert_eq!(c.next_deadline(), Some(ms(hold())));
    assert_eq!(c.tick(ms(hold())), [gc(Long, 0)]);
    assert_eq!(c.next_deadline(), None);
}

// --- properties --------------------------------------------------------------------------

/// A chord member as the classifier sees it: a press that was down together with the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Member {
    button: Button,
    at: u64,
}

fn note_chord(c: &Classifier, members: &mut Vec<Member>) {
    if let Chord::Candidate { ats, .. } = c.chord {
        for (i, at) in ats.iter().enumerate() {
            let m = Member {
                button: button_of(i),
                at: at.get(),
            };
            if !members.contains(&m) {
                members.push(m);
            }
        }
    }
}

fn ticks(c: &mut Classifier, until: Option<u64>, out: &mut Out, members: &mut Vec<Member>) {
    for _ in 0..1000 {
        let Some(d) = c.next_deadline() else { return };
        if until.is_some_and(|u| d.get() > u) {
            return;
        }
        out.extend(c.tick(d).into_iter().map(|g| (d.get(), g)));
        note_chord(c, members);
    }
    panic!("the classifier keeps asking for ticks");
}

fn run_random(edges: &[(u64, bool, bool)]) -> (Out, Vec<Member>, Vec<(u64, Button)>) {
    let mut c = Classifier::new();
    let mut out = Vec::new();
    let mut members = Vec::new();
    let mut presses = Vec::new();
    let mut t = 0;
    let mut levels = [UP; 2];
    for &(gap, a, b) in edges {
        t += gap;
        for (i, want) in [(A, a), (B, b)] {
            let level = if want { DN } else { UP };
            if levels[index(i)] != level {
                levels[index(i)] = level;
                if level == DN {
                    presses.push((t, i));
                }
                ticks(&mut c, Some(t), &mut out, &mut members);
                out.extend(c.level(ms(t), i, level).into_iter().map(|g| (t, g)));
                note_chord(&c, &mut members);
            }
        }
    }
    for i in [A, B] {
        if levels[index(i)] == DN {
            t += 5000;
            ticks(&mut c, Some(t), &mut out, &mut members);
            out.extend(c.level(ms(t), i, UP).into_iter().map(|g| (t, g)));
        }
    }
    ticks(&mut c, None, &mut out, &mut members);
    assert_eq!(c.next_deadline(), None);
    (out, members, presses)
}

fn edges() -> impl Strategy<Value = Vec<(u64, bool, bool)>> {
    proptest::collection::vec((0u64..700, any::<bool>(), any::<bool>()), 0..24)
}

proptest! {
    #[test]
    fn a_press_gives_at_most_one_gesture(edges in edges()) {
        let (out, _, _) = run_random(&edges);
        let mut seen = std::collections::HashSet::new();
        for (_, g) in out {
            prop_assert!(seen.insert((g.target, g.pressed_at)), "{g:?} twice");
        }
    }

    #[test]
    fn gestures_come_in_time_order(edges in edges()) {
        let (out, _, _) = run_random(&edges);
        for pair in out.windows(2) {
            prop_assert!(pair[0].0 <= pair[1].0);
        }
    }

    #[test]
    fn a_long_arrives_exactly_p_hold_after_its_press_and_a_short_at_its_settled_release(
        edges in edges()
    ) {
        let (out, _, _) = run_random(&edges);
        for (at, g) in out {
            match g.kind {
                Long => prop_assert_eq!(at, g.pressed_at.get() + hold()),
                Short => prop_assert!(at >= g.pressed_at.get() + 2 * D),
            }
        }
    }

    #[test]
    fn the_buttons_of_a_chord_give_no_single_gesture(edges in edges()) {
        let (out, members, _) = run_random(&edges);
        for (_, g) in out {
            if g.target == Target::Chord {
                continue;
            }
            let button = if g.target == Target::A { A } else { B };
            prop_assert!(
                !members.contains(&Member { button, at: g.pressed_at.get() }),
                "{g:?} was a chord member"
            );
        }
    }

    #[test]
    fn presses_further_apart_than_p_chord_are_never_a_chord(edges in edges()) {
        let (out, _, presses) = run_random(&edges);
        for (_, g) in out.iter().filter(|(_, g)| g.target == Target::Chord) {
            let first = g.pressed_at.get();
            let within = presses
                .iter()
                .filter(|&&(t, _)| t >= first && t <= first + P_CHORD.get())
                .map(|&(_, b)| b)
                .collect::<std::collections::HashSet<_>>();
            prop_assert!(within.len() == 2, "chord at {first} without a partner within P_CHORD");
        }
    }

    #[test]
    fn the_wake_press_never_yields_a_gesture(
        edges in edges(),
        release in 1u64..3000,
    ) {
        let mut c = Classifier::new();
        c.seed_consumed(A);
        let mut out = Vec::new();
        drive(&mut c, release, A, UP, &mut out);
        prop_assert!(out.iter().all(|(_, g)| g.pressed_at != Millis::ZERO));
        let (rest, _, _) = run_random(&edges);
        prop_assert!(rest.iter().all(|(_, g)| g.pressed_at.get() > 0 || edges.first().is_some_and(|e| e.0 == 0)));
    }

    #[test]
    fn presses_under_the_debounce_time_give_nothing(
        gaps in proptest::collection::vec(1u64..D, 1..8)
    ) {
        let mut edges = Vec::new();
        let mut t = 100;
        let mut down = true;
        for gap in gaps {
            edges.push((t, A, if down { DN } else { UP }));
            t += gap;
            down = !down;
        }
        if !down {
            edges.push((t, A, UP));
        }
        prop_assert_eq!(gestures(&edges), Vec::<(u64, Gesture)>::new());
    }
}
