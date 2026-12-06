// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Refusals, the counter before the check, the pattern's tries,
//! the titles, the waits, the wipe, the encodings.

use super::*;
use crate::lock::input::Symbol;
use crate::params::{dlock_wait, P_DLOCK_FREE, P_DLOCK_WIPE};
use proptest::prelude::*;
use Symbol::{Both, A, B};

const PAT_SALT: Salt = [0xA1; SALT_LEN];
const PIN_SALT: Salt = [0xB2; SALT_LEN];
const T0: i64 = 1_800_000_000;

fn at(secs: i64) -> Option<UnixSecs> {
    Some(UnixSecs::new(T0 + secs))
}

fn good_pattern() -> Pattern {
    Pattern::new(&[A, B, Both, A])
}

fn other_pattern() -> Pattern {
    Pattern::new(&[A, B, Both, B])
}

fn good_pin() -> Pin {
    Pin::new(&[4, 2, 7, 1]).expect("digits")
}

fn other_pin() -> Pin {
    Pin::new(&[4, 2, 7, 2]).expect("digits")
}

fn pin(digits: &[u8]) -> Pin {
    Pin::new(digits).expect("digits")
}

fn record_with(wipe: Wipe) -> LockRecord {
    LockRecord::setup(
        &good_pattern(),
        PAT_SALT,
        &good_pin(),
        PIN_SALT,
        wipe,
        false,
    )
    .expect("setup")
}

fn record_titled() -> LockRecord {
    LockRecord::setup(
        &good_pattern(),
        PAT_SALT,
        &good_pin(),
        PIN_SALT,
        Wipe::OFF,
        true,
    )
    .expect("setup")
}

fn record() -> LockRecord {
    record_with(Wipe::OFF)
}

fn wipe_at(t: u8) -> Wipe {
    Wipe::at(t).expect("threshold")
}

/// One entry as the wake path runs it against a store: count, write, check, outcome, write.
fn try_entry(
    rec: &mut LockRecord,
    raw: &mut Raw,
    entry: &Entry,
    now: Option<UnixSecs>,
) -> Result<Outcome, Wait> {
    match rec.begin(now, entry) {
        Begin::Wait { wait, writes } => {
            writes.apply(raw);
            Err(wait)
        }
        Begin::PinRequired => panic!("a pattern after the pattern's tries"),
        Begin::Try { pending, writes } => {
            writes.apply(raw);
            let checked = rec.verify(pending.written(), entry);
            let out = rec.finish(checked, now);
            match out {
                Outcome::Unlocked { writes } | Outcome::Failed { writes, .. } => writes.apply(raw),
                Outcome::Wipe => {}
            }
            Ok(out)
        }
    }
}

/// A wrong PIN: it counts like a wrong pattern and is taken at any count.
fn wrong() -> Entry {
    Entry::Pin(other_pin())
}

fn right() -> Entry {
    Entry::Pin(good_pin())
}

fn wrong_pattern() -> Entry {
    Entry::Pattern(other_pattern())
}

fn right_pattern() -> Entry {
    Entry::Pattern(good_pattern())
}

fn fail_n(rec: &mut LockRecord, raw: &mut Raw, n: usize, mut now: i64) -> i64 {
    for _ in 0..n {
        let out = try_entry(rec, raw, &wrong(), at(now)).expect("no wait");
        now += 400;
        assert!(matches!(out, Outcome::Failed { .. }));
    }
    now
}

// --- Refusals -------------------------------------------------------------------------------------------------------

#[test]
fn a_repeated_symbol_and_a_strict_alternation_are_refused() {
    for p in [
        Pattern::new(&[A; 3]),
        Pattern::new(&[Both; 5]),
        Pattern::new(&[A, B, A]),
        Pattern::new(&[B, A, B, A]),
        Pattern::new(&[Both, A, Both, A, Both]),
    ] {
        assert_eq!(check_pattern(&p), Err(Refusal::PatternTrivial));
    }
}

#[test]
fn near_misses_of_the_trivial_patterns_are_accepted() {
    for p in [
        Pattern::new(&[A, A, B]),
        Pattern::new(&[A, B, A, Both]),
        Pattern::new(&[B, A, A, B]),
        Pattern::new(&[A, B, Both, A, B]),
    ] {
        assert_eq!(check_pattern(&p), Ok(()));
    }
}

#[test]
fn a_pattern_of_the_wrong_length_is_refused() {
    let long = [A, A, B, Both, B, A];
    assert_eq!(
        check_pattern(&Pattern::new(&long)),
        Err(Refusal::PatternLength)
    );
    assert_eq!(
        check_pattern(&Pattern::new(&long[..2])),
        Err(Refusal::PatternLength)
    );
    assert_eq!(
        check_pattern(&Pattern::new(&[])),
        Err(Refusal::PatternLength)
    );
    assert_eq!(check_pattern(&Pattern::new(&long[..3])), Ok(()));
    assert_eq!(check_pattern(&Pattern::new(&long[..5])), Ok(()));
}

/// The numbers of patterns setup accepts: 18, 72 and 234.
#[test]
fn setup_accepts_18_72_and_234_patterns_of_three_four_and_five() {
    for (n, want) in [(3u32, 18), (4, 72), (5, 234)] {
        let accepted = (0..3usize.pow(n))
            .filter(|code| {
                let symbols: Vec<Symbol> = (0..n)
                    .map(|i| [A, B, Both][code / 3usize.pow(i) % 3])
                    .collect();
                check_pattern(&Pattern::new(&symbols)).is_ok()
            })
            .count();
        assert_eq!(accepted, want, "n = {n}");
    }
}

#[test]
fn a_pin_of_another_length_is_refused() {
    assert_eq!(check_pin(&pin(&[4, 2, 7])), Err(Refusal::PinLength));
    assert_eq!(check_pin(&pin(&[4, 2, 7, 1, 8])), Err(Refusal::PinLength));
    assert_eq!(check_pin(&pin(&[])), Err(Refusal::PinLength));
    assert_eq!(check_pin(&good_pin()), Ok(()));
}

#[test]
fn equal_digits_and_runs_up_or_down_are_refused() {
    for p in [
        [0, 0, 0, 0],
        [7, 7, 7, 7],
        [1, 2, 3, 4],
        [6, 7, 8, 9],
        [9, 8, 7, 6],
        [3, 2, 1, 0],
    ] {
        assert_eq!(check_pin(&pin(&p)), Err(Refusal::PinTrivial), "{p:?}");
    }
}

#[test]
fn near_misses_of_the_trivial_pins_and_runs_across_the_wrap_are_accepted() {
    for p in [
        [1, 2, 3, 5],
        [1, 2, 4, 3],
        [0, 0, 0, 1],
        [7, 8, 9, 0],
        [8, 9, 0, 1],
        [1, 0, 9, 8],
    ] {
        assert_eq!(check_pin(&pin(&p)), Ok(()), "{p:?}");
    }
}

#[test]
fn setup_names_the_first_refusal() {
    let weak = Pattern::new(&[A; 4]);
    assert_eq!(
        LockRecord::setup(&weak, PAT_SALT, &good_pin(), PIN_SALT, Wipe::OFF, false),
        Err(Refusal::PatternTrivial)
    );
    assert_eq!(
        LockRecord::setup(
            &good_pattern(),
            PAT_SALT,
            &pin(&[1, 2, 3]),
            PIN_SALT,
            Wipe::OFF,
            false
        ),
        Err(Refusal::PinLength)
    );
    assert_eq!(
        LockRecord::setup(
            &good_pattern(),
            PAT_SALT,
            &pin(&[1, 2, 3, 4]),
            PIN_SALT,
            Wipe::OFF,
            false
        ),
        Err(Refusal::PinTrivial)
    );
}

#[test]
fn a_wipe_threshold_is_off_or_from_the_warning_to_the_cap() {
    assert_eq!(Wipe::OFF.threshold(), None);
    assert_eq!(Wipe::at(P_DLOCK_WARN as u8 - 1), None);
    assert_eq!(
        Wipe::at(P_DLOCK_WARN as u8).and_then(Wipe::threshold),
        Some(P_DLOCK_WARN as u8)
    );
    assert_eq!(Wipe::at(WIPE_MAX).and_then(Wipe::threshold), Some(WIPE_MAX));
    assert_eq!(Wipe::at(WIPE_MAX + 1), None);
    assert_eq!(Wipe::at(0), None);
}

// --- The counter before the check -----------------------------------------------------------------------------------

#[test]
fn the_counter_is_up_and_written_before_the_entry_is_checked() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    let Begin::Try { pending, writes } = rec.begin(at(0), &right_pattern()) else {
        panic!("no wait on a fresh lock");
    };
    assert_eq!(writes.fail, Some(1));
    assert_eq!(rec.failures(), 1);
    writes.apply(&mut raw);
    let _armed = pending.written();
    // The power is cut here: nothing was checked, and the try is spent.
    let reloaded = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    assert_eq!(reloaded.failures(), 1);
}

#[test]
fn a_cut_after_the_check_began_costs_the_try_on_every_try() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    for want in 1..=3 {
        let Begin::Try { pending, writes } = rec.begin(at(0), &right()) else {
            panic!("free tries");
        };
        writes.apply(&mut raw);
        let _ = rec.verify(pending.written(), &right());
        // Cut before `finish`: the store is reloaded, the right entry having been checked does not give the try back.
        rec = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
        assert_eq!(rec.failures(), want);
    }
}

#[test]
fn a_correct_entry_resets_the_counter_and_nothing_else_does() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    let now = fail_n(&mut rec, &mut raw, 2, 0);
    assert_eq!(raw.fail, Some(2));
    let out = try_entry(&mut rec, &mut raw, &right(), at(now)).expect("no wait");
    assert!(matches!(out, Outcome::Unlocked { .. }));
    assert_eq!((rec.failures(), raw.fail), (0, Some(0)));
    // Waiting, sleeping and reloading leave a counter alone.
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 5, 0);
    let again = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    assert_eq!(again.failures(), 5);
}

#[test]
fn a_pin_counts_with_the_pattern_and_unlocks_too() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    try_entry(&mut rec, &mut raw, &wrong_pattern(), at(0)).expect("no wait");
    try_entry(&mut rec, &mut raw, &wrong(), at(1)).expect("no wait");
    assert_eq!(rec.failures(), 2);
    let out = try_entry(&mut rec, &mut raw, &right(), at(2)).expect("no wait");
    assert!(matches!(out, Outcome::Unlocked { .. }));
    assert_eq!(rec.failures(), 0);
}

#[test]
fn the_pattern_does_not_open_as_a_pin_and_back() {
    let mut rec = record();
    let pin_as_pattern_bytes = Pin::new(&good_pattern().to_bytes()).expect("digits");
    let entry = Entry::Pin(pin_as_pattern_bytes);
    let Begin::Try { pending, .. } = rec.begin(at(0), &entry) else {
        panic!()
    };
    assert!(!rec.verify(pending.written(), &entry).0);
}

// --- The pattern's tries and the PIN --------------------------------------------------------------------------------

#[test]
fn the_right_pattern_opens_while_tries_are_left() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    try_entry(&mut rec, &mut raw, &wrong_pattern(), at(0)).expect("no wait");
    assert!(rec.pattern_allowed());
    let out = try_entry(&mut rec, &mut raw, &right_pattern(), at(1)).expect("no wait");
    assert!(matches!(out, Outcome::Unlocked { .. }));
}

#[test]
fn after_two_wrong_patterns_a_pattern_is_not_taken_and_not_counted() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    for t in 0..2 {
        try_entry(&mut rec, &mut raw, &wrong_pattern(), at(t)).expect("no wait");
    }
    assert!(!rec.pattern_allowed());
    assert!(matches!(
        rec.begin(at(2), &right_pattern()),
        Begin::PinRequired
    ));
    assert_eq!((rec.failures(), raw.fail), (2, Some(2)));
    let out = try_entry(&mut rec, &mut raw, &right(), at(3)).expect("no wait");
    assert!(matches!(out, Outcome::Unlocked { .. }));
    assert!(rec.pattern_allowed(), "an unlock gives the pattern back");
}

#[test]
fn the_pin_stays_required_after_a_wait_and_a_restart() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    let now = fail_n(&mut rec, &mut raw, 6, 0);
    let mut again = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    assert!(!again.pattern_allowed());
    assert!(matches!(
        again.begin(at(now + 3_600), &right_pattern()),
        Begin::PinRequired
    ));
    assert_eq!(again.failures(), 6);
}

#[test]
fn opening_the_pin_gives_up_the_patterns_tries_and_is_written() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    let writes = rec.open_pin();
    assert_eq!(writes.fail, Some(2));
    writes.apply(&mut raw);
    assert!(!rec.pattern_allowed());
    assert!(rec.open_pin().is_empty(), "a second time changes nothing");
    let again = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    assert_eq!(again.failures(), 2);
    // From one wrong pattern too; a higher count stays.
    let mut rec = record();
    let mut raw = rec.to_raw();
    try_entry(&mut rec, &mut raw, &wrong_pattern(), at(0)).expect("no wait");
    assert_eq!(rec.open_pin().fail, Some(2));
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 3, 0);
    assert!(rec.open_pin().is_empty());
    assert_eq!(rec.failures(), 3);
}

#[test]
fn the_pin_opened_on_purpose_has_exactly_three_free_tries() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    rec.open_pin().apply(&mut raw);
    for t in 0..3 {
        let out = try_entry(&mut rec, &mut raw, &wrong(), at(t)).expect("no wait");
        assert!(matches!(out, Outcome::Failed { wait: None, .. }));
    }
    let out = try_entry(&mut rec, &mut raw, &wrong(), at(3)).expect("no wait");
    assert!(matches!(out, Outcome::Failed { wait: Some(_), .. }));
}

// --- Titles while locked -----------------------------------------------------------------------------

#[test]
fn titles_show_only_with_the_switch_on_and_no_failure_since_the_unlock() {
    assert!(!record().titles_shown());
    let mut rec = record_titled();
    let mut raw = rec.to_raw();
    assert!(rec.titles() && rec.titles_shown());
    try_entry(&mut rec, &mut raw, &wrong_pattern(), at(0)).expect("no wait");
    assert!(!rec.titles_shown());
    let again = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    assert!(!again.titles_shown(), "a restart does not bring them back");
    try_entry(&mut rec, &mut raw, &right_pattern(), at(1)).expect("no wait");
    assert!(rec.titles_shown());
    let mut rec = record_titled();
    rec.open_pin();
    assert!(
        !rec.titles_shown(),
        "opening the PIN on purpose hides them too"
    );
}

// --- The waits ------------------------------------------------------------------------------------------------------

#[test]
fn no_wait_for_the_free_failures_then_the_table() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    let mut now = 0;
    for failure in 1..=10u32 {
        let out = try_entry(&mut rec, &mut raw, &wrong(), at(now)).expect("no wait running");
        let Outcome::Failed {
            failures,
            wait,
            writes,
            ..
        } = out
        else {
            panic!("a failure");
        };
        assert_eq!(failures, failure);
        let want = dlock_wait(failure);
        assert_eq!(want.is_none(), failure <= P_DLOCK_FREE);
        assert_eq!(wait.map(|w| w.remaining), want);
        assert_eq!(wait.map(|w| w.restarted), want.map(|_| false));
        if let Some(w) = want {
            assert_eq!(
                writes.until,
                Some((T0 + now + (w.get() / 1000) as i64) as u32)
            );
            now += (w.get() / 1000) as i64;
        } else {
            assert_eq!(writes.until, None);
        }
        now += 1;
    }
    assert_eq!(dlock_wait(6), Some(Millis::from_secs(60)));
    assert_eq!(dlock_wait(9), Some(Millis::from_secs(3_600)));
}

#[test]
fn during_the_wait_nothing_is_counted_and_nothing_is_checked() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 6, 0);
    // The sixth failure came at 2 000 and its wait ends at 2 060.
    let wait = try_entry(&mut rec, &mut raw, &right(), at(2_040)).expect_err("waiting");
    assert_eq!(rec.failures(), 6);
    assert_eq!(raw.fail, Some(6));
    assert_eq!(
        (wait.remaining, wait.restarted),
        (Millis::from_secs(20), false)
    );
}

#[test]
fn the_remaining_time_runs_down_to_the_second_and_then_a_try_is_allowed() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 5, 0);
    // The sixth failure at T0+1000: the wait ends at T0+1060.
    try_entry(&mut rec, &mut raw, &wrong(), at(1_000)).expect("no wait");
    assert_eq!(raw.until, Some((T0 + 1_060) as u32));
    for (now, left) in [(1_000, 60), (1_040, 20), (1_059, 1)] {
        let (w, writes) = rec.waiting(at(now)).expect("waiting");
        assert_eq!((w.remaining, w.restarted), (Millis::from_secs(left), false));
        assert!(writes.is_empty());
    }
    assert!(rec.waiting(at(1_060)).is_none());
    let out = try_entry(&mut rec, &mut raw, &right(), at(1_060)).expect("free");
    assert!(matches!(out, Outcome::Unlocked { .. }));
    assert_eq!(raw.until, Some(0), "an unlock clears the wait");
}

#[test]
fn a_wait_survives_a_reload_as_an_absolute_time() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 6, 0);
    let mut again = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    let (w, _) = again.waiting(at(2_040)).expect("waiting");
    assert_eq!((w.remaining, w.restarted), (Millis::from_secs(20), false));
}

#[test]
fn a_clock_not_set_means_the_full_wait_again() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 6, 0);
    let wait = try_entry(&mut rec, &mut raw, &right(), None).expect_err("waiting");
    assert_eq!(
        (wait.remaining, wait.restarted),
        (Millis::from_secs(60), true)
    );
    assert_eq!(rec.failures(), 6);
    // And a failure with no clock keeps no time to wait out, so the wait is the full one at the next look.
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 5, 0);
    let out = try_entry(&mut rec, &mut raw, &wrong(), None).expect("no wait yet");
    let Outcome::Failed { wait, writes, .. } = out else {
        panic!()
    };
    assert_eq!(
        wait,
        Some(Wait {
            remaining: Millis::from_secs(60),
            restarted: true
        })
    );
    assert_eq!(writes.until, Some(0), "a stale time must not survive");
    assert_eq!(raw.until, Some(0));
}

#[test]
fn the_clock_set_after_a_loss_anchors_a_new_full_wait() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 5, 0);
    try_entry(&mut rec, &mut raw, &wrong(), None).expect("no wait yet");
    let wait = try_entry(&mut rec, &mut raw, &right(), at(5_000)).expect_err("waiting");
    assert_eq!(
        (wait.remaining, wait.restarted),
        (Millis::from_secs(60), true)
    );
    assert_eq!(raw.until, Some((T0 + 5_060) as u32));
    let wait = try_entry(&mut rec, &mut raw, &right(), at(5_010)).expect_err("still waiting");
    assert_eq!(
        (wait.remaining, wait.restarted),
        (Millis::from_secs(50), false)
    );
}

#[test]
fn a_clock_behind_the_stored_time_means_the_full_wait_again() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 7, 0);
    let stored = raw.until.expect("a wait") as i64;
    // The clock was reset by a day: the stored time is far beyond what any wait could leave.
    let wait = try_entry(&mut rec, &mut raw, &right(), at(-86_400)).expect_err("waiting");
    assert_eq!(
        (wait.remaining, wait.restarted),
        (Millis::from_secs(300), true)
    );
    assert_eq!(raw.until, Some((T0 - 86_400 + 300) as u32));
    assert!((raw.until.expect("anchor") as i64) < stored);
}

// --- Tries left and the wipe ----------------------------------------------------------------------------------------

#[test]
fn tries_left_are_said_from_the_warning_while_the_wipe_is_on() {
    let t = P_DLOCK_WIPE as u8;
    let mut rec = record_with(wipe_at(t));
    let mut raw = rec.to_raw();
    let mut now = 0;
    for failure in 1..u32::from(t) {
        let out = try_entry(&mut rec, &mut raw, &wrong(), at(now)).expect("no wait");
        let Outcome::Failed {
            tries_left, wait, ..
        } = out
        else {
            panic!()
        };
        let want = (failure >= P_DLOCK_WARN).then(|| u32::from(t) - failure);
        assert_eq!(tries_left, want, "after failure {failure}");
        assert_eq!(rec.tries_left(), want);
        now += wait.map_or(0, |w| (w.remaining.get() / 1000) as i64) + 1;
    }
    assert_eq!(rec.tries_left(), Some(1));
}

#[test]
fn no_tries_left_are_said_while_the_wipe_is_off() {
    let mut rec = record();
    let mut raw = rec.to_raw();
    let mut now = 0;
    for _ in 0..P_DLOCK_WIPE + 2 {
        let out = try_entry(&mut rec, &mut raw, &wrong(), at(now)).expect("no wait");
        let Outcome::Failed {
            tries_left, wait, ..
        } = out
        else {
            panic!("never a wipe")
        };
        assert_eq!(tries_left, None);
        now += wait.map_or(0, |w| (w.remaining.get() / 1000) as i64) + 1;
    }
}

#[test]
fn the_wipe_comes_at_the_threshold_failure_and_not_before() {
    let t = P_DLOCK_WIPE as u8;
    let mut rec = record_with(wipe_at(t));
    let mut raw = rec.to_raw();
    let mut now = 0;
    for failure in 1..=u32::from(t) {
        let out = try_entry(&mut rec, &mut raw, &wrong(), at(now)).expect("no wait");
        if failure < u32::from(t) {
            let Outcome::Failed { wait, .. } = out else {
                panic!("failure {failure} must not wipe")
            };
            now += wait.map_or(0, |w| (w.remaining.get() / 1000) as i64) + 1;
        } else {
            assert_eq!(out, Outcome::Wipe);
        }
    }
}

#[test]
fn a_cut_try_at_the_threshold_wipes_on_the_next_wrong_entry_and_still_opens_for_the_right_one() {
    let t = P_DLOCK_WIPE as u8;
    let mut rec = record_with(wipe_at(t));
    let mut raw = rec.to_raw();
    let mut now = 0;
    for _ in 1..t {
        let Ok(Outcome::Failed { wait, .. }) = try_entry(&mut rec, &mut raw, &wrong(), at(now))
        else {
            panic!()
        };
        now += wait.map_or(0, |w| (w.remaining.get() / 1000) as i64) + 1;
    }
    // Failure t-1 is on record; the next try is counted (t) and cut before its check.
    let Begin::Try { writes, .. } = rec.begin(at(now), &wrong()) else {
        panic!("no wait expected")
    };
    writes.apply(&mut raw);
    assert_eq!(raw.fail, Some(t));
    now += 800;
    let mut again = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    let mut copy = again.clone();
    let out = try_entry(&mut again, &mut raw.clone(), &wrong(), at(now)).expect("no wait");
    assert_eq!(out, Outcome::Wipe);
    let out = try_entry(&mut copy, &mut raw, &right(), at(now)).expect("no wait");
    assert!(matches!(out, Outcome::Unlocked { .. }));
}

#[test]
fn a_right_entry_at_the_threshold_does_not_wipe() {
    let t = P_DLOCK_WIPE as u8;
    let mut rec = record_with(wipe_at(t));
    let mut raw = rec.to_raw();
    let mut now = 0;
    for _ in 1..t {
        let Ok(Outcome::Failed { wait, .. }) = try_entry(&mut rec, &mut raw, &wrong(), at(now))
        else {
            panic!()
        };
        now += wait.map_or(0, |w| (w.remaining.get() / 1000) as i64) + 1;
    }
    let out = try_entry(&mut rec, &mut raw, &right(), at(now)).expect("no wait");
    assert!(matches!(out, Outcome::Unlocked { .. }));
}

// --- The encodings --------------------------------------------------------------------------------------------------

#[test]
fn the_stored_values_are_salted_pbkdf2_hashes_of_the_bytes() {
    let raw = record_with(wipe_at(9)).to_raw();
    let pat = raw.pat.expect("pat");
    let pin = raw.pin.expect("pin");
    assert_eq!((pat.len(), pin.len()), (48, 49));
    assert_eq!(&pat[..16], &PAT_SALT);
    assert_eq!(
        &pat[16..],
        &pbkdf2_sha256(&good_pattern().to_bytes(), &PAT_SALT, K_LOCK_ITER)
    );
    assert_eq!(pin[0], 4);
    assert_eq!(&pin[1..17], &PIN_SALT);
    assert_eq!(
        &pin[17..],
        &pbkdf2_sha256(&good_pin().to_bytes(), &PIN_SALT, K_LOCK_ITER)
    );
    assert_eq!(
        (raw.n, raw.fail, raw.until, raw.wipe, raw.titles),
        (Some(4), Some(0), Some(0), Some(9), Some(0))
    );
    assert_eq!(record_titled().to_raw().titles, Some(1));
}

#[test]
fn the_same_pattern_with_another_salt_hashes_differently() {
    let a = LockRecord::setup(
        &good_pattern(),
        PAT_SALT,
        &good_pin(),
        PIN_SALT,
        Wipe::OFF,
        false,
    )
    .expect("setup");
    let b = LockRecord::setup(
        &good_pattern(),
        [0x5C; SALT_LEN],
        &good_pin(),
        PIN_SALT,
        Wipe::OFF,
        false,
    )
    .expect("setup");
    assert_ne!(
        a.to_raw().pat.expect("pat")[16..],
        b.to_raw().pat.expect("pat")[16..]
    );
}

#[test]
fn a_record_survives_the_round_trip() {
    let mut rec = record_with(wipe_at(10));
    let mut raw = rec.to_raw();
    fail_n(&mut rec, &mut raw, 5, 0);
    let back = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    assert_eq!(back, rec);
    assert_eq!(back.to_raw(), raw);
    assert_eq!(
        (back.pattern_len(), back.pin_len(), back.wipe().threshold()),
        (4, 4, Some(10))
    );
    let titled = record_titled().to_raw();
    let back = LockRecord::from_raw(&titled)
        .expect("valid")
        .expect("a lock");
    assert!(back.titles());
}

#[test]
fn no_keys_means_no_lock_and_a_part_of_them_is_corrupt() {
    assert_eq!(LockRecord::from_raw(&Raw::default()), Ok(None));
    let full = record().to_raw();
    for cut in [
        Raw {
            pat: None,
            ..full.clone()
        },
        Raw {
            pin: None,
            ..full.clone()
        },
        Raw {
            n: None,
            ..full.clone()
        },
        Raw {
            n: Some(2),
            ..full.clone()
        },
        Raw {
            n: Some(6),
            ..full.clone()
        },
        Raw {
            pat: full.pat.clone().map(|mut v| {
                v.pop();
                v
            }),
            ..full.clone()
        },
        Raw {
            pin: full.pin.clone().map(|mut v| {
                v.push(0);
                v
            }),
            ..full.clone()
        },
        Raw {
            pin: full.pin.clone().map(|mut v| {
                v[0] = 5;
                v
            }),
            ..full.clone()
        },
        Raw {
            pin: full.pin.clone().map(|mut v| {
                v[0] = 6;
                v
            }),
            ..full.clone()
        },
        Raw {
            titles: Some(2),
            ..full.clone()
        },
        Raw {
            wipe: Some(3),
            ..full.clone()
        },
        Raw {
            wipe: Some(WIPE_MAX + 1),
            ..full.clone()
        },
    ] {
        assert_eq!(LockRecord::from_raw(&cut), Err(Corrupt), "{cut:?}");
    }
}

#[test]
fn the_counter_time_and_wipe_may_be_absent() {
    let full = record().to_raw();
    let bare = Raw {
        fail: None,
        until: None,
        wipe: None,
        titles: None,
        ..record_titled().to_raw()
    };
    let rec = LockRecord::from_raw(&bare).expect("valid").expect("a lock");
    assert_eq!(
        (rec.failures(), rec.wipe(), rec.titles()),
        (0, Wipe::OFF, false)
    );
    let _ = full;
}

#[test]
fn a_time_of_zero_is_no_wait() {
    let mut raw = record().to_raw();
    raw.fail = Some(6);
    raw.until = Some(0);
    let mut rec = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
    let (w, writes) = rec.waiting(at(0)).expect("a wait is due at failure 6");
    assert!(w.restarted && writes.until.is_some());
}

// --- Secrecy ----------------------------------------------------------------------------------

#[test]
fn secrecy_no_hash_salt_pattern_or_pin_shows_in_debug() {
    let mut rec = record_with(wipe_at(9));
    let raw = rec.to_raw();
    let shown = [
        format!("{rec:?}"),
        format!("{raw:?}"),
        format!("{:?}", right_pattern()),
        format!("{:?}", right()),
        format!("{:?}", rec.begin(at(0), &right())),
    ]
    .join(" ");
    assert!(shown.contains("LockRecord(n 4, fail 0)"));
    assert!(shown.contains("Entry::Pattern(len 4)") && shown.contains("Entry::Pin(len 4)"));
    for bytes in [
        raw.pat.clone().expect("pat"),
        raw.pin.clone().expect("pin"),
        PAT_SALT.to_vec(),
        PIN_SALT.to_vec(),
    ] {
        for window in bytes.windows(3) {
            let as_list = format!("{window:?}").replace(']', "");
            assert!(!shown.contains(&as_list), "{as_list} shows");
        }
    }
    assert!(
        !shown.contains("161") && !shown.contains("178"),
        "a salt byte shows: {shown}"
    );
}

// --- Properties -----------------------------------------------------------------------------------------------------

fn symbols() -> impl Strategy<Value = Vec<Symbol>> {
    proptest::collection::vec(prop_oneof![Just(A), Just(B), Just(Both)], 3..=5)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn only_the_pattern_that_was_set_opens(set in symbols(), other in symbols(), same in any::<bool>()) {
        let tried = if same { set.clone() } else { other };
        let pattern = Pattern::new(&set);
        let Ok(mut rec) = LockRecord::setup(&pattern, PAT_SALT, &good_pin(), PIN_SALT, Wipe::OFF, false) else {
            return Ok(());
        };
        let mut raw = rec.to_raw();
        let out = try_entry(&mut rec, &mut raw, &Entry::Pattern(Pattern::new(&tried)), at(0)).expect("no wait");
        prop_assert_eq!(matches!(out, Outcome::Unlocked { .. }), set == tried);
    }

    #[test]
    fn a_decoder_never_panics_on_any_values(
        pat in proptest::option::of(proptest::collection::vec(any::<u8>(), 0..64)),
        pin in proptest::option::of(proptest::collection::vec(any::<u8>(), 0..64)),
        n in any::<Option<u8>>(),
        fail in any::<Option<u8>>(),
        until in any::<Option<u32>>(),
        wipe in any::<Option<u8>>(),
        titles in any::<Option<u8>>(),
    ) {
        let _ = LockRecord::from_raw(&Raw { pat, pin, n, fail, until, wipe, titles });
    }

    #[test]
    fn a_decoded_record_encodes_to_the_same_values(
        salt in any::<Salt>(),
        n in 3u8..=5,
        fail in any::<u8>(),
        until in any::<u32>(),
        wipe in prop_oneof![Just(0u8), P_DLOCK_WARN as u8..=WIPE_MAX],
        titles in 0u8..=1,
    ) {
        let mut pin = vec![P_PIN_LEN as u8];
        pin.extend_from_slice(&[salt.as_slice(), &[7; DIGEST_LEN]].concat());
        let raw = Raw {
            pat: Some([salt.as_slice(), &[9; DIGEST_LEN]].concat()),
            pin: Some(pin),
            n: Some(n),
            fail: Some(fail),
            until: Some(until),
            wipe: Some(wipe),
            titles: Some(titles),
        };
        let rec = LockRecord::from_raw(&raw).expect("valid").expect("a lock");
        prop_assert_eq!(rec.to_raw(), raw);
    }

    #[test]
    fn the_counter_only_goes_up_by_one_per_counted_try_and_never_during_a_wait(
        tries in proptest::collection::vec((any::<bool>(), 0i64..4_000), 1..16),
    ) {
        let mut rec = record();
        let mut raw = rec.to_raw();
        let mut now = 0;
        let mut counted = 0u32;
        for (good, step) in tries {
            now += step;
            let before = rec.failures();
            let entry = if good { right() } else { wrong() };
            match try_entry(&mut rec, &mut raw, &entry, at(now)) {
                Err(_) => prop_assert_eq!(rec.failures(), before),
                Ok(Outcome::Unlocked { .. }) => { counted = 0; prop_assert_eq!(rec.failures(), 0) }
                Ok(_) => { counted += 1; prop_assert_eq!(rec.failures(), counted) }
            }
            prop_assert_eq!(u32::from(raw.fail.unwrap_or(0)), rec.failures());
        }
    }
}

#[test]
fn a_check_made_for_a_worker_answers_as_verify_does() {
    for entry in [right(), wrong(), right_pattern(), wrong_pattern()] {
        let mut rec = record();
        let Begin::Try { pending, .. } = rec.begin(at(0), &entry) else {
            panic!("a try");
        };
        let check = rec.check(pending.written(), entry.clone());
        let mut again = record();
        let Begin::Try { pending, .. } = again.begin(at(0), &entry) else {
            panic!("a try");
        };
        assert_eq!(check.run(), again.verify(pending.written(), &entry));
    }
    let mut rec = record();
    let Begin::Try { pending, .. } = rec.begin(at(0), &right()) else {
        panic!("a try");
    };
    let outcome = rec.finish(rec.check(pending.written(), right()).run(), at(0));
    assert!(matches!(outcome, Outcome::Unlocked { .. }));
}

#[test]
fn a_check_does_not_print_what_was_entered() {
    let rec = record();
    let Begin::Try { pending, .. } = record().begin(at(0), &right()) else {
        panic!("a try");
    };
    let text = format!("{:?}", rec.check(pending.written(), right()));
    assert_eq!(text, format!("Check({:?})", right()));
    assert!(!text.contains("4271"), "{text}");
}

#[test]
fn a_damaged_or_unreadable_record_closes_the_device() {
    let healthy = record().to_raw();
    assert!(LockRecord::at_start(Ok(Raw::default())).is_none());
    assert!(
        LockRecord::at_start(Ok(healthy.clone())).is_some_and(|r| !r.is_sealed() && r == record())
    );
    let partial = [
        Raw {
            pin: None,
            ..healthy.clone()
        },
        Raw {
            pat: None,
            ..healthy.clone()
        },
        Raw {
            n: None,
            ..healthy.clone()
        },
        Raw {
            pat: Some(vec![0; 3]),
            ..healthy.clone()
        },
        Raw {
            wipe: Some(1),
            ..healthy.clone()
        },
    ];
    for raw in partial {
        assert!(
            LockRecord::at_start(Ok(raw)).is_some_and(|r| r.is_sealed()),
            "damage opens the device"
        );
    }
    assert!(LockRecord::at_start(Err(SettingsError::Storage)).is_some_and(|r| r.is_sealed()));
    assert!(LockRecord::at_start(Err(SettingsError::Corrupt)).is_some_and(|r| r.is_sealed()));
}

#[test]
fn a_sealed_lock_takes_the_wheels_and_nothing_opens_it() {
    let mut sealed = LockRecord::sealed();
    assert!(!sealed.pattern_allowed());
    assert_eq!(sealed.wipe(), Wipe::OFF);
    let mut raw = Raw::default();
    // the right PIN of a real lock and others of the sealed record's length (a pattern is not taken at all)
    let mut now = 0;
    for entry in [
        right(),
        Entry::Pin(pin(&[0, 0, 0, 0])),
        Entry::Pin(pin(&[4, 2, 7, 1])),
    ] {
        for _ in 0..30 {
            now += 100_000;
            let outcome = try_entry(&mut sealed, &mut raw, &entry, at(now)).ok();
            assert!(
                !matches!(outcome, Some(Outcome::Unlocked { .. })),
                "a sealed lock opened"
            );
            assert!(
                !matches!(outcome, Some(Outcome::Wipe)),
                "a sealed lock wiped"
            );
        }
    }
}
