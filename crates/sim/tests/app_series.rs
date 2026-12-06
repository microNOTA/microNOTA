// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The page makes a weekly series, changes it and ends it; the device's screens follow within
//! `P_WEB_SYNC` and a reboot keeps it: the real `App`, store and `nota_storage::agenda` on an
//! in-memory card. The planners' rules are `agenda/tests/series.rs`.

mod common;

use common::org::{agenda_of, due_of, org_device, tasks_named, title_of, MONDAY};
use common::{long, recording_bytes, short, tasks_to_all};
use nota_core::agenda::edit::{Edit, TaskForm};
use nota_core::agenda::model::TaskId;
use nota_core::agenda::series::{Rule, SeriesRule, WeekdaySet};
use nota_core::date::CivilDate;
use nota_core::params::P_WEB_SYNC;
use nota_core::time::Weekday;
use nota_core::view::{MenuEntry, ViewModel};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::{Button, UnixSecs};
use nota_sim::{card_with, ms, World};
use nota_storage::Persistence;

fn request(world: &mut World, n: u32, edit: Edit) -> WebReply {
    let sent = world.now();
    world.request(WebEvent::Edit {
        ticket: Ticket::new(n),
        edit: Box::new(edit),
    });
    world.run_for(P_WEB_SYNC);
    let replies = world.replies.entries_snapshot();
    let reply = replies
        .iter()
        .find(|r| r.item.0 == Ticket::new(n))
        .unwrap_or_else(|| panic!("no reply to ticket {n}"));
    assert!(
        reply.at.get() - sent.get() < P_WEB_SYNC.get(),
        "the reply took {} ms",
        reply.at.get() - sent.get()
    );
    reply.item.1
}

fn form(title: &str, due: &str) -> TaskForm {
    TaskForm {
        title: title.to_owned(),
        description: String::new(),
        project: 1,
        tags: vec![],
        priority: 0,
        due_date: Some(due.to_owned()),
        due_time: Some("09:00".to_owned()),
        reminders: vec![],
        done: false,
    }
}

fn mondays(until: (u16, u8, u8)) -> SeriesRule {
    SeriesRule {
        rule: Rule::Weeks {
            n: 1,
            weekdays: WeekdaySet::of(&[Weekday::Mon]),
        },
        until: CivilDate::new(until.0, until.1, until.2).unwrap(),
    }
}

/// `(id, date, done)` of the tasks called `title`, by id.
fn series_of(world: &World, title: &str) -> Vec<(u32, String, bool)> {
    let mut all: Vec<_> = tasks_named(world, title)
        .iter()
        .map(|t| {
            let date = due_of(t).map(|(date, _)| date.to_string());
            (t.id.get(), date.unwrap_or_default(), t.done)
        })
        .collect();
    all.sort();
    all
}

/// Opens Tasks from the Menu in its `ALL` view, which lists every open task.
fn show_all_tasks(world: &mut World) {
    long(world, Button::B);
    for _ in 0..8 {
        let ViewModel::Menu(menu) = world.app.view() else {
            panic!("the Menu is on show");
        };
        if menu.rows[menu.cursor].entry == MenuEntry::Tasks {
            break;
        }
        short(world, Button::B);
    }
    long(world, Button::B);
    world.run_for(ms(1_000));
    tasks_to_all(world);
}

/// What the Tasks screen of the device lists.
fn on_screen(world: &World) -> usize {
    world.app.tasks_screen(None, 0).unwrap().window.total
}

fn stamp_of(world: &World, id: u32) -> UnixSecs {
    agenda_of(world)
        .task(TaskId::new(id).unwrap())
        .unwrap()
        .changed
}

#[test]
fn the_page_makes_a_weekly_series_changes_it_and_ends_it_and_a_reboot_keeps_it() {
    let card = card_with(&[(1, recording_bytes(30))]);
    let mut world = org_device(card, MONDAY, true, false);
    show_all_tasks(&mut world);
    assert_eq!(on_screen(&world), 0);

    // created: Mondays from the 13th of October to the 3rd of November (2025)
    let made = Edit::NewSeries {
        form: form("Water the plants", "2025-10-13"),
        series: mondays((2025, 11, 3)),
    };
    assert_eq!(request(&mut world, 1, made), WebReply::Saved);
    let ids = |s: &[(u32, String, bool)]| s.iter().map(|t| t.0).collect::<Vec<_>>();
    let dates = |s: &[(u32, String, bool)]| s.iter().map(|t| t.1.clone()).collect::<Vec<_>>();
    let first = series_of(&world, "Water the plants");
    assert_eq!(
        dates(&first),
        ["2025-10-13", "2025-10-20", "2025-10-27", "2025-11-03"]
    );
    assert_eq!(on_screen(&world), 4, "the Tasks screen has them at once");
    assert_eq!(agenda_of(&world).next_ids().series, 2);

    // changed: a new title and an earlier end
    let seen = stamp_of(&world, 2);
    let changed = Edit::ChangeSeries {
        id: TaskId::new(2).unwrap(),
        seen,
        form: form("Water the herbs", "2025-10-20"),
        series: mondays((2025, 10, 27)),
    };
    assert_eq!(request(&mut world, 2, changed), WebReply::Saved);
    let second = series_of(&world, "Water the herbs");
    assert_eq!(dates(&second), ["2025-10-13", "2025-10-20", "2025-10-27"]);
    assert_eq!(
        ids(&second),
        [1, 2, 3],
        "the ids of the first instances are kept"
    );
    assert!(series_of(&world, "Water the plants").is_empty());
    assert_eq!(on_screen(&world), 3);

    // the first one is done on the device's own screen path (the page's toggle), then the series
    // is ended after the second instance: the done one stays
    let done = Edit::TaskDone {
        id: TaskId::new(1).unwrap(),
        seen: stamp_of(&world, 1),
        done: true,
    };
    assert_eq!(request(&mut world, 3, done), WebReply::Saved);
    let seen = stamp_of(&world, 3);
    let ended = Edit::ChangeSeries {
        id: TaskId::new(3).unwrap(),
        seen,
        form: form("Water the herbs", "2025-10-27"),
        series: mondays((2025, 10, 20)),
    };
    assert_eq!(request(&mut world, 4, ended), WebReply::Saved);
    let third = series_of(&world, "Water the herbs");
    assert_eq!(
        third,
        [
            (1, "2025-10-13".to_owned(), true),
            (2, "2025-10-20".to_owned(), false)
        ],
        "the done instance stays, the open one beyond the end goes"
    );
    assert_eq!(on_screen(&world), 2);

    // a stale form is refused and changes nothing
    let stale = Edit::ChangeSeries {
        id: TaskId::new(2).unwrap(),
        seen: UnixSecs::new(1),
        form: form("Never", "2025-10-20"),
        series: mondays((2025, 10, 20)),
    };
    assert_eq!(request(&mut world, 5, stale), WebReply::ChangedSince);
    assert!(series_of(&world, "Never").is_empty());

    // a reboot: the card holds what the screens showed
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(series_of(&back, "Water the herbs"), third);
    show_all_tasks(&mut back);
    assert_eq!(on_screen(&back), 2);
    assert_eq!(
        agenda_of(&back).next_ids().series,
        2,
        "the series id is not used again"
    );
    let kept = agenda_of(&back).task(TaskId::new(2).unwrap()).unwrap();
    assert_eq!(title_of(&back, kept), "Water the herbs");
    assert!(kept.series.is_some());
}
