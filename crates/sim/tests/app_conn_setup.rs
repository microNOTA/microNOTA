// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The page's CalDAV set-up and choose step in the whole device: the application starts one look at the server on a thread of
//! its own (the sim's `FakeDav`, one TLS client, home network only), keeps nothing on a failure, shows another host for the
//! user to confirm, and stores a new connection's settings, password and state together once the user has chosen; a connected
//! row that changes its choice looks again with its own password, and its links go when the calendar (or the default list) is
//! another.

mod common;

use common::conn::{device, device_set, settings, state};
use common::outlet::web_on_home;
use nota_core::connect::caldav::Cause;
use nota_core::connect::conv::Host;
use nota_core::connect::{
    ConnEvent, ConnStore, Epoch, First, Kind, Offer, Pick, SetupAsk, SetupStage, SetupView, Slot,
};
use nota_core::settings::Secret;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::connect::{sample_todo, Comp, FakeDav, Fault};
use nota_sim::{ms, World};

const SITE: &str = "dav.example.test";
const ADDRESS: &str = "https://dav.example.test";
const PASSWORD: &str = "apppw-MARK1-4c1e81";

fn host(name: &str) -> Host {
    Host::new(name, 443).unwrap()
}

fn server() -> FakeDav {
    let mut dav = FakeDav::radicale(host(SITE));
    dav.add_calendar("work", "Work", &[Comp::Event]);
    dav.add_calendar("home", "Home", &[Comp::Event]);
    dav.add_calendar("inbox", "Inbox", &[Comp::Todo]);
    dav.add_calendar("shop", "Shopping", &[Comp::Todo]);
    dav
}

/// A device on web mode's home network with nothing connected and the server behind `dav`.
fn home() -> World {
    let mut world = device(vec![], [None, None]);
    web_on_home(&mut world);
    world.dav = Some(server());
    world
}

fn ask(world: &mut World, n: u32, slot: Slot, ask: SetupAsk) -> Option<WebReply> {
    world.request(WebEvent::ConnSetup {
        ticket: Ticket::new(n),
        slot,
        ask: Box::new(ask),
        epoch: Epoch::new(0x00c0_ffee).unwrap(),
    });
    world.run_for(ms(3_000));
    world.reply_to(Ticket::new(n))
}

fn probe(address: &str, user: &str) -> SetupAsk {
    SetupAsk::Probe {
        address: address.to_owned(),
        user: user.to_owned(),
        password: Secret::new(PASSWORD.to_owned()),
    }
}

fn view(world: &World) -> SetupView {
    world.app.conn_setup().expect("a set-up under way")
}

fn offer(world: &World) -> Offer {
    match view(world).stage {
        SetupStage::Offered(offer) => offer,
        other => panic!("{other:?}"),
    }
}

fn nothing_stored(world: &World, slot: Slot) {
    let n = usize::from(slot.number()) - 1;
    assert!(world.conn_settings[n].is_none() && world.conn_secrets[n].is_none());
    assert!(world.app.connection(slot).is_none() && world.app.conn_state(slot).is_none());
}

#[test]
fn a_look_offers_the_calendars_that_can_be_written_and_stores_nothing() {
    let mut world = home();
    world.dav.as_mut().unwrap().set_read_only("home", true);
    assert_eq!(
        ask(&mut world, 1, Slot::Cal, probe(ADDRESS, "me")),
        Some(WebReply::Saved)
    );
    assert_eq!(world.probes.len(), 1, "one look");
    assert_eq!(
        world.probes[0]
            .password
            .as_ref()
            .map(|p| p.expose().as_str()),
        Some(PASSWORD),
        "the password reached the thread that asks"
    );
    assert_eq!(world.tls.now(), 0, "its client is gone when it answers");
    assert_eq!(world.tls.peak(), 1);
    let names = offer(&world).names;
    assert_eq!(
        names,
        ["Work"],
        "events only, and the read-only calendar is not offered"
    );
    nothing_stored(&world, Slot::Cal);
    assert!(
        world
            .dav
            .as_ref()
            .unwrap()
            .requests()
            .iter()
            .all(|r| r.host.name() == SITE),
        "nothing went to another host"
    );
}

#[test]
fn the_choice_stores_the_settings_the_password_and_the_state_and_ends_on_the_first_question() {
    let mut world = home();
    ask(&mut world, 1, Slot::Cal, probe(ADDRESS, "me"));
    let names = offer(&world).names;
    assert_eq!(names.len(), 2);
    let work = names.iter().position(|n| n == "Work").unwrap();
    let pick = Pick {
        chosen: work,
        others: Vec::new(),
        sync: Some(First::New),
    };
    assert_eq!(
        ask(&mut world, 2, Slot::Cal, SetupAsk::Pick(pick)),
        Some(WebReply::Saved)
    );
    let stored = world.conn_settings[0]
        .as_ref()
        .expect("the settings are stored");
    assert_eq!(
        (stored.kind, stored.url.as_str(), stored.user.as_str()),
        (Kind::CalDav, ADDRESS, "me")
    );
    assert_eq!(stored.epoch.get(), 0x00c0_ffee);
    assert_eq!(
        world.conn_secrets[0].as_ref().map(|s| s.expose().as_str()),
        Some(PASSWORD)
    );
    assert!(world.app.connection(Slot::Cal).is_some());
    assert!(world.app.conn_setup().is_none(), "the set-up is over");
    let row = world
        .app
        .conn_state(Slot::Cal)
        .expect("the row has its state");
    assert_eq!(row.cal.as_ref().map(|c| c.name.as_str()), Some("Work"));
    assert_eq!(
        row.first,
        Some(First::New),
        "the first-sync question is answered before any read"
    );
    assert_eq!(
        world.app.conn_first_asked(Slot::Cal),
        Some(Some(First::New))
    );
    assert_eq!(world.app.conn_picked(Slot::Cal), ["Work"]);
    let loaded = world.store_conn(&ConnStore::Load {
        slot: Slot::Cal,
        settings: stored.clone(),
    });
    match loaded {
        ConnEvent::Loaded { state, .. } => {
            let state = state.expect("the state is on the card");
            assert_eq!(state.cal.map(|c| c.name), Some("Work".to_owned()));
            assert_eq!(state.first, Some(First::New));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_failure_is_a_cause_and_nothing_is_stored() {
    type Setting = fn(&mut World);
    let cases: [(&str, Cause, Setting); 4] = [
        ("a refused login", Cause::Login, |w| {
            w.dav.as_mut().unwrap().refuse_login(true);
        }),
        (
            "a certificate that does not verify",
            Cause::Certificate,
            |w| {
                w.dav.as_mut().unwrap().set_down(Fault::Fail(
                    nota_core::transcribe::answer::NetKind::CertVerify,
                ));
            },
        ),
        ("no server at all", Cause::Unreachable, |w| w.dav = None),
        ("no calendar of the kind", Cause::NoCollection, |w| {
            let mut empty = FakeDav::radicale(host(SITE));
            empty.add_calendar("tasks", "Tasks", &[Comp::Todo]);
            w.dav = Some(empty);
        }),
    ];
    for (what, cause, set) in cases {
        let mut world = home();
        set(&mut world);
        assert_eq!(
            ask(&mut world, 1, Slot::Cal, probe(ADDRESS, "me")),
            Some(WebReply::Saved),
            "{what}"
        );
        let seen = view(&world);
        assert_eq!(seen.stage, SetupStage::Failed(cause), "{what}");
        assert_eq!((seen.address.as_str(), seen.user.as_str()), (ADDRESS, "me"));
        nothing_stored(&world, Slot::Cal);
        assert_eq!(
            ask(
                &mut world,
                2,
                Slot::Cal,
                SetupAsk::Pick(Pick {
                    chosen: 0,
                    others: vec![],
                    sync: None
                })
            ),
            Some(WebReply::Failed),
            "no choice from a failed look: {what}"
        );
        nothing_stored(&world, Slot::Cal);
        assert_eq!(world.tls.now(), 0);
    }
}

#[test]
fn a_failed_look_can_be_tried_again_and_cancel_forgets_it() {
    let mut world = home();
    world.dav.as_mut().unwrap().refuse_login(true);
    ask(&mut world, 1, Slot::Cal, probe(ADDRESS, "me"));
    assert_eq!(view(&world).stage, SetupStage::Failed(Cause::Login));
    world.dav.as_mut().unwrap().refuse_login(false);
    assert_eq!(
        ask(&mut world, 2, Slot::Cal, probe(ADDRESS, "me")),
        Some(WebReply::Saved)
    );
    assert!(matches!(view(&world).stage, SetupStage::Offered(_)));
    assert_eq!(
        ask(&mut world, 3, Slot::Cal, SetupAsk::Cancel),
        Some(WebReply::Saved)
    );
    assert!(world.app.conn_setup().is_none());
    nothing_stored(&world, Slot::Cal);
}

#[test]
fn another_host_waits_for_the_user_and_the_connection_keeps_that_host() {
    let mut world = home();
    {
        let dav = world.dav.as_mut().unwrap();
        dav.also_host(host("p12.dav.example.test"));
        dav.redirect("/.well-known/caldav", 301, "https://p12.dav.example.test/");
    }
    ask(&mut world, 1, Slot::Cal, probe(ADDRESS, "me"));
    let SetupStage::Moved { host: moved } = view(&world).stage else {
        panic!("{:?}", view(&world));
    };
    assert_eq!(moved, "https://p12.dav.example.test");
    assert!(
        world
            .dav
            .as_ref()
            .unwrap()
            .requests()
            .iter()
            .all(|r| r.host.name() == SITE),
        "no request and no credential went to the other host before the user agreed"
    );
    nothing_stored(&world, Slot::Cal);
    assert_eq!(
        ask(&mut world, 2, Slot::Cal, SetupAsk::Confirm),
        Some(WebReply::Saved)
    );
    assert_eq!(world.probes.len(), 2);
    assert!(world.probes[1].confirmed.is_some());
    assert_eq!(
        world.probes[1]
            .password
            .as_ref()
            .map(|p| p.expose().as_str()),
        Some(PASSWORD),
        "the same credentials"
    );
    let SetupStage::Offered(found) = view(&world).stage else {
        panic!("{:?}", view(&world));
    };
    let work = found.names.iter().position(|n| n == "Work");
    let pick = Pick {
        chosen: work.unwrap_or(0),
        others: vec![],
        sync: Some(First::Send),
    };
    assert_eq!(
        ask(&mut world, 3, Slot::Cal, SetupAsk::Pick(pick)),
        Some(WebReply::Saved)
    );
    assert_eq!(
        world.conn_settings[0].as_ref().unwrap().url,
        "https://p12.dav.example.test"
    );
}

#[test]
fn tasks_keep_a_default_list_and_the_others() {
    let mut world = home();
    ask(&mut world, 1, Slot::Task, probe(ADDRESS, "me"));
    let names = offer(&world).names;
    assert_eq!(names.len(), 2, "task lists only");
    let shop = names.iter().position(|n| n == "Shopping").unwrap();
    let inbox = names.iter().position(|n| n == "Inbox").unwrap();
    let pick = Pick {
        chosen: inbox,
        others: vec![shop],
        sync: None,
    };
    assert_eq!(
        ask(&mut world, 2, Slot::Task, SetupAsk::Pick(pick)),
        Some(WebReply::Saved)
    );
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(state.lists.len(), 2);
    assert!(state.lists[0].default && !state.lists[1].default);
    assert_eq!(state.lists[0].name, "Inbox");
    assert_eq!(world.app.conn_picked(Slot::Task), ["Inbox", "Shopping"]);
    let too_many = Pick {
        chosen: 0,
        others: vec![0],
        sync: None,
    };
    ask(&mut world, 3, Slot::Task, probe(ADDRESS, "me"));
    assert_eq!(
        ask(&mut world, 4, Slot::Task, SetupAsk::Pick(too_many)),
        Some(WebReply::Failed),
        "a row connected is not set up again"
    );
}

#[test]
fn a_look_needs_the_home_network_and_a_free_device() {
    let mut off = device(vec![], [None, None]);
    off.dav = Some(server());
    assert_eq!(
        ask(&mut off, 1, Slot::Cal, probe(ADDRESS, "me")),
        Some(WebReply::Failed),
        "no home network"
    );
    assert!(off.probes.is_empty());
    let mut world = home();
    for bad in [
        probe("http://dav.example.test", "me"),
        probe("https://me:pw@dav.example.test", "me"),
        probe(ADDRESS, ""),
        SetupAsk::Probe {
            address: ADDRESS.to_owned(),
            user: "me".to_owned(),
            password: Secret::new(String::new()),
        },
    ] {
        assert_eq!(ask(&mut world, 9, Slot::Cal, bad), Some(WebReply::Failed));
    }
    assert!(
        world.probes.is_empty(),
        "the device refuses before it looks"
    );
    assert_eq!(
        ask(&mut world, 2, Slot::Cal, SetupAsk::Confirm),
        Some(WebReply::Failed),
        "nothing to confirm"
    );
    assert_eq!(
        ask(&mut world, 3, Slot::Cal, SetupAsk::Change),
        Some(WebReply::Failed),
        "not connected"
    );
}

#[test]
fn the_set_up_is_forgotten_when_the_home_network_is_left() {
    let mut world = home();
    ask(&mut world, 1, Slot::Cal, probe(ADDRESS, "me"));
    assert!(world.app.conn_setup().is_some());
    common::stop_web(&mut world);
    world.run_for(ms(5_000));
    assert!(
        world.app.conn_setup().is_none(),
        "the typed password is not kept"
    );
}

// --- a connected row changes its choice -------------------------------------------------------------------

/// A Tasks row connected to the server whose default list is `default` (the collection's id), which holds two tasks; web mode's
/// first read imports and links them (the row is served by the `FakeDav` as the board serves it).
fn connected_tasks(default: &str) -> World {
    let mut dav = server();
    dav.add_calendar("extra", "Extra", &[Comp::Todo]);
    dav.put(default, "a.ics", &sample_todo("water", "Water plants"));
    dav.put(default, "b.ics", &sample_todo("news", "Old news"));
    let mut seen = state(Kind::CalDav, None);
    seen.lists[0].id = dav.coll_path(default);
    seen.lists[0].name = "Inbox".to_owned();
    let mut world = device_set(
        vec![],
        [None, Some((Kind::CalDav, Some(seen)))],
        false,
        &|_, row| row.url = ADDRESS.to_owned(),
    );
    world.dav = Some(dav);
    web_on_home(&mut world);
    world.run_for(ms(60_000));
    world.conn_secrets[1] = Some(Secret::new("stored-pw-MARK".to_owned()));
    world
}

fn linked_tasks(world: &World) -> usize {
    world
        .app
        .agenda()
        .unwrap()
        .tasks()
        .filter(|t| t.link.is_some())
        .count()
}

#[test]
fn a_connected_row_looks_again_with_its_own_password_and_keeps_its_links_when_the_default_stays() {
    let mut world = connected_tasks("inbox");
    assert_eq!(linked_tasks(&world), 2);
    assert_eq!(
        ask(&mut world, 1, Slot::Task, SetupAsk::Change),
        Some(WebReply::Saved)
    );
    assert!(
        world.probes[0].password.is_none(),
        "the page does not hold it; the executor reads the row's own"
    );
    assert!(view(&world).change);
    let seen = offer(&world);
    let inbox = seen.names.iter().position(|n| n == "Inbox").unwrap();
    let extra = seen.names.iter().position(|n| n == "Extra").unwrap();
    assert_eq!(seen.chosen, Some(inbox), "the present choice is marked");
    let pick = Pick {
        chosen: inbox,
        others: vec![extra],
        sync: None,
    };
    assert_eq!(
        ask(&mut world, 2, Slot::Task, SetupAsk::Pick(pick)),
        Some(WebReply::Saved)
    );
    assert_eq!(world.app.conn_picked(Slot::Task), ["Inbox", "Extra"]);
    assert_eq!(
        linked_tasks(&world),
        2,
        "the links stay when only the other lists change"
    );
    assert!(world.app.conn_setup().is_none());
    assert_eq!(
        world.conn_settings[1].as_ref().unwrap().epoch,
        settings(Kind::CalDav).epoch,
        "the connection is the same one"
    );
}

#[test]
fn another_default_list_unlinks_the_items_and_starts_the_reads_over_without_deleting_anything() {
    let mut world = connected_tasks("inbox");
    assert_eq!(
        linked_tasks(&world),
        2,
        "control: the first read linked both"
    );
    ask(&mut world, 1, Slot::Task, SetupAsk::Change);
    let seen = offer(&world);
    let shop = seen.names.iter().position(|n| n == "Shopping").unwrap();
    let pick = Pick {
        chosen: shop,
        others: vec![],
        sync: None,
    };
    assert_eq!(
        ask(&mut world, 2, Slot::Task, SetupAsk::Pick(pick)),
        Some(WebReply::Saved)
    );
    world.run_for(ms(3_000));
    assert_eq!(linked_tasks(&world), 0, "every item is unlinked");
    assert_eq!(
        world.app.agenda().unwrap().tasks().count(),
        2,
        "and stays on the device"
    );
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(state.lists[0].name, "Shopping");
    assert!(
        state.is_first_read() && state.cursor.is_none(),
        "the next read is a first read of the new list"
    );
}

#[test]
fn a_connected_row_cannot_be_set_up_as_new_and_a_failed_change_leaves_it_as_it_was() {
    let mut world = connected_tasks("inbox");
    assert_eq!(
        ask(&mut world, 1, Slot::Task, probe(ADDRESS, "me")),
        Some(WebReply::Failed)
    );
    world.dav.as_mut().unwrap().refuse_login(true);
    ask(&mut world, 2, Slot::Task, SetupAsk::Change);
    assert_eq!(view(&world).stage, SetupStage::Failed(Cause::Login));
    assert_eq!(
        ask(&mut world, 3, Slot::Task, SetupAsk::Cancel),
        Some(WebReply::Saved)
    );
    assert_eq!(linked_tasks(&world), 2);
    assert!(world.app.connection(Slot::Task).is_some());
}
