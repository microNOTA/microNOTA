// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The encoder's output and the documentation's examples against the published schemas:
//! what the device writes fits `docs/outlet/schema/*.json`, and so does
//! every file of `docs/outlet/examples/`, which also reads back through the wire types.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::{json, Value};

use super::schema::{outlet_dir, published};
use super::validate::{assert_valid, check};
use crate::agenda::journal::{ItemRow, PendingRow, QuestionRow};
use crate::agenda::model::{Agenda, QuestionId};
use crate::outlet::wire::tests::fixture::{agenda, dentist, event, plain_task, task};
use crate::outlet::wire::{
    AudioMeta, AudioNote, Command, CommandBatch, CommandFields, CommandOp, CommandOutcome,
    CommandResult, CommandResults, Data, End, Envelope, Event, EventKind, EventRecord, Gap, Head,
    Item, ItemKind, ItemSource, Local, MemoFacts, MemoRecord, MemoStates, NewReminder, Operation,
    OrganiseState, Outgoing, Patch, PullAnswer, PullAsk, QuestionOutcome, QuestionRecord,
    RefusalClass, RequestKind, Rule, Series, Source, Target, TaskRecord, TranscribeState, Usage,
};
use crate::params::K_OUT_FORMAT;
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::usage::Months;

const T: UnixSecs = UnixSecs::new(1_793_541_731); // 2026-11-01T14:02:11Z

fn value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serializes")
}

fn valid<T: Serialize>(file: &str, what: &str, v: &T) {
    assert_valid(&format!("{file}, {what}"), &published(file), &value(v));
}

fn head(source: Source) -> Head<'static> {
    Head {
        id: "3f9a1c22-124",
        at: T,
        zone: "Europe/Berlin",
        east_secs: 3600,
        device: "nota-1a2b",
        source,
    }
}

/// An event as the outbox writes it: a `task.changed` and an `event.changed` always carry `op`.
fn event_of(kind: EventKind, data: Data) -> Event {
    let e = Event::new(head(Source::Page), kind, data);
    match kind {
        EventKind::TaskChanged | EventKind::EventChanged => e.with_op(Operation::Created),
        _ => e,
    }
}

fn facts() -> MemoFacts {
    MemoFacts {
        started: Some(UnixSecs::new(1_792_000_000)),
        length_s: Some(95),
        states: MemoStates {
            transcribe: TranscribeState::Done,
            organise: OrganiseState::Organised,
        },
    }
}

fn memo_seven(a: &Agenda) -> MemoRecord {
    let stored = *a
        .memo(RecordingId::new(7).expect("a number"))
        .expect("memo 7");
    MemoRecord::of(a, &stored, facts())
}

fn bare_memo() -> MemoRecord {
    MemoRecord::bare(
        7,
        MemoFacts {
            started: Some(T),
            length_s: Some(12),
            states: MemoStates {
                transcribe: TranscribeState::NotQueued,
                organise: OrganiseState::NotOrganised,
            },
        },
    )
}

fn question_one(a: &Agenda) -> QuestionRecord {
    QuestionRecord::of(
        a,
        a.question(QuestionId::new(1).expect("an id"))
            .expect("question 1"),
    )
}

fn task_records(a: &Agenda) -> Vec<TaskRecord> {
    let mut all: Vec<TaskRecord> = (1..=3).map(|id| TaskRecord::of(a, &task(a, id))).collect();
    let base = all[0].clone();
    for rule in [
        Rule::Days { n: 2 },
        Rule::MonthDay { day: 31 },
        Rule::Weeks {
            n: 2,
            weekdays: vec![crate::outlet::wire::Day::Mon, crate::outlet::wire::Day::Sun],
        },
    ] {
        let mut t = base.clone();
        t.series = Some(Series { id: 9, rule });
        all.push(t);
    }
    for source in [
        ItemSource::Page,
        ItemSource::Memo { memo: 7 },
        ItemSource::Deleted,
    ] {
        let mut t = base.clone();
        t.source = source;
        all.push(t);
    }
    let mut done = base.clone();
    done.done = true;
    done.done_at = Some("2026-11-01T14:02:11Z".to_owned());
    done.due = None;
    done.reference = None;
    all.push(done);
    all.push(TaskRecord::from_row(a, &plain_task(4, "Plain", 1)));
    all
}

fn event_records(a: &Agenda) -> Vec<EventRecord> {
    let mut all: Vec<EventRecord> = (1..=3)
        .map(|id| EventRecord::of(a, &event(a, id)))
        .collect();
    let base = all[0].clone();
    for end in [
        None,
        Some(End::Minutes(45)),
        Some(End::Until {
            date: "2026-10-28".to_owned(),
            time: None,
        }),
    ] {
        let mut e = base.clone();
        e.end = end;
        all.push(e);
    }
    all.push(EventRecord::from_row(&dentist()));
    all
}

fn memo_records(a: &Agenda) -> Vec<MemoRecord> {
    let mut all = vec![bare_memo(), memo_seven(a)];
    let long = "word ".repeat(40_000);
    for (text, include) in [
        ("Call the plumber.", true),
        ("Hidden.", false),
        (long.as_str(), true),
    ] {
        let mut m = memo_seven(a);
        m.set_transcript(text, include);
        all.push(m);
    }
    let mut costly = memo_seven(a);
    costly.usage = Some(Usage {
        tx_s: Some(95),
        tokens_in: Some(1200),
        tokens_out: None,
        est: vec!["out".to_owned()],
    });
    all.push(costly);
    let mut no_clock = bare_memo();
    no_clock.started = None;
    no_clock.length_s = None;
    no_clock.audio = Some(AudioNote::TooLong);
    all.push(no_clock);
    all
}

fn question_records(a: &Agenda) -> Vec<QuestionRecord> {
    let note = memo_seven(a).changes.remove(0);
    let mut all = vec![
        question_one(a),
        question_one(a).settled(QuestionOutcome::Answered, Some(note)),
        question_one(a).settled(QuestionOutcome::Dropped, None),
    ];
    let mut row = QuestionRow {
        id: 2,
        memo: 7,
        text: String::new(),
        pending: PendingRow::Reminder {
            item: ItemRow::Event(1),
            phrase: "the dentist".to_owned(),
        },
        candidates: Vec::new(),
        answer: None,
        asked: 1_792_000_000,
        moment: None,
    };
    all.push(QuestionRecord::from_row(&row));
    row.pending = PendingRow::Series {
        task: plain_task(0, "Water the plants", 1).body,
        rule: None,
    };
    all.push(QuestionRecord::from_row(&row));
    all
}

// --- The encoder against the schemas ---------------------------------------------------------

#[test]
fn every_kind_of_event_fits_with_each_op_source_command_and_change() {
    let a = agenda();
    let data = |kind: EventKind| match kind {
        EventKind::TaskChanged => Data::Task(TaskRecord::of(&a, &task(&a, 1))),
        EventKind::EventChanged => Data::Event(EventRecord::of(&a, &event(&a, 1))),
        EventKind::QuestionSettled => Data::Question(question_one(&a)),
        _ => Data::Memo(bare_memo()),
    };
    for kind in EventKind::ALL {
        for op in Operation::ALL {
            for source in Source::ALL {
                let e = Event::new(head(source), kind, data(kind)).with_op(op);
                valid("event.json", &format!("{kind} {op:?} {source:?}"), &e);
                let named = e.with_change("ch-3").with_command("b-1/0");
                valid("event.json", &format!("{kind} named"), &named);
            }
        }
        valid(
            "event.json",
            &format!("{kind} plain"),
            &event_of(kind, data(kind)),
        );
    }
}

#[test]
fn a_changed_event_without_its_op_does_not_fit() {
    let a = agenda();
    for (kind, data) in [
        (
            EventKind::TaskChanged,
            Data::Task(TaskRecord::of(&a, &task(&a, 1))),
        ),
        (
            EventKind::EventChanged,
            Data::Event(EventRecord::of(&a, &event(&a, 1))),
        ),
    ] {
        let e = Event::new(head(Source::Page), kind, data);
        let errors = check(&published("event.json"), &value(&e)).unwrap_err();
        assert!(
            errors.iter().any(|e| e.contains("op is missing")),
            "{errors:?}"
        );
    }
}

#[test]
fn an_event_whose_data_is_not_its_kinds_does_not_fit() {
    let a = agenda();
    let mut v = value(&event_of(
        EventKind::TaskChanged,
        Data::Task(TaskRecord::of(&a, &task(&a, 1))),
    ));
    v["kind"] = json!("memo.deleted");
    assert!(check(&published("event.json"), &v).is_err());
    let mut v = value(&event_of(EventKind::MemoRecorded, Data::Memo(bare_memo())));
    v["kind"] = json!("question.settled");
    assert!(check(&published("event.json"), &v).is_err());
}

#[test]
fn every_record_the_fixture_makes_fits_as_the_data_of_its_event_and_alone() {
    let a = agenda();
    for t in task_records(&a) {
        valid("task.json", "a task", &t);
        valid(
            "event.json",
            "a task event",
            &event_of(EventKind::TaskChanged, Data::Task(t)),
        );
    }
    for e in event_records(&a) {
        valid("calendar_event.json", "an event", &e);
        valid(
            "event.json",
            "an event event",
            &event_of(EventKind::EventChanged, Data::Event(e)),
        );
    }
    for m in memo_records(&a) {
        valid("memo.json", "a memo", &m);
        for kind in [
            EventKind::MemoRecorded,
            EventKind::MemoTranscribed,
            EventKind::MemoOrganised,
            EventKind::MemoDeleted,
        ] {
            valid(
                "event.json",
                "a memo event",
                &event_of(kind, Data::Memo(m.clone())),
            );
        }
    }
    for q in question_records(&a) {
        valid("question.json", "a question", &q);
        valid(
            "event.json",
            "a question event",
            &event_of(EventKind::QuestionSettled, Data::Question(q)),
        );
    }
}

#[test]
fn the_gap_and_the_results_fit() {
    valid(
        "gap.json",
        "a gap",
        &Gap::new(40, UnixSecs::new(1_793_500_000), T),
    );
    let mut results = Vec::new();
    for outcome in CommandOutcome::ALL {
        results.push(CommandResult {
            cmd: format!("b-18/{}", results.len()),
            outcome,
            class: None,
        });
    }
    for (i, class) in RefusalClass::ALL.into_iter().enumerate() {
        results.push(CommandResult {
            cmd: format!("b-18/{}", 10 + i),
            outcome: CommandOutcome::Refused,
            class: Some(class),
        });
    }
    valid(
        "command_results.json",
        "a batch's results",
        &CommandResults::new("b-18", results),
    );
    valid(
        "command_results.json",
        "no results",
        &CommandResults::new("b-0", Vec::new()),
    );
}

#[test]
fn a_request_of_each_type_fits_with_the_gap_the_results_and_events_in_it() {
    let a = agenda();
    let events = vec![
        Outgoing::Gap(Gap::new(2, UnixSecs::new(1), UnixSecs::new(2))),
        Outgoing::Results(CommandResults::new(
            "b-18",
            vec![CommandResult {
                cmd: "b-18/0".to_owned(),
                outcome: CommandOutcome::Applied,
                class: None,
            }],
        )),
        Outgoing::Event(Box::new(event_of(
            EventKind::QuestionSettled,
            Data::Question(question_one(&a)),
        ))),
        Outgoing::Event(Box::new(event_of(
            EventKind::MemoDeleted,
            Data::Memo(bare_memo()),
        ))),
    ];
    for (kind, pull, events) in [
        (
            RequestKind::Delivery,
            Some(PullAsk {
                after: Some("b-18".to_owned()),
            }),
            events,
        ),
        (RequestKind::Delivery, None, Vec::new()),
        (RequestKind::Pull, Some(PullAsk { after: None }), Vec::new()),
        (RequestKind::Test, None, Vec::new()),
    ] {
        let envelope = Envelope::new(kind, "nota-1a2b", T, pull, events);
        valid("request.json", &format!("{kind:?}"), &envelope);
    }
}

#[test]
fn the_audio_request_meta_fits() {
    valid(
        "audio_meta.json",
        "meta",
        &AudioMeta::new("nota-1a2b", 123, "3f9a1c22-124", 95),
    );
}

fn every_op() -> PullAnswer {
    let mut items = Vec::new();
    for (i, op) in CommandOp::ALL.into_iter().enumerate() {
        let (item, target) = match (op, i % 2) {
            (CommandOp::Create, _) => (ItemKind::Task, None),
            (_, 0) => (
                ItemKind::Task,
                Some(Target {
                    id: Some(12),
                    reference: None,
                }),
            ),
            _ => (
                ItemKind::Event,
                Some(Target {
                    id: None,
                    reference: Some("vk:42".to_owned()),
                }),
            ),
        };
        items.push(Item::Command(Box::new(Command {
            id: format!("c{i}"),
            op,
            item,
            target,
            seen: Some("2026-11-01T14:02:11Z".to_owned()),
            fields: None,
            reference: matches!(op, CommandOp::Create | CommandOp::SetRef)
                .then(|| "vk:7".to_owned()),
        })));
    }
    PullAnswer::new(CommandBatch {
        batch: "b-19".to_owned(),
        items,
    })
}

fn full_fields() -> CommandFields {
    CommandFields {
        title: Some("Call Anna".to_owned()),
        description: Some("about the roof".to_owned()),
        due: Patch::Set(Local {
            date: "2026-11-05".to_owned(),
            time: Some("15:00".to_owned()),
        }),
        start: Patch::Set(Local {
            date: "2026-11-06".to_owned(),
            time: None,
        }),
        end: Patch::Set(End::Until {
            date: "2026-11-06".to_owned(),
            time: Some("11:00".to_owned()),
        }),
        place: Some("Main Street 4".to_owned()),
        people: Some(vec!["Ana".to_owned()]),
        notes: Some("bring the card".to_owned()),
        priority: Some(3),
        project: Some("Work".to_owned()),
        tags: Some(vec!["calls".to_owned()]),
        reminders: Some(vec![
            NewReminder {
                at: Some(Local {
                    date: "2026-11-05".to_owned(),
                    time: Some("08:00".to_owned()),
                }),
                before: None,
            },
            NewReminder {
                at: None,
                before: Some(30),
            },
        ]),
    }
}

#[test]
fn a_command_batch_with_every_op_and_every_field_fits() {
    valid("pull_answer.json", "every op", &every_op());
    let mut answer = every_op();
    if let Item::Command(c) = &mut answer.commands.items[1] {
        c.fields = Some(full_fields());
    }
    valid("pull_answer.json", "every field", &answer);
    let mut cleared = full_fields();
    cleared.due = Patch::Clear;
    cleared.start = Patch::Clear;
    cleared.end = Patch::Clear;
    if let Item::Command(c) = &mut answer.commands.items[1] {
        c.fields = Some(cleared);
    }
    valid("pull_answer.json", "cleared fields", &answer);
    valid(
        "pull_answer.json",
        "no items",
        &PullAnswer::new(CommandBatch {
            batch: "b-20".to_owned(),
            items: Vec::new(),
        }),
    );
}

// --- The checks bite -------------------------------------------------------------------------

/// A control for the tests above: a record that is wrong in one way is refused, so "fits" means
/// something.
#[test]
fn a_record_with_a_key_missing_added_or_mistyped_does_not_fit() {
    let a = agenda();
    let good = value(&TaskRecord::of(&a, &task(&a, 1)));
    let schema = published("task.json");
    assert!(check(&schema, &good).is_ok());
    let keys: Vec<String> = good
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(keys.len(), 18);
    for key in &keys {
        let mut without = good.clone();
        without.as_object_mut().expect("an object").remove(key);
        assert!(check(&schema, &without).is_err(), "{key} is required");
        let mut mistyped = good.clone();
        mistyped[key] = json!({"x": [1]});
        assert!(check(&schema, &mistyped).is_err(), "{key} has a type");
    }
    let mut extra = good.clone();
    extra["surprise"] = json!(1);
    assert!(check(&schema, &extra).is_err());
    let mut late = good;
    late["due"]["date"] = json!("tomorrow");
    assert!(check(&schema, &late).is_err());
}

// --- The data file ---------------------------------------------------------------

/// The data file as the device writes it: the front, every memo with its transcript in pieces
/// of 100 bytes, the tail.
fn data_file(a: &Agenda, memos: Vec<(MemoRecord, Option<String>)>, months: &Months) -> String {
    use crate::connect::{ConnSettings, Epoch, Kind};
    use crate::data::export::{front, tail, ExportSettings, Head, MemoPart, OutletChoices};
    use crate::outlet::settings::OutletForm;
    use crate::settings::{UiSettings, ZoneName};
    use crate::usage::Prices;
    use crate::volume::VolumeLevel;

    let settings = ExportSettings {
        zone: ZoneName::parse("Europe/Berlin").ok(),
        volume: VolumeLevel::DEFAULT,
        ui: UiSettings::DEFAULT,
        transcribe: true,
        organise: true,
        outlet: OutletChoices::of(&OutletForm::DEFAULT),
        prices: Prices::REFERENCE,
        vocab: crate::vocab::Vocabulary::from_stored("Anneliese\nMüller"),
        connections: [
            Some(ConnSettings {
                kind: Kind::CalDav,
                epoch: Epoch::new(0x3f9a_1c22).expect("an epoch"),
                remind: true,
                same_account: false,
                url: "https://anna:an-app-password@dav.example.org/dav/".to_owned(),
                user: "anna".to_owned(),
                label: "anna@example.org".to_owned(),
                tenant: String::new(),
            }),
            Some(ConnSettings {
                kind: Kind::Microsoft,
                epoch: Epoch::new(0x00c0_ffee).expect("an epoch"),
                remind: false,
                same_account: false,
                url: String::new(),
                user: String::new(),
                label: "anna@example.com".to_owned(),
                tenant: "organizations".to_owned(),
            }),
        ],
    };
    let head = Head {
        device: "nota-1a2b",
        exported: Some(T),
    };
    let mut bytes = front(&head, &settings, a).expect("the front");
    for (n, (record, text)) in memos.into_iter().enumerate() {
        let mut part = MemoPart::new(record, text, n == 0).expect("a memo");
        let mut buf = [0u8; 100];
        loop {
            let got = part.fill(&mut buf);
            if got == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..got]);
        }
    }
    bytes.extend(tail(months).expect("the tail"));
    String::from_utf8(bytes).expect("UTF-8")
}

fn some_months() -> Months {
    use crate::usage::{Month, Usage};
    let mut months = Months::new();
    months.add_to(
        Month::new(2026, 10).expect("a month"),
        &Usage::transcribed(600),
    );
    months.add_to(
        Month::new(2026, 11).expect("a month"),
        &Usage::tokens(1200, 340),
    );
    months.add_to(
        Month::new(2026, 11).expect("a month"),
        &Usage::transcribed_est(60),
    );
    months
}

fn data_memos(a: &Agenda) -> Vec<(MemoRecord, Option<String>)> {
    vec![
        (bare_memo(), None),
        (
            memo_seven(a),
            Some("Call the \"plumber\" at 5.\nThen é € 😀.".to_owned()),
        ),
        (memo_seven(a), Some("word ".repeat(40_000))),
    ]
}

#[test]
fn the_data_file_fits_its_schema_with_memos_and_usage() {
    let a = agenda();
    let text = data_file(&a, data_memos(&a), &some_months());
    let v: Value = serde_json::from_str(&text).expect("JSON");
    assert_valid("data.json, the fixture", &published("data.json"), &v);
    let empty = data_file(&Agenda::new(), Vec::new(), &Months::new());
    let v: Value = serde_json::from_str(&empty).expect("JSON");
    assert_valid("data.json, empty", &published("data.json"), &v);
}

/// A secret or the address cannot be added without the schema noticing, and the
/// schema's settings have no key for one.
#[test]
fn a_data_file_with_a_secret_or_an_address_does_not_fit() {
    let a = agenda();
    let good: Value =
        serde_json::from_str(&data_file(&a, data_memos(&a), &Months::new())).expect("JSON");
    let schema = published("data.json");
    assert!(check(&schema, &good).is_ok());
    for (place, key) in [
        ("outlet", "url"),
        ("outlet", "token"),
        ("outlet", "on"),
        ("", "password"),
        ("", "api_key"),
        ("", "networks"),
        ("", "tokens"),
    ] {
        let mut bad = good.clone();
        let target = if place.is_empty() {
            &mut bad["settings"]
        } else {
            &mut bad["settings"][place]
        };
        target[key] = json!("x");
        assert!(check(&schema, &bad).is_err(), "settings.{place}.{key}");
    }
    for key in [
        "password",
        "token",
        "refresh_token",
        "client_secret",
        "epoch",
    ] {
        let mut bad = good.clone();
        bad["connections"]["calendar"][key] = json!("x");
        assert!(check(&schema, &bad).is_err(), "connections.calendar.{key}");
    }
    let mut bad = good.clone();
    bad["outlet"] = json!({"url": "https://example.com/hook"});
    assert!(check(&schema, &bad).is_err(), "a key of the top level");
    let mut wrong = good.clone();
    wrong["kind"] = json!("nota-archive");
    assert!(check(&schema, &wrong).is_err());
    let mut newer = good;
    newer["format"] = json!(K_OUT_FORMAT + 1);
    assert!(check(&schema, &newer).is_err());
}

#[test]
fn every_part_of_the_data_file_is_a_record_the_wire_reads_back() {
    let a = agenda();
    let v: Value =
        serde_json::from_str(&data_file(&a, data_memos(&a), &some_months())).expect("JSON");
    fn each<T: Serialize + serde::de::DeserializeOwned>(list: &Value) {
        for one in list.as_array().expect("a list") {
            let back: T = serde_json::from_value(one.clone()).expect("reads back");
            assert_eq!(&value(&back), one);
        }
    }
    each::<TaskRecord>(&v["agenda"]["tasks"]);
    each::<EventRecord>(&v["agenda"]["events"]);
    each::<QuestionRecord>(&v["agenda"]["questions"]);
    each::<MemoRecord>(&v["memos"]);
    assert_eq!(v["memos"][2]["text_len"], 200_000);
    assert_eq!(v["usage"]["months"].as_array().map(Vec::len), Some(2));
}

/// The example of the data file is written by this test from the fixture (`UPDATE_SCHEMAS=1`)
/// and read by people: pretty-printed, with a short transcript.
#[test]
fn the_data_example_is_what_the_encoder_writes() {
    let a = agenda();
    let memos = vec![
        (bare_memo(), None),
        (memo_seven(&a), Some("Call the plumber at five.".to_owned())),
    ];
    let value: Value = serde_json::from_str(&data_file(&a, memos, &some_months())).expect("JSON");
    let mut text = serde_json::to_string_pretty(&value).expect("pretty");
    text.push('\n');
    let path = outlet_dir().join("examples").join("data.sample.json");
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    if on_disk != text {
        assert!(
            std::env::var_os("UPDATE_SCHEMAS").is_some(),
            "data.sample.json is not what the encoder writes: UPDATE_SCHEMAS=1 cargo test -p nota-core outlet::"
        );
        std::fs::write(&path, text).expect("the example is written");
    }
}

// --- The examples ----------------------------------------------------------------------------

/// `<schema>.<name>.json` in `docs/outlet/examples/`: the text, with the schema file its name
/// says.
fn examples() -> Vec<(String, String, Value)> {
    let dir = outlet_dir().join("examples");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("docs/outlet/examples/") {
        let name = entry
            .expect("an entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(dir.join(&name)).expect("readable");
        let value: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        found.push((name, text, value));
    }
    found.sort_by(|x, y| x.0.cmp(&y.0));
    assert!(!found.is_empty());
    found
}

fn schema_of(name: &str) -> String {
    let (stem, rest) = name.split_once('.').unwrap_or((name, ""));
    assert!(
        rest.ends_with("json") && rest.len() > 5,
        "{name} is <schema>.<what>.json"
    );
    format!("{stem}.json")
}

#[test]
fn every_example_fits_the_schema_its_name_gives() {
    for (name, _, v) in examples() {
        assert_valid(&name, &published(&schema_of(&name)), &v);
    }
}

#[test]
fn every_example_reads_back_through_the_wire_types_and_writes_the_same_json() {
    fn same<T: Serialize + serde::de::DeserializeOwned>(name: &str, v: &Value) {
        let back: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(&value(&back), v, "{name} is what the encoder writes");
    }
    for (name, _, v) in examples() {
        match schema_of(&name).as_str() {
            "request.json" => same::<Envelope>(&name, &v),
            "event.json" => same::<Event>(&name, &v),
            "gap.json" => same::<Gap>(&name, &v),
            "command_results.json" => same::<CommandResults>(&name, &v),
            "audio_meta.json" => same::<AudioMeta>(&name, &v),
            "data.json" => {
                assert_eq!(v["kind"], "nota-data", "{name}");
                for task in v["agenda"]["tasks"].as_array().expect("tasks") {
                    same::<TaskRecord>(&name, task);
                }
                for memo in v["memos"].as_array().expect("memos") {
                    same::<MemoRecord>(&name, memo);
                }
            }
            "pull_answer.json" => {
                let read = PullAnswer::read(v.to_string().as_bytes());
                assert!(matches!(read, Ok(Some(_))), "{name}");
            }
            other => panic!("{name}: no reader for {other}"),
        }
    }
}

#[test]
fn the_examples_are_files_that_end_in_one_newline() {
    for (name, text, _) in examples() {
        assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "{name}");
    }
}

#[test]
fn there_is_an_example_of_every_kind_the_gap_the_results_every_op_and_every_request_type() {
    let all = examples();
    let of = |schema: &str| -> Vec<&Value> {
        all.iter()
            .filter(|(n, _, _)| schema_of(n) == schema)
            .map(|(_, _, v)| v)
            .collect()
    };
    let kinds: BTreeSet<&str> = of("event.json")
        .iter()
        .filter_map(|v| v["kind"].as_str())
        .collect();
    let wanted: BTreeSet<&str> = EventKind::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(kinds, wanted, "one example per event kind");
    for kind in EventKind::ALL {
        let file = format!("event.{}.json", kind.as_str().replace('.', "-"));
        assert!(all.iter().any(|(n, _, _)| *n == file), "{file}");
    }
    assert!(!of("gap.json").is_empty());
    assert!(!of("command_results.json").is_empty());
    assert!(!of("audio_meta.json").is_empty());
    let types: BTreeSet<&str> = of("request.json")
        .iter()
        .filter_map(|v| v["type"].as_str())
        .collect();
    let wanted: BTreeSet<&str> = RequestKind::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(types, wanted, "a request of each type");
    let ops: BTreeSet<String> = of("pull_answer.json")
        .iter()
        .flat_map(|v| {
            v["commands"]["items"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|c| c["op"].as_str().map(str::to_owned))
        .collect();
    let wanted: BTreeSet<String> = CommandOp::ALL
        .iter()
        .map(|o| o.as_str().to_owned())
        .collect();
    assert_eq!(ops, wanted, "a command batch with each op");
    let outcomes: BTreeSet<String> = of("command_results.json")
        .iter()
        .flat_map(|v| v["results"].as_array().cloned().unwrap_or_default())
        .filter_map(|r| r["outcome"].as_str().map(str::to_owned))
        .collect();
    assert!(outcomes.contains("applied") && outcomes.contains("refused"));
}
