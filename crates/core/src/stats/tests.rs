// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::outlet::state::{Delivery, Last, PullAt};

fn month(year: u16, month: u8) -> Month {
    Month::new(year, month).unwrap()
}

#[test]
fn a_new_file_is_empty_and_round_trips() {
    let stats = Stats::new();
    assert!(stats.months.is_empty());
    assert_eq!(stats.clock(), None);
    assert_eq!(Stats::decode(&stats.encode()), Ok(stats));
}

#[test]
fn the_file_has_the_shape_of_the_plan() {
    let mut stats = Stats::new();
    stats.add(month(2026, 11), &Usage::transcribed(90));
    stats.stamp(SyncKind::Clock, UnixSecs::new(1_800_000_000));
    stats.stamp(SyncKind::Tx, UnixSecs::new(1_800_000_100));
    let text = String::from_utf8(stats.encode()).unwrap();
    assert_eq!(
        text,
        r#"{"v":1,"months":[{"m":"2026-11","tx_s":90,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0}],"older":{"tx_s":0,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0},"sync":{"clock":1800000000,"tx":1800000100}}"#
    );
    assert_eq!(Stats::decode(text.as_bytes()), Ok(stats));
}

#[test]
fn a_stamp_replaces_the_last_one_and_the_kinds_are_apart() {
    let mut stats = Stats::new();
    stats.stamp(SyncKind::Clock, UnixSecs::new(100));
    stats.stamp(SyncKind::Tx, UnixSecs::new(200));
    stats.stamp(SyncKind::Clock, UnixSecs::new(300));
    assert_eq!(stats.clock(), Some(UnixSecs::new(300)));
    assert_eq!(stats.tx(), Some(UnixSecs::new(200)));
}

#[test]
fn usage_adds_to_its_month_and_zero_adds_nothing() {
    let mut stats = Stats::new();
    stats.add(month(2026, 11), &Usage::transcribed(60));
    stats.add(month(2026, 11), &Usage::transcribed(30));
    stats.add(month(2026, 12), &Usage::ZERO);
    assert_eq!(stats.months.month(month(2026, 11)).tx_s, 90);
    assert_eq!(stats.months.months().len(), 1);
}

#[test]
fn a_file_without_sync_or_with_extra_keys_reads() {
    let stats = Stats::decode(br#"{"v":1,"months":[],"older":{},"extra":true}"#).unwrap();
    assert_eq!(stats, Stats::new());
}

#[test]
fn a_file_that_does_not_read_is_an_error() {
    for text in [
        &b""[..],
        b"not json",
        b"[]",
        br#"{"v":1,"months":[{"m":"2026-13"}]}"#,
        br#"{"v":1,"months":[{"m":"2026-11","tx_s":"x"}]}"#,
        br#"{"v":1,"sync":{"clock":"yesterday"}}"#,
    ] {
        assert_eq!(Stats::decode(text), Err(StatsError::Syntax), "{text:?}");
    }
    for text in [&br#"{"months":[]}"#[..], br#"{"v":0}"#, br#"{"v":2}"#] {
        assert_eq!(Stats::decode(text), Err(StatsError::Version), "{text:?}");
    }
}

#[test]
fn the_months_of_a_read_file_are_normalised() {
    let stats = Stats::decode(
        br#"{"v":1,"months":[{"m":"2026-11","tx_s":5},{"m":"2026-01","tx_s":1},{"m":"2026-11","tx_s":7}]}"#,
    )
    .unwrap();
    assert_eq!(stats.months.months().len(), 2);
    assert_eq!(stats.months.months()[0].m, month(2026, 1));
    assert_eq!(stats.months.month(month(2026, 11)).tx_s, 12);
}

#[test]
fn the_last_times_are_the_files_and_the_outlets() {
    let mut stats = Stats::new();
    stats.stamp(SyncKind::Clock, UnixSecs::new(10));
    stats.stamp(SyncKind::Tx, UnixSecs::new(20));
    assert_eq!(
        LastTimes::of(&stats, None),
        LastTimes {
            clock: Some(UnixSecs::new(10)),
            tx: Some(UnixSecs::new(20)),
            delivery: None,
            pull: None,
        }
    );
    let last = Last {
        delivery: Some(Delivery {
            at: 30,
            result: crate::outlet::state::Word(crate::outlet::answer::Class::Delivered),
        }),
        pull: Some(PullAt { at: 40 }),
    };
    let times = LastTimes::of(&stats, Some(&last));
    assert_eq!(times.delivery, Some(UnixSecs::new(30)));
    assert_eq!(times.pull, Some(UnixSecs::new(40)));
}

#[test]
fn the_default_is_a_file_that_reads_back() {
    assert_eq!(Stats::decode(&Stats::default().encode()), Ok(Stats::new()));
}

#[test]
fn orgsince_is_written_only_when_set_and_a_file_of_today_reads_unchanged() {
    // The key is optional on read and absent on write until set
    let today = r#"{"v":1,"months":[],"older":{"tx_s":0,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0},"sync":{"clock":5}}"#;
    let mut stats = Stats::decode(today.as_bytes()).unwrap();
    assert_eq!(stats.org_since(), None);
    assert_eq!(String::from_utf8(stats.encode()).unwrap(), today);

    stats.set_org_since(UnixSecs::new(1_800_000_000));
    let text = String::from_utf8(stats.encode()).unwrap();
    assert!(
        text.ends_with(r#""sync":{"clock":5},"orgsince":1800000000}"#),
        "{text}"
    );
    let back = Stats::decode(text.as_bytes()).unwrap();
    assert_eq!(back.org_since(), Some(UnixSecs::new(1_800_000_000)));
}

#[test]
fn the_older_reader_ignores_orgsince() {
    // today's firmware reads this struct without `orgsince`: an unknown key, which `a_file_without_sync_or_with_extra_keys_reads` shows is ignored
    #[derive(Deserialize)]
    struct Older {
        v: u32,
        #[serde(default)]
        sync: SyncTimes,
    }
    let mut stats = Stats::new();
    stats.stamp(SyncKind::Clock, UnixSecs::new(7));
    stats.set_org_since(UnixSecs::new(9));
    let older: Older = serde_json::from_slice(&stats.encode()).unwrap();
    assert_eq!((older.v, older.sync.clock), (1, Some(7)));
}

fn status() -> LastStatus {
    use crate::organise::answer::{OrgFailure, OrgFailureClass, OrgReason};
    use crate::transcribe::session::{FailureClass, LastFailure};
    use crate::transcribe::state::Reason;
    LastStatus {
        tx_done: Some(UnixSecs::new(1_800_000_100)),
        tx_failure: Some(LastFailure {
            class: FailureClass::Memo(Reason::RejectedAudio),
            at: Some(UnixSecs::new(1_800_000_200)),
        }),
        org_failure: Some(OrgFailure {
            class: OrgFailureClass::Memo(OrgReason::AgendaFull),
            at: Some(UnixSecs::new(1_800_000_300)),
        }),
    }
}

#[test]
fn last_is_written_only_when_set_and_a_file_of_today_reads_unchanged() {
    // Optional on read; an older firmware's file has none
    let today = r#"{"v":1,"months":[],"older":{"tx_s":0,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0},"sync":{"clock":5}}"#;
    let mut stats = Stats::decode(today.as_bytes()).unwrap();
    assert!(stats.last_status().is_empty());
    assert_eq!(String::from_utf8(stats.encode()).unwrap(), today);
    stats.set_last_status(&LastStatus::default());
    assert_eq!(
        String::from_utf8(stats.encode()).unwrap(),
        today,
        "empty sets nothing"
    );

    stats.set_last_status(&status());
    let text = String::from_utf8(stats.encode()).unwrap();
    assert!(
        text.contains(r#""sync":{"clock":5},"last":{"txok":1800000100,"txfail":{"at":1800000200,"c":"memo","r":"Rejected audio"},"orgfail":{"at":1800000300,"c":"memo","r":"Agenda full"}}"#),
        "{text}"
    );
    assert_eq!(
        Stats::decode(text.as_bytes()).unwrap().last_status(),
        status()
    );
}

#[test]
fn every_class_of_failure_reads_back() {
    use crate::organise::answer::{OrgFailure, OrgFailureClass};
    use crate::transcribe::answer::{Class, NetKind, Problem};
    use crate::transcribe::session::{FailureClass, LastFailure};
    for (tx, org) in [
        (FailureClass::Transient, OrgFailureClass::Transient),
        (
            FailureClass::Retry(Class::http(503)),
            OrgFailureClass::Retry(Class::Incomplete),
        ),
        (
            FailureClass::Retry(Class::Net(NetKind::Timeout)),
            OrgFailureClass::Retry(Class::Net(NetKind::Lost)),
        ),
        (
            FailureClass::Service(Problem::KeyRejected),
            OrgFailureClass::Service(Problem::KeyRejected),
        ),
        (
            FailureClass::Service(Problem::NoCredit),
            OrgFailureClass::Service(Problem::NoCredit),
        ),
    ] {
        for at in [None, Some(UnixSecs::new(1_800_000_000))] {
            let want = LastStatus {
                tx_done: None,
                tx_failure: Some(LastFailure { class: tx, at }),
                org_failure: Some(OrgFailure { class: org, at }),
            };
            let mut stats = Stats::new();
            stats.set_last_status(&want);
            let back = Stats::decode(&stats.encode()).unwrap();
            assert_eq!(back.last_status(), want, "{tx:?} {at:?}");
        }
    }
}

#[test]
fn a_part_a_status_lacks_keeps_the_files_and_what_does_not_read_is_none() {
    let mut stats = Stats::new();
    stats.set_last_status(&status());
    stats.set_last_status(&LastStatus {
        tx_done: Some(UnixSecs::new(1_900_000_000)),
        ..LastStatus::default()
    });
    let now = stats.last_status();
    assert_eq!(now.tx_done, Some(UnixSecs::new(1_900_000_000)));
    assert_eq!(now.tx_failure, status().tx_failure, "kept");
    assert_eq!(now.org_failure, status().org_failure, "kept");

    let odd = r#"{"v":1,"months":[],"older":{"tx_s":0,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0},"sync":{},"last":{"txok":7,"txfail":{"c":"memo","r":"no such reason"},"orgfail":{"c":"weather"}}}"#;
    let read = Stats::decode(odd.as_bytes()).unwrap().last_status();
    assert_eq!(read.tx_done, Some(UnixSecs::new(7)));
    assert_eq!((read.tx_failure, read.org_failure), (None, None));
}

#[test]
fn the_older_reader_ignores_last() {
    // today's firmware reads this struct without `last` or `orgsince`: unknown keys, ignored
    #[derive(Deserialize)]
    struct Older {
        v: u32,
        #[serde(default)]
        sync: SyncTimes,
    }
    let mut stats = Stats::new();
    stats.stamp(SyncKind::Clock, UnixSecs::new(7));
    stats.set_last_status(&status());
    let older: Older = serde_json::from_slice(&stats.encode()).unwrap();
    assert_eq!((older.v, older.sync.clock), (1, Some(7)));
}
