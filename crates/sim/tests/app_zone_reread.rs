// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The first zone saved re-reads what is still ahead, end to end: the real `App` and
//! `nota_storage::agenda` on an in-memory card. The record is on the card before the page is
//! answered, `zre` follows it, the undo is one more record, and a later zone change ends the offer.
//! The virtual clock starts at 2025-10-09 08:53 UTC (10:53 in Berlin).

mod common;

use common::{boot, recording_bytes};
use nota_core::agenda::journal::{
    BodyRow, EventRow, MemoRow, Op, OriginRow, Outcome, Record, ReminderRow, ReminderSpecRow,
    ReminderStateRow, SourceRow, TaskRow, WhenRow,
};
use nota_core::agenda::model::{Agenda, ReminderSpec, TaskId};
use nota_core::ports::Settings;
use nota_core::settings::{SettingsChange, ZoneName};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{card_with, ms, World};
use nota_storage::agenda;
use nota_storage::{MemVfs, Persistence};

fn utc_when(date: &str, time: &str) -> WhenRow {
    WhenRow {
        date: date.to_owned(),
        time: Some(time.to_owned()),
        zone: "UTC".to_owned(),
    }
}

fn task_row(n: u32, due: (&str, &str), reminder: Option<(&str, &str)>) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: format!("Task {n}"),
            description: String::new(),
            project_id: 1,
            labels: vec![],
            priority: 0,
            due_date: Some(due.0.to_owned()),
            due_time: Some(due.1.to_owned()),
            zone: Some("UTC".to_owned()),
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: reminder
                .map(|(date, time)| ReminderRow {
                    spec: ReminderSpecRow::At(utc_when(date, time)),
                    state: ReminderStateRow::Pending,
                    o: false,
                })
                .into_iter()
                .collect(),
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Memo(1),
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

fn event_row() -> EventRow {
    EventRow {
        id: 1,
        title: "Dentist".to_owned(),
        start_date: Some("2025-10-10".to_owned()),
        start_time: Some("10:00".to_owned()),
        zone: Some("UTC".to_owned()),
        end: nota_core::agenda::journal::EndRow::Point,
        place: String::new(),
        people: vec![],
        notes: String::new(),
        reminders: vec![],
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source: SourceRow::Memo(1),
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

/// Memo 1 made task 1 (tomorrow 17:00 with a reminder at 08:00), task 2 (last week) and an event
/// tomorrow 10:00, all placed under `UTC` as before any zone was saved.
fn card() -> MemVfs {
    let mut card = card_with(&[1, 2].map(|n| (n, recording_bytes(30))));
    let commit = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 1_760_000_001,
        op: Op::Commit {
            memo: MemoRow {
                memo: 1,
                title: "Memo 1".to_owned(),
                summary: vec![],
                labels: vec![],
                people: vec![],
                projects: vec![],
                tasks: vec![1, 2],
                events: vec![1],
                changes: vec![],
                notes: vec![],
                model: "test-model".to_owned(),
                schema: 2,
                at: 200,
                usage: None,
            },
            outcome: Outcome {
                tasks: vec![
                    task_row(1, ("2025-10-10", "17:00"), Some(("2025-10-10", "08:00"))),
                    task_row(2, ("2025-10-01", "09:00"), None),
                ],
                events: vec![event_row()],
                ..Outcome::default()
            },
        },
    };
    agenda::append(&mut card, &commit).expect("appended");
    card
}

fn device() -> World {
    let mut world = World::new(boot(true, true), Some(card()));
    world.store_latency = ms(150);
    world.start();
    world.run_for(ms(1_000));
    assert!(world.app.agenda().is_some(), "the agenda is in memory");
    world
}

fn request(world: &mut World, n: u32, event: WebEvent) -> Option<WebReply> {
    world.request(event);
    world.run_for(ms(600));
    world.reply_to(Ticket::new(n))
}

fn set_zone(world: &mut World, n: u32, name: &str) -> Option<WebReply> {
    let change = SettingsChange::SetZone(ZoneName::parse(name).unwrap());
    request(
        world,
        n,
        WebEvent::Settings {
            ticket: Ticket::new(n),
            change,
        },
    )
}

fn undo(world: &mut World, n: u32) -> Option<WebReply> {
    request(
        world,
        n,
        WebEvent::ZoneUndo {
            ticket: Ticket::new(n),
        },
    )
}

fn zones(agenda: &Agenda) -> [String; 4] {
    let task = |n: u32| agenda.task(TaskId::new(n).unwrap()).unwrap();
    let reminder = match agenda
        .reminders(task(1).body.reminders)
        .first()
        .map(|r| r.spec)
    {
        Some(ReminderSpec::At { zone, .. }) => agenda.zone(zone).to_owned(),
        other => format!("{other:?}"),
    };
    [
        agenda.zone(task(1).body.due.unwrap().zone).to_owned(),
        reminder,
        agenda.zone(task(2).body.due.unwrap().zone).to_owned(),
        agenda
            .zone(agenda.events().next().unwrap().start.unwrap().zone)
            .to_owned(),
    ]
}

fn stored_id(world: &World) -> Option<u32> {
    world.settings.clone().zone_reread().unwrap()
}

fn journal(world: &World) -> String {
    let bytes = world
        .card()
        .contents(nota_core::card_path!("DATA/LOG.JSL"))
        .expect("journal");
    String::from_utf8(bytes).unwrap()
}

fn reload(world: &World) -> World {
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert!(back.app.agenda().is_some(), "loaded after the power cut");
    back
}

#[test]
fn the_first_zone_re_reads_what_is_ahead_and_the_card_has_it_before_the_page_is_answered() {
    let mut world = device();
    assert_eq!(zones(world.app.agenda().unwrap()), ["UTC"; 4]);
    assert_eq!(
        set_zone(&mut world, 1, "Europe/Berlin"),
        Some(WebReply::Saved)
    );
    let agenda = world.app.agenda().unwrap();
    assert_eq!(
        zones(agenda),
        ["Europe/Berlin", "Europe/Berlin", "UTC", "Europe/Berlin"],
        "task 1, its reminder and the event moved; last week's task did not"
    );
    assert_eq!(world.app.zone_moved(), 2);
    assert!(journal(&world).contains(r#""src":"device","op":"zone.reread""#));
    let id = stored_id(&world).expect("zre is stored");
    assert!(
        journal(&world).contains(&format!(r#""id":{id},"zone":"Europe/Berlin""#)),
        "the id the device keeps is the record's"
    );

    let back = reload(&world);
    assert_eq!(
        zones(back.app.agenda().unwrap()),
        zones(world.app.agenda().unwrap())
    );
    assert_eq!(back.app.zone_moved(), 2, "the offer survives a restart");
}

#[test]
fn the_undo_is_one_record_and_puts_the_names_back() {
    let mut world = device();
    set_zone(&mut world, 1, "Europe/Berlin");
    assert_eq!(undo(&mut world, 2), Some(WebReply::Saved));
    assert_eq!(zones(world.app.agenda().unwrap()), ["UTC"; 4]);
    assert_eq!(world.app.zone_moved(), 0);
    assert_eq!(stored_id(&world), None, "zre is removed");
    assert_eq!(journal(&world).matches(r#""op":"zone.undo""#).count(), 1);
    assert!(
        journal(&world).contains(r#""src":"page","op":"zone.undo""#),
        "the page's undo is the page's"
    );
    let back = reload(&world);
    assert_eq!(zones(back.app.agenda().unwrap()), ["UTC"; 4]);
    assert_eq!(back.app.zone_moved(), 0);
    // nothing is left to undo a second time
    assert_eq!(undo(&mut world, 3), Some(WebReply::AlreadyGone));
}

#[test]
fn a_later_zone_change_ends_the_offer_and_moves_nothing() {
    let mut world = device();
    set_zone(&mut world, 1, "Europe/Berlin");
    assert!(stored_id(&world).is_some());
    assert_eq!(set_zone(&mut world, 2, "Asia/Tokyo"), Some(WebReply::Saved));
    assert_eq!(stored_id(&world), None);
    assert_eq!(world.app.zone_moved(), 0);
    assert_eq!(
        zones(world.app.agenda().unwrap()),
        ["Europe/Berlin", "Europe/Berlin", "UTC", "Europe/Berlin"],
        "the names of the first zone stay: the dates are kept as they were meant"
    );
    assert_eq!(journal(&world).matches(r#""op":"zone.reread""#).count(), 1);
    assert_eq!(undo(&mut world, 3), Some(WebReply::AlreadyGone));
    assert_eq!(
        zones(world.app.agenda().unwrap())[0],
        "Europe/Berlin",
        "an undo with nothing offered changes nothing"
    );
}

#[test]
fn saving_the_same_zone_again_keeps_the_offer() {
    let mut world = device();
    set_zone(&mut world, 1, "Europe/Berlin");
    let id = stored_id(&world);
    assert_eq!(
        set_zone(&mut world, 2, "Europe/Berlin"),
        Some(WebReply::Saved)
    );
    assert_eq!(stored_id(&world), id);
    assert_eq!(world.app.zone_moved(), 2);
}

/// A device whose card holds one task due on `date` at 17:00, placed under `UTC`.
fn with_one_task(date: &str) -> World {
    let mut card = card_with(&[(1, recording_bytes(30))]);
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: 1_760_000_001,
        op: Op::TaskSet {
            task: task_row(1, (date, "17:00"), None),
        },
    };
    agenda::append(&mut card, &record).expect("appended");
    let mut world = World::new(boot(true, true), Some(card));
    world.store_latency = ms(150);
    world.start();
    world.run_for(ms(1_000));
    world
}

#[test]
fn a_zone_saved_when_nothing_is_ahead_writes_no_record() {
    let mut world = with_one_task("2025-10-01");
    assert_eq!(
        set_zone(&mut world, 1, "Europe/Berlin"),
        Some(WebReply::Saved)
    );
    assert!(
        !journal(&world).contains("zone.reread"),
        "last week is past"
    );
    assert_eq!(stored_id(&world), None);
    assert_eq!(world.app.zone_moved(), 0);
}

#[test]
fn utc_under_any_name_moves_no_name() {
    let mut world = with_one_task("2025-10-12");
    assert_eq!(set_zone(&mut world, 1, "Etc/UTC"), Some(WebReply::Saved));
    assert!(!journal(&world).contains("zone.reread"));
    assert_eq!(stored_id(&world), None);
}

#[test]
fn an_undo_leaves_what_the_page_edited_since() {
    use nota_core::agenda::edit::{Edit, TaskForm};
    let mut world = device();
    set_zone(&mut world, 1, "Europe/Berlin");
    let seen = world
        .app
        .agenda()
        .unwrap()
        .task(TaskId::new(1).unwrap())
        .unwrap()
        .changed;
    world.run_for(ms(5_000));
    let form = TaskForm {
        title: "Renamed".to_owned(),
        description: String::new(),
        project: 1,
        tags: vec![],
        priority: 3,
        due_date: Some("2025-10-10".to_owned()),
        due_time: Some("17:00".to_owned()),
        reminders: vec![],
        done: false,
    };
    let edit = WebEvent::Edit {
        ticket: Ticket::new(2),
        edit: Box::new(Edit::Task {
            id: TaskId::new(1).unwrap(),
            seen,
            form,
        }),
    };
    assert_eq!(request(&mut world, 2, edit), Some(WebReply::Saved));
    assert_eq!(world.app.zone_moved(), 1, "the edited task is not offered");
    assert_eq!(undo(&mut world, 3), Some(WebReply::Saved));
    assert_eq!(
        zones(world.app.agenda().unwrap())[3],
        "UTC",
        "the event went back"
    );
    assert_eq!(
        world.app.agenda().unwrap().zone(
            world
                .app
                .agenda()
                .unwrap()
                .task(TaskId::new(1).unwrap())
                .unwrap()
                .body
                .due
                .unwrap()
                .zone
        ),
        "Europe/Berlin",
        "the edit wrote its own zone"
    );
}
