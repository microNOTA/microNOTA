// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outbox's lines.

use super::*;
use crate::agenda::journal::seal;

const T: UnixSecs = UnixSecs::new(1_793_541_731);

fn task_line() -> Entry {
    Entry::event(
        EventKind::TaskChanged,
        Src::Journal(456),
        T,
        None,
        r#"{"kind":"task.changed","data":{"id":5}}"#.to_owned(),
    )
}

fn recorded(memo: u32) -> Entry {
    Entry::event(
        EventKind::MemoRecorded,
        Src::Memo(memo, Fact::Recorded),
        T,
        Some(memo),
        r#"{"kind":"memo.recorded"}"#.to_owned(),
    )
}

#[test]
fn a_line_is_the_journals_seal_around_the_planned_shape() {
    let line = encode(123, &task_line()).unwrap();
    assert!(line.ends_with('\n'));
    let body = unseal(&line).unwrap();
    assert_eq!(
        body,
        r#"{"n":123,"src":{"j":456},"kind":"task.changed","at":1793541731,"event":{"kind":"task.changed","data":{"id":5}}}"#
    );
    let line = encode(7, &recorded(9)).unwrap();
    assert!(unseal(&line).unwrap().starts_with(
        r#"{"n":7,"src":{"m":[9,"r"]},"kind":"memo.recorded","at":1793541731,"memo":9,"event":"#
    ));
}

#[test]
fn an_audio_entry_has_the_planned_shape() {
    let line = encode(125, &Entry::audio(7, Some(124), 812_344, T)).unwrap();
    let body = unseal(&line).unwrap();
    assert!(body.contains(r#""kind":"audio""#) && body.contains(r#""memo":7"#));
    assert!(body.contains(r#""size":812344"#) && body.ends_with(r#""event":124}"#));
    let (n, back) = decode(&line).unwrap();
    assert_eq!(
        (n, back.kind, back.memo, back.size),
        (125, Kind::Audio, Some(7), 812_344)
    );
    assert_eq!(back.json, "124");
    let none = encode(126, &Entry::audio(7, None, 1, T)).unwrap();
    assert_eq!(decode(&none).unwrap().1.json, "null");
}

#[test]
fn every_entry_survives_the_round_trip() {
    for entry in [
        task_line(),
        recorded(1),
        Entry::results(T, r#"{"batch":"b-18"}"#.to_owned()),
        Entry::audio(9_999_999, None, 0, T),
    ] {
        let line = encode(3, &entry).unwrap();
        let (n, back) = decode(&line).unwrap();
        assert_eq!(n, 3);
        assert_eq!(back.src, entry.src);
        assert_eq!(back.kind, entry.kind);
        assert_eq!(
            (back.at, back.memo, back.size),
            (entry.at, entry.memo, entry.size)
        );
        let (a, b): (serde_json::Value, serde_json::Value) = (
            serde_json::from_str(&back.json).unwrap(),
            serde_json::from_str(&entry.json).unwrap(),
        );
        assert_eq!(a, b);
        let head = decode_head(&line).unwrap();
        assert_eq!((head.n, head.kind, head.memo), (3, entry.kind, entry.memo));
    }
}

#[test]
fn a_line_that_does_not_check_is_damaged() {
    let line = encode(1, &task_line()).unwrap();
    let mut flipped = line.clone().into_bytes();
    flipped[10] ^= 1;
    assert_eq!(
        decode_head(std::str::from_utf8(&flipped).unwrap()),
        Err(Damaged)
    );
    assert_eq!(decode_head(&line[..line.len() - 6]), Err(Damaged));
    assert_eq!(decode_head("garbage"), Err(Damaged));
    // A sealed line whose body is not an outbox line.
    assert_eq!(decode_head(&seal(r#"{"n":1}"#)), Err(Damaged));
    assert_eq!(decode_head(&seal("[1,2]")), Err(Damaged));
}

#[test]
fn a_sealed_line_with_an_impossible_head_is_damaged() {
    let cases = [
        r#"{"n":0,"kind":"task.changed","at":1,"event":{}}"#,
        r#"{"n":1,"kind":"nothing","at":1,"event":{}}"#,
        r#"{"n":1,"kind":"memo.recorded","at":1,"event":{}}"#,
        r#"{"n":1,"kind":"memo.recorded","at":1,"memo":10000000,"event":{}}"#,
        r#"{"n":1,"kind":"task.changed","at":1,"memo":3,"event":{}}"#,
        r#"{"n":1,"src":{"m":[3,"x"]},"kind":"memo.recorded","at":1,"memo":3,"event":{}}"#,
        r#"{"n":1,"kind":"task.changed","at":1}"#,
    ];
    for body in cases {
        assert_eq!(decode_head(&seal(body)), Err(Damaged), "{body}");
    }
}

#[test]
fn an_entry_that_cannot_be_a_line_is_refused() {
    let mut not_json = task_line();
    not_json.json = "{oops".to_owned();
    assert_eq!(encode(1, &not_json), Err(Refused));
    let mut memo_on_a_task = task_line();
    memo_on_a_task.memo = Some(4);
    assert_eq!(encode(1, &memo_on_a_task), Err(Refused));
    let mut no_memo = recorded(4);
    no_memo.memo = None;
    assert_eq!(encode(1, &no_memo), Err(Refused));
    let mut other_memo = recorded(4);
    other_memo.src = Src::Memo(5, Fact::Recorded);
    assert_eq!(encode(1, &other_memo), Err(Refused));
    assert_eq!(encode(1, &recorded(10_000_000)), Err(Refused));
    let mut long = task_line();
    long.json = format!("\"{}\"", "x".repeat(LINE_MAX));
    assert_eq!(encode(1, &long), Err(Refused));
}

#[test]
fn the_kinds_map_to_the_events_and_back() {
    for kind in EventKind::ALL {
        let line = Kind::of_event(kind);
        assert_eq!(line.event(), Some(kind));
        assert_eq!(line.name(), kind.as_str());
    }
    for kind in Kind::ALL {
        assert_eq!(Kind::from_code(kind.code()), Some(kind));
        assert_eq!(Kind::from_name(kind.name()), Some(kind));
    }
    assert_eq!(Kind::from_code(0), None);
    assert!(Kind::CommandResult.is_priority() && !Kind::TaskChanged.is_priority());
    assert!(Kind::Audio.is_memo() && Kind::MemoOrganised.is_memo() && !Kind::TaskChanged.is_memo());
    assert!(crate::params::K_OUT_PRIORITY.contains(&Kind::CommandResult.name()));
}
