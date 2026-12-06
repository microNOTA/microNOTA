// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The `tx` thread's driver over CalDAV and `FakeDav`: the orders of a connector phase (`Read`, `Next`, `Push`, `List`,
//! `Revoke`) run the same conversations the board runs, and the replies are what the phase's machine consumes.

use std::cell::Cell;
use std::sync::Arc;

use nota_core::connect::caldav::{self, KnownLink, Layout, Setup, Table};
use nota_core::connect::conv::{Class, Hosts, RemoteFields, RemoteItem};
use nota_core::connect::phase::{ConnOrder, ConnReply, Put, Puts, ReadAsk, Spot};
use nota_core::connect::run::{Carrier, Driver, Listing, Provider, Reading};
use nota_core::connect::{ConnSettings, Epoch, Kind, ReadCursor, Slot, Window};
use nota_core::date::CivilDate;
use nota_core::ports::Clock;
use nota_core::time::{Millis, UnixSecs};
use nota_sim::connect::{sample_event, sample_todo, Comp, FakeDav};

const SITE: &str = "dav.example.test";

fn host() -> nota_core::connect::conv::Host {
    nota_core::connect::conv::Host::new(SITE, 443).unwrap()
}

fn settings() -> ConnSettings {
    let mut settings = ConnSettings::new(Kind::CalDav, Epoch::new(0x3f9a_1c22).unwrap());
    settings.url = format!("https://{SITE}");
    settings.user = "greg".to_owned();
    settings
}

fn server() -> FakeDav {
    let mut dav = FakeDav::radicale(host());
    dav.add_calendar("cal", "Calendar", &[Comp::Event]);
    dav.add_calendar("tasks", "Tasks", &[Comp::Todo]);
    dav
}

struct Ticks(Cell<u64>);

impl Clock for Ticks {
    fn now(&self) -> Millis {
        self.0.set(self.0.get() + 7);
        Millis::new(self.0.get())
    }
}

/// The CalDAV arms of a provider, as the firmware's `Targets` has them.
struct Rows {
    setup: Setup,
    settings: ConnSettings,
}

impl Provider for Rows {
    fn kind(&self, _: Slot) -> Option<Kind> {
        Some(Kind::CalDav)
    }

    fn hosts(&self, _: Slot) -> Option<Hosts> {
        Setup::hosts(&self.settings)
    }

    fn push(
        &mut self,
        _: Slot,
        puts: Puts,
    ) -> Option<Box<dyn nota_core::connect::conv::Conversation>> {
        Some(caldav::push(&self.setup, puts))
    }

    fn read(&mut self, _: Slot, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        caldav::read(&self.setup, ask)
    }

    fn list(&mut self, _: Slot) -> Option<Box<dyn Listing>> {
        caldav::lists(&self.setup)
    }
}

struct Rig {
    driver: Driver,
    rows: Rows,
    dav: FakeDav,
    clock: Ticks,
}

impl Rig {
    fn new(dav: FakeDav, slot: Slot) -> Rig {
        let settings = settings();
        let layout = Layout {
            events: Some(dav.coll_path("cal")),
            home: Layout::home_of(&dav.coll_path("cal")),
        };
        let setup = Setup::new(
            slot,
            &settings,
            layout,
            "Europe/Berlin",
            UnixSecs::new(1_800_000_000),
        )
        .unwrap();
        Rig {
            driver: Driver::new(),
            rows: Rows { setup, settings },
            dav,
            clock: Ticks(Cell::new(0)),
        }
    }

    fn order(&mut self, order: &ConnOrder) -> Vec<ConnReply> {
        let mut got = Vec::new();
        self.driver.order(
            order,
            &mut self.rows,
            &mut self.dav as &mut dyn Carrier,
            &self.clock,
            &|| false,
            &mut |r| got.push(r),
        );
        got
    }
}

#[derive(Default)]
struct Read {
    items: Vec<RemoteItem>,
    listed: usize,
    wires: usize,
    cursor: Option<ReadCursor>,
    full: bool,
    failed: Vec<Class>,
    done: bool,
}

/// A phase's read: the order, then a `Next` after every `Items` and `Listed`, until the end.
fn read(rig: &mut Rig, ask: &ReadAsk) -> Read {
    let mut out = Read::default();
    let mut order = ConnOrder::Read {
        slot: Slot::Cal,
        ask: ask.clone(),
    };
    for _ in 0..200 {
        let replies = rig.order(&order);
        order = ConnOrder::Next { slot: Slot::Cal };
        for reply in replies {
            match reply {
                ConnReply::Wire(_) => out.wires += 1,
                ConnReply::Items { batch, .. } => {
                    out.items.extend(batch.iter().map(|i| i.unwrap()));
                }
                ConnReply::Listed { lines, .. } => out.listed += lines.len(),
                ConnReply::ReadDone {
                    cursor,
                    full,
                    refused,
                    ..
                } => {
                    assert!(refused.is_empty());
                    out.cursor = cursor;
                    out.full = full;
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

fn window() -> Window {
    Window::around(CivilDate::new(2026, 11, 19).unwrap()).unwrap()
}

fn spot(dav: &FakeDav, held: &[RemoteItem], entered: Option<Window>) -> Spot {
    let mut table = Table::new();
    for item in held.iter().filter(|i| !i.deleted) {
        table.add(
            item.link.href.as_deref().unwrap(),
            &KnownLink {
                id: item.link.id.clone(),
                version: item.link.version.clone(),
                occ: item.link.occ.clone(),
            },
        );
    }
    Spot {
        collection: dav.coll_path("cal"),
        window: Some(window()),
        entered,
        links: Arc::new(table.sorted()),
    }
}

#[test]
fn a_read_through_the_driver_lists_fetches_and_reports_what_the_machine_stores() {
    let mut dav = server();
    dav.put("cal", "a.ics", &sample_event("ua", "A", "20261125T080000Z"));
    dav.put("cal", "b.ics", &sample_event("ub", "B", "20261126T080000Z"));
    let mut rig = Rig::new(dav, Slot::Cal);

    let ask = ReadAsk {
        spot: Some(spot(&rig.dav, &[], None)),
        ..ReadAsk::default()
    };
    let first = read(&mut rig, &ask);
    assert!(first.done && first.failed.is_empty());
    assert_eq!(first.items.len(), 2);
    assert!(first.full, "a first read lists everything");
    assert_eq!(
        first.listed, 2,
        "the lines of the listing are reported before the batch"
    );
    assert_eq!(
        first.wires, 1,
        "the report and the multiget, reported with the first reply"
    );
    let token = first.cursor.clone().expect("the end gives the cursor");
    assert_eq!(token.token.as_deref(), rig.dav.token("cal").as_deref());

    // the device holds the links now: a change brings that object only, and the order carries the links
    rig.dav.put(
        "cal",
        "a.ics",
        &sample_event("ua", "A changed", "20261125T090000Z"),
    );
    rig.dav.forget_requests();
    let ask = ReadAsk {
        cursor: Some(token.clone()),
        spot: Some(spot(&rig.dav, &first.items, None)),
        ..ReadAsk::default()
    };
    let second = read(&mut rig, &ask);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].link.id, "ua");
    assert!(!second.full);
    assert_eq!(rig.dav.requests().len(), 2, "one report, one multiget");

    // nothing changed: one request, no item, the cursor stands
    rig.dav.forget_requests();
    let token = second.cursor.clone().unwrap();
    let ask = ReadAsk {
        cursor: Some(token),
        spot: Some(spot(&rig.dav, &first.items, None)),
        ..ReadAsk::default()
    };
    let third = read(&mut rig, &ask);
    assert!(third.items.is_empty() && third.done);
    assert_eq!(rig.dav.requests().len(), 1);
}

#[test]
fn a_read_with_no_collection_in_the_order_fails_to_try_again() {
    let mut rig = Rig::new(server(), Slot::Cal);
    let got = rig.order(&ConnOrder::Read {
        slot: Slot::Cal,
        ask: ReadAsk::default(),
    });
    assert!(
        matches!(got.as_slice(), [ConnReply::Failed { class, .. }] if *class == Class::TRY_AGAIN),
        "{got:?}"
    );
    assert!(rig.dav.requests().is_empty());
}

#[test]
fn a_push_through_the_driver_settles_what_the_server_confirmed() {
    let mut rig = Rig::new(server(), Slot::Task);
    let list = rig.dav.coll_path("tasks");
    let puts = Puts::from_slice(&[Put::Create {
        key: "n3f9a1c22t12".to_owned(),
        fields: RemoteFields {
            list: Some(list),
            title: "Milk".to_owned(),
            priority: Some(0),
            ..RemoteFields::default()
        },
    }])
    .unwrap();
    let got = rig.order(&ConnOrder::Push {
        slot: Slot::Task,
        puts,
    });
    let ConnReply::Pushed {
        settle,
        end,
        status,
        ..
    } = got.last().unwrap()
    else {
        panic!("{got:?}");
    };
    assert_eq!(*end, Class::Ok);
    assert!(status.is_some());
    assert_eq!(settle.confirmed.len(), 1, "{got:?}");
    assert!(settle.refused.is_empty());
    let link = settle.confirmed[0].remote.clone().unwrap();
    let stored = rig
        .dav
        .object("tasks", "n3f9a1c22t12.ics")
        .expect("the object is on the server");
    assert_eq!(link.version, stored.etag);
    // the numbers of the requests came first, with the item count of the push
    assert!(matches!(&got[0], ConnReply::Wire(w) if w.items == 1 && w.kind == Kind::CalDav));
}

#[test]
fn a_task_row_keeps_its_work_in_its_own_collection() {
    let mut rig = Rig::new(server(), Slot::Task);
    rig.dav.put("tasks", "t.ics", &sample_todo("ut", "Todo"));
    let ask = ReadAsk {
        spot: Some(Spot {
            collection: rig.dav.coll_path("tasks"),
            window: None,
            entered: None,
            links: Arc::new(Table::new()),
        }),
        ..ReadAsk::default()
    };
    let mut order = ConnOrder::Read {
        slot: Slot::Task,
        ask,
    };
    let mut items = 0;
    for _ in 0..20 {
        let got = rig.order(&order);
        order = ConnOrder::Next { slot: Slot::Task };
        for reply in got {
            match reply {
                ConnReply::Items { batch, .. } => items += batch.len(),
                ConnReply::ReadDone { .. } => {
                    assert_eq!(items, 1);
                    return;
                }
                ConnReply::Failed { .. } => panic!("{reply:?}"),
                _ => {}
            }
        }
    }
    panic!("no end");
}

#[test]
fn lists_are_the_collections_of_the_kind_the_row_wants() {
    let mut rig = Rig::new(server(), Slot::Task);
    let got = rig.order(&ConnOrder::List { slot: Slot::Task });
    let ConnReply::Lists { lists, .. } = got.last().unwrap() else {
        panic!("{got:?}");
    };
    let names: Vec<&str> = lists.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(
        names,
        ["Tasks"],
        "a calendar of events is not offered to the Tasks row"
    );
    let mut rig = Rig::new(server(), Slot::Cal);
    let got = rig.order(&ConnOrder::List { slot: Slot::Cal });
    assert!(
        matches!(got.last(), Some(ConnReply::Lists { lists, .. }) if lists.iter().any(|l| l.name == "Calendar")),
        "{got:?}"
    );
}

#[test]
fn a_revoke_has_nothing_to_take_back_and_is_done() {
    let mut rig = Rig::new(server(), Slot::Cal);
    let got = rig.order(&ConnOrder::Revoke { slot: Slot::Cal });
    assert!(
        matches!(got.as_slice(), [ConnReply::Revoked(Slot::Cal)]),
        "{got:?}"
    );
    assert!(rig.dav.requests().is_empty());
    let got = rig.order(&ConnOrder::Refresh { slot: Slot::Cal });
    assert!(
        matches!(got.as_slice(), [ConnReply::Refreshed(Slot::Cal)]),
        "{got:?}"
    );
}

#[test]
fn a_server_that_is_down_is_a_failure_to_try_again_and_the_repeat_works() {
    let mut dav = server();
    dav.put("cal", "a.ics", &sample_event("ua", "A", "20261125T080000Z"));
    dav.set_down(nota_sim::connect::Fault::Fail(
        nota_core::transcribe::answer::NetKind::Timeout,
    ));
    let mut rig = Rig::new(dav, Slot::Cal);
    let ask = ReadAsk {
        spot: Some(spot(&rig.dav, &[], None)),
        ..ReadAsk::default()
    };
    let down = read(&mut rig, &ask);
    assert_eq!(down.failed, [Class::TRY_AGAIN]);
    assert!(!rig.driver.is_reading());
    rig.dav.set_up();
    let again = read(&mut rig, &ask);
    assert!(again.done && again.items.len() == 1);
}
