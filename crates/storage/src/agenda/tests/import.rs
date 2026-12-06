// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A power cut while an import is journalled: the
//! `import` record is one journal line, so at every write of its append the card loads as the old
//! agenda or as the merged one, never as part of it.

use nota_core::agenda::journal::{Record, Src};
use nota_core::agenda::model::Agenda;
use nota_core::data::import::{plan_merge, read, MergeEnv, Mode};

use super::{agenda_of, canon, card_agenda, card_with, commit, edit, rid, sweep};
use crate::agenda::{append, load};
use crate::memvfs::MemVfs;

/// The published sample of a data file: 3 tasks, 3 events, 2 projects, 3 tags.
const SAMPLE: &[u8] = include_bytes!("../../../../../docs/outlet/examples/data.sample.json");

fn holding(records: &[Record]) -> MemVfs {
    let mut card = card_with(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    for r in records {
        append(&mut card, r).expect("setup appends");
    }
    card
}

fn cut_at_every_write(old: &[Record], mode: Mode) {
    let held = agenda_of(old);
    let file = read(SAMPLE).expect("the sample reads");
    let env = MergeEnv {
        device: "nota-test",
        now: nota_core::UnixSecs::new(1_793_000_000),
        seq: old.len() as u64,
        on_card: &|id| id.number() == 7,
    };
    let plan = plan_merge(&held, &file, &env).expect("a plan");
    assert_eq!(plan.mode(), mode);
    assert!(plan.changes_agenda());
    let record = Record::new(
        old.len() as u64 + 1,
        1_793_000_100,
        Src::Page,
        plan.op().clone(),
    );
    let without = canon(&held);
    let with = {
        let mut a = agenda_of(old);
        nota_core::agenda::journal::apply(&mut a, &record).expect("the import applies");
        canon(&a)
    };
    assert_ne!(without, with);
    let mut seen = [false; 2];
    let before = holding(old);
    sweep(
        &before,
        |card| {
            let _ = append(card, &record);
        },
        |mut card, cut, finished| {
            let text = canon(&card_agenda(load(&mut card).expect("loads")));
            let merged = text == with;
            assert!(
                merged || text == without,
                "cut {cut}: neither the old nor the merged agenda"
            );
            assert!(
                !finished || merged,
                "cut {cut}: a finished append is on the card"
            );
            seen[usize::from(merged)] = true;

            let again = load(&mut card).expect("loads again");
            assert!(!again.torn_tail, "cut {cut}: a torn tail is reported once");
            assert_eq!(canon(&card_agenda(again)), text, "cut {cut}: idempotent");
            append(&mut card, &commit(100, 9)).expect("the journal goes on");
            let a: Agenda = card_agenda(load(&mut card).expect("loads"));
            assert!(a.memo(rid(9)).is_some(), "cut {cut}");
        },
    );
    assert!(seen[0] && seen[1], "the sweep saw both outcomes: {seen:?}");
}

#[test]
fn a_power_cut_during_a_merge_leaves_the_old_agenda_or_the_merged_one() {
    cut_at_every_write(&[commit(1, 1), edit(2, 1, "Renamed")], Mode::Merge);
}

#[test]
fn a_power_cut_during_a_restore_leaves_the_empty_agenda_or_the_restored_one() {
    cut_at_every_write(&[], Mode::Restore);
}
