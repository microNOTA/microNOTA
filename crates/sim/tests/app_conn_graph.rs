// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Microsoft sessions end to end in the `World`: the sign-in, the choose step and the first sync through the page's events and
//! the board's driver over `FakeGraph`; when and how a connection works; the access token's renewal and the refresh token's
//! rotation; a revoked refresh; the window's slide and rebase; and Graph's `transactionId` and `externalId`: the answer to the
//! n-th request lost.

mod common;

use common::graph::*;
use common::org::{agenda_of, event_op, task_named, task_op};
use nota_core::connect::oauth::Connect;
use nota_core::connect::{First, Kind, Problem, Slot};
use nota_core::time::UnixSecs;
use nota_core::web::{WebEvent, WebReply};
use nota_sim::connect::graph::{Event, Fault, Route, Target, Task};
use nota_sim::World;

const MONDAY: i64 = common::org::MONDAY;
const DAY: i64 = 86_400;

/// An event of the other side `days` after Monday's morning, an hour long.
fn event_at(subject: &str, days: i64) -> Event {
    Event::new(subject, MONDAY + days * DAY, MONDAY + days * DAY + 3_600)
}

fn routes(world: &World, route: Route) -> usize {
    graph_of(world).of(route).len()
}

fn api(world: &World) -> usize {
    graph_of(world).api_requests().len()
}

// --- sign-in and the choose step ---------------------------------------------------------------------------------------------

#[test]
fn a_signed_in_row_waits_for_its_choice_also_over_a_restart() {
    let mut world = home([]);
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Microsoft,
            both: false,
        },
    );
    assert!(world.app.connection(Slot::Cal).is_some());
    graph_mut(&mut world).forget_requests();
    let reply = ask(
        &mut world,
        |ticket| WebEvent::ConnSyncNow { ticket },
        40_000,
    );
    assert_ne!(
        reply,
        Some(WebReply::Saved),
        "nothing to sync before the choice"
    );
    assert_eq!(api(&world), 0, "no read before a calendar is chosen");

    let mut world = world.reboot(nota_storage::Persistence::Synced);
    world.net.in_range = vec![nota_sim::home()];
    world.start();
    world.run_for(nota_sim::ms(3_000));
    common::outlet::web_on_home(&mut world);
    world.run_for(nota_sim::ms(60_000));
    assert_eq!(
        api(&world),
        0,
        "a restart does not make the row read without a choice"
    );
}

#[test]
fn the_choice_stores_the_calendar_and_the_default_list_and_the_first_sync_answer() {
    let (world, cal, list) = signed([], |_, _, _| {}, First::New);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(
        state.cal.as_ref().map(|c| c.id.as_str()),
        Some(cal.as_str())
    );
    assert_eq!(state.first, Some(First::New));
    let tasks = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(tasks.lists.len(), 1);
    assert_eq!(tasks.lists[0].id, list);
    assert!(tasks.lists[0].default);
    assert_eq!(world.app.conn_picked(Slot::Cal), ["Calendar"]);
    assert_eq!(world.app.conn_picked(Slot::Task), ["Tasks"]);
}

#[test]
fn a_pick_that_is_not_in_the_offer_or_repeats_a_list_is_refused() {
    use nota_core::connect::{Pick, SetupAsk};
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    graph_mut(&mut world).add_list("Shopping");
    let epoch = common::conn::epoch();
    let reply = ask(
        &mut world,
        |ticket| WebEvent::ConnSetup {
            ticket,
            slot: Slot::Task,
            ask: Box::new(SetupAsk::Change),
            epoch,
        },
        30_000,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    for pick in [
        Pick {
            chosen: 9,
            others: vec![],
            sync: None,
        },
        Pick {
            chosen: 0,
            others: vec![0],
            sync: None,
        },
    ] {
        let reply = ask(
            &mut world,
            |ticket| WebEvent::ConnSetup {
                ticket,
                slot: Slot::Task,
                ask: Box::new(SetupAsk::Pick(pick)),
                epoch,
            },
            3_000,
        );
        assert_eq!(reply, Some(WebReply::Failed));
    }
}

// --- when ----------------------------------------------------------------------------------------------------------

#[test]
fn a_normal_turn_sends_what_waits_and_then_reads() {
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |graph, cal, _| {
            graph.add_event(cal, event_at("Dentist", 2));
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Dentist", "Lunch"]);
    graph_mut(&mut world).forget_requests();
    common::dav::edit_event(&mut world, "Lunch", "2025-10-08", |row| {
        row.place = "Cafe".to_owned();
    });
    sync_now(&mut world);
    let seen: Vec<Route> = graph_of(&world)
        .api_requests()
        .iter()
        .map(|s| s.route)
        .collect();
    let write = seen
        .iter()
        .position(|r| *r == Route::Event)
        .expect("an update");
    let read = seen
        .iter()
        .position(|r| *r == Route::CalendarView)
        .expect("a read");
    assert!(write < read, "{seen:?}");
}

#[test]
fn the_read_time_is_recorded_and_a_failed_read_does_not_count() {
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    page(&mut world);
    let first = world.app.conn_state(Slot::Cal).unwrap().last_read();
    assert!(
        first.is_some_and(|at| at > UnixSecs::new(MONDAY)),
        "{first:?}"
    );
    graph_mut(&mut world).set_down(Fault::Status(503));
    world.run_for(nota_sim::ms(100_000));
    sync_now(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.last_read(), first, "a read that failed is no read");
    assert!(state.problem.is_none());
    graph_mut(&mut world).set_up();
    world.run_for(nota_sim::ms(100_000));
    sync_now(&mut world);
    let again = world.app.conn_state(Slot::Cal).unwrap().last_read();
    assert!(again > first, "{again:?} after {first:?}");
}

#[test]
fn a_page_session_reads_on_sync_now_and_by_no_timer() {
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    page(&mut world);
    let reads = routes(&world, Route::CalendarView);
    assert_eq!(reads, 1, "one read when web mode starts");
    world.run_for(nota_sim::ms(60_000));
    assert_eq!(routes(&world, Route::CalendarView), reads, "no timer reads");
    sync_now(&mut world);
    assert!(
        routes(&world, Route::CalendarView) > reads,
        "Sync now reads"
    );
    assert_eq!(world.tls.now(), 0);
}

#[test]
fn a_change_made_in_web_mode_goes_out_after_the_delay() {
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    page(&mut world);
    let sent = routes(&world, Route::Events);
    world
        .commit(event_op(7, "Standup", "2025-10-09", "09:00", 30))
        .expect("an event");
    world.run_for(nota_sim::ms(5_000));
    assert_eq!(routes(&world, Route::Events), sent, "not at once");
    world.run_for(nota_core::params::P_CONN_WEB_DELAY.saturating_add(nota_sim::ms(30_000)));
    assert_eq!(routes(&world, Route::Events), sent + 1);
}

#[test]
fn the_rows_take_turns_over_one_client() {
    let (mut world, _, _) = signed(
        [
            task_op(1, "Buy milk", None),
            event_op(1, "Lunch", "2025-10-08", "12:00", 60),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    assert_eq!(world.tls.beside_conn(), 0);
    assert!(task_named(&world, "Buy milk").unwrap().link.is_some());
    assert!(agenda_of(&world).events().all(|e| e.link.is_some()));
}

#[test]
fn several_edits_of_one_item_go_out_as_its_latest_state() {
    let (mut world, _, list) = signed([task_op(1, "Buy milk", None)], |_, _, _| {}, First::Send);
    page(&mut world);
    graph_mut(&mut world).forget_requests();
    for title in ["Buy oat milk", "Buy oat milk, two", "Buy oat milk, three"] {
        let current = task_title(&world);
        common::dav::edit_task(&mut world, &current, |row| {
            row.body.title = title.to_owned();
        });
    }
    sync_now(&mut world);
    assert_eq!(graph_of(&world).of(Route::Task).len(), 1, "one update");
    let id = graph_of(&world).task_ids(&list).remove(0);
    assert_eq!(
        graph_of(&world).task(&list, &id).unwrap().title,
        "Buy oat milk, three"
    );
}

fn task_title(world: &World) -> String {
    task_titles(world).remove(0)
}

// --- failures ------------------------------------------------------------------------------------------------------

fn milk_world() -> (World, String, String) {
    signed(
        [
            task_op(1, "Buy milk", None),
            event_op(1, "Lunch", "2025-10-08", "12:00", 60),
        ],
        |_, _, _| {},
        First::Send,
    )
}

#[test]
fn a_failure_that_may_clear_is_tried_again_in_the_session_up_to_the_tries() {
    use nota_core::params::P_CONN_TRIES;
    use nota_core::transcribe::answer::NetKind;
    for (fault, fails) in [
        (Fault::Fail(NetKind::Timeout), 1),
        (Fault::Status(503), 1),
        (
            Fault::Throttled {
                status: 429,
                retry_after: 2,
            },
            2,
        ),
    ] {
        let (mut world, cal, list) = milk_world();
        graph_mut(&mut world).script(Target::Api, vec![fault.clone(); fails]);
        page(&mut world);
        assert_eq!(server_tasks(&world, &list), ["Buy milk"], "{fault:?}");
        assert_eq!(server_events(&world, &cal), ["Lunch"], "{fault:?}");

        // always: the tries are used up and the connection waits, with its changes
        let (mut world, cal, list) = milk_world();
        graph_mut(&mut world).forget_requests();
        graph_mut(&mut world).set_down(fault.clone());
        page(&mut world);
        let tries = graph_of(&world).api_requests().len();
        assert!(
            tries as u32 <= 2 * P_CONN_TRIES,
            "{fault:?}: {tries} requests"
        );
        for slot in Slot::ALL {
            let state = world.app.conn_state(slot).unwrap();
            assert!(state.problem.is_none(), "{fault:?}: nothing that stops it");
            assert!(
                state.last_read().is_none(),
                "{fault:?}: no read {slot:?} {:?}",
                state.last
            );
        }
        assert!(task_named(&world, "Buy milk").unwrap().link.is_none());
        graph_mut(&mut world).set_up();
        world.run_for(nota_sim::ms(100_000));
        sync_long(&mut world);
        assert_eq!(server_tasks(&world, &list), ["Buy milk"], "{fault:?}");
        assert_eq!(server_events(&world, &cal), ["Lunch"], "{fault:?}");
    }
}

#[test]
fn a_calendar_that_is_gone_stops_it_and_only_it() {
    let (mut world, cal, list) = milk_world();
    graph_mut(&mut world).remove_calendar(&cal);
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Gone));
    assert_eq!(
        server_tasks(&world, &list),
        ["Buy milk"],
        "the other row carried on"
    );
    let seen = api(&world);
    world.run_for(nota_sim::ms(100_000));
    let reply = ask(
        &mut world,
        |ticket| WebEvent::ConnSyncNow { ticket },
        100_000,
    );
    assert_eq!(reply, Some(WebReply::Saved), "the Tasks row is still ready");
    let to_cal = graph_of(&world).api_requests()[seen..]
        .iter()
        .filter(|s| s.decoded_path().contains(&cal))
        .count();
    assert_eq!(to_cal, 0, "no request while it has a problem");
}

#[test]
fn a_calendar_that_may_not_be_written_is_a_permission_problem() {
    let (mut world, cal, _) = milk_world();
    graph_mut(&mut world).set_can_edit(&cal, false);
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Permission));
    assert!(server_events(&world, &cal).is_empty());
}

#[test]
fn an_item_the_other_side_refuses_is_marked_and_the_others_carry_on() {
    let long = "x".repeat(300);
    let (mut world, _, list) = signed(
        [
            task_op(1, &long, None),
            task_op(2, "Buy milk", None),
            task_op(3, "Call Anna", None),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    assert_eq!(server_tasks(&world, &list), ["Buy milk", "Call Anna"]);
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(state.not_synced(), 1);
    assert!(state.problem.is_none());
    assert!(
        task_named(&world, &long).unwrap().link.is_none(),
        "unchanged on the device"
    );
}

// --- the access token and the refresh token -----------------------------------------------------------------------

#[test]
fn a_renewed_refresh_token_is_stored_once_per_session_for_both_rows() {
    let (mut world, _, _) = milk_world();
    let before = world.secret_writes;
    let first = world.conn_secrets[0].as_ref().map(|s| s.expose().clone());
    page(&mut world);
    assert_eq!(
        world.secret_writes,
        before + 1,
        "one write for a session of two rows"
    );
    assert_ne!(
        world.conn_secrets[0].as_ref().map(|s| s.expose().clone()),
        first
    );
    assert!(world.conn_secrets[1].is_none(), "the owner's secret only");
    let renewals = routes(&world, Route::Token);
    world.run_for(nota_sim::ms(100_000));
    sync_long(&mut world);
    assert_eq!(world.secret_writes, before + 2);
    assert!(routes(&world, Route::Token) > renewals);
    for slot in Slot::ALL {
        assert!(world.app.conn_state(slot).unwrap().problem.is_none());
    }
}

#[test]
fn a_401_in_a_session_renews_the_access_and_repeats_the_request() {
    let (mut world, cal, list) = milk_world();
    // the access token serves three requests, then Graph refuses it
    graph_mut(&mut world).set_access_requests(Some(3));
    graph_mut(&mut world).forget_requests();
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Lunch"]);
    assert_eq!(server_tasks(&world, &list), ["Buy milk"]);
    assert_eq!(
        graph_of(&world).of(Route::Token).len(),
        2,
        "the session's own renewal and one after the 401"
    );
    assert_eq!(
        graph_of(&world).of(Route::Tasks).len(),
        3,
        "the look for the key was refused once and asked again, then the create"
    );
    for slot in Slot::ALL {
        let state = world.app.conn_state(slot).unwrap();
        assert!(state.problem.is_none(), "{slot:?}: {:?}", state.problem);
        assert!(state.last_read().is_some());
    }
}

#[test]
fn a_second_401_after_a_renewal_is_the_problem_sign_in_revoked() {
    let (mut world, _, _) = milk_world();
    graph_mut(&mut world).script(
        Target::Route(Route::CalendarView),
        vec![Fault::Status(401); 6],
    );
    graph_mut(&mut world).forget_requests();
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Revoked));
    let views = routes(&world, Route::CalendarView);
    assert!(views <= 2, "{views} reads: one renewal, one repeat");
}

// --- a revoked refresh  ---------------------------------------------------------------------------------

#[test]
fn a_revoked_refresh_is_the_problem_sign_in_expired_and_the_other_row_and_the_session_go_on() {
    use common::dav::{dav, server, summaries, task_state};
    use nota_core::connect::{Chosen, ConnState};
    let server = server();
    let tasks = task_state(&server, None, false);
    let device = common::dav::device(
        vec![
            task_op(1, "Buy milk", None),
            event_op(1, "Lunch", "2025-10-08", "12:00", 60),
        ],
        server,
        None,
        Some(tasks),
    );
    let mut world = attach(device);
    let cal = graph_mut(&mut world).add_calendar("Calendar", true);
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Microsoft,
            both: false,
        },
    );
    let epoch = world.app.connection(Slot::Cal).unwrap().epoch;
    let mut state = ConnState::new(Kind::Microsoft, epoch, UnixSecs::new(MONDAY));
    state.first = Some(First::Send);
    state.cal = Some(Chosen {
        id: cal,
        name: "Calendar".to_owned(),
    });
    let mut world = persist(world, [(Slot::Cal, state)]);
    graph_mut(&mut world).revoke_grants();
    graph_mut(&mut world).forget_requests();
    let writes = world.secret_writes;
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Revoked));
    assert_eq!(
        api(&world),
        0,
        "no request to Graph after a refused renewal"
    );
    assert_eq!(routes(&world, Route::Token), 1);
    assert_eq!(world.secret_writes, writes, "nothing was rotated");
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy milk"],
        "the CalDAV row carried on"
    );
    assert!(world.app.conn_state(Slot::Task).unwrap().problem.is_none());

    // it makes no more requests, in the next session either, and what waits keeps waiting
    let seen = dav(&world).requests().len();
    sync_long(&mut world);
    assert_eq!(routes(&world, Route::Token), 1);
    assert!(
        dav(&world).requests().len() > seen,
        "the other row reads again"
    );
    assert!(agenda_of(&world).events().all(|e| e.link.is_none()));
}

// --- the window -------------------------------------------------------------------------

#[test]
fn the_window_slides_with_the_days_and_the_delta_starts_again_after_a_week() {
    let (world, _, _) = signed(
        [],
        |graph, cal, _| {
            graph.add_event(cal, event_at("Near", 10));
            graph.add_event(cal, event_at("Edge", 95));
            graph.add_event(cal, event_at("Far", 150));
        },
        First::Send,
    );
    let mut world = world;
    page(&mut world);
    assert_eq!(
        event_titles(&world),
        ["Near"],
        "Edge is beyond the window, Far beyond the slack"
    );
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.margin.len(), 1, "Edge waits in the margin");
    let first = state.window.expect("the window of the read");
    let views = graph_of(&world).of(Route::CalendarView);
    assert!(
        views[0].query_get("startDateTime").is_some(),
        "the first request names the window"
    );

    // six days later the window reaches Edge: the delta goes on and the event is fetched by its id
    let mut world = later(&world, 6 * DAY);
    graph_mut(&mut world).forget_requests();
    page(&mut world);
    assert_eq!(event_titles(&world), ["Edge", "Near"]);
    let views = graph_of(&world).of(Route::CalendarView);
    assert!(
        views[0].query_get("startDateTime").is_none(),
        "a link, not a new window"
    );
    assert_eq!(
        graph_of(&world).of(Route::Event).len(),
        1,
        "Edge was fetched by its id"
    );
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert!(state.margin.is_empty());
    let moved = state.window.unwrap();
    assert_eq!(moved.from.days() - first.from.days(), 6, "the window slid");
    assert_eq!(moved.to.days() - first.to.days(), 6);

    // two days on, the delta has run a week past the day it started from: it starts again from the window
    let mut world = later(&world, 8 * DAY);
    graph_mut(&mut world).forget_requests();
    page(&mut world);
    let views = graph_of(&world).of(Route::CalendarView);
    assert!(views[0].query_get("startDateTime").is_some(), "rebased");
    assert_eq!(event_titles(&world), ["Edge", "Near"], "nothing doubles");
    assert_eq!(agenda_of(&world).events().count(), 2);
}

#[test]
fn an_event_that_ended_before_the_window_goes_from_the_device_and_stays_on_the_other_side() {
    let (world, cal, _) = signed(
        [],
        |graph, cal, _| {
            graph.add_event(cal, event_at("Past", 1));
            graph.add_event(cal, event_at("Future", 30));
        },
        First::Send,
    );
    let mut world = world;
    page(&mut world);
    assert_eq!(event_titles(&world), ["Future", "Past"]);
    let mut world = later(&world, 10 * DAY);
    page(&mut world);
    assert_eq!(
        event_titles(&world),
        ["Future"],
        "the window, not the history, fills the device"
    );
    assert_eq!(server_events(&world, &cal), ["Future", "Past"]);
}

// --- Graph's `transactionId` and `externalId` --------------------------------------------------------------------

/// The old refresh token keeps working after a renewal, as Microsoft's does: a lost answer to a renewal then costs a repeat and
/// not the sign-in (a provider that retired it would make the loss *sign-in expired*, and the user signs in again).
fn lenient(world: &mut World) {
    graph_mut(world).set_rotation(nota_sim::connect::graph::Rotation::Lenient);
}

/// The requests an uncut session makes.
fn requests_of(make: &dyn Fn() -> World, run: fn(&mut World)) -> usize {
    let mut world = make();
    graph_mut(&mut world).forget_requests();
    run(&mut world);
    graph_of(&world).requests().len()
}

/// The answer to the `n`-th request is lost after the server acted (`Fault::Lost`); with `dead`, every later request of the
/// session fails too (the power went), and two more sessions run after the server is back.
fn lost_at(make: &dyn Fn() -> World, run: fn(&mut World), n: usize, dead: bool) -> World {
    use nota_core::transcribe::answer::NetKind;
    let mut world = make();
    graph_mut(&mut world).forget_requests();
    let faults: Vec<Fault> = (0..=n)
        .map(|i| if i == n { Fault::Lost } else { Fault::Ok })
        .collect();
    graph_mut(&mut world).script(Target::Any, faults);
    if dead {
        graph_mut(&mut world).set_down(Fault::Fail(NetKind::Timeout));
    }
    run(&mut world);
    assert!(
        graph_of(&world)
            .requests()
            .iter()
            .any(|r| r.failed == Some(NetKind::Lost)),
        "the answer to request {n} was lost: the fault was injected"
    );
    graph_mut(&mut world).set_up();
    sync_long(&mut world);
    sync_long(&mut world);
    world
}

fn sweep(make: impl Fn() -> World, run: fn(&mut World), check: impl Fn(&World, &str)) {
    let total = requests_of(&make, run);
    assert!(total >= 5, "{total} requests in a session");
    for n in 0..total {
        for dead in [false, true] {
            let world = lost_at(&make, run, n, dead);
            check(&world, &format!("lost at {n} of {total}, dead {dead}"));
            assert_eq!(world.tls.beside_conn(), 0);
        }
    }
}

#[test]
fn a_first_sync_whose_answer_is_lost_at_any_request_doubles_nothing_and_loses_nothing() {
    use std::cell::RefCell;
    let ids: RefCell<(String, String)> = RefCell::new((String::new(), String::new()));
    let make = || {
        let (mut world, cal, list) = signed(
            [
                task_op(1, "Buy milk", None),
                event_op(1, "Lunch", "2025-10-08", "12:00", 60),
            ],
            |graph, cal, list| {
                graph.add_event(cal, event_at("Dentist", 2));
                graph.add_task(list, Task::new("Pay rent"));
            },
            First::Send,
        );
        lenient(&mut world);
        *ids.borrow_mut() = (cal, list);
        world
    };
    sweep(make, page, |world, at| {
        let (cal, list) = ids.borrow().clone();
        assert_eq!(
            server_events(world, &cal),
            ["Dentist", "Lunch"],
            "{at}: the server"
        );
        assert_eq!(
            server_tasks(world, &list),
            ["Buy milk", "Pay rent"],
            "{at}: the server"
        );
        assert_eq!(
            event_titles(world),
            ["Dentist", "Lunch"],
            "{at}: the device"
        );
        assert_eq!(
            task_titles(world),
            ["Buy milk", "Pay rent"],
            "{at}: the device"
        );
        assert!(
            agenda_of(world).tasks().all(|t| t.link.is_some()),
            "{at}: all linked"
        );
        assert!(
            agenda_of(world).events().all(|e| e.link.is_some()),
            "{at}: all linked"
        );
        for slot in Slot::ALL {
            let state = world.app.conn_state(slot).unwrap();
            assert_eq!(state.not_synced(), 0, "{at}");
            assert!(state.problem.is_none(), "{at}");
        }
    });
}

#[test]
fn a_normal_turn_with_an_update_a_delete_and_a_create_survives_a_lost_answer_at_any_request() {
    use std::cell::RefCell;
    let ids: RefCell<(String, String)> = RefCell::new((String::new(), String::new()));
    let make = || {
        let (mut world, cal, list) = signed(
            [
                task_op(1, "Buy milk", None),
                task_op(2, "Call Anna", None),
                event_op(1, "Lunch", "2025-10-08", "12:00", 60),
            ],
            |_, _, _| {},
            First::Send,
        );
        page(&mut world);
        common::dav::edit_task(&mut world, "Buy milk", |row| {
            row.body.title = "Buy oat milk".to_owned();
        });
        common::dav::page_delete_task(&mut world, "Call Anna");
        common::dav::page_delete_event(&mut world, "Lunch", "2025-10-08");
        world.commit(task_op(3, "Pay rent", None)).expect("a task");
        world.run_for(nota_sim::ms(2_000));
        lenient(&mut world);
        *ids.borrow_mut() = (cal, list);
        world
    };
    sweep(make, sync_long, |world, at| {
        let (cal, list) = ids.borrow().clone();
        assert_eq!(
            server_tasks(world, &list),
            ["Buy oat milk", "Pay rent"],
            "{at}"
        );
        assert!(server_events(world, &cal).is_empty(), "{at}");
        assert_eq!(task_titles(world), ["Buy oat milk", "Pay rent"], "{at}");
        assert!(agenda_of(world).tasks().all(|t| t.link.is_some()), "{at}");
    });
}

#[test]
fn a_create_carries_its_key_and_a_second_one_finds_the_first() {
    let (mut world, cal, list) = signed(
        [
            task_op(1, "Buy milk", None),
            event_op(1, "Lunch", "2025-10-08", "12:00", 60),
        ],
        |_, _, _| {},
        First::Send,
    );
    graph_mut(&mut world).script(
        Target::VerbRoute(nota_core::connect::conv::Verb::Post, Route::Events),
        [Fault::Lost],
    );
    graph_mut(&mut world).script(
        Target::VerbRoute(nota_core::connect::conv::Verb::Post, Route::Tasks),
        [Fault::Lost],
    );
    page(&mut world);
    sync_long(&mut world);
    let graph = graph_of(&world);
    let sent = graph.of(Route::Events);
    assert!(sent.len() >= 2, "the event's create was sent again");
    let keys: Vec<String> = sent
        .iter()
        .filter_map(|s| s.json())
        .filter_map(|j| j["transactionId"].as_str().map(str::to_owned))
        .collect();
    assert!(
        keys.windows(2).all(|w| w[0] == w[1]),
        "the same transactionId each time: {keys:?}"
    );
    assert_eq!(server_events(&world, &cal), ["Lunch"], "one event");
    assert_eq!(server_tasks(&world, &list), ["Buy milk"], "one task");
}

#[test]
fn a_401_inside_a_turn_renews_with_the_refresh_token_the_turns_own_renewal_got() {
    // the provider retires a refresh token when it is used, and the application writes the new one only when the row's turn
    // ends: the second renewal of the turn must use the first one's
    let (mut world, cal, list) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |_, _, _| {},
        First::Send,
    );
    graph_mut(&mut world).set_access_requests(Some(1));
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Lunch"]);
    assert!(server_tasks(&world, &list).is_empty());
    for slot in Slot::ALL {
        let state = world.app.conn_state(slot).unwrap();
        assert!(state.problem.is_none(), "{slot:?}: {:?}", state.problem);
    }
    assert!(graph_of(&world).of(Route::Token).len() >= 3);
}
