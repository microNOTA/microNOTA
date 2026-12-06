// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `Cn.JSN`.

use super::super::{
    first_read, Chosen, ConnState, First, Kind, ListChoice, Outcome, Problem, ReadCursor, Reason,
    Unreadable, Window, AGAIN_MAX, CURSOR_MAX, ID_MAX, MARGIN_MAX, NAME_MAX, REFUSED_MAX,
    STATE_MAX,
};
use super::{caldav, epoch};
use crate::date::CivilDate;
use crate::params::P_CONN_LISTS;
use crate::time::UnixSecs;

const T: UnixSecs = UnixSecs::new(1_793_541_731);

fn later(secs: i64) -> UnixSecs {
    UnixSecs::new(T.get() + secs)
}

fn list(n: u32) -> ListChoice {
    ListChoice {
        id: format!("list-{n}"),
        name: format!("List {n}"),
        project: n,
        default: n == 1,
        cursor: Some(ReadCursor {
            token: Some(format!("delta-{n}")),
            page: None,
            since: Some(T.get()),
        }),
    }
}

fn full() -> ConnState {
    let mut s = ConnState::new(Kind::Google, epoch(), T);
    s.first = Some(First::Send);
    s.cal = Some(Chosen {
        id: "primary".to_owned(),
        name: "Personal".to_owned(),
    });
    s.lists = vec![list(1), list(2)];
    s.cursor = Some(ReadCursor {
        token: Some("sync-token-1".to_owned()),
        page: Some("page-2".to_owned()),
        since: None,
    });
    s.window = Some(Window {
        from: CivilDate::new(2026, 11, 7).unwrap(),
        to: CivilDate::new(2027, 2, 12).unwrap(),
    });
    s.margin = vec!["AAMk-1".to_owned(), "AAMk-2".to_owned()];
    s.read_done(later(60));
    s.failed(Outcome::Problem(Problem::Revoked), Some(401), later(120));
    s.full = 3;
    s.refuse("t12", Reason::TooLong);
    s
}

fn json(state: &ConnState) -> serde_json::Value {
    serde_json::from_slice(&state.encode().unwrap()).unwrap()
}

#[test]
fn a_full_state_round_trips() {
    let state = full();
    assert_eq!(ConnState::decode(&state.encode().unwrap()), Ok(state));
}

#[test]
fn the_file_has_the_planned_keys() {
    let value = json(&full());
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "cal", "cursor", "epoch", "first", "from", "full", "kind", "last", "lists", "margin",
            "problem", "refused", "v", "window"
        ]
    );
    assert_eq!(value["v"], 1);
    assert_eq!(value["kind"], "google");
    assert_eq!(value["epoch"], "3f9a1c22");
    assert_eq!(value["first"], "send");
    assert_eq!(value["window"]["from"], "2026-11-07");
    assert_eq!(value["last"]["result"], "revoked");
    assert_eq!(value["problem"]["class"], "revoked");
    assert_eq!(value["problem"]["http"], 401);
    assert_eq!(value["refused"][0]["why"], "too_long");
    assert_eq!(value["lists"][0]["default"], true);
    assert!(value["lists"][1].get("default").is_none());
}

#[test]
fn a_new_state_is_small() {
    let value = json(&ConnState::new(Kind::CalDav, epoch(), T));
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["epoch", "from", "kind", "last", "v"]);
}

#[test]
fn unknown_fields_are_ignored() {
    let mut value = json(&full());
    value["future"] = serde_json::json!({"a": [1, 2]});
    value["lists"][0]["colour"] = serde_json::json!("red");
    value["problem"]["detail"] = serde_json::json!("x");
    let bytes = serde_json::to_vec(&value).unwrap();
    assert_eq!(ConnState::decode(&bytes), Ok(full()));
}

#[test]
fn a_file_written_by_the_plan_example_reads() {
    let text = br#"{"v":1,"kind":"caldav","epoch":"0000002a","from":1793541731,"first":null,
        "cal":{"id":"/dav/cal/home/","name":"Home"},"cursor":{"token":"http://x/sync/9"},
        "window":{"from":"2026-11-07","to":"2027-02-12"},"last":{"read":1793541800,"result":"ok"}}"#;
    let state = ConnState::decode(text).unwrap();
    assert_eq!(state.kind, Kind::CalDav);
    assert_eq!(state.first, None);
    assert_eq!(state.last_read(), Some(UnixSecs::new(1_793_541_800)));
    assert!(!state.is_stopped());
}

#[test]
fn a_version_a_kind_a_date_or_a_word_it_does_not_know_is_unreadable() {
    let base = json(&full());
    let mut cases: Vec<(&str, serde_json::Value)> = Vec::new();
    for (what, key, bad) in [
        ("later version", "v", serde_json::json!(2)),
        ("version 0", "v", serde_json::json!(0)),
        ("kind", "kind", serde_json::json!("exchange")),
        ("epoch", "epoch", serde_json::json!("00000000")),
        ("first", "first", serde_json::json!("maybe")),
        (
            "window",
            "window",
            serde_json::json!({"from": "2026-13-01", "to": "2027-01-01"}),
        ),
    ] {
        let mut value = base.clone();
        value[key] = bad;
        cases.push((what, value));
    }
    let mut value = base.clone();
    value["problem"]["class"] = serde_json::json!("meltdown");
    cases.push(("problem class", value));
    let mut value = base.clone();
    value["refused"][0]["why"] = serde_json::json!("because");
    cases.push(("reason", value));
    for (what, value) in cases {
        let bytes = serde_json::to_vec(&value).unwrap();
        assert_eq!(ConnState::decode(&bytes), Err(Unreadable), "{what}");
    }
    let mut no_version = base;
    no_version.as_object_mut().unwrap().remove("v");
    assert_eq!(
        ConnState::decode(&serde_json::to_vec(&no_version).unwrap()),
        Err(Unreadable)
    );
}

#[test]
fn damage_is_unreadable() {
    let bytes = full().encode().unwrap();
    for cut in [0, 1, bytes.len() / 2, bytes.len() - 1] {
        assert_eq!(
            ConnState::decode(&bytes[..cut]),
            Err(Unreadable),
            "cut {cut}"
        );
    }
    assert_eq!(ConnState::decode(b"[]"), Err(Unreadable));
    assert_eq!(
        ConnState::decode(&vec![b' '; STATE_MAX + 1]),
        Err(Unreadable)
    );
}

fn assert_limit(mutate: impl Fn(&mut ConnState), ok: impl Fn(&mut ConnState), what: &str) {
    let mut at = full();
    ok(&mut at);
    let bytes = at
        .encode()
        .unwrap_or_else(|_| panic!("{what}: at the limit"));
    assert_eq!(ConnState::decode(&bytes), Ok(at), "{what}: at the limit");
    let mut over = full();
    mutate(&mut over);
    assert_eq!(over.encode(), Err(Unreadable), "{what}: written over");
    // The same state as a file, written by something else.
    let bytes = serde_json::to_vec(&{
        let mut v = serde_json::to_value(&over).unwrap();
        v["v"] = serde_json::json!(1);
        v
    })
    .unwrap();
    assert_eq!(
        ConnState::decode(&bytes),
        Err(Unreadable),
        "{what}: read over"
    );
}

#[test]
fn the_lists_and_ids_have_limits() {
    assert_limit(
        |s| s.lists = (0..=P_CONN_LISTS as u32).map(list).collect(),
        |s| s.lists = (0..P_CONN_LISTS as u32).map(list).collect(),
        "lists",
    );
    assert_limit(
        |s| s.margin = vec!["x".to_owned(); MARGIN_MAX + 1],
        |s| s.margin = vec!["x".to_owned(); MARGIN_MAX],
        "margin",
    );
    assert_limit(
        |s| s.margin = vec!["x".repeat(ID_MAX + 1)],
        |s| s.margin = vec!["x".repeat(ID_MAX)],
        "margin id",
    );
    assert_limit(
        |s| s.lists[0].id = "x".repeat(ID_MAX + 1),
        |s| s.lists[0].id = "x".repeat(ID_MAX),
        "list id",
    );
    assert_limit(
        |s| s.lists[0].name = "x".repeat(NAME_MAX + 1),
        |s| s.lists[0].name = "x".repeat(NAME_MAX),
        "list name",
    );
    assert_limit(
        |s| s.cal.as_mut().unwrap().name = "x".repeat(NAME_MAX + 1),
        |s| s.cal.as_mut().unwrap().name = "x".repeat(NAME_MAX),
        "calendar name",
    );
    assert_limit(
        |s| s.cursor.as_mut().unwrap().token = Some("x".repeat(CURSOR_MAX + 1)),
        |s| s.cursor.as_mut().unwrap().token = Some("x".repeat(CURSOR_MAX)),
        "cursor",
    );
    assert_limit(
        |s| s.lists[1].cursor.as_mut().unwrap().page = Some("x".repeat(CURSOR_MAX + 1)),
        |s| s.lists[1].cursor.as_mut().unwrap().page = Some("x".repeat(CURSOR_MAX)),
        "list cursor",
    );
}

#[test]
fn a_foreign_state_is_not_the_connections() {
    let settings = caldav();
    let mut state = ConnState::new(Kind::CalDav, settings.epoch, T);
    assert!(state.belongs_to(&settings));
    state.epoch = crate::connect::Epoch::new(1).unwrap();
    assert!(!state.belongs_to(&settings));
    state.epoch = settings.epoch;
    state.kind = Kind::Google;
    assert!(!state.belongs_to(&settings));
}

#[test]
fn a_failed_read_does_not_count_as_a_read() {
    let mut state = ConnState::new(Kind::CalDav, epoch(), T);
    assert_eq!(state.last_read(), None);
    state.read_done(later(10));
    state.failed(Outcome::TryAgain, None, later(20));
    assert_eq!(state.last_read(), Some(later(10)));
    assert_eq!(state.last.result, Some(Outcome::TryAgain));
    assert!(!state.is_stopped());
    state.read_done(later(30));
    assert_eq!(state.last_read(), Some(later(30)));
    assert_eq!(state.last.result, Some(Outcome::Ok));
}

#[test]
fn a_problem_stops_the_connection_until_it_is_fixed() {
    let mut state = ConnState::new(Kind::Microsoft, epoch(), T);
    state.read_done(later(10));
    state.failed(Outcome::Problem(Problem::Gone), Some(404), later(20));
    assert!(state.is_stopped());
    assert_eq!(state.last_read(), Some(later(10)));
    let note = state.problem.unwrap();
    assert_eq!(
        (note.class, note.http, note.at),
        (Problem::Gone, Some(404), later(20).get())
    );
    // A later try that only has to wait does not clear it.
    state.failed(Outcome::TryAgain, None, later(30));
    assert!(state.is_stopped());
    state.problem_fixed();
    assert!(!state.is_stopped());
}

#[test]
fn refused_items_are_listed_once_and_counted_past_the_page() {
    let mut state = ConnState::new(Kind::Google, epoch(), T);
    assert!(state.refuse("t1", Reason::TooLong));
    assert!(state.refuse("t1", Reason::Rejected));
    assert_eq!(state.refused.len(), 1);
    assert_eq!(state.refused[0].why, Reason::Rejected);
    for n in 2..=REFUSED_MAX {
        assert!(state.refuse(&format!("t{n}"), Reason::Conflict));
    }
    assert!(!state.refuse("e1", Reason::Repeat));
    assert_eq!(
        (state.refused.len(), state.refused_more, state.not_synced()),
        (REFUSED_MAX, 1, REFUSED_MAX as u32 + 1)
    );
    assert!(state.encode().is_ok());
    state.unrefuse("t1");
    assert_eq!(state.refused.len(), REFUSED_MAX - 1);
    assert_eq!(ConnState::decode(&state.encode().unwrap()), Ok(state));
}

#[test]
fn debug_prints_counts_and_words_of_the_machine_only() {
    let text = format!("{:?} {:#?}", full(), full());
    for private in [
        "Personal",
        "List 1",
        "sync-token",
        "page-2",
        "AAMk",
        "primary",
        "t12",
    ] {
        assert!(!text.contains(private), "{private}: {text}");
    }
}

#[test]
fn a_state_with_everything_at_its_limit_fits_the_file_limit() {
    let mut s = full();
    s.lists = (0..P_CONN_LISTS as u32)
        .map(|n| ListChoice {
            id: "i".repeat(ID_MAX),
            name: "n".repeat(NAME_MAX),
            project: n,
            default: true,
            cursor: Some(ReadCursor {
                token: Some("t".repeat(CURSOR_MAX)),
                page: Some("p".repeat(CURSOR_MAX)),
                since: Some(i64::MAX),
            }),
        })
        .collect();
    s.margin = vec!["m".repeat(ID_MAX); MARGIN_MAX];
    for n in 0..REFUSED_MAX {
        s.refuse(&format!("t{n}"), Reason::Malformed);
    }
    for n in 0..AGAIN_MAX {
        s.send_again(&format!("t{n}"));
    }
    assert!(
        s.encode().is_ok(),
        "the file limit has to hold the worst case"
    );
}

#[test]
fn a_connection_is_on_its_first_sync_until_a_read_ends_and_a_card_of_another_connection_reads_as_one(
) {
    let settings = caldav();
    assert!(first_read(None, &settings), "no state on the card");
    let mut state = ConnState::new(Kind::CalDav, settings.epoch, T);
    assert!(first_read(Some(&state), &settings), "never read");
    state.failed(Outcome::TryAgain, None, later(5));
    assert!(
        first_read(Some(&state), &settings),
        "a failed try is no read"
    );
    state.read_done(later(10));
    assert!(!first_read(Some(&state), &settings));
    state.epoch = crate::connect::Epoch::new(1).unwrap();
    assert!(
        first_read(Some(&state), &settings),
        "a card of another epoch is a first sync"
    );
    state.epoch = settings.epoch;
    state.kind = Kind::Google;
    assert!(first_read(Some(&state), &settings), "another kind too");
}

#[test]
fn items_to_send_again_are_kept_once_and_the_oldest_goes_when_the_list_is_full() {
    let mut state = ConnState::new(Kind::CalDav, epoch(), T);
    state.send_again("t1");
    state.send_again("t1");
    state.send_again("");
    state.send_again(&"t".repeat(40));
    assert_eq!(state.again, ["t1"]);
    for n in 2..=(AGAIN_MAX as u32 + 1) {
        state.send_again(&format!("t{n}"));
    }
    assert_eq!(state.again.len(), AGAIN_MAX);
    assert!(!state.is_again("t1"), "the oldest went");
    assert!(state.is_again(&format!("t{}", AGAIN_MAX + 1)));
    let back = ConnState::decode(&state.encode().unwrap()).unwrap();
    assert_eq!(back.again, state.again, "the file keeps them");
    let mut plain = ConnState::new(Kind::CalDav, epoch(), T);
    plain.first = Some(First::Send);
    let bytes = String::from_utf8(plain.encode().unwrap()).unwrap();
    assert!(
        !bytes.contains("again"),
        "a state without any writes the old bytes"
    );
}
