// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! `DEFAULTS ›` end to end in virtual time: `EVENT LENGTH` and `MORNING` are changed on the device
//! between two memos; the first memo keeps what it was organised with, the second gets the new
//! value, and the value survives a reboot.

mod common;

use common::org::{
    agenda_of, date, event_named, org_device, record_and_organise, task_named, MONDAY,
};
use common::{chord_long, chord_short, id, last_frame, long, short};
use nota_core::agenda::model::{End, ReminderSpec};
use nota_core::app::Screen;
use nota_core::organise::schema::{DateOrigin, Round1};
use nota_core::params::{P_EVT_LEN_STEPS, P_HOLD, P_MORNING_STEPS};
use nota_core::view::{SettingKey, SettingValue, SettingsLevel, ViewModel};
use nota_core::Button;
use nota_sim::model::draft::{self, task_on};
use nota_sim::{ms, World};
use nota_storage::{MemVfs, Persistence};

/// `DEFAULTS ›` in the top level (after `BAT SAVER`).
const DEFAULTS_ROW: usize = 11;

/// B long: the next value of the row under the cursor.
fn step(world: &mut World) {
    world.press(Button::B, ms(P_HOLD.get() + 200));
    world.run_for(ms(P_HOLD.get() + 250));
}

/// Opens Settings and `DEFAULTS ›`, steps the row `row` of the level once and leaves for Home.
fn change_default(world: &mut World, row: usize) {
    chord_long(world);
    world.run_for(ms(4_000));
    for _ in 0..DEFAULTS_ROW {
        short(world, Button::B);
    }
    long(world, Button::B);
    assert_eq!(
        world.app.screen(),
        Screen::Settings(SettingsLevel::Defaults)
    );
    for _ in 0..row {
        short(world, Button::B);
    }
    step(world);
    chord_short(world);
    assert_eq!(world.app.screen(), Screen::Home);
}

fn shown(world: &World, key: SettingKey) -> SettingValue {
    match last_frame(world) {
        ViewModel::Settings(view) => view
            .rows
            .into_iter()
            .find(|r| r.key == key)
            .map(|r| r.value)
            .expect("the row"),
        other => panic!("expected Settings, got {other:?}"),
    }
}

fn dinner(title: &str) -> Round1 {
    Round1 {
        events: vec![draft::event_on(
            title,
            "2025-10-10",
            "18:00",
            DateOrigin::Explicit,
        )],
        ..draft::round1(title)
    }
}

fn call(title: &str) -> Round1 {
    let mut reminder = draft::reminder_at("2025-10-10", "00:00");
    reminder.at_time = None;
    Round1 {
        tasks: vec![nota_core::organise::schema::TaskDraft {
            reminders: vec![reminder],
            ..task_on(title, "2025-10-10", None, DateOrigin::Explicit)
        }],
        ..draft::round1(title)
    }
}

#[test]
fn the_event_length_changed_between_two_memos_applies_to_the_second_only() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.script(id(1), 1, [dinner("Dinner with Ana")]);
    record_and_organise(&mut world, 1, "Dinner with Ana on Friday at six");
    let first = event_named(&world, "Dinner with Ana").expect("organised");
    assert_eq!(first.end, End::Length(60), "P_EVT_LEN, 1 h");

    change_default(&mut world, 0);
    assert_eq!(world.app.ui_settings().event_len, P_EVT_LEN_STEPS[2]);

    world.model.script(id(2), 1, [dinner("Climbing")]);
    record_and_organise(&mut world, 2, "Climbing on Friday at six");
    let second = event_named(&world, "Climbing").expect("organised");
    assert_eq!(second.end, End::Length(120), "the setting, 2 h");
    assert_eq!(
        event_named(&world, "Dinner with Ana").map(|e| e.end),
        Some(End::Length(60)),
        "the stored one keeps its length"
    );

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(back.app.ui_settings().event_len, P_EVT_LEN_STEPS[2]);
    chord_long(&mut back);
    for _ in 0..DEFAULTS_ROW {
        short(&mut back, Button::B);
    }
    long(&mut back, Button::B);
    assert_eq!(
        shown(&back, SettingKey::EventLen),
        SettingValue::EventLen(P_EVT_LEN_STEPS[2]),
        "the row shows 2 h after a reboot"
    );
}

#[test]
fn morning_changed_between_two_memos_applies_to_the_second_only() {
    let mut world = org_device(MemVfs::new(), MONDAY, true, true);
    world.model.script(id(1), 1, [call("Call Ben")]);
    record_and_organise(&mut world, 1, "Remind me on Friday to call Ben");
    let at = |world: &World, title: &str| {
        let task = task_named(world, title).expect("organised");
        match agenda_of(world).reminders(task.body.reminders)[0].spec {
            ReminderSpec::At { date, clock, .. } => (date, clock.to_string()),
            other => panic!("a reminder at a time, got {other:?}"),
        }
    };
    assert_eq!(at(&world, "Call Ben"), (date(2025, 10, 10), "09:00".into()));

    change_default(&mut world, 1);
    assert_eq!(world.app.ui_settings().morning, P_MORNING_STEPS[3]);

    world.model.script(id(2), 1, [call("Call Clara")]);
    record_and_organise(&mut world, 2, "Remind me on Friday to call Clara");
    assert_eq!(
        at(&world, "Call Clara"),
        (date(2025, 10, 10), "10:00".into()),
        "the setting"
    );
    assert_eq!(
        at(&world, "Call Ben"),
        (date(2025, 10, 10), "09:00".into()),
        "the stored one keeps its time"
    );
}
