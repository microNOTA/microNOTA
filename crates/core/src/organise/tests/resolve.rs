// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The verdicts of the follow-up and of an answer round against the offered candidates: one test per
//! branch of the verdict rules.

use crate::agenda::model::{EventId, ItemRef, TaskId};
use crate::date::{CivilDate, Clock};
use crate::organise::answer::check::ChangeItem;
use crate::organise::request::{Candidate, CandidateSet};
use crate::organise::resolve::{
    answer_round, follow_up, settle, AnswerVerdict, Inconsistent, Offer, Offers, Verdict,
    DEVICE_QUESTION,
};
use crate::organise::schema::{
    AnswerRound, ChangeKind, ChangeMatch, DateOrigin, FollowUp, Resolution,
};
use crate::params::P_EDIT_CANDIDATES;

fn task(n: u32) -> ItemRef {
    ItemRef::Task(TaskId::new(n).expect("valid id"))
}

fn event(n: u32) -> ItemRef {
    ItemRef::Event(EventId::new(n).expect("valid id"))
}

fn offer(item: ItemRef, title: &str) -> Offer {
    Offer {
        item,
        shown: Candidate {
            title: title.into(),
            project: None,
            date: None,
            clock: None,
            event: false,
        },
    }
}

/// Three open tasks (ids 11 to 13), one done task (21) and two events (31, 32).
fn offers() -> Offers {
    Offers {
        open_tasks: vec![
            offer(task(11), "Call the dentist"),
            offer(task(12), "Dentist invoice"),
            offer(task(13), "Buy milk"),
        ],
        done_tasks: vec![offer(task(21), "Pay rent")],
        events: vec![offer(event(31), "Lunch"), offer(event(32), "Dinner")],
        items: vec![],
    }
}

fn change(kind: ChangeKind) -> ChangeItem {
    ChangeItem {
        kind,
        phrase: "the thing".into(),
        all: false,
        new_date: CivilDate::new(2026, 10, 25),
        new_time: None,
        origin: DateOrigin::Explicit,
    }
}

fn entry(change: i64, matched: Option<i64>, clear: bool, possible: &[i64]) -> ChangeMatch {
    ChangeMatch {
        change,
        matches: matched.into_iter().collect(),
        clear,
        possible: possible.to_vec(),
        question: None,
    }
}

fn asking(mut entry: ChangeMatch, text: &str) -> ChangeMatch {
    entry.question = Some(text.into());
    entry
}

fn reply(entries: Vec<ChangeMatch>) -> FollowUp {
    FollowUp { changes: entries }
}

fn one(kind: ChangeKind, entries: Vec<ChangeMatch>) -> Result<Verdict, Inconsistent> {
    let mut all = follow_up(&[change(kind)], &offers(), &reply(entries));
    assert_eq!(all.len(), 1);
    all.remove(0)
}

#[test]
fn one_clear_match_is_applied() {
    let verdict = one(ChangeKind::Done, vec![entry(0, Some(2), true, &[])]);
    assert_eq!(verdict, Ok(Verdict::Apply(vec![task(12)])));
}

#[test]
fn a_clear_match_may_repeat_itself_in_possible() {
    let verdict = one(ChangeKind::Done, vec![entry(0, Some(2), true, &[2, 2])]);
    assert_eq!(verdict, Ok(Verdict::Apply(vec![task(12)])));
}

#[test]
fn several_possible_candidates_make_a_question_with_the_models_text() {
    let verdict = one(
        ChangeKind::RescheduleTask,
        vec![asking(
            entry(0, None, false, &[1, 2]),
            "Which dentist task?",
        )],
    );
    assert_eq!(
        verdict,
        Ok(Verdict::Ask {
            text: "Which dentist task?".into(),
            candidates: vec![task(11), task(12)],
        })
    );
}

#[test]
fn a_match_that_is_not_clear_is_a_question_with_that_candidate_first() {
    let verdict = one(
        ChangeKind::Done,
        vec![asking(entry(0, Some(3), false, &[1]), "Did you mean milk?")],
    );
    assert_eq!(
        verdict,
        Ok(Verdict::Ask {
            text: "Did you mean milk?".into(),
            candidates: vec![task(13), task(11)],
        })
    );
}

#[test]
fn a_single_possible_candidate_is_a_question_never_a_guess() {
    let verdict = one(
        ChangeKind::Done,
        vec![asking(entry(0, None, false, &[3]), "Did you mean milk?")],
    );
    assert_eq!(
        verdict,
        Ok(Verdict::Ask {
            text: "Did you mean milk?".into(),
            candidates: vec![task(13)],
        })
    );
}

#[test]
fn no_possible_candidate_is_not_found_and_needs_no_text() {
    let verdict = one(ChangeKind::Done, vec![entry(0, None, false, &[])]);
    assert_eq!(verdict, Ok(Verdict::NotFound));
}

#[test]
fn each_kind_numbers_its_own_list() {
    assert_eq!(
        one(ChangeKind::Reopen, vec![entry(0, Some(1), true, &[])]),
        Ok(Verdict::Apply(vec![task(21)]))
    );
    assert_eq!(
        one(
            ChangeKind::RescheduleEvent,
            vec![entry(0, Some(2), true, &[])]
        ),
        Ok(Verdict::Apply(vec![event(32)]))
    );
    assert_eq!(
        one(ChangeKind::Reopen, vec![entry(0, Some(2), true, &[])]),
        Err(Inconsistent),
        "the done list has one entry"
    );
}

// --- several candidates -------------------------------------

fn dated(item: ItemRef, title: &str, date: Option<CivilDate>, clock: Option<Clock>) -> Offer {
    Offer {
        item,
        shown: Candidate {
            title: title.into(),
            project: None,
            date,
            clock,
            event: matches!(item, ItemRef::Event(_)),
        },
    }
}

fn several(numbers: &[i64], clear: bool) -> ChangeMatch {
    ChangeMatch {
        change: 0,
        matches: numbers.to_vec(),
        clear,
        possible: numbers.to_vec(),
        question: None,
    }
}

/// `kind` over these offers (as the list of its own kind), the change marked `all` or not.
fn judged(
    kind: ChangeKind,
    all: bool,
    list: Vec<Offer>,
    entry: ChangeMatch,
) -> Result<Verdict, Inconsistent> {
    let mut offers = Offers::default();
    match CandidateSet::of(kind) {
        CandidateSet::Events => offers.events = list,
        CandidateSet::Items => offers.items = list,
        _ => offers.open_tasks = list,
    }
    let mut item = change(kind);
    item.all = all;
    follow_up(&[item], &offers, &reply(vec![entry])).remove(0)
}

fn milk_twice() -> Vec<Offer> {
    vec![
        dated(task(11), "Buy milk", None, None),
        dated(task(12), "  buy   MILK ", None, None),
        dated(task(13), "Call the dentist", None, None),
    ]
}

#[test]
fn a_change_marked_all_applies_to_the_same_task_listed_twice_without_a_question() {
    assert_eq!(
        judged(ChangeKind::Done, true, milk_twice(), several(&[1, 2], true)),
        Ok(Verdict::Apply(vec![task(11), task(12)]))
    );
}

#[test]
fn a_number_named_twice_counts_once() {
    assert_eq!(
        judged(
            ChangeKind::Done,
            false,
            milk_twice(),
            several(&[2, 2], true)
        ),
        Ok(Verdict::Apply(vec![task(12)]))
    );
}

#[test]
fn several_clear_numbers_without_all_are_a_question_even_for_the_same_item() {
    assert_eq!(
        judged(
            ChangeKind::Done,
            false,
            milk_twice(),
            several(&[1, 2], true)
        ),
        Ok(Verdict::Ask {
            text: String::new(),
            candidates: vec![task(11), task(12)],
        }),
        "the device words it: the model was sure and gave no question"
    );
}

#[test]
fn all_over_different_items_is_a_question_with_the_models_text_when_it_has_one() {
    let mut entry = several(&[1, 3], true);
    assert_eq!(
        judged(ChangeKind::Done, true, milk_twice(), entry.clone()),
        Ok(Verdict::Ask {
            text: String::new(),
            candidates: vec![task(11), task(13)],
        })
    );
    entry.question = Some("Both of these?".into());
    assert_eq!(
        judged(ChangeKind::Done, true, milk_twice(), entry),
        Ok(Verdict::Ask {
            text: "Both of these?".into(),
            candidates: vec![task(11), task(13)],
        })
    );
}

#[test]
fn the_same_title_on_another_day_is_another_item() {
    let day = |d| CivilDate::new(2026, 10, d);
    let list = vec![
        dated(task(11), "Buy milk", day(23), None),
        dated(task(12), "Buy milk", day(24), None),
        dated(task(13), "Buy milk", day(23), Clock::new(9, 0)),
    ];
    assert!(matches!(
        judged(ChangeKind::Done, true, list.clone(), several(&[1, 2], true)),
        Ok(Verdict::Ask { .. })
    ));
    assert_eq!(
        judged(ChangeKind::Done, true, list, several(&[1, 3], true)),
        Ok(Verdict::Apply(vec![task(11), task(13)])),
        "a task's time of day does not make it another"
    );
}

#[test]
fn two_events_of_one_name_are_the_same_only_at_the_same_start() {
    let day = CivilDate::new(2026, 10, 23);
    let list = vec![
        dated(event(31), "Lunch", day, Clock::new(12, 0)),
        dated(event(32), "Lunch", day, Clock::new(12, 0)),
        dated(event(33), "Lunch", day, Clock::new(18, 0)),
    ];
    assert_eq!(
        judged(
            ChangeKind::RescheduleEvent,
            true,
            list.clone(),
            several(&[1, 2], true)
        ),
        Ok(Verdict::Apply(vec![event(31), event(32)]))
    );
    assert!(matches!(
        judged(
            ChangeKind::RescheduleEvent,
            true,
            list,
            several(&[1, 3], true)
        ),
        Ok(Verdict::Ask { .. })
    ));
}

#[test]
fn a_task_and_an_event_of_one_name_are_not_the_same_item() {
    let list = vec![
        dated(task(11), "Climbing", None, None),
        dated(event(31), "Climbing", None, None),
    ];
    assert!(matches!(
        judged(ChangeKind::Delete, true, list, several(&[1, 2], true)),
        Ok(Verdict::Ask { .. })
    ));
}

#[test]
fn several_matches_with_a_number_outside_the_list_or_possible_beyond_them_are_inconsistent() {
    assert_eq!(
        judged(ChangeKind::Done, true, milk_twice(), several(&[1, 9], true)),
        Err(Inconsistent)
    );
    let mut wider = several(&[1, 2], true);
    wider.possible = vec![1, 2, 3];
    assert_eq!(
        judged(ChangeKind::Done, true, milk_twice(), wider),
        Err(Inconsistent),
        "clear says these and no other"
    );
}

#[test]
fn several_matches_that_are_not_clear_are_a_question_with_all_of_them() {
    let mut entry = several(&[1, 2], false);
    entry.question = Some("Which one?".into());
    assert_eq!(
        judged(ChangeKind::Done, true, milk_twice(), entry),
        Ok(Verdict::Ask {
            text: "Which one?".into(),
            candidates: vec![task(11), task(12)],
        })
    );
}

#[test]
fn the_last_round_keeps_the_candidates_of_a_reply_that_names_several() {
    let mut item = change(ChangeKind::Done);
    item.all = true;
    let offers = Offers {
        open_tasks: milk_twice(),
        ..Offers::default()
    };
    let bad = several(&[1, 2, 9], true);
    let verdicts = settle(&[item], &offers, &reply(vec![bad]));
    assert_eq!(
        verdicts,
        vec![Verdict::Ask {
            text: String::new(),
            candidates: vec![task(11), task(12)],
        }]
    );
}

#[test]
fn clear_without_a_match_is_inconsistent() {
    assert_eq!(
        one(ChangeKind::Done, vec![entry(0, None, true, &[])]),
        Err(Inconsistent)
    );
}

#[test]
fn a_number_outside_the_list_is_inconsistent() {
    for number in [0, 4, -1] {
        assert_eq!(
            one(ChangeKind::Done, vec![entry(0, Some(number), true, &[])]),
            Err(Inconsistent),
            "match {number}"
        );
        assert_eq!(
            one(
                ChangeKind::Done,
                vec![asking(entry(0, None, false, &[1, number]), "Which?")]
            ),
            Err(Inconsistent),
            "possible {number}"
        );
    }
}

#[test]
fn clear_with_another_candidate_possible_is_inconsistent() {
    assert_eq!(
        one(ChangeKind::Done, vec![entry(0, Some(1), true, &[1, 2])]),
        Err(Inconsistent)
    );
}

#[test]
fn a_question_needs_the_models_text() {
    assert_eq!(
        one(ChangeKind::Done, vec![entry(0, None, false, &[1, 2])]),
        Err(Inconsistent)
    );
    assert_eq!(
        one(
            ChangeKind::Done,
            vec![asking(entry(0, None, false, &[1, 2]), "  \n ")]
        ),
        Err(Inconsistent),
        "white space is no text"
    );
}

#[test]
fn a_change_needs_exactly_one_entry() {
    assert_eq!(one(ChangeKind::Done, vec![]), Err(Inconsistent));
    assert_eq!(
        one(
            ChangeKind::Done,
            vec![entry(0, Some(1), true, &[]), entry(0, Some(2), true, &[])]
        ),
        Err(Inconsistent)
    );
    assert_eq!(
        one(ChangeKind::Done, vec![entry(1, Some(1), true, &[])]),
        Err(Inconsistent),
        "an entry for another change does not count"
    );
    assert_eq!(
        one(
            ChangeKind::Done,
            vec![entry(0, Some(1), true, &[]), entry(7, Some(1), true, &[])]
        ),
        Ok(Verdict::Apply(vec![task(11)])),
        "an entry for no change is ignored"
    );
}

#[test]
fn changes_are_judged_one_by_one() {
    let changes = [
        change(ChangeKind::Done),
        change(ChangeKind::RescheduleEvent),
    ];
    let verdicts = follow_up(
        &changes,
        &offers(),
        &reply(vec![
            entry(1, Some(1), true, &[]),
            entry(0, None, true, &[]),
        ]),
    );
    assert_eq!(verdicts[0], Err(Inconsistent));
    assert_eq!(verdicts[1], Ok(Verdict::Apply(vec![event(31)])));
}

#[test]
fn the_devices_own_question_is_one_short_english_line() {
    assert!(!DEVICE_QUESTION.contains('\n') && DEVICE_QUESTION.trim() == DEVICE_QUESTION);
    assert!(DEVICE_QUESTION.ends_with('?') && DEVICE_QUESTION.is_ascii());
    assert!(
        (10..=40).contains(&DEVICE_QUESTION.chars().count()),
        "fits a row and the answer request"
    );
}

#[test]
fn a_question_the_model_was_asked_for_gets_no_text_from_the_device() {
    let no_text = entry(0, None, false, &[1, 2]);
    assert_eq!(
        one(ChangeKind::Done, vec![no_text.clone()]),
        Err(Inconsistent)
    );
    let blank = asking(no_text, "  \n ");
    assert_eq!(one(ChangeKind::Done, vec![blank]), Err(Inconsistent));
}

#[test]
fn the_text_is_one_line_and_cut() {
    let long = format!("Which\none?{}", "x".repeat(5_000));
    let Ok(Verdict::Ask { text, .. }) = one(
        ChangeKind::Done,
        vec![asking(entry(0, None, false, &[1, 2]), &long)],
    ) else {
        panic!("a question");
    };
    assert!(text.starts_with("Which one?"), "{text}");
    assert!(!text.contains('\n'));
    assert_eq!(text.chars().count(), crate::params::K_TEXT_MAX);
}

#[test]
fn only_the_first_candidates_are_numbered() {
    let many = Offers {
        open_tasks: (1..=250)
            .map(|n| offer(task(n), "Task"))
            .collect::<Vec<_>>(),
        ..Offers::default()
    };
    assert_eq!(many.of(CandidateSet::OpenTasks).len(), P_EDIT_CANDIDATES);
    let past = i64::try_from(P_EDIT_CANDIDATES).unwrap() + 1;
    let verdicts = follow_up(
        &[change(ChangeKind::Done)],
        &many,
        &reply(vec![entry(0, Some(past), true, &[])]),
    );
    assert_eq!(
        verdicts,
        [Err(Inconsistent)],
        "the model never saw number {past}"
    );
}

#[test]
fn settling_keeps_what_was_read_and_asks_about_the_rest() {
    let changes = [
        change(ChangeKind::Done),
        change(ChangeKind::Done),
        change(ChangeKind::RescheduleEvent),
        change(ChangeKind::Done),
    ];
    let verdicts = settle(
        &changes,
        &offers(),
        &reply(vec![
            entry(0, Some(1), true, &[]),
            entry(1, None, true, &[2, 9]),
            entry(2, Some(2), true, &[1]),
        ]),
    );
    assert_eq!(verdicts[0], Verdict::Apply(vec![task(11)]));
    assert_eq!(
        verdicts[1],
        Verdict::Ask {
            text: String::new(),
            candidates: vec![task(12)],
        },
        "the valid number stays, the invalid one goes"
    );
    assert_eq!(
        verdicts[2],
        Verdict::Ask {
            text: String::new(),
            candidates: vec![event(32), event(31)],
        }
    );
    assert_eq!(
        verdicts[3],
        Verdict::Ask {
            text: String::new(),
            candidates: vec![]
        },
        "no entry at all: a question with no candidates"
    );
}

fn round(resolution: Resolution) -> AnswerRound {
    AnswerRound {
        resolution,
        matches: vec![],
        new_date: None,
        new_time: None,
        question: None,
    }
}

fn list() -> Vec<Offer> {
    offers().open_tasks
}

#[test]
fn an_answer_resolves_a_change_with_its_match() {
    let reply = AnswerRound {
        matches: vec![2],
        ..round(Resolution::Resolve)
    };
    assert_eq!(
        answer_round(Some(&list()), &reply),
        Ok(AnswerVerdict::Resolve {
            items: vec![task(12)],
            new_date: None,
            new_time: None,
        })
    );
}

#[test]
fn an_answer_may_bring_a_new_date_and_time_for_a_change() {
    let reply = AnswerRound {
        matches: vec![1],
        new_date: Some("2026-11-02".into()),
        new_time: Some("09:30".into()),
        ..round(Resolution::Resolve)
    };
    assert_eq!(
        answer_round(Some(&list()), &reply),
        Ok(AnswerVerdict::Resolve {
            items: vec![task(11)],
            new_date: CivilDate::new(2026, 11, 2),
            new_time: Clock::new(9, 30),
        })
    );
}

#[test]
fn a_date_that_is_not_one_is_not_kept() {
    let reply = AnswerRound {
        matches: vec![1],
        new_date: Some("next Tuesday".into()),
        new_time: Some("25:99".into()),
        ..round(Resolution::Resolve)
    };
    assert_eq!(
        answer_round(Some(&list()), &reply),
        Ok(AnswerVerdict::Resolve {
            items: vec![task(11)],
            new_date: None,
            new_time: None,
        })
    );
}

#[test]
fn resolving_a_change_without_a_valid_match_is_inconsistent() {
    for matched in [None, Some(0), Some(4)] {
        let reply = AnswerRound {
            matches: matched.into_iter().collect(),
            ..round(Resolution::Resolve)
        };
        assert_eq!(answer_round(Some(&list()), &reply), Err(Inconsistent));
    }
}

#[test]
fn an_answer_may_choose_several_candidates_each_once() {
    let reply = AnswerRound {
        matches: vec![3, 1, 3],
        ..round(Resolution::Resolve)
    };
    assert_eq!(
        answer_round(Some(&list()), &reply),
        Ok(AnswerVerdict::Resolve {
            items: vec![task(13), task(11)],
            new_date: None,
            new_time: None,
        }),
        "the speaker said both: no check that they are the same item"
    );
}

#[test]
fn an_answer_naming_a_number_outside_the_list_among_several_is_inconsistent() {
    let reply = AnswerRound {
        matches: vec![1, 4],
        ..round(Resolution::Resolve)
    };
    assert_eq!(answer_round(Some(&list()), &reply), Err(Inconsistent));
}

#[test]
fn resolving_a_series_or_a_reminder_needs_a_date_or_a_time() {
    let none = round(Resolution::Resolve);
    assert_eq!(answer_round(None, &none), Err(Inconsistent));
    let reply = AnswerRound {
        new_date: Some("2026-12-31".into()),
        ..none
    };
    assert_eq!(
        answer_round(None, &reply),
        Ok(AnswerVerdict::Resolve {
            items: vec![],
            new_date: CivilDate::new(2026, 12, 31),
            new_time: None,
        })
    );
}

#[test]
fn never_mind_drops_the_question_whatever_else_is_said() {
    let reply = AnswerRound {
        matches: vec![2],
        new_date: Some("2026-12-31".into()),
        ..round(Resolution::Drop)
    };
    assert_eq!(answer_round(Some(&list()), &reply), Ok(AnswerVerdict::Drop));
}

#[test]
fn an_unclear_answer_raises_one_question_in_its_place() {
    let reply = AnswerRound {
        question: Some("Which one, the call or the invoice?".into()),
        ..round(Resolution::Unclear)
    };
    assert_eq!(
        answer_round(Some(&list()), &reply),
        Ok(AnswerVerdict::Unclear {
            text: "Which one, the call or the invoice?".into()
        })
    );
}

#[test]
fn an_unclear_answer_without_text_is_inconsistent() {
    assert_eq!(
        answer_round(Some(&list()), &round(Resolution::Unclear)),
        Err(Inconsistent)
    );
}

#[test]
fn debug_prints_no_question_and_no_title() {
    let verdict = Verdict::Ask {
        text: "Which Zahnarzt?".into(),
        candidates: vec![task(11)],
    };
    let unclear = AnswerVerdict::Unclear {
        text: "Which Zahnarzt?".into(),
    };
    let printed = format!("{verdict:?} {unclear:?} {:?}", offers());
    assert!(!printed.contains("Zahnarzt"), "{printed}");
    assert!(!printed.contains("dentist"), "{printed}");
}
