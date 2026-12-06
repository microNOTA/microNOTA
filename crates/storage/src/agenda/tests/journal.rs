// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `load` and `append`.

use std::io;

use nota_core::agenda::journal::encode_record;

use super::{agenda_of, canon, card_agenda, card_with, commit, edit, loaded_canon, names};
use crate::agenda::{
    append, journal_len, load, write_index, BASE_PATH, BASE_TEMP_PATH, DATA_DIR, INDEX_PATH,
    JOURNAL_PATH, JOURNAL_TEMP_PATH,
};
use crate::fault::FaultVfs;
use crate::memvfs::MemVfs;
use crate::test_support::TempCard;
use crate::vfs::Vfs;

fn line(seq: u64, n: u32) -> String {
    encode_record(&commit(seq, n)).expect("a record is encoded")
}

#[test]
fn every_name_is_8_3_upper_case() {
    let paths = [
        BASE_PATH,
        BASE_TEMP_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        INDEX_PATH,
        crate::agenda::INDEX_TEMP_PATH,
    ]
    .map(str::to_owned)
    .into_iter()
    .chain([
        crate::agenda::result_path(super::rid(1_234_567)),
        crate::agenda::result_temp_path(super::rid(1_234_567)),
        crate::agenda::ogs_path(super::rid(1_234_567)),
        crate::agenda::ogs_temp_path(super::rid(1_234_567)),
    ]);
    for path in paths {
        let name = path.rsplit('/').next().unwrap();
        let (stem, extension) = name.split_once('.').expect("a name has an extension");
        assert!(
            (1..=8).contains(&stem.len()) && (1..=3).contains(&extension.len()),
            "{path}"
        );
        assert_eq!(name, name.to_ascii_uppercase(), "{path}");
        assert!(path.starts_with(nota_core::card_path!("")), "{path}");
    }
    assert_eq!(DATA_DIR, nota_core::card_path!("DATA"));
}

#[test]
fn a_card_without_files_loads_as_an_empty_agenda() -> io::Result<()> {
    let mut card = MemVfs::new();
    let loaded = load(&mut card)?;
    assert_eq!(loaded.snapshot.seq, 0);
    assert!(loaded.records.is_empty() && !loaded.torn_tail);
    assert_eq!(
        canon(&loaded.snapshot.agenda),
        canon(&nota_core::agenda::model::Agenda::new())
    );
    assert_eq!(card.events(), 0, "loading an empty card writes nothing");
    Ok(())
}

#[test]
fn append_makes_the_folder_and_the_file_and_each_record_is_durable() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    append(&mut card, &commit(1, 1))?;
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["LOG.JSL"]
    );
    assert_eq!(
        card.synced_contents(JOURNAL_PATH),
        card.contents(JOURNAL_PATH),
        "synced before append returns"
    );
    append(&mut card, &commit(2, 2))?;
    let expected = format!("{}{}", line(1, 1), line(2, 2));
    assert_eq!(
        card.synced_contents(JOURNAL_PATH).as_deref(),
        Some(expected.as_bytes())
    );
    assert_eq!(journal_len(&mut card)?, expected.len() as u64);
    let loaded = load(&mut card)?;
    assert_eq!(
        loaded.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(!loaded.torn_tail);
    let expected_agenda = agenda_of(&[commit(1, 1), commit(2, 2)]);
    assert_eq!(canon(&card_agenda(loaded)), canon(&expected_agenda));
    Ok(())
}

#[test]
fn a_card_that_never_held_a_recording_takes_the_data_folder() -> io::Result<()> {
    let mut card = MemVfs::new();
    assert!(
        write_index(&mut card, "{}").is_err(),
        "the index alone makes no folder"
    );
    assert!(names(&mut card, nota_core::card_root!()).is_err());
    append(&mut card, &commit(1, 1))?;
    write_index(&mut card, "{}")?;
    assert_eq!(names(&mut card, nota_core::card_root!())?, ["DATA"]);
    assert_eq!(
        names(&mut card, nota_core::card_path!("DATA"))?,
        ["INDEX.JSN", "LOG.JSL"]
    );
    Ok(())
}

#[test]
fn the_journal_of_a_card_without_one_is_empty() -> io::Result<()> {
    let mut card = card_with(&[]);
    assert_eq!(journal_len(&mut card)?, 0);
    Ok(())
}

#[test]
fn a_torn_last_line_is_dropped_reported_once_and_healed() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3]);
    let good = format!("{}{}", line(1, 1), line(2, 2));
    let half = &line(3, 3)[..40];
    card.put(JOURNAL_PATH, format!("{good}{half}").as_bytes());

    let loaded = load(&mut card)?;
    assert_eq!(loaded.records.len(), 2);
    assert!(loaded.torn_tail, "reported");
    assert_eq!(
        card.contents(JOURNAL_PATH).as_deref(),
        Some(good.as_bytes())
    );
    assert_eq!(
        names(&mut card, DATA_DIR)?,
        ["LOG.JSL"],
        "no temp file left"
    );

    let again = load(&mut card)?;
    assert_eq!(again.records.len(), 2);
    assert!(!again.torn_tail, "reported once");
    Ok(())
}

#[test]
fn a_torn_line_that_is_the_only_one_removes_the_journal() -> io::Result<()> {
    let mut card = card_with(&[1]);
    card.put(JOURNAL_PATH, &line(1, 1).as_bytes()[..25]);
    let loaded = load(&mut card)?;
    assert!(loaded.records.is_empty() && loaded.torn_tail);
    assert!(card.contents(JOURNAL_PATH).is_none());
    Ok(())
}

#[test]
fn a_whole_last_line_without_its_line_end_is_a_committed_record() -> io::Result<()> {
    let mut card = card_with(&[1, 2]);
    let text = format!("{}{}", line(1, 1), line(2, 2).trim_end());
    card.put(JOURNAL_PATH, text.as_bytes());
    let loaded = load(&mut card)?;
    assert_eq!(loaded.records.len(), 2, "its checksum is on the card");
    assert!(!loaded.torn_tail);
    assert_eq!(
        card.contents(JOURNAL_PATH).as_deref(),
        Some(format!("{}{}", line(1, 1), line(2, 2)).as_bytes()),
        "the line end is added so the next line starts clean"
    );
    Ok(())
}

#[test]
fn a_line_that_does_not_check_ends_the_journal_there() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3]);
    let mut bad = line(2, 2).into_bytes();
    bad[10] ^= 1;
    let mut text = line(1, 1).into_bytes();
    text.extend_from_slice(&bad);
    text.extend_from_slice(line(3, 3).as_bytes());
    card.put(JOURNAL_PATH, &text);
    let loaded = load(&mut card)?;
    assert_eq!(
        loaded.records.len(),
        1,
        "what follows a bad line is dropped"
    );
    assert!(loaded.torn_tail);
    assert_eq!(
        card.contents(JOURNAL_PATH).as_deref(),
        Some(line(1, 1).as_bytes())
    );
    Ok(())
}

#[test]
fn a_journal_that_is_not_utf8_is_cut_at_the_bad_line() -> io::Result<()> {
    let mut card = card_with(&[1]);
    let mut text = line(1, 1).into_bytes();
    text.extend_from_slice(&[0xff, 0xfe, 0x00, 0x00]);
    card.put(JOURNAL_PATH, &text);
    let loaded = load(&mut card)?;
    assert_eq!((loaded.records.len(), loaded.torn_tail), (1, true));
    Ok(())
}

#[test]
fn an_append_after_a_failed_one_starts_on_a_clean_line() -> io::Result<()> {
    let mut card = card_with(&[1, 2, 3]);
    append(&mut card, &commit(1, 1))?;
    // The card was full or failed in the middle of the second line.
    let mut half = card.contents(JOURNAL_PATH).unwrap();
    half.extend_from_slice(&line(2, 2).as_bytes()[..30]);
    card.put(JOURNAL_PATH, &half);

    append(&mut card, &commit(2, 3))?;
    let loaded = load(&mut card)?;
    assert!(!loaded.torn_tail, "the half line was healed away");
    assert_eq!(
        loaded.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        canon(&card_agenda(loaded)),
        canon(&agenda_of(&[commit(1, 1), commit(2, 3)]))
    );
    Ok(())
}

#[test]
fn a_failed_append_reports_the_error_and_the_next_one_works() -> io::Result<()> {
    let card = TempCard::new("agenda-append-fault")?;
    let mut plain = card.vfs();
    plain.create_dir(nota_core::card_root!())?;
    let mut vfs = FaultVfs::new(card.vfs());
    let control = vfs.control();
    append(&mut vfs, &commit(1, 1))?;
    control.fail_nth_write(1);
    assert!(append(&mut vfs, &commit(2, 2)).is_err());
    control.clear();
    append(&mut vfs, &commit(2, 2))?;
    let loaded = load(&mut plain)?;
    assert_eq!(loaded.records.len(), 2);
    assert!(!loaded.torn_tail);
    Ok(())
}

#[test]
fn the_files_work_on_a_real_directory_too() -> io::Result<()> {
    let card = TempCard::new("agenda-std")?;
    let mut vfs = card.vfs();
    vfs.create_dir(nota_core::card_root!())?;
    append(&mut vfs, &commit(1, 1))?;
    append(&mut vfs, &edit(2, 1, "Renamed"))?;
    let loaded = load(&mut vfs)?;
    assert_eq!(loaded.records.len(), 2);
    let a = card_agenda(loaded);
    assert_eq!(
        canon(&a),
        canon(&agenda_of(&[commit(1, 1), edit(2, 1, "Renamed")]))
    );

    crate::agenda::compact(&mut vfs, &a, 2)?;
    assert!(card.path(nota_core::card_path!("DATA/BASE.JSL")).exists());
    assert!(!card.path(nota_core::card_path!("DATA/LOG.JSL")).exists());
    let loaded = load(&mut vfs)?;
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (2, 0));
    append(&mut vfs, &commit(3, 2))?;
    assert_eq!(
        canon(&card_agenda(load(&mut vfs)?)),
        canon(&agenda_of(&[
            commit(1, 1),
            edit(2, 1, "Renamed"),
            commit(3, 2)
        ]))
    );
    Ok(())
}

#[test]
fn a_journal_larger_than_any_compaction_leaves_is_refused_untouched() {
    let mut card = card_with(&[]);
    card.put(JOURNAL_PATH, &vec![b'x'; (4 << 20) + 1]);
    let before = card.snapshot();
    let err = load(&mut card).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(card.snapshot(), before);
}

#[test]
fn loaded_canon_of_a_plain_card_is_the_empty_agenda() -> io::Result<()> {
    let mut card = card_with(&[]);
    assert_eq!(loaded_canon(&mut card)?, canon(&agenda_of(&[])));
    Ok(())
}
