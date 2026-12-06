// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo's own events and **Send existing data**.

use serde_json::json;

use super::{conforms, data, fresh, row, shape, Library, Rig, NOW};
use crate::outlet::derive::{
    memo_deleted, memo_organised, memo_recorded, memo_transcribed, snapshot, snapshot_item,
};
use crate::outlet::wire::{
    ItemKind, ItemRef, MemoFacts, MemoStates, Operation, OrganiseState, Source, TranscribeState,
};
use crate::time::UnixSecs;

fn facts(transcribe: TranscribeState, organise: OrganiseState) -> MemoFacts {
    MemoFacts {
        started: Some(UnixSecs::new(1_792_000_000)),
        length_s: Some(95),
        states: MemoStates {
            transcribe,
            organise,
        },
    }
}

#[test]
fn a_recording_kept_is_memo_recorded_from_the_device_with_its_facts_only() {
    let rig = Rig::new();
    let f = facts(TranscribeState::Queued, OrganiseState::NotOrganised);
    let d = memo_recorded(&rig.ctx(), UnixSecs::new(NOW), 12, f).expect("on");
    conforms(std::slice::from_ref(&d));
    assert_eq!((d.jseq, d.fill_text), (None, None));
    assert_eq!(d.event.source, Source::Device);
    let m = data(&d.event);
    assert_eq!(m["id"], 12);
    assert_eq!(m["file"], "R0000012");
    assert_eq!(m["length_s"], 95);
    assert_eq!(
        m["states"],
        json!({"transcribe": "queued", "organise": "not_organised"})
    );
    assert_eq!(m["title"], json!(null));
    assert!(m.get("text_len").is_none() && m.get("text").is_none());
}

#[test]
fn a_recording_over_the_audio_limit_says_too_long_only_where_audio_is_sent() {
    use crate::outlet::derive::AudioPlan;
    use crate::params::P_OUT_AUDIO_MAX;
    let limit = u32::try_from(P_OUT_AUDIO_MAX.get() / 1000).unwrap();
    let mut rig = Rig::new();
    rig.audio = true;
    let plan = |rig: &Rig, secs| rig.ctx().audio_plan(Some(secs));
    assert_eq!(plan(&rig, 95), AudioPlan::Send);
    assert_eq!(
        plan(&rig, limit),
        AudioPlan::Send,
        "exactly the limit is sent"
    );
    assert_eq!(plan(&rig, limit + 1), AudioPlan::TooLong);
    assert_eq!(
        rig.ctx().audio_plan(None),
        AudioPlan::Send,
        "no length known"
    );
    for secs in [limit, limit + 1] {
        let mut f = facts(TranscribeState::Queued, OrganiseState::NotOrganised);
        f.length_s = Some(secs);
        let d = memo_recorded(&rig.ctx(), UnixSecs::new(NOW), 12, f).expect("on");
        conforms(std::slice::from_ref(&d));
        let said = data(&d.event)["audio"].clone();
        assert_eq!(
            said,
            if secs > limit {
                json!("too_long")
            } else {
                json!(null)
            }
        );
    }
    rig.audio = false;
    assert_eq!(
        plan(&rig, limit + 1),
        AudioPlan::Off,
        "nothing is said with the switch off"
    );
    let mut f = facts(TranscribeState::Queued, OrganiseState::NotOrganised);
    f.length_s = Some(limit + 1);
    let d = memo_recorded(&rig.ctx(), UnixSecs::new(NOW), 12, f).expect("on");
    assert_eq!(data(&d.event)["audio"], json!(null));
}

#[test]
fn a_transcript_stored_is_memo_transcribed_with_its_length_and_a_place_for_its_words() {
    let rig = Rig::new();
    let f = facts(TranscribeState::Done, OrganiseState::Queued);
    let d = memo_transcribed(&rig.ctx(), UnixSecs::new(NOW), 12, f, 4321).expect("on");
    conforms(std::slice::from_ref(&d));
    assert_eq!(d.fill_text, Some(12));
    let m = data(&d.event);
    assert_eq!(m["text_len"], 4321);
    assert!(
        m.get("text").is_none(),
        "the words are put in when the body is built"
    );
    assert_eq!(m["states"]["transcribe"], "done");
}

#[test]
fn include_transcripts_off_leaves_the_length_and_no_place_for_the_words() {
    let mut rig = Rig::new();
    rig.transcripts = false;
    let f = facts(TranscribeState::Done, OrganiseState::Queued);
    let d = memo_transcribed(&rig.ctx(), UnixSecs::new(NOW), 12, f, 4321).expect("on");
    assert_eq!(d.fill_text, None);
    assert_eq!(data(&d.event)["text_len"], 4321);

    let (_, a) = fresh();
    let d = memo_organised(&rig.ctx(), UnixSecs::new(NOW), Source::Device, &a, 7).expect("on");
    assert_eq!(d.fill_text, None);
    assert_eq!(data(&d.event)["text_len"], 1200);
}

#[test]
fn a_memo_organised_has_its_result_and_its_transcript_only_where_there_is_one() {
    let mut rig = Rig::new();
    let (_, a) = fresh();
    let d = memo_organised(&rig.ctx(), UnixSecs::new(NOW), Source::Device, &a, 7).expect("on");
    conforms(std::slice::from_ref(&d));
    assert_eq!(d.fill_text, Some(7));
    let m = data(&d.event);
    assert_eq!(
        (&m["title"], &m["text_len"]),
        (&json!("Plumber and invoice"), &json!(1200))
    );

    rig.library = Library { transcript: None };
    let d = memo_organised(&rig.ctx(), UnixSecs::new(NOW), Source::Device, &a, 7).expect("on");
    assert_eq!(d.fill_text, None);
    assert!(data(&d.event).get("text_len").is_none());

    assert!(memo_organised(&rig.ctx(), UnixSecs::new(NOW), Source::Device, &a, 99).is_none());
}

#[test]
fn a_memo_deleted_is_the_bare_id_from_the_source_that_deleted_it() {
    let rig = Rig::new();
    let d = memo_deleted(&rig.ctx(), UnixSecs::new(NOW), Source::Page, 8).expect("on");
    conforms(std::slice::from_ref(&d));
    assert_eq!((d.event.source, d.jseq), (Source::Page, None));
    assert_eq!(data(&d.event)["id"], 8);
    assert_eq!(data(&d.event)["states"]["transcribe"], "not_queued");
}

#[test]
fn send_existing_data_is_a_snapshot_per_open_task_then_per_event_in_slices() {
    let (rig, a) = fresh();
    let all = snapshot(&rig.ctx(), UnixSecs::new(NOW), &a, 0, 100);
    conforms(&all);
    // task 2 is done and is not sent
    assert_eq!(
        shape(&all),
        vec![
            row("task.changed", 1, Some(Operation::Snapshot), None),
            row("task.changed", 3, Some(Operation::Snapshot), None),
            row("event.changed", 1, Some(Operation::Snapshot), None),
            row("event.changed", 2, Some(Operation::Snapshot), None),
            row("event.changed", 3, Some(Operation::Snapshot), None),
        ]
    );
    assert!(all
        .iter()
        .all(|d| d.jseq.is_none() && d.event.source == Source::Device));

    let mut sliced = snapshot(&rig.ctx(), UnixSecs::new(NOW), &a, 0, 2);
    sliced.extend(snapshot(&rig.ctx(), UnixSecs::new(NOW), &a, 2, 2));
    sliced.extend(snapshot(&rig.ctx(), UnixSecs::new(NOW), &a, 4, 2));
    assert_eq!(shape(&sliced), shape(&all));
}

#[test]
fn the_answer_to_a_stale_command_is_a_snapshot_of_the_item_naming_the_command() {
    let (rig, a) = fresh();
    let item = ItemRef {
        kind: ItemKind::Task,
        id: 2,
    };
    let d = snapshot_item(
        &rig.ctx(),
        UnixSecs::new(NOW),
        Source::Outlet,
        Some("b-18/2"),
        &a,
        item,
    )
    .expect("the task is there");
    conforms(std::slice::from_ref(&d));
    assert_eq!(d.event.command.as_deref(), Some("b-18/2"));
    assert_eq!(d.event.op, Some(Operation::Snapshot));
    let gone = ItemRef {
        kind: ItemKind::Task,
        id: 50,
    };
    assert!(snapshot_item(
        &rig.ctx(),
        UnixSecs::new(NOW),
        Source::Outlet,
        None,
        &a,
        gone
    )
    .is_none());
}
