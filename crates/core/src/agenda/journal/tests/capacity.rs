// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The snapshot of a full agenda.

use std::time::Instant;

use super::fixture::{canon, memo, task};
use crate::agenda::journal::{encode_record, read_snapshot, snapshot_lines, Op, Outcome, Record};
use crate::agenda::tests::capacity::filled;

#[test]
fn a_full_agenda_writes_reads_and_writes_again_the_same_bytes() {
    let (a, items, _) = filled();
    let started = Instant::now();
    let lines: Vec<String> = snapshot_lines(&a, 7).map(Result::unwrap).collect();
    let wrote = started.elapsed();
    let total: usize = lines.iter().map(String::len).sum();
    let longest = lines.iter().map(String::len).max().unwrap();
    // The header and the end line, the Inbox project, and one line per item.
    let rows = a.projects().len()
        + a.tags().len()
        + a.tasks().len()
        + a.events().len()
        + a.memos().len()
        + a.questions().len()
        + a.changes().len();
    assert_eq!(lines.len(), rows + 2);
    assert!(rows > items, "{rows} rows for {items} counted items");

    let text = lines.concat();
    let started = Instant::now();
    let read = read_snapshot(&text).unwrap();
    let parsed = started.elapsed();
    assert_eq!(read.seq, 7);
    assert_eq!(canon(&read.agenda, 7), text);
    eprintln!(
        "snapshot at P_CAPACITY: {rows} lines, {total} bytes, longest line {longest} B, \
         written in {wrote:?}, read in {parsed:?} (host, opt-level of the dev profile)"
    );
    assert!(longest < 2048, "the longest line of the fixture");
    assert!(total < 3 << 20);
}

#[test]
fn a_memos_commit_is_one_line_of_a_few_kilobytes() {
    let mut outcome = Outcome::default();
    for n in 1..=5 {
        let mut t = task(n, "A task of about the length a title has", 1);
        t.body.description =
            "and a description of a sentence or two, as a model writes it".to_owned();
        outcome.tasks.push(t);
    }
    let line = encode_record(&Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 1,
        op: Op::Commit {
            memo: memo(1),
            outcome,
        },
    })
    .unwrap();
    eprintln!("a commit of 5 tasks: {} bytes", line.len());
    assert!(line.len() < 4096);
}

/// Where the snapshot's load time goes, by stage, at `P_CAPACITY`.
/// Rerun: `cargo test -p nota-core --lib snapshot_load_stages -- --ignored --nocapture`
/// (add `--release` for the firmware's `opt-level = "s"` with LTO). Prints, never asserts a time.
// `#[test]` last: the rule `no-wall-clock-in-pure-crates` reads the attribute next to the function.
#[ignore = "benchmark: prints the stages of the snapshot load, run by hand"]
#[test]
fn snapshot_load_stages_at_p_capacity() {
    use crate::agenda::journal::{BodyRow, Crc32, Line, TaskRow};
    use crate::agenda::model::Agenda;
    use serde::de::IgnoredAny;

    /// `TaskRow` with the body's fields inline: the same line without serde's `flatten`.
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct FlatTask {
        id: u32,
        title: String,
        #[serde(default)]
        description: String,
        project_id: u32,
        #[serde(default)]
        labels: Vec<u32>,
        #[serde(default)]
        priority: u8,
        #[serde(default)]
        due_date: Option<String>,
        #[serde(default)]
        due_time: Option<String>,
        #[serde(default)]
        zone: Option<String>,
        #[serde(default)]
        date_phrase: String,
        #[serde(default)]
        date_origin: crate::agenda::journal::OriginRow,
        #[serde(default)]
        reminders: Vec<crate::agenda::journal::ReminderRow>,
        #[serde(default)]
        done: bool,
        #[serde(default)]
        done_at: Option<i64>,
        #[serde(default)]
        series: Option<crate::agenda::journal::SeriesRow>,
        source: crate::agenda::journal::SourceRow,
        created: i64,
        changed: i64,
        #[serde(default)]
        remote_id: String,
    }

    fn best<T>(mut f: impl FnMut() -> T) -> (std::time::Duration, T) {
        let mut best = None;
        let mut out = None;
        for _ in 0..5 {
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

    let (a, _, _) = filled();
    let text: String = snapshot_lines(&a, 7).map(Result::unwrap).collect();
    let lines: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    let items = &lines[1..lines.len() - 1];
    let tasks: Vec<&str> = items
        .iter()
        .copied()
        .filter(|l| l.starts_with("{\"t\":\"task\""))
        .collect();
    let task_bytes: usize = tasks.iter().map(|l| l.len()).sum();
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
    eprintln!(
        "load file: {} bytes, {} lines, {} task lines ({} bytes)",
        text.len(),
        lines.len(),
        tasks.len(),
        task_bytes
    );

    let (utf8, _) = best(|| std::str::from_utf8(text.as_bytes()).is_ok());
    let (crc, _) = best(|| Crc32::of(text.as_bytes()));
    let (split, _) = best(|| text.split('\n').count());
    let (lex, _) = best(|| {
        items
            .iter()
            .map(|l| serde_json::from_str::<IgnoredAny>(l).is_ok() as usize)
            .sum::<usize>()
    });
    let (as_line, _) = best(|| {
        items
            .iter()
            .map(|l| serde_json::from_str::<Line>(l).is_ok() as usize)
            .sum::<usize>()
    });
    let (task_as_line, _) = best(|| {
        tasks
            .iter()
            .map(|l| serde_json::from_str::<Line>(l).is_ok() as usize)
            .sum::<usize>()
    });
    let (task_as_row, _) = best(|| {
        tasks
            .iter()
            .map(|l| serde_json::from_str::<TaskRow>(l).is_ok() as usize)
            .sum::<usize>()
    });
    let (task_flat, _) = best(|| {
        tasks
            .iter()
            .map(|l| serde_json::from_str::<FlatTask>(l).is_ok() as usize)
            .sum::<usize>()
    });
    let (task_lex, _) = best(|| {
        tasks
            .iter()
            .map(|l| serde_json::from_str::<IgnoredAny>(l).is_ok() as usize)
            .sum::<usize>()
    });
    assert!(tasks
        .iter()
        .all(|l| serde_json::from_str::<TaskRow>(l).is_ok()));
    assert!(tasks
        .iter()
        .all(|l| serde_json::from_str::<FlatTask>(l).is_ok()));
    let (total, read) = best(|| read_snapshot(&text).unwrap());
    assert_eq!(read.seq, 7);

    // The build of the task lines alone: rows already parsed, into a fresh agenda.
    let rows: Vec<TaskRow> = tasks
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let (build_tasks, _) = best(|| {
        let mut ag = Agenda::new();
        for r in &rows {
            let t = r.build(&mut ag).unwrap();
            ag.restore_task(t).unwrap();
        }
        let n = ag.tasks().len();
        n
    });
    let (check_tasks, _) = best(|| {
        rows.iter()
            .map(|r| r.check().is_ok() as usize)
            .sum::<usize>()
    });
    let bodies: Vec<&BodyRow> = rows.iter().map(|r| &r.body).collect();
    let (check_bodies, _) = best(|| {
        bodies
            .iter()
            .map(|b| b.check().is_ok() as usize)
            .sum::<usize>()
    });

    let rest = total.as_secs_f64() - (crc + split + as_line).as_secs_f64();
    eprintln!(
        "load ms: utf8 {:.1} | crc {:.1} | split {:.1} | lex all {:.1} | parse all as Line {:.1} | \
         read_snapshot {:.1} (so build, the remainder, {:.1})",
        ms(utf8),
        ms(crc),
        ms(split),
        ms(lex),
        ms(as_line),
        ms(total),
        rest * 1e3
    );
    eprintln!(
        "load ms, task lines only: lex {:.1} | as Line {:.1} | as TaskRow {:.1} | flat (no flatten) {:.1} | \
         check {:.1} (body only {:.1}) | build+insert {:.1}",
        ms(task_lex),
        ms(task_as_line),
        ms(task_as_row),
        ms(task_flat),
        ms(check_tasks),
        ms(check_bodies),
        ms(build_tasks)
    );

    // Per kind: the tagged enum against the row type picked by the line's `{"t":"…"` prefix.
    macro_rules! kind {
        ($name:literal, $row:ty) => {{
            let tag = concat!("{\"t\":\"", $name, "\"");
            let of: Vec<&str> = items
                .iter()
                .copied()
                .filter(|l| l.starts_with(tag))
                .collect();
            let bytes: usize = of.iter().map(|l| l.len()).sum();
            assert!(of.iter().all(|l| serde_json::from_str::<$row>(l).is_ok()));
            let (line, _) = best(|| {
                of.iter()
                    .map(|l| serde_json::from_str::<Line>(l).is_ok() as usize)
                    .sum::<usize>()
            });
            let (row, _) = best(|| {
                of.iter()
                    .map(|l| serde_json::from_str::<$row>(l).is_ok() as usize)
                    .sum::<usize>()
            });
            eprintln!(
                "load kind {:9} {:5} lines {:8} B: as Line {:6.2} ms, as {} {:6.2} ms",
                $name,
                of.len(),
                bytes,
                ms(line),
                stringify!($row),
                ms(row)
            );
            (ms(line), ms(row))
        }};
    }
    let kinds = [
        kind!("project", crate::agenda::journal::ProjectRow),
        kind!("tag", crate::agenda::journal::TagRow),
        kind!("task", TaskRow),
        kind!("event", crate::agenda::journal::EventRow),
        kind!("memo", crate::agenda::journal::MemoRow),
    ];
    let (l, r) = kinds
        .iter()
        .fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
    eprintln!("load all kinds present: as Line {l:.1} ms, dispatched on the prefix {r:.1} ms");

    // The build of all kinds from parsed rows (read_snapshot's restore, without the parse).
    let parsed: Vec<Line> = items
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let (build_total, times) = best(|| {
        let mut ag = Agenda::new();
        let mut times = [std::time::Duration::ZERO; 5];
        for line in &parsed {
            let started = Instant::now();
            let slot = match line {
                Line::Project(p) => {
                    ag.restore_project(
                        crate::agenda::journal::import::project_id(p.id).unwrap(),
                        &p.title,
                        &p.description,
                        p.archived,
                        p.order,
                        crate::time::UnixSecs::new(p.changed),
                    )
                    .unwrap();
                    0
                }
                Line::Tag(t) => {
                    ag.restore_tag(
                        crate::agenda::journal::import::tag_id(t.id).unwrap(),
                        &t.title,
                        crate::time::UnixSecs::new(t.changed),
                    )
                    .unwrap();
                    1
                }
                Line::Task(t) => {
                    let task = t.build(&mut ag).unwrap();
                    ag.restore_task(task).unwrap();
                    2
                }
                Line::Event(e) => {
                    let event = e.build(&mut ag).unwrap();
                    ag.restore_event(event).unwrap();
                    3
                }
                Line::Memo(m) => {
                    let memo = m.build(&mut ag).unwrap();
                    ag.add_memo(memo).unwrap();
                    4
                }
                _ => continue,
            };
            times[slot] += started.elapsed();
        }
        times
    });
    let [p, t, k, e, m] = times.map(ms);
    eprintln!(
        "load build from parsed rows (last of 5 runs; best run of the sum {:.1} ms): \
         projects {p:.2}, tags {t:.2}, tasks {k:.2}, events {e:.2}, memos {m:.2} ms",
        ms(build_total)
    );
}
