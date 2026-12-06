// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Answer recordings in the application: the recording that starts from a
//! question, the tie that is written only when the capture is over, the hidden recording, the answer
//! that joins the organise queue as the question's own and what each verdict does.

use super::org::{
    agenda_cmds, appended, appended_event, loaded, memo_read, online, org_cmds, reads, woke_with,
    UTC_NOW,
};
use super::tx::on;
use super::*;
use crate::agenda::journal::{Op, Src};
use crate::agenda::model::{
    Agenda, ChangeKind, ItemRef, MemoRecord, Origin, Pending, ProjectId, QuestionId, Source, Task,
    TaskBody, TaskId,
};
use crate::agenda::question::{ask, Ask};
use crate::organise::answer::OrgOutcome;
use crate::organise::queue::{Entry as OrgEntry, OrgKind, OrgState, StateFile};
use crate::organise::rounds::{OrgCmd, Wire};
use crate::organise::schema::{AnswerRound, Resolution};
use crate::recording::CaptureEnd;

const SAID: &str = "the call to the zebra dentist";
const QUESTION: &str = "Which dentist task?";

fn task(agenda: &mut Agenda, title: &str) -> TaskId {
    let title = agenda.add_text(title).expect("room");
    let body = TaskBody::new(title, ProjectId::INBOX);
    agenda
        .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(100)))
        .expect("room")
}

/// An organised memo 2 with a question about two dentist tasks; `answer` is the recording tied to it.
fn agenda_with_question(answer: Option<u32>) -> (Agenda, QuestionId, [TaskId; 2]) {
    let mut agenda = Agenda::new();
    let model = agenda.intern_model("gpt-test").expect("room");
    let title = agenda.add_text("A memo").expect("room");
    agenda
        .add_memo(MemoRecord {
            memo: id(2),
            title,
            summary: Default::default(),
            tags: Default::default(),
            people: Default::default(),
            projects: Default::default(),
            tasks: Default::default(),
            events: Default::default(),
            changes: Default::default(),
            notes: Default::default(),
            model,
            schema: 2,
            at: UnixSecs::new(100),
            usage: None,
        })
        .expect("room");
    let tasks = [
        task(&mut agenda, "Call the dentist"),
        task(&mut agenda, "Pay the dentist"),
    ];
    let phrase = agenda.add_text("the dentist task").expect("room");
    let candidates = tasks.map(ItemRef::Task);
    let question = ask(
        &mut agenda,
        &Ask {
            memo: id(2),
            text: QUESTION,
            pending: Pending::Change {
                kind: ChangeKind::Done,
                phrase,
                new_date: None,
                new_clock: None,
                origin: Origin::Unknown,
            },
            candidates: &candidates,
            moment: None,
        },
        Some(UnixSecs::new(200)),
    )
    .expect("room");
    if let Some(n) = answer {
        agenda.question_mut(question).expect("asked").answer = Some(id(n));
    }
    (agenda, question, tasks)
}

/// Home with three recordings and the agenda loaded, a question waiting.
fn at_rest() -> (Rig, QuestionId, [TaskId; 2]) {
    let (agenda, question, tasks) = agenda_with_question(None);
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.store(1_100, loaded(agenda));
    (rig, question, tasks)
}

fn capture_ready() -> StoreEvent {
    StoreEvent::CaptureReady {
        id: id(4),
        started_at: Some(UnixSecs::new(UTC_NOW)),
        free_bytes: 1 << 30,
    }
}

fn finished(kept: bool) -> Event {
    Event::Audio(AudioEvent::CaptureFinished {
        id: id(4),
        samples: 16_000 * 6,
        end: CaptureEnd::User,
        kept,
    })
}

fn ops(fx: &[Effect]) -> Vec<Op> {
    appended(fx).into_iter().map(|r| r.op).collect()
}

fn answer_from(rig: &mut Rig, question: QuestionId) -> Result<Vec<Effect>, AnswerRefused> {
    let mut fx = Vec::new();
    let now = rig.now;
    let sent = rig.app.answer_question(now, question, &mut fx);
    rig.effects.extend(fx.clone());
    sent.map(|()| fx)
}

/// The answer recorded as recording 4 and kept; the effects of its end.
fn recorded(rig: &mut Rig, question: QuestionId) -> Vec<Effect> {
    answer_from(rig, question).expect("started");
    rig.store(1_300, capture_ready());
    rig.audio(1_400, AudioEvent::CaptureStarted);
    rig.advance_to(5_000);
    rig.send(5_100, finished(true))
}

// --- the recording starts from a question -----------------------------------------------------

#[test]
fn a_question_starts_a_recording_that_is_not_a_memo() {
    let (mut rig, question, _) = at_rest();
    let fx = answer_from(&mut rig, question).expect("the question starts a recording");
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::RecStarting);
}

#[test]
fn nothing_starts_for_a_question_that_is_not_there_or_during_a_capture() {
    let (mut rig, question, _) = at_rest();
    let gone = QuestionId::new(99).expect("an id");
    assert_eq!(answer_from(&mut rig, gone), Err(AnswerRefused::NoQuestion));
    assert_eq!(rig.app.screen(), Screen::Home);
    answer_from(&mut rig, question).expect("started");
    assert_eq!(answer_from(&mut rig, question), Err(AnswerRefused::Busy));
}

#[test]
fn a_low_battery_or_no_card_refuses_the_capture_with_its_toast_and_no_question_is_tied() {
    let (mut rig, question, _) = at_rest();
    rig.store(1_200, StoreEvent::CardLost);
    assert!(rig.app.agenda().is_none(), "the card is gone: no agenda");
    assert_eq!(
        answer_from(&mut rig, question),
        Err(AnswerRefused::NoQuestion)
    );
}

#[test]
fn a_refused_capture_leaves_the_next_recording_an_ordinary_memo() {
    let (mut rig, question, _) = at_rest();
    answer_from(&mut rig, question).expect("started");
    rig.store(1_300, StoreEvent::CaptureRefused(CaptureRefusal::Full));
    rig.advance_to(2_000);
    rig.long(Button::A, 3_000);
    rig.store(3_300, capture_ready());
    rig.audio(3_400, AudioEvent::CaptureStarted);
    let fx = rig.send(5_100, finished(true));
    assert!(
        ops(&fx).is_empty(),
        "a recording started from Home is no answer"
    );
}

// --- the tie: after the capture, never during it ----------------------------------------------

#[test]
fn nothing_is_written_during_the_capture_and_the_tie_follows_its_end() {
    let (mut rig, question, _) = at_rest();
    answer_from(&mut rig, question).expect("started");
    rig.store(1_300, capture_ready());
    rig.audio(1_400, AudioEvent::CaptureStarted);
    let before = rig.effects.len();
    rig.advance_to(5_000);
    assert!(
        agenda_cmds(&rig.effects[before..]).is_empty(),
        "no write while it records"
    );
    let fx = rig.send(5_100, finished(true));
    assert_eq!(
        appended(&fx)[0].src,
        Some(Src::Device),
        "the tie is the device's, only the answer's result is the voice's"
    );
    let sent = ops(&fx);
    assert!(
        matches!(&sent[..], [Op::QuestionTie { id: q, answer: 4 }] if *q == question.get()),
        "{sent:?}"
    );
    assert_eq!(
        rig.app
            .agenda()
            .expect("loaded")
            .question(question)
            .map(|q| q.answer),
        Some(None),
        "memory changes only on Appended"
    );
    rig.store(5_200, appended_event(1));
    assert_eq!(
        rig.app
            .agenda()
            .expect("loaded")
            .question(question)
            .map(|q| q.answer),
        Some(Some(id(4)))
    );
}

#[test]
fn the_device_returns_to_where_the_answer_was_started_and_shows_no_processing() {
    let (mut rig, question, _) = at_rest();
    recorded(&mut rig, question);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(
        has(
            &rig.effects,
            &Effect::Audio(AudioCmd::Tone(crate::params::ToneKind::Saved))
        ),
        "kept, so confirmed"
    );
}

#[test]
fn a_too_short_answer_is_not_kept_and_is_not_tied() {
    let (mut rig, question, _) = at_rest();
    answer_from(&mut rig, question).expect("started");
    rig.store(1_300, capture_ready());
    rig.audio(1_400, AudioEvent::CaptureStarted);
    let fx = rig.send(1_900, finished(false));
    assert!(ops(&fx).is_empty());
}

#[test]
fn the_tie_waits_for_the_record_in_flight() {
    let (mut rig, question, tasks) = at_rest();
    let mut fx = Vec::new();
    rig.app
        .agenda_commit(
            UnixSecs::new(UTC_NOW),
            Src::Voice,
            Op::TaskDone {
                id: tasks[0].get(),
                done: true,
                done_at: None,
            },
            &mut fx,
        )
        .expect("sent");
    rig.effects.extend(fx);
    let fx = recorded(&mut rig, question);
    assert!(ops(&fx).is_empty(), "one record in flight at a time");
    let fx = rig.store(5_200, appended_event(1));
    assert!(
        matches!(&ops(&fx)[..], [Op::QuestionTie { answer: 4, .. }]),
        "{fx:?}"
    );
}

#[test]
fn a_tie_the_card_refuses_leaves_an_ordinary_memo_and_the_question_waiting() {
    let (mut rig, question, _) = at_rest();
    recorded(&mut rig, question);
    rig.store(
        5_150,
        StoreEvent::ListLoaded {
            ids: vec![id(4), id(3), id(2), id(1)],
        },
    );
    assert!(
        !rig.app.list().contains(id(4)),
        "hidden while its tie is on its way"
    );
    rig.store(5_200, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert!(
        rig.app.list().contains(id(4)),
        "the recording is never lost, it is a memo again"
    );
    rig.store(
        5_300,
        StoreEvent::ListLoaded {
            ids: vec![id(4), id(3), id(2), id(1)],
        },
    );
    assert!(rig.app.list().contains(id(4)), "an ordinary memo");
    let agenda = rig.app.agenda().expect("loaded");
    assert_eq!(agenda.question(question).map(|q| q.answer), Some(None));
}

#[test]
fn a_question_that_ends_before_the_tie_leaves_an_ordinary_memo() {
    let (mut rig, question, _) = at_rest();
    answer_from(&mut rig, question).expect("started");
    rig.app.drop_question(question).expect("queued");
    let fx = rig.store(1_300, capture_ready());
    assert!(matches!(&ops(&fx)[..], [Op::QuestionDrop { .. }]), "{fx:?}");
    rig.audio(1_400, AudioEvent::CaptureStarted);
    let fx = rig.send(5_100, finished(true));
    assert!(ops(&fx).is_empty(), "the drop is in flight: the tie waits");
    rig.store(
        5_150,
        StoreEvent::ListLoaded {
            ids: vec![id(4), id(3), id(2), id(1)],
        },
    );
    assert!(!rig.app.list().contains(id(4)));
    let fx = rig.store(5_200, appended_event(1));
    assert!(ops(&fx).is_empty(), "no question to tie to");
    assert!(
        rig.app.list().contains(id(4)),
        "no question holds it: it is a memo"
    );
}

// --- hidden from the memo list ------------------------------------------------------------------

#[test]
fn the_answer_is_hidden_from_the_list_before_its_tie_is_on_the_card_and_after() {
    let (mut rig, question, _) = at_rest();
    recorded(&mut rig, question);
    rig.store(
        5_150,
        StoreEvent::ListLoaded {
            ids: vec![id(4), id(3), id(2), id(1)],
        },
    );
    assert!(
        !rig.app.list().contains(id(4)),
        "hidden while its tie is on its way"
    );
    rig.store(5_200, appended_event(1));
    rig.store(
        5_300,
        StoreEvent::ListLoaded {
            ids: vec![id(4), id(3), id(2), id(1)],
        },
    );
    assert!(
        !rig.app.list().contains(id(4)),
        "the answer recording is not in the memo list"
    );
    assert_eq!(rig.app.list().len(), 3);
}

#[test]
fn the_index_hides_an_answer_until_the_agenda_is_in_memory() {
    let (agenda, _, _) = agenda_with_question(Some(4));
    let index =
        crate::agenda::index::Index::build(&agenda, UnixSecs::new(UTC_NOW), &crate::tz::UTC)
            .expect("built");
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(100, StoreEvent::Index(Some(index)));
    rig.store(
        200,
        StoreEvent::ListLoaded {
            ids: vec![id(4), id(3), id(2), id(1)],
        },
    );
    assert!(
        !rig.app.list().contains(id(4)),
        "the wake path knows it from the index"
    );
    assert_eq!(rig.app.list().len(), 3);
}

// --- the organise queue ---------------------------------------------------------------------------

fn org_entry_of(n: u32, file: StateFile) -> OrgEntry {
    OrgEntry {
        id: id(n),
        file,
        has_transcript: true,
    }
}

/// A session for the answer recording 4 of the question: agenda loaded, transcript read, request out.
fn requested() -> (Rig, QuestionId, [TaskId; 2], Vec<Effect>) {
    let (mut rig, _) = woke_with(&[4]);
    online(&mut rig);
    let (agenda, question, tasks) = agenda_with_question(Some(4));
    rig.store(4_100, loaded(agenda));
    assert_eq!(
        rig.app.org().kind(id(4)),
        OrgKind::Answer(question),
        "the recording enters the queue as the question's answer"
    );
    let fx = rig.store(4_150, memo_read(4, Some(SAID)));
    (rig, question, tasks, fx)
}

fn verdict(job: u32, round: AnswerRound) -> Event {
    Event::Org(OrgEvent::Answer {
        job: id(job),
        round: 1,
        reply: Box::new(OrgReply::Answer(OrgOutcome::Answer(round))),
        usage: crate::usage::Usage::ZERO,
    })
}

fn resolution(resolution: Resolution, matched: Option<i64>, question: Option<&str>) -> AnswerRound {
    AnswerRound {
        resolution,
        matches: matched.into_iter().collect(),
        new_date: None,
        new_time: None,
        question: question.map(str::to_owned),
    }
}

#[test]
fn an_answer_with_a_transcript_is_started_as_an_answer_with_its_question_as_context() {
    let (rig, _, _, fx) = requested();
    assert_eq!(
        reads(&rig.effects),
        [id(4)],
        "its transcript is read by the store"
    );
    let sent = org_cmds(&fx);
    let [OrgCmd::Send {
        job, wire, body, ..
    }] = &sent[..]
    else {
        panic!("one request: {fx:?}");
    };
    assert_eq!((*job, *wire), (id(4), Wire::Answer));
    let text = String::from_utf8_lossy(body);
    assert!(text.contains(QUESTION) && text.contains(SAID));
    assert!(
        text.contains("Call the dentist") && text.contains("Pay the dentist"),
        "the question's candidates, numbered"
    );
    assert!(
        !format!("{fx:?}").contains("zebra"),
        "the candidates' words are not in a printed effect"
    );
}

#[test]
fn an_answer_whose_tie_is_not_on_the_card_yet_is_not_started_as_a_memo() {
    let (mut rig, question, _) = {
        let (mut rig, _) = woke_with(&[4]);
        online(&mut rig);
        let (agenda, question, tasks) = agenda_with_question(None);
        rig.app.answer_kept(id(4), question);
        let fx = rig.store(4_100, loaded(agenda));
        assert!(
            reads(&fx).is_empty(),
            "queued, transcribed and not yet an answer: nothing is read"
        );
        (rig, question, tasks)
    };
    assert!(
        matches!(&ops(&rig.effects)[..], [Op::QuestionTie { answer: 4, .. }]),
        "the tie is on its way"
    );
    let fx = rig.store(4_200, appended_event(1));
    assert_eq!(rig.app.org().kind(id(4)), OrgKind::Answer(question));
    assert_eq!(reads(&fx), [id(4)], "started once the tie is applied");
}

#[test]
fn the_answer_that_names_a_candidate_applies_the_change_and_ends_the_question_and_the_recording() {
    let (mut rig, question, tasks, _) = requested();
    let fx = rig.send(
        6_000,
        verdict(4, resolution(Resolution::Resolve, Some(1), None)),
    );
    let sent = ops(&fx);
    assert_eq!(appended(&fx)[0].src, Some(Src::Voice), "a spoken answer");
    assert!(
        matches!(&sent[..], [Op::QuestionAnswer { id: q, outcome }]
            if *q == question.get() && outcome.changes.len() == 1),
        "{sent:?}"
    );
    assert!(
        rig.app
            .agenda()
            .expect("loaded")
            .question(question)
            .is_some(),
        "memory changes only on Appended"
    );
    let fx = rig.store(6_100, appended_event(1));
    let agenda = rig.app.agenda().expect("loaded");
    assert!(
        agenda.task(tasks[0]).expect("task").done,
        "the answered task is done"
    );
    assert!(!agenda.task(tasks[1]).expect("task").done);
    assert!(agenda.question(question).is_none());
    let cmds = agenda_cmds(&fx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, AgendaStore::WriteResult(m, _) if *m == id(2))),
        "the question's memo has its open copy written again: {cmds:?}"
    );
    assert!(
        has(&fx, &Effect::Store(StoreCmd::Delete(id(4)))),
        "the answer recording goes with its question"
    );
    assert_eq!(rig.app.org().state(id(4)), OrgState::NotOrganised);
    assert!(rig.app.organiser().in_flight() == 0 && !rig.app.organiser().busy());
}

#[test]
fn never_mind_drops_the_question_and_deletes_the_recording() {
    let (mut rig, question, tasks, _) = requested();
    let fx = rig.send(6_000, verdict(4, resolution(Resolution::Drop, None, None)));
    assert!(matches!(&ops(&fx)[..], [Op::QuestionDrop { .. }]));
    assert_eq!(appended(&fx)[0].src, Some(Src::Voice), "said, not pressed");
    let fx = rig.store(6_100, appended_event(1));
    let agenda = rig.app.agenda().expect("loaded");
    assert!(agenda.question(question).is_none());
    assert!(!agenda.task(tasks[0]).expect("task").done, "never applied");
    assert!(has(&fx, &Effect::Store(StoreCmd::Delete(id(4)))));
}

#[test]
fn an_answer_still_unclear_replaces_the_question_by_one_follow_up_and_the_recording_goes() {
    let (mut rig, question, _, _) = requested();
    let round = resolution(Resolution::Unclear, None, Some("The call or the payment?"));
    let fx = rig.send(6_000, verdict(4, round));
    assert!(
        matches!(&ops(&fx)[..], [Op::QuestionAnswer { outcome, .. }] if outcome.questions.len() == 1)
    );
    let fx = rig.store(6_100, appended_event(1));
    let agenda = rig.app.agenda().expect("loaded");
    assert!(agenda.question(question).is_none());
    let follow: Vec<_> = agenda.questions().collect();
    assert_eq!(follow.len(), 1);
    assert_eq!(agenda.text(follow[0].text), "The call or the payment?");
    assert_eq!(follow[0].answer, None);
    assert!(has(&fx, &Effect::Store(StoreCmd::Delete(id(4)))));
}

#[test]
fn a_card_that_refuses_the_answers_record_keeps_the_question_and_the_answer_queued() {
    let (mut rig, question, tasks, _) = requested();
    rig.send(
        6_000,
        verdict(4, resolution(Resolution::Resolve, Some(1), None)),
    );
    rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Append));
    let agenda = rig.app.agenda().expect("loaded");
    assert!(agenda.question(question).is_some(), "nothing was kept");
    assert!(!agenda.task(tasks[0]).expect("task").done);
    assert_eq!(rig.app.org().state(id(4)), OrgState::Queued);
    assert_eq!(rig.app.org().kind(id(4)), OrgKind::Answer(question));
}

#[test]
fn a_reply_that_cannot_be_read_is_a_bad_answer_and_changes_nothing() {
    let (mut rig, question, _, _) = requested();
    // `resolve` names no candidate for a change question: inconsistent
    let fx = rig.send(
        6_000,
        verdict(4, resolution(Resolution::Resolve, None, None)),
    );
    assert!(ops(&fx).is_empty());
    assert!(rig
        .app
        .agenda()
        .expect("loaded")
        .question(question)
        .is_some());
}

/// Home with three recordings, the transcription on and the agenda still being loaded.
fn loading() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    assert!(matches!(rig.app.agenda_state(), AgendaState::Loading(_)));
    rig
}

#[test]
fn an_answer_with_a_transcript_and_no_state_joins_the_queue_when_organising_is_on() {
    let mut rig = loading();
    let (agenda, question, _) = agenda_with_question(Some(4));
    rig.store(
        1_200,
        StoreEvent::OrgStates(vec![org_entry_of(4, StateFile::Absent)]),
    );
    let fx = rig.store(1_300, loaded(agenda));
    assert_eq!(rig.app.org().kind(id(4)), OrgKind::Answer(question));
    assert_eq!(rig.app.org().state(id(4)), OrgState::Queued);
    assert!(
        agenda_cmds(&fx)
            .iter()
            .any(|c| matches!(c, AgendaStore::MarkOrg { id: marked, .. } if *marked == id(4))),
        "its state line is written like a memo's: {fx:?}"
    );
}

#[test]
fn with_organise_off_an_answer_is_not_queued_and_nothing_is_sent() {
    let mut rig = loading();
    rig.app.set_organise(false);
    let (agenda, _, _) = agenda_with_question(Some(4));
    rig.store(
        1_200,
        StoreEvent::OrgStates(vec![org_entry_of(4, StateFile::Absent)]),
    );
    rig.store(1_300, loaded(agenda));
    assert_eq!(
        rig.app.org().state(id(4)),
        OrgState::NotOrganised,
        "nothing is queued, so nothing is sent"
    );
}

#[test]
fn a_transcript_stored_after_the_tie_enqueues_the_recording_as_the_answer() {
    let mut rig = loading();
    rig.store(
        1_200,
        StoreEvent::OrgStates(vec![org_entry_of(4, StateFile::Absent)]),
    );
    let (agenda, question, _) = agenda_with_question(Some(4));
    rig.store(1_300, loaded(agenda));
    rig.store(1_400, StoreEvent::TranscriptWritten(id(4)));
    assert_eq!(rig.app.org().kind(id(4)), OrgKind::Answer(question));
}

// --- playing the answer ---------------------------------------------------------------------------------

#[test]
fn play_opens_the_answer_recording_plays_it_and_stays_on_the_screen_it_came_from() {
    let (agenda, question, _) = agenda_with_question(Some(4));
    let mut rig = Rig::with_list(4, 1_000);
    rig.store(1_100, loaded(agenda));
    let mut fx = Vec::new();
    let now = rig.now;
    rig.app
        .play_answer(now, question, &mut fx)
        .expect("the answer plays");
    assert!(has(&fx, &Effect::Store(StoreCmd::OpenPlayback(id(4)))));
    assert_eq!(rig.app.screen(), Screen::PlayStarting);
    let fx = rig.store(
        1_300,
        StoreEvent::PlaybackReady {
            id: id(4),
            duration_secs: 6,
        },
    );
    assert!(has(
        &fx,
        &Effect::Audio(AudioCmd::StartPlayback {
            id: id(4),
            volume: rig.app.volume(),
        })
    ));
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "no memo detail for an answer"
    );
    rig.audio(1_400, AudioEvent::PlaybackStarted);
    rig.audio(7_400, AudioEvent::PlaybackEnded);
}

#[test]
fn play_has_nothing_to_play_before_an_answer_is_tied() {
    let (mut rig, question, _) = at_rest();
    let mut fx = Vec::new();
    let now = rig.now;
    assert_eq!(
        rig.app.play_answer(now, question, &mut fx),
        Err(AnswerRefused::NoAnswer)
    );
    assert!(fx.is_empty());
}

#[test]
fn a_playback_the_store_cannot_open_toasts_and_forgets_the_request() {
    let (agenda, question, _) = agenda_with_question(Some(4));
    let mut rig = Rig::with_list(4, 1_000);
    rig.store(1_100, loaded(agenda));
    let mut fx = Vec::new();
    let now = rig.now;
    rig.app.play_answer(now, question, &mut fx).expect("opened");
    rig.store(1_300, StoreEvent::PlaybackFailed);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(
        matches!(rig.app.toast(), Some(crate::view::ToastKind::CannotPlay)),
        "{:?}",
        rig.app.toast()
    );
}

#[test]
fn a_failed_answer_stays_failed_and_is_not_queued_again() {
    let mut rig = loading();
    let (agenda, _, _) = agenda_with_question(Some(4));
    let failed = StateFile::Failed(crate::organise::answer::OrgReason::Refused);
    rig.store(1_200, StoreEvent::OrgStates(vec![org_entry_of(4, failed)]));
    let fx = rig.store(1_300, loaded(agenda));
    assert_eq!(
        rig.app.org().state(id(4)),
        OrgState::Failed(crate::organise::answer::OrgReason::Refused)
    );
    assert!(
        agenda_cmds(&fx)
            .iter()
            .all(|c| !matches!(c, AgendaStore::MarkOrg { .. })),
        "the user answers again; the failed one is not retried by itself: {fx:?}"
    );
}

#[test]
fn nothing_plays_while_a_capture_runs() {
    let (agenda, question, _) = agenda_with_question(Some(4));
    let mut rig = Rig::with_list(4, 1_000);
    rig.store(1_100, loaded(agenda));
    rig.long(Button::A, 1_500);
    assert_eq!(rig.app.screen(), Screen::RecStarting);
    let mut fx = Vec::new();
    let now = rig.now;
    assert_eq!(
        rig.app.play_answer(now, question, &mut fx),
        Err(AnswerRefused::Busy)
    );
    assert!(fx.is_empty());
}
