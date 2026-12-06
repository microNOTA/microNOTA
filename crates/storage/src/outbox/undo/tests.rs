// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `UNDO.JSL`: add, list, read and mark; the caps; a torn tail; every power cut
//! of an add and of a mark leaves a file that reads as a prefix of the lines.

use nota_core::agenda::journal::{BodyRow, OriginRow, SourceRow, TaskRow};
use nota_core::outlet::undo::{Item, Prior, Src, What};
use nota_core::UnixSecs;

use super::*;
use crate::memvfs::{MemVfs, Persistence};

fn row(id: u32, title: &str) -> TaskRow {
    TaskRow {
        id,
        body: BodyRow {
            title: title.to_owned(),
            description: String::new(),
            project_id: 1,
            labels: vec![],
            priority: 0,
            due_date: None,
            due_time: None,
            zone: None,
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: vec![],
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Page,
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

fn line(n: u32) -> Line {
    Line {
        n,
        at: UnixSecs::new(1_000 + i64::from(n)),
        cmd: format!("b-1/{n}"),
        src: Src::Command,
        lost: false,
        item: Item::Task(n),
        what: What::Changed,
        title: format!("Task {n}"),
        after: UnixSecs::new(2_000 + i64::from(n)),
        before: Some(Prior::Task(row(n, &format!("Old {n}")))),
        undone: false,
    }
}

fn numbers(card: &MemVfs) -> Vec<u32> {
    heads(&mut card.clone()).iter().map(|h| h.n).collect()
}

#[test]
fn lines_are_added_listed_read_and_marked() {
    let mut card = MemVfs::new();
    assert!(heads(&mut card).is_empty(), "no file, no heads");
    assert_eq!(read(&mut card, 1).unwrap(), None);
    for n in 1..=3 {
        add(&mut card, &line(n)).unwrap();
    }
    let listed = heads(&mut card);
    assert_eq!(listed.iter().map(|h| h.n).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(listed.iter().all(|h| !h.undone));
    assert_eq!(read(&mut card, 2).unwrap(), Some(line(2)));
    mark(&mut card, 2).unwrap();
    let marked = read(&mut card, 2).unwrap().unwrap();
    assert!(marked.undone);
    assert_eq!(marked.before, line(2).before, "the row stays");
    let listed = heads(&mut card);
    assert_eq!(
        listed.iter().map(|h| h.undone).collect::<Vec<_>>(),
        [false, true, false]
    );
    mark(&mut card, 2).unwrap();
    mark(&mut card, 77).unwrap();
    assert_eq!(
        numbers(&card),
        [1, 2, 3],
        "a second mark and a missing line change nothing"
    );
}

#[test]
fn the_file_keeps_the_newest_k_out_undo_lines() {
    let mut card = MemVfs::new();
    let total = u32::try_from(K_OUT_UNDO).unwrap() + 7;
    for n in 1..=total {
        add(&mut card, &line(n)).unwrap();
    }
    let kept = numbers(&card);
    assert_eq!(kept.len(), K_OUT_UNDO);
    assert_eq!((kept[0], kept[kept.len() - 1]), (8, total));
    assert_eq!(read(&mut card, 7).unwrap(), None, "the oldest are gone");
}

#[test]
fn the_file_never_passes_its_byte_cap() {
    let mut card = MemVfs::new();
    for n in 1..=40 {
        let mut big = line(n);
        big.title = "t".repeat(40);
        big.cmd = "c".repeat(20_000);
        add(&mut card, &big).unwrap();
    }
    let size = card.contents(UNDO_PATH).unwrap().len() as u64;
    assert!(size <= FILE_MAX, "{size}");
    assert_eq!(numbers(&card).last(), Some(&40));
}

#[test]
fn a_line_over_the_limit_is_refused_and_leaves_the_file() {
    let mut card = MemVfs::new();
    add(&mut card, &line(1)).unwrap();
    let mut big = line(2);
    big.cmd = "c".repeat(nota_core::outlet::undo::LINE_MAX);
    assert!(add(&mut card, &big).is_err());
    assert_eq!(numbers(&card), [1]);
}

#[test]
fn a_torn_tail_is_not_listed_and_the_next_add_overwrites_it() {
    let mut card = MemVfs::new();
    add(&mut card, &line(1)).unwrap();
    add(&mut card, &line(2)).unwrap();
    let mut bytes = card.contents(UNDO_PATH).unwrap();
    bytes.extend_from_slice(b"{\"n\":3,\"at\":1,\"cm");
    card.put(UNDO_PATH, &bytes);
    assert_eq!(numbers(&card), [1, 2]);
    add(&mut card, &line(3)).unwrap();
    assert_eq!(numbers(&card), [1, 2, 3]);
    assert_eq!(read(&mut card, 3).unwrap(), Some(line(3)));
}

#[test]
fn a_whole_temp_without_its_file_is_promoted_and_any_other_removed() {
    let mut card = MemVfs::new();
    add(&mut card, &line(1)).unwrap();
    let whole = card.contents(UNDO_PATH).unwrap();
    // a cut after the old file was removed
    let promoted = MemVfs::new();
    promoted.put(UNDO_TEMP_PATH, &whole);
    assert_eq!(numbers(&promoted), [1]);
    assert!(promoted.contents(UNDO_TEMP_PATH).is_none());
    // a cut while the temp was written
    let torn = MemVfs::new();
    torn.put(UNDO_TEMP_PATH, &whole[..whole.len() / 2]);
    assert!(numbers(&torn).is_empty());
    assert!(torn.contents(UNDO_TEMP_PATH).is_none());
    // the file is whole: a leftover temp is removed
    let both = MemVfs::new();
    both.put(UNDO_PATH, &whole);
    both.put(UNDO_TEMP_PATH, b"junk");
    assert_eq!(numbers(&both), [1]);
    assert!(both.contents(UNDO_TEMP_PATH).is_none());
}

/// Every power cut of `act`, torn and whole, kept as written or synced only: the file reads, and
/// holds the lines before it or the lines after it, never a mixture.
fn sweep(before: &[u32], after: &[u32], act: impl Fn(&mut MemVfs) -> io::Result<()>) {
    let mut cuts = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 50, "never finished");
            let mut card = MemVfs::new();
            for &n in before {
                add(&mut card, &line(n)).unwrap();
            }
            card.cut_power_after(cut, torn);
            let done = act(&mut card).is_ok() && !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let back = card.reboot(keep);
                let got = numbers(&back);
                assert!(
                    got == before || got == after,
                    "cut {cut} torn {torn} {keep:?}: {got:?}"
                );
                cuts += 1;
            }
            if done {
                break;
            }
        }
    }
    assert!(cuts > 4);
}

#[test]
fn a_power_cut_in_an_add_loses_the_new_line_and_nothing_else() {
    sweep(&[1, 2], &[1, 2, 3], |card| add(card, &line(3)));
    // the first line of a card
    sweep(&[], &[1], |card| add(card, &line(1)));
}

#[test]
fn a_power_cut_in_a_mark_leaves_the_line_marked_or_not() {
    let mut cuts = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 50, "never finished");
            let mut card = MemVfs::new();
            for n in 1..=3 {
                add(&mut card, &line(n)).unwrap();
            }
            card.cut_power_after(cut, torn);
            let done = mark(&mut card, 2).is_ok() && !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = card.reboot(keep);
                assert_eq!(numbers(&back), [1, 2, 3], "cut {cut} torn {torn} {keep:?}");
                assert!(read(&mut back, 2).unwrap().is_some(), "the row is whole");
                cuts += 1;
            }
            if done {
                break;
            }
        }
    }
    assert!(cuts > 4);
}

#[test]
fn connector_lines_keep_src_and_lost_through_add_read_and_mark() {
    let mut card = MemVfs::new();
    add(&mut card, &line(1)).unwrap();
    let mut applied = line(2);
    applied.src = Src::Connector;
    applied.cmd = String::new();
    let mut lost = line(3);
    lost.src = Src::Connector;
    lost.cmd = String::new();
    lost.lost = true;
    add(&mut card, &applied).unwrap();
    add(&mut card, &lost).unwrap();
    let listed = heads(&mut card);
    let flags: Vec<_> = listed.iter().map(|h| (h.src, h.lost)).collect();
    assert_eq!(
        flags,
        [
            (Src::Command, false),
            (Src::Connector, false),
            (Src::Connector, true)
        ]
    );
    assert_eq!(read(&mut card, 3).unwrap(), Some(lost.clone()));
    mark(&mut card, 3).unwrap();
    let marked = read(&mut card, 3).unwrap().unwrap();
    assert!(marked.undone && marked.lost && marked.src == Src::Connector);
    assert_eq!(read(&mut card, 2).unwrap(), Some(applied));
    assert_eq!(read(&mut card, 1).unwrap(), Some(line(1)));
}

#[test]
fn a_file_written_before_the_two_keys_reads_and_takes_the_new_lines() {
    use nota_core::agenda::journal::seal;
    let old = |n: u32| {
        seal(&format!(
            r#"{{"n":{n},"at":1793541731,"cmd":"b-7/{n}","item":{{"task":3}},"op":"created","title":"Call","after":1793541731,"before":null}}"#
        ))
    };
    let mut card = MemVfs::new();
    card.put(UNDO_PATH, format!("{}{}", old(1), old(2)).as_bytes());
    let listed = heads(&mut card);
    assert_eq!(listed.iter().map(|h| h.n).collect::<Vec<_>>(), [1, 2]);
    assert!(listed.iter().all(|h| h.src == Src::Command && !h.lost));
    let mut new = line(3);
    new.src = Src::Connector;
    new.cmd = String::new();
    add(&mut card, &new).unwrap();
    assert_eq!(numbers(&card), [1, 2, 3]);
    mark(&mut card, 1).unwrap();
    assert_eq!(numbers(&card), [1, 2, 3]);
    let first = read(&mut card, 1).unwrap().unwrap();
    assert!(first.undone && first.cmd == "b-7/1" && first.src == Src::Command);
}
