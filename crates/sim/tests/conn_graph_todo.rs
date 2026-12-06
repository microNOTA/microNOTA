// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Graph's To Do conversations against `FakeGraph`: the `tx` thread's driver runs the same `connect::graph` arms the board
//! runs for the Tasks row (the lists to choose from, one list read through its delta, pushes with the key as a linked
//! resource, a move as copy and delete). The shapes the fake serves are its reading of Microsoft's reference pages.

use std::cell::Cell;

use nota_core::connect::conv::{Class, Conversation, Hosts, RemoteFields, RemoteItem, When};
use nota_core::connect::graph::{self, Setup};
use nota_core::connect::phase::{ConnOrder, ConnReply, Put, Puts, ReadAsk};
use nota_core::connect::run::{Carrier, Driver, Listing, Provider, Reading};
use nota_core::connect::{ConnSettings, ConnState, Epoch, Kind, ReadCursor, Slot};
use nota_core::date::CivilDate;
use nota_core::ports::Clock as PortClock;
use nota_core::time::{Millis, UnixSecs};
use nota_sim::connect::graph::{Fault, Linked, Route, Target, Task, GRAPH_HOST, LOGIN_HOST};
use nota_sim::connect::FakeGraph;

const KEY: &str = "n3f9a1c22e12";

fn epoch() -> Epoch {
    Epoch::new(0x3f9a_1c22).unwrap()
}

fn host(name: &str) -> nota_core::connect::conv::Host {
    nota_core::connect::conv::Host::new(name, 443).unwrap()
}

struct Ticks(Cell<u64>);

impl PortClock for Ticks {
    fn now(&self) -> Millis {
        self.0.set(self.0.get() + 7);
        Millis::new(self.0.get())
    }
}

/// The Microsoft arms of a provider, as the firmware's `Targets` has them.
struct Rows {
    setup: Setup,
    settings: ConnSettings,
}

impl Provider for Rows {
    fn kind(&self, _: Slot) -> Option<Kind> {
        Some(Kind::Microsoft)
    }

    fn hosts(&self, _: Slot) -> Option<Hosts> {
        Setup::hosts(&self.settings)
    }

    fn push(&mut self, _: Slot, puts: Puts) -> Option<Box<dyn Conversation>> {
        graph::push(&self.setup, puts)
    }

    fn read(&mut self, _: Slot, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        graph::read(&self.setup, ask)
    }

    fn list(&mut self, _: Slot) -> Option<Box<dyn Listing>> {
        graph::lists(&self.setup)
    }
}

struct Rig {
    driver: Driver,
    rows: Rows,
    graph: FakeGraph,
    /// The default list and a second one.
    tasks: String,
    work: String,
    clock: Ticks,
}

impl Rig {
    fn new() -> Rig {
        let mut graph = FakeGraph::new(host(GRAPH_HOST), host(LOGIN_HOST));
        let tasks = graph.add_list("Tasks");
        let work = graph.add_list("Work");
        let settings = ConnSettings::new(Kind::Microsoft, epoch());
        let state = ConnState::new(Kind::Microsoft, epoch(), UnixSecs::new(1));
        let now = UnixSecs::new(1_795_000_000);
        let setup = Setup::new(Slot::Task, &settings, &state, "Europe/Berlin", now).unwrap();
        Rig {
            driver: Driver::new(),
            rows: Rows { setup, settings },
            graph,
            tasks,
            work,
            clock: Ticks(Cell::new(0)),
        }
    }

    fn order(&mut self, order: &ConnOrder) -> Vec<ConnReply> {
        let mut got = Vec::new();
        self.driver.order(
            order,
            &mut self.rows,
            &mut self.graph as &mut dyn Carrier,
            &self.clock,
            &|| false,
            &mut |r| got.push(r),
        );
        got
    }

    fn push(&mut self, puts: &[Put]) -> Vec<ConnReply> {
        self.order(&ConnOrder::Push {
            slot: Slot::Task,
            puts: Puts::from_slice(puts).unwrap(),
        })
    }
}

#[derive(Default)]
struct Read1 {
    items: Vec<RemoteItem>,
    cursor: Option<ReadCursor>,
    failed: Vec<Class>,
    done: bool,
}

/// A phase's read of a list: the order, then a `Next` after every `Items`, until the end.
fn read(rig: &mut Rig, list: &str, cursor: Option<ReadCursor>) -> Read1 {
    let mut out = Read1::default();
    let mut order = ConnOrder::Read {
        slot: Slot::Task,
        ask: ReadAsk::new(cursor, Some(list.to_owned())),
    };
    for _ in 0..100 {
        let replies = rig.order(&order);
        order = ConnOrder::Next { slot: Slot::Task };
        for reply in replies {
            match reply {
                ConnReply::Wire(_) => {}
                ConnReply::Items { batch, .. } => {
                    out.items.extend(batch.iter().map(|i| i.unwrap()));
                }
                ConnReply::ReadDone {
                    cursor, refused, ..
                } => {
                    assert!(refused.is_empty());
                    out.cursor = cursor;
                    out.done = true;
                    return out;
                }
                ConnReply::Failed { class, .. } => {
                    out.failed.push(class);
                    return out;
                }
                other => panic!("{other:?}"),
            }
        }
    }
    panic!("a read that does not end");
}

fn titles(items: &[RemoteItem]) -> Vec<String> {
    let mut t: Vec<String> = items
        .iter()
        .filter(|i| !i.deleted)
        .map(|i| i.fields.title.clone())
        .collect();
    t.sort();
    t
}

fn made_with_key(title: &str, key: &str) -> Task {
    let mut task = Task::new(title);
    task.linked.push(Linked {
        id: String::new(),
        web_url: String::new(),
        app: "microNOTA".to_owned(),
        display: "microNOTA".to_owned(),
        external_id: key.to_owned(),
    });
    task
}

fn fields(list: &str, title: &str) -> RemoteFields {
    RemoteFields {
        list: Some(list.to_owned()),
        title: title.to_owned(),
        notes: "Two litres".to_owned(),
        due: Some(When::day(CivilDate::new(2026, 11, 25).unwrap())),
        priority: Some(5),
        tags: vec!["errands".to_owned()],
        ..RemoteFields::default()
    }
}

fn create(list: &str, title: &str) -> Put {
    Put::Create {
        key: KEY.to_owned(),
        fields: fields(list, title),
    }
}

/// The `Pushed` reply of an order: what the sync confirmed and refused, and how the order ended.
fn pushed(replies: &[ConnReply]) -> (&nota_core::connect::phase::Settle, &Class) {
    match replies.last() {
        Some(ConnReply::Pushed { settle, end, .. }) => (settle, end),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_lists_to_choose_from_come_with_the_default_first() {
    let mut rig = Rig::new();
    let got = rig.order(&ConnOrder::List { slot: Slot::Task });
    let Some(ConnReply::Lists { lists, .. }) = got.last() else {
        panic!("{got:?}");
    };
    let names: Vec<&str> = lists.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Tasks", "Work"]);
}

#[test]
fn a_read_brings_a_list_then_only_what_changed_and_what_went_and_meets_the_key() {
    for inline in [true, false] {
        let mut rig = Rig::new();
        rig.graph.set_inline_linked(inline);
        let list = rig.tasks.clone();
        rig.graph
            .add_task(&list, Task::new("Keep").with_due("2026-11-25"));
        let edit = rig.graph.add_task(&list, Task::new("Edit"));
        let drop = rig.graph.add_task(&list, Task::new("Drop"));
        let ours = rig.graph.add_task(&list, made_with_key("Ours", KEY));
        rig.graph
            .add_task(&rig.work.clone(), Task::new("Elsewhere"));

        let first = read(&mut rig, &list, None);
        assert!(first.done && first.failed.is_empty());
        assert_eq!(titles(&first.items), ["Drop", "Edit", "Keep", "Ours"]);
        let item = first.items.iter().find(|i| i.link.id == ours).unwrap();
        assert_eq!(item.key.as_deref(), Some(KEY), "linked inline: {inline}");
        assert_eq!(item.link.href.as_deref(), Some(list.as_str()));
        let keep = first
            .items
            .iter()
            .find(|i| i.fields.title == "Keep")
            .unwrap();
        assert_eq!(
            keep.fields.due.as_ref().unwrap().date.to_string(),
            "2026-11-25"
        );
        let cursor = first.cursor.clone().expect("the end gives the cursor");
        assert!(cursor.token.is_some() && cursor.page.is_none());

        rig.graph
            .edit_task(&list, &edit, |t| t.title = "Edited".to_owned());
        rig.graph.remove_task(&list, &drop);
        rig.graph.forget_requests();
        let second = read(&mut rig, &list, Some(cursor));
        assert_eq!(titles(&second.items), ["Edited"]);
        let gone: Vec<&str> = second
            .items
            .iter()
            .filter(|i| i.deleted)
            .map(|i| i.link.id.as_str())
            .collect();
        assert_eq!(gone, [drop.as_str()]);
        assert_eq!(rig.graph.requests().len(), 1, "the delta only");

        rig.graph.forget_requests();
        let third = read(&mut rig, &list, second.cursor.clone());
        assert!(third.items.is_empty() && third.done);
        assert_eq!(rig.graph.requests().len(), 1);
    }
}

#[test]
fn a_task_the_other_user_moves_is_gone_in_the_old_list_and_new_in_the_new_one() {
    let mut rig = Rig::new();
    let (tasks, work) = (rig.tasks.clone(), rig.work.clone());
    let id = rig.graph.add_task(&tasks, made_with_key("Mover", KEY));
    let first = read(&mut rig, &tasks, None);
    let work_first = read(&mut rig, &work, None);
    assert!(work_first.items.is_empty());

    let moved = rig.graph.move_task(&tasks, &work, &id).unwrap();
    let old = read(&mut rig, &tasks, first.cursor.clone());
    assert_eq!(old.items.len(), 1);
    assert!(old.items[0].deleted && old.items[0].link.id == id);
    let new = read(&mut rig, &work, work_first.cursor.clone());
    assert_eq!(titles(&new.items), ["Mover"]);
    assert_eq!(new.items[0].link.id, moved);
    assert_eq!(new.items[0].link.href.as_deref(), Some(work.as_str()));
    assert_eq!(
        new.items[0].key.as_deref(),
        Some(KEY),
        "the key moves with it"
    );
}

#[test]
fn an_expired_delta_starts_over_without_the_device_noticing() {
    let mut rig = Rig::new();
    let list = rig.tasks.clone();
    rig.graph.add_task(&list, Task::new("A"));
    let first = read(&mut rig, &list, None);
    rig.graph.expire_tasks(&list);
    rig.graph.forget_requests();
    let second = read(&mut rig, &list, first.cursor.clone());
    assert!(second.done && second.failed.is_empty());
    assert_eq!(titles(&second.items), ["A"]);
    assert_eq!(rig.graph.requests().len(), 2);
}

#[test]
fn a_create_is_made_with_its_key_and_one_cut_after_the_server_made_it_does_not_double() {
    let mut rig = Rig::new();
    let list = rig.tasks.clone();
    // the server applies the create and the answer is lost: the phase sends the push again
    rig.graph.script(
        Target::VerbRoute(nota_core::connect::conv::Verb::Post, Route::Tasks),
        [Fault::Lost],
    );
    let puts = [create(&list, "Milk")];
    let first = rig.push(&puts);
    assert!(
        matches!(pushed(&first).1, Class::TryAgain { .. }),
        "{first:?}"
    );
    let second = rig.push(&puts);
    let (settle, end) = pushed(&second);
    assert_eq!(*end, Class::Ok);
    assert_eq!(settle.confirmed.len(), 1);
    assert_eq!(
        rig.graph.task_ids(&list).len(),
        1,
        "the look found the first create"
    );
    let id = rig.graph.task_ids(&list).remove(0);
    let held = rig.graph.task(&list, &id).unwrap();
    assert_eq!(held.external_id(), Some(KEY));
    assert_eq!(
        (held.title.as_str(), held.importance.as_str()),
        ("Milk", "high")
    );
    assert_eq!(held.categories, ["errands"]);
    let link = settle.confirmed[0].remote.clone().unwrap();
    assert_eq!(link.id, id);
    assert_eq!(link.href.as_deref(), Some(list.as_str()));

    // a read now meets the key and says so
    let read = read(&mut rig, &list, None);
    let item = read.items.iter().find(|i| i.link.id == id).unwrap();
    assert_eq!(item.key.as_deref(), Some(KEY));
    assert_eq!(item.fields.title, "Milk");
}

#[test]
fn a_server_that_drops_the_linked_resource_of_a_create_is_told_it_afterwards() {
    let mut rig = Rig::new();
    rig.graph.set_inline_linked(false);
    let list = rig.tasks.clone();
    let got = rig.push(&[create(&list, "Milk")]);
    let (settle, end) = pushed(&got);
    assert_eq!((*end, settle.confirmed.len()), (Class::Ok, 1));
    let id = rig.graph.task_ids(&list).remove(0);
    assert_eq!(rig.graph.task(&list, &id).unwrap().external_id(), Some(KEY));
}

#[test]
fn a_change_and_a_delete_carry_the_linked_version_and_a_stale_one_is_a_conflict() {
    let mut rig = Rig::new();
    let list = rig.tasks.clone();
    let id = rig.graph.add_task(&list, Task::new("Mine"));
    let first = read(&mut rig, &list, None);
    let linked = first.items[0].link.clone();
    let update = |version: &str, title: &str| {
        [Put::Update {
            id: id.clone(),
            version: Some(version.to_owned()),
            occ: None,
            href: Some(list.clone()),
            fields: fields(&list, title),
        }]
    };
    rig.graph
        .edit_task(&list, &id, |t| t.title = "Theirs".to_owned());
    let stale = rig.push(&update(&linked.version, "Ours"));
    let (settle, _) = pushed(&stale);
    assert!(settle.confirmed.is_empty());
    assert_eq!(settle.refused.len(), 1, "{settle:?}");
    assert_eq!(rig.graph.task(&list, &id).unwrap().title, "Theirs");

    let again = read(&mut rig, &list, first.cursor.clone());
    let current = again.items[0].link.version.clone();
    let done = rig.push(&update(&current, "Ours"));
    let (settle, _) = pushed(&done);
    assert_eq!(settle.confirmed.len(), 1);
    assert_eq!(rig.graph.task(&list, &id).unwrap().title, "Ours");

    let version = settle.confirmed[0].remote.clone().unwrap().version;
    let delete = rig.push(&[Put::Delete {
        id: id.clone(),
        version: Some(version),
        occ: None,
        href: Some(list.clone()),
    }]);
    assert_eq!(pushed(&delete).0.confirmed.len(), 1);
    assert!(rig.graph.task_ids(&list).is_empty());
}

#[test]
fn a_move_makes_the_copy_in_the_new_list_and_removes_the_original() {
    let mut rig = Rig::new();
    let (tasks, work) = (rig.tasks.clone(), rig.work.clone());
    let id = rig.graph.add_task(&tasks, made_with_key("Mine", KEY));
    let first = read(&mut rig, &tasks, None);
    let version = first.items[0].link.version.clone();
    let got = rig.push(&[Put::Update {
        id: id.clone(),
        version: Some(version),
        occ: None,
        href: Some(tasks.clone()),
        fields: fields(&work, "Mine"),
    }]);
    let (settle, end) = pushed(&got);
    assert_eq!((*end, settle.confirmed.len()), (Class::Ok, 1));
    assert!(rig.graph.task_ids(&tasks).is_empty());
    let copies = rig.graph.task_ids(&work);
    assert_eq!(copies.len(), 1);
    let link = settle.confirmed[0].remote.clone().unwrap();
    assert_eq!(link.id, copies[0]);
    assert_eq!(link.href.as_deref(), Some(work.as_str()));
    assert_ne!(link.id, id, "a move gives the task a new id");
}

#[test]
fn a_sign_in_that_expired_is_the_connections_problem() {
    let mut rig = Rig::new();
    let list = rig.tasks.clone();
    rig.graph
        .script(Target::Api, [Fault::Status(401), Fault::Status(401)]);
    let got = rig.push(&[create(&list, "Milk")]);
    let (settle, end) = pushed(&got);
    assert!(settle.confirmed.is_empty());
    assert!(matches!(end, Class::Problem(_)), "{end:?}");
    assert!(rig.graph.task_ids(&list).is_empty());
}
