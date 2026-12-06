// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The item records, built from the fixture agenda.

use serde_json::{json, Value};

use super::fixture::{agenda, dentist, event, full_task, plain_task, task};
use crate::agenda::model::{MemoRecord as StoredMemo, ProjectId, QuestionId};
use crate::outlet::wire::{
    EventRecord, MemoFacts, MemoRecord, MemoStates, OrganiseState, QuestionOutcome, QuestionRecord,
    TaskRecord, TranscribeState,
};
use crate::params::P_OUT_TEXT_MAX;
use crate::recording::RecordingId;
use crate::time::UnixSecs;

fn value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serializes")
}

fn round_trip<T>(v: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let text = serde_json::to_string(v).expect("serializes");
    let back: T = serde_json::from_str(&text).expect("reads back");
    assert!(back == *v, "{text}");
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

fn memo_seven(a: &crate::agenda::model::Agenda) -> StoredMemo {
    *a.memo(RecordingId::new(7).expect("a number"))
        .expect("memo 7")
}

/// `project_parent` is the parent's name, and the key is absent without one.
#[test]
fn a_task_in_a_sub_project_names_the_parent_and_the_key_is_absent_otherwise() {
    let a = agenda();
    let sub = value(&TaskRecord::of(&a, &task(&a, 3)));
    assert_eq!(sub["project"], "Home & Garden");
    assert_eq!(sub["project_parent"], "Work");
    for (id, what) in [(1, "a top-level project"), (2, "the Inbox")] {
        let one = value(&TaskRecord::of(&a, &task(&a, id)));
        assert!(
            one.as_object().unwrap().get("project_parent").is_none(),
            "{what}"
        );
    }
    let record = TaskRecord::of(&a, &task(&a, 3));
    round_trip(&record);
    let mut older = sub;
    older.as_object_mut().unwrap().remove("project_parent");
    let back: TaskRecord = serde_json::from_value(older).expect("a record of today reads");
    assert_eq!(back.project_parent, None);
    assert_eq!(back.project, "Home & Garden");
}

#[test]
fn a_task_is_written_in_full_with_names_not_ids() {
    let a = agenda();
    let record = TaskRecord::of(&a, &task(&a, 1));
    assert_eq!(
        value(&record),
        json!({
            "id": 1,
            "title": "Send the invoice",
            "description": "with the PDF attached",
            "done": false,
            "done_at": null,
            "due": {"date": "2026-10-23", "time": "15:00", "zone": "Europe/Berlin"},
            "date_phrase": "next Friday at three",
            "date_origin": "relative",
            "priority": 4,
            "project": "Work",
            "tags": ["urgent", "Home"],
            "reminders": [
                {"before": 30, "state": "snoozed", "until": "2026-10-14T18:01:40Z"},
                {"at": {"date": "2026-10-23", "time": "08:00", "zone": "Europe/Berlin"},
                 "state": "pending"}
            ],
            "series": {"id": 3, "rule": {"kind": "weeks", "n": 1, "weekdays": ["mon", "fri"]}},
            "source": {"kind": "page"},
            "created": "2026-10-14T17:48:20Z",
            "changed": "2026-10-14T17:49:10Z",
            "ref": "vk:42",
            "links": []
        })
    );
    round_trip(&record);
}

#[test]
fn a_plain_task_has_every_key_with_empty_values() {
    let a = agenda();
    let mut done = plain_task(9, "Bare", 1);
    done.done = true;
    done.done_at = Some(1_792_000_500);
    let v = value(&TaskRecord::from_row(&a, &done));
    assert_eq!(v["due"], Value::Null);
    assert_eq!(v["series"], Value::Null);
    assert_eq!(v["ref"], Value::Null);
    assert_eq!(v["project"], "Inbox");
    assert_eq!(v["tags"], json!([]));
    assert_eq!(v["reminders"], json!([]));
    assert_eq!(v["done"], true);
    assert_eq!(v["done_at"], "2026-10-14T17:55:00Z");
    assert_eq!(v["priority"], 0);
    assert_eq!(v["date_origin"], "unknown");
    assert_eq!(v["links"], json!([]));
    assert_eq!(v.as_object().expect("an object").len(), 18);
}

#[test]
fn the_reference_is_remote_id_and_an_empty_one_is_none() {
    let a = agenda();
    let mut row = full_task();
    assert_eq!(
        TaskRecord::from_row(&a, &row).reference.as_deref(),
        Some("vk:42")
    );
    row.remote_id.clear();
    assert_eq!(TaskRecord::from_row(&a, &row).reference, None);
    assert_eq!(
        EventRecord::of(&a, &event(&a, 1)).reference.as_deref(),
        Some("uid-9")
    );
    assert_eq!(EventRecord::of(&a, &event(&a, 2)).reference, None);
}

#[test]
fn a_project_or_tag_that_is_gone_does_not_stop_the_record() {
    let a = agenda();
    let mut row = full_task();
    row.body.project_id = 99;
    row.body.labels = vec![2, 98];
    let record = TaskRecord::from_row(&a, &row);
    assert_eq!(record.project, "Inbox");
    assert_eq!(record.tags, vec!["Home".to_owned()]);
    assert!(a.project(ProjectId::INBOX).is_some());
}

#[test]
fn a_task_a_memo_made_names_its_memo_and_the_one_a_change_closed_is_done() {
    let a = agenda();
    let made = value(&TaskRecord::of(&a, &task(&a, 3)));
    assert_eq!(made["source"], json!({"kind": "memo", "memo": 7}));
    assert_eq!(made["project"], "Home & Garden");
    let done = value(&TaskRecord::of(&a, &task(&a, 2)));
    assert_eq!(done["done"], true);
    assert_eq!(done["done_at"], "2026-10-14T17:51:40Z");
    let mut kept = plain_task(4, "Kept", 1);
    kept.source = crate::agenda::journal::SourceRow::Deleted;
    assert_eq!(
        value(&TaskRecord::from_row(&a, &kept))["source"],
        json!({"kind": "deleted"})
    );
}

#[test]
fn an_event_is_written_in_full() {
    let a = agenda();
    let record = EventRecord::of(&a, &event(&a, 1));
    assert_eq!(
        value(&record),
        json!({
            "id": 1,
            "title": "Dentist",
            "start": {"date": "2026-10-27", "time": "09:30", "zone": "Europe/Berlin"},
            "end": {"until": {"date": "2026-10-27", "time": "10:15"}},
            "all_day": false,
            "place": "Main Street 4",
            "people": ["Dr. Kim"],
            "notes": "bring the card",
            "reminders": [{"before": 60, "state": "pending"}],
            "date_phrase": "",
            "date_origin": "explicit",
            "source": {"kind": "page"},
            "created": "2026-10-14T17:46:40Z",
            "changed": "2026-10-14T17:46:40Z",
            "ref": "uid-9",
            "links": [{
                "connection": "calendar",
                "id": "dentist-9",
                "href": "/dav/nota/dentist-9.ics",
                "occurrence": null
            }]
        })
    );
    round_trip(&record);
    assert_eq!(dentist().id, 1);
}

#[test]
fn an_all_day_event_and_an_undated_one() {
    let a = agenda();
    let all_day = value(&EventRecord::of(&a, &event(&a, 3)));
    assert_eq!(all_day["all_day"], true);
    assert_eq!(
        all_day["start"],
        json!({"date": "2026-10-28", "time": null, "zone": "Europe/Berlin"})
    );
    assert_eq!(all_day["end"], json!({"minutes": 90}));
    assert_eq!(all_day["source"], json!({"kind": "memo", "memo": 7}));
    let undated = value(&EventRecord::of(&a, &event(&a, 2)));
    assert_eq!(undated["start"], Value::Null);
    assert_eq!(undated["end"], Value::Null);
    assert_eq!(undated["all_day"], false);
}

#[test]
fn a_memo_with_its_result() {
    let a = agenda();
    let record = MemoRecord::of(&a, &memo_seven(&a), facts());
    assert_eq!(
        value(&record),
        json!({
            "id": 7,
            "file": "R0000007",
            "started": "2026-10-14T17:46:40Z",
            "length_s": 95,
            "states": {"transcribe": "done", "organise": "organised"},
            "title": "Plumber and invoice",
            "summary": ["Call the plumber", "Invoice is out"],
            "tags": ["calls"],
            "people": ["Ana"],
            "projects": ["Home & Garden"],
            "tasks": [3],
            "events": [3],
            "changes": [{
                "id": "ch-1",
                "kind": "done",
                "items": [{"kind": "task", "id": 2}],
                "title": "Water the plants",
                "phrase": "the plants",
                "undone": false
            }],
            "notes": ["Cut one task: too many"],
            "model": "test-model",
            "organised_at": "2026-10-14T17:51:40Z",
            "usage": {"tx_s": 95, "in": 1200, "out": 340, "est": ["out"]},
            "audio": null
        })
    );
    round_trip(&record);
}

#[test]
fn a_recorded_memo_has_the_recording_and_nothing_else() {
    let mut facts = facts();
    facts.states = MemoStates {
        transcribe: TranscribeState::Queued,
        organise: OrganiseState::NotOrganised,
    };
    let record = MemoRecord::bare(123, facts);
    let v = value(&record);
    assert_eq!(v["file"], "R0000123");
    assert_eq!(v["title"], Value::Null);
    assert_eq!(v["summary"], json!([]));
    assert_eq!(
        v["states"],
        json!({"transcribe": "queued", "organise": "not_organised"})
    );
    assert_eq!(v["usage"], Value::Null);
    assert_eq!(v["audio"], Value::Null);
    assert!(v.get("text").is_none() && v.get("text_len").is_none() && v.get("text_cut").is_none());
    round_trip(&record);
}

#[test]
fn a_transcript_comes_whole_with_its_length() {
    let mut record = MemoRecord::bare(5, facts());
    record.set_transcript("Call Anna at three.", true);
    let v = value(&record);
    assert_eq!(v["text"], "Call Anna at three.");
    assert_eq!(v["text_len"], 19);
    assert!(v.get("text_cut").is_none());
    round_trip(&record);
}

#[test]
fn without_transcripts_only_the_length_goes() {
    let mut record = MemoRecord::bare(5, facts());
    record.set_transcript("Call Anna at three.", false);
    let v = value(&record);
    assert!(v.get("text").is_none());
    assert_eq!(v["text_len"], 19);
    assert!(v.get("text_cut").is_none());
    // Changing the switch for the same record clears an earlier text.
    record.set_transcript("x", true);
    record.set_transcript("Call Anna at three.", false);
    assert_eq!(record.text, None);
    assert!(!record.text_cut);
}

#[test]
fn a_long_transcript_is_cut_on_a_character_and_marked() {
    let max = P_OUT_TEXT_MAX.get() as usize;
    // Three bytes a character: the limit falls inside the last one that fits.
    let long = "€".repeat(max / 3 + 10);
    assert_ne!(max % 3, 0);
    let mut record = MemoRecord::bare(5, facts());
    record.set_transcript(&long, true);
    let text = record.text.as_deref().expect("a text");
    assert_eq!(text.len(), max - max % 3);
    assert!(text.chars().all(|c| c == '€'));
    assert!(record.text_cut);
    assert_eq!(record.text_len, Some(long.len() as u32));
    assert_eq!(value(&record)["text_cut"], true);
    round_trip(&record);
}

#[test]
fn a_transcript_of_exactly_the_limit_is_not_cut() {
    let max = P_OUT_TEXT_MAX.get() as usize;
    let mut record = MemoRecord::bare(5, facts());
    record.set_transcript(&"a".repeat(max), true);
    assert_eq!(record.text.as_deref().map(str::len), Some(max));
    assert!(!record.text_cut);
    record.set_transcript(&"a".repeat(max + 1), true);
    assert_eq!(record.text.as_deref().map(str::len), Some(max));
    assert!(record.text_cut);
}

#[test]
fn a_question_with_its_pending_change_and_after_it_is_settled() {
    let a = agenda();
    let q = a
        .question(QuestionId::new(1).expect("an id"))
        .expect("question 1");
    let record = QuestionRecord::of(&a, q);
    assert_eq!(
        value(&record),
        json!({
            "id": 1,
            "memo": 7,
            "text": "Which dentist?",
            "pending": {"kind": "change", "change": "done", "phrase": "the dentist", "item": null},
            "candidates": [{"kind": "task", "id": 1}, {"kind": "event", "id": 1}],
            "asked": "2026-10-14T17:51:40Z",
            "moment": "2026-10-26T07:33:20Z",
            "outcome": null,
            "change": null
        })
    );
    let note = MemoRecord::of(&a, &memo_seven(&a), facts())
        .changes
        .remove(0);
    let settled = record.settled(QuestionOutcome::Answered, Some(note));
    let v = value(&settled);
    assert_eq!(v["outcome"], "answered");
    assert_eq!(v["change"]["id"], "ch-1");
    round_trip(&settled);
}

#[test]
fn the_other_pending_kinds() {
    use crate::agenda::journal::{ItemRow, PendingRow, QuestionRow};
    let a = agenda();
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
    let v = value(&QuestionRecord::from_row(&row));
    assert_eq!(
        v["pending"],
        json!({"kind": "reminder", "change": null, "phrase": "the dentist", "item": {"kind": "event", "id": 1}})
    );
    assert_eq!(v["moment"], Value::Null);
    row.pending = PendingRow::Series {
        task: super::fixture::plain_task(0, "Water the plants", 1).body,
        rule: None,
    };
    let v = value(&QuestionRecord::from_row(&row));
    assert_eq!(
        v["pending"],
        json!({"kind": "series", "change": null, "phrase": "Water the plants", "item": null})
    );
    let _ = &a;
}

#[test]
fn a_change_of_several_items_names_them_all() {
    use crate::agenda::journal::{ChangeKindRow, ChangeRow, FieldsRow, ItemRow, MoreRow};
    let fields = FieldsRow::Done {
        done: true,
        done_at: Some(1),
    };
    let row = ChangeRow {
        id: 12,
        memo: 7,
        kind: ChangeKindRow::RescheduleEvent,
        item: ItemRow::Event(1),
        title: "Dentist".to_owned(),
        phrase: String::new(),
        before: fields.clone(),
        after: fields.clone(),
        at: 1,
        stamp: 1,
        undone: true,
        more: vec![MoreRow {
            item: ItemRow::Task(2),
            before: fields.clone(),
            after: fields,
            stamp: 1,
        }],
    };
    let v = value(&crate::outlet::wire::ChangeNote::from_row(&row));
    assert_eq!(v["id"], "ch-12");
    assert_eq!(v["kind"], "reschedule");
    assert_eq!(
        v["items"],
        json!([{"kind": "event", "id": 1}, {"kind": "task", "id": 2}])
    );
    assert_eq!(v["undone"], true);
}

#[test]
fn the_states_come_from_the_two_machines() {
    use crate::organise::queue::OrgState;
    use crate::transcribe::state::{MemoState, Reason};
    for (s, w) in [
        (MemoState::NotQueued, TranscribeState::NotQueued),
        (MemoState::Queued, TranscribeState::Queued),
        (MemoState::Working, TranscribeState::Working),
        (MemoState::Done, TranscribeState::Done),
        (MemoState::NoSpeech, TranscribeState::NoSpeech),
        (MemoState::Failed(Reason::TooLarge), TranscribeState::Failed),
    ] {
        assert_eq!(TranscribeState::from(s), w);
    }
    for (s, w) in [
        (OrgState::NotOrganised, OrganiseState::NotOrganised),
        (OrgState::Queued, OrganiseState::Queued),
        (OrgState::Working, OrganiseState::Working),
        (OrgState::Organised, OrganiseState::Organised),
    ] {
        assert_eq!(OrganiseState::from(s), w);
    }
}

#[test]
fn debug_names_the_type_and_never_a_word() {
    let a = agenda();
    let t = format!("{:?}", TaskRecord::of(&a, &task(&a, 1)));
    let m = format!("{:?}", MemoRecord::of(&a, &memo_seven(&a), facts()));
    let q = format!(
        "{:?}",
        QuestionRecord::from_row(&crate::agenda::journal::QuestionRow::of(
            &a,
            a.question(QuestionId::new(1).expect("id")).expect("q")
        ))
    );
    assert_eq!(
        (t.as_str(), m.as_str(), q.as_str()),
        ("TaskRecord", "MemoRecord", "QuestionRecord")
    );
}

#[test]
fn a_recording_over_the_audio_limit_says_so() {
    let mut record = MemoRecord::bare(5, facts());
    record.audio = Some(crate::outlet::wire::AudioNote::TooLong);
    assert_eq!(value(&record)["audio"], "too_long");
    round_trip(&record);
}

/// A link shows where the item is kept on the other side and nothing of the sync's
/// bookkeeping (the version, the epoch, the device stamp); a record from before connections existed has no key and reads.
#[test]
fn a_link_shows_the_remote_id_and_address_only_and_an_older_record_has_none() {
    let a = agenda();
    let mut row = full_task();
    row.link = Some(crate::agenda::journal::LinkRow {
        c: 2,
        e: crate::connect::Epoch::new(0x00c0_ffee).expect("an epoch"),
        id: "todo-7".to_owned(),
        v: "\"secret-looking-etag\"".to_owned(),
        ds: 1_792_000_100,
        h: String::new(),
        o: "20261023".to_owned(),
    });
    let record = TaskRecord::from_row(&a, &row);
    let v = value(&record);
    assert_eq!(
        v["links"],
        json!([{"connection": "tasks", "id": "todo-7", "href": null, "occurrence": "20261023"}])
    );
    let text = v.to_string();
    for bookkeeping in ["etag", "00c0ffee", "1792000100"] {
        assert!(!text.contains(bookkeeping), "{bookkeeping}");
    }
    round_trip(&record);
    let mut older = v;
    older.as_object_mut().unwrap().remove("links");
    let back: TaskRecord = serde_json::from_value(older).expect("an older record reads");
    assert!(back.links.is_empty());
}
