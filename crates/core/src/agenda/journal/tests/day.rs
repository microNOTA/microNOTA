// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The small hours' question in the journal and the images: a
//! `Pending::Day` in a commit's question and the operation `question.pick`, both additive; the lines
//! of today read and write back unchanged.

use super::fixture::{canon, put, question, rec, rich};
use crate::agenda::journal::{
    apply, decode_record, encode_record, read_snapshot, snapshot_tie, validate, DayWordRow, Error,
    ItemRow, Op, Outcome, PendingRow,
};
use crate::agenda::model::image::{decode, encode};
use crate::agenda::model::{Agenda, DayWord, Error as Model, Pending};
use crate::date::CivilDate;

fn day_row(began: &str, other: &str) -> PendingRow {
    PendingRow::Day {
        word: DayWordRow::DayAfter,
        began: began.to_owned(),
        other: other.to_owned(),
    }
}

/// The rich agenda with its question answered by a record that brings a day question, id 2.
fn with_a_day_question() -> Agenda {
    let (mut a, _) = rich();
    let mut asked = question(2, 7);
    asked.text = String::new();
    asked.pending = day_row("2026-11-04", "2026-11-05");
    asked.candidates = vec![ItemRow::Task(1)];
    let outcome = Outcome {
        questions: vec![asked],
        ..Outcome::default()
    };
    put(&mut a, 11, 500, Op::QuestionAnswer { id: 1, outcome });
    a
}

#[test]
fn a_day_question_is_one_object_in_the_commit_line_and_reads_back() {
    let a = with_a_day_question();
    let q = a.questions().next().expect("the question");
    assert_eq!(
        q.pending,
        Pending::Day {
            word: DayWord::DayAfter,
            began: CivilDate::new(2026, 11, 4).unwrap(),
            other: CivilDate::new(2026, 11, 5).unwrap(),
        }
    );
    let mut asked = question(2, 7);
    asked.pending = day_row("2026-11-04", "2026-11-05");
    let outcome = Outcome {
        questions: vec![asked],
        ..Outcome::default()
    };
    let line = encode_record(&rec(11, 500, Op::QuestionAnswer { id: 1, outcome })).unwrap();
    assert!(
        line.contains(
            r#""pending":{"day":{"word":"day_after","began":"2026-11-04","other":"2026-11-05"}}"#
        ),
        "{line}"
    );
    assert_eq!(decode_record(&line).unwrap().op.name(), "question.answer");
}

#[test]
fn a_question_that_is_not_a_day_and_its_neighbours_are_written_as_before() {
    let line = encode_record(&rec(
        1,
        1,
        Op::QuestionPick {
            id: 3,
            n: 1,
            outcome: Outcome::default(),
        },
    ))
    .unwrap();
    assert!(
        line.starts_with(r#"{"seq":1,"at":1,"op":"question.pick","id":3,"n":1}"#),
        "an empty outcome adds nothing to the line: {line}"
    );
    assert_eq!(decode_record(&line).unwrap().op.name(), "question.pick");
    let drop = encode_record(&rec(
        1,
        1,
        Op::QuestionDrop {
            id: 3,
            note: String::new(),
        },
    ))
    .unwrap();
    assert!(
        drop.starts_with(r#"{"seq":1,"at":1,"op":"question.drop","id":3}"#),
        "{drop}"
    );
}

#[test]
fn a_day_that_is_not_the_one_after_the_other_is_refused() {
    let (a, _) = rich();
    for (began, other) in [
        ("2026-11-04", "2026-11-06"),
        ("2026-11-05", "2026-11-04"),
        ("x", "y"),
    ] {
        let mut asked = question(2, 7);
        asked.pending = day_row(began, other);
        let outcome = Outcome {
            questions: vec![asked],
            ..Outcome::default()
        };
        let record = rec(11, 500, Op::QuestionAnswer { id: 1, outcome });
        assert_eq!(validate(&a, &record), Err(Error::Bad), "{began} {other}");
    }
}

#[test]
fn the_snapshot_text_and_the_image_keep_the_day_question() {
    let a = with_a_day_question();
    let text = canon(&a, 11);
    assert!(text.contains(r#""day":{"word":"day_after""#), "{text}");
    let by_text = read_snapshot(&text).unwrap().agenda;
    assert_eq!(canon(&by_text, 11), text);
    let tie = snapshot_tie(text.len() as u64, text.as_bytes()).expect("an end line");
    let (_, loaded) = decode(&encode(&a, 11, tie), tie).unwrap();
    assert_eq!(canon(&loaded, 11), text);
    assert!(matches!(
        loaded.questions().next().map(|q| q.pending),
        Some(Pending::Day {
            word: DayWord::DayAfter,
            ..
        })
    ));
}

#[test]
fn a_pick_ends_a_day_question_and_only_a_day_question() {
    let mut a = with_a_day_question();
    let pick = |id, n| {
        rec(
            12,
            520,
            Op::QuestionPick {
                id,
                n,
                outcome: Outcome::default(),
            },
        )
    };
    assert_eq!(validate(&a, &pick(2, 3)), Err(Error::Bad));
    assert_eq!(validate(&a, &pick(2, 0)), Err(Error::Bad));
    assert_eq!(
        validate(&a, &pick(9, 1)),
        Err(Error::Agenda(Model::Missing))
    );
    assert_eq!(
        validate(&a, &pick(1, 1)),
        Err(Error::Agenda(Model::Missing)),
        "question 1 was answered: it is not there"
    );
    apply(&mut a, &pick(2, 1)).unwrap();
    assert_eq!(a.questions().len(), 0);
}
