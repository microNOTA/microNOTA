// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The agenda's views end to end in virtual time: Home's numbers and the Menu's counts from a seeded agenda, Standby's line (a reminder, the one left
//! unanswered, an event, the questions, nothing), the memo list's titles, and the glyph while a memo is organised. The screens draw from these view
//! models.

mod common;

use common::org::{event_op, memo_op, org_device, reminded, reminder_utc, seed, task_op, MONDAY};
use common::{id, long, open_memos, recording_bytes, start_recording, stop_recording};
use nota_core::agenda::journal::{ChangeKindRow, ItemRow, Op, OriginRow, PendingRow, QuestionRow};
use nota_core::app::Screen;
use nota_core::organise::schema::{DateOrigin, Round1};
use nota_core::params::P_SLEEP_LIST;
use nota_core::transcribe::session::GlyphState;
use nota_core::view::{
    HomeStats, Mark, MemosView, MenuCount, MenuCounts, MenuEntry, NextEvent, Span, ViewModel,
};
use nota_core::{Button, UnixSecs};
use nota_sim::model::draft::{self, task_on};
use nota_sim::{card_with, ms, Said, World};
use nota_storage::MemVfs;

const DENTIST: &str = "Call the dentist";

fn card(ops: impl IntoIterator<Item = Op>) -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, ops);
    card
}

/// Memo 2 is organised: two tasks (5 and 6, no date), one event on the 20th, and one question
/// about the two tasks.
fn organised_memo_with_a_question() -> Vec<Op> {
    let Op::Commit {
        mut memo,
        mut outcome,
    } = memo_op(
        2,
        &[(5, "Call the dentist"), (6, "Pay the dentist")],
        &[(3, "Visit")],
    )
    else {
        unreachable!("memo_op makes a commit")
    };
    memo.title = "Dentist".to_owned();
    outcome.questions.push(QuestionRow {
        id: 1,
        memo: 2,
        text: "Which dentist task?".to_owned(),
        pending: PendingRow::Change {
            kind: ChangeKindRow::Done,
            phrase: "the dentist task".to_owned(),
            new_date: None,
            new_clock: None,
            origin: OriginRow::Unknown,
        },
        candidates: vec![ItemRow::Task(5), ItemRow::Task(6)],
        answer: None,
        asked: 300,
        moment: None,
    });
    vec![Op::Commit { memo, outcome }]
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

/// The memo list on show, opened from Home.
fn listed(world: &mut World) -> MemosView {
    open_memos(world);
    let ViewModel::Memos(list) = view_of(world) else {
        panic!("the list is on show");
    };
    list
}

fn home_of(world: &World) -> HomeStats {
    let ViewModel::Home(home) = view_of(world) else {
        panic!("Home is on show");
    };
    home.stats.expect("the agenda is in memory")
}

fn next_event(world: &World) -> Option<NextEvent> {
    let ViewModel::Standby(standby) = view_of(world) else {
        panic!("Standby is on show: {:?}", world.app.screen());
    };
    standby.next_event
}

/// The device after the idle sleep, Standby on the panel.
fn asleep(card: MemVfs) -> World {
    let mut world = org_device(card, MONDAY, true, false);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.app.screen(), Screen::Standby);
    world
}

// --- Home and the Menu -------------------------------------------------------------------------

#[test]
fn home_and_the_menu_count_the_agenda_not_a_sample() {
    // Monday 2025-10-06 09:00: one task overdue, one due today, one later, one without a date; a
    // lunch at 12:00 and a shift that ended at 07:30 (still today's event for the Menu)
    let mut ops = vec![
        task_op(1, "Overdue", Some(("2025-10-01", None))),
        task_op(2, "Today", Some(("2025-10-06", None))),
        task_op(3, "Later", Some(("2025-10-20", None))),
        task_op(4, "No date", None),
        event_op(1, "Lunch", "2025-10-06", "12:00", 30),
        event_op(2, "Shift", "2025-10-06", "07:00", 30),
    ];
    ops.extend(organised_memo_with_a_question());
    let world = org_device(card(ops), MONDAY, true, false);

    assert_eq!(
        home_of(&world),
        HomeStats {
            tasks: 2,
            events: 1
        },
        "open tasks due today or overdue, events not yet ended"
    );
    let mut world = world;
    long(&mut world, Button::B);
    let ViewModel::Menu(menu) = view_of(&world) else {
        panic!("the Menu is on show");
    };
    assert_eq!(
        menu.counts,
        Some(MenuCounts {
            tasks: 6,
            events: 2,
            projects: 1,
            questions: 1
        }),
    );
}

/// `05 Clarify` is a Menu row of the application, and its count and the other agenda rows' are the
/// real ones, drawn plain.
#[test]
fn the_menu_has_a_questions_row_and_every_agenda_row_carries_its_real_count() {
    let mut world = org_device(card(organised_memo_with_a_question()), MONDAY, true, false);
    long(&mut world, Button::B);
    let ViewModel::Menu(menu) = view_of(&world) else {
        panic!("the Menu is on show");
    };
    let shown: Vec<_> = menu
        .rows
        .iter()
        .map(|row| (row.entry, menu.count_of(row)))
        .collect();
    let counts = menu.counts.expect("the agenda is in memory");
    let questions = shown
        .iter()
        .find(|(entry, _)| *entry == MenuEntry::Questions)
        .expect("`05 Clarify`");
    assert_eq!(questions.1, Some(MenuCount::Real(counts.questions)));
    assert_eq!(counts.questions, 1);
    assert_eq!(
        shown.last().map(|row| row.0),
        Some(MenuEntry::Settings),
        "Settings stays last"
    );
    for (entry, count) in &shown {
        let real = !matches!(entry, MenuEntry::Memos | MenuEntry::Settings);
        assert_eq!(
            matches!(count, Some(MenuCount::Real(_))),
            real,
            "{entry:?}: a real count where the agenda has one, never a sample"
        );
    }
}

/// With a clock Home knows the time and an agenda without a timed event today has an empty timeline
/// (the unset clock's half is in `app_boot.rs`).
#[test]
fn home_with_a_clock_and_no_timed_event_has_an_empty_timeline() {
    let world = org_device(
        card([event_op(1, "Tomorrow", "2025-10-07", "08:30", 30)]),
        MONDAY,
        true,
        false,
    );
    let ViewModel::Home(home) = view_of(&world) else {
        panic!("Home is on show");
    };
    assert!(home.now.is_some());
    assert!(home.timeline.is_empty());
}

fn span(from: (u16, u16), to: (u16, u16)) -> Span {
    Span {
        start: from.0 * 60 + from.1,
        end: to.0 * 60 + to.1,
    }
}

/// Home's and Standby's bands are today's timed events, past ones too, cut at the day's edges,
/// ordered by start; tomorrow's and the day before's own events are not on it.
#[test]
fn home_and_standby_carry_todays_timed_events_as_minute_spans() {
    let card = || {
        card([
            event_op(1, "Lunch", "2025-10-06", "12:00", 30),
            event_op(2, "Shift", "2025-10-06", "07:00", 30),
            event_op(3, "Late show", "2025-10-05", "23:30", 120),
            event_op(4, "Tomorrow", "2025-10-07", "08:30", 30),
            event_op(5, "Last week", "2025-10-01", "10:00", 60),
            event_op(6, "Night", "2025-10-06", "23:00", 120),
        ])
    };
    let expected = [
        span((0, 0), (1, 30)),
        span((7, 0), (7, 30)),
        span((12, 0), (12, 30)),
        span((23, 0), (24, 0)),
    ];
    let world = org_device(card(), MONDAY, true, false);
    let ViewModel::Home(home) = view_of(&world) else {
        panic!("Home is on show");
    };
    assert_eq!(home.timeline, expected);
    let asleep = asleep(card());
    let ViewModel::Standby(standby) = view_of(&asleep) else {
        panic!("Standby is on show");
    };
    assert_eq!(
        standby.timeline, expected,
        "Standby shows the same timeline"
    );
}

// --- Standby -----------------------------------------------------------------------------------

#[test]
fn standby_names_the_next_reminder() {
    let task = reminded(
        task_op(1, DENTIST, None),
        vec![reminder_utc("2025-10-06", "09:10")],
    );
    let world = asleep(card([task]));
    assert_eq!(
        next_event(&world),
        Some(NextEvent::Reminder {
            days_ahead: 0,
            minute: 9 * 60 + 10,
            title: DENTIST.to_owned()
        })
    );
}

/// A reminder left unanswered stays on screen, then the device sleeps with Standby showing it. It
/// is `Alerted` by then, so the index no longer has it as a reminder to come.
#[test]
fn standby_shows_the_reminder_that_was_left_unanswered() {
    let task = reminded(
        task_op(1, DENTIST, None),
        vec![reminder_utc("2025-10-06", "09:10")],
    );
    let before = asleep(card([task]));
    let mut woken = before.wake_alarm(
        nota_storage::Persistence::Synced,
        UnixSecs::new(MONDAY + 601),
    );
    woken.start();
    woken.run_for(ms(1_500));
    assert_eq!(woken.app.screen(), Screen::Reminder { event: false });
    woken.run_for(ms(P_SLEEP_LIST.get() + 5_000));
    assert_eq!(woken.app.screen(), Screen::Standby);
    assert_eq!(
        next_event(&woken),
        Some(NextEvent::Reminder {
            days_ahead: 0,
            minute: 9 * 60 + 10,
            title: DENTIST.to_owned()
        }),
        "`09:10 Call the dentist`"
    );
}

/// The alarm wake's first frame is the Reminder view of the task that is due.
#[test]
fn the_reminder_screen_shows_the_task_that_is_due() {
    let task = reminded(
        task_op(1, DENTIST, None),
        vec![reminder_utc("2025-10-06", "09:10")],
    );
    let before = asleep(card([task]));
    let mut woken = before.wake_alarm(
        nota_storage::Persistence::Synced,
        UnixSecs::new(MONDAY + 601),
    );
    woken.start();
    woken.run_for(ms(1_500));
    let ViewModel::Reminder(view) = woken.app.view() else {
        panic!("the Reminder is on show: {:?}", woken.app.view());
    };
    assert!(!view.event);
    assert_eq!(view.title, DENTIST);
    assert_eq!(view.at.map(|(_, minute)| minute), Some(9 * 60 + 10));
    assert_eq!(view.position, (1, 1));
    assert!(!view.several());
    assert_eq!(
        nota_core::nav::labels(&Screen::Reminder { event: false }, &Default::default()),
        woken.app.labels(),
        "the picture's rail is the dispatch's"
    );
}

#[test]
fn standby_names_the_next_event_then_nothing_and_never_the_questions() {
    let today = asleep(card([event_op(1, "Lunch", "2025-10-06", "12:00", 30)]));
    assert_eq!(
        next_event(&today),
        Some(NextEvent::Event {
            days_ahead: 0,
            minute: Some(12 * 60),
            title: "Lunch".to_owned()
        })
    );
    let tomorrow = asleep(card([event_op(1, "Dentist", "2025-10-07", "08:30", 30)]));
    assert_eq!(
        next_event(&tomorrow),
        Some(NextEvent::Event {
            days_ahead: 1,
            minute: Some(8 * 60 + 30),
            title: "Dentist".to_owned()
        })
    );
    let far = asleep(card([event_op(1, "Far", "2025-10-20", "08:30", 30)]));
    assert_eq!(next_event(&far), None, "only today and tomorrow");

    // the memo's event is on the 20th: out of reach, and a waiting question is the Menu's alone
    let asking = asleep(card(organised_memo_with_a_question()));
    assert_eq!(next_event(&asking), None);

    let quiet = asleep(card([]));
    assert_eq!(next_event(&quiet), None);
}

// --- the memo list and the glyph ---------------------------------------------------

#[test]
fn a_listed_memo_shows_its_generated_title() {
    let mut world = org_device(card(organised_memo_with_a_question()), MONDAY, true, false);
    let list = listed(&mut world);
    let titles: Vec<_> = list
        .rows
        .iter()
        .map(|r| (r.id.number(), r.title.as_str()))
        .collect();
    assert_eq!(
        titles,
        [(3, "Memo 003"), (2, "Dentist"), (1, "Memo 001")],
        "the title once it has one, `Memo 048` before"
    );
}

#[test]
fn the_glyph_follows_a_memo_from_the_recording_to_its_result() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.script(
        id(1),
        1,
        [Said::Round1(Round1 {
            summary: vec!["Call him".into()],
            tasks: vec![task_on(
                "Call the dentist",
                "2025-10-07",
                None,
                DateOrigin::Relative,
            )],
            ..draft::round1("Dentist")
        })
        .after(ms(10_000))],
    );
    common::org::said(&mut world, 1, "Call the dentist tomorrow");
    // Home carries the state: no Processing screen follows a recording
    start_recording(&mut world);
    world.run_for(ms(5_000));
    stop_recording(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    world.run_for(ms(40_000));
    assert_eq!(world.app.screen(), Screen::Home);

    let glyphs: Vec<_> = world
        .frames
        .items()
        .iter()
        .filter_map(ViewModel::glyph)
        .collect();
    let working = glyphs
        .iter()
        .find(|g| g.state == GlyphState::Working)
        .expect("the glyph says working while the memo is transcribed and organised");
    assert_eq!(working.count, 1, "the memo counts once");

    let list = listed(&mut world);
    assert_eq!(list.rows[0].title, "Dentist");
    assert_eq!(list.rows[0].mark, Mark::None);
    assert_eq!(
        world
            .frames
            .items()
            .last()
            .and_then(ViewModel::glyph)
            .map(|g| g.state),
        Some(GlyphState::Absent)
    );
}
