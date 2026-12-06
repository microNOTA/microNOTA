// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Edits, undo, drop, `YES`, organise and the delete of an organised memo in the application: a request is answered after `Appended`, never before, and
//! nothing changes in memory until the card has the record.

use super::tx::on;
use super::*;
use crate::agenda::change::{apply as change_apply, Change};
use crate::agenda::edit::{Edit, EventForm, Rejected, TaskForm};
use crate::agenda::journal::{EndRow, Op, Record, Src};
use crate::agenda::model::{
    Agenda, ChangeId, ChangeKind, DayWord, Event as AgendaEvent, ItemRef, MemoRecord, Origin,
    Pending, ProjectId, QuestionId, Source, Task, TaskBody, TaskId, When,
};
use crate::agenda::question::{ask, Ask};
use crate::date::CivilDate;
use crate::nav::DialogKind;
use crate::organise::queue::{Entry as OrgEntry, OrgState, StateFile as OrgFile};
use crate::settings::{Invalid, SettingsChange};
use crate::web::{Ticket, WebEvent, WebReply};

const NOW: i64 = 1_790_000_000;

fn ts(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

fn form() -> TaskForm {
    TaskForm {
        title: "Water the cactus".into(),
        description: String::new(),
        project: ProjectId::INBOX.get(),
        tags: Vec::new(),
        priority: 1,
        due_date: None,
        due_time: None,
        reminders: Vec::new(),
        done: false,
    }
}

fn event_form() -> EventForm {
    EventForm {
        title: "Dinner".into(),
        start_date: Some("2026-11-04".into()),
        start_time: Some("19:00".into()),
        end: EndRow::Point,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    }
}

fn memo_record(a: &mut Agenda, n: u32) -> RecordingId {
    let model = a.intern_model("gpt-test").unwrap();
    let record = MemoRecord {
        memo: id(n),
        title: a.add_text("A memo").unwrap(),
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
        at: ts(1_000),
        usage: None,
    };
    a.add_memo(record).unwrap();
    id(n)
}

fn task_of(a: &mut Agenda, title: &str, source: Source) -> TaskId {
    let title = a.add_text(title).unwrap();
    a.add_task(|id| {
        Task::new(
            id,
            TaskBody::new(title, ProjectId::INBOX),
            source,
            ts(1_000),
        )
    })
    .unwrap()
}

/// Memo 3 is organised and made one task and one event.
fn organised(a: &mut Agenda) {
    let memo = memo_record(a, 3);
    task_of(a, "made by the memo", Source::Memo(memo));
    let title = a.add_text("meeting").unwrap();
    a.add_event(|id| AgendaEvent::new(id, title, Source::Memo(memo), ts(1_000)))
        .unwrap();
}

fn loaded_event(agenda: Agenda) -> StoreEvent {
    StoreEvent::AgendaLoaded {
        agenda: LoadedAgenda::new(agenda),
        seq: 0,
        journal_len: 0,
    }
}

/// The memo list of three, the agenda loaded; the clock is set.
fn rig_with(build: impl FnOnce(&mut Agenda)) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(ts(NOW)));
    rig.start(0);
    rig.load(1_000, 3);
    rig.long(Button::B, 1_100);
    rig.long(Button::B, 2_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let mut agenda = Agenda::new();
    build(&mut agenda);
    rig.store(3_000, loaded_event(agenda));
    assert!(rig.app.agenda().is_some(), "the agenda is in memory");
    rig
}

fn later(rig: &Rig) -> u64 {
    rig.now.get() + 300
}

fn appended_event(seq: u64) -> StoreEvent {
    StoreEvent::Appended {
        seq,
        journal_len: 100,
    }
}

fn records(fx: &[Effect]) -> Vec<Record> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(AgendaStore::Append(record))) => {
                Some((**record).clone())
            }
            _ => None,
        })
        .collect()
}

fn replies(fx: &[Effect]) -> Vec<(Ticket, WebReply)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::WebReply(ticket, reply) => Some((*ticket, *reply)),
            _ => None,
        })
        .collect()
}

fn deleted(fx: &[Effect]) -> Vec<RecordingId> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Delete(id)) => Some(*id),
            _ => None,
        })
        .collect()
}

fn web(rig: &mut Rig, event: WebEvent) -> Vec<Effect> {
    let t = later(rig);
    rig.send(t, Event::Web(event))
}

fn on_card(rig: &mut Rig, seq: u64) -> Vec<Effect> {
    let t = later(rig);
    rig.store(t, appended_event(seq))
}

// --- a page edit -------------------------------------------------------------------------------

#[test]
fn a_new_task_is_answered_and_stored_only_after_the_card_has_the_record() {
    let mut rig = rig_with(|_| {});
    let fx = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::NewTask(form())),
        },
    );
    let sent = records(&fx);
    assert!(matches!(
        sent[..],
        [Record {
            seq: 1,
            op: Op::TaskSet { .. },
            ..
        }]
    ));
    assert_eq!(
        (sent[0].src, sent[0].cmd.as_deref()),
        (Some(Src::Page), None)
    );
    assert!(replies(&fx).is_empty(), "saved means on the card");
    assert_eq!(rig.app.agenda().unwrap().tasks().len(), 0);
    let fx = on_card(&mut rig, 1);
    assert_eq!(replies(&fx), [(ticket(1), WebReply::SavedAs(1))]);
    assert_eq!(rig.app.agenda().unwrap().tasks().len(), 1);
}

#[test]
fn a_failed_append_answers_failed_and_changes_nothing() {
    let mut rig = rig_with(|_| {});
    web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::NewTask(form())),
        },
    );
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Failed)]);
    assert_eq!(rig.app.agenda().unwrap().tasks().len(), 0);
}

#[test]
fn an_invalid_field_is_named_and_nothing_is_sent() {
    let mut rig = rig_with(|_| {});
    let bad = TaskForm {
        priority: 9,
        ..form()
    };
    let fx = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(2),
            edit: Box::new(Edit::NewTask(bad)),
        },
    );
    assert_eq!(
        replies(&fx),
        [(ticket(2), WebReply::Invalid(Invalid::PriorityRange))]
    );
    assert!(records(&fx).is_empty());
}

#[test]
fn an_edit_with_a_stale_stamp_is_refused_with_changed_since() {
    let mut rig = rig_with(|a| {
        task_of(a, "old", Source::Page);
    });
    let id = TaskId::new(1).unwrap();
    let edit = Edit::Task {
        id,
        seen: ts(5),
        form: form(),
    };
    let fx = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(3),
            edit: Box::new(edit),
        },
    );
    assert_eq!(
        replies(&fx),
        [(ticket(3), WebReply::ChangedSince)],
        "a stale edit is refused"
    );
    assert!(records(&fx).is_empty());
    let edit = Edit::Task {
        id: TaskId::new(9).unwrap(),
        seen: ts(5),
        form: form(),
    };
    let fx = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(4),
            edit: Box::new(edit),
        },
    );
    assert_eq!(replies(&fx), [(ticket(4), WebReply::AlreadyGone)]);
}

#[test]
fn edits_wait_for_the_record_in_flight_and_each_is_planned_against_what_the_card_has() {
    let mut rig = rig_with(|_| {});
    let first = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::NewTask(form())),
        },
    );
    let second = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(2),
            edit: Box::new(Edit::NewEvent(event_form())),
        },
    );
    assert_eq!(records(&first).len(), 1);
    assert!(
        records(&second).is_empty(),
        "one record in flight at a time"
    );
    let fx = on_card(&mut rig, 1);
    assert_eq!(replies(&fx), [(ticket(1), WebReply::SavedAs(1))]);
    assert!(
        matches!(
            records(&fx)[..],
            [Record {
                seq: 2,
                op: Op::EventSet { .. },
                ..
            }]
        ),
        "the next goes out right after the first is applied"
    );
    let fx = on_card(&mut rig, 2);
    assert_eq!(replies(&fx), [(ticket(2), WebReply::SavedAs(1))]);
    assert_eq!(rig.app.agenda().unwrap().events().len(), 1);
}

#[test]
fn an_edit_that_arrives_before_the_agenda_waits_for_it() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.load(1_000, 3);
    assert!(matches!(rig.app.agenda_state(), AgendaState::Loading(_)));
    let fx = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::NewTask(form())),
        },
    );
    assert!(records(&fx).is_empty() && replies(&fx).is_empty());
    let t = later(&rig);
    let fx = rig.store(t, loaded_event(Agenda::new()));
    assert_eq!(records(&fx).len(), 1, "the load released it");
}

#[test]
fn a_failed_load_answers_the_waiting_edit_as_failed() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.load(1_000, 3);
    web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::NewTask(form())),
        },
    );
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::AgendaFailed(AgendaFailure::Load));
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Failed)]);
}

#[test]
fn the_device_marks_a_task_done_and_open_through_the_same_record() {
    let mut rig = rig_with(|a| {
        task_of(a, "pay the bill", Source::Page);
    });
    let id = TaskId::new(1).unwrap();
    rig.app.edit_task_done(id, true).expect("allowed");
    let t = later(&rig);
    let fx = rig.send(t, Event::Tick);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::TaskDone { done: true, .. },
            src: Some(Src::Device),
            ..
        }]
    ));
    on_card(&mut rig, 1);
    assert!(rig.app.agenda().unwrap().task(id).unwrap().done);
    assert_eq!(
        rig.app.edit_task_done(id, true),
        Err(Rejected::Unchanged),
        "a repeat is refused at once"
    );
    assert_eq!(
        rig.app.edit_task_done(TaskId::new(5).unwrap(), true),
        Err(Rejected::Gone)
    );
}

// --- undo -----------------------------------------------------------------------------------

fn with_change(a: &mut Agenda) {
    let memo = memo_record(a, 3);
    let task = task_of(a, "dentist", Source::Page);
    let zone = a.intern_zone("UTC").unwrap();
    let phrase = a.add_text("the dentist").unwrap();
    let change = Change {
        kind: ChangeKind::Done,
        item: ItemRef::Task(task),
        memo,
        phrase,
        new_date: None,
        new_clock: None,
        zone,
    };
    change_apply(a, &change, Some(ts(2_000))).unwrap();
}

#[test]
fn an_undo_restores_the_item_when_the_card_has_it() {
    let mut rig = rig_with(with_change);
    let change = ChangeId::new(1).unwrap();
    assert_eq!(rig.app.undo_change(change, false), Ok(()));
    let t = later(&rig);
    let fx = rig.send(t, Event::Tick);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::ChangeUndo { id: 1 },
            ..
        }]
    ));
    assert!(
        rig.app
            .agenda()
            .unwrap()
            .task(TaskId::new(1).unwrap())
            .unwrap()
            .done
    );
    let fx = on_card(&mut rig, 1);
    assert!(
        !rig.app
            .agenda()
            .unwrap()
            .task(TaskId::new(1).unwrap())
            .unwrap()
            .done
    );
    assert!(
        fx.iter().any(|e| matches!(
            e,
            Effect::Store(StoreCmd::Agenda(AgendaStore::WriteResult(memo, _))) if *memo == id(3)
        )),
        "the memo's open copy follows"
    );
}

#[test]
fn an_undo_of_an_item_edited_since_asks_first_on_the_device_and_on_the_page() {
    let mut rig = rig_with(with_change);
    let task = TaskId::new(1).unwrap();
    let seen = rig.app.agenda().unwrap().task(task).unwrap().changed;
    let edit = Edit::Task {
        id: task,
        seen,
        form: TaskForm {
            title: "Edited".into(),
            done: true,
            ..form()
        },
    };
    web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(edit),
        },
    );
    on_card(&mut rig, 1);
    let change = ChangeId::new(1).unwrap();
    assert_eq!(
        rig.app.undo_change(change, false),
        Err(Rejected::ChangedSince),
        "the device asks: Changed since. Undo anyway?"
    );
    let fx = web(
        &mut rig,
        WebEvent::Undo {
            ticket: ticket(2),
            change,
            anyway: false,
        },
    );
    assert_eq!(replies(&fx), [(ticket(2), WebReply::ChangedSince)]);
    let fx = web(
        &mut rig,
        WebEvent::Undo {
            ticket: ticket(3),
            change,
            anyway: true,
        },
    );
    assert_eq!(records(&fx).len(), 1);
    let fx = on_card(&mut rig, 2);
    assert_eq!(replies(&fx), [(ticket(3), WebReply::Saved)]);
}

// --- questions --------------------------------------------------------------------------------

fn with_question(a: &mut Agenda) {
    let memo = memo_record(a, 3);
    let task = task_of(a, "dentist", Source::Page);
    let phrase = a.add_text("the dentist").unwrap();
    let pending = Pending::Change {
        kind: ChangeKind::Done,
        phrase,
        new_date: None,
        new_clock: None,
        origin: Origin::Unknown,
    };
    let candidates = [ItemRef::Task(task)];
    let new = Ask {
        memo,
        text: "Which?",
        pending,
        candidates: &candidates,
        moment: None,
    };
    let q = ask(a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(id(2));
}

#[test]
fn a_page_delete_of_an_answer_recording_is_already_gone_and_deletes_nothing() {
    let mut rig = rig_with(with_question);
    assert_eq!(rig.app.answer_recordings(), [id(2)]);
    let fx = web(
        &mut rig,
        WebEvent::DeleteRequested {
            ticket: ticket(1),
            id: id(2),
        },
    );
    assert_eq!(replies(&fx), [(ticket(1), WebReply::AlreadyGone)]);
    assert!(
        deleted(&fx).is_empty(),
        "nothing is deleted for a memo that is gone"
    );
}

#[test]
fn a_dropped_question_deletes_its_answer_recording_after_the_record_and_nobody_waits_for_it() {
    let mut rig = rig_with(with_question);
    let q = QuestionId::new(1).unwrap();
    let fx = web(
        &mut rig,
        WebEvent::DropQuestion {
            ticket: ticket(1),
            question: q,
        },
    );
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::QuestionDrop { .. },
            ..
        }]
    ));
    assert!(deleted(&fx).is_empty(), "the card has the record first");
    let fx = on_card(&mut rig, 1);
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    assert_eq!(
        deleted(&fx),
        [id(2)],
        "the answer recording goes with its question"
    );
    assert!(rig.app.agenda().unwrap().question(q).is_none());
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::Deleted(id(2)));
    assert!(replies(&fx).is_empty(), "a quiet delete answers no ticket");
}

#[test]
fn yes_applies_the_one_candidates_change_and_the_device_can_drop_too() {
    let mut rig = rig_with(with_question);
    let q = QuestionId::new(1).unwrap();
    let fx = web(
        &mut rig,
        WebEvent::Yes {
            ticket: ticket(1),
            question: q,
        },
    );
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::QuestionYes { .. },
            src: Some(Src::Page),
            ..
        }]
    ));
    let fx = on_card(&mut rig, 1);
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    assert!(
        rig.app
            .agenda()
            .unwrap()
            .task(TaskId::new(1).unwrap())
            .unwrap()
            .done
    );

    let mut rig = rig_with(with_question);
    assert_eq!(rig.app.drop_question(q), Ok(()));
    let t = later(&rig);
    let fx = rig.send(t, Event::Tick);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::QuestionDrop { .. },
            src: Some(Src::Device),
            ..
        }]
    ));
    assert_eq!(
        rig.app.drop_question(QuestionId::new(8).unwrap()),
        Err(Rejected::Gone)
    );
}

/// Question 1 asks which day "tomorrow" meant; its one candidate is a task due on Wed 4 Nov.
fn with_day_question(a: &mut Agenda) {
    let memo = memo_record(a, 3);
    let title = a.add_text("call Lambert").unwrap();
    let zone = a.intern_zone("Europe/Berlin").unwrap();
    let began = CivilDate::new(2026, 11, 4).unwrap();
    let mut body = TaskBody::new(title, ProjectId::INBOX);
    body.due = Some(When {
        date: began,
        clock: None,
        zone,
    });
    let task = a
        .add_task(|id| Task::new(id, body, Source::Memo(memo), ts(1_000)))
        .unwrap();
    let new = Ask {
        memo,
        text: "",
        pending: Pending::Day {
            word: DayWord::Tomorrow,
            began,
            other: CivilDate::new(2026, 11, 5).unwrap(),
        },
        candidates: &[ItemRef::Task(task)],
        moment: None,
    };
    ask(a, &new, Some(ts(2_000))).unwrap();
}

fn pick(rig: &mut Rig, ticket: u32, question: u32, n: u8) -> Vec<Effect> {
    web(
        rig,
        WebEvent::QuestionPick {
            ticket: Ticket::new(ticket),
            question: QuestionId::new(question).unwrap(),
            n,
        },
    )
}

fn due_of(rig: &Rig) -> CivilDate {
    let agenda = rig.app.agenda().unwrap();
    agenda
        .task(TaskId::new(1).unwrap())
        .unwrap()
        .body
        .due
        .unwrap()
        .date
}

#[test]
fn the_pages_pick_of_the_other_day_moves_the_candidate_and_closes_the_question() {
    let mut rig = rig_with(with_day_question);
    let fx = pick(&mut rig, 1, 1, 2);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::QuestionPick { id: 1, n: 2, .. },
            src: Some(Src::Page),
            ..
        }]
    ));
    assert!(replies(&fx).is_empty(), "answered after the card has it");
    let fx = on_card(&mut rig, 1);
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    assert_eq!(due_of(&rig), CivilDate::new(2026, 11, 5).unwrap());
    let agenda = rig.app.agenda().unwrap();
    assert!(agenda.question(QuestionId::new(1).unwrap()).is_none());
    assert_eq!(agenda.changes().count(), 1, "one change to undo");
}

#[test]
fn the_pages_pick_of_the_first_day_only_closes_the_question() {
    let mut rig = rig_with(with_day_question);
    pick(&mut rig, 1, 1, 1);
    let fx = on_card(&mut rig, 1);
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    assert_eq!(due_of(&rig), CivilDate::new(2026, 11, 4).unwrap());
    let agenda = rig.app.agenda().unwrap();
    assert!(agenda.question(QuestionId::new(1).unwrap()).is_none());
    assert_eq!(agenda.changes().count(), 0);
}

#[test]
fn a_pick_of_a_question_that_is_gone_or_not_the_days_changes_nothing() {
    let mut rig = rig_with(with_day_question);
    pick(&mut rig, 1, 1, 1);
    on_card(&mut rig, 1);
    let fx = pick(&mut rig, 2, 1, 2);
    assert_eq!(
        replies(&fx),
        [(ticket(2), WebReply::AlreadyGone)],
        "answered"
    );
    assert!(records(&fx).is_empty());
    assert_eq!(due_of(&rig), CivilDate::new(2026, 11, 4).unwrap());

    let mut rig = rig_with(with_day_question);
    let fx = pick(&mut rig, 3, 1, 3);
    assert_eq!(
        replies(&fx),
        [(ticket(3), WebReply::Failed)],
        "no third day"
    );
    assert!(records(&fx).is_empty());

    let mut rig = rig_with(with_question);
    let fx = pick(&mut rig, 4, 1, 2);
    assert_eq!(replies(&fx), [(ticket(4), WebReply::Failed)], "a change's");
    assert!(records(&fx).is_empty());
}

#[test]
fn deleting_the_only_candidate_drops_the_question_in_its_own_record() {
    let mut rig = rig_with(with_question);
    let task = TaskId::new(1).unwrap();
    let seen = rig.app.agenda().unwrap().task(task).unwrap().changed;
    web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::TaskDelete { id: task, seen }),
        },
    );
    let fx = on_card(&mut rig, 1);
    let sent = records(&fx);
    assert!(
        matches!(
            sent[..],
            [Record {
                seq: 2,
                op: Op::QuestionDrop { .. },
                ..
            }]
        ),
        "{sent:?}"
    );
    let fx = on_card(&mut rig, 2);
    assert_eq!(deleted(&fx), [id(2)], "and its answer recording goes");
    assert_eq!(rig.app.agenda().unwrap().questions().len(), 0);
}

/// Two weekly instances (tasks 1 and 2) and a question that names the second.
fn with_series_question(a: &mut Agenda) {
    use crate::agenda::journal::{RuleRow, SeriesRow};
    let rows = [(1, "2026-11-02"), (2, "2026-11-09")].map(|(id, date)| {
        let mut row = crate::agenda::journal::TaskRow::of(
            a,
            &Task::new(
                TaskId::new(id).unwrap(),
                TaskBody::new(crate::agenda::arena::TextRef::EMPTY, ProjectId::INBOX),
                Source::Page,
                ts(1_000),
            ),
        );
        row.body.title = "Water the plants".into();
        row.body.due_date = Some(date.into());
        row.body.zone = Some("UTC".into());
        row.series = Some(SeriesRow {
            id: 1,
            rule: RuleRow::Days(7),
        });
        row
    });
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 1_000,
        op: Op::SeriesSet {
            tasks: rows.to_vec(),
            delete: Vec::new(),
        },
    };
    crate::agenda::journal::apply(a, &record).unwrap();
    let memo = memo_record(a, 3);
    let phrase = a.add_text("the second watering").unwrap();
    let pending = Pending::Change {
        kind: ChangeKind::Done,
        phrase,
        new_date: None,
        new_clock: None,
        origin: Origin::Unknown,
    };
    let candidates = [ItemRef::Task(TaskId::new(2).unwrap())];
    let new = Ask {
        memo,
        text: "Which?",
        pending,
        candidates: &candidates,
        moment: None,
    };
    let q = ask(a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(id(2));
}

#[test]
fn ending_a_series_drops_the_question_about_an_instance_that_went() {
    use crate::agenda::series::{Rule, SeriesRule};
    let mut rig = rig_with(with_series_question);
    let first = TaskId::new(1).unwrap();
    let seen = rig.app.agenda().unwrap().task(first).unwrap().changed;
    let ended = SeriesRule {
        rule: Rule::Days(7),
        until: crate::date::CivilDate::new(2026, 11, 2).unwrap(),
    };
    let fx = web(
        &mut rig,
        WebEvent::Edit {
            ticket: ticket(1),
            edit: Box::new(Edit::ChangeSeries {
                id: first,
                seen,
                form: TaskForm {
                    due_date: Some("2026-11-02".into()),
                    ..form()
                },
                series: ended,
            }),
        },
    );
    let sent = records(&fx);
    assert!(
        matches!(&sent[..], [Record { op: Op::SeriesSet { delete, .. }, .. }] if delete == &[2]),
        "the instance beyond the end goes in one record: {sent:?}"
    );
    let fx = on_card(&mut rig, 1);
    let sent = records(&fx);
    assert!(
        matches!(
            sent[..],
            [Record {
                seq: 2,
                op: Op::QuestionDrop { .. },
                ..
            }]
        ),
        "{sent:?}"
    );
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    let fx = on_card(&mut rig, 2);
    assert_eq!(deleted(&fx), [id(2)], "and its answer recording goes");
    assert_eq!(rig.app.agenda().unwrap().questions().len(), 0);
}

// --- delete with items ------------------------------------------------------------------------

/// Opens the delete dialog of the selected memo (3) from the memo list.
fn open_dialog(rig: &mut Rig) {
    let t = later(rig);
    rig.hold(Button::B, t);
    rig.store(
        t + 600,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    let t = t + 700;
    rig.send(t, Event::Level(Button::A, Level::Pressed));
    rig.send(t + 60, Event::Level(Button::A, Level::Released));
    rig.hold(Button::B, t + 100);
    assert!(matches!(
        rig.app.screen(),
        Screen::Dialog {
            kind: DialogKind::Delete,
            ..
        }
    ));
}

fn yes(rig: &mut Rig) -> Vec<Effect> {
    let down = rig.now.get() + crate::params::P_DIALOG_GUARD.get() + 200;
    rig.short(Button::A, down)
}

fn no(rig: &mut Rig) -> Vec<Effect> {
    let t = later(rig);
    rig.short(Button::B, t)
}

#[test]
fn a_memo_with_items_asks_the_second_question_and_a_long_a_leaves_everything() {
    let mut rig = rig_with(organised);
    open_dialog(&mut rig);
    let fx = yes(&mut rig);
    assert!(deleted(&fx).is_empty() && records(&fx).is_empty());
    assert!(matches!(
        rig.app.screen(),
        Screen::Dialog {
            kind: DialogKind::DeleteItems {
                tasks: 1,
                events: 1
            },
            ..
        }
    ));
    let t = later(&rig);
    let fx = rig.long(Button::A, t);
    assert!(deleted(&fx).is_empty() && records(&fx).is_empty());
    assert_eq!(rig.app.screen(), Screen::MemoDetail, "nothing is deleted");
    assert!(rig.app.agenda().unwrap().memo(id(3)).is_some());
}

#[test]
fn yes_to_the_second_question_deletes_the_memo_and_its_items_then_the_files() {
    let mut rig = rig_with(organised);
    open_dialog(&mut rig);
    yes(&mut rig);
    let fx = yes(&mut rig);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::MemoDelete {
                memo: 3,
                keep_items: false
            },
            src: Some(Src::Device),
            ..
        }]
    ));
    assert!(deleted(&fx).is_empty(), "the record first");
    assert_eq!(rig.app.screen(), Screen::Deleting);
    let fx = on_card(&mut rig, 1);
    assert_eq!(deleted(&fx), [id(3)]);
    let agenda = rig.app.agenda().unwrap();
    assert!(
        agenda.memo(id(3)).is_none() && agenda.tasks().len() == 0 && agenda.events().len() == 0
    );
    let t = later(&rig);
    rig.store(t, StoreEvent::Deleted(id(3)));
    assert_eq!(rig.app.screen(), Screen::Memos);
}

#[test]
fn no_to_the_second_question_keeps_the_items_as_source_deleted() {
    let mut rig = rig_with(organised);
    open_dialog(&mut rig);
    yes(&mut rig);
    let fx = no(&mut rig);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::MemoDelete {
                memo: 3,
                keep_items: true
            },
            ..
        }]
    ));
    let fx = on_card(&mut rig, 1);
    assert_eq!(deleted(&fx), [id(3)]);
    let agenda = rig.app.agenda().unwrap();
    assert!(agenda.memo(id(3)).is_none());
    assert_eq!(agenda.tasks().next().unwrap().source, Source::Deleted);
    assert_eq!(agenda.events().next().unwrap().source, Source::Deleted);
}

#[test]
fn a_memo_without_items_is_deleted_after_one_question_and_its_record() {
    let mut rig = rig_with(|a| {
        memo_record(a, 3);
    });
    open_dialog(&mut rig);
    let fx = yes(&mut rig);
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::MemoDelete { memo: 3, .. },
            ..
        }]
    ));
    let fx = on_card(&mut rig, 1);
    assert_eq!(deleted(&fx), [id(3)]);
}

#[test]
fn a_memo_that_is_not_organised_is_deleted_at_once_as_before() {
    let mut rig = rig_with(|a| {
        memo_record(a, 2);
    });
    open_dialog(&mut rig);
    let fx = yes(&mut rig);
    assert_eq!(deleted(&fx), [id(3)]);
    assert!(records(&fx).is_empty());
}

#[test]
fn a_failed_record_leaves_the_memo_and_shows_the_toast() {
    let mut rig = rig_with(|a| {
        memo_record(a, 3);
    });
    open_dialog(&mut rig);
    yes(&mut rig);
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert!(deleted(&fx).is_empty());
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert!(rig.app.agenda().unwrap().memo(id(3)).is_some());
}

#[test]
fn the_page_asks_the_second_question_before_it_deletes_a_memo_with_items() {
    let mut rig = rig_with(organised);
    let fx = web(
        &mut rig,
        WebEvent::DeleteRequested {
            ticket: ticket(1),
            id: id(2),
        },
    );
    assert_eq!(
        deleted(&fx),
        [id(2)],
        "memo 2 has no result: deleted at once"
    );
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::Deleted(id(2)));
    assert!(replies(&fx).contains(&(ticket(1), WebReply::Deleted)));
    let fx = web(
        &mut rig,
        WebEvent::DeleteRequested {
            ticket: ticket(2),
            id: id(3),
        },
    );
    assert_eq!(
        replies(&fx),
        [(
            ticket(2),
            WebReply::HasItems {
                tasks: 1,
                events: 1
            }
        )]
    );
    assert!(deleted(&fx).is_empty() && records(&fx).is_empty());
    let fx = web(
        &mut rig,
        WebEvent::DeleteMemo {
            ticket: ticket(3),
            id: id(3),
            keep_items: true,
        },
    );
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::MemoDelete {
                keep_items: true,
                ..
            },
            ..
        }]
    ));
    let fx = on_card(&mut rig, 1);
    assert_eq!(deleted(&fx), [id(3)]);
    let t = later(&rig);
    let fx = rig.store(t, StoreEvent::Deleted(id(3)));
    assert!(replies(&fx).contains(&(ticket(3), WebReply::Deleted)));
}

// --- organise ---------------------------------------------------------------------------------

fn org_entry(n: u32, has_transcript: bool) -> OrgEntry {
    OrgEntry {
        id: id(n),
        file: OrgFile::Absent,
        has_transcript,
    }
}

/// A memo with a transcript and no state file: transcribed.
fn done_tx(n: u32) -> crate::transcribe::queue::Entry {
    crate::transcribe::queue::Entry {
        id: id(n),
        state_file: crate::transcribe::state::StateFile::Absent,
        has_transcript: true,
    }
}

/// Memos 1 to 3 on the card: 3 and 1 have transcripts, 2 has none; memo 1 is organised.
fn rig_for_organise() -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(ts(NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(vec![done_tx(3), done_tx(1)]));
    rig.store(
        400,
        StoreEvent::OrgStates(vec![
            org_entry(3, true),
            org_entry(2, false),
            org_entry(1, true),
        ]),
    );
    rig.load(1_000, 3);
    let mut agenda = Agenda::new();
    memo_record(&mut agenda, 1);
    rig.store(3_000, loaded_event(agenda));
    assert_eq!(rig.app.org().state(id(1)), OrgState::Organised);
    rig
}

fn org_marks(fx: &[Effect]) -> Vec<RecordingId> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(AgendaStore::MarkOrg { id, .. })) => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn process_again_organises_a_transcribed_memo_and_refuses_the_rest() {
    let mut rig = rig_for_organise();
    let fx = web(
        &mut rig,
        WebEvent::ProcessAgain {
            ticket: ticket(1),
            id: id(3),
        },
    );
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    assert_eq!(org_marks(&fx), [id(3)], "queued on the card");
    assert_eq!(rig.app.org().state(id(3)), OrgState::Queued);
    let fx = web(
        &mut rig,
        WebEvent::ProcessAgain {
            ticket: ticket(2),
            id: id(3),
        },
    );
    assert_eq!(
        replies(&fx),
        [(ticket(2), WebReply::Saved)],
        "already queued"
    );
    assert!(org_marks(&fx).is_empty());
    for (n, memo, reply) in [
        (3, id(1), WebReply::Failed),
        (5, id(9), WebReply::AlreadyGone),
    ] {
        let fx = web(
            &mut rig,
            WebEvent::ProcessAgain {
                ticket: ticket(n),
                id: memo,
            },
        );
        assert_eq!(replies(&fx), [(ticket(n), reply)], "both steps done, gone");
    }
    let fx = web(
        &mut rig,
        WebEvent::ProcessAgain {
            ticket: ticket(4),
            id: id(2),
        },
    );
    assert_eq!(replies(&fx), [(ticket(4), WebReply::Saved)]);
    assert!(
        org_marks(&fx).is_empty(),
        "no transcript: it starts with the transcription"
    );
    assert_eq!(
        rig.app.tx().queue().state(id(2)),
        crate::transcribe::state::MemoState::Queued
    );
}

#[test]
fn organise_all_queues_the_counted_memos_and_only_when_the_count_still_holds() {
    let mut rig = rig_for_organise();
    let fx = web(
        &mut rig,
        WebEvent::OrganiseAll {
            ticket: ticket(1),
            count: 2,
        },
    );
    assert_eq!(
        replies(&fx),
        [(ticket(1), WebReply::Failed)],
        "only memo 3 qualifies"
    );
    assert!(org_marks(&fx).is_empty());
    let fx = web(
        &mut rig,
        WebEvent::OrganiseAll {
            ticket: ticket(2),
            count: 1,
        },
    );
    assert_eq!(replies(&fx), [(ticket(2), WebReply::Saved)]);
    assert_eq!(org_marks(&fx), [id(3)]);
}

#[test]
fn the_page_reads_the_count_organise_all_would_queue() {
    let mut rig = rig_for_organise();
    assert!(rig.app.organising_possible());
    assert_eq!(rig.app.organise_waiting(), 1, "only memo 3 qualifies");
    web(
        &mut rig,
        WebEvent::OrganiseAll {
            ticket: ticket(1),
            count: 1,
        },
    );
    assert_eq!(
        rig.app.organise_waiting(),
        0,
        "queued memos are not waiting"
    );
    rig.app.set_organise(false);
    assert!(!rig.app.organising_possible());
}

#[test]
fn organise_is_refused_while_the_setting_is_off() {
    let mut rig = rig_for_organise();
    rig.app.set_organise(false);
    let fx = web(
        &mut rig,
        WebEvent::ProcessAgain {
            ticket: ticket(1),
            id: id(3),
        },
    );
    assert_eq!(
        replies(&fx),
        [(ticket(1), WebReply::Failed)],
        "organising is refused while the setting is off"
    );
}

#[test]
fn the_page_switches_organise_through_the_settings_path() {
    let mut rig = rig_for_organise();
    let change = SettingsChange::Organise(false);
    let fx = web(
        &mut rig,
        WebEvent::Settings {
            ticket: ticket(1),
            change: change.clone(),
        },
    );
    assert!(fx.contains(&Effect::PersistSettings(change)));
    let t = later(&rig);
    let fx = rig.send(t, Event::SettingsWritten(Ok(())));
    assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
    assert!(!rig.app.organise());
}

#[test]
fn a_request_prints_no_word_of_the_text() {
    let edit = Edit::NewTask(TaskForm {
        title: "zebra cactus".into(),
        ..form()
    });
    let event = WebEvent::Edit {
        ticket: ticket(1),
        edit: Box::new(edit),
    };
    assert!(
        !format!("{event:?}").contains("zebra"),
        "the words are not in a printed event"
    );
}

#[test]
fn a_delete_that_could_not_ask_keeps_the_items_rather_than_destroy_them_unasked() {
    let mut agenda = Agenda::new();
    organised(&mut agenda);
    let index = crate::agenda::index::Index::build(&agenda, ts(NOW), &crate::tz::UTC)
        .expect("an index for the day");
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(ts(NOW)));
    rig.start(0);
    rig.store(100, StoreEvent::Index(Some(index)));
    rig.load(1_000, 3);
    rig.long(Button::B, 1_100);
    rig.long(Button::B, 2_000);
    assert!(rig.app.agenda().is_none(), "only the index is here");
    open_dialog(&mut rig);
    let fx = yes(&mut rig);
    assert!(
        deleted(&fx).is_empty() && records(&fx).is_empty(),
        "the index lists memo 3 as organised: the delete waits for the agenda"
    );
    let t = later(&rig);
    let fx = rig.store(t, loaded_event(agenda));
    assert!(matches!(
        records(&fx)[..],
        [Record {
            op: Op::MemoDelete {
                memo: 3,
                keep_items: true
            },
            ..
        }]
    ));
}

// --- process again ----------------------------------------------

mod again {
    use super::*;
    use crate::organise::answer::OrgReason;
    use crate::transcribe::answer::{Class, NetKind};
    use crate::transcribe::queue::Entry as TxEntry;
    use crate::transcribe::state::{MemoState, Reason, StateFile as TxFile, Stored, StoredState};

    fn timeout() -> Class {
        Class::Net(NetKind::Timeout)
    }

    fn tx_line(n: u32, state: StoredState) -> TxEntry {
        TxEntry {
            id: id(n),
            state_file: TxFile::Present(Stored::new(state, None, "")),
            has_transcript: false,
        }
    }

    /// Memo 1 with the card's transcription state `tx`, its organising state `org` and a transcript
    /// when `tx` is `None` (done); the agenda is loaded.
    fn rig_with(tx: Option<StoredState>, org: OrgFile) -> Rig {
        with_agenda(tx, org, Agenda::new())
    }

    fn with_agenda(tx: Option<StoredState>, org: OrgFile, agenda: Agenda) -> Rig {
        let mut rig = Rig::new(boot());
        rig.app.set_transcription(on());
        rig.app.set_utc(Some(ts(NOW)));
        rig.start(0);
        let tx_entry = tx.map_or_else(|| done_tx(1), |state| tx_line(1, state));
        rig.store(400, StoreEvent::TxStates(vec![tx_entry]));
        let has_transcript = tx.is_none();
        rig.store(
            400,
            StoreEvent::OrgStates(vec![OrgEntry {
                id: id(1),
                file: org,
                has_transcript,
            }]),
        );
        rig.load(1_000, 1);
        rig.store(3_000, loaded_event(agenda));
        rig
    }

    fn again(rig: &mut Rig) -> Vec<Effect> {
        web(
            rig,
            WebEvent::ProcessAgain {
                ticket: ticket(1),
                id: id(1),
            },
        )
    }

    #[test]
    fn a_transcription_that_is_not_done_starts_with_the_transcription() {
        let aside = StoredState::SetAside(Reason::Transient(timeout()));
        for state in [
            None,
            Some(StoredState::Failed(Reason::RejectedAudio)),
            Some(StoredState::NoSpeech),
            Some(aside),
        ] {
            let mut rig = match state {
                None => {
                    let mut rig = Rig::new(boot());
                    rig.app.set_transcription(on());
                    rig.app.set_utc(Some(ts(NOW)));
                    rig.start(0);
                    rig.load(1_000, 1);
                    rig.store(3_000, loaded_event(Agenda::new()));
                    rig
                }
                Some(state) => rig_with(Some(state), OrgFile::Absent),
            };
            let fx = again(&mut rig);
            assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)], "{state:?}");
            assert_eq!(rig.app.tx().queue().state(id(1)), MemoState::Queued);
            assert_eq!(rig.app.tx().queue().fails(id(1)), 0, "{state:?}");
            assert!(org_marks(&fx).is_empty(), "the organising waits its turn");
        }
    }

    #[test]
    fn a_transcribed_memo_goes_on_with_the_organising_whatever_state_it_is_in() {
        let aside = OrgFile::SetAside(OrgReason::Transient(timeout()));
        let failed = OrgFile::Failed(OrgReason::Refused);
        for file in [OrgFile::Absent, failed, aside] {
            let mut rig = rig_with(None, file);
            let fx = again(&mut rig);
            assert_eq!(replies(&fx), [(ticket(1), WebReply::Saved)]);
            assert_eq!(org_marks(&fx), [id(1)], "queued on the card");
            assert_eq!(rig.app.org().state(id(1)), OrgState::Queued);
            assert_eq!(rig.app.org().fails(id(1)), 0);
            assert_eq!(
                rig.app.tx().queue().state(id(1)),
                MemoState::Done,
                "the transcript is not sent again"
            );
        }
    }

    #[test]
    fn a_memo_with_both_steps_done_and_one_with_organising_off_are_refused() {
        let mut rig = rig_with(None, OrgFile::Absent);
        rig.app.set_organise(false);
        let fx = again(&mut rig);
        assert_eq!(
            replies(&fx),
            [(ticket(1), WebReply::Failed)],
            "organising is refused while the setting is off"
        );
        assert!(org_marks(&fx).is_empty());
        let mut agenda = Agenda::new();
        memo_record(&mut agenda, 1);
        let mut rig = with_agenda(None, OrgFile::Absent, agenda);
        assert_eq!(rig.app.org().state(id(1)), OrgState::Organised);
        let fx = again(&mut rig);
        assert_eq!(
            replies(&fx),
            [(ticket(1), WebReply::Failed)],
            "a memo with organising off is refused"
        );
        assert!(org_marks(&fx).is_empty());
    }

    #[cfg(feature = "fieldlog")]
    #[test]
    fn a_set_aside_memo_put_back_by_the_page_is_noted_as_back() {
        use crate::fieldlog::{Note, QueueEv, Step};
        let aside = StoredState::SetAside(Reason::Transient(timeout()));
        let mut rig = rig_with(Some(aside), OrgFile::Absent);
        again(&mut rig);
        let back = Note::Queue {
            step: Step::Tx,
            memo: 1,
            ev: QueueEv::Back,
        };
        assert!(
            rig.app.field_notes().contains(&back),
            "{:?}",
            rig.app.field_notes()
        );
    }
}
