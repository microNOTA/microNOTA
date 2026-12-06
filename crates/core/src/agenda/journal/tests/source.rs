// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The record's `src` and `cmd`:
//! optional on read, `src` written on every new record, the fallback of an old record, and that
//! neither field reaches the agenda or `BASE.IMG`.

use serde::Deserialize;

use super::fixture::{canon, commit, memo, rich_records};
use crate::agenda::journal::{
    command_ref, decode_record, encode_record, fold, read_snapshot, snapshot_image, snapshot_lines,
    Op, Outcome, Record, Snapshot, Src,
};
use crate::agenda::model::Agenda;

const OLD_JOURNAL: &str = include_str!("before_series_op/LOG.JSL");
const OLD_SNAPSHOT: &str = include_str!("before_series_op/BASE.JSL");

/// One operation per name, as the journal writes it (the fields an operation needs, nothing more).
fn op_named(name: &str) -> Op {
    let json = match name {
        "commit" => return commit(memo(1), Outcome::default()),
        "series.set" => r#"{"op":"series.set","tasks":[]}"#,
        "task.done" => r#"{"op":"task.done","id":1,"done":true}"#,
        "task.delete" | "event.delete" | "project.delete" | "tag.delete" | "change.undo" => {
            return serde_json::from_value(serde_json::json!({"op": name, "id": 1})).unwrap();
        }
        "project.merge" | "tag.merge" => {
            return serde_json::from_value(serde_json::json!({"op": name, "from": 1, "into": 2}))
                .unwrap();
        }
        "question.drop" => r#"{"op":"question.drop","id":1}"#,
        "question.tie" => r#"{"op":"question.tie","id":1,"answer":2}"#,
        "question.answer" => r#"{"op":"question.answer","id":1}"#,
        "question.yes" => r#"{"op":"question.yes","id":1}"#,
        "question.pick" => r#"{"op":"question.pick","id":1,"n":1}"#,
        "memo.delete" => r#"{"op":"memo.delete","memo":1,"keep_items":false}"#,
        "zone.reread" => r#"{"op":"zone.reread","id":1,"zone":"UTC","items":[]}"#,
        "zone.undo" => r#"{"op":"zone.undo","id":1,"items":[]}"#,
        other => {
            return rich_records()
                .into_iter()
                .map(|r| r.op)
                .find(|op| op.name() == other)
                .unwrap_or_else(|| panic!("no fixture for {other}"));
        }
    };
    serde_json::from_str(json).unwrap()
}

#[test]
fn an_old_record_answers_from_its_operation() {
    let table = [
        ("commit", Src::Voice),
        ("question.answer", Src::Voice),
        ("task.set", Src::Page),
        ("task.delete", Src::Page),
        ("series.set", Src::Page),
        ("event.set", Src::Page),
        ("event.delete", Src::Page),
        ("project.set", Src::Page),
        ("project.merge", Src::Page),
        ("project.delete", Src::Page),
        ("tag.set", Src::Page),
        ("tag.merge", Src::Page),
        ("tag.delete", Src::Page),
        ("task.done", Src::Device),
        ("question.drop", Src::Device),
        ("question.tie", Src::Device),
        ("question.yes", Src::Device),
        ("question.pick", Src::Device),
        ("change.undo", Src::Device),
        ("reminder", Src::Device),
        ("memo.delete", Src::Device),
        ("zone.reread", Src::Device),
        ("zone.undo", Src::Device),
    ];
    for (name, want) in table {
        let op = op_named(name);
        assert_eq!(op.name(), name);
        let old = Record {
            seq: 1,
            at: 1,
            src: None,
            cmd: None,
            op,
        };
        assert_eq!(old.source(), want, "{name}");
    }
}

#[test]
fn a_record_that_names_its_source_is_believed() {
    for src in [Src::Voice, Src::Device, Src::Page, Src::Outlet] {
        for name in ["commit", "task.set", "task.done"] {
            let rec = Record::new(1, 1, src, op_named(name));
            assert_eq!(rec.source(), src, "{name}");
        }
    }
}

#[test]
fn a_new_record_writes_src_after_at_and_a_command_record_its_cmd() {
    let rec = Record::new(7, 900, Src::Page, op_named("task.delete"));
    let line = encode_record(&rec).unwrap();
    assert!(
        line.starts_with(r#"{"seq":7,"at":900,"src":"page","op":"task.delete","id":1} "#),
        "{line}"
    );
    assert_eq!(decode_record(&line).unwrap(), rec);

    let mut by_command = Record::new(8, 901, Src::Outlet, op_named("task.done"));
    by_command.cmd = Some(command_ref("b-17", 3));
    let line = encode_record(&by_command).unwrap();
    assert!(
        line.starts_with(r#"{"seq":8,"at":901,"src":"outlet","cmd":"b-17/3","op":"task.done","#),
        "{line}"
    );
    let read = decode_record(&line).unwrap();
    assert_eq!(read, by_command);
    assert_eq!(read.command(), Some(("b-17", 3)));
    assert_eq!(
        Record::new(1, 1, Src::Page, op_named("tag.delete")).command(),
        None
    );
}

#[test]
fn a_cmd_is_split_at_its_last_slash_and_a_bad_one_is_none() {
    let with = |cmd: &str| {
        let mut rec = Record::new(1, 1, Src::Outlet, op_named("task.delete"));
        rec.cmd = Some(cmd.to_owned());
        rec
    };
    assert_eq!(with("a/b/12").command(), Some(("a/b", 12)));
    assert_eq!(with("batch").command(), None);
    assert_eq!(with("batch/x").command(), None);
    assert_eq!(with("/3").command(), None);
}

#[test]
fn the_names_are_the_outlets_words() {
    let words: Vec<_> = [Src::Voice, Src::Device, Src::Page, Src::Outlet]
        .map(|src| (src.name(), serde_json::to_string(&src).unwrap()))
        .into();
    for (name, json) in words {
        assert_eq!(json, format!("\"{name}\""));
    }
}

#[test]
fn every_line_of_an_old_journal_reads_without_the_fields_and_writes_back_the_same() {
    let mut seen = 0;
    for line in OLD_JOURNAL.lines() {
        let rec = decode_record(line).unwrap();
        assert_eq!((rec.src, rec.cmd.as_deref()), (None, None));
        assert_eq!(encode_record(&rec).unwrap(), format!("{line}\n"));
        seen += 1;
    }
    assert_eq!(seen, 10);
}

#[test]
fn a_word_that_is_not_a_source_leaves_the_record_readable() {
    let body = r#"{"seq":1,"at":2,"src":"robot","op":"task.delete","id":3}"#;
    let line = format!(
        "{body} {:08x}",
        crate::agenda::journal::Crc32::of(body.as_bytes())
    );
    let rec = decode_record(&line).unwrap();
    assert_eq!(rec.src, None);
    assert_eq!(
        rec.source(),
        Src::Page,
        "from the operation, as an old record"
    );
}

/// What the first version had: no `src`, no `cmd`, no `deny_unknown_fields` anywhere in the record.
#[derive(Deserialize)]
#[allow(dead_code)]
struct OldRecord {
    seq: u64,
    at: i64,
    #[serde(flatten)]
    op: Op,
}

#[test]
fn an_old_reader_ignores_the_new_fields() {
    let mut rec = Record::new(8, 901, Src::Outlet, op_named("task.done"));
    rec.cmd = Some(command_ref("b-17", 3));
    let line = encode_record(&rec).unwrap();
    let body = line.trim_end().rsplit_once(' ').unwrap().0;
    let old: OldRecord = serde_json::from_str(body).unwrap();
    assert_eq!((old.seq, old.at, old.op.name()), (8, 901, "task.done"));
}

#[test]
fn the_source_changes_neither_the_agenda_nor_the_image() {
    let snapshot = || read_snapshot(OLD_SNAPSHOT).unwrap();
    let plain: Vec<Record> = OLD_JOURNAL
        .lines()
        .map(|l| decode_record(l).unwrap())
        .collect();
    let named: Vec<Record> = plain
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, mut r)| {
            r.src = Some([Src::Voice, Src::Device, Src::Page, Src::Outlet][i % 4]);
            r.cmd = (i % 2 == 0).then(|| command_ref("b", i as u32));
            r
        })
        .collect();
    let a = fold(snapshot(), plain);
    let b = fold(snapshot(), named);
    assert_eq!((a.applied, a.rejected), (b.applied, b.rejected));
    assert_eq!(canon(&a.agenda, a.seq), canon(&b.agenda, b.seq));
    let image = |agenda: &Agenda, seq| {
        let text = snapshot_lines(agenda, seq)
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .concat();
        snapshot_image(agenda, seq, &text).unwrap()
    };
    assert_eq!(image(&a.agenda, a.seq), image(&b.agenda, b.seq));
    let Snapshot { seq, .. } = snapshot();
    assert_eq!(seq, 5);
}
