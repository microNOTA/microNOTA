// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the master copy's files: the journal, the snapshot swap, the derived and
//! open files, the organise state, and a power cut at every write of each.

mod compact;
mod files;
mod image;
mod import;
mod journal;
mod ogs;
mod power;

use std::io;

use nota_core::agenda::journal::{
    apply, fold, snapshot_lines, BodyRow, MemoRow, Op, OriginRow, Outcome, Record, RuleRow,
    SeriesRow, SourceRow, TaskRow,
};
use nota_core::agenda::model::Agenda;

use crate::memvfs::{MemVfs, Persistence};
use crate::test_support::id;
use crate::vfs::Vfs;

use super::{load, Loaded};

pub fn task(task: u32, memo: u32) -> TaskRow {
    TaskRow {
        id: task,
        body: BodyRow {
            title: format!("Task {task}"),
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
        source: SourceRow::Memo(memo),
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

pub fn memo(n: u32, tasks: Vec<u32>) -> MemoRow {
    MemoRow {
        memo: n,
        title: format!("Memo {n}"),
        summary: vec!["First point".to_owned()],
        labels: vec![],
        people: vec![],
        projects: vec![],
        tasks,
        events: vec![],
        changes: vec![],
        notes: vec![],
        model: "test-model".to_owned(),
        schema: 2,
        at: 200,
        usage: None,
    }
}

/// Memo `n`'s whole result as one record: the memo's row and its task `n`.
pub fn commit(seq: u64, n: u32) -> Record {
    Record {
        src: None,
        cmd: None,
        seq,
        at: 1_000 + seq as i64,
        op: Op::Commit {
            memo: memo(n, vec![n]),
            outcome: Outcome {
                tasks: vec![task(n, n)],
                ..Outcome::default()
            },
        },
    }
}

/// An edit of task `n` (created by a page edit, not by a memo).
pub fn edit(seq: u64, n: u32, title: &str) -> Record {
    let mut row = task(n, n);
    row.body.title = title.to_owned();
    row.source = SourceRow::Page;
    Record {
        src: None,
        cmd: None,
        seq,
        at: 1_000 + seq as i64,
        op: Op::TaskSet { task: row },
    }
}

/// A page series (id `series`) of weekly instances with the task ids `first` to `first + n - 1`;
/// `delete` ends the listed instances in the same record.
pub fn series_set(seq: u64, series: u32, first: u32, n: u32, delete: &[u32]) -> Record {
    let tasks = (first..first + n)
        .map(|id| {
            let mut row = task(id, 0);
            row.source = SourceRow::Page;
            row.body.title = format!("Series {series} no. {id}");
            row.body.due_date = Some(format!("2026-11-{:02}", 1 + id % 28));
            row.body.zone = Some("UTC".to_owned());
            row.series = Some(SeriesRow {
                id: series,
                rule: RuleRow::Days(7),
            });
            row
        })
        .collect();
    Record {
        src: None,
        cmd: None,
        seq,
        at: 1_000 + seq as i64,
        op: Op::SeriesSet {
            tasks,
            delete: delete.to_vec(),
        },
    }
}

pub fn agenda_of(records: &[Record]) -> Agenda {
    let mut a = Agenda::new();
    for r in records {
        apply(&mut a, r).expect("the record applies");
    }
    a
}

/// The snapshot text of an agenda: two agendas that hold the same things have the same text.
pub fn canon(a: &Agenda) -> String {
    snapshot_lines(a, 0)
        .collect::<Result<Vec<_>, _>>()
        .expect("a snapshot is written")
        .concat()
}

/// The agenda the card holds: the snapshot plus the journal.
pub fn card_agenda(loaded: Loaded) -> Agenda {
    fold(loaded.snapshot, loaded.records).agenda
}

pub fn loaded_canon(card: &mut MemVfs) -> io::Result<String> {
    Ok(canon(&card_agenda(load(card)?)))
}

/// A card with the recordings folder and `WAV`s of the given memos.
pub fn card_with(ids: &[u32]) -> MemVfs {
    let mut card = MemVfs::new();
    card.create_dir(nota_core::card_root!())
        .expect("a new card takes a folder");
    for &n in ids {
        card.put(
            &format!("{}/R{n:07}.WAV", nota_core::card_root!()),
            &[0; 100],
        );
    }
    card
}

pub fn names(card: &mut MemVfs, dir: &str) -> io::Result<Vec<String>> {
    let mut names = card.list_names(dir)?;
    names.sort();
    Ok(names)
}

pub fn rid(n: u32) -> nota_core::RecordingId {
    id(n)
}

/// Cuts the power after every number of state changes, with and without torn writes, reboots with
/// what was synced and with everything written, and hands the card that comes back to `check`
/// with the number of the cut and whether `run` had finished by then. Returns how many cuts it
/// took to finish.
pub fn sweep(
    before: &MemVfs,
    run: impl Fn(&mut MemVfs),
    mut check: impl FnMut(MemVfs, usize, bool),
) -> usize {
    let mut most = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 2_000, "the run never finished");
            let mut card = before.reboot(Persistence::Written);
            card.cut_power_after(cut, torn);
            run(&mut card);
            let finished = !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                check(card.reboot(keep), cut, finished);
            }
            if finished {
                most = most.max(cut);
                break;
            }
        }
    }
    most
}
