// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The question rules: caps, drop, `YES`, expiry and deleted candidates.

use super::{
    ask, drop_question, expire, expired, item_deleted, note, room, waiting, waiting_for, yes,
    yes_offered, Ask, AskError, Cap, Why, YesError,
};
use crate::agenda::journal::{apply as journal_apply, Op, Record};
use crate::agenda::model::{
    Agenda, ChangeKind, End, Error, Event, EventId, Fields, ItemRef, MemoRecord, Origin, Pending,
    ProjectId, QuestionId, Reminder, ReminderSpec, ReminderState, Source, Sym, Task, TaskBody,
    TaskId, When,
};
use crate::agenda::series::Rule;
use crate::date::{CivilDate, Clock};
use crate::params::{P_QST_MAX, P_QST_PER_MEMO};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

fn ts(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn clock(h: u8, m: u8) -> Option<Clock> {
    Clock::new(h, m)
}

struct Fixture {
    agenda: Agenda,
    zone: Sym,
}

impl Fixture {
    fn new() -> Fixture {
        let mut agenda = Agenda::new();
        let zone = agenda.intern_zone("Europe/Berlin").unwrap();
        Fixture { agenda, zone }
    }

    /// The memo's result, without anything it made.
    fn memo(&mut self, n: u32) -> RecordingId {
        let a = &mut self.agenda;
        let model = a.intern_model("gpt-test").unwrap();
        let record = MemoRecord {
            memo: rec(n),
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
        rec(n)
    }

    fn task(&mut self, title: &str, due: Option<(CivilDate, Option<Clock>)>) -> TaskId {
        let zone = self.zone;
        let a = &mut self.agenda;
        let title = a.add_text(title).unwrap();
        let body = TaskBody {
            due: due.map(|(date, clock)| When { date, clock, zone }),
            ..TaskBody::new(title, ProjectId::INBOX)
        };
        a.add_task(|id| Task::new(id, body, Source::Page, ts(1_000)))
            .unwrap()
    }

    fn event(&mut self, title: &str, start: (CivilDate, Option<Clock>), end: End) -> EventId {
        let zone = self.zone;
        let a = &mut self.agenda;
        let title = a.add_text(title).unwrap();
        a.add_event(|id| Event {
            start: Some(When {
                date: start.0,
                clock: start.1,
                zone,
            }),
            end,
            ..Event::new(id, title, Source::Page, ts(1_000))
        })
        .unwrap()
    }

    fn change(&mut self, kind: ChangeKind, phrase: &str, to: Option<CivilDate>) -> Pending {
        Pending::Change {
            kind,
            phrase: self.agenda.add_text(phrase).unwrap(),
            new_date: to,
            new_clock: None,
            origin: Origin::Explicit,
        }
    }

    fn reminder(&mut self, item: ItemRef, phrase: &str) -> Pending {
        Pending::Reminder {
            item,
            phrase: self.agenda.add_text(phrase).unwrap(),
        }
    }

    fn series(&mut self, title: &str) -> Pending {
        let title = self.agenda.add_text(title).unwrap();
        Pending::Series {
            task: TaskBody::new(title, ProjectId::INBOX),
            rule: Some(Rule::Days(1)),
        }
    }

    fn ask(
        &mut self,
        memo: RecordingId,
        pending: Pending,
        candidates: &[ItemRef],
        moment: Option<UnixSecs>,
    ) -> QuestionId {
        let new = Ask {
            memo,
            text: "Which one?",
            pending,
            candidates,
            moment,
        };
        ask(&mut self.agenda, &new, Some(ts(2_000))).unwrap()
    }

    fn notes(&self, memo: RecordingId) -> Vec<String> {
        let record = self.agenda.memo(memo).unwrap();
        self.agenda.texts(record.notes).map(str::to_owned).collect()
    }
}

fn tasks(ids: &[TaskId]) -> Vec<ItemRef> {
    ids.iter().copied().map(ItemRef::Task).collect()
}

// --- the caps -----------------------------------------------------------------------------------

#[test]
fn a_question_holds_every_field() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let (a, b) = (
        f.task("call the dentist", None),
        f.task("dentist bill", None),
    );
    let pending = f.change(ChangeKind::Done, "the dentist task", None);
    let moment = Some(ts(9_000));
    let id = f.ask(memo, pending, &tasks(&[a, b]), moment);

    let q = f.agenda.question(id).unwrap();
    assert_eq!(f.agenda.text(q.text), "Which one?");
    assert_eq!((q.memo, q.pending, q.answer), (memo, pending, None));
    assert_eq!((q.asked, q.moment), (ts(2_000), moment));
    assert_eq!(f.agenda.items(q.candidates), tasks(&[a, b]));
}

#[test]
fn room_is_what_both_caps_leave() {
    let mut f = Fixture::new();
    let (first, second) = (f.memo(1), f.memo(2));
    assert_eq!(room(&f.agenda, first), P_QST_PER_MEMO);
    let pending = f.series("every day");
    f.ask(first, pending, &[], None);
    assert_eq!(room(&f.agenda, first), P_QST_PER_MEMO - 1);
    assert_eq!(room(&f.agenda, second), P_QST_PER_MEMO);
    for _ in 1..P_QST_PER_MEMO {
        let pending = f.series("every day");
        f.ask(first, pending, &[], None);
    }
    assert_eq!(room(&f.agenda, first), 0);
    assert_eq!(room(&f.agenda, second), P_QST_PER_MEMO);
}

#[test]
fn the_fourth_question_of_a_memo_is_not_asked_and_is_noted() {
    let mut f = Fixture::new();
    let memo = f.memo(1);
    for _ in 0..P_QST_PER_MEMO {
        let pending = f.series("water the plants");
        f.ask(memo, pending, &[], None);
    }
    let next_id = f.agenda.next_ids().question;
    let pending = f.series("water the plants");
    let new = Ask {
        memo,
        text: "Until when?",
        pending,
        candidates: &[],
        moment: None,
    };
    let refused = ask(&mut f.agenda, &new, Some(ts(5)));
    assert_eq!(
        refused,
        Err(AskError::Cap {
            cap: Cap::PerMemo,
            noted: true
        })
    );
    assert_eq!(waiting_for(&f.agenda, memo), P_QST_PER_MEMO);
    assert_eq!(f.agenda.next_ids().question, next_id, "no id was used");
    assert_eq!(
        f.notes(memo),
        ["Question not asked, too many for this memo: \"water the plants\""]
    );
}

#[test]
fn a_question_beyond_p_qst_max_is_not_asked_whatever_its_memo() {
    let mut f = Fixture::new();
    let mut memo = 0;
    while waiting(&f.agenda) < P_QST_MAX {
        memo += 1;
        let m = f.memo(memo);
        for _ in 0..room(&f.agenda, m) {
            let pending = f.series("a series");
            f.ask(m, pending, &[], None);
        }
    }
    assert_eq!(waiting(&f.agenda), P_QST_MAX);

    let fresh = f.memo(memo + 1);
    assert_eq!(room(&f.agenda, fresh), 0);
    let pending = f.series("the plants");
    let new = Ask {
        memo: fresh,
        text: "Until when?",
        pending,
        candidates: &[],
        moment: None,
    };
    assert_eq!(
        ask(&mut f.agenda, &new, None),
        Err(AskError::Cap {
            cap: Cap::Waiting,
            noted: true
        })
    );
    assert_eq!(waiting(&f.agenda), P_QST_MAX);
    assert_eq!(
        f.notes(fresh),
        ["Question not asked, too many waiting: \"the plants\""]
    );
}

#[test]
fn a_refusal_for_a_memo_without_a_result_says_it_was_not_noted() {
    let mut f = Fixture::new();
    let memo = rec(3);
    for _ in 0..P_QST_PER_MEMO {
        let pending = f.series("x");
        f.ask(memo, pending, &[], None);
    }
    let pending = f.series("x");
    let new = Ask {
        memo,
        text: "?",
        pending,
        candidates: &[],
        moment: None,
    };
    assert_eq!(
        ask(&mut f.agenda, &new, None),
        Err(AskError::Cap {
            cap: Cap::PerMemo,
            noted: false
        })
    );
}

// --- drop ---------------------------------------------------------------------------------------

#[test]
fn a_drop_discards_the_pending_change_and_the_memo_notes_it() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let (a, b) = (
        f.task("call the dentist", None),
        f.task("dentist bill", None),
    );
    let pending = f.change(ChangeKind::Done, "the dentist task", None);
    let id = f.ask(memo, pending, &tasks(&[a, b]), None);

    let dropped = drop_question(&mut f.agenda, id, Why::Dropped).unwrap();
    assert!(dropped.noted);
    assert_eq!((dropped.id, dropped.memo, dropped.answer), (id, memo, None));
    assert!(f.agenda.question(id).is_none());
    assert_eq!(f.agenda.changes().len(), 0, "the change was never applied");
    assert!(!f.agenda.task(a).unwrap().done && !f.agenda.task(b).unwrap().done);
    assert_eq!(f.notes(memo), ["Question dropped: \"the dentist task\""]);
    assert_eq!(drop_question(&mut f.agenda, id, Why::Dropped), None);
}

#[test]
fn a_dropped_series_question_creates_no_task() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let pending = f.series("water the plants");
    let id = f.ask(memo, pending, &[], None);
    drop_question(&mut f.agenda, id, Why::Dropped).unwrap();
    assert_eq!(f.agenda.tasks().len(), 0);
    assert_eq!(f.notes(memo), ["Question dropped: \"water the plants\""]);
}

#[test]
fn a_drop_hands_back_the_answer_recording_to_delete() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let pending = f.series("water the plants");
    let id = f.ask(memo, pending, &[], None);
    f.agenda.question_mut(id).unwrap().answer = Some(rec(40));
    let dropped = drop_question(&mut f.agenda, id, Why::Dropped).unwrap();
    assert_eq!(dropped.answer, Some(rec(40)));
}

#[test]
fn a_drop_of_a_memo_without_a_result_still_drops() {
    let mut f = Fixture::new();
    let pending = f.series("water the plants");
    let id = f.ask(rec(9), pending, &[], None);
    let dropped = drop_question(&mut f.agenda, id, Why::Dropped).unwrap();
    assert!(!dropped.noted);
    assert!(f.agenda.question(id).is_none());
}

#[test]
fn a_drop_leaves_the_state_the_journals_question_drop_makes() {
    let mut mine = Fixture::new();
    let mut theirs = Fixture::new();
    let mut ids = Vec::new();
    for f in [&mut mine, &mut theirs] {
        let memo = f.memo(7);
        let pending = f.change(ChangeKind::Done, "the dentist task", None);
        let t = f.task("call the dentist", None);
        ids.push(f.ask(memo, pending, &tasks(&[t]), None));
    }
    drop_question(&mut mine.agenda, ids[0], Why::Dropped).unwrap();
    let line = note(
        &theirs.agenda,
        theirs.agenda.question(ids[1]).unwrap(),
        Why::Dropped,
    );
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 3_000,
        op: Op::QuestionDrop {
            id: ids[1].get(),
            note: line,
        },
    };
    journal_apply(&mut theirs.agenda, &record).unwrap();
    assert_eq!(mine.notes(rec(7)), theirs.notes(rec(7)));
    assert_eq!(
        mine.agenda.questions().len(),
        theirs.agenda.questions().len()
    );
}

#[test]
fn a_note_quotes_one_line_of_at_most_forty_characters() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let long = format!("the\ndentist\ttask {}", "x".repeat(60));
    let pending = f.change(ChangeKind::Done, &long, None);
    let id = f.ask(memo, pending, &[], None);
    let q = *f.agenda.question(id).unwrap();
    let line = note(&f.agenda, &q, Why::Dropped);
    let quoted = line
        .strip_prefix("Question dropped: \"")
        .and_then(|s| s.strip_suffix('"'))
        .unwrap();
    assert_eq!(quoted.chars().count(), 40);
    assert!(quoted.starts_with("the dentist task x"));
    assert!(!line.contains('\n') && !line.contains('\t'));
}

// --- YES ----------------------------------------------------------------------------------------

#[test]
fn yes_is_offered_for_a_change_with_exactly_one_candidate() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let (a, b) = (f.task("a", None), f.task("b", None));
    let one = f.change(ChangeKind::Done, "a", None);
    let two = f.change(ChangeKind::Done, "a", None);
    let none = f.change(ChangeKind::Done, "a", None);
    let series = f.series("s");
    let reminder = f.reminder(ItemRef::Task(a), "remind me");
    let q_one = f.ask(memo, one, &tasks(&[a]), None);
    let q_two = f.ask(memo, two, &tasks(&[a, b]), None);
    let q_none = f.ask(memo, none, &[], None);
    assert!(yes_offered(&f.agenda, q_one));
    assert!(!yes_offered(&f.agenda, q_two));
    assert!(!yes_offered(&f.agenda, q_none));
    let (m8, m9) = (f.memo(8), f.memo(9));
    let q_series = f.ask(m8, series, &[], None);
    let q_reminder = f.ask(m9, reminder, &tasks(&[a]), None);
    assert!(
        !yes_offered(&f.agenda, q_series),
        "a series is not a candidate"
    );
    assert!(
        !yes_offered(&f.agenda, q_reminder),
        "only a change question offers it"
    );
    assert!(!yes_offered(&f.agenda, QuestionId::new(999).unwrap()));
}

#[test]
fn yes_refuses_a_question_it_is_not_offered_for_and_changes_nothing() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let (a, b) = (f.task("a", None), f.task("b", None));
    let pending = f.change(ChangeKind::Done, "a", None);
    let id = f.ask(memo, pending, &tasks(&[a, b]), None);
    let zone = f.zone;
    assert_eq!(
        yes(&mut f.agenda, id, zone, Some(ts(5_000))),
        Err(YesError::NotOffered)
    );
    assert_eq!(
        yes(&mut f.agenda, QuestionId::new(99).unwrap(), zone, None),
        Err(YesError::Missing)
    );
    assert!(f.agenda.question(id).is_some());
    assert!(!f.agenda.task(a).unwrap().done);
    assert_eq!(f.agenda.changes().len(), 0);
}

#[test]
fn yes_applies_the_single_candidates_change_and_records_it_on_the_memo() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let a = f.task("call the dentist", None);
    let pending = f.change(ChangeKind::Done, "the dentist task", None);
    let id = f.ask(memo, pending, &tasks(&[a]), None);
    f.agenda.question_mut(id).unwrap().answer = Some(rec(41));

    let zone = f.zone;
    let outcome = yes(&mut f.agenda, id, zone, Some(ts(5_000))).unwrap();
    let record = outcome.result.unwrap();
    assert_eq!(
        (record.kind, record.item, record.memo),
        (ChangeKind::Done, ItemRef::Task(a), memo)
    );
    assert_eq!(f.agenda.text(record.phrase), "the dentist task");
    assert_eq!(
        record.after,
        Fields::Done {
            done: true,
            done_at: Some(ts(5_000))
        }
    );
    let task = f.agenda.task(a).unwrap();
    assert!(task.done && task.done_at == Some(ts(5_000)));
    assert!(f.agenda.question(id).is_none());
    assert_eq!(outcome.dropped.answer, Some(rec(41)));
    let changes: Vec<_> = f.agenda.ids(f.agenda.memo(memo).unwrap().changes).collect();
    assert_eq!(changes, [record.id]);
    assert!(f.notes(memo).is_empty(), "an applied change needs no note");
}

#[test]
fn yes_reschedules_an_event_and_keeps_its_length() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let e = f.event("dentist", (date(2026, 11, 2), clock(9, 0)), End::Length(45));
    let pending = f.change(
        ChangeKind::RescheduleEvent,
        "the dentist",
        Some(date(2026, 11, 5)),
    );
    let id = f.ask(memo, pending, &[ItemRef::Event(e)], None);
    let zone = f.zone;
    let record = yes(&mut f.agenda, id, zone, Some(ts(5_000)))
        .unwrap()
        .result
        .unwrap();
    let event = f.agenda.event(e).unwrap();
    assert_eq!(event.start.unwrap().date, date(2026, 11, 5));
    assert_eq!(event.start.unwrap().clock, clock(9, 0));
    assert_eq!(event.end, End::Length(45));
    assert_eq!(f.agenda.change(record.id).unwrap().item, ItemRef::Event(e));
}

#[test]
fn yes_on_a_reschedule_makes_relative_reminders_pending_again() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let zone = f.zone;
    let title = f.agenda.add_text("report").unwrap();
    let mut alerted = Reminder::new(ReminderSpec::Before(30));
    alerted.state = ReminderState::Alerted;
    let reminders = f.agenda.add_reminders(&[alerted]).unwrap();
    let body = TaskBody {
        due: Some(When {
            date: date(2026, 11, 2),
            clock: clock(9, 0),
            zone,
        }),
        reminders,
        ..TaskBody::new(title, ProjectId::INBOX)
    };
    let t = f
        .agenda
        .add_task(|id| Task::new(id, body, Source::Page, ts(1_000)))
        .unwrap();
    let pending = f.change(
        ChangeKind::RescheduleTask,
        "the report",
        Some(date(2026, 11, 9)),
    );
    let id = f.ask(memo, pending, &tasks(&[t]), None);
    yes(&mut f.agenda, id, zone, Some(ts(5_000)))
        .unwrap()
        .result
        .unwrap();
    let list = f.agenda.task(t).unwrap().body.reminders;
    assert_eq!(f.agenda.reminders(list)[0].state, ReminderState::Pending);
}

#[test]
fn yes_on_a_reschedule_takes_the_fixed_reminder_of_the_old_due_day_along() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let zone = f.zone;
    let title = f.agenda.add_text("report").unwrap();
    let own = |d: CivilDate| ReminderSpec::At {
        date: d,
        clock: Clock::new(8, 30).unwrap(),
        zone,
    };
    let reminders = f
        .agenda
        .add_reminders(&[
            Reminder::new(own(date(2026, 11, 5))),
            Reminder::new(own(date(2026, 11, 3))),
        ])
        .unwrap();
    let body = TaskBody {
        due: Some(When {
            date: date(2026, 11, 5),
            clock: None,
            zone,
        }),
        reminders,
        ..TaskBody::new(title, ProjectId::INBOX)
    };
    let t = f
        .agenda
        .add_task(|id| Task::new(id, body, Source::Page, ts(1_000)))
        .unwrap();
    let pending = f.change(
        ChangeKind::RescheduleTask,
        "the report",
        Some(date(2026, 11, 4)),
    );
    let id = f.ask(memo, pending, &tasks(&[t]), None);
    yes(&mut f.agenda, id, zone, Some(ts(5_000)))
        .unwrap()
        .result
        .unwrap();
    let list = f.agenda.task(t).unwrap().body.reminders;
    let specs: Vec<_> = f.agenda.reminders(list).iter().map(|r| r.spec).collect();
    assert_eq!(specs, [own(date(2026, 11, 4)), own(date(2026, 11, 3))]);
}

#[test]
fn yes_closes_the_question_when_the_item_is_gone() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let a = f.task("call the dentist", None);
    let pending = f.change(ChangeKind::Done, "the dentist task", None);
    let id = f.ask(memo, pending, &tasks(&[a]), None);
    f.agenda.remove_task(a);

    let zone = f.zone;
    let outcome = yes(&mut f.agenda, id, zone, Some(ts(5_000))).unwrap();
    assert_eq!(outcome.result, Err(Why::ItemDeleted));
    assert!(outcome.dropped.noted);
    assert!(f.agenda.question(id).is_none());
    assert_eq!(f.agenda.changes().len(), 0);
    assert_eq!(
        f.notes(memo),
        ["Question dropped, item deleted: \"the dentist task\""]
    );
}

#[test]
fn yes_closes_the_question_when_the_item_is_already_as_asked() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let a = f.task("call the dentist", None);
    f.agenda.task_mut(a).unwrap().done = true;
    let pending = f.change(ChangeKind::Done, "the dentist task", None);
    let id = f.ask(memo, pending, &tasks(&[a]), None);
    let zone = f.zone;
    let outcome = yes(&mut f.agenda, id, zone, None).unwrap();
    assert_eq!(outcome.result, Err(Why::AlreadyAsked));
    assert_eq!(f.agenda.changes().len(), 0);
    assert_eq!(
        f.notes(memo),
        ["Question closed, nothing to change: \"the dentist task\""]
    );
}

#[test]
fn yes_closes_the_question_when_the_change_cannot_be_placed() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let a = f.task("undated", None);
    let pending = Pending::Change {
        kind: ChangeKind::RescheduleTask,
        phrase: f.agenda.add_text("the undated task").unwrap(),
        new_date: None,
        new_clock: clock(10, 0),
        origin: Origin::Explicit,
    };
    let id = f.ask(memo, pending, &tasks(&[a]), None);
    let zone = f.zone;
    let outcome = yes(&mut f.agenda, id, zone, None).unwrap();
    assert_eq!(outcome.result, Err(Why::CannotApply));
    assert_eq!(f.agenda.task(a).unwrap().body.due, None);
    assert!(f.agenda.question(id).is_none());
}

// --- expiry -------------------------------------------------------------------------------------

#[test]
fn expire_drops_only_a_question_about_a_moment_that_has_passed() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let t = f.task("t", None);
    let passed = {
        let p = f.reminder(ItemRef::Task(t), "remind me at nine");
        f.ask(memo, p, &[], Some(ts(9_999)))
    };
    let now_exactly = {
        let p = f.reminder(ItemRef::Task(t), "remind me now");
        f.ask(memo, p, &[], Some(ts(10_000)))
    };
    let (m8, m9) = (f.memo(8), f.memo(9));
    let future = {
        let p = f.reminder(ItemRef::Task(t), "remind me later");
        f.ask(m8, p, &[], Some(ts(10_001)))
    };
    let no_moment = {
        let p = f.series("water the plants");
        f.ask(m9, p, &[], None)
    };
    f.agenda.question_mut(passed).unwrap().answer = Some(rec(50));

    assert_eq!(expired(&f.agenda, Some(ts(10_000))), [passed]);
    let dropped = expire(&mut f.agenda, Some(ts(10_000)));
    assert_eq!(dropped.len(), 1);
    assert_eq!((dropped[0].id, dropped[0].answer), (passed, Some(rec(50))));
    assert!(dropped[0].noted);
    assert!(f.agenda.question(passed).is_none());
    for kept in [now_exactly, future, no_moment] {
        assert!(f.agenda.question(kept).is_some());
    }
    assert_eq!(f.notes(memo), ["Question expired: \"remind me at nine\""]);
}

#[test]
fn a_waiting_question_has_no_time_limit() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let pending = f.series("water the plants");
    let id = f.ask(memo, pending, &[], None);
    let year = 365 * 86_400;
    assert!(expire(&mut f.agenda, Some(ts(2_000 + 50 * year))).is_empty());
    assert!(f.agenda.question(id).is_some());
}

#[test]
fn nothing_expires_while_the_clock_is_not_set() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let t = f.task("t", None);
    let p = f.reminder(ItemRef::Task(t), "remind me");
    let id = f.ask(memo, p, &[], Some(ts(1)));
    assert!(expired(&f.agenda, None).is_empty());
    assert!(expire(&mut f.agenda, None).is_empty());
    assert!(f.agenda.question(id).is_some());
}

// --- deleted candidates -------------------------------------------------------------------------

#[test]
fn a_deleted_candidate_leaves_the_question_and_yes_may_become_offered() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let (a, b) = (f.task("a", None), f.task("b", None));
    let pending = f.change(ChangeKind::Done, "a", None);
    let id = f.ask(memo, pending, &tasks(&[a, b]), None);
    assert!(!yes_offered(&f.agenda, id));

    f.agenda.remove_task(a);
    assert!(item_deleted(&mut f.agenda, ItemRef::Task(a)).is_empty());
    let q = f.agenda.question(id).unwrap();
    assert_eq!(f.agenda.items(q.candidates), tasks(&[b]));
    assert!(yes_offered(&f.agenda, id));
    assert!(f.notes(memo).is_empty());
}

#[test]
fn a_question_whose_last_candidate_is_deleted_is_dropped_with_a_note() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let a = f.task("a", None);
    let pending = f.change(ChangeKind::Done, "the dentist task", None);
    let id = f.ask(memo, pending, &tasks(&[a]), None);
    f.agenda.question_mut(id).unwrap().answer = Some(rec(60));

    f.agenda.remove_task(a);
    let dropped = item_deleted(&mut f.agenda, ItemRef::Task(a));
    assert_eq!(dropped.len(), 1);
    assert_eq!((dropped[0].id, dropped[0].answer), (id, Some(rec(60))));
    assert!(f.agenda.question(id).is_none());
    assert_eq!(
        f.notes(memo),
        ["Question dropped, item deleted: \"the dentist task\""]
    );
}

#[test]
fn a_reminder_question_about_a_deleted_item_is_dropped_others_stay() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let (t, other) = (f.task("t", None), f.task("other", None));
    let about_t = {
        let p = f.reminder(ItemRef::Task(t), "remind me");
        f.ask(memo, p, &[], None)
    };
    let about_other = {
        let p = f.reminder(ItemRef::Task(other), "remind me too");
        f.ask(memo, p, &[], None)
    };
    let series = {
        let p = f.series("water the plants");
        f.ask(memo, p, &[], None)
    };
    f.agenda.remove_task(t);
    let dropped = item_deleted(&mut f.agenda, ItemRef::Task(t));
    assert_eq!(dropped.iter().map(|d| d.id).collect::<Vec<_>>(), [about_t]);
    assert!(f.agenda.question(about_other).is_some() && f.agenda.question(series).is_some());
}

#[test]
fn an_event_candidate_is_told_apart_from_a_task_with_the_same_number() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let t = f.task("t", None);
    let e = f.event("e", (date(2026, 11, 2), None), End::Point);
    assert_eq!(t.get(), e.get(), "the numbers collide");
    let pending = f.change(ChangeKind::Done, "x", None);
    let id = f.ask(memo, pending, &[ItemRef::Task(t), ItemRef::Event(e)], None);
    f.agenda.remove_event(e);
    item_deleted(&mut f.agenda, ItemRef::Event(e));
    let q = f.agenda.question(id).unwrap();
    assert_eq!(f.agenda.items(q.candidates), tasks(&[t]));
}

#[test]
fn the_errors_display_without_any_text_of_the_memo() {
    assert_eq!(
        YesError::Agenda(Error::TooLong).to_string(),
        "too long to store"
    );
    assert_eq!(YesError::Missing.to_string(), "no such question");
    let cap = AskError::Cap {
        cap: Cap::Waiting,
        noted: false,
    };
    assert_eq!(cap.to_string(), "too many questions");
    assert_eq!(AskError::from(Error::Missing).to_string(), "not found");
}

#[test]
fn a_note_trims_the_ends_of_the_quoted_words() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let pending = f.change(ChangeKind::Done, "  \n the dentist task \t\n", None);
    let id = f.ask(memo, pending, &[], None);
    drop_question(&mut f.agenda, id, Why::Dropped).unwrap();
    assert_eq!(f.notes(memo), ["Question dropped: \"the dentist task\""]);
}

#[test]
fn yes_sets_the_new_moment_in_the_zone_it_is_given() {
    let mut f = Fixture::new();
    let memo = f.memo(7);
    let t = f.task("report", Some((date(2026, 11, 2), clock(9, 0))));
    let pending = f.change(
        ChangeKind::RescheduleTask,
        "the report",
        Some(date(2026, 11, 9)),
    );
    let id = f.ask(memo, pending, &tasks(&[t]), None);
    let london = f.agenda.intern_zone("Europe/London").unwrap();
    assert_ne!(london, f.zone);
    yes(&mut f.agenda, id, london, Some(ts(5_000)))
        .unwrap()
        .result
        .unwrap();
    let due = f.agenda.task(t).unwrap().body.due.unwrap();
    assert_eq!(
        (due.date, due.clock, due.zone),
        (date(2026, 11, 9), clock(9, 0), london)
    );
}
