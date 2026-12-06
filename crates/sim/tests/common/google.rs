// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers of the Google scenarios, the twin of `graph.rs`: a device in web mode on the home network with a `FakeGoogle`
//! attached, the sign-in through the page's events (Connect, the browser's return), the choose step (the account's calendars or
//! lists asked for in a session, the pick) and the readers of what both sides hold. The device's clock starts at `MONDAY`
//! (2025-10-06 09:00 UTC); the server's is set to it.

use std::sync::atomic::{AtomicU32, Ordering};

use nota_core::connect::conv::Host;
use nota_core::connect::oauth::{Connect, FORWARDING_PAGE};
use nota_core::connect::{
    Back, Chosen, ConnState, ConnStore, First, Kind, ListChoice, Pick, Seeds, SetupAsk, SetupStage,
    Slot,
};
use nota_core::settings::{Secret, SettingsChange};
use nota_core::time::UnixSecs;
use nota_core::web::{ConnAsk, Ticket, WebEvent, WebReply};
use nota_sim::connect::google::{Role, API_HOST, TASKS_HOST, TOKEN_HOST};
use nota_sim::connect::FakeGoogle;
use nota_sim::{ms, World};
use nota_storage::Persistence;

use super::conn::{device, device_zoned, epoch};
use super::org::{agenda_of, MONDAY};
use super::outlet::web_on_home;

pub const CLIENT: &str = "g-client.apps.googleusercontent.com";
/// The primary calendar's id: an address, as Google's are.
pub const CAL: &str = "alice@example.test";
pub const EMAIL: &str = "alice@example.test";

static TICKETS: AtomicU32 = AtomicU32::new(5_000);

/// A ticket no other ask of the scenario used.
pub fn ticket() -> Ticket {
    Ticket::new(TICKETS.fetch_add(1, Ordering::Relaxed))
}

pub fn google() -> FakeGoogle {
    let mut google = FakeGoogle::new(
        Host::new(TOKEN_HOST, 443).expect("a host"),
        Host::new(API_HOST, 443).expect("a host"),
        Host::new(TASKS_HOST, 443).expect("a host"),
    );
    google.set_client(CLIENT, None);
    google.set_account(EMAIL);
    google.set_now(MONDAY);
    google
}

/// A started device with no row, web mode on the home network, a Google account whose client id the device knows.
pub fn home(ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>) -> World {
    attach(device(ops, [None, None]))
}

/// Web mode on the home network for a started device, a Google account attached, its client id entered on the page.
pub fn attach(mut world: World) -> World {
    web_on_home(&mut world);
    world.google = Some(google());
    let change = SettingsChange::ClientApp {
        kind: Kind::Google,
        id: CLIENT.to_owned(),
        tenant: String::new(),
        secret: None,
    };
    let ticket = ticket();
    world.request(WebEvent::Settings { ticket, change });
    world.run_for(ms(300));
    assert_eq!(world.reply_to(ticket), Some(WebReply::Saved));
    world
}

/// One ask of the page, answered after a short time (or a session: `after`).
pub fn ask(
    world: &mut World,
    event: impl FnOnce(Ticket) -> WebEvent,
    after: u64,
) -> Option<WebReply> {
    let ticket = ticket();
    world.request(event(ticket));
    world.run_for(ms(after));
    world.reply_to(ticket)
}

fn query(url: &str, name: &str) -> String {
    let query = url.split_once('?').expect("a query").1;
    let value = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
        .expect("a parameter");
    nota_core::text::pct::decode(value, 4096).expect("decodes")
}

/// Connect, the provider's sign-in (the fake gives the code the browser would bring), the browser's return; the session that
/// redeems the code runs.
pub fn sign_in(world: &mut World, connect: Connect) {
    sign_in_seeded(world, connect, u64::from(TICKETS.load(Ordering::Relaxed)));
}

/// The same with the seeds (and so the epochs of the rows) a test knows.
pub fn sign_in_seeded(world: &mut World, connect: Connect, seed: u64) {
    let seeds = Seeds::new(std::array::from_fn(|i| seed * 1000 + i as u64));
    let reply = ask(
        world,
        |ticket| WebEvent::ConnConnect {
            ticket,
            connect,
            host: Some("nota.local".to_owned()),
            own: "192.168.1.9".to_owned(),
            seeds,
        },
        300,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    let url = world
        .app
        .conn_authorize_url()
        .expect("an address")
        .to_owned();
    let code = world.google.as_mut().expect("a google").authorize(
        FORWARDING_PAGE,
        &query(&url, "scope"),
        &query(&url, "code_challenge"),
    );
    let state = query(&url, "state");
    let reply = ask(
        world,
        |ticket| WebEvent::ConnFinish {
            ticket,
            state: Secret::new(state),
            back: Back::Code(Secret::new(code)),
        },
        300,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    world.run_for(ms(10_000));
}

/// The row's choose step: the account's lists are asked for (a session), then the entry named `name` is picked (the default
/// list for Tasks) with the first-sync answer `first`.
pub fn choose(world: &mut World, slot: Slot, name: &str, first: First) {
    let reply = ask(
        world,
        |ticket| WebEvent::ConnSetup {
            ticket,
            slot,
            ask: Box::new(SetupAsk::Change),
            epoch: epoch(),
        },
        30_000,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    let view = world.app.conn_setup().expect("the offer");
    let SetupStage::Offered(offer) = view.stage else {
        panic!("not offered: {view:?}");
    };
    let at = offer
        .names
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("{name} is not offered: {:?}", offer.names));
    let pick = Pick {
        chosen: at,
        others: Vec::new(),
        sync: Some(first),
    };
    let reply = ask(
        world,
        |ticket| WebEvent::ConnSetup {
            ticket,
            slot,
            ask: Box::new(SetupAsk::Pick(pick)),
            epoch: epoch(),
        },
        3_000,
    );
    assert_eq!(reply, Some(WebReply::Saved));
}

/// *Sync now* and time for a session that waits between tries to end.
pub fn sync_long(world: &mut World) {
    let reply = ask(world, |ticket| WebEvent::ConnSyncNow { ticket }, 150_000);
    assert_eq!(reply, Some(WebReply::Saved));
}

/// The subjects of the calendar's live events on the server, sorted.
pub fn server_events(world: &World, cal: &str) -> Vec<String> {
    let google = google_of(world);
    let mut out: Vec<String> = google
        .event_ids(cal)
        .iter()
        .filter(|id| !google.is_cancelled(cal, id))
        .filter_map(|id| google.event(cal, id).map(|e| e.summary.clone()))
        .collect();
    out.sort();
    out
}

/// The titles of the list's live tasks on the server, sorted.
pub fn server_tasks(world: &World, list: &str) -> Vec<String> {
    let google = google_of(world);
    let mut out: Vec<String> = google
        .task_ids(list)
        .iter()
        .filter(|id| !google.is_deleted_task(list, id))
        .filter_map(|id| google.task(list, id).map(|t| t.title.clone()))
        .collect();
    out.sort();
    out
}

/// *Sync now*: a session reads both connections.
pub fn sync_now(world: &mut World) {
    let reply = ask(world, |ticket| WebEvent::ConnSyncNow { ticket }, 40_000);
    assert_eq!(reply, Some(WebReply::Saved));
}

/// The account with a `Calendar` and a `Tasks` list on the server (`fill` adds to them), signed in for both rows through the
/// page's events and chosen through the page's pick: the lists are asked for in a session, which also reads the row that was
/// chosen first.
pub fn signed_by_pick(
    ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>,
    fill: impl FnOnce(&mut FakeGoogle, &str, &str),
    first: First,
) -> (World, String, String) {
    let mut world = home(ops);
    let (cal, list) = {
        let google = world.google.as_mut().expect("a google");
        let cal = CAL.to_owned();
        google.add_calendar(&cal, "Calendar", Role::Owner);
        let list = google.add_list("Tasks");
        fill(google, &cal, &list);
        (cal, list)
    };
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Google,
            both: true,
        },
    );
    choose(&mut world, Slot::Cal, "Calendar", first);
    choose(&mut world, Slot::Task, "Tasks", first);
    (world, cal, list)
}

/// The same account with the choice written to the card instead of picked (a device that was chosen earlier, started again, web
/// mode not yet on): nothing has been read, the first-sync answer is `first`.
pub fn signed(
    ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>,
    fill: impl FnOnce(&mut FakeGoogle, &str, &str),
    first: First,
) -> (World, String, String) {
    signed_in("UTC", ops, fill, first)
}

/// The same for a device in the zone `zone`.
pub fn signed_in(
    zone: &str,
    ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>,
    fill: impl FnOnce(&mut FakeGoogle, &str, &str),
    first: First,
) -> (World, String, String) {
    signed_seeded(
        zone,
        ops,
        fill,
        first,
        u64::from(TICKETS.load(Ordering::Relaxed)),
    )
}

/// The same with the sign-in's seeds: the epochs of both rows are the same for the same `seed`.
pub fn signed_seeded(
    zone: &str,
    ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>,
    fill: impl FnOnce(&mut FakeGoogle, &str, &str),
    first: First,
    seed: u64,
) -> (World, String, String) {
    signed_with_secret(zone, ops, fill, first, seed, None)
}

/// The same with the client secret the user entered for Google's app (the other side asks for it at every token call).
pub fn signed_with_secret(
    zone: &str,
    ops: impl IntoIterator<Item = nota_core::agenda::journal::Op>,
    fill: impl FnOnce(&mut FakeGoogle, &str, &str),
    first: First,
    seed: u64,
    client_secret: Option<&str>,
) -> (World, String, String) {
    let mut world = attach(device_zoned(ops, [None, None], false, zone, &|_, _| {}));
    if let Some(secret) = client_secret {
        world.google_secret =
            Some(nota_core::connect::Secret::from_text(secret).expect("a secret"));
        google_mut(&mut world).set_client(CLIENT, Some(secret));
    }
    let (cal, list) = {
        let google = world.google.as_mut().expect("a google");
        let cal = CAL.to_owned();
        google.add_calendar(&cal, "Calendar", Role::Owner);
        let list = google.add_list("Tasks");
        fill(google, &cal, &list);
        (cal, list)
    };
    sign_in_seeded(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Google,
            both: true,
        },
        seed,
    );
    let epoch_of = |world: &World, slot| world.app.connection(slot).expect("a row").epoch;
    let (cal_epoch, task_epoch) = (epoch_of(&world, Slot::Cal), epoch_of(&world, Slot::Task));
    let mut state = ConnState::new(Kind::Google, cal_epoch, UnixSecs::new(MONDAY));
    state.first = Some(first);
    state.cal = Some(Chosen {
        id: cal.clone(),
        name: "Calendar".to_owned(),
    });
    let mut tasks = ConnState::new(Kind::Google, task_epoch, UnixSecs::new(MONDAY));
    tasks.first = Some(first);
    tasks.lists.push(default_list(&list));
    let world = persist(world, [(Slot::Cal, state), (Slot::Task, tasks)]);
    (world, cal, list)
}

/// The Tasks row's default list.
pub fn default_list(id: &str) -> ListChoice {
    ListChoice {
        id: id.to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    }
}

/// The states written to the card and the device started again (web mode not on).
pub fn persist(mut world: World, states: impl IntoIterator<Item = (Slot, ConnState)>) -> World {
    for (slot, state) in states {
        world.store_conn(&ConnStore::Save {
            slot,
            state: Box::new(state),
        });
    }
    let mut world = world.reboot(Persistence::Synced);
    world.net.in_range = vec![nota_sim::home()];
    world.store_latency = ms(100);
    world.start();
    world.run_for(ms(3_000));
    world
}

/// Web mode on the home network, as the page opens it: every connection reads once when it starts, and the session ends.
pub fn page(world: &mut World) {
    web_on_home(world);
    world.run_for(ms(150_000));
}

/// The device `secs` after Monday's morning, started again (the card, the settings and the account carried over) in web mode on
/// the server's clock follows (web mode is not on: `page`).
pub fn later(world: &World, secs: i64) -> World {
    let mut next = world.reboot(Persistence::Synced);
    next.utc_at_boot = Some(UnixSecs::new(MONDAY + secs));
    next.net.in_range = vec![nota_sim::home()];
    next.store_latency = ms(100);
    next.start();
    next.run_for(ms(3_000));
    if let Some(google) = next.google.as_mut() {
        google.set_now(MONDAY + secs);
    }
    next
}

pub fn google_of(world: &World) -> &FakeGoogle {
    world.google.as_ref().expect("a google")
}

pub fn google_mut(world: &mut World) -> &mut FakeGoogle {
    world.google.as_mut().expect("a google")
}

/// The titles of the agenda's events, sorted.
pub fn event_titles(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let mut titles: Vec<String> = agenda
        .events()
        .map(|e| agenda.text(e.title).to_owned())
        .collect();
    titles.sort();
    titles
}

/// The titles of the agenda's tasks, sorted.
pub fn task_titles(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let mut titles: Vec<String> = agenda
        .tasks()
        .map(|t| agenda.text(t.body.title).to_owned())
        .collect();
    titles.sort();
    titles
}

/// A whole `ConnAsk` of the group for a row.
pub fn conn(world: &mut World, slot: Slot, ask_: ConnAsk) -> Option<WebReply> {
    ask(
        world,
        |ticket| WebEvent::Conn {
            ticket,
            slot,
            ask: ask_,
        },
        3_000,
    )
}
