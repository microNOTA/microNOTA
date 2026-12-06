// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A crash record holds no message and no memory; what a hook hands it is
//! cut to a path, a version and code addresses, and the field-log line and the blob carry nothing else.

use crate::crash::{Location, Reason, Record, Records};
use crate::time::UnixSecs;

const NEEDLES: [&str; 4] = ["hunter2", "sk-live-7Zq", "Quagmire", "correct horse"];
// ("Quagmire" and "correct horse" are in the second record's path: it is no path, so it is not kept)

fn hostile() -> Vec<Record> {
    // what a careless hook could pass: the panic's message instead of its file, a key in the version
    let message = "called `Option::unwrap()` on a None value: password hunter2, key sk-live-7Zq";
    let words = 0x6572_6f67u32; // "gore": text read off a stack, not an address
    vec![
        Record::new(
            None,
            "0.1.0",
            Reason::Panic,
            Some(Location::new(message, 42)),
            &[],
        ),
        Record::new(
            Some(UnixSecs::new(1_792_000_000)),
            "0.1.0",
            Reason::Exception(28),
            Some(Location::new("Quagmire\ncorrect horse,hunter2", 1)),
            &[words, 0x7365_7231, 0x4200_0010],
        ),
    ]
}

#[test]
fn a_message_given_for_a_file_is_not_kept() {
    let location = Location::new("assertion failed: password == \"hunter2\"", 7);
    assert_eq!(location.file(), "?");
    assert_eq!(location.line(), 7);
}

#[test]
fn stack_words_that_are_no_code_address_are_not_kept() {
    let rec = &hostile()[1];
    assert_eq!(rec.pcs(), [0x4200_0010]);
}

#[test]
fn neither_the_fields_nor_the_blob_nor_debug_show_what_was_handed_in() {
    let mut all = Records::new();
    for rec in hostile() {
        for needle in NEEDLES {
            assert!(
                !rec.fields().contains(needle),
                "{needle} in {}",
                rec.fields()
            );
        }
        all.push(rec);
    }
    let blob = String::from_utf8_lossy(&all.encode()).into_owned();
    for needle in NEEDLES {
        assert!(!blob.contains(needle), "{needle} in the blob");
        assert!(!format!("{:?}", all.encode()).contains(needle));
    }
}

#[test]
fn a_field_log_line_of_a_hostile_record_is_plain() {
    use crate::fieldlog::StartInfo;
    use crate::ports::WakeReason;
    use crate::telemetry::Session;
    use crate::time::Millis;

    let mut s = Session::with_field(1, WakeReason::PowerOn, StartInfo::default());
    for rec in hostile() {
        s.crashed(Millis::new(0), &rec);
    }
    let block = s
        .finish(Millis::new(10), None, 10, None, None, &Default::default())
        .block
        .expect("a block");
    let lines: Vec<&str> = block.lines().filter(|l| l.contains("k=crash")).collect();
    assert_eq!(lines.len(), 2);
    for line in lines {
        assert!(
            line.chars()
                .all(|c| c.is_ascii_alphanumeric() || "=:,._/+-?".contains(c)),
            "{line}"
        );
        for needle in NEEDLES {
            assert!(!line.contains(needle), "{needle} in {line}");
        }
    }
}

#[test]
fn a_slot_keeps_a_file_and_a_line_and_nothing_a_hook_could_say_besides() {
    use crate::crash::Slot;
    let message = "called `Option::unwrap()` on a None value: password hunter2, key sk-live-7Zq";
    let mut slot = Slot::empty();
    slot.set_location(message, 42);
    slot.seal(
        Reason::Panic,
        "0.1.0",
        &[0x6572_6f67, 0x4200_0010, 0x7365_7231],
    );
    let words: Vec<u8> = slot.words().iter().flat_map(|w| w.to_le_bytes()).collect();
    let saved = slot.read().expect("sealed");
    let record = saved.into_record(None, "panic");
    assert_eq!(record.pcs(), [0x4200_0010]);
    assert_eq!(record.location().map(Location::file), Some("?"));
    for needle in NEEDLES {
        assert!(!record.fields().contains(needle), "{needle}");
        assert!(!format!("{record:?}").contains(needle), "{needle}");
    }
    // the slot holds the message's tail bytes, which is why the record, not the slot, is what leaves the RAM
    assert!(String::from_utf8_lossy(&words).contains("sk-live-7Zq"));
}
