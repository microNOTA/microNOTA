// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The import's parse and check: the file the export writes reads back, every
//! refusal, a file of 8 MiB, a cut body, nesting and the stack the parser needs.

use std::io::Read;
use std::time::Instant;

use serde_json::{json, Value};

use super::LOWEST;
use super::*;
use crate::agenda::model::Agenda;
use crate::agenda::tests::capacity::filled;
use crate::data::export::{front, tail, ExportSettings, Head, MemoPart, OutletChoices};
use crate::nav::Shortcut;
use crate::outlet::settings::OutletForm;
use crate::outlet::wire::tests::fixture::agenda;
use crate::outlet::wire::{MemoFacts, MemoRecord, MemoStates, OrganiseState, TranscribeState};
use crate::params::{P_VOCAB_MAX, P_VOCAB_WORD_MAX};
use crate::settings::{Reminders, SettingsChange, UiSettings, ZoneName};
use crate::time::UnixSecs;
use crate::usage::{Months, Prices};
use crate::vocab::Vocabulary;
use crate::volume::VolumeLevel;

const T: UnixSecs = UnixSecs::new(1_793_541_731);

fn settings() -> ExportSettings {
    ExportSettings {
        zone: ZoneName::parse("Europe/Berlin").ok(),
        volume: VolumeLevel::DEFAULT,
        ui: UiSettings::DEFAULT,
        transcribe: true,
        organise: false,
        outlet: OutletChoices::of(&OutletForm::DEFAULT),
        prices: Prices::REFERENCE,
        vocab: Vocabulary::from_stored("Anneliese\nMüller"),
        connections: [None, None],
    }
}

fn memo(id: u32) -> MemoRecord {
    MemoRecord::bare(
        id,
        MemoFacts {
            started: Some(T),
            length_s: Some(95),
            states: MemoStates {
                transcribe: TranscribeState::Done,
                organise: OrganiseState::NotOrganised,
            },
        },
    )
}

/// The file the export writes for `a`, with `texts` as the transcripts of memos 1, 2, …
fn file_of(a: &Agenda, texts: &[String]) -> Vec<u8> {
    let head = Head {
        device: "nota-1a2b",
        exported: Some(T),
    };
    let mut all = front(&head, &settings(), a).unwrap();
    for (n, text) in texts.iter().enumerate() {
        let id = u32::try_from(n + 1).unwrap();
        let mut part = MemoPart::new(memo(id), Some(text.clone()), n == 0).unwrap();
        let mut buf = vec![0; 8192];
        loop {
            match part.fill(&mut buf) {
                0 => break,
                n => all.extend_from_slice(&buf[..n]),
            }
        }
    }
    all.extend(tail(&Months::new()).unwrap());
    all
}

fn fixture_file() -> Vec<u8> {
    file_of(
        &agenda(),
        &[
            "call the plumber".to_owned(),
            "a \"quoted\" word".to_owned(),
        ],
    )
}

fn value() -> Value {
    serde_json::from_slice(&fixture_file()).unwrap()
}

fn read_bytes(bytes: &[u8]) -> Result<Checked, ImportError> {
    read(bytes)
}

/// The fixture file edited by `f`, read back.
fn edited(f: impl FnOnce(&mut Value)) -> Result<Checked, ImportError> {
    let mut v = value();
    f(&mut v);
    read_bytes(&serde_json::to_vec(&v).unwrap())
}

fn refused(f: impl FnOnce(&mut Value)) -> ImportError {
    edited(f).expect_err("the file is refused")
}

fn at_task(id: u32, fault: Fault) -> ImportError {
    ImportError::Item {
        at: At::Task(id),
        fault,
    }
}

// --- What passes -----------------------------------------------------------------------------

#[test]
fn the_file_the_export_writes_reads_back() {
    let a = agenda();
    let checked = read_bytes(&fixture_file()).expect("it reads");
    assert_eq!(
        checked.counts(),
        Counts {
            tasks: a.tasks().len(),
            events: a.events().len(),
            projects: 2,
            tags: 3,
            questions: a.questions().len(),
        }
    );
    assert_eq!(checked.device, "nota-1a2b");
    assert_eq!(checked.exported, Some(T));
    let first = checked.tasks.get(0).expect("a task");
    assert_eq!(first.record.id, 1);
    assert_eq!(first.project, Some(0));
    assert_eq!(first.tags, vec![0, 1]);
    assert_eq!(
        checked.tasks.get(1).expect("it is there").project,
        None,
        "the Inbox is no project of the file"
    );
    assert_eq!(checked.projects.get(0).expect("it is there").name, "Work");
}

#[test]
fn the_published_sample_reads_though_its_keys_are_sorted() {
    let sample = include_bytes!("../../../../../docs/outlet/examples/data.sample.json");
    let first = sample.iter().position(|b| *b == b'"').unwrap();
    assert!(
        sample[first..].starts_with(b"\"agenda\""),
        "the sample's keys are sorted: the agenda comes before the format"
    );
    let checked = read_bytes(sample).expect("the sample reads");
    assert_eq!(checked.tasks.len(), 3);
    assert_eq!(checked.events.len(), 3);
}

#[test]
fn memos_and_usage_are_skipped_whatever_they_hold() {
    let big = "x".repeat(3 * 1024 * 1024);
    let bytes = file_of(&agenda(), &[big.clone(), big]);
    assert!(bytes.len() > 6 * 1024 * 1024);
    assert!(read_bytes(&bytes).is_ok());
    let kept = edited(|v| {
        v["memos"] = json!([{"deep": [[[[1]]]]}]);
        v["usage"] = json!("anything");
        v["added_in_a_later_minor"] = json!({"a": [1, 2]});
    });
    assert!(kept.is_ok(), "{kept:?}");
}

#[test]
fn a_titles_space_and_an_empty_reference_are_tidied() {
    let checked = edited(|v| {
        v["agenda"]["tasks"][1]["title"] = json!("  Water  ");
        v["agenda"]["tasks"][1]["ref"] = json!("");
        v["agenda"]["projects"][0]["name"] = json!(" Work ");
    })
    .unwrap();
    assert_eq!(
        checked.tasks.get(1).expect("it is there").record.title,
        "Water"
    );
    assert_eq!(
        checked.tasks.get(1).expect("it is there").record.reference,
        None
    );
    assert_eq!(checked.projects.get(0).expect("it is there").name, "Work");
    assert_eq!(
        checked.tasks.get(0).expect("it is there").project,
        Some(0),
        "the task still finds it"
    );
}

#[test]
fn a_project_and_a_tag_are_found_by_the_name_key() {
    let checked = edited(|v| {
        v["agenda"]["tasks"][0]["project"] = json!("WORK");
        v["agenda"]["tasks"][0]["tags"] = json!(["URGENT", "urgent", "home"]);
        v["agenda"]["tasks"][1]["project"] = json!("inbox");
    })
    .unwrap();
    assert_eq!(checked.tasks.get(0).expect("it is there").project, Some(0));
    assert_eq!(
        checked.tasks.get(0).expect("it is there").tags,
        vec![0, 1],
        "a tag twice is once"
    );
    assert_eq!(checked.tasks.get(1).expect("it is there").project, None);
}

// --- The size of it --------------------------------------------------------------------------

#[test]
fn a_file_of_8_mib_reads_in_pieces() {
    let (a, ..) = filled();
    let text = "a transcript line, escaped \"like this\"\n".repeat(900);
    let mut texts = Vec::new();
    let mut bytes = file_of(&a, &texts);
    while bytes.len() < 8 * 1024 * 1024 - 64 * 1024 {
        texts.push(text.clone());
        bytes = file_of(&a, &texts);
    }
    assert!(bytes.len() <= 8 * 1024 * 1024, "{}", bytes.len());
    let started = Instant::now();
    let checked = read_bytes(&bytes).expect("it reads");
    eprintln!(
        "{} B ({} tasks, {} events, {} memos) read and checked in {:?} (host, test profile)",
        bytes.len(),
        checked.tasks.len(),
        checked.events.len(),
        texts.len(),
        started.elapsed()
    );
    assert_eq!(checked.tasks.len(), a.tasks().len());
    assert_eq!(checked.events.len(), a.events().len());
    assert_eq!(checked.projects.len(), a.projects().len() - 1);
}

/// A reader that gives its bytes a few at a time, as a connection does.
struct Trickle<'a>(&'a [u8], usize);

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len()).min(self.1);
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn the_pieces_a_connection_gives_change_nothing() {
    let bytes = fixture_file();
    let whole = read_bytes(&bytes).unwrap();
    for piece in [1, 2, 7, 100, 1500] {
        let checked = read(Trickle(&bytes, piece)).expect("it reads");
        assert!(checked == whole, "pieces of {piece}");
    }
}

#[test]
fn a_cut_body_is_cut_at_every_place() {
    let bytes = fixture_file();
    for at in (0..bytes.len()).step_by(37) {
        let error = read_bytes(&bytes[..at]).expect_err("a part of a file is no file");
        assert!(
            matches!(error, ImportError::Cut | ImportError::Unreadable),
            "{at}: {error:?}"
        );
    }
    let half = read_bytes(&bytes[..bytes.len() / 2]);
    assert_eq!(half.unwrap_err(), ImportError::Cut);
}

/// A reader that gives 100 spaces and then fails with `kind`.
struct Fails(usize, std::io::ErrorKind);

impl Read for Fails {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0 == 0 {
            return Err(self.1.into());
        }
        let n = buf.len().min(self.0);
        buf[..n].fill(b' ');
        self.0 -= n;
        Ok(n)
    }
}

#[test]
fn a_connection_that_resets_is_a_cut_body() {
    let reset = std::io::ErrorKind::ConnectionReset;
    assert_eq!(read(Fails(100, reset)).unwrap_err(), ImportError::Cut);
}

#[test]
fn a_wait_that_ran_out_is_a_stopped_upload() {
    for kind in [std::io::ErrorKind::TimedOut, std::io::ErrorKind::WouldBlock] {
        let error = read(Fails(100, kind)).unwrap_err();
        assert_eq!(error, ImportError::Stalled, "{kind:?}");
        assert_eq!(error.to_string(), "The upload stopped.");
    }
    assert_eq!(
        ImportError::Cut.to_string(),
        "The file ends too early. Was the upload cut?"
    );
}

#[test]
fn trailing_words_are_refused() {
    let mut bytes = fixture_file();
    bytes.extend_from_slice(b" {}");
    assert_eq!(read_bytes(&bytes).unwrap_err(), ImportError::Unreadable);
}

// --- Nesting and the stack ---------------------------------------------------------------------

fn nested(depth: usize) -> Vec<u8> {
    let mut v = value();
    let mut inner = json!(1);
    for _ in 0..depth {
        inner = json!([inner]);
    }
    v["memos"] = inner;
    serde_json::to_vec(&v).unwrap()
}

#[test]
fn nesting_beyond_the_limit_is_refused_before_it_deepens_the_parser() {
    assert!(read_bytes(&nested(10)).is_ok());
    let at_limit = usize::try_from(DEPTH_MAX).unwrap() - 1;
    assert!(read_bytes(&nested(at_limit)).is_ok());
    assert_eq!(
        read_bytes(&nested(at_limit + 1)).unwrap_err(),
        ImportError::Unreadable
    );
    assert_eq!(
        read_bytes(&nested(120)).unwrap_err(),
        ImportError::Unreadable
    );
    // brackets inside strings do not count
    let quoted = edited(|v| v["memos"] = json!(["[[[[[[[[[[[[[[[[[[[[[[[[[[[[\"[[[[[[["])).unwrap();
    assert_eq!(quoted.tasks.len(), 3);
}

/// The deepest stack the parser has used, in bytes: it is read one byte at a time, so the reader
/// is asked from every point of the parse and the lowest address it sees is the deepest one.
fn stack_used(bytes: Vec<u8>) -> usize {
    std::thread::Builder::new()
        .stack_size(4 * 1024 * 1024)
        .spawn(move || {
            LOWEST.with(|lowest| lowest.set(usize::MAX));
            let base = 0u8;
            let ok = parse(Trickle(&bytes, 1)).is_ok();
            assert!(ok, "the file reads");
            std::ptr::addr_of!(base) as usize - LOWEST.with(std::cell::Cell::get)
        })
        .unwrap()
        .join()
        .unwrap()
}

/// `value` with `padding` bytes of numbers inside the array at the end of `path`.
fn padded(path: &[&str], padding: usize) -> Vec<u8> {
    let mut v = value();
    let mut at = &mut v;
    for key in path {
        at = match key.parse::<usize>() {
            Ok(n) => &mut at[n],
            Err(_) => &mut at[*key],
        };
    }
    *at = Value::Array(vec![json!("abcdefg"); padding / 10]);
    serde_json::to_vec(&v).unwrap()
}

#[test]
fn the_stack_the_parser_needs_is_recorded() {
    let nest = |depth: usize, padding: usize| {
        let mut v = value();
        let mut inner = Value::Array(vec![json!("abcdefg"); padding / 10]);
        for _ in 0..depth {
            inner = json!([inner]);
        }
        v["memos"] = inner;
        serde_json::to_vec(&v).unwrap()
    };
    let limit = usize::try_from(DEPTH_MAX).unwrap() - 2;
    let skipped = stack_used(nest(limit, 20_000));
    let shallow = stack_used(nest(1, 20_000));
    let whole = stack_used(fixture_file());
    let task = stack_used(padded(&["agenda", "tasks", "0", "tags"], 20_000));
    let event = stack_used(padded(&["agenda", "events", "0", "people"], 20_000));
    eprintln!(
        "parser stack on the host (x86-64, test profile), at the deepest refill: \
         the export's file {whole} B, memos nested to the limit {skipped} B, memos at depth 2 {shallow} B, a task's list \
         {task} B, an event's list {event} B"
    );
    // The worker's stack is `STACK_SIZE` (20 KiB) and the server's own frames took 2 144 B
    // when measured on the board: the parser may use 14 KiB of it on the host's figure.
    for used in [whole, skipped, shallow, task, event] {
        assert!(used < 14 * 1024, "{used} B");
    }
}

// --- What is refused ---------------------------------------------------------------------------

#[test]
fn what_is_not_a_data_file_is_said_so() {
    assert_eq!(read_bytes(b"").unwrap_err(), ImportError::Cut);
    assert_eq!(
        read_bytes(b"not json").unwrap_err(),
        ImportError::Unreadable
    );
    assert_eq!(read_bytes(b"[1,2]").unwrap_err(), ImportError::Unreadable);
    assert_eq!(read_bytes(b"{}").unwrap_err(), ImportError::NotData);
    assert_eq!(
        refused(|v| v["kind"] = json!("nota-events")),
        ImportError::NotData
    );
    assert_eq!(refused(|v| v["format"] = json!(0)), ImportError::NotData);
    assert_eq!(
        refused(|v| {
            v.as_object_mut().unwrap().remove("kind");
        }),
        ImportError::NotData
    );
    assert_eq!(
        refused(|v| {
            v.as_object_mut().unwrap().remove("agenda");
        }),
        ImportError::Missing("agenda")
    );
    assert_eq!(
        refused(|v| v["agenda"]
            .as_object_mut()
            .unwrap()
            .remove("tasks")
            .map(drop)
            .unwrap()),
        ImportError::Missing("agenda")
    );
}

#[test]
fn a_newer_format_is_refused_with_a_message_whatever_its_shapes() {
    let newer =
        br#"{"format":2,"kind":"nota-data","agenda":{"tasks":"another shape"},"settings":7}"#;
    let error = read_bytes(newer).unwrap_err();
    assert_eq!(error, ImportError::Newer(2));
    let said = error.to_string();
    assert!(said.contains("newer") && said.contains("format 2") && said.contains("format 1"));
    // the version may come after other keys that read fine
    assert_eq!(refused(|v| v["format"] = json!(3)), ImportError::Newer(3));
    assert_eq!(
        read_bytes(br#"{"agenda":{"tasks":[],"events":[],"projects":[],"tags":[]},"format":9}"#)
            .unwrap_err(),
        ImportError::Newer(9)
    );
}

#[test]
fn more_than_the_device_holds_is_refused() {
    let many = |key: &str, template: Value, n: usize| {
        let items: Vec<Value> = (1..=n)
            .map(|i| {
                let mut one = template.clone();
                one["id"] = json!(i);
                one
            })
            .collect();
        refused(move |v| v["agenda"][key] = Value::Array(items))
    };
    let task = value()["agenda"]["tasks"][1].clone();
    let event = value()["agenda"]["events"][1].clone();
    let question = value()["agenda"]["questions"][0].clone();
    let over = |what, max| ImportError::TooMany { what, max };
    assert_eq!(many("tasks", task.clone(), 2001), over("tasks", 2000));
    assert_eq!(many("events", event.clone(), 1001), over("events", 1000));
    assert_eq!(many("questions", question, 21), over("questions", 20));
    let names = |key: &str, n: usize| {
        let items: Vec<Value> = (0..n).map(|i| json!({"name": format!("n{i}")})).collect();
        refused(move |v| v["agenda"][key] = Value::Array(items))
    };
    assert_eq!(names("projects", 101), over("projects", 100));
    assert_eq!(names("tags", 201), over("tags", 200));
    // at the limit it passes
    let ok = edited(|v| {
        v["agenda"]["tasks"] = Value::Array(
            (1..=2000)
                .map(|i| {
                    let mut t = task.clone();
                    t["id"] = json!(i);
                    t
                })
                .collect(),
        );
    });
    assert_eq!(ok.unwrap().tasks.len(), 2000);
}

#[test]
fn a_task_that_breaks_a_rule_is_named() {
    let task = |f: &dyn Fn(&mut Value)| refused(|v| f(&mut v["agenda"]["tasks"][1]));
    let long = "y".repeat(2001);
    assert_eq!(task(&|t| t["id"] = json!(0)), at_task(0, Fault::Id));
    assert_eq!(
        task(&|t| t["id"] = json!(1)),
        at_task(1, Fault::DuplicateId)
    );
    assert_eq!(
        task(&|t| t["title"] = json!("  ")),
        at_task(2, Fault::TitleEmpty)
    );
    assert_eq!(
        task(&|t| t["title"] = json!(long)),
        at_task(2, Fault::TextLong { max: 2000 })
    );
    assert_eq!(
        task(&|t| t["description"] = json!(long)),
        at_task(2, Fault::TextLong { max: 2000 })
    );
    assert_eq!(
        task(&|t| t["priority"] = json!(6)),
        at_task(2, Fault::Priority)
    );
    let due = |date: &str, time: Option<&str>| json!({"date": date, "time": time, "zone": "Europe/Berlin"});
    assert_eq!(
        task(&|t| t["due"] = due("2026-02-30", None)),
        at_task(2, Fault::Date)
    );
    assert_eq!(
        task(&|t| t["due"] = due("2026-10-23", Some("25:00"))),
        at_task(2, Fault::Time)
    );
    assert!(edited(|v| v["agenda"]["tasks"][1]["due"] = due("2028-02-29", Some("23:59"))).is_ok());
    assert_eq!(
        task(&|t| t["created"] = json!("yesterday")),
        at_task(2, Fault::Instant)
    );
    assert_eq!(
        task(&|t| t["done_at"] = json!("2026-10-14")),
        at_task(2, Fault::Instant)
    );
    assert_eq!(
        task(&|t| t["project"] = json!("Nowhere")),
        at_task(2, Fault::UnknownProject)
    );
    assert_eq!(
        task(&|t| t["tags"] = json!(["nope"])),
        at_task(2, Fault::UnknownTag)
    );
    assert_eq!(
        task(&|t| t["source"] = json!({"kind": "memo", "memo": 0})),
        at_task(2, Fault::Link)
    );
    assert_eq!(
        task(&|t| t["source"] = json!({"kind": "memo", "memo": 10_000_000})),
        at_task(2, Fault::Link)
    );
}

#[test]
fn the_external_reference_has_its_limit() {
    let reference = |n: usize| edited(|v| v["agenda"]["tasks"][1]["ref"] = json!("r".repeat(n)));
    assert!(reference(128).is_ok());
    assert_eq!(
        reference(129).unwrap_err(),
        at_task(2, Fault::Reference { max: 128 })
    );
    // bytes, not characters
    assert!(edited(|v| v["agenda"]["events"][0]["ref"] = json!("ü".repeat(64))).is_ok());
    assert_eq!(
        edited(|v| v["agenda"]["events"][0]["ref"] = json!("ü".repeat(65))).unwrap_err(),
        ImportError::Item {
            at: At::Event(1),
            fault: Fault::Reference { max: 128 }
        }
    );
}

#[test]
fn a_reminder_is_one_kind_and_a_snooze_has_its_moment() {
    let task = |f: &dyn Fn(&mut Value)| refused(|v| f(&mut v["agenda"]["tasks"][1]));
    let at = json!({"date": "2026-10-23", "time": "08:00", "zone": "Europe/Berlin"});
    let both = json!([{"at": at, "before": 5, "state": "pending"}]);
    let neither = json!([{"state": "pending"}]);
    let no_clock =
        json!([{"at": {"date": "2026-10-23", "time": null, "zone": "UTC"}, "state": "pending"}]);
    let snoozed = json!([{"before": 5, "state": "snoozed"}]);
    let moment = json!([{"before": 5, "state": "pending", "until": "2026-10-14T18:01:40Z"}]);
    let six: Vec<Value> = (0..6)
        .map(|_| json!({"before": 5, "state": "pending"}))
        .collect();
    for reminders in [both, neither, no_clock, snoozed, moment, Value::Array(six)] {
        assert_eq!(
            task(&|t| t["reminders"] = reminders.clone()),
            at_task(2, Fault::Reminder),
            "{reminders}"
        );
    }
    let five: Vec<Value> = (0..5)
        .map(|_| json!({"before": 5, "state": "pending"}))
        .collect();
    assert!(edited(|v| v["agenda"]["tasks"][1]["reminders"] = Value::Array(five)).is_ok());
}

#[test]
fn a_series_is_one_rule_with_few_enough_tasks() {
    let rule = |n: u64| json!({"id": 3, "rule": {"kind": "days", "n": n}});
    let with = |f: &dyn Fn(&mut Value)| refused(|v| f(&mut v["agenda"]["tasks"]));
    assert_eq!(
        with(&|t| t[1]["series"] = rule(2)),
        at_task(2, Fault::SeriesMismatch)
    );
    assert_eq!(
        with(&|t| t[0]["series"]["rule"] = json!({"kind": "days", "n": 0})),
        at_task(1, Fault::SeriesRule)
    );
    assert_eq!(
        with(&|t| t[0]["series"]["rule"] = json!({"kind": "month_day", "day": 32})),
        at_task(1, Fault::SeriesRule)
    );
    assert_eq!(
        with(&|t| t[0]["series"]["id"] = json!(0)),
        at_task(1, Fault::Id)
    );
    let copies = |n: usize| {
        edited(|v| {
            let first = v["agenda"]["tasks"][0].clone();
            v["agenda"]["tasks"] = Value::Array(
                (1..=n)
                    .map(|i| {
                        let mut t = first.clone();
                        t["id"] = json!(i);
                        t
                    })
                    .collect(),
            );
        })
    };
    assert_eq!(copies(100).unwrap().tasks.len(), 100);
    assert_eq!(
        copies(101).unwrap_err(),
        at_task(101, Fault::SeriesLong { max: 100 })
    );
    // the same id with another rule is another series only if the id differs
    assert!(edited(
        |v| v["agenda"]["tasks"][1]["series"] = json!({"id": 4, "rule": {"kind": "days", "n": 2}})
    )
    .is_ok());
}

#[test]
fn an_event_that_breaks_a_rule_is_named() {
    let event = |f: &dyn Fn(&mut Value)| refused(|v| f(&mut v["agenda"]["events"][0]));
    let at = |fault| ImportError::Item {
        at: At::Event(1),
        fault,
    };
    assert_eq!(event(&|e| e["title"] = json!("")), at(Fault::TitleEmpty));
    assert_eq!(
        event(&|e| e["place"] = json!("p".repeat(2001))),
        at(Fault::TextLong { max: 2000 })
    );
    assert_eq!(
        event(&|e| e["people"] = json!(["q".repeat(41)])),
        at(Fault::TextLong { max: 40 })
    );
    assert_eq!(
        event(&|e| e["start"]["date"] = json!("2026-13-01")),
        at(Fault::Date)
    );
    assert_eq!(
        event(&|e| e["end"] = json!({"until": {"date": "2026-10-27", "time": "09:30"}})),
        at(Fault::End),
        "an end at the start"
    );
    assert_eq!(
        event(&|e| e["end"] = json!({"until": {"date": "2026-10-26", "time": null}})),
        at(Fault::End)
    );
    assert_eq!(event(&|e| e["end"] = json!({"minutes": 0})), at(Fault::End));
    assert_eq!(
        refused(|v| v["agenda"]["events"][1]["end"] = json!({"minutes": 30})),
        ImportError::Item {
            at: At::Event(2),
            fault: Fault::End
        },
        "an end needs a start"
    );
    assert_eq!(
        event(&|e| e["id"] = json!(2)),
        ImportError::Item {
            at: At::Event(2),
            fault: Fault::DuplicateId
        }
    );
    assert!(edited(|v| v["agenda"]["events"][0]["end"] = json!({"minutes": 45})).is_ok());
}

#[test]
fn projects_and_tags_are_unique_by_name_and_never_the_inbox() {
    let item = |at, fault| ImportError::Item { at, fault };
    assert_eq!(
        refused(|v| v["agenda"]["projects"][1]["name"] = json!(" work ")),
        item(At::Project(2), Fault::DuplicateName)
    );
    assert_eq!(
        refused(|v| v["agenda"]["projects"][1]["name"] = json!("INBOX")),
        item(At::Project(2), Fault::Inbox)
    );
    assert_eq!(
        refused(|v| v["agenda"]["projects"][0]["name"] = json!("")),
        item(At::Project(1), Fault::TitleEmpty)
    );
    assert_eq!(
        refused(|v| v["agenda"]["projects"][0]["name"] = json!("n".repeat(41))),
        item(At::Project(1), Fault::TextLong { max: 40 })
    );
    assert_eq!(
        refused(|v| v["agenda"]["projects"][0]["description"] = json!("d".repeat(2001))),
        item(At::Project(1), Fault::TextLong { max: 2000 })
    );
    assert_eq!(
        refused(|v| v["agenda"]["tags"][1]["name"] = json!("Urgent")),
        item(At::Tag(2), Fault::DuplicateName)
    );
    assert_eq!(
        refused(|v| {
            v["agenda"]["tags"][0]["name"] = json!("ur-gent");
            v["agenda"]["tags"][1]["name"] = json!("ur gent");
        }),
        item(At::Tag(2), Fault::DuplicateName),
        "the name key folds a hyphen"
    );
}

/// The file's projects keep their other names and their parent (by name).
#[test]
fn a_project_keeps_its_other_names_and_its_parent() {
    let checked = read_bytes(&fixture_file()).expect("it reads");
    let work = checked.projects.get(0).expect("Work");
    assert_eq!(
        (work.aliases, work.parent),
        (vec!["Office".to_owned()], None)
    );
    let home = checked.projects.get(1).expect("Home & Garden");
    assert_eq!(
        (home.aliases.len(), home.parent.as_deref()),
        (0, Some("Work"))
    );
    let tidy = edited(|v| {
        v["agenda"]["projects"][0]["aliases"] = json!([" The  office ", "HQ"]);
        v["agenda"]["projects"][1]["parent"] = json!("  work ");
    })
    .expect("names are trimmed and found by their key");
    assert_eq!(tidy.projects.get(0).unwrap().aliases, ["The  office", "HQ"]);
    assert_eq!(
        tidy.projects.get(1).unwrap().parent.as_deref(),
        Some("work")
    );
}

/// Rule 5: the data file and the outlet's examples of today, without the new keys, read as before.
#[test]
fn a_file_of_today_without_the_new_keys_reads_as_no_other_names_and_no_parents() {
    let mut v: Value = serde_json::from_str(include_str!(
        "../../../../../docs/outlet/examples/data.sample.json"
    ))
    .unwrap();
    for p in v["agenda"]["projects"].as_array_mut().unwrap() {
        let p = p.as_object_mut().unwrap();
        assert!(p.remove("aliases").is_some() || p.remove("parent").is_some());
    }
    let mut stripped = 0;
    for t in v["agenda"]["tasks"].as_array_mut().unwrap() {
        stripped += usize::from(
            t.as_object_mut()
                .unwrap()
                .remove("project_parent")
                .is_some(),
        );
    }
    assert_eq!(stripped, 1, "the sample has a task in a sub-project");
    let checked = read_bytes(&serde_json::to_vec(&v).unwrap()).expect("today's file reads");
    for p in checked.projects.iter() {
        let p = p.unwrap();
        assert!(p.aliases.is_empty() && p.parent.is_none());
    }
    assert_eq!(checked.projects.len(), 2);
}

#[test]
fn other_names_that_break_a_rule_are_named() {
    let item = |n, fault| ImportError::Item {
        at: At::Project(n),
        fault,
    };
    let aliases = |list: Value| refused(|v| v["agenda"]["projects"][0]["aliases"] = list);
    assert_eq!(
        aliases(json!(["a", "b", "c", "d", "e", "f"])),
        item(1, Fault::Aliases),
        "at most five"
    );
    assert!(
        edited(|v| v["agenda"]["projects"][0]["aliases"] = json!(["a", "b", "c", "d", "e"]))
            .is_ok()
    );
    assert_eq!(
        aliases(json!(["Office", " office "])),
        item(1, Fault::Aliases)
    );
    assert_eq!(
        aliases(json!(["of-fice", "of fice"])),
        item(1, Fault::Aliases)
    );
    assert_eq!(
        aliases(json!(["work"])),
        item(1, Fault::Aliases),
        "its own name"
    );
    assert_eq!(
        aliases(json!(["HOME & garden"])),
        item(1, Fault::Aliases),
        "another project's name"
    );
    assert_eq!(aliases(json!(["Inbox"])), item(1, Fault::Aliases));
    assert_eq!(aliases(json!([""])), item(1, Fault::TitleEmpty));
    assert_eq!(
        aliases(json!(["n".repeat(41)])),
        item(1, Fault::TextLong { max: 40 })
    );
    assert_eq!(
        refused(|v| v["agenda"]["projects"][1]["aliases"] = json!(["Office"])),
        item(2, Fault::Aliases),
        "another project's other name"
    );
}

#[test]
fn a_parent_must_be_a_top_level_project_of_the_file() {
    let item = |n| ImportError::Item {
        at: At::Project(n),
        fault: Fault::Parent,
    };
    let parent =
        |n: usize, name: &str| refused(|v| v["agenda"]["projects"][n]["parent"] = json!(name));
    assert_eq!(parent(1, "Nowhere"), item(2), "not in the file");
    assert_eq!(parent(1, "Inbox"), item(2));
    assert_eq!(parent(1, "home & GARDEN"), item(2), "the project itself");
    assert_eq!(parent(1, " "), item(2), "no name");
    assert_eq!(
        parent(0, "Home & Garden"),
        item(1),
        "Work has a sub-project of its own and cannot go under it"
    );
    assert_eq!(
        refused(|v| {
            v["agenda"]["projects"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name": "Deep", "parent": "Home & Garden"}));
        }),
        item(3),
        "one level"
    );
}

#[test]
fn a_question_must_point_at_things_in_the_file() {
    let question = |f: &dyn Fn(&mut Value)| refused(|v| f(&mut v["agenda"]["questions"][0]));
    let at = |fault| ImportError::Item {
        at: At::Question(1),
        fault,
    };
    assert_eq!(
        question(&|q| q["candidates"] = json!([{"kind": "task", "id": 99}])),
        at(Fault::Link)
    );
    assert_eq!(question(&|q| q["memo"] = json!(0)), at(Fault::Link));
    assert_eq!(
        question(&|q| q["asked"] = json!("soon")),
        at(Fault::Instant)
    );
    assert_eq!(
        question(&|q| q["moment"] = json!("later")),
        at(Fault::Instant)
    );
    assert_eq!(
        question(&|q| q["text"] = json!("q".repeat(2001))),
        at(Fault::TextLong { max: 2000 })
    );
    assert_eq!(
        refused(|v| {
            let q = v["agenda"]["questions"][0].clone();
            v["agenda"]["questions"] = json!([q.clone(), q]);
        }),
        at(Fault::DuplicateId)
    );
}

#[test]
fn the_first_fault_decides_and_a_message_names_no_word_of_the_file() {
    let error = refused(|v| {
        v["agenda"]["tasks"][1]["title"] = json!("");
        v["agenda"]["tasks"][0]["title"] = json!("Secret-word");
        v["agenda"]["tasks"][0]["priority"] = json!(9);
    });
    assert_eq!(error, at_task(1, Fault::Priority));
    for error in [
        error,
        ImportError::Newer(2),
        ImportError::Setting("volume"),
        ImportError::TooMany {
            what: "tasks",
            max: 2000,
        },
    ] {
        let said = format!("{error} {error:?}");
        assert!(!said.contains("Secret-word"), "{said}");
    }
    let checked = read_bytes(&fixture_file()).unwrap();
    assert_eq!(format!("{checked:?}"), "Checked");
    assert_eq!(
        format!("{:?}", parse(&fixture_file()[..]).unwrap()),
        "DataFile"
    );
}

// --- The settings ------------------------------------------------------------------------------

#[test]
fn the_settings_of_the_export_are_the_changes_of_the_import() {
    let checked = read_bytes(&fixture_file()).unwrap();
    let changes = &checked.settings.changes;
    use SettingsChange as C;
    assert!(changes.contains(&C::SetZone(ZoneName::parse("Europe/Berlin").unwrap())));
    assert!(changes.contains(&C::Volume(VolumeLevel::DEFAULT)));
    assert!(changes.contains(&C::Hold(UiSettings::DEFAULT.hold)));
    assert!(changes.contains(&C::Sleep(UiSettings::DEFAULT.sleep)));
    assert!(changes.contains(&C::Rail(UiSettings::DEFAULT.rail)));
    assert!(changes.contains(&C::ShortcutA(Shortcut::Tasks)));
    assert!(changes.contains(&C::ShortcutB(Shortcut::Calendar)));
    assert!(changes.contains(&C::EventLen(UiSettings::DEFAULT.event_len)));
    assert!(changes.contains(&C::Morning(UiSettings::DEFAULT.morning)));
    assert!(changes.contains(&C::Reminders(Reminders::Always)));
    assert!(changes.contains(&C::Transcribe(true)));
    assert!(changes.contains(&C::Organise(false)));
    assert!(changes.contains(&C::Prices(Prices::REFERENCE)));
    assert!(changes.contains(&C::Vocab(settings().vocab)));
    assert_eq!(
        checked.settings.outlet,
        Some(OutletChoices::of(&OutletForm::DEFAULT))
    );
    // nothing but device settings, the two switches and the prices can come out of a file
    for change in changes {
        assert!(
            change.is_ui()
                || matches!(
                    change,
                    C::SetZone(_)
                        | C::Volume(_)
                        | C::Transcribe(_)
                        | C::Organise(_)
                        | C::Prices(_)
                        | C::Vocab(_)
                ),
            "{change:?}"
        );
    }
}

#[test]
fn what_the_user_changed_comes_back() {
    let mut s = settings();
    s.ui.reminders = Reminders::Since(T);
    s.ui.invert = true;
    s.volume = VolumeLevel::new(1).unwrap();
    s.prices.tx = crate::params::MicroUsd::new(7_000);
    s.outlet.audio = true;
    s.outlet.switches = crate::outlet::derive::Switches::NONE
        .with(crate::outlet::wire::EventKind::TaskChanged, true);
    let head = Head {
        device: "d",
        exported: None,
    };
    let mut bytes = front(&head, &s, &Agenda::new()).unwrap();
    bytes.extend(tail(&Months::new()).unwrap());
    let checked = read_bytes(&bytes).unwrap();
    use SettingsChange as C;
    let changes = &checked.settings.changes;
    assert!(changes.contains(&C::Reminders(Reminders::Since(T))));
    assert!(changes.contains(&C::Invert(true)));
    assert!(changes.contains(&C::Volume(s.volume)));
    assert!(changes
        .iter()
        .any(|c| matches!(c, C::Prices(p) if p.tx == s.prices.tx)));
    assert_eq!(checked.settings.outlet, Some(s.outlet));
    assert_eq!(checked.exported, None);
    assert!(checked.tasks.is_empty());
}

#[test]
fn a_setting_that_is_missing_is_left_alone_and_one_that_is_not_known_is_ignored() {
    let checked = edited(|v| {
        v["settings"] = json!({"volume": 60, "from_a_later_firmware": [1], "secret_key": "x"});
    })
    .unwrap();
    assert_eq!(
        checked.settings.changes,
        vec![SettingsChange::Volume(
            VolumeLevel::from_percent(60).unwrap()
        )]
    );
    assert_eq!(checked.settings.outlet, None);
    let none = edited(|v| {
        v.as_object_mut().unwrap().remove("settings");
    })
    .unwrap();
    assert_eq!(none.settings, ImportSettings::default());
}

#[test]
fn a_value_the_device_does_not_offer_is_refused_by_name() {
    let setting = |key: &str, value: Value| refused(|v| v["settings"][key] = value);
    let bad = ImportError::Setting;
    assert_eq!(setting("volume", json!(42)), bad("volume"));
    assert_eq!(setting("hold_ms", json!(123)), bad("hold_ms"));
    assert_eq!(setting("sleep_s", json!(7)), bad("sleep_s"));
    assert_eq!(setting("sleep_s", json!(u64::MAX)), bad("sleep_s"));
    assert_eq!(setting("refresh", json!(7)), bad("refresh"));
    assert_eq!(setting("rail", json!("wide")), bad("rail"));
    assert_eq!(setting("shortcuts", json!(["tasks"])), bad("shortcuts"));
    assert_eq!(
        setting("shortcuts", json!(["tasks", "moon"])),
        bad("shortcuts")
    );
    assert_eq!(setting("draw", json!("blurry")), bad("draw"));
    assert_eq!(setting("zone", json!("Mars/Olympus")), bad("zone"));
    assert_eq!(
        setting("defaults", json!({"event_minutes": 45})),
        bad("defaults")
    );
    assert_eq!(
        setting("defaults", json!({"morning": "06:00"})),
        bad("defaults")
    );
    assert_eq!(
        setting("reminders", json!({"on": true, "since": "monday"})),
        bad("reminders")
    );
    assert_eq!(
        setting(
            "outlet",
            json!({"kinds": ["task.changed", "tea"], "transcripts": true, "audio": false, "pull": true})
        ),
        bad("outlet")
    );
    for prices in [
        json!({"tx": 0, "in": 1, "out": 1}),
        json!({"tx": 10_000_001, "in": 1, "out": 1}),
        json!({"tx": 1, "in": 1_000_000_001u64, "out": 1}),
        json!({"tx": 1, "in": 1, "out": 0}),
    ] {
        assert_eq!(setting("prices", prices), bad("prices"));
    }
    for vocab in [
        json!(["a", "A"]),
        json!([""]),
        json!(["a\nb"]),
        json!(["x".repeat(P_VOCAB_WORD_MAX + 1)]),
        json!((0..=P_VOCAB_MAX)
            .map(|n| format!("w{n}"))
            .collect::<Vec<_>>()),
    ] {
        assert_eq!(setting("vocab", vocab), bad("vocab"));
    }
    assert!(edited(|v| v["settings"]["vocab"] = json!([])).is_ok());
    let top = json!({"tx": 10_000_000, "in": 1_000_000_000u64, "out": 1});
    assert!(
        edited(|v| v["settings"]["prices"] = top).is_ok(),
        "the bounds are inclusive"
    );
    // a value of the wrong type is a shape fault
    assert_eq!(setting("volume", json!("loud")), ImportError::Unreadable);
}
