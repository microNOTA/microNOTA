// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Organising memos end to end in virtual time: the real `App`, store and `nota_storage::agenda` on
//! an in-memory card, the transcription service and the language model scripted. The reminder,
//! delete, page-edit and power-loss scenarios have their own files (`app_org_reminders.rs`,
//! `app_org_delete.rs`, `app_org_edits.rs`).

mod common;

use common::net_commands;
use common::org::{
    agenda_of, answer_by_voice, changes_of, date, due_of, event_named, event_op, listed,
    memo_title, on_card, org_device, org_ended, org_sends, project_op, project_with_aliases_op,
    record_and_organise, said, seed, settle, start_of, sub_project_op, task_named, task_op,
    tasks_named, unstarted_org_device, woken_later, FRIDAY_EARLY, MONDAY, SATURDAY, THURSDAY_LATE,
};
use common::{id, queue_on, record, recording_bytes, state_of, transcript_of};
use nota_core::agenda::journal::Op;
use nota_core::agenda::model::{ChangeKind, End, Origin, QuestionId, ReminderSpec};
use nota_core::app::{AgendaStore, Effect, StoreCmd};
use nota_core::date::CivilDate;
use nota_core::organise::answer::{OrgFailureClass, OrgReason};
use nota_core::organise::queue::{OrgState, Stored};
use nota_core::organise::resolve::DEVICE_QUESTION;
use nota_core::organise::rounds::{OrgCmd, Wire};
use nota_core::organise::schema::{
    ChangeKind as Draft, DateOrigin, DayName, ReminderDraft, Round1, TaskDraft,
};
use nota_core::params::{P_SET_ASIDE, P_TX_AWAKE_MAX};
use nota_core::transcribe::answer::{Class, NetKind, Problem};
use nota_core::transcribe::session::TxCmd;
use nota_core::transcribe::state::MemoState;
use nota_core::view::Chrome;
use nota_core::vocab::VocabEdit;
use nota_core::web::{NetCmd, Ticket, WebEvent};
use nota_core::{Settings, UnixSecs};
use nota_sim::model::draft::{self, task_on};
use nota_sim::{card_with, home, ms, Said, World};
use nota_storage::{agenda, transcript, MemVfs, Persistence};

/// Recordings 1 to 3 on the card (the next memo is 4), and the agenda these operations make.
fn card_of(ops: impl IntoIterator<Item = Op>) -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    card
}

#[test]
fn the_radio_stops_only_after_the_org_thread_has_closed_its_connection() {
    // A socket closed after the Wi-Fi netif is destroyed crashed the `org` thread
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    let mut memo = draft::round1("Dentist");
    memo.tasks = vec![task_on(
        "Call the dentist",
        "2025-10-07",
        None,
        DateOrigin::Relative,
    )];
    world.model.script(id(1), 1, [memo]);
    record_and_organise(&mut world, 1, "Call the dentist tomorrow");
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert!(
        net_commands(&world).contains(&NetCmd::Stop),
        "the session released the radio"
    );
    assert_eq!(world.tls.now(), 0, "no connection is left");
    assert_eq!(
        world.tls.stopped_under(),
        0,
        "the radio went down under an open TLS connection"
    );
}

#[test]
fn a_memo_becomes_a_task_and_an_event() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    let mut memo = draft::round1("Dentist and lunch");
    memo.summary = vec!["Call the dentist".into(), "Lunch with Anna".into()];
    memo.tasks = vec![task_on(
        "Call the dentist",
        "2025-10-07",
        None,
        DateOrigin::Relative,
    )];
    memo.events = vec![draft::event_on(
        "Lunch with Anna",
        "2025-10-10",
        "12:00",
        DateOrigin::Explicit,
    )];
    world.model.script(id(1), 1, [memo]);
    record_and_organise(
        &mut world,
        1,
        "Call the dentist tomorrow, and lunch with Anna on Friday at noon",
    );

    assert_eq!(state_of(&world, 1), MemoState::Done);
    let call = task_named(&world, "Call the dentist").expect("the task exists");
    assert_eq!(due_of(&call), Some((date(2025, 10, 7), None)));
    assert_eq!(call.body.date_origin, Origin::Relative);
    let lunch = event_named(&world, "Lunch with Anna").expect("the event exists");
    assert_eq!(
        start_of(&lunch),
        Some((date(2025, 10, 10), Some("12:00".into())))
    );
    assert_eq!(memo_title(&world, 1).as_deref(), Some("Dentist and lunch"));
    assert_eq!(org_sends(&world), [(1, 1, Wire::Round1)]);
    let sent = &world.model.requests()[0];
    assert!(sent.contains("Call the dentist tomorrow"), "the transcript");
    assert!(sent.contains("Recorded: Mon 2025-10-06 09:0"));
    assert!(world.card().contents(&agenda::result_path(id(1))).is_some());
    assert_eq!(org_ended(&world), 1, "the thread ends with the session");
    assert_eq!(world.model.unused(), 0);

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert!(task_named(&back, "Call the dentist").is_some(), "kept");
    assert_eq!(memo_title(&back, 1).as_deref(), Some("Dentist and lunch"));
}

/// A memo recorded offline at `recorded_utc`, kept until the network is in reach at `SATURDAY`; the
/// model answers with a task due on `due`.
fn recorded_offline_then_organised(recorded_utc: i64, due: &str) -> World {
    let mut offline = org_device(MemVfs::new(), recorded_utc, true, false);
    said(&mut offline, 1, "Send the invoice tomorrow at three");
    record(&mut offline, 5);
    offline.run_for(ms(30_000));
    assert!(org_sends(&offline).is_empty(), "no network, no request");
    assert_eq!(state_of(&offline, 1), MemoState::Queued);

    let mut online = offline.reboot(Persistence::Synced);
    online.utc_at_boot = Some(UnixSecs::new(SATURDAY));
    online.net.in_range = vec![home()];
    online.model.script(
        id(1),
        1,
        [Round1 {
            tasks: vec![task_on(
                "Send the invoice",
                due,
                Some("15:00"),
                DateOrigin::Relative,
            )],
            ..draft::round1("Invoice")
        }],
    );
    said(&mut online, 1, "Send the invoice tomorrow at three");
    online.start();
    online.run_for(ms(120_000));
    online
}

#[test]
fn relative_dates_use_the_recording_time_not_the_day_it_is_organised() {
    let thursday = recorded_offline_then_organised(THURSDAY_LATE, "2025-10-10");
    let sent = &thursday.model.requests()[0];
    assert!(sent.contains("Recorded: Thu 2025-10-09 23:5"));
    assert!(
        sent.contains("Fri 2025-10-10 (+1)"),
        "the calendar counts from the memo"
    );
    assert!(
        !sent.contains("Sun 2025-10-12 (+1)"),
        "not from the day it is organised"
    );
    let invoice = task_named(&thursday, "Send the invoice").expect("organised on Saturday");
    assert_eq!(
        due_of(&invoice),
        Some((date(2025, 10, 10), Some("15:00".into()))),
        "Friday 15:00, not Sunday"
    );
    assert_eq!(invoice.body.date_origin, Origin::Relative);

    let friday = recorded_offline_then_organised(FRIDAY_EARLY, "2025-10-11");
    let sent = &friday.model.requests()[0];
    assert!(sent.contains("Recorded: Fri 2025-10-10 00:1"));
    let invoice = task_named(&friday, "Send the invoice").expect("organised on Saturday");
    assert_eq!(
        due_of(&invoice),
        Some((date(2025, 10, 11), Some("15:00".into()))),
        "Saturday 15:00 for a memo recorded at 00:10"
    );
}

#[test]
fn an_unsure_date_is_dropped_and_no_question_is_asked() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    let unsure = TaskDraft {
        date_phrase: Some("sometime soon".into()),
        ..task_on("Do the taxes", "2025-10-20", None, DateOrigin::Unknown)
    };
    world.model.script(
        id(1),
        1,
        [Round1 {
            tasks: vec![unsure],
            ..draft::round1("Taxes")
        }],
    );
    record_and_organise(&mut world, 1, "I should do the taxes sometime soon");
    let taxes = task_named(&world, "Do the taxes").expect("the task is kept");
    assert_eq!(due_of(&taxes), None, "no date survives");
    assert_eq!(taxes.body.date_origin, Origin::Unknown);
    assert_eq!(
        agenda_of(&world).text(taxes.body.date_phrase),
        "sometime soon",
        "the speaker's words stay"
    );
    assert_eq!(agenda_of(&world).questions().len(), 0, "no question");
}

#[test]
fn done_by_voice_with_a_clear_match_runs_a_follow_up_and_can_be_undone() {
    let card = card_of([task_op(1, "Call the dentist", None)]);
    let mut world = org_device(card, MONDAY, true, true);
    world.model.script(
        id(4),
        1,
        [Round1 {
            changes: vec![draft::change(Draft::Done, "the dentist call")],
            ..draft::round1("Dentist call")
        }],
    );
    world
        .model
        .script(id(4), 2, [draft::follow_up([draft::clear(0, 1)])]);
    record_and_organise(&mut world, 4, "The dentist call is done");

    assert_eq!(
        org_sends(&world),
        [(4, 1, Wire::Round1), (4, 2, Wire::FollowUp)],
        "a follow-up with the open tasks"
    );
    let follow_up = &world.model.requests()[1];
    assert!(
        follow_up.contains("Call the dentist"),
        "the candidates went"
    );
    assert_eq!(follow_up.number_of("Call the dentist"), Some(1));
    let call = task_named(&world, "Call the dentist").unwrap();
    assert!(call.done, "the clear match is applied");
    let kinds = changes_of(&world);
    assert_eq!(kinds, [(4, ChangeKind::Done, false)], "recorded");

    let change = agenda_of(&world).changes().next().unwrap().id;
    world
        .app
        .undo_change(change, false)
        .expect("the change is undone");
    settle(&mut world);
    assert!(
        !task_named(&world, "Call the dentist").unwrap().done,
        "UNDO reopens it"
    );
    assert_eq!(changes_of(&world), [(4, ChangeKind::Done, true)]);
}

#[test]
fn a_rescheduled_event_keeps_its_length() {
    let card = card_of([event_op(1, "Lunch with Anna", "2025-10-10", "12:00", 60)]);
    let mut world = org_device(card, MONDAY, true, true);
    world.model.script(
        id(4),
        1,
        [Round1 {
            changes: vec![draft::reschedule(
                Draft::RescheduleEvent,
                "lunch with Anna",
                "2025-10-13",
                None,
                DateOrigin::Explicit,
            )],
            ..draft::round1("Lunch moved")
        }],
    );
    world
        .model
        .script(id(4), 2, [draft::follow_up([draft::clear(0, 1)])]);
    record_and_organise(&mut world, 4, "Move lunch with Anna to Monday");

    let lunch = event_named(&world, "Lunch with Anna").unwrap();
    assert_eq!(
        start_of(&lunch),
        Some((date(2025, 10, 13), Some("12:00".into()))),
        "Monday 12:00"
    );
    assert_eq!(lunch.end, End::Length(60), "still one hour");
    assert_eq!(
        changes_of(&world),
        [(4, ChangeKind::RescheduleEvent, false)]
    );
}

// --- a question and its answer ---------------------------------------------------------

/// Open tasks `Call the dentist` and `Pay the dentist`; the user says "the dentist task is done" in
/// memo 4 and the follow-up cannot tell. Returns the device woken later, the question and the
/// number the call has in the list the answer is judged in.
fn dentist_question() -> (World, QuestionId, i64) {
    let card = card_of([
        task_op(1, "Call the dentist", None),
        task_op(2, "Pay the dentist", None),
    ]);
    let mut world = org_device(card, MONDAY, true, true);
    world.model.script(
        id(4),
        1,
        [Round1 {
            changes: vec![draft::change(Draft::Done, "the dentist task")],
            ..draft::round1("Dentist")
        }],
    );
    world.model.script(
        id(4),
        2,
        [draft::follow_up([draft::unsure(
            0,
            &[1, 2],
            "Which dentist task?",
        )])],
    );
    record_and_organise(&mut world, 4, "The dentist task is done");
    let call = world.model.requests()[1]
        .number_of("Call the dentist")
        .expect("the follow-up shows both tasks");
    let mut world = woken_later(&world, MONDAY);
    let question = agenda_of(&world)
        .questions()
        .next()
        .expect("a question is waiting")
        .id;
    world.run_for(ms(1_000));
    (world, question, call)
}

#[test]
fn an_unclear_change_becomes_a_question_and_the_spoken_answer_settles_it() {
    let (mut world, question, call) = dentist_question();
    let asked = agenda_of(&world).question(question).copied().unwrap();
    assert_eq!(agenda_of(&world).text(asked.text), "Which dentist task?");
    assert_eq!(agenda_of(&world).items(asked.candidates).len(), 2);
    assert!(
        !task_named(&world, "Call the dentist").unwrap().done,
        "nothing changed"
    );
    assert!(!task_named(&world, "Pay the dentist").unwrap().done);
    assert!(changes_of(&world).is_empty());

    world.model.script(id(5), 1, [draft::resolve(call)]);
    answer_by_voice(&mut world, question, 5, "The call", 4);
    assert_eq!(listed(&world), [4, 3, 2, 1], "only the memos");
    world.run_for(ms(120_000));

    assert_eq!(
        org_sends(&world),
        [(5, 1, Wire::Answer)],
        "one request, for the answer"
    );
    let sent = &world.model.requests()[0];
    assert!(sent.contains("Which dentist task?"), "the question is told");
    assert!(sent.contains("The call"), "and the answer");
    assert_eq!(
        sent.number_of("Call the dentist"),
        Some(call),
        "with its own numbers"
    );
    assert!(task_named(&world, "Call the dentist").unwrap().done);
    assert!(!task_named(&world, "Pay the dentist").unwrap().done);
    assert!(
        agenda_of(&world).question(question).is_none(),
        "the question is gone"
    );
    assert!(!on_card(&world, 5), "and the answer recording with it");
    assert_eq!(listed(&world), [4, 3, 2, 1]);
}

#[test]
fn an_answer_of_never_mind_drops_the_question_and_changes_nothing() {
    let (mut world, question, _) = dentist_question();
    world.model.script(id(5), 1, [draft::never_mind()]);
    answer_by_voice(&mut world, question, 5, "Never mind", 3);
    world.run_for(ms(120_000));
    assert!(agenda_of(&world).question(question).is_none());
    assert!(!task_named(&world, "Call the dentist").unwrap().done);
    assert!(!task_named(&world, "Pay the dentist").unwrap().done);
    assert!(
        !on_card(&world, 5),
        "the answer recording goes with the question"
    );
}

#[test]
fn an_answer_that_does_not_settle_it_asks_the_next_question_in_its_place() {
    let (mut world, question, _) = dentist_question();
    world
        .model
        .script(id(5), 1, [draft::still_unclear("The call or the payment?")]);
    answer_by_voice(&mut world, question, 5, "The dentist one", 3);
    world.run_for(ms(120_000));
    assert_eq!(agenda_of(&world).questions().len(), 1, "still one question");
    let waiting = agenda_of(&world).questions().next().copied().unwrap();
    assert_eq!(
        agenda_of(&world).text(waiting.text),
        "The call or the payment?"
    );
    assert!(!task_named(&world, "Call the dentist").unwrap().done);
    assert!(!on_card(&world, 5));
}

/// A follow-up the check cannot use: `clear` with no match, the two candidates named.
fn unusable() -> nota_core::organise::schema::FollowUp {
    let mut entry = draft::clear(0, 1);
    entry.matches.clear();
    entry.possible = vec![1, 2];
    draft::follow_up([entry])
}

#[test]
fn rounds_used_up_leave_the_devices_own_question_with_its_candidates_and_a_voice_can_answer_it() {
    let card = card_of([
        task_op(1, "Call the dentist", None),
        task_op(2, "Pay the dentist", None),
    ]);
    let mut world = org_device(card, MONDAY, true, true);
    world.model.script(
        id(4),
        1,
        [Round1 {
            changes: vec![draft::change(Draft::Done, "the dentist task")],
            ..draft::round1("Dentist")
        }],
    );
    world.model.script(id(4), 2, [unusable()]);
    world.model.script(id(4), 3, [unusable()]);
    record_and_organise(&mut world, 4, "The dentist task is done");
    assert_eq!(
        org_sends(&world),
        [
            (4, 1, Wire::Round1),
            (4, 2, Wire::FollowUp),
            (4, 3, Wire::FollowUp)
        ],
        "the rounds are used up, no fourth"
    );
    let mut world = woken_later(&world, MONDAY);
    world.run_for(ms(1_000));
    let question = agenda_of(&world)
        .questions()
        .next()
        .expect("a question is waiting")
        .id;
    let asked = agenda_of(&world).question(question).copied().unwrap();
    assert_eq!(
        agenda_of(&world).text(asked.text),
        "",
        "stored without text"
    );
    assert_eq!(agenda_of(&world).items(asked.candidates).len(), 2);
    assert!(!task_named(&world, "Call the dentist").unwrap().done);
    assert!(!task_named(&world, "Pay the dentist").unwrap().done);
    let chrome = Chrome {
        battery: nota_core::BatteryReading::none(),
        web: None,
        rail: nota_core::Rail::Expanded,
        glyph: nota_core::transcribe::session::Glyph::ABSENT,
    };
    let shown = nota_core::agenda::screens::questions_view(
        agenda_of(&world),
        &nota_core::tz::UTC,
        0,
        5,
        chrome,
    );
    assert_eq!(
        shown.rows[0].text, None,
        "the screens put the device's words"
    );

    world.model.script(id(5), 1, [draft::resolve(1)]);
    answer_by_voice(&mut world, question, 5, "The call", 4);
    world.run_for(ms(120_000));
    let sent = &world.model.requests()[0];
    assert!(
        sent.contains(&format!("Question: {DEVICE_QUESTION}")),
        "the model is told the question that was asked"
    );
    assert!(agenda_of(&world).question(question).is_none());
    let done = ["Call the dentist", "Pay the dentist"].map(|t| task_named(&world, t).unwrap().done);
    assert_eq!(done.iter().filter(|d| **d).count(), 1, "one was marked");
}

// --- repeating tasks -------------------------------------------------------------------

/// "Water the plants every Monday", the first Monday being today, to `until` (`None`: no end said).
fn weekly_plants(until: Option<&str>) -> Round1 {
    Round1 {
        tasks: vec![TaskDraft {
            repeat: Some(draft::weekly(&[DayName::Mon], until)),
            ..task_on("Water the plants", "2025-10-06", None, DateOrigin::Explicit)
        }],
        ..draft::round1("Plants")
    }
}

/// The dates of the tasks with this title, in id order.
fn dates_of(world: &World, title: &str) -> Vec<CivilDate> {
    tasks_named(world, title)
        .iter()
        .filter_map(|t| due_of(t).map(|(d, _)| d))
        .collect()
}

const MONDAYS_TO_CHRISTMAS: [(u16, u8, u8); 12] = [
    (2025, 10, 6),
    (2025, 10, 13),
    (2025, 10, 20),
    (2025, 10, 27),
    (2025, 11, 3),
    (2025, 11, 10),
    (2025, 11, 17),
    (2025, 11, 24),
    (2025, 12, 1),
    (2025, 12, 8),
    (2025, 12, 15),
    (2025, 12, 22),
];

fn mondays() -> Vec<CivilDate> {
    MONDAYS_TO_CHRISTMAS
        .iter()
        .map(|&(y, m, d)| date(y, m, d))
        .collect()
}

#[test]
fn a_repeat_with_an_end_makes_one_task_per_monday_each_with_its_own_box() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world
        .model
        .script(id(1), 1, [weekly_plants(Some("2025-12-24"))]);
    record_and_organise(
        &mut world,
        1,
        "Water the plants every Monday until Christmas",
    );
    assert_eq!(dates_of(&world, "Water the plants"), mondays());
    assert_eq!(agenda_of(&world).questions().len(), 0);
    let first = tasks_named(&world, "Water the plants")[0];
    world.app.edit_task_done(first.id, true).expect("done");
    settle(&mut world);
    let done: Vec<bool> = tasks_named(&world, "Water the plants")
        .iter()
        .map(|t| t.done)
        .collect();
    assert_eq!(done.iter().filter(|d| **d).count(), 1, "one box each");
    assert!(done[0]);
}

#[test]
fn a_repeat_without_an_end_asks_until_when_and_the_answer_makes_the_tasks() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.script(id(1), 1, [weekly_plants(None)]);
    record_and_organise(&mut world, 1, "Water the plants every Monday");
    assert!(task_named(&world, "Water the plants").is_none(), "none yet");
    let question = agenda_of(&world)
        .questions()
        .next()
        .copied()
        .expect("a question is waiting");
    assert_eq!(
        agenda_of(&world).text(question.text),
        "Until when should it repeat?"
    );

    let mut world = woken_later(&world, MONDAY);
    world
        .model
        .script(id(2), 1, [draft::resolve_when(Some("2025-12-24"), None)]);
    answer_by_voice(&mut world, question.id, 2, "Until Christmas", 3);
    world.run_for(ms(120_000));
    let sent = &world.model.requests()[0];
    assert!(sent.contains("Water the plants"), "the series is named");
    assert_eq!(dates_of(&world, "Water the plants"), mondays());
    assert!(agenda_of(&world).question(question.id).is_none());
    assert!(
        !on_card(&world, 2),
        "the answer recording goes with the question"
    );
}

#[test]
fn an_end_beyond_the_caps_asks_with_the_caps_named_and_no_task_is_made() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world
        .model
        .script(id(1), 1, [weekly_plants(Some("2030-12-24"))]);
    record_and_organise(&mut world, 1, "Water the plants every Monday until 2030");
    assert!(task_named(&world, "Water the plants").is_none());
    let question = agenda_of(&world)
        .questions()
        .next()
        .copied()
        .expect("a question is waiting");
    let text = agenda_of(&world).text(question.text);
    assert!(
        text.contains("100") && text.contains("2 y"),
        "the question names the caps: {text}"
    );
}

#[test]
fn a_reminder_that_cannot_be_placed_asks_for_its_time_and_the_answer_places_it() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    let mut rent = task_on("Pay the rent", "2025-10-10", None, DateOrigin::Explicit);
    rent.reminders = vec![ReminderDraft {
        before_minutes: Some(30),
        question: Some("At what time should I remind you?".into()),
        ..draft::reminder_before(30)
    }];
    world.model.script(
        id(1),
        1,
        [Round1 {
            tasks: vec![rent],
            ..draft::round1("Rent")
        }],
    );
    record_and_organise(
        &mut world,
        1,
        "Pay the rent on Friday and remind me half an hour before",
    );
    let question = agenda_of(&world)
        .questions()
        .next()
        .copied()
        .expect("a question is waiting");
    assert_eq!(
        agenda_of(&world).text(question.text),
        "At what time should I remind you?"
    );
    let rent = task_named(&world, "Pay the rent").unwrap();
    assert!(agenda_of(&world).reminders(rent.body.reminders).is_empty());

    let mut world = woken_later(&world, MONDAY);
    world
        .model
        .script(id(2), 1, [draft::resolve_when(None, Some("09:00"))]);
    answer_by_voice(&mut world, question.id, 2, "At nine", 3);
    world.run_for(ms(120_000));
    let rent = task_named(&world, "Pay the rent").unwrap();
    let reminders = agenda_of(&world).reminders(rent.body.reminders);
    assert_eq!(reminders.len(), 1, "placed on the item's own day");
    assert!(matches!(
        reminders[0].spec,
        ReminderSpec::At { date: d, clock, .. } if d == date(2025, 10, 10) && clock.to_string() == "09:00"
    ));
    assert!(agenda_of(&world).question(question.id).is_none());
}

// --- the failure classes ------------

/// Records memo 1 and runs until the model has been asked once and has answered.
fn until_first_answer(world: &mut World) {
    record(world, 5);
    while world.model.requests().is_empty() && world.now() < ms(600_000) {
        world.run_for(ms(250));
    }
    assert_eq!(world.model.requests().len(), 1, "the first request went");
    world.run_for(world.model.think_time.saturating_add(ms(1_000)));
}

fn invoice() -> Round1 {
    Round1 {
        tasks: vec![draft::task("Send the invoice")],
        ..draft::round1("Invoice")
    }
}

#[test]
fn an_answer_cut_at_the_limit_changes_nothing_and_is_the_memos_last_request_of_the_session() {
    // The same request would be cut again, so no retry in the session, and it counts
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    said(&mut world, 1, "Send the invoice");
    world
        .model
        .script(id(1), 1, [Said::Incomplete, Said::Round1(invoice())]);
    until_first_answer(&mut world);
    world.run_for(ms(120_000));

    assert_eq!(world.model.requests().len(), 1, "no second try");
    assert_eq!(world.app.org().state(id(1)), OrgState::Queued, "queued");
    assert_eq!(agenda_of(&world).tasks().len(), 0, "no task appears");
    assert!(agenda_of(&world).memo(id(1)).is_none(), "and no result");
    assert!(world.card().contents(&agenda::result_path(id(1))).is_none());
    assert_eq!(world.app.org().fails(id(1)), 1, "the session counted once");
    let failure = world
        .app
        .org_last_failure()
        .expect("the page's last failure");
    assert_eq!(
        failure.class,
        OrgFailureClass::Memo(OrgReason::Transient(Class::Incomplete)),
        "its own reason, not a transient one"
    );
}

#[test]
fn a_memo_whose_answer_is_cut_in_three_sessions_is_set_aside_with_its_own_reason() {
    // It counts toward P_SET_ASIDE like any answered failure
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    said(&mut world, 1, "Send the invoice");
    world.model.script(id(1), 1, [Said::Incomplete]);
    until_first_answer(&mut world);
    world.run_for(ms(120_000));
    for session in 2..=P_SET_ASIDE {
        assert_eq!(world.app.org().fails(id(1)), (session - 1) as u8);
        world = world.wake(Persistence::Synced);
        world.utc_at_boot = Some(UnixSecs::new(MONDAY + 600 + 3_600 * i64::from(session)));
        world.net.in_range = vec![home()];
        world.store_latency = ms(100);
        world.model.script(id(1), 1, [Said::Incomplete]);
        world.start();
        world.run_for(ms(300_000));
    }
    let reason = OrgReason::Transient(Class::Incomplete);
    assert_eq!(state_of_org(&world, 1), OrgState::SetAside(reason));
    assert_eq!(reason.to_string(), "incomplete");
}

#[test]
fn every_transient_failure_is_retried_at_the_next_wake_not_after_a_wait() {
    // The wait never holds the board, so the retry is the next session's
    let cases: [(&str, Said); 5] = [
        ("500", Said::Status(500)),
        ("503", Said::Status(503)),
        (
            "429 without a wait",
            Said::RateLimited { retry_after: None },
        ),
        (
            "429 with a wait of 5 s",
            Said::RateLimited {
                retry_after: Some(5),
            },
        ),
        ("broken structure", Said::Broken),
    ];
    for (name, first) in cases {
        let mut world = org_device(MemVfs::new(), MONDAY, true, true);
        said(&mut world, 1, "Send the invoice");
        world
            .model
            .script(id(1), 1, [first, Said::Round1(invoice())]);
        record(&mut world, 5);
        world.run_for(ms(300_000));
        assert_eq!(
            world.model.requests().len(),
            1,
            "{name}: no retry in the session"
        );
        assert!(!world.sleeps.is_empty(), "{name}: the board slept");
        assert_eq!(world.app.org().state(id(1)), OrgState::Queued, "{name}");

        let mut next = woken_later(&world, MONDAY);
        next.model.script(id(1), 1, [Said::Round1(invoice())]);
        next.run_for(ms(60_000));
        assert_eq!(next.model.requests().len(), 1, "{name}: the retry");
        assert!(task_named(&next, "Send the invoice").is_some(), "{name}");
        assert_eq!(next.app.org().state(id(1)), OrgState::Organised, "{name}");
    }
}

fn state_of_org(world: &World, n: u32) -> OrgState {
    world.app.org().state(id(n))
}

/// Memos 1 and 2 ready to be organised; memo 1's request hangs in every session.
fn hanging_first() -> World {
    let mut world = unstarted_org_device(two_memos_ready(), MONDAY + 600, true, true);
    world.model.script(id(1), 1, [Said::Hang]);
    world.start();
    world.run_for(ms(300_000));
    world
}

#[test]
fn a_hang_is_the_memos_last_request_of_the_session_and_the_newer_memo_is_organised() {
    // A timed-out request counts, the memo is done for the session, the others go on, and the
    // session ends well before the awake limit
    let world = hanging_first();
    let own = world
        .model
        .requests()
        .iter()
        .filter(|r| r.job == id(1))
        .count();
    assert_eq!(own, 1, "a hang is not asked again in the session");
    assert_eq!(state_of_org(&world, 2), OrgState::Organised);
    assert_eq!(
        state_of_org(&world, 1),
        OrgState::Queued,
        "not yet set aside"
    );
    assert_eq!(world.app.org().fails(id(1)), 1, "the session counted once");
    assert_eq!(org_ended(&world), 1);
    assert!(
        world.now().get() < P_TX_AWAKE_MAX.get() / 2,
        "the session was short: {} ms",
        world.now().get()
    );
}

#[test]
fn the_count_of_a_hung_memo_is_written_when_it_is_done_not_when_the_session_ends() {
    // A power cut while memo 2 is still out must not lose memo 1's failed session
    let mut world = unstarted_org_device(two_memos_ready(), MONDAY + 600, true, true);
    world.app.set_org_parallel(2);
    world.model.script(id(1), 1, [Said::Hang]);
    world.model.script(
        id(2),
        1,
        [Said::Round1(draft::round1("Dentist done")).after(ms(60_000))],
    );
    world.start();
    world.run_for(ms(45_000));
    assert!(
        !world.model.in_flight(world.now()).is_empty(),
        "memo 2 is still out"
    );
    assert_eq!(world.app.org().fails(id(1)), 1, "counted at the timeout");
    let line = world
        .card()
        .contents(&agenda::ogs_path(id(1)))
        .expect("a state line");
    let line = String::from_utf8_lossy(&line).into_owned();
    assert!(
        line.trim_end().ends_with("|f1"),
        "the card holds the count: {line}"
    );
}

#[test]
fn a_memo_that_hangs_in_three_sessions_is_set_aside_and_no_session_asks_for_it_again() {
    // P_SET_ASIDE sessions in a row (organising)
    let mut world = hanging_first();
    for session in 2..=P_SET_ASIDE {
        assert_eq!(
            world.app.org().fails(id(1)),
            (session - 1) as u8,
            "session {session}"
        );
        world = world.wake(Persistence::Synced);
        world.utc_at_boot = Some(UnixSecs::new(MONDAY + 600 + 3_600 * i64::from(session)));
        world.net.in_range = vec![home()];
        world.store_latency = ms(100);
        world.model.script(id(1), 1, [Said::Hang]);
        world.start();
        world.run_for(ms(300_000));
    }
    let reason = OrgReason::Transient(Class::Net(NetKind::Timeout));
    assert_eq!(state_of_org(&world, 1), OrgState::SetAside(reason));
    assert_eq!(
        world
            .model
            .requests()
            .iter()
            .filter(|r| r.job == id(1))
            .count(),
        1,
        "one request in the last session"
    );
    let mut next = world.wake(Persistence::Synced);
    next.utc_at_boot = Some(UnixSecs::new(MONDAY + 600 + 3_600 * 9));
    next.net.in_range = vec![home()];
    next.store_latency = ms(100);
    next.start();
    next.run_for(ms(300_000));
    assert!(
        next.model.requests().is_empty(),
        "a set-aside memo is not asked for by itself"
    );
    assert_eq!(state_of_org(&next, 1), OrgState::SetAside(reason));
}

#[test]
fn a_memo_waiting_for_its_retry_lets_the_next_memo_go() {
    // The wait is the memo's own, the queue takes the next memo meanwhile (and the session ends
    // with it, the wait holds nothing)
    let mut world = unstarted_org_device(two_memos_ready(), MONDAY + 600, true, true);
    world.app.set_org_parallel(1);
    world
        .model
        .script(id(1), 1, [Said::Status(503), Said::Round1(invoice())]);
    world.start();
    world.run_for(ms(300_000));
    let asked: Vec<_> = world
        .model
        .requests()
        .iter()
        .map(|r| r.job.number())
        .collect();
    assert_eq!(asked, [1, 2], "memo 2 went while memo 1 waited");
    let requests = world.model.requests();
    assert!(
        requests[1].at.get() < requests[0].at.get() + 30_000,
        "and memo 2 did not wait for it"
    );
    assert_eq!(
        state_of_org(&world, 1),
        OrgState::Queued,
        "nothing waits for memo 1, the next wake tries it"
    );
    assert_eq!(state_of_org(&world, 2), OrgState::Organised);
}

#[test]
fn a_memo_that_failed_gets_no_more_requests_in_the_session() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    said(&mut world, 1, "Send the invoice");
    world.model.script(
        id(1),
        1,
        [Said::Status(500), Said::Status(500), Said::Status(500)],
    );
    world.model.script(id(1), 1, [Said::Round1(invoice())]);
    record(&mut world, 5);
    world.run_for(ms(600_000));
    assert_eq!(
        world.model.requests().len(),
        1,
        "the wait before a retry holds nothing, next session"
    );
    assert_eq!(
        world.app.org().state(id(1)),
        OrgState::Queued,
        "still queued for the next session"
    );
    assert_eq!(agenda_of(&world).tasks().len(), 0);
    assert_eq!(
        org_ended(&world),
        1,
        "the session ended and with it the thread"
    );
}

#[test]
fn a_refused_or_oversized_memo_fails_for_good_and_is_not_retried() {
    let cases = [
        ("refusal", Said::Refusal, OrgReason::Refused),
        ("413", Said::Status(413), OrgReason::TooLong),
        (
            "a rejected schema",
            Said::SchemaRejected,
            OrgReason::BadAnswer,
        ),
        ("a 400", Said::Status(400), OrgReason::BadAnswer),
    ];
    for (name, first, reason) in cases {
        let mut world = org_device(MemVfs::new(), MONDAY, true, true);
        said(&mut world, 1, "Send the invoice");
        world
            .model
            .script(id(1), 1, [first, Said::Round1(invoice())]);
        record(&mut world, 5);
        world.run_for(ms(300_000));
        assert_eq!(world.model.requests().len(), 1, "{name}: no retry");
        assert_eq!(
            world.app.org().state(id(1)),
            OrgState::Failed(reason),
            "{name}"
        );
        assert_eq!(agenda_of(&world).tasks().len(), 0, "{name}");
        assert_eq!(
            state_of(&world, 1),
            MemoState::Done,
            "{name}: the transcript stays"
        );
        assert!(
            world.card().contents(&agenda::ogs_path(id(1))).is_some(),
            "{name}: on the card"
        );
    }
}

#[test]
fn a_rejected_key_or_no_credit_ends_the_session_with_the_memo_still_queued() {
    for (name, first, problem) in [
        ("401", Said::Status(401), Problem::KeyRejected),
        ("no credit", Said::NoCredit, Problem::NoCredit),
    ] {
        let mut world = org_device(MemVfs::new(), MONDAY, true, true);
        said(&mut world, 1, "Send the invoice");
        world
            .model
            .script(id(1), 1, [first, Said::Round1(invoice())]);
        record(&mut world, 5);
        world.run_for(ms(300_000));
        assert_eq!(world.model.requests().len(), 1, "{name}: the session stops");
        assert_eq!(world.app.org().state(id(1)), OrgState::Queued, "{name}");
        assert_eq!(
            world.settings.clone().tx_problem().unwrap(),
            Some(problem),
            "{name}"
        );
        assert_eq!(
            world.app.organiser().tries().count(id(1)),
            0,
            "{name}: no try counted"
        );
        assert_eq!(org_ended(&world), 1, "{name}");
    }
}

// --- what goes out ---------------------------------------------------------

#[test]
fn the_uploads_carry_the_hints_and_nothing_else() {
    let card = card_of([
        project_op(2, "Kitchen Remodel"),
        project_op(3, "Trellis"),
        task_op(1, "Order tiles", None),
    ]);
    let mut world = org_device(card, MONDAY, true, true);
    world.request(WebEvent::Vocab {
        ticket: Ticket::new(1),
        edit: VocabEdit::Add("Vikunja".into()),
    });
    world.run_for(ms(100));
    record_and_organise(&mut world, 4, "Order the trellis");
    let hints = world.service.hints().to_vec();
    assert_eq!(
        hints[..3],
        ["microNOTA", "Nota", "Vikunja"],
        "the product, the vocabulary, then the projects"
    );
    let mut projects = hints[3..].to_vec();
    projects.sort();
    assert_eq!(projects, ["Kitchen Remodel", "Trellis"]);
    assert_eq!(world.service.requests()[0].hints, 5, "with the upload");
    let round1 = &world.model.requests()[0];
    assert!(
        round1.contains("Projects: Trellis, Kitchen Remodel")
            || round1.contains("Projects: Kitchen Remodel, Trellis"),
        "the model is shown the project names for filing"
    );
    assert!(
        round1.contains("Spelling: microNOTA, Nota, Vikunja, Trellis, Kitchen Remodel")
            || round1.contains("Spelling: microNOTA, Nota, Vikunja, Kitchen Remodel, Trellis"),
        "and the same spellings to use"
    );
    assert!(
        !round1.contains("Order tiles"),
        "the task list is not sent whole"
    );
}

/// "add to the Nota project" files into `microNOTA`. The upload and round 1's `Spelling:` line
/// carry the alias after every project name; the request says nothing else about it, and the check
/// resolves what the model wrote back to the stored name, so no project is made.
#[test]
fn a_memo_that_names_an_alias_files_into_its_project() {
    let card = card_of([
        project_with_aliases_op(2, "microNOTA", &["Nota project"]),
        project_op(3, "Home"),
    ]);
    let mut world = org_device(card, MONDAY, true, true);
    let said_project = TaskDraft {
        project: Some("nota PROJECT".into()),
        ..draft::task("Write the alias page")
    };
    world.model.script(
        id(4),
        1,
        [Round1 {
            projects: vec!["Nota project".into()],
            tasks: vec![said_project],
            ..draft::round1("Alias page")
        }],
    );
    record_and_organise(&mut world, 4, "Add the alias page to the Nota project");
    let hints = world.service.hints().to_vec();
    assert_eq!(hints[..3], ["microNOTA", "Nota", "Home"], "the names first");
    assert_eq!(hints[3], "Nota project", "then the alias");
    assert_eq!(hints.len(), 4);
    let round1 = &world.model.requests()[0];
    assert!(round1.contains("Spelling: microNOTA, Nota, Home, Nota project"));
    let projects: Vec<_> = agenda_of(&world)
        .projects()
        .map(|p| agenda_of(&world).text(p.title).to_owned())
        .collect();
    assert_eq!(
        projects,
        ["Inbox", "microNOTA", "Home"],
        "no project was made"
    );
    let task = task_named(&world, "Write the alias page").expect("the task is kept");
    let micronota = agenda_of(&world).project_by_name("microNOTA");
    assert_eq!(
        Some(task.body.project),
        micronota,
        "the task is in microNOTA"
    );
}

fn work_tree_card() -> MemVfs {
    card_of([
        project_op(2, "Work"),
        sub_project_op(3, "Alpha", 2),
        sub_project_op(4, "Beta", 2),
        project_op(5, "Home"),
    ])
}

fn organised_into(project: &str, memo_text: &str) -> World {
    let mut world = org_device(work_tree_card(), MONDAY, true, true);
    let said_project = TaskDraft {
        project: Some(project.into()),
        ..draft::task("Write the spec")
    };
    world.model.script(
        id(4),
        1,
        [Round1 {
            projects: vec![project.into()],
            tasks: vec![said_project],
            ..draft::round1("The spec")
        }],
    );
    record_and_organise(&mut world, 4, memo_text);
    world
}

fn parent_name(world: &World, project: &str) -> Option<String> {
    let agenda = agenda_of(world);
    let parent = agenda.parent_of(agenda.project_by_name(project)?)?;
    Some(agenda.text(agenda.project(parent)?.title).to_owned())
}

/// Round 1's `Projects:` line shows a sub-project as `Work › Alpha`, the spelling hints (the
/// upload's, and the `Spelling:` line) keep the plain names, and "for Alpha at work" files into
/// Alpha without making a project.
#[test]
fn a_memo_for_a_sub_project_files_into_it() {
    let world = organised_into("Work › Alpha", "Write the spec for Alpha at work");
    let round1 = &world.model.requests()[0];
    assert!(
        round1.contains("Projects: Home, Work › Beta, Work › Alpha, Work\\nTags"),
        "{round1:?}"
    );
    assert!(round1.contains("Spelling: microNOTA, Nota, Home, Beta, Alpha, Work"));
    assert_eq!(
        world.service.hints()[2..],
        ["Home", "Beta", "Alpha", "Work"],
        "no parent in what the transcription is told"
    );
    let agenda = agenda_of(&world);
    let task = task_named(&world, "Write the spec").expect("the task is kept");
    assert_eq!(Some(task.body.project), agenda.project_by_name("Alpha"));
    assert_eq!(
        agenda.projects().count(),
        5,
        "Inbox and the four of the card"
    );
}

/// A project the memo names under a parent ("a new project Gamma under Work") is made under it; the
/// same word alone, or under a parent that is not there, is a top-level project.
#[test]
fn a_new_project_is_made_under_a_parent_only_when_the_memo_names_it() {
    let world = organised_into(
        "Work › Gamma",
        "A new project Gamma under Work, write the spec",
    );
    assert_eq!(parent_name(&world, "Gamma").as_deref(), Some("Work"));
    assert_eq!(agenda_of(&world).projects().count(), 6);
    for (said, memo) in [
        ("Gamma", "Write the spec for the new project Gamma"),
        ("Nowhere › Gamma", "Gamma under Nowhere"),
    ] {
        let world = organised_into(said, memo);
        let agenda = agenda_of(&world);
        assert!(agenda.project_by_name("Gamma").is_some(), "{said}");
        assert_eq!(parent_name(&world, "Gamma"), None, "{said}");
        assert_eq!(agenda.project_by_name("Nowhere"), None, "{said}");
    }
}

#[test]
fn with_organise_off_the_transcript_stays_on_the_device() {
    let mut world = org_device(MemVfs::new(), MONDAY, false, true);
    said(&mut world, 1, "Call the dentist tomorrow");
    record(&mut world, 5);
    world.run_for(ms(120_000));
    assert_eq!(state_of(&world, 1), MemoState::Done, "it is transcribed");
    assert_eq!(
        transcript_of(&world, 1).as_deref(),
        Some("Call the dentist tomorrow")
    );
    assert!(
        world.model.requests().is_empty(),
        "nothing sent to the model"
    );
    assert!(
        world.asked().iter().all(|e| !matches!(e, Effect::Org(_))),
        "not even a command to the thread"
    );
    assert_eq!(world.app.org().state(id(1)), OrgState::NotOrganised);
    assert_eq!(org_ended(&world), 0);
}

#[test]
fn without_a_key_or_without_transcription_no_transcript_reaches_the_model() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.settings.clone().with_transcribe(false);
    world.app.set_transcription(nota_core::app::TxBoot {
        transcribe: false,
        key_set: true,
        problem: None,
        cooldown_until: None,
    });
    record(&mut world, 5);
    world.run_for(ms(120_000));
    assert!(
        world.model.requests().is_empty(),
        "TRANSCRIBE off, no transcript, no request"
    );
    assert!(world.service.requests().is_empty());
}

// --- the session and the order --------------------------------

/// The memos the journal committed, in the order of its records.
fn commit_order(world: &World) -> Vec<u32> {
    let mut card = world.card().clone();
    agenda::load(&mut card)
        .expect("the journal")
        .records
        .iter()
        .filter_map(|r| match &r.op {
            Op::Commit { memo, .. } => Some(memo.memo),
            _ => None,
        })
        .collect()
}

#[test]
fn one_session_transcribes_and_organises_and_ends_when_neither_queue_has_work() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.script(id(1), 1, [invoice()]);
    record_and_organise(&mut world, 1, "Send the invoice");
    let starts = net_commands(&world)
        .iter()
        .filter(|c| matches!(c, NetCmd::StartSync { .. }))
        .count();
    assert_eq!(starts, 1, "no trigger of its own, one session");
    let asked = world.effects.entries_snapshot();
    let at = |wanted: fn(&Effect) -> bool| asked.iter().find(|e| wanted(&e.item)).map(|e| e.at);
    let append = at(|e| matches!(e, Effect::Store(StoreCmd::Agenda(AgendaStore::Append(_)))));
    let org_end = at(|e| matches!(e, Effect::Org(OrgCmd::End)));
    let tx_end = at(|e| matches!(e, Effect::Tx(TxCmd::End)));
    let net_stop = at(|e| matches!(e, Effect::Net(NetCmd::Stop)));
    assert!(append.is_some() && org_end.is_some() && tx_end.is_some() && net_stop.is_some());
    assert!(
        append < org_end,
        "the session is kept until the result is on the card"
    );
    assert!(
        org_end <= net_stop && tx_end <= net_stop,
        "the radio goes off last"
    );
    assert_eq!(org_ended(&world), 1);
    assert!(world.model.in_flight(world.now()).is_empty());
}

/// Memos 1 and 2, both transcribed in an earlier session and waiting to be organised: 1 creates a
/// task, 2 says it is done.
fn two_memos_ready() -> MemVfs {
    let mut card = card_with(&[1, 2].map(|n| (n, recording_bytes(30))));
    for (n, text) in [(1, "Call the dentist"), (2, "The dentist call is done")] {
        transcript::write_transcript(&mut card, id(n), text).expect("a transcript");
        let line = agenda::org_line(Stored::Queued, None);
        agenda::write_org_state(&mut card, id(n), &line).expect("a state line");
    }
    card
}

/// The device online with the two memos ready, its model scripted: memo 1 answers after `slow`,
/// memo 2's first round after `fast`.
fn online_with_two(parallel: Option<u8>, slow: u64, fast: u64) -> World {
    let mut online = unstarted_org_device(two_memos_ready(), MONDAY + 600, true, true);
    if let Some(n) = parallel {
        online.app.set_org_parallel(n);
    }
    online.model.script(
        id(1),
        1,
        [Said::Round1(Round1 {
            tasks: vec![draft::task("Call the dentist")],
            ..draft::round1("Dentist")
        })
        .after(ms(slow))],
    );
    online.model.script(
        id(2),
        1,
        [Said::Round1(Round1 {
            changes: vec![draft::change(Draft::Done, "the dentist call")],
            ..draft::round1("Dentist done")
        })
        .after(ms(fast))],
    );
    online
        .model
        .script(id(2), 2, [draft::follow_up([draft::clear(0, 1)])]);
    online.start();
    online.run_for(ms(300_000));
    online
}

#[test]
fn a_later_memo_meets_the_task_an_earlier_memo_created() {
    let world = online_with_two(None, 2_500, 2_500);
    assert_eq!(commit_order(&world), [1, 2], "oldest first");
    let follow_up = &world.model.requests()[2];
    assert_eq!(follow_up.wire, Wire::FollowUp);
    assert_eq!(
        follow_up.number_of("Call the dentist"),
        Some(1),
        "the new task is a candidate"
    );
    assert!(task_named(&world, "Call the dentist").unwrap().done);
    assert_eq!(changes_of(&world), [(2, ChangeKind::Done, false)]);
}

#[test]
fn requests_run_side_by_side_and_the_commits_still_go_oldest_first() {
    let world = online_with_two(Some(2), 20_000, 1_000);
    let sends = world.model.requests();
    assert_eq!(
        (sends[0].job.number(), sends[1].job.number()),
        (1, 2),
        "both first rounds go out in recording order"
    );
    assert!(
        sends[1].at.get() - sends[0].at.get() < 20_000,
        "memo 2 was asked while memo 1 was still out"
    );
    let first_answer_of_2 = sends[1].at.get() + 1_000;
    let answer_of_1 = sends[0].at.get() + 20_000;
    assert!(first_answer_of_2 < answer_of_1, "memo 2 answered first");
    assert_eq!(commit_order(&world), [1, 2], "but memo 1 commits first");
    assert!(
        world
            .model
            .requests()
            .iter()
            .any(|r| r.wire == Wire::FollowUp && r.number_of("Call the dentist") == Some(1)),
        "and memo 2's follow-up met memo 1's task"
    );
    assert!(task_named(&world, "Call the dentist").unwrap().done);
}

#[test]
fn an_organising_request_runs_beside_an_upload() {
    let mut card = card_with(&[1, 2].map(|n| (n, recording_bytes(30))));
    transcript::write_transcript(&mut card, id(1), "Call the dentist").expect("a transcript");
    agenda::write_org_state(&mut card, id(1), &agenda::org_line(Stored::Queued, None))
        .expect("a state line");
    queue_on(&mut card, &[2]);
    let mut world = org_device(card, MONDAY, true, true);
    world.run_for(ms(120_000));

    let upload = world.service.requests()[0];
    let ask = &world.model.requests()[0];
    assert_eq!((upload.id.number(), ask.job.number()), (2, 1));
    let upload_ends = upload.at.get()
        + upload.bytes * 1_000 / world.service.upload_rate
        + world.service.service_time.get();
    assert!(
        (upload.at.get()..upload_ends).contains(&ask.at.get()),
        "the request ({} ms) goes out during the upload ({}..{} ms)",
        ask.at.get(),
        upload.at.get(),
        upload_ends
    );
    assert_eq!(state_of(&world, 2), MemoState::Done);
    assert_eq!(world.app.org().state(id(1)), OrgState::Organised);
    assert_eq!(world.app.org().state(id(2)), OrgState::Organised);
}
