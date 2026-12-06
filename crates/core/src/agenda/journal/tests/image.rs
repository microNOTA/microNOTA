// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The binary image of the folded agenda: what it loads is what
//! the text snapshot loads, and anything that is not that is refused whole.

use proptest::prelude::*;

use super::fixture::{canon, rich, rich_with_aliases};
use super::prop::{run, steps};
use crate::agenda::arena::Id;
use crate::agenda::journal::{apply, fold, read_snapshot, snapshot_tie, Crc32, Record, Snapshot};
use crate::agenda::model::image::{decode, encode, ImageError, Tie, IMAGE_SCHEMA};
use crate::agenda::model::{Agenda, ProjectId};
use crate::agenda::tests::capacity::filled;

pub(super) fn tie_of(text: &str) -> Tie {
    snapshot_tie(text.len() as u64, text.as_bytes()).expect("a snapshot has an end line")
}

fn at(records: &[Record], k: usize) -> Agenda {
    let mut a = Agenda::new();
    for r in &records[..k] {
        apply(&mut a, r).expect("the records applied live");
    }
    a
}

/// The same image with its checksum made right again, so a test reaches the checks behind it.
pub(super) fn refreshed(mut bytes: Vec<u8>) -> Vec<u8> {
    let end = bytes.len() - 4;
    let crc = Crc32::of(&bytes[..end]).to_le_bytes();
    bytes[end..].copy_from_slice(&crc);
    bytes
}

#[test]
fn the_image_of_the_rich_fixture_loads_as_the_text_does() {
    let (a, seq) = rich();
    let text = canon(&a, seq);
    let tie = tie_of(&text);
    let bytes = encode(&a, seq, tie);
    let (got, loaded) = decode(&bytes, tie).unwrap();
    assert_eq!(got, seq);
    assert_eq!(canon(&loaded, seq), text);
    assert_eq!(loaded.next_ids(), a.next_ids());
    let by_text = read_snapshot(&text).unwrap().agenda;
    assert_eq!(canon(&by_text, seq), canon(&loaded, seq));
    assert_eq!(
        loaded.footprint().used,
        by_text.footprint().used,
        "the same texts and lists, nothing else, in the same sizes"
    );
}

#[test]
fn an_image_reserves_each_block_once() {
    let (a, seq) = rich();
    let tie = tie_of(&canon(&a, seq));
    let (_, loaded) = decode(&encode(&a, seq, tie), tie).unwrap();
    let footprint = loaded.footprint();
    assert_eq!(
        footprint.reserved, footprint.used,
        "the header's sizes are exact, so nothing grew while loading"
    );
}

#[test]
fn an_empty_agenda_has_an_image_too() {
    let a = Agenda::new();
    let text = canon(&a, 0);
    let tie = tie_of(&text);
    let (seq, loaded) = decode(&encode(&a, 0, tie), tie).unwrap();
    assert_eq!(seq, 0);
    assert_eq!(canon(&loaded, 0), text);
}

#[test]
fn an_image_of_another_snapshot_is_refused() {
    let (a, seq) = rich();
    let tie = tie_of(&canon(&a, seq));
    let bytes = encode(&a, seq, tie);
    for other in [
        Tie {
            len: tie.len + 1,
            ..tie
        },
        Tie {
            lines: tie.lines + 1,
            ..tie
        },
        Tie {
            crc: tie.crc ^ 1,
            ..tie
        },
    ] {
        assert_eq!(decode(&bytes, other).unwrap_err(), ImageError::Tie);
    }
}

#[test]
fn a_flipped_byte_anywhere_is_refused() {
    let (a, seq) = rich();
    let tie = tie_of(&canon(&a, seq));
    let bytes = encode(&a, seq, tie);
    assert!(bytes.len() > 1000, "a fixture worth flipping");
    for at in 0..bytes.len() {
        for flip in [0x01, 0x80] {
            let mut damaged = bytes.clone();
            damaged[at] ^= flip;
            assert!(
                decode(&damaged, tie).is_err(),
                "a flip of {flip:#x} at {at} was accepted"
            );
        }
    }
}

#[test]
fn a_truncated_or_longer_image_is_refused() {
    let (a, seq) = rich();
    let tie = tie_of(&canon(&a, seq));
    let bytes = encode(&a, seq, tie);
    for len in 0..bytes.len() {
        assert!(decode(&bytes[..len], tie).is_err(), "cut at {len}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(decode(&longer, tie).is_err());
    let mut padded = bytes;
    let end = padded.len() - 4;
    padded.splice(end..end, [0u8; 3]);
    assert_eq!(
        decode(&refreshed(padded), tie).unwrap_err(),
        ImageError::Bad,
        "bytes after the last table are not an image"
    );
}

#[test]
fn another_schema_or_another_file_is_refused() {
    let (a, seq) = rich();
    let tie = tie_of(&canon(&a, seq));
    let bytes = encode(&a, seq, tie);
    let mut next = bytes.clone();
    next[4..8].copy_from_slice(&(IMAGE_SCHEMA + 1).to_le_bytes());
    assert_eq!(
        decode(&refreshed(next), tie).unwrap_err(),
        ImageError::Unsupported
    );
    let mut other = bytes;
    other[0] = b'X';
    assert_eq!(
        decode(&refreshed(other), tie).unwrap_err(),
        ImageError::Unsupported
    );
    assert_eq!(decode(b"", tie).unwrap_err(), ImageError::Unsupported);
}

/// The aliases are in the image, and the image of today's firmware
/// (schema 2, no aliases) is refused whole so the text is read instead.
#[test]
fn the_aliases_are_in_the_image_and_the_image_of_schema_2_is_ignored() {
    let (a, seq) = rich_with_aliases();
    let text = canon(&a, seq);
    let tie = tie_of(&text);
    let bytes = encode(&a, seq, tie);
    let (_, loaded) = decode(&bytes, tie).unwrap();
    assert_eq!(canon(&loaded, seq), text);
    let work = ProjectId::from_raw(2);
    assert_eq!(
        loaded.aliases(work).collect::<Vec<_>>(),
        ["Job", "Büro Arbeit"]
    );
    assert_eq!(loaded.project_by_name("buro-arbeit"), Some(work));
    assert_eq!(IMAGE_SCHEMA, 5, "links raised it from 4");
    for older_schema in [2u32, 4] {
        let mut older = bytes.clone();
        older[4..8].copy_from_slice(&older_schema.to_le_bytes());
        assert_eq!(
            decode(&refreshed(older), tie).unwrap_err(),
            ImageError::Unsupported,
            "an image of schema {older_schema} is ignored and rewritten"
        );
    }
}

#[test]
fn the_tie_of_a_snapshot_is_read_from_its_end_line() {
    let (a, seq) = rich();
    let text = canon(&a, seq);
    let tie = tie_of(&text);
    let end = text[..text.len() - 1].rfind('\n').unwrap() + 1;
    assert_eq!(tie.len as usize, text.len());
    assert_eq!(tie.crc, Crc32::of(&text.as_bytes()[..end]));
    assert_eq!(tie.lines as usize, text[..end].matches('\n').count());
    for tail in [40, 64, 128, 512] {
        let from = text.len().saturating_sub(tail);
        assert_eq!(
            snapshot_tie(text.len() as u64, &text.as_bytes()[from..]),
            Some(tie),
            "a tail of {tail} bytes"
        );
    }
    let cut = &text.as_bytes()[..text.len() - 1];
    assert_eq!(
        snapshot_tie(cut.len() as u64, cut),
        None,
        "no final newline"
    );
    let part = &text.as_bytes()[text.len() - 10..];
    assert_eq!(
        snapshot_tie(text.len() as u64, part),
        None,
        "half an end line"
    );
    assert_eq!(snapshot_tie(0, b""), None);
    assert_eq!(snapshot_tie(3, b"x\ny"), None);
}

#[test]
fn an_agenda_at_p_capacity_loads_from_its_image_as_from_its_text() {
    let (a, _, _) = filled();
    let text = canon(&a, 7);
    let tie = tie_of(&text);
    let bytes = encode(&a, 7, tie);
    let (seq, loaded) = decode(&bytes, tie).unwrap();
    assert_eq!(seq, 7);
    assert_eq!(canon(&loaded, 7), text);
    assert_eq!(loaded.next_ids(), a.next_ids());
    let by_text = read_snapshot(&text).unwrap().agenda;
    assert_eq!(loaded.footprint().used, by_text.footprint().used);
    eprintln!(
        "image at P_CAPACITY: {} bytes against {} of text ({:.0} %); in memory {} bytes",
        bytes.len(),
        text.len(),
        100.0 * bytes.len() as f64 / text.len() as f64,
        loaded.footprint().used
    );
    assert!(bytes.len() < text.len(), "the image is the smaller file");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(160))]

    #[test]
    fn the_image_of_any_agenda_folds_to_the_agenda_the_text_folds_to(
        steps in steps(),
        split in any::<u32>(),
    ) {
        let run = run(&steps);
        let n = run.records.len();
        let k = split as usize % (n + 1);
        let text = &run.texts[k];
        let tie = tie_of(text);
        let bytes = encode(&at(&run.records, k), k as u64, tie);
        let (seq, loaded) = decode(&bytes, tie).unwrap();
        prop_assert_eq!(seq, k as u64);
        prop_assert_eq!(&canon(&loaded, k as u64), text);

        let tail = || run.records.iter().cloned();
        let by_image = fold(Snapshot { seq, agenda: loaded }, tail());
        let by_text = fold(read_snapshot(text).unwrap(), tail());
        prop_assert_eq!(
            (by_image.stale, by_image.applied, by_image.rejected, by_image.seq),
            (by_text.stale, by_text.applied, by_text.rejected, by_text.seq)
        );
        prop_assert_eq!(&canon(&by_image.agenda, n as u64), &run.texts[n]);
        prop_assert_eq!(canon(&by_text.agenda, n as u64), canon(&by_image.agenda, n as u64));
    }

    #[test]
    fn the_image_of_a_live_agenda_with_leftovers_in_its_arena_is_the_same_agenda(
        steps in steps(),
    ) {
        let run = run(&steps);
        let n = run.records.len() as u64;
        let text = canon(&run.live, n);
        let tie = tie_of(&text);
        let (_, loaded) = decode(&encode(&run.live, n, tie), tie).unwrap();
        prop_assert_eq!(canon(&loaded, n), text);
        prop_assert_eq!(loaded.next_ids(), run.live.next_ids());
    }

    #[test]
    fn an_image_with_a_byte_changed_and_its_checksum_made_right_never_panics(
        at in any::<usize>(),
        byte in any::<u8>(),
    ) {
        let (a, seq) = rich();
        let tie = tie_of(&canon(&a, seq));
        let mut bytes = encode(&a, seq, tie);
        let body = 48..bytes.len() - 4;
        let at = body.start + at % body.len();
        bytes[at] = byte;
        let _ = decode(&refreshed(bytes), tie);
    }
}

/// The image's load against the text's at `P_CAPACITY`. Rerun:
/// `cargo test -p nota-core --lib image_load_against_text_load -- --ignored --nocapture
/// --test-threads=1` (add `--release` for the firmware's `opt-level = "s"` with LTO). Prints,
/// never asserts a time.
// `#[test]` last: the rule `no-wall-clock-in-pure-crates` reads the attribute next to the function.
#[ignore = "benchmark: prints the image's load and write times, run by hand"]
#[test]
fn image_load_against_text_load_at_p_capacity() {
    use std::time::{Duration, Instant};

    fn best<T>(mut f: impl FnMut() -> T) -> (Duration, T) {
        let mut best = None;
        let mut out = None;
        for _ in 0..7 {
            let started = Instant::now();
            let v = f();
            let took = started.elapsed();
            if best.is_none_or(|b| took < b) {
                best = Some(took);
            }
            out = Some(v);
        }
        (best.unwrap(), out.unwrap())
    }
    let ms = |d: Duration| d.as_secs_f64() * 1e3;

    let (a, _, _) = filled();
    let text: String = crate::agenda::journal::snapshot_lines(&a, 7)
        .map(Result::unwrap)
        .collect();
    let tie = tie_of(&text);
    let (write_text, _) = best(|| {
        crate::agenda::journal::snapshot_lines(&a, 7)
            .map(Result::unwrap)
            .collect::<String>()
    });
    let (write_image, bytes) = best(|| encode(&a, 7, tie));
    let (crc_image, _) = best(|| std::hint::black_box(Crc32::of(&bytes)));
    let (read_text, _) = best(|| read_snapshot(&text).unwrap());
    let (read_image, _) = best(|| decode(&bytes, tie).unwrap());
    let (refused, _) = best(|| {
        decode(
            &bytes,
            Tie {
                crc: tie.crc ^ 1,
                ..tie
            },
        )
        .is_err()
    });
    eprintln!(
        "image sizes at P_CAPACITY: text {} B, image {} B ({:.0} %)",
        text.len(),
        bytes.len(),
        100.0 * bytes.len() as f64 / text.len() as f64
    );
    eprintln!(
        "image ms: write text {:.1} | write image {:.1} | read text (read_snapshot) {:.1} | \
         read image (decode, checksum included) {:.1} (checksum alone {:.1}) | a tie that does not match {:.3}",
        ms(write_text),
        ms(write_image),
        ms(read_text),
        ms(read_image),
        ms(crc_image),
        ms(refused)
    );
}
