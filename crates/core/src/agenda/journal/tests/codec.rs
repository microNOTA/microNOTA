// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lines on the card: records with a checksum, the snapshot with its end line.

use super::fixture::{canon, rich, rich_records, rich_with_aliases};
use crate::agenda::journal::{
    decode_record, encode_record, read_snapshot, snapshot_lines, Crc32, Error, Op, Record,
};
use crate::agenda::model::Agenda;

#[test]
fn crc32_is_the_ieee_one() {
    assert_eq!(Crc32::of(b"123456789"), 0xCBF4_3926);
    assert_eq!(Crc32::of(b""), 0);
    let mut parts = Crc32::new();
    parts.update(b"1234");
    parts.update(b"56789");
    assert_eq!(parts.finish(), 0xCBF4_3926);
}

#[test]
fn every_record_of_the_fixture_survives_its_line() {
    for rec in rich_records() {
        let line = encode_record(&rec).unwrap();
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        assert_eq!(decode_record(&line).unwrap(), rec, "{}", rec.op.name());
        assert_eq!(decode_record(line.trim_end()).unwrap(), rec);
    }
}

#[test]
fn a_line_is_the_json_a_space_and_eight_hex_digits() {
    let rec = rich_records().remove(0);
    let line = encode_record(&rec).unwrap();
    let (json, crc) = line.trim_end().rsplit_once(' ').unwrap();
    assert!(json.starts_with(r#"{"seq":1,"at":100,"op":"project.set","#));
    assert_eq!(crc.len(), 8);
    assert_eq!(crc, format!("{:08x}", Crc32::of(json.as_bytes())));
}

#[test]
fn a_torn_or_changed_line_fails_its_checksum() {
    let line = encode_record(&rich_records().remove(3)).unwrap();
    let line = line.trim_end();
    for cut in 0..line.len() {
        if !line.is_char_boundary(cut) {
            continue;
        }
        assert!(
            decode_record(&line[..cut]).is_err(),
            "a line cut at {cut} decodes"
        );
    }
    let mut changed = line.as_bytes().to_vec();
    changed[20] ^= 1;
    let changed = String::from_utf8(changed).unwrap();
    assert_eq!(decode_record(&changed), Err(Error::Checksum));
}

#[test]
fn a_record_with_a_good_checksum_and_the_wrong_shape_is_a_syntax_error() {
    let body = r#"{"seq":1,"at":2,"op":"task.explode","id":1}"#;
    let line = format!("{body} {:08x}", Crc32::of(body.as_bytes()));
    assert_eq!(decode_record(&line), Err(Error::Syntax));
}

#[test]
fn errors_and_debug_never_carry_the_words() {
    let body = r#"{"seq":1,"at":2,"op":"task.done","id":"my secret words"}"#;
    let line = format!("{body} {:08x}", Crc32::of(body.as_bytes()));
    let err = decode_record(&line).unwrap_err();
    assert!(!format!("{err} {err:?}").contains("secret"));
    for rec in rich_records() {
        let shown = format!("{rec:?}");
        for words in ["invoice", "plumber", "Dentist", "Main Street", "Ana"] {
            assert!(!shown.contains(words), "{shown}");
        }
    }
}

#[test]
fn field_names_follow_vikunja_and_dates_are_local_with_the_zone() {
    let line = encode_record(&rich_records()[3]).unwrap();
    for part in [
        r#""op":"task.set""#,
        r#""title":"Send the invoice""#,
        r#""description":"with the PDF attached""#,
        r#""project_id":2"#,
        r#""labels":[1,2]"#,
        r#""priority":4"#,
        r#""due_date":"2026-10-23""#,
        r#""due_time":"15:00""#,
        r#""zone":"Europe/Berlin""#,
        r#""reminders":[{"before":30,"state":"pending"}"#,
        r#"{"at":{"date":"2026-10-23","time":"08:00","zone":"Europe/Berlin"},"state":"pending"}"#,
        r#""series":{"id":3,"rule":{"weeks":{"n":1,"weekdays":[0,4]}}}"#,
        r#""source":"page""#,
        r#""created":100"#,
        r#""changed":100"#,
        r#""remote_id":"remote-1""#,
    ] {
        assert!(line.contains(part), "{part} is not in {line}");
    }
    let done = encode_record(&rich_records()[8]).unwrap();
    assert!(done.contains(r#""op":"task.done","id":1,"done":true,"done_at":400"#));
}

#[test]
fn the_snapshot_is_a_header_one_line_per_item_and_an_end_line() {
    let (a, seq) = rich();
    let lines: Vec<String> = snapshot_lines(&a, seq).map(Result::unwrap).collect();
    assert!(lines[0].starts_with(
        r#"{"kind":"nota-agenda","schema":1,"seq":10,"next":{"task":4,"event":4,"project":4,"tag":4,"question":2,"change":2,"series":4}}"#
    ));
    assert!(lines.iter().all(|l| l.ends_with('\n')));
    let kinds: Vec<&str> = lines[1..lines.len() - 1]
        .iter()
        .map(|l| l.split('"').nth(3).unwrap())
        .collect();
    let mut sorted = kinds.clone();
    sorted.sort_by_key(|k| {
        [
            "project", "tag", "task", "event", "memo", "question", "change",
        ]
        .iter()
        .position(|x| x == k)
    });
    assert_eq!(kinds, sorted, "grouped by kind, in this order");
    let counts = |kind: &str| kinds.iter().filter(|k| **k == kind).count();
    assert_eq!(
        [
            counts("project"),
            counts("tag"),
            counts("task"),
            counts("event"),
            counts("memo"),
            counts("question"),
            counts("change")
        ],
        [3, 3, 3, 3, 1, 1, 1]
    );
    let end = lines.last().unwrap();
    let body: String = lines[..lines.len() - 1].concat();
    assert_eq!(
        *end,
        format!(
            "{{\"end\":{},\"crc\":\"{:08x}\"}}\n",
            lines.len() - 1,
            Crc32::of(body.as_bytes())
        )
    );
}

/// The aliases are written as a list of the project's line and read back;
/// a project without any writes no key (the line of today's firmware, byte for byte).
#[test]
fn a_snapshot_keeps_the_aliases_and_a_project_without_writes_no_key() {
    let (a, seq) = rich_with_aliases();
    let text = canon(&a, seq);
    assert!(
        text.contains(r#""aliases":["Job","Büro Arbeit"]"#),
        "{text}"
    );
    assert_eq!(text.matches("aliases").count(), 1, "only Work has them");
    let read = read_snapshot(&text).unwrap();
    assert_eq!(canon(&read.agenda, read.seq), text);
    let work = crate::agenda::model::ProjectId::new(2).unwrap();
    assert_eq!(read.agenda.aliases(work).count(), 2);
}

#[test]
fn a_snapshot_reads_back_to_the_same_agenda_and_writes_the_same_bytes() {
    let (a, seq) = rich();
    let text = canon(&a, seq);
    let read = read_snapshot(&text).unwrap();
    assert_eq!(read.seq, seq);
    assert_eq!(canon(&read.agenda, read.seq), text);
    assert_eq!(read.agenda.next_ids(), a.next_ids());
}

#[test]
fn an_empty_agenda_is_a_header_and_an_end_line() {
    let text = canon(&Agenda::new(), 0);
    assert_eq!(
        text.lines().count(),
        3,
        "the header, Inbox and the end line"
    );
    let read = read_snapshot(&text).unwrap();
    assert_eq!(read.seq, 0);
    assert_eq!(read.agenda.projects().len(), 1);
}

#[test]
fn a_snapshot_cut_anywhere_is_refused() {
    let (a, seq) = rich();
    let text = canon(&a, seq);
    for cut in 0..text.len() {
        if !text.is_char_boundary(cut) {
            continue;
        }
        assert!(
            read_snapshot(&text[..cut]).is_err(),
            "a snapshot cut at {cut} of {} reads",
            text.len()
        );
    }
}

#[test]
fn a_changed_byte_in_a_snapshot_fails_the_checksum() {
    let (a, seq) = rich();
    let text = canon(&a, seq);
    let end_at = text.rfind("{\"end\"").unwrap();
    for at in [5, 80, 400, end_at - 10] {
        let mut bytes = text.clone().into_bytes();
        bytes[at] ^= 0x01;
        let Ok(changed) = String::from_utf8(bytes) else {
            continue;
        };
        assert_eq!(read_snapshot(&changed).err(), Some(Error::Checksum), "{at}");
    }
}

fn sealed(lines: &[&str]) -> String {
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    format!(
        "{body}{{\"end\":{},\"crc\":\"{:08x}\"}}\n",
        lines.len(),
        Crc32::of(body.as_bytes())
    )
}

const NEXT: &str =
    r#""next":{"task":1,"event":1,"project":2,"tag":1,"question":1,"change":1,"series":1}"#;

#[test]
fn another_kind_or_schema_is_unsupported_and_never_read_as_far_as_it_goes() {
    let ok = sealed(&[&format!(
        r#"{{"kind":"nota-agenda","schema":1,"seq":0,{NEXT}}}"#
    )]);
    assert!(read_snapshot(&ok).is_ok());
    for header in [
        format!(r#"{{"kind":"nota-agenda","schema":2,"seq":0,{NEXT}}}"#),
        format!(r#"{{"kind":"something-else","schema":1,"seq":0,{NEXT}}}"#),
    ] {
        assert_eq!(
            read_snapshot(&sealed(&[&header])).err(),
            Some(Error::Unsupported)
        );
    }
}

#[test]
fn a_snapshot_of_an_unknown_kind_is_refused() {
    // an unknown kind is not read, with a checksum that is right and a header that fits.
    let old = sealed(&[&format!(
        r#"{{"kind":"unknown-agenda","schema":1,"seq":0,{NEXT}}}"#
    )]);
    assert_eq!(read_snapshot(&old).err(), Some(Error::Unsupported));
}

#[test]
fn a_snapshot_line_the_agenda_refuses_fails_the_whole_file() {
    let header = format!(r#"{{"kind":"nota-agenda","schema":1,"seq":0,{NEXT}}}"#);
    let task =
        r#"{"t":"task","id":1,"title":"x","project_id":1,"source":"page","created":1,"changed":1}"#;
    assert!(read_snapshot(&sealed(&[&header, task])).is_ok());
    assert_eq!(
        read_snapshot(&sealed(&[&header, task, task])).err(),
        Some(Error::Agenda(crate::agenda::model::Error::Exists))
    );
    let bad_date = task.replace(
        r#""title""#,
        r#""due_date":"2026-02-30","zone":"UTC","title""#,
    );
    assert_eq!(
        read_snapshot(&sealed(&[&header, &bad_date])).err(),
        Some(Error::Bad)
    );
    let no_zone = task.replace(r#""title""#, r#""due_date":"2026-02-20","title""#);
    assert_eq!(
        read_snapshot(&sealed(&[&header, &no_zone])).err(),
        Some(Error::Bad)
    );
}

#[test]
fn a_record_is_one_of_the_ops_of_the_plan() {
    let names: Vec<&str> = rich_records()
        .iter()
        .map(|r: &Record| r.op.name())
        .collect();
    assert!(names.contains(&"commit") && names.contains(&"task.set"));
    let all = [
        "commit",
        "task.set",
        "task.done",
        "task.delete",
        "series.set",
        "event.set",
        "event.delete",
        "project.set",
        "project.merge",
        "project.delete",
        "tag.set",
        "tag.merge",
        "tag.delete",
        "question.drop",
        "question.answer",
        "question.yes",
        "change.undo",
        "reminder",
        "memo.delete",
        "zone.reread",
        "zone.undo",
    ];
    for name in all {
        let json = format!(r#"{{"seq":1,"at":1,"op":"{name}"}}"#);
        // The name alone is not a record, but it is a known tag: the error is about the fields.
        let err = serde_json::from_str::<Op>(&json).err().unwrap().to_string();
        assert!(!err.contains("unknown variant"), "{name}: {err}");
    }
}

#[test]
fn a_memos_usage_is_written_only_when_there_is_one_and_an_older_commit_reads_unchanged() {
    use super::fixture::{commit, memo, rec};
    let no_usage = rec(1, 5, commit(memo(3), Default::default()));
    let line = encode_record(&no_usage).unwrap();
    assert!(!line.contains("usage"), "{line}");
    assert_eq!(decode_record(&line).unwrap(), no_usage);
    // the line an older firmware wrote has no `usage`: it reads, and writes back byte for byte
    assert_eq!(encode_record(&decode_record(&line).unwrap()).unwrap(), line);

    let with_usage = rec(2, 6, commit(memo(4), Default::default()));
    let line = encode_record(&with_usage).unwrap();
    assert!(
        line.contains(r#""usage":{"tx_s":61,"in":1204,"out":340}"#),
        "{line}"
    );
    assert_eq!(decode_record(&line).unwrap(), with_usage);
}
