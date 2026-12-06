// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Crash records: the bounds, the keep-last-N rule and the blob.

mod prop;
mod secrecy;
mod slot;

use super::*;

pub(super) fn record(n: i64) -> Record {
    Record::new(
        Some(UnixSecs::new(1_792_000_000 + n)),
        "0.1.0",
        Reason::Exception(28),
        Some(Location::new("crates/core/src/crash/mod.rs", 120)),
        &[0x4200_1234, 0x4200_5678],
    )
}

pub(super) fn records(n: i64) -> Records {
    let mut all = Records::new();
    for i in 0..n {
        all.push(record(i));
    }
    all
}

/// Seals a hand-made body: the CRC-32 of everything before it, as `encode` ends a blob.
pub(super) fn seal(mut body: Vec<u8>) -> Vec<u8> {
    let crc = Crc32::of(&body);
    body.extend_from_slice(&crc.to_le_bytes());
    body
}

/// A record's bytes as a hostile writer could make them: no check of any bound.
pub(super) fn raw(
    flags: u8,
    secs: i64,
    version: &str,
    reason: (u8, u8),
    file: Option<(&str, u32)>,
    pcs: &[u32],
) -> Vec<u8> {
    let mut out = vec![flags];
    out.extend_from_slice(&secs.to_le_bytes());
    out.push(version.len() as u8);
    out.extend_from_slice(version.as_bytes());
    out.extend_from_slice(&[reason.0, reason.1]);
    if let Some((file, line)) = file {
        out.push(file.len() as u8);
        out.extend_from_slice(file.as_bytes());
        out.extend_from_slice(&line.to_le_bytes());
    }
    out.push(pcs.len() as u8);
    for pc in pcs {
        out.extend_from_slice(&pc.to_le_bytes());
    }
    out
}

pub(super) fn blob(count: u8, parts: &[Vec<u8>]) -> Vec<u8> {
    let mut body = vec![b'C', b'R', 1, count];
    for part in parts {
        body.extend_from_slice(part);
    }
    seal(body)
}

fn good_raw() -> Vec<u8> {
    raw(
        3,
        1_792_000_000,
        "0.1.0",
        (2, 28),
        Some(("src/main.rs", 7)),
        &[0x4200_0000],
    )
}

#[test]
fn a_reason_is_a_reset_word_or_an_exception_and_reads_back_as_written() {
    use crate::fieldlog::reset_word;
    for code in [4, 5, 6, 7, 9] {
        let word = reset_word(code);
        let reason = Reason::parse(word).unwrap_or_else(|| panic!("{word}"));
        assert_eq!(reason.to_string(), word);
    }
    for word in [
        "power_on",
        "deep_sleep",
        "sw",
        "ext",
        "unknown",
        "exception:",
        "exception:256",
        "exception:-1",
    ] {
        assert_eq!(Reason::parse(word), None, "{word}");
    }
    assert_eq!(Reason::parse("exception:28"), Some(Reason::Exception(28)));
    assert_eq!(Reason::Exception(0).to_string(), "exception:0");
}

#[test]
fn a_return_address_is_kept_inside_the_chips_code_only() {
    assert_eq!(code_pc(0x4200_1234), Some(0x4200_1234));
    assert_eq!(code_pc(0x4037_0000), Some(0x4037_0000));
    assert_eq!(code_pc(0x4000_1000), Some(0x4000_1000));
    // the window bits of a windowed call: bit 31 set, the code region restored
    assert_eq!(code_pc(0x8037_0010), Some(0x4037_0010));
    assert_eq!(code_pc(0xC200_0010), Some(0x4200_0010));
    for outside in [
        0,
        0x3FC8_0000,
        0x3C00_0000,
        0x4006_0000,
        0x403E_0000,
        0x4400_0000,
        0x6000_0000,
        u32::MAX - 0x8000_0000,
    ] {
        assert_eq!(code_pc(outside), None, "{outside:#x}");
    }
}

#[test]
fn a_record_holds_at_most_sixteen_addresses_and_only_code() {
    let pcs: Vec<u32> = (0..40).map(|i| 0x4200_0000 + i * 4).collect();
    let rec = Record::new(None, "1.0.0", Reason::Panic, None, &pcs);
    assert_eq!(rec.pcs(), &pcs[..PCS_MAX]);
    let mixed = Record::new(
        None,
        "1.0.0",
        Reason::Panic,
        None,
        &[0x3FC8_0000, 0x4200_0004, 0xDEAD_BEEF, 0x4200_0008],
    );
    assert_eq!(mixed.pcs(), [0x4200_0004, 0x4200_0008]);
}

#[test]
fn the_file_keeps_its_tail_as_a_path_and_anything_else_is_a_question_mark() {
    let long = format!("{}lib.rs", "very_long_directory/".repeat(5));
    let kept = Location::new(&long, 1);
    assert_eq!(kept.file().len(), FILE_MAX);
    assert!(kept.file().ends_with("directory/lib.rs"));
    assert_eq!(Location::new("a b\\c\u{e4}.rs", 1).file(), "a_b_c_.rs");
    assert_eq!(Location::new("assertion failed: x > 3", 1).file(), "?");
    assert_eq!(Location::new("", 9).file(), "?");
    assert_eq!(Location::new("main.rs", 9).line(), 9);
}

#[test]
fn the_version_is_a_short_version_text() {
    let rec = |v: &str| {
        Record::new(None, v, Reason::Panic, None, &[])
            .version()
            .to_string()
    };
    assert_eq!(rec("0.1.0-rc.1+abc"), "0.1.0-rc.1+abc");
    assert_eq!(rec(""), "unknown");
    assert_eq!(rec("a b,c=d"), "a_b_c_d");
    assert_eq!(rec(&"9".repeat(80)).len(), VERSION_MAX);
}

#[test]
fn the_fields_are_numbers_and_words_in_one_line() {
    assert_eq!(
        record(5).fields(),
        "utc=1792000005,ver=0.1.0,reason=exception:28,at=crates/core/src/crash/mod.rs:120,pcs=42001234:42005678"
    );
    let bare = Record::new(None, "0.1.0", Reason::Brownout, None, &[]);
    assert_eq!(
        bare.fields(),
        "utc=na,ver=0.1.0,reason=brownout,at=na,pcs=na"
    );
}

#[test]
fn only_the_last_keep_records_stay_the_oldest_go_first() {
    assert_eq!(KEEP, 5);
    let all = records(8);
    assert_eq!(all.len(), KEEP);
    let times: Vec<i64> = all
        .iter()
        .map(|r| r.utc().unwrap().get() - 1_792_000_000)
        .collect();
    assert_eq!(times, [3, 4, 5, 6, 7]);
    let newest: Vec<i64> = all
        .newest_first()
        .map(|r| r.utc().unwrap().get() - 1_792_000_000)
        .collect();
    assert_eq!(newest, [7, 6, 5, 4, 3]);
    assert_eq!(records(KEEP as i64).len(), KEEP);
    assert_eq!(records(2).len(), 2);
}

#[test]
fn a_blob_reads_back_equal() {
    for n in 0..=KEEP as i64 + 2 {
        let all = records(n);
        assert_eq!(Records::decode(&all.encode()), Ok(all));
    }
    let bare = Record::new(None, "9", Reason::TaskWdt, None, &[]);
    let mut all = Records::new();
    all.push(bare);
    all.push(Record::new(
        Some(UnixSecs::new(0)),
        "9",
        Reason::IntWdt,
        Some(Location::new("x.rs", 0)),
        &[0x4000_0000],
    ));
    assert_eq!(Records::decode(&all.encode()), Ok(all));
}

#[test]
fn the_largest_blob_is_the_bound() {
    let big = Record::new(
        Some(UnixSecs::new(i64::MIN)),
        &"v".repeat(VERSION_MAX),
        Reason::Exception(255),
        Some(Location::new(&format!("{}.rs", "d".repeat(80)), u32::MAX)),
        &[0x4200_0000; 20],
    );
    let mut all = Records::new();
    for _ in 0..KEEP + 1 {
        all.push(big.clone());
    }
    let bytes = all.encode();
    assert_eq!(bytes.len(), BLOB_MAX);
    assert_eq!(Records::decode(&bytes), Ok(all));
    assert_eq!(
        Records::decode(&[bytes.as_slice(), &[0]].concat()),
        Err(Error::Size)
    );
}

#[test]
fn a_new_record_joins_the_stored_ones_and_a_damaged_blob_is_dropped() {
    let stored = records(KEEP as i64).encode();
    let after = Records::decode(&Records::append_blob(Some(&stored), record(99))).unwrap();
    assert_eq!(after.len(), KEEP);
    assert_eq!(after.newest_first().next(), Some(&record(99)));
    assert_eq!(after.iter().next(), Some(&record(1)));

    let first = Records::decode(&Records::append_blob(None, record(1))).unwrap();
    assert_eq!(first.len(), 1);
    let mut damaged = stored;
    damaged[10] ^= 0x40;
    let alone = Records::decode(&Records::append_blob(Some(&damaged), record(2))).unwrap();
    assert_eq!(alone.len(), 1);
    assert_eq!(
        Records::decode(&Records::append_blob(Some(b"junk"), record(3)))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_blob_that_is_not_ours_is_refused_with_its_reason() {
    let good = records(2).encode();
    assert_eq!(Records::decode(&[]), Err(Error::Short));
    assert_eq!(Records::decode(&good[..7]), Err(Error::Short));
    let mut bad = good.clone();
    bad[0] = b'X';
    assert_eq!(Records::decode(&bad), Err(Error::Magic));
    let mut bad = good.clone();
    bad[2] = 2;
    assert_eq!(Records::decode(&bad), Err(Error::Format));
    let mut bad = good.clone();
    let mid = bad.len() / 2;
    bad[mid] ^= 1;
    assert_eq!(Records::decode(&bad), Err(Error::Crc));
    let mut bad = good.clone();
    bad.truncate(good.len() - 1);
    assert_eq!(Records::decode(&bad), Err(Error::Crc));
    assert_eq!(Records::decode(&blob(2, &[good_raw()])), Err(Error::Short));
    assert_eq!(
        Records::decode(&blob(0, &[good_raw()])),
        Err(Error::Trailing)
    );
    assert_eq!(Records::decode(&blob(1, &[good_raw()])).unwrap().len(), 1);
}

#[test]
fn more_records_than_the_device_keeps_are_refused() {
    let parts: Vec<Vec<u8>> = (0..=KEEP).map(|_| good_raw()).collect();
    assert_eq!(
        Records::decode(&blob(KEEP as u8 + 1, &parts)),
        Err(Error::Count)
    );
    assert_eq!(
        Records::decode(&blob(KEEP as u8, &parts[..KEEP]))
            .unwrap()
            .len(),
        KEEP
    );
}

#[test]
fn more_than_sixteen_addresses_are_refused_even_with_a_good_crc() {
    let ok: Vec<u32> = vec![0x4200_0010; PCS_MAX];
    let too_many: Vec<u32> = vec![0x4200_0010; PCS_MAX + 1];
    let build = |pcs: &[u32]| blob(1, &[raw(3, 5, "1.0.0", (2, 1), Some(("a.rs", 1)), pcs)]);
    assert_eq!(
        Records::decode(&build(&ok))
            .unwrap()
            .iter()
            .next()
            .unwrap()
            .pcs()
            .len(),
        PCS_MAX
    );
    assert_eq!(Records::decode(&build(&too_many)), Err(Error::Count));
    assert_eq!(
        Records::decode(&build(&[0x4200_0010; 30])),
        Err(Error::Count)
    );
}

#[test]
fn a_field_this_version_would_not_write_is_refused() {
    let one = |part: Vec<u8>| Records::decode(&blob(1, &[part]));
    let long_version = "1".repeat(VERSION_MAX + 1);
    let long_file = format!("{}.rs", "f".repeat(FILE_MAX));
    let cases: [(&str, Vec<u8>, Error); 11] = [
        (
            "unknown flag",
            raw(4, 0, "1", (1, 0), None, &[]),
            Error::Field,
        ),
        (
            "a time without its flag",
            raw(0, 7, "1", (1, 0), None, &[]),
            Error::Field,
        ),
        (
            "a long version",
            raw(0, 0, &long_version, (1, 0), None, &[]),
            Error::Field,
        ),
        (
            "a version with a space",
            raw(0, 0, "1 0", (1, 0), None, &[]),
            Error::Field,
        ),
        (
            "an empty version",
            raw(0, 0, "", (1, 0), None, &[]),
            Error::Field,
        ),
        (
            "a long file",
            raw(2, 0, "1", (1, 0), Some((&long_file, 1)), &[]),
            Error::Field,
        ),
        (
            "a file that is no path",
            raw(2, 0, "1", (1, 0), Some(("a b.rs", 1)), &[]),
            Error::Field,
        ),
        (
            "a file that is no .rs",
            raw(2, 0, "1", (1, 0), Some(("main.c", 1)), &[]),
            Error::Field,
        ),
        (
            "an address outside the code",
            raw(0, 0, "1", (1, 0), None, &[0x3FC8_0000]),
            Error::Field,
        ),
        (
            "a reason from nowhere",
            raw(0, 0, "1", (9, 0), None, &[]),
            Error::Reason,
        ),
        (
            "a cause on a reason without one",
            raw(0, 0, "1", (1, 4), None, &[]),
            Error::Reason,
        ),
    ];
    for (what, part, error) in cases {
        assert_eq!(one(part), Err(error), "{what}");
    }
    let mut utf = raw(0, 0, "1", (1, 0), None, &[]);
    utf[10] = 0xFF;
    assert_eq!(one(utf), Err(Error::Field), "version not UTF-8");
}

#[test]
fn a_field_log_line_carries_the_record_and_no_more() {
    use crate::fieldlog::StartInfo;
    use crate::ports::WakeReason;
    use crate::telemetry::Session;
    use crate::time::Millis;

    let mut s = Session::with_field(
        4,
        WakeReason::PowerOn,
        StartInfo {
            rst: "panic",
            ..StartInfo::default()
        },
    );
    s.crashed(Millis::new(0), &record(1));
    let finished = s.finish(
        Millis::new(500),
        Some(UnixSecs::new(1_792_000_030)),
        595,
        None,
        None,
        &Default::default(),
    );
    let block = finished.block.expect("a block");
    let lines: Vec<&str> = block.lines().filter(|l| l.contains("k=crash")).collect();
    assert_eq!(
        lines,
        ["E,boot=4,up=0,k=crash,utc=1792000001,ver=0.1.0,reason=exception:28,at=crates/core/src/crash/mod.rs:120,pcs=42001234:42005678"]
    );
}
