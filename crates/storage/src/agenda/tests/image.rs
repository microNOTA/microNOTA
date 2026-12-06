// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The binary image beside the snapshot: used only
//! when it belongs to the snapshot on the card and checks, ignored in every other case, and a power
//! cut at any write of it leaves a card that loads the same agenda.

use std::io;

use nota_core::agenda::journal::{snapshot_image, snapshot_lines, Crc32, Record};
use nota_core::agenda::model::image::IMAGE_SCHEMA;
use nota_core::agenda::model::Agenda;
use nota_core::app::AgendaFailure;

use super::{agenda_of, canon, card_agenda, card_with, commit, edit, names, sweep};
use crate::agenda::{
    append, compact, load, load_failure, remove_image, write_image_until, Loaded, BASE_PATH,
    DATA_DIR, IMAGE_PATH, IMAGE_TEMP_PATH,
};
use crate::memvfs::{MemVfs, Persistence};

fn text_of(agenda: &Agenda, seq: u64) -> String {
    snapshot_lines(agenda, seq)
        .collect::<Result<Vec<_>, _>>()
        .expect("a snapshot is written")
        .concat()
}

fn image_of(agenda: &Agenda, seq: u64) -> Vec<u8> {
    snapshot_image(agenda, seq, &text_of(agenda, seq)).expect("the snapshot has an end line")
}

/// Journals `records`, compacts them at `seq` and writes the image.
fn compacted(records: &[Record], seq: u64) -> io::Result<MemVfs> {
    let mut card = card_with(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    for r in records {
        append(&mut card, r)?;
    }
    let agenda = agenda_of(records);
    compact(&mut card, &agenda, seq)?;
    write_image_until(&mut card, &image_of(&agenda, seq), &mut || true)?;
    Ok(card)
}

fn records() -> Vec<Record> {
    vec![commit(1, 1), edit(2, 1, "Renamed"), commit(3, 2)]
}

fn loaded_agenda(card: &mut MemVfs) -> io::Result<(Loaded, String)> {
    let loaded = load(card)?;
    let text = canon(&card_agenda(load(card)?));
    Ok((loaded, text))
}

/// The same checksum rule as the image's: its last four bytes.
fn refreshed(mut bytes: Vec<u8>) -> Vec<u8> {
    let end = bytes.len() - 4;
    let crc = Crc32::of(&bytes[..end]).to_le_bytes();
    bytes[end..].copy_from_slice(&crc);
    bytes
}

/// The snapshot text an older firmware wrote: an unknown kind, sealed again.
fn old_kind_text(agenda: &Agenda, seq: u64) -> String {
    let text = text_of(agenda, seq).replace("\"nota-agenda\"", "\"unknown-agenda\"");
    let (body, _) = text.rsplit_once("{\"end\"").expect("an end line");
    let lines = body.lines().count();
    format!(
        "{body}{{\"end\":{lines},\"crc\":\"{:08x}\"}}\n",
        Crc32::of(body.as_bytes())
    )
}

#[test]
fn a_snapshot_of_the_old_kind_is_damaged_and_left_alone() -> io::Result<()> {
    let agenda = agenda_of(&records());
    let old = old_kind_text(&agenda, 3);
    let mut card = card_with(&[1]);
    card.put(BASE_PATH, old.as_bytes());
    let error = load(&mut card).expect_err("the old kind is refused");
    assert_eq!(load_failure(&error), AgendaFailure::Damaged);
    assert_eq!(card.contents(BASE_PATH), Some(old.into_bytes()));
    Ok(())
}

#[test]
fn an_image_tied_to_a_snapshot_of_the_old_kind_still_loads_from_the_image() -> io::Result<()> {
    // The tie covers the end line, not the kind: a card compacted by an older firmware keeps
    // its agenda until the next compaction writes the current kind.
    let records = records();
    let agenda = agenda_of(&records);
    let old = old_kind_text(&agenda, 3);
    let image = snapshot_image(&agenda, 3, &old).expect("the snapshot has an end line");
    let mut card = card_with(&[1]);
    card.put(BASE_PATH, old.as_bytes());
    card.put(IMAGE_PATH, &image);
    let loaded = load(&mut card)?;
    assert!(loaded.from_image);
    assert_eq!(canon(&card_agenda(loaded)), canon(&agenda));
    assert_eq!(
        card.contents(BASE_PATH),
        Some(old.into_bytes()),
        "not rewritten"
    );
    Ok(())
}

#[test]
fn an_image_beside_its_snapshot_is_what_the_load_reads() -> io::Result<()> {
    let records = records();
    let mut card = compacted(&records, 3)?;
    assert_eq!(names(&mut card, DATA_DIR)?, ["BASE.IMG", "BASE.JSL"]);
    assert_eq!(
        card.synced_contents(IMAGE_PATH),
        Some(image_of(&agenda_of(&records), 3)),
        "durable"
    );
    let (loaded, text) = loaded_agenda(&mut card)?;
    assert!(loaded.from_image);
    assert_eq!(loaded.snapshot.seq, 3);
    assert_eq!(text, canon(&agenda_of(&records)));
    Ok(())
}

#[test]
fn a_card_without_an_image_loads_from_the_text() -> io::Result<()> {
    let records = records();
    let mut card = compacted(&records, 3)?;
    remove_image(&mut card)?;
    let (loaded, text) = loaded_agenda(&mut card)?;
    assert!(!loaded.from_image);
    assert_eq!(text, canon(&agenda_of(&records)));
    Ok(())
}

#[test]
fn the_journal_after_the_image_is_replayed_on_it() -> io::Result<()> {
    let records = records();
    let mut with_image = compacted(&records, 3)?;
    let mut without = compacted(&records, 3)?;
    remove_image(&mut without)?;
    let tail = [edit(4, 2, "Again"), commit(5, 3), commit(6, 4)];
    for card in [&mut with_image, &mut without] {
        for r in &tail {
            append(card, r)?;
        }
    }
    let (a, a_text) = loaded_agenda(&mut with_image)?;
    let (b, b_text) = loaded_agenda(&mut without)?;
    assert!((a.from_image, b.from_image) == (true, false));
    assert_eq!((a.records.len(), a.snapshot.seq), (3, 3));
    assert_eq!(a_text, b_text);
    let all: Vec<Record> = records.iter().chain(&tail).cloned().collect();
    assert_eq!(a_text, canon(&agenda_of(&all)));
    Ok(())
}

#[test]
fn an_image_that_is_not_the_snapshots_is_ignored() -> io::Result<()> {
    let records = records();
    let agenda = agenda_of(&records);
    let expected = canon(&agenda);
    let good = image_of(&agenda, 3);

    // Folded from an older snapshot: the compaction that came after wrote none.
    let older = agenda_of(&records[..2]);
    let stale = image_of(&older, 2);
    let mut other_schema = good.clone();
    other_schema[4..8].copy_from_slice(&(IMAGE_SCHEMA + 1).to_le_bytes());
    let mut flipped = good.clone();
    flipped[good.len() / 2] ^= 0x10;
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("an older snapshot's", stale),
        ("a flipped byte", flipped),
        ("cut short", good[..good.len() - 5].to_vec()),
        ("cut to the header", good[..48].to_vec()),
        ("empty", Vec::new()),
        ("not an image", b"{\"kind\":\"nota-agenda\"}\n".to_vec()),
        ("another schema, checksum right", refreshed(other_schema)),
        ("a byte more", [good.clone(), vec![0]].concat()),
    ];
    for (what, bytes) in cases {
        let mut card = compacted(&records, 3)?;
        card.put(IMAGE_PATH, &bytes);
        let (loaded, text) = loaded_agenda(&mut card)?;
        assert!(!loaded.from_image, "{what}");
        assert_eq!(text, expected, "{what}: the text path gives the agenda");
        assert_eq!(
            card.contents(IMAGE_PATH),
            Some(bytes),
            "{what}: a load does not write the image"
        );
    }
    Ok(())
}

#[test]
fn an_image_without_a_snapshot_is_ignored() -> io::Result<()> {
    let mut card = card_with(&[1]);
    let agenda = agenda_of(&records());
    write_image_until(&mut card, &image_of(&agenda, 3), &mut || true)?;
    let loaded = load(&mut card)?;
    assert!(!loaded.from_image);
    assert_eq!((loaded.snapshot.seq, loaded.records.len()), (0, 0));
    Ok(())
}

#[test]
fn a_snapshot_that_changed_since_the_image_was_made_is_read_as_text() -> io::Result<()> {
    let records = records();
    let mut card = compacted(&records, 3)?;
    let longer: Vec<Record> = records.iter().cloned().chain([commit(4, 5)]).collect();
    compact(&mut card, &agenda_of(&longer), 4)?;
    assert!(
        card.contents(IMAGE_PATH).is_some(),
        "the old image is still there"
    );
    let (loaded, text) = loaded_agenda(&mut card)?;
    assert!(!loaded.from_image, "it is tied to the snapshot before");
    assert_eq!(loaded.snapshot.seq, 4);
    assert_eq!(text, canon(&agenda_of(&longer)));
    Ok(())
}

/// The image is a cache, the snapshot's text the master copy: with the snapshot's end line and
/// length as they were, a load that finds the image does not read the lines in between. A text
/// load of the same file reports it damaged. Recorded here so the choice is a test, not a surprise.
#[test]
fn damage_inside_the_snapshot_is_not_noticed_while_its_image_stands() -> io::Result<()> {
    let records = records();
    let mut card = compacted(&records, 3)?;
    let mut bytes = card.contents(BASE_PATH).expect("a snapshot");
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    card.put(BASE_PATH, &bytes);
    let (loaded, text) = loaded_agenda(&mut card)?;
    assert!(loaded.from_image);
    assert_eq!(text, canon(&agenda_of(&records)));
    remove_image(&mut card)?;
    let error = load(&mut card).expect_err("the text alone does not check");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    Ok(())
}

#[test]
fn an_interrupted_image_write_leaves_the_old_image_and_no_temp_file() -> io::Result<()> {
    let records = records();
    let mut card = compacted(&records, 3)?;
    let before = card.snapshot();
    let big = vec![7u8; 20_000];
    let mut pieces = 0;
    let error = write_image_until(&mut card, &big, &mut || {
        pieces += 1;
        pieces < 3
    })
    .expect_err("asked to stop");
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(card.snapshot(), before, "the card is as it was");
    assert!(card.contents(IMAGE_TEMP_PATH).is_none());
    Ok(())
}

#[test]
fn a_left_over_temp_image_is_removed_at_the_next_load() -> io::Result<()> {
    let mut card = compacted(&records(), 3)?;
    card.put(IMAGE_TEMP_PATH, b"half an image");
    let (loaded, _) = loaded_agenda(&mut card)?;
    assert!(loaded.from_image);
    assert_eq!(names(&mut card, DATA_DIR)?, ["BASE.IMG", "BASE.JSL"]);
    Ok(())
}

#[test]
fn a_power_cut_at_every_write_of_the_image_leaves_a_card_that_loads_the_same_agenda(
) -> io::Result<()> {
    let first = records();
    let all: Vec<Record> = first.iter().cloned().chain([commit(4, 4)]).collect();
    let expected = canon(&agenda_of(&all));
    // A compaction that has swapped the snapshot in; its image is the thing being written, over
    // the image of the compaction before.
    let mut before = compacted(&first, 3)?;
    compact(&mut before, &agenda_of(&all), 4)?;
    let image = image_of(&agenda_of(&all), 4);
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let _ = write_image_until(card, &image, &mut || true);
        },
        |mut card, cut, finished| {
            let (loaded, text) = loaded_agenda(&mut card).expect("loads");
            assert_eq!(text, expected, "cut {cut}");
            assert!(
                !finished || loaded.from_image,
                "cut {cut}: a finished write is used"
            );
            seen[usize::from(loaded.from_image)] = true;
            let left = names(&mut card, DATA_DIR).unwrap();
            assert!(
                left.iter().all(|n| n != "BASE.IMT"),
                "cut {cut}: a load clears the temp file: {left:?}"
            );
            if loaded.from_image {
                assert_eq!(card.contents(IMAGE_PATH), Some(image.clone()), "cut {cut}");
            }
        },
    );
    assert!(seen[0] && seen[1], "the sweep saw both outcomes: {seen:?}");
    Ok(())
}

#[test]
fn a_power_cut_during_the_compaction_before_the_image_reads_the_text() -> io::Result<()> {
    // The image of the compaction before stays on the card while the next one swaps its snapshot:
    // whatever step is cut, the card loads the agenda the text holds, from the text or the image.
    let first = records();
    let all: Vec<Record> = first.iter().cloned().chain([commit(4, 4)]).collect();
    let expected = canon(&agenda_of(&all));
    let before = {
        let mut card = compacted(&first, 3)?;
        append(&mut card, &all[3])?;
        card
    };
    let agenda = agenda_of(&all);
    sweep(
        &before,
        |card| {
            let _ = compact(card, &agenda, 4);
        },
        |mut card, cut, _| {
            let (_, text) = loaded_agenda(&mut card).expect("loads");
            assert_eq!(text, expected, "cut {cut}");
        },
    );
    Ok(())
}

#[test]
fn reboot_keeps_what_was_synced_of_the_image() -> io::Result<()> {
    let card = compacted(&records(), 3)?;
    let mut back = card.reboot(Persistence::Synced);
    assert!(
        load(&mut back)?.from_image,
        "the image was synced before the rename"
    );
    Ok(())
}
