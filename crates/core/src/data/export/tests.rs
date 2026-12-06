// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file's pieces: the front, a memo in pieces of any size, the tail; the
//! settings without a secret; the agenda's serialisation time at `P_CAPACITY`.

use std::time::Instant;

use serde_json::{json, Value};

use super::*;
use crate::agenda::model::Agenda;
use crate::agenda::tests::capacity::filled;
use crate::connect::{ConnSettings, Epoch, Kind};
use crate::outlet::settings::OutletForm;
use crate::outlet::wire::tests::fixture::agenda;
use crate::outlet::wire::{MemoFacts, MemoStates, OrganiseState, TranscribeState};
use crate::recording::RecordingId;
use crate::settings::Reminders;
use crate::vocab::Vocabulary;

const T: UnixSecs = UnixSecs::new(1_793_541_731); // 2026-11-01T14:02:11Z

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

fn head() -> Head<'static> {
    Head {
        device: "nota-1a2b",
        exported: Some(T),
    }
}

fn facts(transcribe: TranscribeState) -> MemoFacts {
    MemoFacts {
        started: Some(T),
        length_s: Some(95),
        states: MemoStates {
            transcribe,
            organise: OrganiseState::NotOrganised,
        },
    }
}

fn bare(id: u32) -> MemoRecord {
    MemoRecord::bare(id, facts(TranscribeState::Done))
}

/// A part read out through a buffer of `size` bytes.
fn drain(mut part: MemoPart, size: usize) -> Vec<u8> {
    let mut all = Vec::new();
    let mut buf = vec![0; size];
    loop {
        let n = part.fill(&mut buf);
        if n == 0 {
            return all;
        }
        all.extend_from_slice(&buf[..n]);
    }
}

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(bytes)))
}

/// Every byte a string can hold that needs care: quotes, backslashes, the controls, the line
/// separators JavaScript cares about, the end of a script, and characters of 2, 3 and 4 bytes.
fn hostile() -> String {
    let mut text =
        String::from("a \"quoted\" \\ back\\slash\nline\r\ttab \u{8}\u{c}\u{1}\u{1f}\u{7f}");
    text.push_str("</script><!-- \u{2028}\u{2029} é € 😀 {\"x\":1}");
    text
}

// --- A memo in pieces ------------------------------------------------------------------------

#[test]
fn a_memo_is_the_same_json_through_a_buffer_of_any_size() {
    let text = hostile().repeat(40);
    let expected = {
        let mut record = bare(7);
        record.text_len = Some(text.len() as u32);
        let mut v = serde_json::to_value(&record).unwrap();
        v["text"] = json!(text);
        v
    };
    for size in [6, 7, 8, 13, 64, 1000, 8192] {
        let bytes = drain(
            MemoPart::new(bare(7), Some(text.clone()), true).unwrap(),
            size,
        );
        assert_eq!(parsed(&bytes), expected, "buffer of {size} B");
        assert!(!bytes.starts_with(b","), "the first memo has no comma");
    }
}

#[test]
fn the_length_of_a_part_is_what_it_writes() {
    let text = hostile().repeat(7);
    for (first, transcript) in [
        (true, Some(text.clone())),
        (false, Some(text)),
        (false, Some(String::new())),
        (true, None),
    ] {
        let part = MemoPart::new(bare(3), transcript, first).unwrap();
        let promised = part.total_len();
        let written = drain(part, 64);
        assert_eq!(promised, written.len() as u64);
    }
}

#[test]
fn a_memo_after_the_first_starts_with_a_comma() {
    let bytes = drain(MemoPart::new(bare(8), None, false).unwrap(), 64);
    assert_eq!(bytes.first(), Some(&b','));
    assert_eq!(parsed(&bytes[1..])["id"], 8);
}

#[test]
fn the_escape_is_serde_json_s_own() {
    let text = hostile();
    let bytes = drain(
        MemoPart::new(bare(1), Some(text.clone()), true).unwrap(),
        11,
    );
    let written = String::from_utf8(bytes).unwrap();
    let ours = written
        .split("\"text\":")
        .nth(1)
        .unwrap()
        .trim_end_matches('}');
    assert_eq!(ours, serde_json::to_string(&text).unwrap());
}

#[test]
fn a_memo_without_a_transcript_has_no_text_and_no_length() {
    let bytes = drain(MemoPart::new(bare(3), None, true).unwrap(), 17);
    let v = parsed(&bytes);
    assert!(v.get("text").is_none() && v.get("text_len").is_none());
    assert_eq!(v["file"], "R0000003");
}

#[test]
fn a_transcript_is_never_cut_and_its_length_is_in_bytes() {
    let text = "word é ".repeat(60_000);
    assert!(text.len() > crate::params::P_OUT_TEXT_MAX.get() as usize);
    let bytes = drain(
        MemoPart::new(bare(3), Some(text.clone()), true).unwrap(),
        8192,
    );
    let v = parsed(&bytes);
    assert_eq!(v["text"], json!(text));
    assert_eq!(v["text_len"], json!(text.len()));
    assert!(v.get("text_cut").is_none());
}

#[test]
fn a_record_that_arrives_with_text_leaves_with_the_transcript_given() {
    let mut record = bare(5);
    record.text = Some("stale".to_owned());
    record.text_cut = true;
    record.text_len = Some(1);
    let bytes = drain(
        MemoPart::new(record, Some("fresh".to_owned()), true).unwrap(),
        64,
    );
    let v = parsed(&bytes);
    assert_eq!(
        (v["text"].as_str(), v["text_len"].as_u64()),
        (Some("fresh"), Some(5))
    );
    assert!(v.get("text_cut").is_none());
}

#[test]
fn an_empty_transcript_is_an_empty_string_of_length_zero() {
    let v = parsed(&drain(
        MemoPart::new(bare(5), Some(String::new()), true).unwrap(),
        9,
    ));
    assert_eq!(
        (v["text"].as_str(), v["text_len"].as_u64()),
        (Some(""), Some(0))
    );
}

// --- The whole file --------------------------------------------------------------------------

fn file(a: &Agenda, memos: &[(MemoRecord, Option<String>)]) -> Vec<u8> {
    let mut all = front(&head(), &settings(), a).unwrap();
    for (n, (record, text)) in memos.iter().enumerate() {
        all.extend(drain(
            MemoPart::new(record.clone(), text.clone(), n == 0).unwrap(),
            8192,
        ));
    }
    all.extend(tail(&Months::new()).unwrap());
    all
}

#[test]
fn the_file_is_one_json_object_with_the_keys_in_the_order_of_the_plan() {
    let a = agenda();
    let bytes = file(
        &a,
        &[
            (bare(1), Some("Call the plumber.".to_owned())),
            (bare(2), None),
        ],
    );
    let text = String::from_utf8(bytes.clone()).unwrap();
    let keys = [
        "format",
        "kind",
        "device",
        "exported",
        "settings",
        "connections",
        "agenda",
        "memos",
        "usage",
    ];
    let at: Vec<usize> = keys
        .iter()
        .map(|k| text.find(&format!("\"{k}\":")).expect(k))
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
    let v = parsed(&bytes);
    assert_eq!(v["format"], json!(K_OUT_FORMAT));
    assert_eq!(v["kind"], KIND);
    assert_eq!(v["device"], "nota-1a2b");
    assert_eq!(v["exported"], "2026-11-01T14:02:11Z");
    assert_eq!(v["memos"].as_array().unwrap().len(), 2);
    assert_eq!(
        v["usage"],
        json!({"months": [], "older": {
        "tx_s": 0, "tx_s_est": 0, "in": 0, "in_est": 0, "out": 0, "out_est": 0}})
    );
}

#[test]
fn a_file_without_memos_or_a_clock_is_still_a_file() {
    let mut all = front(
        &Head {
            device: "n",
            exported: None,
        },
        &settings(),
        &Agenda::new(),
    )
    .unwrap();
    all.extend(tail(&Months::new()).unwrap());
    let v = parsed(&all);
    assert_eq!(v["exported"], Value::Null);
    assert_eq!(v["memos"], json!([]));
    assert_eq!(
        v["agenda"],
        json!({"tasks": [], "events": [], "projects": [], "tags": [], "questions": []})
    );
}

#[test]
fn the_agenda_is_in_full_with_series_reminders_and_questions() {
    let a = agenda();
    let mut out = Vec::new();
    super::agenda(&a, &mut out).unwrap();
    let v = parsed(&out);
    let ids = |key: &str| -> Vec<u64> {
        v[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(ids("tasks").len(), a.tasks().len());
    assert!(
        ids("tasks").windows(2).all(|w| w[0] < w[1]),
        "in the order of the numbers"
    );
    assert_eq!(ids("events").len(), a.events().len());
    assert_eq!(
        v["questions"].as_array().unwrap().len(),
        a.questions().len()
    );
    let tasks = v["tasks"].as_array().unwrap();
    assert!(
        tasks
            .iter()
            .any(|t| !t["reminders"].as_array().unwrap().is_empty()),
        "reminders"
    );
    // the records are the wire's own: what the API and the events show
    for task in a.tasks() {
        let record = serde_json::to_value(TaskRecord::of(&a, task)).unwrap();
        assert!(tasks.contains(&record));
    }
}

#[test]
fn the_projects_are_in_their_order_without_inbox_and_the_tags_are_names() {
    let a = agenda();
    let mut out = Vec::new();
    super::agenda(&a, &mut out).unwrap();
    let v = parsed(&out);
    let names: Vec<&str> = v["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Work", "Home & Garden"]);
    assert_eq!(
        v["tags"],
        json!([{"name": "urgent"}, {"name": "Home"}, {"name": "calls"}])
    );
}

#[test]
fn a_project_writes_its_other_names_and_its_parents_name_only_when_it_has_them() {
    let a = agenda();
    let mut out = Vec::new();
    super::agenda(&a, &mut out).unwrap();
    let v = parsed(&out);
    assert_eq!(
        v["projects"],
        json!([
            {"name": "Work", "description": "", "archived": false, "aliases": ["Office"]},
            {"name": "Home & Garden", "description": "", "archived": false, "parent": "Work"},
        ]),
        "the keys are absent without a value, and the file names projects, never numbers them"
    );
}

// --- The settings ----------------------------------------------------------------------------

fn settings_of(s: &ExportSettings) -> Value {
    let mut out = Vec::new();
    write(&s.out(), &mut out).unwrap();
    parsed(&out)
}

#[test]
fn the_settings_are_the_non_secret_ones_in_words_a_person_can_read() {
    let v = settings_of(&settings());
    assert_eq!(
        v,
        json!({
            "zone": "Europe/Berlin",
            "volume": 80,
            "hold_ms": 500,
            "sleep_s": 20,
            "invert": false,
            "refresh": 80,
            "rail": "auto",
            "shortcuts": ["tasks", "calendar"],
            "defaults": {"event_minutes": 60, "morning": "09:00"},
            "reminders": {"on": true, "since": null},
            "saver": true,
            "draw": "normal",
            "transcribe": true,
            "organise": false,
            "outlet": {
                "kinds": ["memo.recorded", "memo.transcribed", "memo.organised", "memo.deleted",
                          "task.changed", "event.changed", "question.settled"],
                "transcripts": true,
                "audio": false,
                "pull": true
            },
            "prices": {"tx": 4500, "in": 100_000, "out": 500_000},
            "vocab": ["Anneliese", "Müller"],
        })
    );
}

#[test]
fn the_settings_follow_what_the_user_changed() {
    let mut s = settings();
    s.zone = None;
    s.ui.invert = true;
    s.ui.reminders = Reminders::Since(T);
    s.ui.draw = crate::settings::DrawMode::SuperFast;
    s.outlet.switches = crate::outlet::derive::Switches::NONE
        .with(crate::outlet::wire::EventKind::TaskChanged, true);
    s.outlet.audio = true;
    let v = settings_of(&s);
    assert_eq!(v["zone"], Value::Null);
    assert_eq!(v["invert"], true);
    assert_eq!(
        v["reminders"],
        json!({"on": true, "since": "2026-11-01T14:02:11Z"})
    );
    assert_eq!(v["draw"], "super_fast");
    assert_eq!(v["outlet"]["kinds"], json!(["task.changed"]));
    assert_eq!(v["outlet"]["audio"], true);
    s.ui.reminders = Reminders::Off;
    assert_eq!(
        settings_of(&s)["reminders"],
        json!({"on": false, "since": null})
    );
}

/// Whatever the outlet form holds besides its choices cannot be handed over, and
/// the file holds neither the address nor `OUTLET` on.
#[test]
fn the_outlet_s_address_and_switch_are_not_in_the_file() {
    let url = "https://n8n.example.com/webhook/SECRETPATH-4711";
    let form = OutletForm {
        on: true,
        url: Some(crate::outlet::settings::OutletUrl::parse(url).unwrap()),
        ..OutletForm::DEFAULT
    };
    let mut s = settings();
    s.outlet = OutletChoices::of(&form);
    let all = String::from_utf8(file(&agenda(), &[])).unwrap();
    let with = {
        let mut bytes = front(&head(), &s, &agenda()).unwrap();
        bytes.extend(tail(&Months::new()).unwrap());
        String::from_utf8(bytes).unwrap()
    };
    assert_eq!(with, all, "the form's address and switch change nothing");
    for needle in [
        "SECRETPATH",
        "n8n.example.com",
        "https://",
        "\"on\":true,\"url",
    ] {
        assert!(!with.contains(needle), "{needle}");
    }
}

fn caldav(url: &str) -> ConnSettings {
    ConnSettings {
        kind: Kind::CalDav,
        epoch: Epoch::new(0xdead_beef).unwrap(),
        remind: true,
        same_account: false,
        url: url.to_owned(),
        user: "anna".to_owned(),
        label: "anna@example.org".to_owned(),
        tenant: String::new(),
    }
}

/// A device without a connection writes two nulls; a connection
/// shows its kind, address, user, label, tenant and flags; the address loses its user info and the
/// epoch is not written. `ConnSettings` has no field for a secret, so a planted one can only sit in
/// the address.
#[test]
fn the_connections_show_their_settings_and_never_a_secret_or_user_info() {
    let none = parsed(&file(&agenda(), &[]));
    assert_eq!(
        none["connections"],
        json!({"calendar": null, "tasks": null})
    );
    let mut s = settings();
    s.connections = [
        Some(caldav(
            "https://anna:PLANTED-SECRET@dav.example.org/dav/?k=1",
        )),
        Some(ConnSettings {
            kind: Kind::Microsoft,
            epoch: Epoch::new(0x1234_5678).unwrap(),
            remind: false,
            same_account: true,
            url: String::new(),
            user: String::new(),
            label: "anna@example.com".to_owned(),
            tenant: "organizations".to_owned(),
        }),
    ];
    let mut bytes = front(&head(), &s, &agenda()).unwrap();
    bytes.extend(tail(&Months::new()).unwrap());
    let text = String::from_utf8(bytes.clone()).unwrap();
    for needle in ["PLANTED-SECRET", "anna:", "deadbeef", "12345678", "epoch"] {
        assert!(!text.contains(needle), "{needle}");
    }
    assert_eq!(
        parsed(&bytes)["connections"],
        json!({
            "calendar": {
                "kind": "caldav", "url": "https://dav.example.org/dav/?k=1", "user": "anna",
                "label": "anna@example.org", "tenant": "", "remind": true, "same_account": false
            },
            "tasks": {
                "kind": "microsoft", "url": "", "user": "", "label": "anna@example.com",
                "tenant": "organizations", "remind": false, "same_account": true
            }
        })
    );
}

// --- Time ------------------------------------------------------------------------------------

/// The agenda part is serialised in one read; M4 measures it against 300 ms. The
/// host's figure is printed for the decision log.
// `#[test]` last: the rule `no-wall-clock-in-pure-crates` reads the attribute next to the function.
#[test]
fn the_agenda_at_p_capacity_is_serialised_in_well_under_the_limit() {
    let (a, ..) = filled();
    let started = Instant::now();
    let mut out = Vec::new();
    super::agenda(&a, &mut out).unwrap();
    let took = started.elapsed();
    eprintln!(
        "agenda part at P_CAPACITY: {} tasks, {} events, {} B in {took:?} (host, test profile)",
        a.tasks().len(),
        a.events().len(),
        out.len()
    );
    assert_eq!(
        parsed(&out)["tasks"].as_array().unwrap().len(),
        a.tasks().len()
    );
    assert!(took.as_millis() < 300, "{took:?}");
}

#[test]
fn a_recording_number_names_its_file_as_the_audio_request_does() {
    let id = RecordingId::new(123).unwrap();
    assert_eq!(bare(id.number()).file, "R0000123");
}
