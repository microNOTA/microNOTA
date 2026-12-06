// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `CrashLog::read`: the blob the device gives is decoded here, a missing, damaged or foreign blob
//! is no records and never an error, the order is the newest first and the core dump is a flag.

use nota_core::crash::{Location, Reason, Record, Records, KEEP};
use nota_core::time::UnixSecs;

use super::CrashLog;
use crate::fake::FakeBackend;

fn record(n: i64) -> Record {
    Record::new(
        Some(UnixSecs::new(1_792_000_000 + n)),
        "0.1.0",
        Reason::Panic,
        Some(Location::new("crates/core/src/lib.rs", 40)),
        &[0x4200_1000],
    )
}

fn blob(count: i64) -> Vec<u8> {
    let mut all = Records::new();
    for n in 0..count {
        all.push(record(n));
    }
    all.encode()
}

#[test]
fn a_device_without_the_key_has_no_records() {
    let fake = FakeBackend::new(0);
    let log = CrashLog::read(&fake);
    assert!(log.is_empty());
    assert!(!log.core_dump());
    assert_eq!(log.newest_first().count(), 0);
}

#[test]
fn the_records_come_back_the_newest_first() {
    let fake = FakeBackend::new(0);
    fake.set_crash_blob(Some(blob(3)));
    let log = CrashLog::read(&fake);
    let utc: Vec<i64> = log
        .newest_first()
        .map(|r| r.utc().expect("a time").get() - 1_792_000_000)
        .collect();
    assert_eq!(utc, [2, 1, 0]);
}

#[test]
fn a_full_blob_reads_back_whole() {
    let fake = FakeBackend::new(0);
    let count = i64::try_from(KEEP).expect("a small number");
    fake.set_crash_blob(Some(blob(count)));
    assert_eq!(CrashLog::read(&fake).newest_first().count(), KEEP);
}

#[test]
fn a_blob_that_does_not_read_back_is_no_records() {
    let fake = FakeBackend::new(0);
    let good = blob(2);
    let mut flipped = good.clone();
    flipped[6] ^= 0x01;
    let mut newer = good.clone();
    newer[2] = 2;
    let mut longer = good.clone();
    longer.push(0);
    let foreign = vec![0xff; nota_core::crash::BLOB_MAX + 1];
    for (what, bytes) in [
        ("a flipped bit", flipped),
        ("a newer format", newer),
        ("a trailing byte", longer),
        ("too long", foreign),
        ("empty", Vec::new()),
        ("text", b"not a blob at all".to_vec()),
        ("cut", good[..good.len() - 1].to_vec()),
    ] {
        fake.set_crash_blob(Some(bytes));
        let log = CrashLog::read(&fake);
        assert!(log.is_empty(), "{what}");
    }
}

#[test]
fn the_core_dump_is_only_a_flag_of_the_device() {
    let fake = FakeBackend::new(0);
    fake.set_core_dump(true);
    let log = CrashLog::read(&fake);
    assert!(log.core_dump());
    assert!(log.is_empty(), "a dump is no record");
}
