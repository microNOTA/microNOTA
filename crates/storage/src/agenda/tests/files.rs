// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The derived index, a memo's open copy and `reconcile`.

use std::io;

use nota_core::agenda::index::Index;
use nota_core::agenda::journal::result_json;
use nota_core::app::AgendaFailure;
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::{StateFile, Stored};
use nota_core::params::P_ORG_MODEL;
use nota_core::UnixSecs;

use super::{agenda_of, canon, card_with, commit, edit, names, rid};
use crate::agenda::{
    append, journal_len, load_failure, load_folded, load_folded_ticking, load_index, ogs_path,
    org_entries, org_line, org_unmentioned, read_index, reconcile, reconcile_ticking,
    remove_result, result_path, result_temp_path, write_index, write_org_state, write_result,
    write_result_text, OgsLine, OgsState, Reconciled, BASE_PATH, INDEX_PATH,
};
use crate::library::Library;
use crate::memvfs::MemVfs;

pub fn library(card: &MemVfs) -> io::Result<Library<MemVfs>> {
    let mut lib = Library::new(card.clone());
    lib.scan()?;
    Ok(lib)
}

fn queued() -> OgsLine {
    OgsLine::new(OgsState::Queued, None, "")
}

#[test]
fn the_index_is_written_whole_replaced_and_read_back() -> io::Result<()> {
    let mut card = card_with(&[]);
    assert_eq!(read_index(&mut card)?, None);
    write_index(&mut card, "{\"day\":\"2026-10-26\"}\n")?;
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["INDEX.JSN"]
    );
    assert_eq!(
        card.synced_contents(INDEX_PATH),
        card.contents(INDEX_PATH),
        "durable before the name appears"
    );
    card.put(nota_core::card_path!("DATA/INDEX.TMP"), b"half");
    write_index(&mut card, "{\"day\":\"2026-10-27\"}\n")?;
    assert_eq!(
        read_index(&mut card)?.as_deref(),
        Some("{\"day\":\"2026-10-27\"}\n")
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["INDEX.JSN"]
    );
    Ok(())
}

#[test]
fn an_index_that_is_not_text_or_too_large_is_invalid_data() {
    let mut card = card_with(&[]);
    card.put(INDEX_PATH, &[0xff, 0xfe]);
    assert_eq!(
        read_index(&mut card).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    card.put(INDEX_PATH, &vec![b' '; (1 << 20) + 1]);
    assert_eq!(
        read_index(&mut card).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn the_open_copy_is_the_agendas_pretty_json_and_leaves_no_temp_file() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let agenda = agenda_of(&[commit(1, 1), commit(2, 2)]);
    write_result(&mut card, &agenda, rid(2))?;
    let text = result_json(&agenda, rid(2)).expect("memo 2 is in the agenda");
    assert_eq!(
        card.contents(nota_core::card_path!("R0000002.ORG"))
            .as_deref(),
        Some(text.as_bytes())
    );
    assert_eq!(
        card.synced_contents(nota_core::card_path!("R0000002.ORG")),
        card.contents(nota_core::card_path!("R0000002.ORG"))
    );
    assert!(text.contains("\n  \"title\": \"Memo 2\""), "pretty JSON");
    write_result(&mut card, &agenda, rid(2))?;
    assert_eq!(
        names(&mut card, nota_core::card_root!())?,
        ["R0000001.WAV", "R0000002.ORG", "R0000002.WAV"]
    );
    Ok(())
}

#[test]
fn the_text_variant_writes_the_same_file_as_the_agenda_variant() -> io::Result<()> {
    let agenda = agenda_of(&[commit(1, 1), commit(2, 2)]);
    let text = result_json(&agenda, rid(2)).expect("memo 2 is in the agenda");
    let mut by_agenda = card_with(&[1, 2]);
    write_result(&mut by_agenda, &agenda, rid(2))?;
    let mut by_text = card_with(&[1, 2]);
    write_result_text(&mut by_text, rid(2), &text)?;
    assert_eq!(by_text.snapshot(), by_agenda.snapshot());
    assert_eq!(
        by_text.synced_contents(nota_core::card_path!("R0000002.ORG")),
        Some(text.into_bytes())
    );
    Ok(())
}

#[test]
fn a_memo_the_agenda_does_not_know_writes_nothing() {
    let mut card = card_with(&[1, 9]);
    let agenda = agenda_of(&[commit(1, 1)]);
    let before = card.snapshot();
    let err = write_result(&mut card, &agenda, rid(9)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert_eq!(card.snapshot(), before);
}

#[test]
fn remove_result_takes_the_copy_and_its_leftover_and_nothing_else() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let agenda = agenda_of(&[commit(1, 1), commit(2, 2)]);
    write_result(&mut card, &agenda, rid(1))?;
    write_result(&mut card, &agenda, rid(2))?;
    card.put(&result_temp_path(rid(1)), b"half");
    remove_result(&mut card, rid(1))?;
    assert_eq!(
        names(&mut card, nota_core::card_root!())?,
        ["R0000001.WAV", "R0000002.ORG", "R0000002.WAV"]
    );
    remove_result(&mut card, rid(1))?;
    Ok(())
}

#[test]
fn reconcile_writes_a_missing_copy_only_for_a_memo_with_a_recording() -> io::Result<()> {
    let card = card_with(&[1, 2]);
    let agenda = agenda_of(&[commit(1, 1), commit(2, 2), commit(3, 3)]);
    card.put(
        nota_core::card_path!("R0000001.ORG"),
        b"edited by the owner",
    );
    card.put(nota_core::card_path!("R0000002.OTM"), b"half");
    let done = reconcile(&mut library(&card)?, &agenda)?;
    assert_eq!(
        done,
        Reconciled {
            results_written: 1,
            states_removed: 0
        }
    );
    assert_eq!(
        card.contents(nota_core::card_path!("R0000001.ORG"))
            .as_deref(),
        Some(&b"edited by the owner"[..]),
        "a copy that exists is not rewritten"
    );
    assert_eq!(
        card.contents(nota_core::card_path!("R0000002.ORG")),
        result_json(&agenda, rid(2)).map(String::into_bytes)
    );
    assert!(
        card.contents(nota_core::card_path!("R0000003.ORG"))
            .is_none(),
        "memo 3 has no recording"
    );
    assert!(card
        .contents(nota_core::card_path!("R0000002.OTM"))
        .is_none());
    assert_eq!(
        reconcile(&mut library(&card)?, &agenda)?,
        Reconciled::default()
    );
    Ok(())
}

#[test]
fn reconcile_removes_the_state_file_of_a_memo_that_committed_and_keeps_the_others() -> io::Result<()>
{
    let mut card = card_with(&[1, 2, 3]);
    let agenda = agenda_of(&[commit(1, 1)]);
    write_result(&mut card, &agenda, rid(1))?;
    for n in [1, 2] {
        write_org_state(&mut card, rid(n), &queued())?;
    }
    card.put(nota_core::card_path!("ORG/R0000001.TMP"), b"1|Q|0||");
    let done = reconcile(&mut library(&card)?, &agenda)?;
    assert_eq!(
        done,
        Reconciled {
            results_written: 0,
            states_removed: 1
        }
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("ORG"))?,
        ["R0000002.OGS"]
    );
    assert!(card.contents(&ogs_path(rid(2))).is_some());
    assert_eq!(
        reconcile(&mut library(&card)?, &agenda)?,
        Reconciled::default()
    );
    Ok(())
}

#[test]
fn reconcile_on_a_card_without_the_folders_does_nothing() -> io::Result<()> {
    let card = MemVfs::new();
    let done = reconcile(&mut library(&card)?, &agenda_of(&[commit(1, 1)]))?;
    assert_eq!(done, Reconciled::default());
    Ok(())
}

#[test]
fn the_leftover_name_is_not_the_transcripts() {
    assert_eq!(
        result_temp_path(rid(7)),
        nota_core::card_path!("R0000007.OTM")
    );
    assert_eq!(result_path(rid(7)), nota_core::card_path!("R0000007.ORG"));
}

// --- what the `app` is told ------------------------------------------------------

#[test]
fn the_app_gets_every_recording_with_its_state_file_and_its_transcript() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3, 4]);
    write_org_state(&mut card, rid(1), &queued())?;
    write_org_state(
        &mut card,
        rid(2),
        &OgsLine::new(OgsState::Failed(OrgReason::Refused), None, ""),
    )?;
    card.put(&ogs_path(rid(3)), b"garbage");
    crate::transcript::write_transcript(&mut card, rid(2), "words")?;
    let entries = org_entries(&mut library(&card)?)?;
    let of = |n: u32| *entries.iter().find(|e| e.id == rid(n)).expect("listed");
    assert_eq!(entries.len(), 4);
    assert_eq!(
        (of(1).file, of(1).has_transcript),
        (StateFile::Queued, false)
    );
    assert_eq!(
        (of(2).file, of(2).has_transcript),
        (StateFile::Failed(OrgReason::Refused), true)
    );
    assert_eq!(of(3).file, StateFile::Damaged);
    assert_eq!(of(4).file, StateFile::Absent, "a memo with no file at all");
    Ok(())
}

#[test]
fn the_app_gets_every_recording_of_a_long_list_with_its_own_state_file() -> io::Result<()> {
    let numbers: Vec<u32> = (1..=30).collect();
    let mut card = card_with(&numbers);
    for &n in numbers.iter().filter(|n| *n % 3 != 0) {
        write_org_state(&mut card, rid(n), &queued())?;
    }
    let entries = org_entries(&mut library(&card)?)?;
    assert_eq!(entries.len(), 30);
    for e in &entries {
        let expected = if e.id.number() % 3 == 0 {
            StateFile::Absent
        } else {
            StateFile::Queued
        };
        assert_eq!(e.file, expected, "memo {}", e.id.number());
    }
    Ok(())
}

#[test]
fn the_state_line_of_a_mark_names_the_one_model() {
    let line = org_line(
        Stored::Failed(OrgReason::NoTranscript),
        Some(UnixSecs::new(1_760_000_000)),
    );
    assert_eq!(line.model(), P_ORG_MODEL);
    assert_eq!(line.state(), OgsState::Failed(OrgReason::NoTranscript));
    assert_eq!(line.at(), Some(UnixSecs::new(1_760_000_000)));
    assert_eq!(org_line(Stored::Queued, None).state(), OgsState::Queued);
}

#[test]
fn the_index_is_none_when_it_is_missing_or_damaged_and_whole_otherwise() -> io::Result<()> {
    let mut card = card_with(&[1]);
    assert!(load_index(&mut card).is_none());
    let index = Index::build(
        &agenda_of(&[commit(1, 1)]),
        UnixSecs::new(1_760_000_000),
        &nota_core::tz::UTC,
    )
    .expect("a date");
    write_index(&mut card, &index.encode().expect("encodes"))?;
    assert_eq!(load_index(&mut card), Some(index));
    write_index(&mut card, "{\"not an index\"")?;
    assert!(load_index(&mut card).is_none());
    Ok(())
}

#[test]
fn a_folded_load_brings_the_agenda_the_last_record_and_the_journal_size() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let (empty, len) = load_folded(&mut card)?;
    assert_eq!((empty.seq, len), (0, 0));
    append(&mut card, &commit(1, 1))?;
    append(&mut card, &commit(2, 2))?;
    let (folded, len) = load_folded(&mut card)?;
    assert_eq!((folded.seq, folded.agenda.tasks().len()), (2, 2));
    assert_eq!(len, journal_len(&mut card)?);
    assert!(len > 0);
    Ok(())
}

#[test]
fn a_snapshot_that_does_not_check_is_damaged_and_a_dead_card_is_a_failed_load() {
    let mut card = card_with(&[1]);
    card.put(BASE_PATH, b"{\"kind\":\"nota-agenda\"}\n");
    let error = load_folded(&mut card).unwrap_err();
    assert_eq!(load_failure(&error), AgendaFailure::Damaged);
    let dead = card_with(&[1]);
    dead.cut_power();
    let error = load_folded(&mut dead.clone()).unwrap_err();
    assert_eq!(load_failure(&error), AgendaFailure::Load);
}

#[test]
fn a_load_reads_in_pieces_of_8_kib_and_ticks_after_each() -> io::Result<()> {
    let mut card = card_with(&[1]);
    append(&mut card, &commit(1, 1))?;
    for seq in 2..=120 {
        append(
            &mut card,
            &edit(seq, 1, &format!("Renamed {seq} {}", "x".repeat(200))),
        )?;
    }
    let len = journal_len(&mut card)?;
    assert!(len > 3 * 8192, "the journal spans several pieces: {len} B");
    let mut ticks = 0u64;
    let (folded, _) = load_folded_ticking(&mut card, &mut || ticks += 1)?;
    assert_eq!(folded.seq, 120);
    assert_eq!(
        ticks,
        len.div_ceil(8192),
        "one tick per piece of the journal"
    );
    let plain = load_folded(&mut card)?.0;
    assert_eq!(canon(&folded.agenda), canon(&plain.agenda));
    Ok(())
}

#[test]
fn reconcile_ticks_after_each_file_it_writes_or_removes() -> io::Result<()> {
    let card = card_with(&[1, 2, 3]);
    let agenda = agenda_of(&[commit(1, 1), commit(2, 2)]);
    card.put(nota_core::card_path!("R0000003.OTM"), b"half");
    let mut ticks = 0;
    let done = reconcile_ticking(&mut library(&card)?, &agenda, &mut || ticks += 1)?;
    assert_eq!(done.results_written, 2);
    assert_eq!(ticks, 3, "the leftover and the two copies");
    Ok(())
}

// --- no memo lost between the steps -----------------------------------------

fn done_at(secs: i64) -> nota_core::transcribe::state::Stored {
    use nota_core::transcribe::state::{Stored as TxStored, StoredState};
    TxStored::new(StoredState::Done, Some(UnixSecs::new(secs)), "m")
}

#[test]
fn a_transcribed_memo_without_a_state_or_a_result_is_listed_with_the_time_of_its_done_line(
) -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3, 4, 5, 6]);
    for n in 1..=4 {
        crate::transcript::write_transcript(&mut card, rid(n), "words")?;
        crate::transcript::write_state(&mut card, rid(n), &done_at(1_000 + i64::from(n)))?;
    }
    crate::transcript::write_transcript(&mut card, rid(6), "words")?;
    write_org_state(&mut card, rid(2), &queued())?;
    write_result_text(&mut card, rid(3), "{}")?;
    let mut lib = library(&card)?;
    let entries = org_entries(&mut lib)?;
    let mut lost: Vec<(u32, i64)> = org_unmentioned(&mut lib, &entries)?
        .into_iter()
        .map(|(id, at)| (id.number(), at.get()))
        .collect();
    lost.sort_unstable();
    assert_eq!(
        lost,
        [(1, 1_001), (4, 1_004)],
        "2 has a state file, 3 a result, 5 no transcript, 6 no line to read"
    );
    Ok(())
}

#[test]
fn a_set_aside_memo_is_never_listed_for_the_repair_and_a_done_line_clears_a_count() -> io::Result<()>
{
    use nota_core::organise::answer::OrgReason;
    use nota_core::transcribe::answer::{Class, NetKind};
    let mut card = card_with(&[1, 2]);
    for n in 1..=2 {
        crate::transcript::write_transcript(&mut card, rid(n), "words")?;
        crate::transcript::write_state(&mut card, rid(n), &done_at(1_000))?;
    }
    let aside = OgsState::SetAside(OrgReason::Transient(Class::Net(NetKind::Timeout)));
    write_org_state(&mut card, rid(1), &OgsLine::new(aside, None, "m"))?;
    let mut lib = library(&card)?;
    let entries = org_entries(&mut lib)?;
    let lost: Vec<u32> = org_unmentioned(&mut lib, &entries)?
        .into_iter()
        .map(|(id, _)| id.number())
        .collect();
    assert_eq!(lost, [2], "memo 1 has a state file, set aside or not");

    // a memo that failed two sessions and is then transcribed: both new lines are the plain ones
    card.put(nota_core::card_path!("TX/R0000002.TXS"), b"1|Q|0||f2\n");
    write_org_state(
        &mut card,
        rid(2),
        &OgsLine::new(OgsState::queued(2), None, "m"),
    )?;
    super::super::write_done_queued(&mut card, rid(2), &done_at(2_000), None)?;
    assert_eq!(
        card.contents(nota_core::card_path!("TX/R0000002.TXS"))
            .as_deref(),
        Some(&b"1|D|2000|m|\n"[..])
    );
    assert_eq!(
        card.contents(nota_core::card_path!("ORG/R0000002.OGS"))
            .as_deref(),
        Some(format!("1|Q|0|{}|\n", nota_core::params::P_ORG_MODEL).as_bytes())
    );
    Ok(())
}

#[test]
fn the_queued_line_is_written_before_the_done_line() -> io::Result<()> {
    let mut card = card_with(&[1]);
    crate::transcript::write_transcript(&mut card, rid(1), "words")?;
    card.put(nota_core::card_path!("TX/R0000001.TXS"), b"1|Q|0||\n");
    let before = card.events();
    super::super::write_done_queued(
        &mut card,
        rid(1),
        &done_at(1_000),
        Some(UnixSecs::new(1_000)),
    )?;
    let total = card.events() - before;
    assert!(total > 2, "two files, each its own writes: {total}");

    // a cut after any number of the writes: the done line never exists without the queued one
    for cut in 0..=total {
        let mut card = card_with(&[1]);
        crate::transcript::write_transcript(&mut card, rid(1), "words")?;
        card.put(nota_core::card_path!("TX/R0000001.TXS"), b"1|Q|0||\n");
        card.cut_power_after(cut, false);
        let _ = super::super::write_done_queued(
            &mut card,
            rid(1),
            &done_at(1_000),
            Some(UnixSecs::new(1_000)),
        );
        let mut back = card.reboot(crate::memvfs::Persistence::Synced);
        let done = crate::transcript::read_stored(&mut back, rid(1))?
            .is_some_and(|s| s.state() == nota_core::transcribe::state::StoredState::Done);
        let queued = back.contents(&ogs_path(rid(1))).is_some()
            || back
                .contents(nota_core::card_path!("ORG/R0000001.TMP"))
                .is_some();
        assert!(!done || queued, "a cut after {cut} of {total} writes");
    }
    Ok(())
}

#[test]
fn a_refused_queued_line_still_writes_the_done_line_and_reports_it() -> io::Result<()> {
    let card = card_with(&[1]);
    let mut faulty = crate::fault::FaultVfs::new(card.clone());
    let control = faulty.control();
    control.fail_nth_write(1);
    let result = super::super::write_done_queued(&mut faulty, rid(1), &done_at(1_000), None);
    assert!(result.is_err(), "the refusal is reported");
    let mut back = card.clone();
    let stored = crate::transcript::read_stored(&mut back, rid(1))?.expect("the done line");
    assert_eq!(stored.at(), Some(UnixSecs::new(1_000)));
    assert!(card.contents(&ogs_path(rid(1))).is_none());
    Ok(())
}
