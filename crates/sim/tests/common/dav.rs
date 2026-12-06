// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers of the CalDAV scenarios: a device with a Calendar row and/or a Tasks row connected to one `FakeDav` (the Calendar
//! row's collection is `cal`, the Tasks row's lists are `tasks` and `work`), the state of each row on the card, and the
//! readers of what the server holds.

use nota_core::agenda::edit::Edit;
use nota_core::agenda::journal::{EventRow, Op, TaskRow};
use nota_core::connect::conv::Host;
use nota_core::connect::{Chosen, ConnState, Kind, ListChoice, Slot};
use nota_core::params::P_TX_JOIN_COOLDOWN;
use nota_core::time::UnixSecs;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::connect::{Comp, FakeDav};
use nota_sim::{ms, World};

use super::conn::{device_zoned, epoch, session, SYNCED};
use super::org::{agenda_of, event_named, task_named, MONDAY};

pub const SITE: &str = "dav.example.com";

pub fn host() -> Host {
    Host::new(SITE, 443).expect("a host")
}

/// A Radicale-like server with the Calendar row's calendar and two task lists.
pub fn server() -> FakeDav {
    let mut dav = FakeDav::radicale(host());
    dav.add_calendar("cal", "Calendar", &[Comp::Event]);
    dav.add_calendar("tasks", "Tasks", &[Comp::Todo]);
    dav.add_calendar("work", "Work", &[Comp::Todo]);
    dav
}

/// The Calendar row's state: the chosen calendar; `read` the time of its last read (none: a first sync).
pub fn cal_state(dav: &FakeDav, read: Option<i64>) -> ConnState {
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(SYNCED));
    state.cal = Some(Chosen {
        id: dav.coll_path("cal"),
        name: "Calendar".to_owned(),
    });
    if let Some(at) = read {
        state.read_done(UnixSecs::new(at));
    }
    state
}

fn list(dav: &FakeDav, id: &str, name: &str, project: u32, default: bool) -> ListChoice {
    ListChoice {
        id: dav.coll_path(id),
        name: name.to_owned(),
        project,
        default,
        cursor: None,
    }
}

/// The Tasks row's state: Inbox is the list `tasks`; with `work`, project 2 is the list `work`.
pub fn task_state(dav: &FakeDav, read: Option<i64>, work: bool) -> ConnState {
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(SYNCED));
    state.lists.push(list(dav, "tasks", "Tasks", 1, true));
    if work {
        state.lists.push(list(dav, "work", "Work", 2, false));
    }
    if let Some(at) = read {
        state.read_done(UnixSecs::new(at));
    }
    state
}

/// A started device in UTC (the scenarios' clock) with the rows given and the server attached.
pub fn device(
    ops: impl IntoIterator<Item = Op>,
    dav: FakeDav,
    cal: Option<ConnState>,
    tasks: Option<ConnState>,
) -> World {
    device_in(ops, dav, cal, tasks, "UTC")
}

pub fn device_in(
    ops: impl IntoIterator<Item = Op>,
    dav: FakeDav,
    cal: Option<ConnState>,
    tasks: Option<ConnState>,
    zone: &str,
) -> World {
    let rows = [
        cal.map(|s| (Kind::CalDav, Some(s))),
        tasks.map(|s| (Kind::CalDav, Some(s))),
    ];
    let mut world = device_zoned(ops, rows, false, zone, &|_, settings| {
        settings.url = format!("https://{SITE}/");
    });
    world.dav = Some(dav);
    world
}

pub fn dav(world: &World) -> &FakeDav {
    world.dav.as_ref().expect("a server")
}

pub fn dav_mut(world: &mut World) -> &mut FakeDav {
    world.dav.as_mut().expect("a server")
}

/// Every `SUMMARY` of the objects of collection `id`, sorted.
pub fn summaries(world: &World, id: &str) -> Vec<String> {
    let dav = dav(world);
    let mut out: Vec<String> = dav
        .names(id)
        .iter()
        .filter_map(|name| dav.object(id, name))
        .flat_map(|object| {
            object
                .data
                .lines()
                .filter_map(|line| line.strip_prefix("SUMMARY:"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort();
    out
}

/// The UTC time of the device now (the scenarios start at `MONDAY`).
pub fn utc(world: &World) -> i64 {
    MONDAY + (world.now().get() / 1000) as i64
}

/// Another session, after the cool-down a failed one leaves.
pub fn again(world: &mut World) {
    world.run_for(P_TX_JOIN_COOLDOWN.saturating_add(ms(1_000)));
    session(world);
}

/// An object as the server holds it.
pub fn body(world: &World, id: &str, name: &str) -> String {
    dav(world)
        .object(id, name)
        .unwrap_or_else(|| panic!("no object {id}/{name}"))
        .data
        .clone()
}

/// The user changes a task on the device: `change` edits its row, which is stamped later than the link.
pub fn edit_task(world: &mut World, title: &str, change: impl FnOnce(&mut TaskRow)) {
    let task = task_named(world, title).expect("the task");
    let mut row = TaskRow::of(agenda_of(world), &task);
    change(&mut row);
    row.changed = utc(world) + 600;
    world
        .commit(Op::TaskSet { task: row })
        .expect("the edit is accepted");
    world.run_for(ms(2_000));
}

/// The same for the event titled `title` that starts on `date` (`YYYY-MM-DD`).
pub fn edit_event(world: &mut World, title: &str, date: &str, change: impl FnOnce(&mut EventRow)) {
    let event = events_of(world, title)
        .into_iter()
        .find(|e| e.start_date.as_deref() == Some(date))
        .expect("the event");
    let mut row = event;
    change(&mut row);
    row.changed = utc(world) + 600;
    world
        .commit(Op::EventSet { event: row })
        .expect("the edit is accepted");
    world.run_for(ms(2_000));
}

/// The same for an undated event titled `title`.
pub fn edit_event_undated(world: &mut World, title: &str, change: impl FnOnce(&mut EventRow)) {
    let mut row = events_of(world, title)
        .into_iter()
        .find(|e| e.start_date.is_none())
        .expect("the event");
    change(&mut row);
    row.changed = utc(world) + 600;
    world
        .commit(Op::EventSet { event: row })
        .expect("the edit is accepted");
    world.run_for(ms(2_000));
}

/// The rows of the events titled `title`.
pub fn events_of(world: &World, title: &str) -> Vec<EventRow> {
    let agenda = agenda_of(world);
    agenda
        .events()
        .filter(|e| agenda.text(e.title) == title)
        .map(|e| EventRow::of(agenda, e))
        .collect()
}

/// The page deletes a task / an event.
pub fn page_delete_task(world: &mut World, title: &str) {
    let task = task_named(world, title).expect("the task");
    page(
        world,
        Edit::TaskDelete {
            id: task.id,
            seen: task.changed,
        },
    );
}

pub fn page_delete_event(world: &mut World, title: &str, date: &str) {
    let row = events_of(world, title)
        .into_iter()
        .find(|e| e.start_date.as_deref() == Some(date))
        .expect("the event");
    let event = agenda_of(world)
        .event(nota_core::agenda::model::EventId::new(row.id).expect("an id"))
        .copied()
        .expect("in the agenda");
    page(
        world,
        Edit::EventDelete {
            id: event.id,
            seen: event.changed,
        },
    );
}

pub fn page(world: &mut World, edit: Edit) {
    let ticket = Ticket::new(900);
    world.request(WebEvent::Edit {
        ticket,
        edit: Box::new(edit),
    });
    world.run_for(ms(3_000));
    assert_eq!(world.reply_to(ticket), Some(WebReply::Saved));
}

pub fn has_event(world: &World, title: &str) -> bool {
    event_named(world, title).is_some()
}

pub fn row(slot: Slot) -> usize {
    usize::from(slot.number()) - 1
}

/// The ops that link projects 1 and 2 to the lists `tasks` and `work` (project 2 is made too).
pub fn project_ops(dav: &FakeDav) -> Vec<Op> {
    use nota_core::agenda::journal::{LinkSetRow, SubjectRow};
    let list = |project, id: &str| LinkSetRow {
        subject: SubjectRow::Project(project),
        id: dav.coll_path(id),
        v: String::new(),
        ds: SYNCED,
        h: String::new(),
        o: String::new(),
    };
    vec![
        super::org::project_op(2, "Work"),
        Op::LinkSet {
            c: Slot::Task.number(),
            e: epoch(),
            rows: vec![list(1, "tasks"), list(2, "work")],
        },
    ]
}

/// A started device with the Tasks row only: Inbox and Work lists, `ops` after the projects.
pub fn tasks_device(dav: FakeDav, read: Option<i64>, ops: impl IntoIterator<Item = Op>) -> World {
    let mut all = project_ops(&dav);
    all.extend(ops);
    let state = task_state(&dav, read, true);
    device(all, dav, None, Some(state))
}

/// The tasks of the agenda as `title (project)`, sorted.
pub fn task_list(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let mut out: Vec<String> = agenda
        .tasks()
        .map(|t| format!("{} ({})", agenda.text(t.body.title), t.body.project.get()))
        .collect();
    out.sort();
    out
}

/// A started device with the Calendar row only (its calendar is `cal`), in Europe/Berlin.
pub fn event_device(dav: FakeDav, ops: impl IntoIterator<Item = Op>) -> World {
    let state = cal_state(&dav, None);
    device_in(ops, dav, Some(state), None, "Europe/Berlin")
}
