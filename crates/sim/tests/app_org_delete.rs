// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Delete by voice end to end: the real `App`, store and `nota_storage::agenda` on an in-memory
//! card, the transcription service and the language model scripted (`FakeModel`). The memo deletes
//! an event that has a reminder: the Calendar no longer lists it, the workbench lists the change
//! with its undo stop, the undo (B long on that stop) brings the event back with its reminder and
//! the alarm for it is worked out again at the next sleep.

mod common;

use common::org::{
    agenda_of, changes_of, event_named, event_op, org_device, record_and_organise, reminded,
    reminder_minutes_before, seed, woken_later, MONDAY,
};
use common::{long, recording_bytes, short};
use nota_core::agenda::model::{ChangeKind, ReminderState};
use nota_core::app::Screen;
use nota_core::nav::{Action, Label};
use nota_core::organise::schema::Round1;
use nota_core::params::P_SLEEP_LIST;
use nota_core::view::{Bench, ChangeWhat, MenuEntry, Panel, Pill, ViewModel};
use nota_core::{Button, UnixSecs};
use nota_sim::model::draft;
use nota_sim::{card_with, ms, World};
use nota_storage::MemVfs;

/// Today's climbing at 18:00 with a reminder 30 minutes before, and a dinner at 20:00 with none.
fn card() -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(
        &mut card,
        [
            reminded(
                event_op(1, "Climbing", "2025-10-06", "18:00", 120),
                vec![reminder_minutes_before(30)],
            ),
            event_op(2, "Dinner with Ana", "2025-10-06", "20:00", 60),
        ],
    );
    card
}

fn utc(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

/// Back to Home, then to the Menu's `entry`.
fn open_from_menu(world: &mut World, entry: MenuEntry) {
    for _ in 0..4 {
        if world.app.screen() == Screen::Home {
            break;
        }
        long(world, Button::A);
        world.run_for(ms(1_000));
    }
    assert_eq!(world.app.screen(), Screen::Home);
    long(world, Button::B);
    for _ in 0..12 {
        let ViewModel::Menu(menu) = view_of(world) else {
            panic!("the Menu is on show: {:?}", world.app.screen());
        };
        if menu.rows[menu.cursor].entry == entry {
            break;
        }
        short(world, Button::B);
    }
    long(world, Button::B);
    world.run_for(ms(1_000));
}

/// The titles of today's events on the Calendar.
fn calendar_today(world: &mut World) -> Vec<String> {
    open_from_menu(world, MenuEntry::Calendar);
    let ViewModel::CalendarDay(day) = view_of(world) else {
        panic!("the Calendar's day");
    };
    let titles = day.events.iter().map(|e| e.title.clone()).collect();
    titles
}

/// The newest memo's workbench with the cursor on its first change.
fn open_first_change(world: &mut World) {
    open_from_menu(world, MenuEntry::Memos);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    common::walk_to(world, Bench::List(Pill::Changes, 0));
}

#[test]
fn a_memo_deletes_an_event_and_its_undo_stop_brings_it_back_with_its_reminder() {
    // the control: with the climbing the clock chip is set for its reminder at 17:30
    let mut control = org_device(card(), MONDAY, true, true);
    control.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(control.alarm, Some(utc(MONDAY + 8 * 3_600 + 1_800)));

    let mut world = org_device(card(), MONDAY, true, true);
    world.model.script(
        common::id(4),
        1,
        [Round1 {
            changes: vec![draft::delete("today's climbing appointment")],
            ..draft::round1("Climbing")
        }],
    );
    world
        .model
        .script(common::id(4), 2, [draft::follow_up([draft::clear(0, 1)])]);
    record_and_organise(&mut world, 4, "Delete today's climbing appointment");

    assert!(
        event_named(&world, "Climbing").is_none(),
        "the event is gone"
    );
    assert_eq!(changes_of(&world), [(4, ChangeKind::Delete, false)]);
    assert_eq!(
        world.sleeps.len(),
        1,
        "the device went to sleep after the memo"
    );
    assert_eq!(world.alarm, None, "nothing is left to wake for");

    // the next wake reads the card: the event is gone there too
    let mut world = woken_later(&world, MONDAY);
    assert_eq!(calendar_today(&mut world), ["Dinner with Ana"]);

    open_first_change(&mut world);
    let ViewModel::Workbench(bench) = view_of(&world) else {
        panic!("the workbench");
    };
    assert_eq!(bench.bench, Bench::List(Pill::Changes, 0));
    let Panel::Changes(changes) = &bench.panel else {
        panic!("the changes panel");
    };
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Delete);
    assert_eq!(changes[0].title, "Climbing", "`Deleted: Climbing`");
    assert_eq!(changes[0].more, 0);
    assert!(matches!(
        changes[0].what,
        ChangeWhat::Applied { undone: false, .. }
    ));
    assert_eq!(bench.action, Action::Is(Label::Undo), "the undo stop");

    long(&mut world, Button::B);
    world.run_for(ms(2_000));
    let back = event_named(&world, "Climbing").expect("the event is back");
    let reminders = agenda_of(&world).reminders(back.reminders);
    assert_eq!(reminders.len(), 1, "with its reminder");
    assert_eq!(reminders[0].state, ReminderState::Pending);
    assert_eq!(changes_of(&world), [(4, ChangeKind::Delete, true)]);
    assert_eq!(calendar_today(&mut world), ["Climbing", "Dinner with Ana"]);

    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(
        world.alarm,
        Some(utc(MONDAY + 8 * 3_600 + 1_800)),
        "the alarm is worked out again"
    );
}

/// R66: "delete both climbing appointments" is one change over two events; its workbench line shows
/// the first title and the count of the other, one undo brings both back.
#[test]
fn a_delete_over_two_events_is_one_line_with_the_count_and_one_undo() {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(
        &mut card,
        [
            event_op(1, "Climbing", "2025-10-06", "18:00", 120),
            event_op(2, "Climbing", "2025-10-06", "18:00", 120),
            event_op(3, "Dinner with Ana", "2025-10-06", "20:00", 60),
        ],
    );
    let mut world = org_device(card, MONDAY, true, true);
    world.model.script(
        common::id(4),
        1,
        [Round1 {
            changes: vec![draft::all_of(
                nota_core::organise::schema::ChangeKind::Delete,
                "both climbing appointments",
            )],
            ..draft::round1("Climbing")
        }],
    );
    world.model.script(
        common::id(4),
        2,
        [draft::follow_up([draft::clear_all(0, &[1, 2])])],
    );
    record_and_organise(&mut world, 4, "Delete both climbing appointments");
    assert_eq!(agenda_of(&world).events().count(), 1);

    let mut world = woken_later(&world, MONDAY);
    open_first_change(&mut world);
    let ViewModel::Workbench(bench) = view_of(&world) else {
        panic!("the workbench");
    };
    let Panel::Changes(changes) = &bench.panel else {
        panic!("the changes panel");
    };
    assert_eq!(changes.len(), 1, "one line for both");
    assert_eq!(
        (changes[0].title.as_str(), changes[0].more),
        ("Climbing", 1)
    );

    long(&mut world, Button::B);
    world.run_for(ms(2_000));
    assert_eq!(agenda_of(&world).events().count(), 3, "both are back");
}
