// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organise state files.

use std::io;

use nota_core::organise::answer::OrgReason;
use nota_core::UnixSecs;

use super::files::library;
use super::{card_with, names, rid};
use crate::agenda::{
    ogs_path, remove_org_state, scan_org, write_org_state, Damaged, OgsEntry, OgsFile, OgsLine,
    OgsState,
};
use crate::memvfs::MemVfs;
use crate::vfs::Vfs;

fn line(state: OgsState) -> OgsLine {
    OgsLine::new(state, Some(UnixSecs::new(1_760_000_000)), "gpt-5.4-mini")
}

#[test]
fn a_line_is_printed_in_the_pattern_of_the_transcription_state() {
    assert_eq!(
        line(OgsState::Queued).print(),
        "1|Q|1760000000|gpt-5.4-mini|"
    );
    assert_eq!(
        line(OgsState::Failed(OrgReason::TooLong)).print(),
        "1|F|1760000000|gpt-5.4-mini|Too long"
    );
    assert_eq!(
        OgsLine::new(OgsState::Queued, None, "").print(),
        "1|Q|0||",
        "a clock that was not set is 0"
    );
}

#[test]
fn every_state_and_reason_round_trips() {
    let mut states = vec![OgsState::Queued];
    states.extend(OrgReason::ALL.map(OgsState::Failed));
    for state in states {
        for at in [None, Some(UnixSecs::new(1_760_000_000))] {
            let written = OgsLine::new(state, at, "m-1");
            assert_eq!(OgsLine::parse(&written.print()), Ok(written.clone()));
            assert_eq!(
                OgsLine::parse(&format!("{}\n", written.print())),
                Ok(written),
                "with its line end"
            );
        }
    }
}

/// The fifth reason is one more word in the same field; any other word is still
/// a damaged line (an older firmware reads this one that way and queues the memo again).
#[test]
fn the_agenda_full_reason_is_one_word_of_the_reason_field() {
    let written = line(OgsState::Failed(OrgReason::AgendaFull));
    assert_eq!(written.print(), "1|F|1760000000|gpt-5.4-mini|Agenda full");
    assert_eq!(
        OgsFile::read(b"1|F|1760000000|gpt-5.4-mini|Agenda full\n"),
        OgsFile::Present(written)
    );
    for near in [
        "agenda full",
        "Agenda  full",
        "Agenda full!",
        "Agenda",
        "Full",
    ] {
        let text = format!("1|F|1760000000|gpt-5.4-mini|{near}");
        assert_eq!(OgsLine::parse(&text), Err(Damaged), "{text:?}");
    }
    assert!(OrgReason::AgendaFull.as_str().len() <= nota_core::params::K_ORG_REASON_MAX);
}

#[test]
fn the_model_is_cut_to_printable_ascii_without_the_separator() {
    let line = OgsLine::new(OgsState::Queued, None, "gp|t 5é\n");
    assert_eq!(line.model(), "gpt5");
    assert_eq!(
        OgsLine::new(OgsState::Queued, None, &"m".repeat(100))
            .model()
            .len(),
        64
    );
}

#[test]
fn a_line_that_is_not_ours_is_damaged() {
    for text in [
        "",
        "1|Q|0||x",
        "2|Q|0||",
        "1|X|0||",
        "1|F|0||",
        "1|F|0||Nonsense",
        "1|Q|0",
        "1|Q|0|||",
        "1|Q|-5||",
        "1|Q||",
        "1|Q|1e3||",
        "1|Q|0|a b|",
        "1|N|0||",
        "1|D|0||",
    ] {
        assert_eq!(OgsLine::parse(text), Err(Damaged), "{text:?}");
    }
    assert_eq!(OgsFile::read(&[0xff, 0xfe]), OgsFile::Damaged);
}

#[test]
fn a_state_file_is_written_with_its_folder_and_replaced_by_the_next() -> io::Result<()> {
    let mut card = card_with(&[7]);
    write_org_state(&mut card, rid(7), &line(OgsState::Queued))?;
    assert_eq!(
        card.contents(nota_core::card_path!("ORG/R0000007.OGS"))
            .as_deref(),
        Some(&b"1|Q|1760000000|gpt-5.4-mini|\n"[..])
    );
    write_org_state(
        &mut card,
        rid(7),
        &line(OgsState::Failed(OrgReason::Refused)),
    )?;
    assert_eq!(
        card.contents(&ogs_path(rid(7))).as_deref(),
        Some(&b"1|F|1760000000|gpt-5.4-mini|Refused\n"[..])
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("ORG"))?,
        ["R0000007.OGS"]
    );
    remove_org_state(&mut card, rid(7))?;
    assert_eq!(
        names(&mut card, nota_core::card_path!("ORG"))?,
        Vec::<String>::new()
    );
    remove_org_state(&mut card, rid(7))?;
    Ok(())
}

#[test]
fn a_state_file_needs_the_recordings_folder() {
    let mut card = MemVfs::new();
    let err = write_org_state(&mut card, rid(7), &line(OgsState::Queued)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn the_scan_lists_the_files_of_memos_that_exist_newest_first() -> io::Result<()> {
    let mut card = card_with(&[2, 5, 9]);
    assert!(scan_org(&mut library(&card)?)?.is_empty(), "no folder yet");
    for n in [2, 5, 9, 11] {
        write_org_state(&mut card, rid(n), &line(OgsState::Queued))?;
    }
    card.put(nota_core::card_path!("ORG/R0000005.OGS"), b"garbage");
    let found = scan_org(&mut library(&card)?)?;
    assert_eq!(
        found,
        [
            OgsEntry {
                id: rid(9),
                file: OgsFile::Present(line(OgsState::Queued))
            },
            OgsEntry {
                id: rid(5),
                file: OgsFile::Damaged
            },
            OgsEntry {
                id: rid(2),
                file: OgsFile::Present(line(OgsState::Queued))
            },
        ],
        "memo 11 has no recording"
    );
    Ok(())
}

#[test]
fn the_scan_promotes_a_whole_temp_file_whose_state_file_is_missing_and_removes_the_rest(
) -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3]);
    card.create_dir(nota_core::card_path!("ORG"))?;
    card.put(
        nota_core::card_path!("ORG/R0000001.TMP"),
        b"1|Q|1760000000|m|\n",
    );
    card.put(nota_core::card_path!("ORG/R0000002.TMP"), b"1|Q|17600");
    write_org_state(&mut card, rid(3), &line(OgsState::Queued))?;
    card.put(nota_core::card_path!("ORG/R0000003.TMP"), b"1|Q|0||\n");
    let found = scan_org(&mut library(&card)?)?;
    assert_eq!(
        found.iter().map(|e| e.id).collect::<Vec<_>>(),
        [rid(3), rid(1)]
    );
    assert_eq!(
        found[0].file,
        OgsFile::Present(line(OgsState::Queued)),
        "the state file wins over its leftover"
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("ORG"))?,
        ["R0000001.OGS", "R0000003.OGS"]
    );
    assert_eq!(scan_org(&mut library(&card)?)?, found, "idempotent");
    Ok(())
}

// --- set aside and the failed-session count --------

use nota_core::transcribe::answer::{Class, NetKind};

fn aside(class: Class) -> OgsState {
    OgsState::SetAside(OrgReason::Transient(class))
}

#[test]
fn the_new_lines_are_exact_and_round_trip() {
    let cases = [
        (OgsState::queued(2), "1|Q|1760000000|gpt-5.4-mini||f2"),
        (OgsState::queued(255), "1|Q|1760000000|gpt-5.4-mini||f255"),
        (
            aside(Class::Net(NetKind::Timeout)),
            "1|S|1760000000|gpt-5.4-mini|net-timeout",
        ),
        (
            aside(Class::http(503)),
            "1|S|1760000000|gpt-5.4-mini|http-503",
        ),
        (
            OgsState::SetAside(OrgReason::Refused),
            "1|S|1760000000|gpt-5.4-mini|Refused",
        ),
    ];
    for (state, text) in cases {
        assert_eq!(line(state).print(), text);
        assert_eq!(OgsLine::parse(text), Ok(line(state)), "{text}");
    }
    assert_eq!(
        OgsState::queued(0),
        OgsState::Queued,
        "no failed session: the plain line"
    );
    for kind in NetKind::ALL {
        let written = line(aside(Class::Net(kind)));
        assert!(written.print().len() < 80);
        assert_eq!(OgsLine::parse(&written.print()), Ok(written));
    }
}

#[test]
fn a_count_belongs_to_a_queued_line_and_runs_from_1_to_255() {
    for text in [
        "1|Q|0||f0",
        "1|Q|0||f256",
        "1|Q|0||f02",
        "1|Q|0||f",
        "1|Q|0||2",
        "1|Q|0||f+2",
        "1|Q|0||f-2",
        "1|Q|0|x|f2",
        "1|Q|0||f2|f2",
        "1|Q|0|net-timeout|f2",
        "1|F|0|Refused|f2",
        "1|S|0|net-timeout|f2",
        "1|S|0||",
        "1|S|0|Nonsense",
        "1|S|0|net-nonsense",
        "1|S|0|http-50",
    ] {
        assert_eq!(OgsLine::parse(text), Err(Damaged), "{text:?}");
    }
}

/// Whether the firmware before the set-aside state read an `.OGS` line, its rule copied: five fields, version 1,
/// `Q` with no reason, `F` with one of the five words, a time of digits. Anything else was damaged,
/// which the queue turns into *queued*.
fn read_by_the_older_firmware(text: &str) -> bool {
    let line = text.strip_suffix('\n').unwrap_or(text);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match line.split('|').collect::<Vec<_>>()[..] {
        ["1", "Q", utc, _, ""] => digits(utc),
        ["1", "F", utc, _, reason] => digits(utc) && OrgReason::parse(reason).is_some(),
        _ => false,
    }
}

#[test]
fn an_older_firmware_reads_the_new_lines_as_damaged_and_so_queued() {
    for state in [
        OgsState::queued(2),
        aside(Class::Net(NetKind::Timeout)),
        aside(Class::http(503)),
        OgsState::SetAside(OrgReason::Refused),
    ] {
        let text = line(state).print();
        assert!(!read_by_the_older_firmware(&text), "{text}");
    }
}

#[test]
fn the_lines_of_today_read_unchanged() {
    let mut today = vec![("1|Q|1760000000|gpt-5.4-mini|".to_string(), OgsState::Queued)];
    today.extend(OrgReason::ALL.map(|reason| {
        (
            format!("1|F|1760000000|gpt-5.4-mini|{}", reason.as_str()),
            OgsState::Failed(reason),
        )
    }));
    for (text, state) in today {
        assert!(read_by_the_older_firmware(&text), "{text}");
        assert_eq!(OgsLine::parse(&text), Ok(line(state)), "{text}");
        assert_eq!(line(state).print(), text);
    }
    assert_eq!(
        OgsLine::parse("1|Q|0||"),
        Ok(OgsLine::new(OgsState::Queued, None, ""))
    );
}

#[test]
fn the_scan_and_the_entries_carry_the_new_states_to_the_queue() -> io::Result<()> {
    use nota_core::organise::queue::StateFile;
    let mut card = card_with(&[1, 2, 3]);
    write_org_state(&mut card, rid(1), &line(OgsState::queued(2)))?;
    write_org_state(&mut card, rid(2), &line(aside(Class::http(503))))?;
    write_org_state(&mut card, rid(3), &line(OgsState::Queued))?;
    let entries = crate::agenda::org_entries(&mut library(&card)?)?;
    let files: Vec<(u32, StateFile)> = entries.iter().map(|e| (e.id.number(), e.file)).collect();
    assert_eq!(
        files,
        [
            (3, StateFile::Queued),
            (
                2,
                StateFile::SetAside(OrgReason::Transient(Class::http(503)))
            ),
            (
                1,
                StateFile::from(nota_core::organise::queue::Stored::queued(2))
            ),
        ],
        "newest first"
    );
    assert_eq!(entries[2].fails(), 2);
    Ok(())
}
