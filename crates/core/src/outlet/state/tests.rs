// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `STATE.JSN` and the status.

use super::*;

const T: UnixSecs = UnixSecs::new(1_793_541_731);

fn later(secs: i64) -> UnixSecs {
    UnixSecs::new(T.get() + secs)
}

fn fresh() -> OutletState {
    OutletState::new(Epoch(0x3f9a_1c22), 456, 123)
}

fn full() -> OutletState {
    let mut state = fresh();
    state.n = 124;
    state.sent = 98;
    state.cmd = Some(CmdMark {
        batch: "b-18".to_owned(),
        i: 3,
    });
    state.done_batch = Some("b-17".to_owned());
    state.add_gap(40, T, later(60));
    state.delivery_result(later(5), Class::Problem(Problem::Token), Some(401));
    state.pulled(later(9));
    state.gone = vec![7, 9];
    state
}

#[test]
fn the_file_has_the_planned_keys() {
    let text = String::from_utf8(full().encode()).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in [
        "v",
        "epoch",
        "n",
        "sent",
        "jseq",
        "rec",
        "cmd",
        "done_batch",
        "gap",
        "problem",
        "last",
        "gone",
    ] {
        assert!(keys.contains(&key), "{key} in {text}");
    }
    assert_eq!(keys.len(), 12, "{text}");
    assert_eq!(value["v"], 1);
    assert_eq!(value["epoch"], "3f9a1c22");
    assert_eq!(value["cmd"], serde_json::json!({"batch": "b-18", "i": 3}));
    assert_eq!(
        value["problem"],
        serde_json::json!({"class": "token", "http": 401, "at": T.get() + 5})
    );
    assert_eq!(
        value["last"],
        serde_json::json!({
            "delivery": {"at": T.get() + 5, "result": "token"},
            "pull": {"at": T.get() + 9}
        })
    );
    assert_eq!(value["gone"], serde_json::json!([7, 9]));
}

#[test]
fn a_fresh_state_writes_no_optional_key_and_reads_back() {
    let state = fresh();
    let text = String::from_utf8(state.encode()).unwrap();
    for key in ["cmd", "done_batch", "gap", "problem"] {
        assert!(!text.contains(&format!("\"{key}\"")), "{text}");
    }
    assert_eq!(OutletState::decode(text.as_bytes()), Ok(state));
}

#[test]
fn the_state_reads_back_whole() {
    let state = full();
    assert_eq!(OutletState::decode(&state.encode()), Ok(state));
}

#[test]
fn a_file_that_does_not_read_is_unreadable() {
    let good = String::from_utf8(full().encode()).unwrap();
    let cases = [
        String::new(),
        "not json".to_owned(),
        "[]".to_owned(),
        good[..good.len() / 2].to_owned(),
        good.replace("\"v\":1", "\"v\":2"),
        good.replace("\"v\":1,", ""),
        good.replace("3f9a1c22", "zzzz"),
        good.replace("3f9a1c22", "123456789"),
        good.replace("\"sent\":98", "\"sent\":125"),
        good.replace("\"class\":\"token\"", "\"class\":\"delivered\""),
        good.replace("\"n\":124,", ""),
        good.replace("\"gone\":[7,9]", "\"gone\":[-1]"),
    ];
    for text in cases {
        assert_eq!(
            OutletState::decode(text.as_bytes()),
            Err(Unreadable),
            "{text}"
        );
    }
}

#[test]
fn a_key_this_does_not_know_is_ignored() {
    let good = String::from_utf8(full().encode()).unwrap();
    let extra = good.replacen('{', "{\"future\":[1],", 1);
    assert_eq!(OutletState::decode(extra.as_bytes()), Ok(full()));
}

#[test]
fn the_epoch_is_replaced_only_while_zero_and_nothing_was_sent() {
    let mut state = OutletState::new(Epoch(0), 1, 1);
    assert!(!state.draw_epoch(Epoch(0)));
    assert!(state.draw_epoch(Epoch(0xabcd)));
    assert_eq!(state.epoch, Epoch(0xabcd));
    assert!(!state.draw_epoch(Epoch(0x1234)));
    assert_eq!(state.epoch, Epoch(0xabcd));

    let mut sent = OutletState::new(Epoch(0), 1, 1);
    sent.n = 3;
    sent.sent = 2;
    assert!(!sent.draw_epoch(Epoch(5)));
    assert!(sent.epoch.is_zero());
    let small = OutletState::new(Epoch(255), 0, 0).encode();
    assert!(String::from_utf8(small)
        .unwrap()
        .contains("\"epoch\":\"000000ff\""));
}

#[test]
fn lines_are_numbered_and_delivered_up_to_a_number() {
    let mut state = fresh();
    assert_eq!((state.take_n(), state.take_n(), state.take_n()), (1, 2, 3));
    assert_eq!(state.behind(), 3);
    state.advance_sent(2);
    assert_eq!((state.sent, state.behind()), (2, 1));
    state.advance_sent(1);
    assert_eq!(state.sent, 2, "never back");
    state.advance_sent(99);
    assert_eq!((state.sent, state.behind()), (3, 0), "never past n");
}

#[test]
fn derivation_marks() {
    let mut state = fresh();
    state.set_jseq(500);
    state.set_jseq(400);
    assert_eq!(state.jseq, 500);
    state.set_rec(130);
    state.set_rec(120);
    assert_eq!(state.rec, 120, "lowered when the highest recording goes");
}

#[test]
fn withdrawn_memos_are_listed_once_and_forgotten() {
    let mut state = fresh();
    state.withdraw(7);
    state.withdraw(9);
    state.withdraw(7);
    assert_eq!(state.gone, vec![7, 9]);
    assert!(state.is_withdrawn(7) && !state.is_withdrawn(8));
    state.forget(7);
    assert_eq!(state.gone, vec![9]);
}

#[test]
fn a_gap_adds_up_and_widens_until_a_delivery_carries_it() {
    let mut state = fresh();
    assert_eq!(state.gap_record(), None);
    state.add_gap(40, later(100), later(200));
    state.add_gap(2, later(50), later(150));
    let gap = state.gap_record().unwrap();
    assert_eq!(gap, Gap::new(42, later(50), later(200)));
    assert!(!state.gap.unwrap().lost);
    state.gap_delivered();
    assert_eq!(state.gap_record(), None);
}

#[test]
fn a_gap_of_an_unknown_size_stays_unknown() {
    let mut state = fresh();
    state.add_gap(3, T, T);
    state.add_gap_unknown(later(5), later(6));
    state.add_gap(4, later(7), later(8));
    let note = state.gap.unwrap();
    assert_eq!(note.dropped, None);
    assert_eq!(state.gap_record().unwrap().dropped, 0);
    assert_eq!((note.from, note.to), (T.get(), later(8).get()));
}

#[test]
fn a_lost_state_starts_over_with_a_gap_that_says_so() {
    let state = OutletState::rebuilt(Epoch(9), 57, 1_000, 200, T);
    assert_eq!(
        (state.n, state.sent, state.jseq, state.rec),
        (57, 0, 1_000, 200)
    );
    let gap = state.gap.unwrap();
    assert!(gap.lost);
    assert_eq!(gap.dropped, None);
    assert_eq!(OutletState::decode(&state.encode()), Ok(state));
}

#[test]
fn a_problem_stops_deliveries_until_cleared_or_a_test_succeeds() {
    let mut state = fresh();
    assert!(!state.is_blocked());
    state.delivery_result(T, Class::TryAgain, Some(503));
    assert!(!state.is_blocked());
    state.delivery_result(later(1), Class::Problem(Problem::NotFound), Some(404));
    assert!(state.is_blocked());
    let note = state.problem.unwrap();
    assert_eq!(
        (note.class.0, note.http, note.at),
        (Problem::NotFound, Some(404), T.get() + 1)
    );
    // another try-again or a success of a pull changes nothing
    state.delivery_result(later(2), Class::TryAgain, None);
    state.pulled(later(3));
    assert!(state.is_blocked());
    // a failed test with another problem replaces it, a try-again keeps it
    state.test_result(later(4), Class::Problem(Problem::Token), Some(401));
    assert_eq!(state.problem.unwrap().class.0, Problem::Token);
    state.test_result(later(5), Class::TryAgain, None);
    assert!(state.is_blocked());
    state.test_result(later(6), Class::Delivered, Some(200));
    assert!(!state.is_blocked());
    // the test is no delivery
    assert_eq!(state.last.delivery.unwrap().at, T.get() + 2);

    state.problem_found(later(7), Problem::TooLarge, Some(413));
    assert!(state.is_blocked());
    state.clear_problem();
    assert!(!state.is_blocked());
}

#[test]
fn a_command_batch_in_progress_survives_and_resumes() {
    let mut state = fresh();
    assert_eq!(state.pull_after(), None);
    assert!(!state.was_applied("b-1", 0));
    state.command_applied("b-1", 0);
    state.command_applied("b-1", 2);
    state.command_applied("b-1", 1);
    assert!(state.was_applied("b-1", 0) && state.was_applied("b-1", 2));
    assert!(!state.was_applied("b-1", 3) && !state.was_applied("b-2", 0));
    state.command_applied("b-2", 0);
    assert!(!state.was_applied("b-1", 0), "a new batch starts over");
    state.batch_done("b-2");
    assert_eq!(
        (state.pull_after(), state.cmd.is_none()),
        (Some("b-2"), true)
    );
}

fn ready(state: &mut OutletState) {
    state.problem = None;
    state.gap = None;
    state.last = Last::default();
}

#[test]
fn the_status_is_one_line_and_one_note() {
    let mut state = fresh();
    ready(&mut state);
    let st = |s: &OutletState, on, waiting| {
        let status = s.status(on, waiting);
        (status.line, status.note)
    };
    assert_eq!(st(&state, false, 5), (Line::Off, Note::None));
    assert_eq!(st(&state, true, 0), (Line::Idle, Note::None));
    assert_eq!(st(&state, true, 4), (Line::Waiting(4), Note::None));

    state.delivery_result(later(8), Class::Delivered, Some(200));
    assert_eq!(
        st(&state, true, 0),
        (
            Line::Idle,
            Note::Last {
                at: later(8),
                class: Class::Delivered
            }
        )
    );
    state.delivery_result(later(9), Class::TryAgain, Some(503));
    assert_eq!(
        st(&state, true, 2),
        (
            Line::Waiting(2),
            Note::Last {
                at: later(9),
                class: Class::TryAgain
            }
        )
    );

    // a gap outranks the last delivery, a problem outranks a gap
    state.add_gap(40, T, later(60));
    assert_eq!(st(&state, true, 2), (Line::Waiting(2), Note::Gap(Some(40))));
    state.add_gap_unknown(T, T);
    assert_eq!(st(&state, true, 2).1, Note::Gap(None));
    state.delivery_result(later(10), Class::Problem(Problem::Certificate), None);
    assert_eq!(
        st(&state, true, 2),
        (Line::Waiting(2), Note::Problem(Problem::Certificate))
    );
    // off shows nothing else, and the problem is still kept for when it is on again
    assert_eq!(st(&state, false, 2), (Line::Off, Note::None));
    assert!(state.is_blocked());
    state.gap_delivered();
    state.clear_problem();
    assert!(matches!(st(&state, true, 0).1, Note::Last { .. }));
}

#[test]
fn the_epoch_is_drawn_only_once_the_radio_has_run_and_is_never_zero() {
    assert_eq!(Epoch::drawn(false, 0x1234_5678_9abc_def0), Epoch(0));
    assert!(Epoch::drawn(true, 0x1234_5678_9abc_def0).0 != 0);
    assert_eq!(
        Epoch::drawn(true, 0),
        Epoch(1),
        "zero would read as not drawn"
    );
    assert_eq!(
        Epoch::drawn(true, 0xabcd_abcd_abcd_abcd),
        Epoch(1),
        "the halves cancel"
    );
    assert_ne!(
        Epoch::drawn(true, 0x0000_0001_0000_0002),
        Epoch::drawn(true, 0x0000_0001_0000_0003),
        "both halves count"
    );
}
