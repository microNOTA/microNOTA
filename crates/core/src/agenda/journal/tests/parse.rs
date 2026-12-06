// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The snapshot's faster parse against the one it replaced: the
//! old reading of an item line stays here as the reference, a tagged enum with serde's `flatten`
//! in the task row, and the new `parse_line` must give the same row, or the same refusal, on
//! every line: the old fixture, the `P_CAPACITY` file, random rows, and random damage to them.

use proptest::prelude::*;

use super::fixture::{
    canon, done_change, event, memo, project, question, reminder_at, reminder_before, rich_records,
    tag, task,
};
use crate::agenda::journal::codec::parse_line;
use crate::agenda::journal::{
    apply, BodyRow, ChangeRow, EventRow, Line, MemoRow, OriginRow, ProjectRow, QuestionRow,
    ReminderRow, RuleRow, SeriesRow, SourceRow, TagRow, TaskRow,
};
use crate::agenda::model::Agenda;
use crate::agenda::tests::capacity::filled;

/// `TaskRow` as it was read before the faster parse: the body inline through `flatten`.
#[derive(serde::Deserialize)]
struct OldTask {
    id: u32,
    #[serde(flatten)]
    body: BodyRow,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    done_at: Option<i64>,
    #[serde(default)]
    series: Option<SeriesRow>,
    source: SourceRow,
    created: i64,
    changed: i64,
    #[serde(default)]
    remote_id: String,
}

impl From<OldTask> for TaskRow {
    fn from(t: OldTask) -> TaskRow {
        TaskRow {
            id: t.id,
            body: t.body,
            done: t.done,
            done_at: t.done_at,
            series: t.series,
            source: t.source,
            created: t.created,
            changed: t.changed,
            remote_id: t.remote_id,
            link: None,
        }
    }
}

/// `Line` as it was read before the faster parse: serde's tagged enum, buffering the line.
#[derive(serde::Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum OldLine {
    Project(ProjectRow),
    Tag(TagRow),
    Task(OldTask),
    Event(EventRow),
    Memo(MemoRow),
    Question(QuestionRow),
    Change(ChangeRow),
}

fn old(text: &str) -> Option<Line> {
    Some(match serde_json::from_str::<OldLine>(text).ok()? {
        OldLine::Project(r) => Line::Project(r),
        OldLine::Tag(r) => Line::Tag(r),
        OldLine::Task(r) => Line::Task(r.into()),
        OldLine::Event(r) => Line::Event(r),
        OldLine::Memo(r) => Line::Memo(r),
        OldLine::Question(r) => Line::Question(r),
        OldLine::Change(r) => Line::Change(r),
    })
}

fn new(text: &str) -> Option<Line> {
    parse_line(text).ok()
}

/// The item lines of a snapshot text: all but its header and end line.
fn items(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    lines[1..lines.len() - 1].to_vec()
}

#[test]
fn the_old_snapshot_reads_the_same_with_either_parse() {
    let text = include_str!("before_series_op/BASE.JSL");
    let lines = items(text);
    assert!(lines.len() > 3, "the fixture has item lines");
    for line in lines {
        let read = new(line).expect("an old line reads");
        assert!(old(line) == Some(read), "{}", &line[..line.len().min(30)]);
    }
}

#[test]
fn the_p_capacity_file_reads_the_same_with_either_parse() {
    let (a, _, _) = filled();
    let text = canon(&a, 7);
    let lines = items(&text);
    assert_eq!(lines.len(), 4301);
    let mut kinds = [0usize; 5];
    for line in lines {
        let read = new(line).expect("a line of the full file reads");
        assert!(old(line) == Some(read.clone()));
        let at = match read {
            Line::Project(_) => 0,
            Line::Tag(_) => 1,
            Line::Task(_) => 2,
            Line::Event(_) => 3,
            _ => 4,
        };
        kinds[at] += 1;
    }
    assert!(
        kinds.iter().all(|n| *n > 0),
        "every kind is there: {kinds:?}"
    );
}

#[test]
fn the_rich_fixture_reads_the_same_in_every_kind() {
    let mut a = Agenda::new();
    for r in &rich_records() {
        apply(&mut a, r).expect("the rich records apply");
    }
    let text = canon(&a, 1);
    let mut seen = 0;
    for line in items(&text) {
        assert!(old(line) == new(line) && new(line).is_some());
        seen += 1;
    }
    assert!(seen > 5);
}

#[test]
fn a_line_that_does_not_start_with_its_tag_takes_the_derived_reading() {
    // The tag later, an escaped tag, an unknown tag, a prefix of a name, a cut line.
    let t =
        r#"{"id":4,"t":"task","title":"x","project_id":1,"source":"page","created":1,"changed":2}"#;
    let escaped = r#"{"t":"ta\u0073k","id":4,"title":"x","project_id":1,"source":"page","created":1,"changed":2}"#;
    let plain =
        r#"{"t":"task","id":4,"title":"x","project_id":1,"source":"page","created":1,"changed":2}"#;
    assert!(new(t).is_some() && new(t) == old(t));
    assert!(new(escaped).is_some() && new(escaped) == old(escaped));
    assert_eq!(new(plain), new(t));
    assert_eq!(new(plain), new(escaped));
    for bad in [
        r#"{"t":"tasks","id":4}"#,
        r#"{"t":"","id":4}"#,
        r#"{"t":"task"#,
        r#"{"t":"task""#,
        r#"{"t":"task"}"#,
        r#"{"t":"event","id":4}"#,
        r#"{"id":4}"#,
        r#"{"t":4,"id":4}"#,
        "",
        "{",
    ] {
        assert!(new(bad).is_none() && old(bad).is_none(), "{bad}");
    }
}

#[test]
fn a_task_line_with_a_key_the_row_does_not_know_still_reads() {
    let line = r#"{"t":"task","id":4,"title":"x","project_id":1,"later":{"a":[1,2]},"source":"page","created":1,"changed":2}"#;
    assert!(new(line).is_some() && new(line) == old(line));
}

/// A random task row: every field the line can carry.
fn task_strategy() -> impl Strategy<Value = TaskRow> {
    let words = "[ -~é\u{1F600}\"\\\\\n\t{}\\[\\],:]{0,24}";
    (
        (
            1u32..5000,
            words,
            words,
            1u32..200,
            prop::collection::vec(1u32..300, 0..4),
            0u8..6,
        ),
        (
            prop::option::of("2026-[01][0-9]-[0-3][0-9]"),
            prop::option::of("[0-2][0-9]:[0-5][0-9]"),
            prop::option::of("[A-Za-z/_]{1,20}"),
            words,
            0u8..3,
            prop::collection::vec((0u32..600, 0u8..3), 0..3),
        ),
        (
            any::<bool>(),
            prop::option::of(any::<i64>()),
            prop::option::of((1u32..50, 1u16..9)),
            0u8..3,
            (any::<i64>(), any::<i64>()),
            words,
        ),
    )
        .prop_map(
            |(
                (id, title, description, project, labels, priority),
                (due_date, due_time, zone, phrase, origin, reminders),
                (done, done_at, series, source, (created, changed), remote),
            )| {
                let mut t = task(id, &title, project);
                t.body.description = description;
                t.body.labels = labels;
                t.body.priority = priority;
                t.body.due_date = due_date;
                t.body.due_time = due_time;
                t.body.zone = zone;
                t.body.date_phrase = phrase;
                t.body.date_origin =
                    [OriginRow::Unknown, OriginRow::Explicit, OriginRow::Relative][origin as usize];
                t.body.reminders = reminders
                    .into_iter()
                    .map(|(n, kind)| -> ReminderRow {
                        if kind == 0 {
                            reminder_before(n)
                        } else {
                            reminder_at("2026-11-02", "07:45")
                        }
                    })
                    .collect();
                t.done = done;
                t.done_at = done_at;
                t.series = series.map(|(id, n)| SeriesRow {
                    id,
                    rule: RuleRow::Days(n),
                });
                t.source = match source {
                    0 => SourceRow::Page,
                    1 => SourceRow::Memo(id),
                    _ => SourceRow::Deleted,
                };
                t.created = created;
                t.changed = changed;
                t.remote_id = remote;
                t
            },
        )
}

/// Any kind of item line, written as the card has it: tag first.
fn line_strategy() -> impl Strategy<Value = String> {
    let words = "[ -~é\u{1F600}\"\\\\\n]{0,24}";
    prop_oneof![
        4 => task_strategy().prop_map(|t| serde_json::to_string(&Line::Task(t)).unwrap()),
        1 => (1u32..500, words).prop_map(|(id, w)| {
            let mut e = event(id, &w);
            e.people = vec![w.clone(), "Ana".to_owned()];
            e.reminders = vec![reminder_before(id % 90), reminder_at("2026-11-02", "07:45")];
            serde_json::to_string(&Line::Event(e)).unwrap()
        }),
        1 => (1u32..500, words).prop_map(|(id, w)| {
            serde_json::to_string(&Line::Project(project(id, &w, id))).unwrap()
        }),
        1 => (1u32..500, words).prop_map(|(id, w)| {
            serde_json::to_string(&Line::Tag(tag(id, &w))).unwrap()
        }),
        1 => (1u32..500, words).prop_map(|(n, w)| {
            let mut m = memo(n);
            m.title = w;
            serde_json::to_string(&Line::Memo(m)).unwrap()
        }),
        1 => (1u32..500, words).prop_map(|(id, w)| {
            let mut q = question(id, 3);
            q.text = w;
            serde_json::to_string(&Line::Question(q)).unwrap()
        }),
        1 => (1u32..500, words).prop_map(|(id, w)| {
            let mut c = done_change(id, 3, id);
            c.title = w;
            serde_json::to_string(&Line::Change(c)).unwrap()
        }),
    ]
}

/// Damage to a line: one character dropped, replaced, or doubled, or the line cut short.
fn damage(line: &str, at: usize, how: u8, with: char) -> String {
    let chars: Vec<char> = line.chars().collect();
    let at = at % chars.len().max(1);
    let mut out = chars.clone();
    match how % 4 {
        0 => {
            out.remove(at);
        }
        1 => out[at] = with,
        2 => out.insert(at, with),
        _ => out.truncate(at),
    }
    out.into_iter().collect()
}

proptest! {
    // The default config: 256 cases, `PROPTEST_CASES` raises it (run with 3 000 after a change).
    #[test]
    fn a_random_line_reads_the_same_with_either_parse(line in line_strategy()) {
        let read = new(&line);
        prop_assert!(read.is_some(), "a written line reads");
        prop_assert!(old(&line) == read);
        // The keys in alphabetical order (the tag no longer first) take the derived reading.
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        let sorted = serde_json::to_string(&value).unwrap();
        let tag_first = sorted.starts_with(r#"{"t":"#);
        prop_assert!(!tag_first);
        prop_assert!(new(&sorted) == read);
    }

    #[test]
    fn a_damaged_line_reads_the_same_or_is_refused_by_both(
        line in line_strategy(),
        at in any::<usize>(),
        how in any::<u8>(),
        with in prop::sample::select(vec!['"', '{', '}', ',', ':', 't', 'x', '0', ' ', '\\', '[']),
    ) {
        let bad = damage(&line, at, how, with);
        prop_assert!(new(&bad) == old(&bad), "{bad:?}");
    }

    #[test]
    fn a_snapshot_of_random_tasks_round_trips_through_the_new_parse(
        tasks in prop::collection::vec(task_strategy(), 1..6),
    ) {
        for t in tasks {
            let text = serde_json::to_string(&Line::Task(t.clone())).unwrap();
            prop_assert!(new(&text) == Some(Line::Task(t.clone())));
            // And the bare row, as `task.set` carries it.
            let bare = serde_json::to_string(&t).unwrap();
            prop_assert!(serde_json::from_str::<TaskRow>(&bare).ok() == Some(t));
        }
    }
}

/// The parse of the `P_CAPACITY` snapshot, before and after, by stage. Rerun:
/// `cargo test -p nota-core --lib snapshot_parse_before_and_after -- --ignored --nocapture`
/// (add `--release` for the firmware's `opt-level = "s"` with LTO). Prints, never asserts a time.
// `#[test]` last: the rule `no-wall-clock-in-pure-crates` reads the attribute next to the function.
#[ignore = "benchmark: prints the parse stages, run by hand"]
#[test]
fn snapshot_parse_before_and_after_at_p_capacity() {
    use std::time::{Duration, Instant};

    use crate::agenda::journal::read_snapshot;

    fn best<T>(mut f: impl FnMut() -> T) -> Duration {
        let mut best = Duration::MAX;
        for _ in 0..7 {
            let started = Instant::now();
            std::hint::black_box(f());
            best = best.min(started.elapsed());
        }
        best
    }
    let ms = |d: Duration| d.as_secs_f64() * 1e3;

    let (a, _, _) = filled();
    let text = canon(&a, 7);
    let lines = items(&text);
    let all = |read: &dyn Fn(&str) -> bool| lines.iter().filter(|l| read(l)).count();

    // before: the tagged enum, task rows with `flatten`
    let before = best(|| all(&|l| serde_json::from_str::<OldLine>(l).is_ok()));
    // b1: the row type picked by the line's prefix, task rows still with `flatten`
    let b1 = best(|| {
        all(&|l| match l.strip_prefix(r#"{"t":""#) {
            Some(r) if r.starts_with("task\"") => serde_json::from_str::<OldTask>(l).is_ok(),
            _ => parse_line(l).is_ok(),
        })
    });
    // b1 and b2: what `read_snapshot` does now
    let b2 = best(|| all(&|l| parse_line(l).is_ok()));
    let whole = best(|| read_snapshot(&text).unwrap());
    let lex = best(|| all(&|l| serde_json::from_str::<serde::de::IgnoredAny>(l).is_ok()));
    eprintln!(
        "parse of {} lines ({} bytes), best of 7, ms: before {:.2} | b1 {:.2} ({:+.0} %) | \
         b1+b2 {:.2} ({:+.0} %) | lex only {:.2} | read_snapshot now {:.2}",
        lines.len(),
        text.len(),
        ms(before),
        ms(b1),
        (ms(b1) / ms(before) - 1.0) * 100.0,
        ms(b2),
        (ms(b2) / ms(before) - 1.0) * 100.0,
        ms(lex),
        ms(whole)
    );
}
