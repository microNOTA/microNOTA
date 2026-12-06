// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The small hours at the check: a memo recorded on Wed
//! 2026-11-04 between midnight and 06:00 that places an item by "tomorrow" (the model's Thu 11-05)
//! has the item on the day that has just begun; nothing else moves.

use super::*;
use crate::agenda::model::DayWord;
use crate::organise::answer::check::{DateKind, DateRes};
use crate::params::K_QST_DAY_CANDIDATES;

fn recorded_at(hour: u8, minute: u8) -> Fx {
    Fx {
        recorded: Some(LocalDateTime {
            date: d(2026, 11, 4),
            clock: c(hour, minute),
        }),
        ..Fx::new()
    }
}

fn res(kind: DateKind, off: i64, shifted: bool) -> DateRes {
    DateRes {
        kind,
        off: Some(off),
        shifted,
        asked: shifted,
    }
}

fn remind_at(date: &str, time: &str) -> ReminderSpec {
    let day = CivilDate::parse(date).unwrap();
    ReminderSpec::At {
        date: day,
        clock: Clock::parse(time).unwrap(),
    }
}

fn tomorrow_task() -> TaskDraft {
    let t = due("Call Lambert", "2026-11-05", DateOrigin::Tomorrow);
    reminding(t, remind_on("2026-11-05", Some("08:30")))
}

#[test]
fn a_task_due_tomorrow_recorded_at_ten_past_midnight_is_due_today_with_its_reminder() {
    let checked = recorded_at(0, 10).run(with_task(tomorrow_task()));
    let task = &checked.tasks[0];
    assert_eq!(task.due.date, Some(d(2026, 11, 4)));
    assert_eq!(task.due.origin, DateOrigin::Tomorrow);
    assert_eq!(task.reminders, [remind_at("2026-11-04", "08:30")]);
    assert_eq!(
        checked.resolutions,
        [res(DateKind::Tomorrow, 0, true)],
        "the field log says it moved and where it landed"
    );
    assert!(checked.notes.is_empty());
}

#[test]
fn an_event_tomorrow_moves_with_its_end_and_its_reminders_on_that_day_only() {
    let e = EventDraft {
        start_date: s("2026-11-05"),
        start_time: s("09:00"),
        end_date: s("2026-11-05"),
        end_time: s("10:30"),
        date_origin: DateOrigin::Tomorrow,
        reminders: vec![
            remind_on("2026-11-05", Some("08:00")),
            remind_on("2026-11-03", Some("18:00")),
            ReminderDraft {
                before_minutes: Some(15),
                question: None,
                ..reminder()
            },
        ],
        ..event("Dentist")
    };
    let checked = recorded_at(2, 30).run(with_event(e));
    let event = &checked.events[0];
    assert_eq!(event.start.date, Some(d(2026, 11, 4)));
    assert_eq!(event.start.clock, Some(c(9, 0)));
    assert_eq!(
        event.end,
        EventEnd::Until {
            date: d(2026, 11, 4),
            clock: Some(c(10, 30))
        }
    );
    assert_eq!(
        event.reminders,
        [
            remind_at("2026-11-04", "08:00"),
            remind_at("2026-11-03", "18:00"),
            ReminderSpec::Before(15)
        ],
        "only the reminder on the event's day follows it"
    );
    assert_eq!(checked.resolutions, [res(DateKind::Tomorrow, 0, true)]);
}

#[test]
fn the_day_after_tomorrow_moves_one_day_too() {
    let t = due("Taxes", "2026-11-06", DateOrigin::DayAfterTomorrow);
    let checked = recorded_at(5, 50).run(with_task(t));
    assert_eq!(checked.tasks[0].due.date, Some(d(2026, 11, 5)));
    assert_eq!(checked.resolutions, [res(DateKind::DayAfter, 1, true)]);
}

#[test]
fn a_reminder_alone_tomorrow_is_moved_and_gives_the_task_the_day_that_has_begun() {
    let t = TaskDraft {
        date_origin: DateOrigin::Tomorrow,
        ..reminding(task("Call Lambert"), remind_on("2026-11-05", Some("08:30")))
    };
    let checked = recorded_at(2, 30).run(with_task(t));
    let task = &checked.tasks[0];
    assert_eq!(task.due.date, Some(d(2026, 11, 4)));
    assert_eq!(task.due.clock, None);
    assert_eq!(task.reminders, [remind_at("2026-11-04", "08:30")]);
    assert_eq!(
        checked.resolutions,
        [DateRes {
            kind: DateKind::Nothing,
            off: None,
            shifted: true,
            asked: true
        }]
    );
}

#[test]
fn the_window_runs_from_midnight_up_to_but_not_including_six() {
    let moved = |hour, minute| {
        let checked = recorded_at(hour, minute).run(with_task(tomorrow_task()));
        (checked.tasks[0].due.date.unwrap(), checked.resolutions[0])
    };
    assert_eq!(moved(0, 0).0, d(2026, 11, 4));
    assert_eq!(moved(5, 59).0, d(2026, 11, 4));
    for (hour, minute) in [(6, 0), (6, 10), (12, 0), (23, 59)] {
        let (date, resolution) = moved(hour, minute);
        assert_eq!(date, d(2026, 11, 5), "{hour}:{minute}");
        assert_eq!(resolution, res(DateKind::Tomorrow, 1, false));
    }
}

#[test]
fn a_memo_without_a_clock_is_untouched() {
    let fx = Fx {
        recorded: None,
        ..Fx::new()
    };
    let checked = fx.run(with_task(tomorrow_task()));
    assert_eq!(
        checked.tasks[0].due.date, None,
        "a relative date needs a clock"
    );
    assert_eq!(kinds(&checked), [NoteKind::DateDropped]);
    assert!(checked.resolutions.iter().all(|r| !r.shifted));
}

#[test]
fn only_the_items_that_used_the_word_move() {
    let tasks = vec![
        tomorrow_task(),
        due("Named", "2026-11-05", DateOrigin::Explicit),
        due("Thursday", "2026-11-05", DateOrigin::Relative),
        TaskDraft {
            due_time: s("17:00"),
            ..task("Later today")
        },
        TaskDraft {
            reminders: vec![remind_on("2026-11-05", Some("09:00"))],
            ..task("Reminded")
        },
    ];
    let events = vec![
        EventDraft {
            date_origin: DateOrigin::Tomorrow,
            start_date: s("2026-11-05"),
            ..event("Tomorrow's")
        },
        at("Explicit's", "2026-11-05", Some("10:00")),
    ];
    let checked = recorded_at(1, 0).run(Round1 {
        tasks,
        events,
        ..memo()
    });
    let days: Vec<_> = checked.tasks.iter().map(|t| t.due.date.unwrap()).collect();
    assert_eq!(
        days,
        [
            d(2026, 11, 4),
            d(2026, 11, 5),
            d(2026, 11, 5),
            d(2026, 11, 4),
            d(2026, 11, 5)
        ]
    );
    assert_eq!(
        checked.tasks[4].reminders,
        [remind_at("2026-11-05", "09:00")]
    );
    assert_eq!(checked.events[0].start.date, Some(d(2026, 11, 4)));
    assert_eq!(checked.events[1].start.date, Some(d(2026, 11, 5)));
    let flags: Vec<_> = checked.resolutions.iter().map(|r| r.shifted).collect();
    assert_eq!(flags, [true, false, false, false, false, true, false]);
}

#[test]
fn an_explicit_date_beside_tomorrow_stays() {
    let tasks = vec![
        due("Explicit", "2026-11-05", DateOrigin::Explicit),
        due("Word", "2026-11-05", DateOrigin::Tomorrow),
    ];
    let checked = recorded_at(3, 0).run(Round1 { tasks, ..memo() });
    assert_eq!(checked.tasks[0].due.date, Some(d(2026, 11, 5)));
    assert_eq!(checked.tasks[1].due.date, Some(d(2026, 11, 4)));
}

#[test]
fn a_change_with_the_word_is_stored_as_relative_and_not_moved() {
    let change = ChangeDraft {
        new_date: s("2026-11-05"),
        date_origin: DateOrigin::Tomorrow,
        ..change(ChangeKind::RescheduleTask, "the dentist task")
    };
    let checked = recorded_at(2, 0).run(Round1 {
        changes: vec![change],
        ..memo()
    });
    assert_eq!(checked.changes[0].new_date, Some(d(2026, 11, 5)));
    assert_eq!(checked.changes[0].origin, DateOrigin::Relative);
}

#[test]
fn the_word_origins_are_read_from_an_answer_and_the_schema_offers_them() {
    let body = r#"{"title":"T","due_date":"2026-11-05","date_origin":"day_after_tomorrow"}"#;
    #[derive(serde::Deserialize)]
    struct Probe {
        date_origin: DateOrigin,
    }
    let probe: Probe = serde_json::from_str(body).unwrap();
    assert_eq!(probe.date_origin, DateOrigin::DayAfterTomorrow);
    assert_eq!(
        serde_json::from_str::<Probe>(r#"{"date_origin":"tomorrow"}"#)
            .unwrap()
            .date_origin,
        DateOrigin::Tomorrow
    );
    let schema = crate::organise::schema::ROUND1;
    assert!(schema.contains("\"tomorrow\"") && schema.contains("\"day_after_tomorrow\""));
}

// --- the question -----------------------------------------------------------

fn tomorrow_event(title: &str) -> EventDraft {
    EventDraft {
        date_origin: DateOrigin::Tomorrow,
        start_date: s("2026-11-05"),
        start_time: s("15:00"),
        ..event(title)
    }
}

fn day_questions(checked: &Checked) -> Vec<&crate::organise::answer::check::QuestionDraft> {
    checked
        .questions
        .iter()
        .filter(|q| q.kind == QuestionKind::Day)
        .collect()
}

#[test]
fn the_moved_items_raise_one_question_with_both_days_and_no_words_of_the_model() {
    let checked = recorded_at(0, 10).run(Round1 {
        tasks: vec![tomorrow_task()],
        events: vec![tomorrow_event("Dentist")],
        ..memo()
    });
    let questions = day_questions(&checked);
    assert_eq!(questions.len(), 1, "one for the memo");
    assert_eq!(questions[0].text, "", "the device words it from its tables");
    assert_eq!(
        questions[0].pending,
        Pending::Day {
            word: DayWord::Tomorrow,
            began: d(2026, 11, 4),
            other: d(2026, 11, 5),
            items: vec![ItemRef::Task(0), ItemRef::Event(0)],
        }
    );
    assert!(checked.resolutions.iter().all(|r| r.shifted && r.asked));
}

#[test]
fn the_day_after_tomorrow_asks_between_its_own_two_days() {
    let t = due("Taxes", "2026-11-06", DateOrigin::DayAfterTomorrow);
    let checked = recorded_at(5, 50).run(with_task(t));
    assert_eq!(
        day_questions(&checked)[0].pending,
        Pending::Day {
            word: DayWord::DayAfter,
            began: d(2026, 11, 5),
            other: d(2026, 11, 6),
            items: vec![ItemRef::Task(0)],
        }
    );
}

#[test]
fn a_reminder_alone_is_a_candidate_on_the_day_it_gave_the_task() {
    let t = TaskDraft {
        date_origin: DateOrigin::Tomorrow,
        ..reminding(task("Call Lambert"), remind_on("2026-11-05", Some("08:30")))
    };
    let checked = recorded_at(2, 30).run(with_task(t));
    assert_eq!(
        day_questions(&checked)[0].pending,
        Pending::Day {
            word: DayWord::Tomorrow,
            began: d(2026, 11, 4),
            other: d(2026, 11, 5),
            items: vec![ItemRef::Task(0)],
        }
    );
}

#[test]
fn only_the_first_word_class_is_asked_and_the_others_are_moved_without_a_question() {
    let tasks = vec![
        due("Later", "2026-11-06", DateOrigin::DayAfterTomorrow),
        tomorrow_task(),
        due("Again", "2026-11-05", DateOrigin::Tomorrow),
    ];
    let checked = recorded_at(1, 0).run(Round1 { tasks, ..memo() });
    let questions = day_questions(&checked);
    assert_eq!(questions.len(), 1);
    assert_eq!(
        questions[0].pending,
        Pending::Day {
            word: DayWord::DayAfter,
            began: d(2026, 11, 5),
            other: d(2026, 11, 6),
            items: vec![ItemRef::Task(0)],
        }
    );
    let flags: Vec<_> = checked
        .resolutions
        .iter()
        .map(|r| (r.shifted, r.asked))
        .collect();
    assert_eq!(flags, [(true, true), (true, false), (true, false)]);
}

#[test]
fn nothing_moved_nothing_asked() {
    for fx in [
        recorded_at(6, 10),
        Fx {
            recorded: None,
            ..Fx::new()
        },
    ] {
        let checked = fx.run(with_task(tomorrow_task()));
        assert!(day_questions(&checked).is_empty());
        assert!(checked.resolutions.iter().all(|r| !r.asked));
    }
    let checked = recorded_at(0, 10).run(Round1 {
        tasks: vec![
            due("Named", "2026-11-05", DateOrigin::Explicit),
            due("Thursday", "2026-11-05", DateOrigin::Relative),
        ],
        ..memo()
    });
    assert!(day_questions(&checked).is_empty());
}

#[test]
fn a_repeating_task_is_moved_but_not_a_candidate() {
    let t = TaskDraft {
        repeat: Some(RepeatDraft {
            every: RepeatUnit::Week,
            interval: 1,
            weekdays: vec![],
            month_day: None,
            until_date: s("2026-12-31"),
            phrase: s("every week"),
            until_question: "Until when?".into(),
            rule_question: None,
        }),
        ..tomorrow_task()
    };
    let checked = recorded_at(0, 10).run(with_task(t));
    assert!(day_questions(&checked).is_empty());
}

#[test]
fn at_most_sixteen_items_are_asked_and_the_rest_keep_the_provisional_day_in_the_log() {
    let tasks: Vec<_> = (0..P_ITEMS_MAX)
        .map(|n| due(&format!("Task {n}"), "2026-11-05", DateOrigin::Tomorrow))
        .collect();
    let events: Vec<_> = (0..7)
        .map(|n| tomorrow_event(&format!("Event {n}")))
        .collect();
    let checked = recorded_at(0, 10).run(Round1 {
        tasks,
        events,
        ..memo()
    });
    let Pending::Day { items, .. } = &day_questions(&checked)[0].pending else {
        panic!("a day question");
    };
    assert_eq!(items.len(), K_QST_DAY_CANDIDATES);
    assert_eq!(items.last(), Some(&ItemRef::Event(5)));
    assert_eq!(checked.resolutions.len(), 17);
    assert_eq!(checked.resolutions.iter().filter(|r| r.shifted).count(), 17);
    let asked: Vec<_> = checked.resolutions.iter().map(|r| r.asked).collect();
    assert_eq!(asked.iter().filter(|a| **a).count(), 16);
    assert!(!asked[16], "the last one was moved, not asked");
}

#[test]
fn the_question_counts_against_the_memos_questions_and_is_the_one_a_full_memo_does_not_ask() {
    let asking = |n: usize| TaskDraft {
        reminders: vec![reminder()],
        ..task(&format!("Remind {n}"))
    };
    let mut tasks: Vec<_> = (0..P_QST_PER_MEMO).map(asking).collect();
    tasks.push(tomorrow_task());
    let checked = recorded_at(0, 10).run(Round1 { tasks, ..memo() });
    assert_eq!(checked.questions.len(), P_QST_PER_MEMO);
    assert!(day_questions(&checked).is_empty());
    assert!(checked.resolutions.iter().all(|r| !r.asked));
    assert_eq!(kinds(&checked), [NoteKind::QuestionDropped]);
    assert_eq!(checked.tasks[P_QST_PER_MEMO].due.date, Some(d(2026, 11, 4)));

    let mut tasks: Vec<_> = (0..P_QST_PER_MEMO - 1).map(asking).collect();
    tasks.push(tomorrow_task());
    let checked = recorded_at(0, 10).run(Round1 { tasks, ..memo() });
    assert_eq!(checked.questions.len(), P_QST_PER_MEMO);
    assert_eq!(day_questions(&checked).len(), 1, "two and the day question");
}

#[test]
fn the_questions_waiting_in_all_are_counted_too() {
    let fx = Fx {
        waiting: P_QST_MAX,
        ..recorded_at(0, 10)
    };
    let checked = fx.run(with_task(tomorrow_task()));
    assert!(checked.questions.is_empty());
    assert_eq!(kinds(&checked), [NoteKind::QuestionDropped]);
}
