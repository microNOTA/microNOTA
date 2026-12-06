// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `compact` and the recovery of a swap that a power cut stopped.

use std::io;

use super::{agenda_of, canon, card_agenda, card_with, commit, edit, loaded_canon, names};
use crate::agenda::{
    append, compact, compact_text, compact_text_until, load, BASE_PATH, BASE_TEMP_PATH,
    JOURNAL_PATH,
};
use crate::vfs::Vfs;
use nota_core::agenda::journal::snapshot_lines;

fn base_text(records: &[nota_core::agenda::journal::Record], seq: u64) -> String {
    snapshot_lines(&agenda_of(records), seq)
        .collect::<Result<Vec<_>, _>>()
        .expect("a snapshot is written")
        .concat()
}

#[test]
fn compaction_writes_the_snapshot_swaps_it_in_and_removes_the_journal() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let records = [commit(1, 1), edit(2, 1, "Renamed"), commit(3, 2)];
    for r in &records {
        append(&mut card, r)?;
    }
    let agenda = agenda_of(&records);
    compact(&mut card, &agenda, 3)?;
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["BASE.JSL"]
    );
    assert_eq!(
        card.synced_contents(BASE_PATH),
        Some(base_text(&records, 3).into_bytes()),
        "durable and the same text the codec makes"
    );
    let loaded = load(&mut card)?;
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (3, 0));
    assert_eq!(canon(&card_agenda(loaded)), canon(&agenda));
    Ok(())
}

#[test]
fn compacting_from_text_leaves_the_card_as_compacting_from_the_agenda() -> io::Result<()> {
    let records = [commit(1, 1), edit(2, 1, "Renamed"), commit(3, 2)];
    let agenda = agenda_of(&records);
    let mut by_agenda = card_with(&[1, 2]);
    let mut by_text = card_with(&[1, 2]);
    for card in [&mut by_agenda, &mut by_text] {
        for r in &records {
            append(card, r)?;
        }
    }
    compact(&mut by_agenda, &agenda, 3)?;
    compact_text(&mut by_text, &base_text(&records, 3))?;
    assert_eq!(by_text.snapshot(), by_agenda.snapshot());
    assert_eq!(
        names(&mut by_text, nota_core::card_path!("DATA"))?,
        ["BASE.JSL"]
    );
    assert_eq!(loaded_canon(&mut by_text)?, canon(&agenda));
    Ok(())
}

#[test]
fn a_text_write_that_fails_leaves_the_old_snapshot_and_journal() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    append(&mut card, &commit(1, 1))?;
    compact(&mut card, &agenda_of(&[commit(1, 1)]), 1)?;
    append(&mut card, &commit(2, 2))?;
    card.cut_power();
    let before = card.snapshot();
    assert!(compact_text(&mut card, "text").is_err());
    assert_eq!(card.snapshot(), before);
    let mut back = card.reboot(crate::memvfs::Persistence::Synced);
    let loaded = load(&mut back)?;
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (1, 1));
    Ok(())
}

#[test]
fn the_journal_continues_after_the_snapshot() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3]);
    let first = [commit(1, 1), commit(2, 2)];
    for r in &first {
        append(&mut card, r)?;
    }
    compact(&mut card, &agenda_of(&first), 2)?;
    append(&mut card, &commit(3, 3))?;
    let all = [commit(1, 1), commit(2, 2), commit(3, 3)];
    assert_eq!(loaded_canon(&mut card)?, canon(&agenda_of(&all)));
    compact(&mut card, &agenda_of(&all), 3)?;
    assert_eq!(loaded_canon(&mut card)?, canon(&agenda_of(&all)));
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["BASE.JSL"]
    );
    Ok(())
}

#[test]
fn a_second_compaction_replaces_the_first_and_an_old_temp_file_is_removed() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    card.put(BASE_TEMP_PATH, b"half of an old snapshot");
    compact(&mut card, &agenda_of(&[commit(1, 1)]), 1)?;
    compact(&mut card, &agenda_of(&[commit(1, 1), commit(2, 2)]), 2)?;
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["BASE.JSL"]
    );
    assert_eq!(load(&mut card)?.snapshot.seq, 2);
    Ok(())
}

#[test]
fn a_whole_temp_snapshot_without_the_old_one_is_promoted() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let records = [commit(1, 1), commit(2, 2)];
    for r in &records {
        append(&mut card, r)?;
    }
    // The old snapshot was removed, the rename did not happen; the journal is still there.
    card.put(BASE_TEMP_PATH, base_text(&records, 2).as_bytes());
    let loaded = load(&mut card)?;
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (2, 0));
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["BASE.JSL"]
    );
    assert_eq!(canon(&card_agenda(loaded)), canon(&agenda_of(&records)));
    Ok(())
}

#[test]
fn a_temp_snapshot_beside_the_old_one_is_removed_and_the_old_one_and_journal_stand(
) -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    compact(&mut card, &agenda_of(&[commit(1, 1)]), 1)?;
    append(&mut card, &commit(2, 2))?;
    let newer = base_text(&[commit(1, 1), commit(2, 2)], 2);
    card.put(BASE_TEMP_PATH, newer.as_bytes());
    let loaded = load(&mut card)?;
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (1, 1));
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["BASE.JSL", "LOG.JSL"]
    );
    Ok(())
}

#[test]
fn a_temp_snapshot_that_is_not_whole_is_removed_even_without_the_old_one() -> io::Result<()> {
    let mut card = card_with(&[1]);
    append(&mut card, &commit(1, 1))?;
    let text = base_text(&[commit(1, 1)], 1);
    card.put(BASE_TEMP_PATH, &text.as_bytes()[..text.len() - 7]);
    let loaded = load(&mut card)?;
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (0, 1));
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["LOG.JSL"]
    );
    Ok(())
}

#[test]
fn a_journal_the_new_snapshot_already_holds_is_removed_at_load() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let records = [commit(1, 1), commit(2, 2)];
    for r in &records {
        append(&mut card, r)?;
    }
    card.put(BASE_PATH, base_text(&records, 2).as_bytes());
    assert!(card.contents(JOURNAL_PATH).is_some());
    let loaded = load(&mut card)?;
    assert!(loaded.records.is_empty());
    assert!(card.contents(JOURNAL_PATH).is_none());
    assert_eq!(canon(&card_agenda(loaded)), canon(&agenda_of(&records)));
    Ok(())
}

#[test]
fn a_snapshot_that_does_not_check_is_an_error_and_nothing_is_written() {
    let mut card = card_with(&[1]);
    let text = base_text(&[commit(1, 1)], 1);
    card.put(BASE_PATH, &text.as_bytes()[..text.len() - 7]);
    card.put(JOURNAL_PATH, b"anything");
    let before = card.snapshot();
    let err = load(&mut card).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(card.snapshot(), before, "the master copy is left as it is");
    assert!(
        !err.to_string().contains("Memo"),
        "no text of the data in the error"
    );
}

#[test]
fn a_failed_compaction_leaves_the_old_files_and_no_temp_file() -> io::Result<()> {
    use crate::fault::FaultVfs;
    use crate::test_support::TempCard;
    let card = TempCard::new("agenda-compact-fault")?;
    let mut plain = card.vfs();
    plain.create_dir(nota_core::card_root!())?;
    append(&mut plain, &commit(1, 1))?;
    let mut vfs = FaultVfs::new(card.vfs());
    let control = vfs.control();
    control.fail_writes_after(0);
    assert!(compact(&mut vfs, &agenda_of(&[commit(1, 1)]), 1).is_err());
    control.clear();
    assert!(!card.path(nota_core::card_path!("DATA/BASE.TMP")).exists());
    assert!(!card.path(nota_core::card_path!("DATA/BASE.JSL")).exists());
    assert!(card.path(nota_core::card_path!("DATA/LOG.JSL")).exists());
    assert_eq!(load(&mut plain)?.records.len(), 1);
    Ok(())
}

#[test]
fn a_compaction_told_to_stop_between_pieces_leaves_the_old_files_whole() -> io::Result<()> {
    let records = [commit(1, 1), edit(2, 1, "Renamed")];
    let mut card = card_with(&[1]);
    for r in &records {
        append(&mut card, r)?;
    }
    let before = (card.contents(JOURNAL_PATH), card.contents(BASE_PATH));
    let text = base_text(&records, 2) + &" ".repeat(3 * 4096);
    let mut asked = 0;
    let error = compact_text_until(&mut card, &text, &mut || {
        asked += 1;
        asked < 3
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(
        asked, 3,
        "it asks before each 4 KiB piece and stops at the no"
    );
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["LOG.JSL"]
    );
    assert_eq!(
        (card.contents(JOURNAL_PATH), card.contents(BASE_PATH)),
        before
    );
    assert_eq!(loaded_canon(&mut card)?, canon(&agenda_of(&records)));
    Ok(())
}

#[test]
fn a_compaction_nobody_stops_asks_once_per_piece_and_completes() -> io::Result<()> {
    let records = [commit(1, 1)];
    let mut card = card_with(&[1]);
    append(&mut card, &records[0])?;
    let text = base_text(&records, 1);
    let mut asked = 0;
    compact_text_until(&mut card, &text, &mut || {
        asked += 1;
        true
    })?;
    assert_eq!(asked, text.len().div_ceil(4096));
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["BASE.JSL"]
    );
    Ok(())
}
