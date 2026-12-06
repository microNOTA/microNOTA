// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo state arrows, the `.TXS` line and `derive`.

use proptest::prelude::*;

use crate::params::K_TX_REASON_MAX;
use crate::time::UnixSecs;
use crate::transcribe::state::{
    derive, Damaged, MemoState, Reason, ServiceCode, StateFile, Stored, StoredState,
};
use crate::usage::Audio;

fn secs(n: i64) -> Option<UnixSecs> {
    Some(UnixSecs::new(n))
}

fn stored(state: StoredState) -> Stored {
    Stored::new(state, secs(1_790_000_000), "gpt-transcribe")
}

fn present(state: StoredState) -> StateFile {
    StateFile::Present(stored(state))
}

#[test]
fn the_line_of_each_state_is_exact() {
    let cases = [
        (StoredState::Queued, "1|Q|1790000000|gpt-transcribe|"),
        (StoredState::NoSpeech, "1|N|1790000000|gpt-transcribe|"),
        (StoredState::Done, "1|D|1790000000|gpt-transcribe|"),
        (
            StoredState::Failed(Reason::RejectedAudio),
            "1|F|1790000000|gpt-transcribe|Rejected audio",
        ),
        (
            StoredState::Failed(Reason::service("Invalid_Value")),
            "1|F|1790000000|gpt-transcribe|invalid_value",
        ),
    ];
    for (state, line) in cases {
        assert_eq!(stored(state).print(), line);
        assert_eq!(Stored::parse(line), Ok(stored(state)), "{line}");
    }
}

#[test]
fn an_unset_clock_is_written_as_zero_and_read_back_as_unset() {
    let s = Stored::new(StoredState::Queued, None, "");
    assert_eq!(s.print(), "1|Q|0||");
    assert_eq!(Stored::parse("1|Q|0||"), Ok(s));
    assert_eq!(Stored::new(StoredState::Queued, secs(-5), "").at(), None);
}

#[test]
fn a_line_end_is_accepted_after_the_line() {
    let line = stored(StoredState::Done).print();
    assert_eq!(
        Stored::parse(&format!("{line}\n")),
        Ok(stored(StoredState::Done))
    );
    assert_eq!(
        Stored::parse(&format!("{line}\r\n")),
        Ok(stored(StoredState::Done))
    );
    assert_eq!(Stored::parse(&format!("{line}\n\n")), Err(Damaged));
    assert_eq!(Stored::parse(&format!("{line}\nx")), Err(Damaged));
}

#[test]
fn every_damaged_line_is_refused() {
    for line in [
        "",
        "\n",
        "1|Q|0|",
        "1|Q|0|||",
        "2|Q|0||",
        "0|Q|0||",
        "1|X|0||",
        "1|q|0||",
        "1|Q|0||reason",
        "1|N|0||reason",
        "1|D|0||reason",
        "1|F|0||",
        "1|F|0||Rejected  audio",
        "1|F|0||UPPER",
        "1|F|0||an_error_code_that_is_way_too_long",
        "1|Q||m|",
        "1|Q|-1|m|",
        "1|Q|+1|m|",
        "1|Q|1e3|m|",
        "1|Q|99999999999999999999|m|",
        "1|Q|0|mödel|",
        "1|Q|0|a b|",
        "1|Q|0|aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa|",
        "garbage",
    ] {
        assert_eq!(Stored::parse(line), Err(Damaged), "{line:?}");
    }
}

#[test]
fn bytes_that_are_not_utf8_or_not_a_line_are_damaged() {
    assert_eq!(StateFile::read(&[0xff, 0xfe, b'1']), StateFile::Damaged);
    assert_eq!(StateFile::read(b""), StateFile::Damaged);
    assert_eq!(
        StateFile::read(b"1|Q|0||\n"),
        StateFile::Present(Stored::new(StoredState::Queued, None, ""))
    );
}

#[test]
fn a_model_is_cut_to_printable_ascii_without_the_separator() {
    let s = Stored::new(StoredState::Done, None, "gpt|trans cribe-ö");
    assert_eq!(s.model(), "gpttranscribe-");
    assert_eq!(
        Stored::new(StoredState::Done, None, &"m".repeat(200))
            .model()
            .len(),
        64
    );
}

#[test]
fn derive_follows_the_state_table() {
    use MemoState::{Done, Failed, NoSpeech, NotQueued, Queued};
    let failed = Reason::FileMissing;
    let cases = [
        (StateFile::Absent, false, NotQueued),
        (StateFile::Damaged, false, Queued),
        (present(StoredState::Queued), false, Queued),
        (present(StoredState::NoSpeech), false, NoSpeech),
        (present(StoredState::Failed(failed)), false, Failed(failed)),
        // The transcript was lost: send again.
        (present(StoredState::Done), false, Queued),
        // A transcript wins over whatever the line says, or over no line at all.
        (StateFile::Absent, true, Done),
        (StateFile::Damaged, true, Done),
        (present(StoredState::Queued), true, Done),
        (present(StoredState::NoSpeech), true, Done),
        (present(StoredState::Failed(failed)), true, Done),
        (present(StoredState::Done), true, Done),
    ];
    for (file, has_transcript, expected) in cases {
        assert_eq!(
            derive(&file, has_transcript),
            expected,
            "{file:?} {has_transcript}"
        );
    }
}

#[test]
fn working_and_not_queued_are_never_stored() {
    assert_eq!(Stored::of(MemoState::Working, None, "m"), None);
    assert_eq!(Stored::of(MemoState::NotQueued, None, "m"), None);
    for state in [
        MemoState::Queued,
        MemoState::NoSpeech,
        MemoState::Done,
        MemoState::Failed(Reason::BadAnswer),
    ] {
        let s = Stored::of(state, secs(1), "m");
        assert!(s.is_some(), "{state:?}");
        // What is stored derives back to the same state, except *done*, which needs its transcript.
        let file = StateFile::Present(s.unwrap_or_else(|| stored(StoredState::Queued)));
        let expected = if state == MemoState::Done {
            MemoState::Queued
        } else {
            state
        };
        assert_eq!(derive(&file, false), expected);
    }
}

#[test]
fn the_arrows_are_those_of_plan_6_1() {
    use MemoState::{Done, Failed, NoSpeech, NotQueued, Queued, Working};
    let f = Failed(Reason::TooLarge);
    let allowed = [
        (NotQueued, Queued),
        (Queued, Working),
        (Working, Done),
        (Working, NoSpeech),
        (Working, f),
        (Working, Queued),
        (NoSpeech, Queued),
        (f, Queued),
    ];
    let all = [NotQueued, Queued, Working, Done, NoSpeech, f];
    for from in all {
        for to in all {
            assert_eq!(
                from.can_become(to),
                allowed.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
}

#[test]
fn reasons_fit_and_read_back() {
    let fixed = [
        Reason::RejectedAudio,
        Reason::TooLarge,
        Reason::FileMissing,
        Reason::BadAnswer,
    ];
    for reason in fixed {
        assert!(
            reason.as_str().chars().count() <= K_TX_REASON_MAX,
            "{reason}"
        );
        let line = stored(StoredState::Failed(reason)).print();
        assert_eq!(
            Stored::parse(&line).map(|s| s.state()),
            Ok(StoredState::Failed(reason))
        );
    }
}

#[test]
fn a_service_code_is_cleaned_cut_or_replaced() {
    assert_eq!(
        Reason::service("Rate-Limit.Exceeded").as_str(),
        "rate-limit.exceeded"
    );
    assert_eq!(Reason::service("a b\n|c").as_str(), "abc");
    assert_eq!(
        Reason::service("organization_spend_limit_exceeded").as_str(),
        "organization_spend_limit"
    );
    assert_eq!(Reason::service("").as_str(), "Bad answer");
    assert_eq!(Reason::service("!!! ä").as_str(), "Bad answer");
    assert_eq!(ServiceCode::parse("Upper"), None);
    assert_eq!(ServiceCode::parse(""), None);
}

proptest! {
    #[test]
    fn every_stored_line_reads_back(
        kind in 0u8..4,
        code in "[ -~]{0,40}",
        at in prop::option::of(0i64..10_000_000_000),
        model in "\\PC{0,80}",
    ) {
        let state = match kind {
            0 => StoredState::Queued,
            1 => StoredState::NoSpeech,
            2 => StoredState::Failed(Reason::service(&code)),
            _ => StoredState::Done,
        };
        let s = Stored::new(state, at.map(UnixSecs::new), &model);
        let line = s.print();
        prop_assert!(!line.contains('\n'));
        prop_assert_eq!(Stored::parse(&line), Ok(s.clone()));
        prop_assert_eq!(Stored::parse(&format!("{line}\n")), Ok(s));
    }

    #[test]
    fn a_line_that_parses_is_canonical(text in "[ -~\n]{0,60}") {
        if let Ok(s) = Stored::parse(&text) {
            let line = text.strip_suffix('\n').unwrap_or(&text);
            prop_assert_eq!(s.print(), line);
        }
    }

    #[test]
    fn nothing_that_reads_gives_working(bytes in prop::collection::vec(any::<u8>(), 0..64), txt in any::<bool>()) {
        let state = derive(&StateFile::read(&bytes), txt);
        prop_assert_ne!(state, MemoState::Working);
    }
}

// --- Version 2: the audio seconds of a done memo ---------------

fn audio(secs: u32, estimated: bool) -> Option<Audio> {
    Some(Audio { secs, estimated })
}

#[test]
fn a_done_line_with_audio_is_version_two_and_without_it_stays_version_one() {
    let done = stored(StoredState::Done);
    assert_eq!(done.print(), "1|D|1790000000|gpt-transcribe|");
    let counted = done.clone().with_audio(audio(95, false));
    assert_eq!(counted.print(), "2|D|1790000000|gpt-transcribe||95");
    let estimated = done.with_audio(audio(95, true));
    assert_eq!(estimated.print(), "2|D|1790000000|gpt-transcribe||95e");
    for line in [counted.print(), estimated.print()] {
        let read = Stored::parse(&line).expect("a version 2 line is read");
        assert_eq!(read.print(), line);
        assert_eq!(read.state(), StoredState::Done);
    }
    assert_eq!(
        Stored::parse("2|D|1790000000|gpt-transcribe||95e")
            .unwrap()
            .audio(),
        audio(95, true)
    );
    assert_eq!(
        Stored::parse("2|D|1790000000|gpt-transcribe||95")
            .unwrap()
            .audio(),
        audio(95, false)
    );
}

#[test]
fn the_line_an_older_firmware_wrote_is_still_read_and_has_no_audio() {
    // `NOTA/TX/R0000123.TXS` of a memo transcribed before the audio seconds were stored: version 1,
    // with a line end
    let old = "1|D|1790000000|gpt-transcribe|\n";
    let read = Stored::parse(old).expect("version 1 is read");
    assert_eq!(read.state(), StoredState::Done);
    assert_eq!(read.audio(), None);
    assert_eq!(StateFile::read(old.as_bytes()), StateFile::Present(read));
    // the other states have no audio and keep version 1 even if one is given
    let queued = stored(StoredState::Queued).with_audio(audio(5, false));
    assert_eq!(queued.audio(), None);
    assert_eq!(queued.print(), "1|Q|1790000000|gpt-transcribe|");
}

#[test]
fn a_version_two_line_that_is_not_a_done_memo_with_audio_is_damaged() {
    for line in [
        "2|Q|1790000000|gpt-transcribe||95",
        "2|N|1790000000|gpt-transcribe||95",
        "2|F|1790000000|gpt-transcribe|Bad answer|95",
        "2|D|1790000000|gpt-transcribe|",
        "2|D|1790000000|gpt-transcribe||",
        "2|D|1790000000|gpt-transcribe||e",
        "2|D|1790000000|gpt-transcribe||-5",
        "2|D|1790000000|gpt-transcribe||9.5",
        "2|D|1790000000|gpt-transcribe||95x",
        "2|D|1790000000|gpt-transcribe||95ee",
        "2|D|1790000000|gpt-transcribe||99999999999",
        "1|D|1790000000|gpt-transcribe||95",
        "3|D|1790000000|gpt-transcribe||95",
    ] {
        assert_eq!(Stored::parse(line), Err(Damaged), "{line}");
    }
}

proptest! {
    #[test]
    fn a_done_line_with_audio_reads_back(secs in 0u32.., estimated in any::<bool>(), at in 0i64..4_000_000_000) {
        let line = Stored::new(StoredState::Done, secs_at(at), "m").with_audio(audio(secs, estimated));
        prop_assert_eq!(Stored::parse(&line.print()), Ok(line));
    }
}

fn secs_at(n: i64) -> Option<UnixSecs> {
    secs(n).filter(|t| t.get() > 0)
}

// --- set aside and the failed-session count --------

use std::num::NonZeroU8;

use crate::transcribe::answer::{Class, NetKind, Transient};

fn fails(n: u8) -> StoredState {
    StoredState::queued(n)
}

fn aside(class: Class) -> StoredState {
    StoredState::SetAside(Reason::Transient(class))
}

#[test]
fn the_new_lines_are_exact() {
    let cases = [
        (fails(2), "1|Q|1790000000|gpt-transcribe||f2"),
        (fails(255), "1|Q|1790000000|gpt-transcribe||f255"),
        (
            aside(Class::Net(NetKind::Timeout)),
            "1|S|1790000000|gpt-transcribe|net-timeout",
        ),
        (
            aside(Class::http(503)),
            "1|S|1790000000|gpt-transcribe|http-503",
        ),
        (
            StoredState::SetAside(Reason::BadAnswer),
            "1|S|1790000000|gpt-transcribe|Bad answer",
        ),
    ];
    for (state, line) in cases {
        assert_eq!(stored(state).print(), line);
        assert_eq!(Stored::parse(line), Ok(stored(state)), "{line}");
    }
    assert_eq!(
        fails(0),
        StoredState::Queued,
        "no failed session: the plain line"
    );
}

#[test]
fn every_class_reads_back_and_fits_the_reason_limit() {
    let mut classes: Vec<Class> = NetKind::ALL.into_iter().map(Class::Net).collect();
    classes.extend([100, 408, 409, 425, 429, 500, 503, 599, 999].map(Class::http));
    classes.push(Class::Incomplete);
    for class in classes {
        let reason = Reason::Transient(class);
        assert!(reason.as_str().len() <= K_TX_REASON_MAX, "{reason}");
        assert_eq!(Class::parse(&class.to_string()), Some(class));
        let line = stored(StoredState::SetAside(reason)).print();
        assert_eq!(
            Stored::parse(&line),
            Ok(stored(StoredState::SetAside(reason)))
        );
    }
}

#[test]
fn the_class_of_a_failure_is_its_kind_or_its_status() {
    assert_eq!(
        Class::of(&Transient::net(NetKind::Lost)),
        Class::Net(NetKind::Lost)
    );
    assert_eq!(Class::of(&Transient::http(503, None)), Class::http(503));
    assert_eq!(Class::parse("http-50"), None);
    assert_eq!(Class::parse("http-0503"), None);
    assert_eq!(Class::parse("http-+50"), None);
    assert_eq!(Class::parse("net-"), None);
    assert_eq!(Class::parse("net-Timeout"), None);
    assert_eq!(Class::parse("503"), None);
    assert_eq!(Class::parse("incomplete"), Some(Class::Incomplete));
    assert_eq!(Class::parse("Incomplete"), None);
}

#[test]
fn a_fail_count_is_only_read_on_a_queued_line_and_only_from_1_to_255() {
    let fine = |n: u8| format!("1|Q|1790000000|m||f{n}");
    for n in [1, 2, 9, 10, 255] {
        let read = Stored::parse(&fine(n)).expect("a count");
        assert_eq!((read.state(), read.fails()), (fails(n), n));
    }
    let damaged = [
        "1|Q|1790000000|m||f0",
        "1|Q|1790000000|m||f256",
        "1|Q|1790000000|m||f02",
        "1|Q|1790000000|m||f",
        "1|Q|1790000000|m||2",
        "1|Q|1790000000|m||f+2",
        "1|Q|1790000000|m||f-2",
        "1|Q|1790000000|m||g2",
        "1|Q|1790000000|m|net-timeout|f2",
        "1|N|1790000000|m||f2",
        "1|D|1790000000|m||f2",
        "1|F|1790000000|m|Rejected audio|f2",
        "1|S|1790000000|m|net-timeout|f2",
        "1|Q|1790000000|m||f2|f2",
        "1|S|1790000000|m|",
        "1|S|1790000000|m|Not a reason",
    ];
    for line in damaged {
        assert_eq!(Stored::parse(line), Err(Damaged), "{line}");
    }
    assert_eq!(stored(StoredState::Done).fails(), 0);
}

#[test]
fn a_fail_count_belongs_to_a_queued_line_only() {
    let counted = stored(StoredState::Queued).with_fails(3);
    assert_eq!(counted.state(), fails(3));
    assert_eq!(
        counted.with_fails(0).state(),
        StoredState::Queued,
        "cleared"
    );
    let done = stored(StoredState::Done).with_fails(3);
    assert_eq!(done.state(), StoredState::Done);
    assert_eq!(done.print(), "1|D|1790000000|gpt-transcribe|");
    assert_eq!(done.fails(), 0);
}

#[test]
fn derive_reads_the_new_lines() {
    let class = Class::Net(NetKind::Timeout);
    let reason = Reason::Transient(class);
    assert_eq!(derive(&present(fails(2)), false), MemoState::Queued);
    assert_eq!(
        derive(&present(aside(class)), false),
        MemoState::SetAside(reason)
    );
    for state in [fails(2), aside(class)] {
        assert_eq!(
            derive(&present(state), true),
            MemoState::Done,
            "a transcript means done, whatever the line says"
        );
    }
}

/// Whether the older firmware read a `.TXS` line, its rule copied: version 1 with five fields
/// (`Q`, `N`, `D` with no reason; `F` with a fixed reason or a service code) or version 2's done line
/// with its audio seconds. Anything else was damaged, which `derive` turns into *queued*.
fn read_by_older_firmware(text: &str) -> bool {
    let line = text.strip_suffix('\n').unwrap_or(text);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let fixed = ["Rejected audio", "Too large", "File missing", "Bad answer"];
    match line.split('|').collect::<Vec<_>>()[..] {
        ["1", "Q" | "N" | "D", utc, _, ""] => digits(utc),
        ["1", "F", utc, _, reason] => {
            digits(utc) && (fixed.contains(&reason) || ServiceCode::parse(reason).is_some())
        }
        ["2", "D", utc, _, "", audio] => digits(utc) && digits(audio.trim_end_matches('e')),
        _ => false,
    }
}

#[test]
fn an_older_firmware_reads_the_new_lines_as_damaged_and_so_queued() {
    let new_lines = [
        stored(fails(2)).print(),
        stored(aside(Class::Net(NetKind::Timeout))).print(),
        stored(aside(Class::http(503))).print(),
    ];
    for line in new_lines {
        assert!(!read_by_older_firmware(&line), "{line}");
        let old = StateFile::Damaged;
        assert_eq!(
            derive(&old, false),
            MemoState::Queued,
            "a downgrade retries: {line}"
        );
    }
}

#[test]
fn the_lines_of_today_read_unchanged() {
    let today = [
        ("1|Q|1790000000|gpt-transcribe|", StoredState::Queued),
        ("1|N|1790000000|gpt-transcribe|", StoredState::NoSpeech),
        ("1|D|1790000000|gpt-transcribe|", StoredState::Done),
        ("1|Q|0||", StoredState::Queued),
        (
            "1|F|1790000000|gpt-transcribe|Rejected audio",
            StoredState::Failed(Reason::RejectedAudio),
        ),
        (
            "1|F|1790000000|gpt-transcribe|http-503",
            StoredState::Failed(Reason::service("http-503")),
        ),
        (
            "1|F|1790000000|gpt-transcribe|invalid_value",
            StoredState::Failed(Reason::service("invalid_value")),
        ),
    ];
    for (line, state) in today {
        let read = Stored::parse(line).expect(line);
        assert_eq!(
            (read.state(), read.print()),
            (state, line.to_string()),
            "{line}"
        );
        assert!(read_by_older_firmware(line), "{line}");
    }
    let audio = Stored::parse("2|D|1790000000|gpt-transcribe||95e").expect("version 2");
    assert_eq!(
        audio.audio(),
        Some(Audio {
            secs: 95,
            estimated: true
        })
    );
    assert_eq!(audio.print(), "2|D|1790000000|gpt-transcribe||95e");
    assert!(read_by_older_firmware(&audio.print()));
}

proptest! {
    #[test]
    fn every_new_line_reads_back(
        kind in 0u8..3,
        n in 1u8..=255,
        status in 100u16..=999,
        net in 0usize..9,
        at in prop::option::of(0i64..10_000_000_000),
        model in "\\PC{0,80}",
    ) {
        let state = match kind {
            0 => StoredState::Retry(NonZeroU8::new(n).expect("non-zero")),
            1 => aside(Class::Net(NetKind::ALL[net])),
            _ => aside(Class::http(status)),
        };
        let s = Stored::new(state, at.map(UnixSecs::new), &model);
        let line = s.print();
        prop_assert!(!line.contains('\n'));
        prop_assert_eq!(Stored::parse(&line), Ok(s));
    }
}
