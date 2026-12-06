// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A power cut at every write of every operation: the memo committed
//! whole or not at all, the old snapshot valid, a committed memo without `.ORG` gets it, a stale
//! `.OGS` is removed.

use nota_core::agenda::journal::{result_json, Record};
use nota_core::agenda::model::{Agenda, TaskId};

use super::files::library;
use super::{
    agenda_of, canon, card_agenda, card_with, commit, edit, names, rid, series_set, sweep,
};
use crate::agenda::{
    append, compact, load, ogs_path, read_index, reconcile, remove_org_state, result_path,
    scan_org, write_index, write_org_state, write_result, OgsFile, OgsLine, OgsState, BASE_PATH,
    DATA_DIR, INDEX_PATH,
};
use crate::memvfs::MemVfs;

fn agenda_on(card: &mut MemVfs) -> Agenda {
    card_agenda(load(card).expect("a card after a power cut loads"))
}

/// Journals `records` on a card with the recordings of memos 1 to 9.
fn card_holding(records: &[Record]) -> MemVfs {
    let mut card = card_with(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    for r in records {
        append(&mut card, r).expect("setup appends");
    }
    card
}

fn seen_both(seen: &[bool; 2]) {
    assert!(seen[0] && seen[1], "the sweep saw both outcomes: {seen:?}");
}

#[test]
fn a_power_cut_during_append_leaves_the_memo_whole_or_nothing_of_it() {
    let old = [commit(1, 1), edit(2, 1, "Renamed")];
    let before = card_holding(&old);
    let without = canon(&agenda_of(&old));
    let with_record = [old[0].clone(), old[1].clone(), commit(3, 7)];
    let with = canon(&agenda_of(&with_record));
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let _ = append(card, &commit(3, 7));
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card).expect("loads");
            let torn = loaded.torn_tail;
            let a = card_agenda(loaded);
            let text = canon(&a);
            let committed = a.memo(rid(7)).is_some();
            assert_eq!(
                committed,
                a.task(TaskId::new(7).unwrap()).is_some(),
                "cut {cut}: the memo and its task come together"
            );
            assert_eq!(
                text,
                if committed {
                    with.as_str()
                } else {
                    without.as_str()
                },
                "cut {cut}"
            );
            assert!(
                !finished || committed,
                "cut {cut}: a finished append is on the card"
            );
            seen[usize::from(committed)] = true;

            let again = load(&mut card).expect("loads again");
            assert!(!again.torn_tail, "cut {cut}: reported once (first {torn})");
            assert_eq!(canon(&card_agenda(again)), text, "cut {cut}: idempotent");

            append(&mut card, &commit(if committed { 4 } else { 3 }, 8)).expect("goes on");
            let a = agenda_on(&mut card);
            assert!(a.memo(rid(8)).is_some() && a.memo(rid(7)).is_some() == committed);
            assert_eq!(
                load(&mut card).unwrap().records.len(),
                if committed { 4 } else { 3 }
            );
        },
    );
    seen_both(&seen);
}

#[test]
fn a_power_cut_during_a_compaction_never_changes_what_the_card_holds() {
    let first = [commit(1, 1), commit(2, 2)];
    let all = [
        commit(1, 1),
        commit(2, 2),
        edit(3, 2, "Renamed"),
        commit(4, 3),
    ];
    let expected = canon(&agenda_of(&all));
    let mut cases = Vec::new();
    // The first compaction ever: no snapshot yet, a journal.
    cases.push(card_holding(&all));
    // A compaction after one: a snapshot, a journal behind it.
    let mut second = card_holding(&first);
    compact(&mut second, &agenda_of(&first), 2).expect("setup compacts");
    for r in &all[2..] {
        append(&mut second, r).expect("setup appends");
    }
    cases.push(second);
    for before in cases {
        let agenda = agenda_of(&all);
        let mut seen = [false; 2];
        sweep(
            &before,
            |card| {
                let _ = compact(card, &agenda, 4);
            },
            |mut card, cut, finished| {
                let loaded = load(&mut card).expect("loads");
                assert!(!loaded.torn_tail, "cut {cut}");
                let swapped = loaded.snapshot.seq == 4;
                seen[usize::from(swapped)] = true;
                assert_eq!(canon(&card_agenda(loaded)), expected, "cut {cut}");
                assert!(!finished || swapped, "cut {cut}");
                let left = names(&mut card, DATA_DIR).unwrap();
                assert!(
                    left.iter().all(|n| n != "BASE.TMP" && n != "LOG.TMP"),
                    "cut {cut}: {left:?}"
                );
                if swapped {
                    assert_eq!(left, ["BASE.JSL"], "cut {cut}: the journal went with it");
                }

                let mut next = vec![commit(5, 9)];
                append(&mut card, &next[0]).expect("goes on");
                let mut all5 = all.to_vec();
                all5.append(&mut next);
                assert_eq!(
                    loaded_text(&mut card),
                    canon(&agenda_of(&all5)),
                    "cut {cut}"
                );
            },
        );
        seen_both(&seen);
    }
}

fn loaded_text(card: &mut MemVfs) -> String {
    canon(&agenda_on(card))
}

#[test]
fn a_power_cut_while_a_torn_tail_is_healed_loses_no_committed_record() {
    let mut before = card_holding(&[commit(1, 1), commit(2, 2)]);
    let mut text = before
        .contents(crate::agenda::JOURNAL_PATH)
        .expect("a journal");
    text.extend_from_slice(b"{\"seq\":3,\"at\":1003,\"op\":\"comm");
    before.put(crate::agenda::JOURNAL_PATH, &text);
    let expected = canon(&agenda_of(&[commit(1, 1), commit(2, 2)]));
    let _ = &mut before;
    sweep(
        &before,
        |card| {
            let _ = load(card);
        },
        |mut card, cut, _| {
            let loaded = load(&mut card).expect("loads");
            assert_eq!(loaded.records.len(), 2, "cut {cut}");
            assert_eq!(canon(&card_agenda(loaded)), expected, "cut {cut}");
            let again = load(&mut card).expect("loads again");
            assert!(!again.torn_tail, "cut {cut}");
            let left = names(&mut card, DATA_DIR).unwrap();
            assert_eq!(left, ["LOG.JSL"], "cut {cut}");
        },
    );
}

#[test]
fn a_power_cut_while_the_index_is_replaced_leaves_none_the_old_one_or_the_new_one() {
    let mut before = card_with(&[]);
    write_index(&mut before, "{\"day\":\"2026-10-26\",\"n\":1}\n").expect("setup writes");
    let (old, new) = (
        "{\"day\":\"2026-10-26\",\"n\":1}\n".to_owned(),
        "{\"day\":\"2026-10-27\",\"n\":22222}\n".to_owned(),
    );
    let mut seen = Vec::new();
    sweep(
        &before,
        |card| {
            let _ = write_index(card, "{\"day\":\"2026-10-27\",\"n\":22222}\n");
        },
        |mut card, cut, finished| {
            let found = read_index(&mut card).expect("reads");
            assert!(
                found.is_none() || found.as_deref() == Some(&old) || found.as_deref() == Some(&new),
                "cut {cut}: {found:?}"
            );
            assert!(!finished || found.as_deref() == Some(&new));
            if !seen.contains(&found) {
                seen.push(found);
            }
            write_index(&mut card, &new).expect("a leftover does not stop the next write");
            assert_eq!(
                read_index(&mut card).unwrap().as_deref(),
                Some(new.as_str())
            );
            assert_eq!(
                names(&mut card, DATA_DIR).unwrap(),
                ["INDEX.JSN"],
                "cut {cut}"
            );
        },
    );
    assert_eq!(seen.len(), 3, "none, old and new were all seen: {seen:?}");
    let _ = INDEX_PATH;
}

#[test]
fn a_power_cut_while_a_result_is_written_leaves_none_or_the_whole_copy_and_reconcile_fixes_it() {
    let records = [commit(1, 1), commit(2, 7)];
    let before = card_holding(&records);
    let agenda = agenda_of(&records);
    let whole = result_json(&agenda, rid(7)).expect("memo 7 is in the agenda");
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let _ = write_result(card, &agenda, rid(7));
        },
        |mut card, cut, finished| {
            match card.contents(&result_path(rid(7))) {
                Some(found) => {
                    assert_eq!(found, whole.as_bytes(), "cut {cut}: never half a copy");
                    seen[1] = true;
                }
                None => {
                    assert!(!finished);
                    seen[0] = true;
                }
            }
            let done = reconcile(&mut library(&card).unwrap(), &agenda).expect("reconciles");
            assert!(done.results_written <= 2);
            assert_eq!(
                card.contents(&result_path(rid(7))).as_deref(),
                Some(whole.as_bytes()),
                "cut {cut}"
            );
            let left = names(&mut card, nota_core::card_root!()).unwrap();
            assert!(
                left.iter().all(|n| !n.ends_with(".OTM")),
                "cut {cut}: {left:?}"
            );
        },
    );
    seen_both(&seen);
}

#[test]
fn a_power_cut_while_a_state_file_is_replaced_leaves_none_the_old_or_the_new_one() {
    let queued = OgsLine::new(OgsState::Queued, None, "m");
    let failed = OgsLine::new(
        OgsState::Failed(nota_core::organise::answer::OrgReason::Refused),
        None,
        "m",
    );
    for (first, second) in [(None, &queued), (Some(&queued), &failed)] {
        let mut before = card_with(&[7]);
        if let Some(first) = first {
            write_org_state(&mut before, rid(7), first).expect("setup writes");
        }
        let mut seen = Vec::new();
        sweep(
            &before,
            |card| {
                let _ = write_org_state(card, rid(7), second);
            },
            |card, cut, finished| {
                let entries = scan_org(&mut library(&card).unwrap()).expect("scans");
                let found = entries.first().map(|e| e.file.clone());
                let allowed = [
                    None,
                    first.map(|l| OgsFile::Present(l.clone())),
                    Some(OgsFile::Present(second.clone())),
                ];
                assert!(allowed.contains(&found), "cut {cut}: {found:?}");
                if first.is_some() && !finished {
                    assert!(found.is_some() || cut > 0, "cut {cut}");
                }
                assert!(!finished || found == Some(OgsFile::Present(second.clone())));
                let again = scan_org(&mut library(&card).unwrap()).expect("scans again");
                assert_eq!(again, entries, "cut {cut}: idempotent");
                let mut card = card;
                let left = names(&mut card, nota_core::card_path!("ORG")).unwrap_or_default();
                assert!(
                    left.iter().all(|n| n.ends_with(".OGS")),
                    "cut {cut}: {left:?}"
                );
                if !seen.contains(&found) {
                    seen.push(found);
                }
            },
        );
        assert!(seen.len() >= 2, "{seen:?}");
    }
}

/// The whole of a memo's commit as the app does it: the record, the open copy, the state
/// file removed.
fn commit_memo(card: &mut MemVfs, agenda: &Agenda, record: &Record) {
    if append(card, record).is_ok() && write_result(card, agenda, rid(7)).is_ok() {
        let _ = remove_org_state(card, rid(7));
    }
}

#[test]
fn a_power_cut_during_a_memos_commit_leaves_it_queued_or_organised_and_reconcile_settles_it() {
    let old = [commit(1, 1)];
    let mut before = card_holding(&old);
    let queued = OgsLine::new(OgsState::Queued, None, "m");
    write_org_state(&mut before, rid(7), &queued).expect("setup writes");
    let record = commit(2, 7);
    let mut both = old.to_vec();
    both.push(record.clone());
    let after = agenda_of(&both);
    let (without, with) = (canon(&agenda_of(&old)), canon(&after));
    let whole = result_json(&after, rid(7)).expect("memo 7 is in the agenda");
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| commit_memo(card, &after, &record),
        |mut card, cut, finished| {
            let agenda = agenda_on(&mut card);
            let committed = agenda.memo(rid(7)).is_some();
            seen[usize::from(committed)] = true;
            assert_eq!(
                canon(&agenda),
                if committed {
                    with.as_str()
                } else {
                    without.as_str()
                },
                "cut {cut}"
            );
            assert!(!finished || committed, "cut {cut}");

            reconcile(&mut library(&card).unwrap(), &agenda).expect("reconciles");
            let state = card.contents(&ogs_path(rid(7)));
            let copy = card.contents(&result_path(rid(7)));
            if committed {
                assert_eq!(copy.as_deref(), Some(whole.as_bytes()), "cut {cut}");
                assert!(state.is_none(), "cut {cut}: a stale state file is removed");
            } else {
                assert!(copy.is_none(), "cut {cut}");
                assert_eq!(
                    state.as_deref(),
                    Some(format!("{}\n", queued.print()).as_bytes()),
                    "cut {cut}: still queued"
                );
            }
            let again = reconcile(&mut library(&card).unwrap(), &agenda).unwrap();
            assert_eq!(again, crate::agenda::Reconciled::default(), "cut {cut}");
        },
    );
    seen_both(&seen);
}

#[test]
fn the_sweeps_cover_every_write_of_a_compaction_and_an_append() {
    let old = [commit(1, 1), commit(2, 2)];
    let before = card_holding(&old);
    let a = agenda_of(&old);
    let for_compact = sweep(&before, |c| drop(compact(c, &a, 2)), |_, _, _| {});
    let for_append = sweep(&before, |c| drop(append(c, &commit(3, 3))), |_, _, _| {});
    assert!(
        for_compact >= 5,
        "{for_compact} state changes: create, write, sync, rename, remove"
    );
    assert!(for_append >= 2, "{for_append}: write and sync");
    let _ = BASE_PATH;
}

/// A series record is all of its instances and ends or none of them, whatever the cut:
/// a new series, then a change that renames, adds and ends instances.
#[test]
fn a_power_cut_during_a_series_record_leaves_the_series_as_it_was_or_as_it_is_made() {
    let old = [commit(1, 1), series_set(2, 1, 10, 5, &[])];
    let changed = series_set(3, 1, 11, 3, &[14]);
    let new = [commit(1, 1), series_set(2, 1, 10, 5, &[]), changed.clone()];
    let mut seen = [false; 2];
    for (record, before, after) in [
        (
            series_set(2, 1, 10, 5, &[]),
            vec![commit(1, 1)],
            old.to_vec(),
        ),
        (changed, old.to_vec(), new.to_vec()),
    ] {
        let card = card_holding(&before);
        let (without, with) = (canon(&agenda_of(&before)), canon(&agenda_of(&after)));
        sweep(
            &card,
            |card| {
                let _ = append(card, &record);
            },
            |mut card, cut, finished| {
                let loaded = load(&mut card).expect("loads");
                let a = card_agenda(loaded);
                let text = canon(&a);
                let made = text == with;
                assert!(
                    made || text == without,
                    "cut {cut}: neither the old nor the new series"
                );
                assert!(
                    !finished || made,
                    "cut {cut}: a finished append is on the card"
                );
                let members = a.tasks().filter(|t| t.series.is_some()).count();
                assert!(
                    members == 0 || members == 5 || members == 4,
                    "cut {cut}: {members}"
                );
                seen[usize::from(made)] = true;
                append(&mut card, &commit(if made { 4 } else { 3 }, 8)).expect("goes on");
            },
        );
    }
    seen_both(&seen);
}

#[test]
fn a_power_cut_during_a_compaction_keeps_every_instance_of_a_series() {
    let all = [
        commit(1, 1),
        series_set(2, 1, 10, 5, &[]),
        series_set(3, 1, 11, 3, &[14]),
    ];
    let expected = canon(&agenda_of(&all));
    let before = card_holding(&all);
    let agenda = agenda_of(&all);
    let mut seen = [false; 2];
    sweep(
        &before,
        |card| {
            let _ = compact(card, &agenda, 3);
        },
        |mut card, cut, finished| {
            let loaded = load(&mut card).expect("loads");
            seen[usize::from(loaded.snapshot.seq == 3)] = true;
            let a = card_agenda(loaded);
            assert_eq!(canon(&a), expected, "cut {cut}");
            assert!(!finished || a.next_ids().series == 2);
            assert_eq!(
                a.tasks().filter(|t| t.series.is_some()).count(),
                4,
                "cut {cut}"
            );
        },
    );
    seen_both(&seen);
}
