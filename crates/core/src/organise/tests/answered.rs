// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An answer recording and what it settles as journal records: each plan is applied
//! with the journal's own `apply`, so what the tests see is what the fold of the card would make.

use crate::agenda::edit::{plan_edit, Edit, Env, Planned, Rejected, TaskForm};
use crate::agenda::journal::{apply, validate, Op, Record};
use crate::agenda::model::{
    Agenda, ChangeKind, DayWord, ItemRef, MemoRecord, Origin, Pending, ProjectId, QuestionId,
    ReminderSpec, ReminderState, TaskBody, TaskId, When,
};
use crate::agenda::question::{ask, Ask};
use crate::agenda::series::Rule;
use crate::date::{CivilDate, Clock};
use crate::organise::answered::{plan_answer, plan_tie};
use crate::organise::resolve::AnswerVerdict;
use crate::organise::rounds::AnswerCommit;
use crate::params::P_QST_PER_MEMO;
use crate::recording::RecordingId;
use crate::time::UnixSecs;

const ZONE: &str = "Europe/Berlin";

fn ts(n: i64) -> UnixSecs {
    UnixSecs::new(n)
}

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn env(now: i64) -> Env<'static> {
    Env {
        now: Some(ts(now)),
        zone: ZONE,
    }
}

fn store(a: &mut Agenda, planned: &Planned) {
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: planned.at.get(),
        op: planned.op.clone(),
    };
    validate(a, &record).expect("the plan validates");
    apply(a, &record).expect("and applies");
}

fn memo(a: &mut Agenda, n: u32) -> RecordingId {
    let model = a.intern_model("gpt-test").unwrap();
    let title = a.add_text("A memo").unwrap();
    a.add_memo(MemoRecord {
        memo: rec(n),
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
        at: ts(1_000),
        usage: None,
    })
    .unwrap();
    rec(n)
}

fn notes(a: &Agenda, memo: RecordingId) -> Vec<String> {
    let record = a.memo(memo).unwrap();
    a.texts(record.notes).map(str::to_owned).collect()
}

fn task(a: &mut Agenda, title: &str, due: Option<&str>) -> TaskId {
    let form = TaskForm {
        title: title.into(),
        description: String::new(),
        project: ProjectId::INBOX.get(),
        tags: Vec::new(),
        priority: 0,
        due_date: due.map(str::to_owned),
        due_time: None,
        reminders: Vec::new(),
        done: false,
    };
    let planned = plan_edit(a, &Edit::NewTask(form), &env(5_000)).unwrap();
    let id = a.next_ids().task;
    store(a, &planned);
    TaskId::new(id).unwrap()
}

/// A question about a change with these candidates, whose answer recording is `answer`.
fn change_question(
    a: &mut Agenda,
    memo: RecordingId,
    kind: ChangeKind,
    candidates: &[ItemRef],
    answer: u32,
) -> QuestionId {
    let phrase = a.add_text("the dentist task").unwrap();
    let pending = Pending::Change {
        kind,
        phrase,
        new_date: None,
        new_clock: None,
        origin: Origin::Unknown,
    };
    let new = Ask {
        memo,
        text: "Which one?",
        pending,
        candidates,
        moment: None,
    };
    let q = ask(a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(rec(answer));
    q
}

fn series_question(
    a: &mut Agenda,
    memo: RecordingId,
    rule: Option<Rule>,
    answer: u32,
) -> QuestionId {
    let title = a.add_text("Water the plants").unwrap();
    let zone = a.intern_zone(ZONE).unwrap();
    let mut task = TaskBody::new(title, ProjectId::INBOX);
    task.due = Some(When {
        date: date(2026, 11, 3),
        clock: None,
        zone,
    });
    let new = Ask {
        memo,
        text: "Until when?",
        pending: Pending::Series { task, rule },
        candidates: &[],
        moment: None,
    };
    let q = ask(a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(rec(answer));
    q
}

fn reminder_question(a: &mut Agenda, memo: RecordingId, item: TaskId, answer: u32) -> QuestionId {
    let phrase = a.add_text("remind me in the morning").unwrap();
    let new = Ask {
        memo,
        text: "At what time?",
        pending: Pending::Reminder {
            item: ItemRef::Task(item),
            phrase,
        },
        candidates: &[],
        moment: None,
    };
    let q = ask(a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(rec(answer));
    q
}

fn commit(question: QuestionId, answer: u32, verdict: AnswerVerdict) -> AnswerCommit {
    AnswerCommit {
        answer: rec(answer),
        question,
        verdict,
    }
}

fn resolve(item: Option<ItemRef>, d: Option<CivilDate>, t: Option<&str>) -> AnswerVerdict {
    AnswerVerdict::Resolve {
        items: item.into_iter().collect(),
        new_date: d,
        new_time: t.and_then(Clock::parse),
    }
}

// --- the tie ------------------------------------------------------------------------------------

#[test]
fn a_tie_names_the_recording_and_an_answer_before_it_is_handed_back_to_delete() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", None);
    let phrase = a.add_text("the dentist").unwrap();
    let pending = Pending::Change {
        kind: ChangeKind::Done,
        phrase,
        new_date: None,
        new_clock: None,
        origin: Origin::Unknown,
    };
    let candidates = [ItemRef::Task(t)];
    let q = ask(
        &mut a,
        &Ask {
            memo: m,
            text: "",
            pending,
            candidates: &candidates,
            moment: None,
        },
        Some(ts(2_000)),
    )
    .unwrap();
    let first = plan_tie(&a, q, rec(20), &env(6_000)).unwrap();
    assert!(
        first.answers.is_empty() && first.memos.is_empty(),
        "nothing to delete yet"
    );
    store(&mut a, &first);
    assert_eq!(a.question(q).unwrap().answer, Some(rec(20)));
    assert_eq!(
        plan_tie(&a, q, rec(20), &env(6_100)).unwrap_err(),
        Rejected::Unchanged
    );
    let second = plan_tie(&a, q, rec(21), &env(6_200)).unwrap();
    assert_eq!(
        second.answers,
        [rec(20)],
        "the replaced answer is deleted with its record"
    );
    store(&mut a, &second);
    assert_eq!(a.question(q).unwrap().answer, Some(rec(21)));
    assert_eq!(
        plan_tie(&a, QuestionId::new(99).unwrap(), rec(22), &env(7_000)).unwrap_err(),
        Rejected::Gone
    );
}

// --- a change -----------------------------------------------------------------------------------

#[test]
fn an_answer_that_names_one_candidate_applies_the_change_and_ends_the_question() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let call = task(&mut a, "Call the dentist", None);
    let pay = task(&mut a, "Pay the dentist", None);
    let q = change_question(
        &mut a,
        m,
        ChangeKind::Done,
        &[ItemRef::Task(call), ItemRef::Task(pay)],
        9,
    );
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(Some(ItemRef::Task(call)), None, None)),
        &env(6_000),
    )
    .unwrap();
    assert_eq!(
        (planned.memos.clone(), planned.answers.clone()),
        (vec![m], vec![rec(9)])
    );
    store(&mut a, &planned);
    assert!(a.task(call).unwrap().done, "Call the dentist is done");
    assert!(
        !a.task(pay).unwrap().done,
        "the other candidate is left alone"
    );
    assert!(a.question(q).is_none(), "and the question is gone");
    assert_eq!(
        a.ids(a.memo(m).unwrap().changes).count(),
        1,
        "undoable on its memo"
    );
}

fn resolve_all(items: &[ItemRef]) -> AnswerVerdict {
    AnswerVerdict::Resolve {
        items: items.to_vec(),
        new_date: None,
        new_time: None,
    }
}

#[test]
fn an_answer_that_names_both_candidates_applies_the_change_to_each_as_one_record() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let first = task(&mut a, "Buy milk", None);
    let second = task(&mut a, "Buy milk", None);
    let third = task(&mut a, "Buy bread", None);
    let items = [ItemRef::Task(first), ItemRef::Task(second)];
    let q = change_question(&mut a, m, ChangeKind::Done, &items, 9);
    let planned = plan_answer(&a, &commit(q, 9, resolve_all(&items)), &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.task(first).unwrap().done && a.task(second).unwrap().done);
    assert!(!a.task(third).unwrap().done);
    assert!(a.question(q).is_none());
    let changes: Vec<_> = a.ids(a.memo(m).unwrap().changes).collect();
    assert_eq!(changes.len(), 1, "one change");
    assert_eq!(a.parts(changes[0]).len(), 1, "with the second item in it");
    let planned = crate::agenda::edit::plan_undo(&a, changes[0], false, &env(7_000)).unwrap();
    store(&mut a, &planned);
    assert!(!a.task(first).unwrap().done && !a.task(second).unwrap().done);
}

#[test]
fn of_several_chosen_the_one_that_cannot_take_the_change_is_noted() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let first = task(&mut a, "Buy milk", None);
    let second = task(&mut a, "Buy milk", None);
    a.task_mut(second).unwrap().done = true;
    let items = [ItemRef::Task(first), ItemRef::Task(second)];
    let q = change_question(&mut a, m, ChangeKind::Done, &items, 9);
    let planned = plan_answer(&a, &commit(q, 9, resolve_all(&items)), &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.task(first).unwrap().done);
    let changes: Vec<_> = a.ids(a.memo(m).unwrap().changes).collect();
    assert_eq!((changes.len(), a.parts(changes[0]).len()), (1, 0));
    let lines = notes(&a, m);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("Already as asked"), "{lines:?}");
}

#[test]
fn a_reschedule_takes_the_date_and_time_of_the_answer_and_keeps_the_rest_of_the_change() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", Some("2026-11-03"));
    let q = change_question(
        &mut a,
        m,
        ChangeKind::RescheduleTask,
        &[ItemRef::Task(t)],
        9,
    );
    let planned = plan_answer(
        &a,
        &commit(
            q,
            9,
            resolve(
                Some(ItemRef::Task(t)),
                Some(date(2026, 11, 9)),
                Some("10:30"),
            ),
        ),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    let due = a.task(t).unwrap().body.due.unwrap();
    assert_eq!(
        (due.date, due.clock),
        (date(2026, 11, 9), Clock::parse("10:30"))
    );
    assert_eq!(a.zone(due.zone), ZONE);
}

#[test]
fn an_answer_whose_item_is_gone_or_already_done_closes_the_question_with_a_note() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let call = task(&mut a, "Call the dentist", None);
    let pay = task(&mut a, "Pay the dentist", None);
    let q = change_question(
        &mut a,
        m,
        ChangeKind::Done,
        &[ItemRef::Task(call), ItemRef::Task(pay)],
        9,
    );
    let seen = a.task(call).unwrap().changed;
    let planned = plan_edit(&a, &Edit::TaskDelete { id: call, seen }, &env(5_500)).unwrap();
    store(&mut a, &planned);
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(Some(ItemRef::Task(call)), None, None)),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert_eq!(a.changes().count(), 0, "nothing is changed");
    assert_eq!(notes(&a, m).len(), 1);
    assert_eq!(planned.answers, [rec(9)]);
}

// --- never mind and still unclear ---------------------------------------------------------------

#[test]
fn never_mind_drops_the_question_without_applying_its_change() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", None);
    let q = change_question(&mut a, m, ChangeKind::Done, &[ItemRef::Task(t)], 9);
    let planned = plan_answer(&a, &commit(q, 9, AnswerVerdict::Drop), &env(6_000)).unwrap();
    assert!(matches!(planned.op, Op::QuestionDrop { .. }));
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert!(!a.task(t).unwrap().done);
    assert_eq!(notes(&a, m).len(), 1, "the memo says it was dropped");
    assert_eq!(planned.answers, [rec(9)], "the recording goes with it");
}

#[test]
fn an_answer_still_unclear_puts_one_follow_up_question_in_place_of_the_question() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let (t1, t2) = (task(&mut a, "Call", None), task(&mut a, "Pay", None));
    let q = change_question(
        &mut a,
        m,
        ChangeKind::Done,
        &[ItemRef::Task(t1), ItemRef::Task(t2)],
        9,
    );
    let verdict = AnswerVerdict::Unclear {
        text: "The call or the payment?".into(),
    };
    let planned = plan_answer(&a, &commit(q, 9, verdict), &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    let follow: Vec<_> = a.questions().collect();
    assert_eq!(follow.len(), 1, "one question for the old one");
    assert_eq!(a.text(follow[0].text), "The call or the payment?");
    assert_eq!(follow[0].answer, None, "it waits for a new answer");
    assert_eq!(
        a.items(follow[0].candidates).len(),
        2,
        "the candidates stay"
    );
    assert!(matches!(
        follow[0].pending,
        Pending::Change {
            kind: ChangeKind::Done,
            ..
        }
    ));
    assert_eq!(planned.answers, [rec(9)]);
}

#[test]
fn the_follow_up_takes_the_place_even_when_the_memo_has_all_the_questions_it_may_have() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call", None);
    let mut first = None;
    for n in 0..P_QST_PER_MEMO {
        let q = change_question(
            &mut a,
            m,
            ChangeKind::Done,
            &[ItemRef::Task(t)],
            30 + n as u32,
        );
        first.get_or_insert(q);
    }
    let q = first.unwrap();
    let verdict = AnswerVerdict::Unclear {
        text: "Which?".into(),
    };
    let planned = plan_answer(&a, &commit(q, 30, verdict), &env(6_000)).unwrap();
    store(&mut a, &planned);
    assert_eq!(a.questions().count(), P_QST_PER_MEMO, "replaced, not added");
}

#[test]
fn an_answer_for_a_question_that_is_gone_or_has_another_answer_settles_nothing() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call", None);
    let q = change_question(&mut a, m, ChangeKind::Done, &[ItemRef::Task(t)], 9);
    let stale = commit(q, 8, AnswerVerdict::Drop);
    assert_eq!(
        plan_answer(&a, &stale, &env(6_000)).unwrap_err(),
        Rejected::Gone
    );
    let missing = commit(QuestionId::new(99).unwrap(), 9, AnswerVerdict::Drop);
    assert_eq!(
        plan_answer(&a, &missing, &env(6_000)).unwrap_err(),
        Rejected::Gone
    );
}

// --- a series -----------------------------------------------------------------------------------

#[test]
fn an_end_date_makes_the_series_one_task_for_each_date() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let q = series_question(&mut a, m, Some(Rule::Days(1)), 9);
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(None, Some(date(2026, 11, 5)), None)),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    let tasks: Vec<_> = a.tasks().collect();
    let dates: Vec<_> = tasks
        .iter()
        .filter_map(|t| t.body.due.map(|w| w.date))
        .collect();
    assert_eq!(
        dates,
        [date(2026, 11, 3), date(2026, 11, 4), date(2026, 11, 5)]
    );
    let series: Vec<_> = tasks
        .iter()
        .filter_map(|t| t.series.map(|s| s.id))
        .collect();
    assert!(
        series.len() == 3 && series.iter().all(|s| *s == series[0]),
        "one series"
    );
    assert!(tasks
        .iter()
        .all(|t| a.text(t.body.title) == "Water the plants"));
    assert_eq!(
        a.ids(a.memo(m).unwrap().tasks).count(),
        3,
        "listed on the memo"
    );
    assert!(a.question(q).is_none());
}

#[test]
fn a_series_the_answer_cannot_end_is_closed_with_a_note_and_makes_nothing() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    for (rule, until) in [
        (Some(Rule::Days(1)), None),
        (None, Some(date(2026, 11, 5))),
        (Some(Rule::Days(1)), Some(date(2026, 11, 1))),
        (Some(Rule::Days(1)), Some(date(2031, 11, 5))),
    ] {
        let q = series_question(&mut a, m, rule, 9);
        let planned = plan_answer(
            &a,
            &commit(q, 9, resolve(None, until, Some("09:00"))),
            &env(6_000),
        )
        .unwrap();
        store(&mut a, &planned);
        assert!(a.question(q).is_none());
    }
    assert_eq!(a.tasks().count(), 0, "never a guess");
    assert_eq!(notes(&a, m).len(), 4);
}

// --- a reminder ---------------------------------------------------------------------------------

#[test]
fn a_time_places_the_reminder_on_the_items_own_date() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", Some("2026-11-03"));
    let q = reminder_question(&mut a, m, t, 9);
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(None, None, Some("08:30"))),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    let item = a.task(t).unwrap();
    let list = a.reminders(item.body.reminders);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].state, ReminderState::Pending);
    match list[0].spec {
        ReminderSpec::At {
            date: d,
            clock,
            zone,
        } => {
            assert_eq!(
                (d, Some(clock), a.zone(zone)),
                (date(2026, 11, 3), Clock::parse("08:30"), ZONE)
            );
        }
        ReminderSpec::Before(_) => panic!("an absolute reminder"),
    }
    assert!(item.changed > ts(5_000), "the item is stamped");
    assert!(a.question(q).is_none());
}

#[test]
fn a_date_of_the_answer_wins_and_no_time_closes_the_question_without_a_reminder() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", Some("2026-11-03"));
    let q = reminder_question(&mut a, m, t, 9);
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(None, Some(date(2026, 11, 2)), Some("18:00"))),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    match a.reminders(a.task(t).unwrap().body.reminders)[0].spec {
        ReminderSpec::At { date: d, .. } => assert_eq!(d, date(2026, 11, 2)),
        ReminderSpec::Before(_) => panic!("an absolute reminder"),
    }
    let q = reminder_question(&mut a, m, t, 10);
    let planned = plan_answer(
        &a,
        &commit(q, 10, resolve(None, Some(date(2026, 11, 2)), None)),
        &env(7_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert_eq!(
        a.reminders(a.task(t).unwrap().body.reminders).len(),
        1,
        "no clock, no reminder"
    );
    assert!(a.question(q).is_none());
    assert_eq!(notes(&a, m).len(), 1);
}

#[test]
fn a_reminder_beyond_the_limit_is_not_placed() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", Some("2026-11-03"));
    for n in 0..crate::agenda::model::REMINDERS_MAX {
        let q = reminder_question(&mut a, m, t, 10 + n as u32);
        let verdict = resolve(None, None, Some("08:30"));
        let planned = plan_answer(&a, &commit(q, 10 + n as u32, verdict), &env(6_000)).unwrap();
        store(&mut a, &planned);
    }
    let held = a.reminders(a.task(t).unwrap().body.reminders).len();
    assert_eq!(held, crate::agenda::model::REMINDERS_MAX);
    let q = reminder_question(&mut a, m, t, 40);
    let planned = plan_answer(
        &a,
        &commit(q, 40, resolve(None, None, Some("09:30"))),
        &env(7_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert_eq!(
        a.reminders(a.task(t).unwrap().body.reminders).len(),
        held,
        "the question closes"
    );
    assert!(a.question(q).is_none());
}

#[test]
fn a_reminder_for_an_item_that_was_deleted_closes_the_question_with_a_note() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let t = task(&mut a, "Call the dentist", Some("2026-11-03"));
    let q = reminder_question(&mut a, m, t, 9);
    let seen = a.task(t).unwrap().changed;
    let planned = plan_edit(&a, &Edit::TaskDelete { id: t, seen }, &env(5_500)).unwrap();
    store(&mut a, &planned);
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(None, None, Some("08:30"))),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    assert!(a.question(q).is_none());
    assert_eq!(notes(&a, m).len(), 1);
}

#[test]
fn a_series_whose_project_and_tags_are_gone_falls_back_to_inbox_and_no_tag() {
    let mut a = Agenda::new();
    let m = memo(&mut a, 7);
    let title = a.add_text("Water the plants").unwrap();
    let zone = a.intern_zone(ZONE).unwrap();
    let mut body = TaskBody::new(title, ProjectId::new(9).unwrap());
    body.due = Some(When {
        date: date(2026, 11, 3),
        clock: None,
        zone,
    });
    body.tags = a
        .add_ids(&[crate::agenda::model::TagId::new(4).unwrap()])
        .unwrap();
    let new = Ask {
        memo: m,
        text: "Until when?",
        pending: Pending::Series {
            task: body,
            rule: Some(Rule::Days(1)),
        },
        candidates: &[],
        moment: None,
    };
    let q = ask(&mut a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(rec(9));
    let planned = plan_answer(
        &a,
        &commit(q, 9, resolve(None, Some(date(2026, 11, 4)), None)),
        &env(6_000),
    )
    .unwrap();
    store(&mut a, &planned);
    let tasks: Vec<_> = a.tasks().collect();
    assert_eq!(
        tasks.len(),
        2,
        "validate takes it: nothing names a project that is gone"
    );
    assert!(tasks.iter().all(|t| t.body.project == ProjectId::INBOX));
    assert!(tasks.iter().all(|t| a.ids(t.body.tags).count() == 0));
}

// --- the small hours' question -----------------------------------------------

fn day_question(a: &mut Agenda, memo: RecordingId, item: TaskId, answer: u32) -> QuestionId {
    let new = Ask {
        memo,
        text: "",
        pending: Pending::Day {
            word: DayWord::Tomorrow,
            began: date(2026, 11, 4),
            other: date(2026, 11, 5),
        },
        candidates: &[ItemRef::Task(item)],
        moment: None,
    };
    let q = ask(a, &new, Some(ts(2_000))).unwrap();
    a.question_mut(q).unwrap().answer = Some(rec(answer));
    q
}

#[test]
fn the_answer_the_other_day_picks_two_and_the_day_that_has_begun_picks_one() {
    for (day, n, moved) in [(date(2026, 11, 5), 2, true), (date(2026, 11, 4), 1, false)] {
        let mut a = Agenda::new();
        let m = memo(&mut a, 7);
        let t = task(&mut a, "Call Lambert", Some("2026-11-04"));
        let q = day_question(&mut a, m, t, 9);
        let planned = plan_answer(
            &a,
            &commit(q, 9, resolve(None, Some(day), None)),
            &env(6_000),
        )
        .unwrap();
        assert!(
            matches!(planned.op, Op::QuestionPick { n: got, .. } if got == n),
            "{:?}",
            planned.op
        );
        assert_eq!(
            planned.answers,
            [rec(9)],
            "the answer recording goes with the question"
        );
        store(&mut a, &planned);
        assert!(a.question(q).is_none());
        let due = a.task(t).unwrap().body.due.unwrap().date;
        assert_eq!(
            due,
            if moved {
                date(2026, 11, 5)
            } else {
                date(2026, 11, 4)
            }
        );
        assert_eq!(a.changes().count(), usize::from(moved));
    }
}

#[test]
fn an_answer_that_names_neither_day_or_no_day_closes_the_question_and_moves_nothing() {
    for answer in [Some(date(2026, 11, 9)), None] {
        let mut a = Agenda::new();
        let m = memo(&mut a, 7);
        let t = task(&mut a, "Call Lambert", Some("2026-11-04"));
        let q = day_question(&mut a, m, t, 9);
        let verdict = resolve(None, answer, Some("09:00"));
        let planned = plan_answer(&a, &commit(q, 9, verdict), &env(6_000)).unwrap();
        store(&mut a, &planned);
        assert!(a.question(q).is_none());
        assert_eq!(a.task(t).unwrap().body.due.unwrap().date, date(2026, 11, 4));
        assert_eq!(a.changes().count(), 0);
        assert_eq!(notes(&a, m).len(), 1, "a line says it was not settled");
    }
}
