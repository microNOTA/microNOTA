// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Graph's calendar conversations against `FakeGraph`: the `tx` thread's driver runs the same `connect::graph` arms the board
//! runs (read through the windowed delta, push with the key, the calendars to choose from), and the margin and the rebase run
//! on the conversation itself, over days that pass. The shapes the fake serves are its reading of Microsoft's reference pages.

use std::cell::Cell;

use nota_core::connect::conv::{
    exchange, Class, Conversation, Hosts, RemoteFields, RemoteItem, Step, When,
};
use nota_core::connect::graph::calendar::{Read, ReadSpec};
use nota_core::connect::graph::{self, Api, Setup, Wall};
use nota_core::connect::phase::{ConnOrder, ConnReply, Put, Puts, ReadAsk};
use nota_core::connect::run::{Carrier, Driver, Listing, Provider, Reading};
use nota_core::connect::{
    Chosen, ConnSettings, ConnState, Epoch, Kind, ReadCursor, Slot, Window, CURSOR_MAX,
};
use nota_core::date::{CivilDate, Clock};
use nota_core::ports::Clock as PortClock;
use nota_core::time::{Millis, UnixSecs};
use nota_core::tzdb;
use nota_sim::connect::graph::{Event, GRAPH_HOST, LOGIN_HOST};
use nota_sim::connect::FakeGraph;

const KEY: &str = "n3f9a1c22e12";

fn epoch() -> Epoch {
    Epoch::new(0x3f9a_1c22).unwrap()
}

fn host(name: &str) -> nota_core::connect::conv::Host {
    nota_core::connect::conv::Host::new(name, 443).unwrap()
}

fn secs(text: &str) -> i64 {
    Wall::parse(text).unwrap().secs
}

/// 2026-11-19 noon in Berlin.
fn now() -> UnixSecs {
    UnixSecs::new(secs("2026-11-19T11:00:00Z"))
}

fn day(offset: i64) -> String {
    let d = CivilDate::new(2026, 11, 19)
        .unwrap()
        .add_days(offset)
        .unwrap();
    d.to_string()
}

/// An event on `offset` days from the 19th, from 09:00 to 10:00 in Berlin (08:00 UTC in winter).
fn event(subject: &str, offset: i64) -> Event {
    let start = secs(&format!("{}T08:00:00Z", day(offset)));
    Event::new(subject, start, start + 3600).with_zone("W. Europe Standard Time")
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

    fn push(
        &mut self,
        _: Slot,
        puts: Puts,
    ) -> Option<Box<dyn nota_core::connect::conv::Conversation>> {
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
    cal: String,
    clock: Ticks,
}

impl Rig {
    fn new() -> Rig {
        let mut graph = FakeGraph::new(host(GRAPH_HOST), host(LOGIN_HOST));
        let cal = graph.add_calendar("Calendar", true);
        let settings = ConnSettings::new(Kind::Microsoft, epoch());
        let mut state = ConnState::new(Kind::Microsoft, epoch(), UnixSecs::new(1));
        state.cal = Some(Chosen {
            id: cal.clone(),
            name: "Calendar".to_owned(),
        });
        let setup = Setup::new(Slot::Cal, &settings, &state, "Europe/Berlin", now()).unwrap();
        Rig {
            driver: Driver::new(),
            rows: Rows { setup, settings },
            graph,
            cal,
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
}

#[derive(Default)]
struct Read1 {
    items: Vec<RemoteItem>,
    cursor: Option<ReadCursor>,
    failed: Vec<Class>,
    done: bool,
}

/// A phase's read: the order, then a `Next` after every `Items`, until the end.
fn read(rig: &mut Rig, cursor: Option<ReadCursor>) -> Read1 {
    let mut out = Read1::default();
    let mut order = ConnOrder::Read {
        slot: Slot::Cal,
        ask: ReadAsk::new(cursor, None),
    };
    for _ in 0..100 {
        let replies = rig.order(&order);
        order = ConnOrder::Next { slot: Slot::Cal };
        for reply in replies {
            match reply {
                ConnReply::Wire(_) => {}
                ConnReply::Items { batch, .. } => {
                    out.items.extend(batch.iter().map(|i| i.unwrap()))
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

fn window_at(now: UnixSecs) -> Window {
    let rule = tzdb::lookup("Europe/Berlin").unwrap();
    Window::around(nota_core::date::local_date(now, &rule).unwrap()).unwrap()
}

#[test]
fn a_read_lists_the_window_then_brings_only_what_changed_and_what_went() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    let keep = rig.graph.add_event(&cal, event("Keep", 3));
    let edit = rig.graph.add_event(&cal, event("Edit", 4));
    let drop = rig.graph.add_event(&cal, event("Drop", 5));
    rig.graph.add_event(&cal, event("Far", 200));

    let first = read(&mut rig, None);
    assert!(first.done && first.failed.is_empty());
    assert_eq!(titles(&first.items), ["Drop", "Edit", "Keep"]);
    let keep_item = first.items.iter().find(|i| i.link.id == keep).unwrap();
    let start = keep_item.fields.start.as_ref().unwrap();
    assert_eq!(start.date.to_string(), day(3));
    assert_eq!(start.time, Clock::new(9, 0));
    assert_eq!(start.zone.as_deref(), Some("Europe/Berlin"));
    let cursor = first.cursor.clone().expect("the end gives the cursor");
    assert!(cursor.token.is_some() && cursor.page.is_none());
    assert_eq!(cursor.since, Some(window_at(now()).to.days()));

    // one event changed, one deleted by the other user: the delta says so, the deleted one is asked for and is gone
    rig.graph
        .edit_event(&cal, &edit, |e| e.subject = "Edited".to_owned());
    rig.graph.remove_event(&cal, &drop);
    rig.graph.forget_requests();
    let second = read(&mut rig, Some(cursor));
    assert_eq!(titles(&second.items), ["Edited"]);
    let gone: Vec<&str> = second
        .items
        .iter()
        .filter(|i| i.deleted)
        .map(|i| i.link.id.as_str())
        .collect();
    assert_eq!(gone, [drop.as_str()]);
    // the delta, then the look at the removed one
    assert_eq!(rig.graph.requests().len(), 2);

    // nothing changed: one request, no item
    rig.graph.forget_requests();
    let third = read(&mut rig, second.cursor.clone());
    assert!(third.items.is_empty() && third.done);
    assert_eq!(rig.graph.requests().len(), 1);
}

#[test]
fn a_delta_link_longer_than_the_state_keeps_is_no_cursor_and_the_next_read_starts_again() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    rig.graph.add_event(&cal, event("Only", 3));
    rig.graph.set_link_pad(1_800);
    let fits = read(&mut rig, None);
    let cursor = fits.cursor.clone().expect("a link of 1 900 B is kept");
    assert!(cursor.token.as_ref().unwrap().len() <= CURSOR_MAX);

    rig.graph.set_link_pad(CURSOR_MAX + 100);
    let long = read(&mut rig, None);
    assert!(long.done);
    assert_eq!(titles(&long.items), ["Only"]);
    assert!(
        long.cursor.is_none(),
        "a link over CURSOR_MAX cannot be stored"
    );
    // with no cursor the read lists the window again and nothing doubles: the items match by link
    let again = read(&mut rig, None);
    assert_eq!(titles(&again.items), ["Only"]);
}

#[test]
fn an_expired_delta_starts_over_without_the_device_noticing() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    rig.graph.add_event(&cal, event("A", 3));
    let first = read(&mut rig, None);
    rig.graph.expire_events(&cal);
    rig.graph.forget_requests();
    let second = read(&mut rig, first.cursor.clone());
    assert!(second.done && second.failed.is_empty());
    assert_eq!(titles(&second.items), ["A"]);
    let sent = rig.graph.requests();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].query_get("startDateTime").is_none());
    assert!(sent[1].query_get("startDateTime").is_some());
}

#[test]
fn a_push_creates_with_the_key_and_a_create_cut_after_the_server_made_it_does_not_double() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    let fields = RemoteFields {
        title: "Brunch".to_owned(),
        notes: "Noon".to_owned(),
        place: "Harry's Bar".to_owned(),
        start: Some(When {
            date: CivilDate::new(2026, 11, 25).unwrap(),
            time: Clock::new(12, 0),
            zone: None,
        }),
        end: Some(When {
            date: CivilDate::new(2026, 11, 25).unwrap(),
            time: Clock::new(13, 0),
            zone: None,
        }),
        ..RemoteFields::default()
    };
    let puts = Puts::from_slice(&[Put::Create {
        key: KEY.to_owned(),
        fields,
    }])
    .unwrap();
    // the server applies the first create and the answer is lost: the phase asks again
    rig.graph.script(
        nota_sim::connect::graph::Target::Route(nota_sim::connect::graph::Route::Events),
        [nota_sim::connect::graph::Fault::Lost],
    );
    let order = ConnOrder::Push {
        slot: Slot::Cal,
        puts,
    };
    let first = rig.order(&order);
    assert!(
        matches!(first.last(), Some(ConnReply::Pushed { end, .. }) if matches!(end, Class::TryAgain { .. })),
        "{first:?}"
    );
    let second = rig.order(&order);
    let Some(ConnReply::Pushed { settle, end, .. }) = second.last() else {
        panic!("{second:?}");
    };
    assert_eq!(*end, Class::Ok);
    assert_eq!(settle.confirmed.len(), 1);
    assert_eq!(
        rig.graph.event_ids(&cal).len(),
        1,
        "the key kept the retry from making a second event"
    );
    let id = rig.graph.event_ids(&cal).remove(0);
    let held = rig.graph.event(&cal, &id).unwrap();
    assert_eq!(held.txn.as_deref(), Some(KEY));
    let link = settle.confirmed[0].remote.clone().unwrap();
    assert_eq!(link.id, id);
    assert_eq!(Some(link.version), rig.graph.change_key(&cal, &id));

    // a read now meets the key and says so: the device links the item it made instead of importing it
    let read = read(&mut rig, None);
    let item = read.items.iter().find(|i| i.link.id == id).unwrap();
    assert_eq!(item.key.as_deref(), Some(KEY));
    assert_eq!(item.fields.title, "Brunch");
    assert_eq!(item.fields.start.as_ref().unwrap().time, Clock::new(12, 0));
}

#[test]
fn a_change_and_a_delete_carry_the_linked_version_and_a_stale_one_is_a_conflict() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    let id = rig.graph.add_event(&cal, event("Mine", 3));
    let first = read(&mut rig, None);
    let linked = first.items[0].link.clone();
    let fields = |title: &str| RemoteFields {
        title: title.to_owned(),
        start: first.items[0].fields.start.clone(),
        end: first.items[0].fields.end.clone(),
        ..RemoteFields::default()
    };
    let update = |version: &str, title: &str| {
        Puts::from_slice(&[Put::Update {
            id: id.clone(),
            version: Some(version.to_owned()),
            occ: None,
            href: None,
            fields: fields(title),
        }])
        .unwrap()
    };
    // the other user changes it first: our version is stale
    rig.graph
        .edit_event(&cal, &id, |e| e.subject = "Theirs".to_owned());
    let stale = rig.order(&ConnOrder::Push {
        slot: Slot::Cal,
        puts: update(&linked.version, "Ours"),
    });
    let Some(ConnReply::Pushed { settle, .. }) = stale.last() else {
        panic!("{stale:?}");
    };
    assert!(settle.confirmed.is_empty());
    assert_eq!(settle.refused.len(), 1, "{settle:?}");
    assert_eq!(rig.graph.event(&cal, &id).unwrap().subject, "Theirs");

    // with the version the read brought, the change goes through
    let again = read(&mut rig, first.cursor.clone());
    let current = again.items[0].link.version.clone();
    let done = rig.order(&ConnOrder::Push {
        slot: Slot::Cal,
        puts: update(&current, "Ours"),
    });
    let Some(ConnReply::Pushed { settle, .. }) = done.last() else {
        panic!("{done:?}");
    };
    assert_eq!(settle.confirmed.len(), 1);
    assert_eq!(rig.graph.event(&cal, &id).unwrap().subject, "Ours");
    // our fields only: the attendees the other user added stay
    let version = settle.confirmed[0].remote.clone().unwrap().version;
    let delete = rig.order(&ConnOrder::Push {
        slot: Slot::Cal,
        puts: Puts::from_slice(&[Put::Delete {
            id: id.clone(),
            version: Some(version),
            occ: None,
            href: None,
        }])
        .unwrap(),
    });
    let Some(ConnReply::Pushed { settle, .. }) = delete.last() else {
        panic!("{delete:?}");
    };
    assert_eq!(settle.confirmed.len(), 1);
    assert!(rig.graph.event_ids(&cal).is_empty());
}

#[test]
fn the_calendars_to_choose_from_are_the_ones_the_user_may_write_to() {
    let mut rig = Rig::new();
    rig.graph.add_calendar("Holidays", false);
    rig.graph.add_calendar("Work", true);
    let got = rig.order(&ConnOrder::List { slot: Slot::Cal });
    let Some(ConnReply::Lists { lists, .. }) = got.last() else {
        panic!("{got:?}");
    };
    let names: Vec<&str> = lists.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Calendar", "Work"]);
}

// ---- the window slides over days

fn run(read: &mut Read, graph: &mut FakeGraph) -> Vec<RemoteItem> {
    let hosts = Setup::hosts(&ConnSettings::new(Kind::Microsoft, epoch())).unwrap();
    let mut items = Vec::new();
    loop {
        match read.step() {
            Step::Send(request) => exchange(read, &hosts, graph, &request),
            Step::Items(batch) => items.extend(batch.iter().map(|i| i.unwrap())),
            Step::Done => return items,
            other => panic!("{other:?}"),
        }
    }
}

fn spec(rig: &Rig, cursor: Option<ReadCursor>, margin: Vec<String>, at: UnixSecs) -> ReadSpec {
    ReadSpec {
        api: Api::new().unwrap(),
        calendar: rig.cal.clone(),
        cursor,
        epoch: epoch(),
        zone: tzdb::lookup("Europe/Berlin").unwrap(),
        window: window_at(at),
        margin,
    }
}

#[test]
fn an_event_beyond_the_window_waits_in_the_margin_and_is_fetched_when_the_window_reaches_it() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    // the window ends on the 90th day after the 19th; the slack covers the seven days after it
    rig.graph.add_event(&cal, event("Inside", 40));
    let soon = rig.graph.add_event(&cal, event("Soon", 93));
    rig.graph.add_event(&cal, event("Later", 120));

    let mut first = Read::new(spec(&rig, None, vec![], now())).unwrap();
    let items = run(&mut first, &mut rig.graph);
    assert_eq!(
        titles(&items),
        ["Inside"],
        "Soon is in the margin and Later out of reach"
    );
    assert_eq!(first.margin(), [format!("{} {soon}", day(93))]);
    let cursor = first.cursor().unwrap();

    // two days later the window's last day is the 92nd: not yet
    let two = UnixSecs::new(now().get() + 2 * 86_400);
    let mut second = Read::new(spec(&rig, Some(cursor.clone()), first.margin(), two)).unwrap();
    rig.graph.forget_requests();
    assert!(run(&mut second, &mut rig.graph).is_empty());
    assert_eq!(rig.graph.requests().len(), 1);
    assert_eq!(second.margin().len(), 1);

    // three days later it is: the event is fetched by its id, no delta page names it
    let three = UnixSecs::new(now().get() + 3 * 86_400);
    let mut third = Read::new(spec(&rig, second.cursor(), second.margin(), three)).unwrap();
    rig.graph.forget_requests();
    let items = run(&mut third, &mut rig.graph);
    assert_eq!(titles(&items), ["Soon"]);
    assert!(third.margin().is_empty());
    let paths: Vec<String> = rig
        .graph
        .requests()
        .iter()
        .map(|s| s.decoded_path())
        .collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths[1].ends_with(&format!("/events/{soon}")), "{paths:?}");
}

#[test]
fn the_delta_starts_again_after_the_rebase_span_and_nothing_doubles() {
    let mut rig = Rig::new();
    let cal = rig.cal.clone();
    rig.graph.add_event(&cal, event("Near", 10));
    rig.graph.add_event(&cal, event("Edge", 96));

    let mut first = Read::new(spec(&rig, None, vec![], now())).unwrap();
    let items = run(&mut first, &mut rig.graph);
    assert_eq!(titles(&items), ["Near"]);
    let cursor = first.cursor().unwrap();

    // six days on the delta goes on from its link; the seventh it starts over and lists what the window now holds
    let six = UnixSecs::new(now().get() + 6 * 86_400);
    let mut a = Read::new(spec(&rig, Some(cursor.clone()), first.margin(), six)).unwrap();
    rig.graph.forget_requests();
    run(&mut a, &mut rig.graph);
    assert!(rig.graph.requests()[0].query_get("startDateTime").is_none());

    let seven = UnixSecs::new(now().get() + 7 * 86_400);
    let mut b = Read::new(spec(&rig, Some(cursor), first.margin(), seven)).unwrap();
    rig.graph.forget_requests();
    let items = run(&mut b, &mut rig.graph);
    assert!(rig.graph.requests()[0].query_get("startDateTime").is_some());
    // the same events come again (they match by link on the device) and the one the window now holds is among them
    assert_eq!(titles(&items), ["Edge", "Near"]);
    assert_eq!(b.cursor().unwrap().since, Some(window_at(seven).to.days()));
}
