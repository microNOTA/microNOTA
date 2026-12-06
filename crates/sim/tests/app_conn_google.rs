// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Google sessions end to end in the `World`: the sign-in, the choose step and the first sync through the page's events and the
//! board's driver over `FakeGoogle`; when and how a connection works; the access token's renewal; a revoked sign-in; the
//! window's slide with Calendar's slice; and Calendar's own ids and Tasks' pending creates, the answer to the n-th request
//! lost.

mod common;

use common::google::*;
use common::org::{agenda_of, event_op, task_named, task_op};
use nota_core::connect::oauth::Connect;
use nota_core::connect::{First, Kind, Line, Problem, Slot};
use nota_core::time::UnixSecs;
use nota_core::web::{WebEvent, WebReply};
use nota_sim::connect::google::{Event, Fault, Role, Rotation, Route, Target, Task};
use nota_sim::World;

const MONDAY: i64 = common::org::MONDAY;
const DAY: i64 = 86_400;

/// An event of the other side `days` after Monday's morning, an hour long.
fn event_at(subject: &str, days: i64) -> Event {
    Event::new(subject, MONDAY + days * DAY, MONDAY + days * DAY + 3_600)
}

fn routes(world: &World, route: Route) -> usize {
    google_of(world).of(route).len()
}

fn api(world: &World) -> usize {
    google_of(world).api_requests().len()
}

/// Disconnect, and time for the session that takes a sign-in back.
fn disconnect(world: &mut World, slot: Slot) -> Option<WebReply> {
    ask(
        world,
        |ticket| WebEvent::Conn {
            ticket,
            slot,
            ask: nota_core::web::ConnAsk::Disconnect,
        },
        30_000,
    )
}

fn tokens(world: &World) -> usize {
    google_of(world).token_requests().len()
}

// --- sign-in and the choose step ---------------------------------------------------------------------------------------------

#[test]
fn a_signed_in_row_waits_for_its_choice_also_over_a_restart() {
    let mut world = home([]);
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Google,
            both: false,
        },
    );
    assert!(world.app.connection(Slot::Cal).is_some());
    google_mut(&mut world).forget_requests();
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
fn the_offer_holds_the_calendars_the_user_may_write_to_and_the_chosen_ones_are_picked_by_name() {
    let mut world = home([]);
    {
        let google = google_mut(&mut world);
        google.add_calendar(CAL, "Alice", Role::Owner);
        google.add_calendar("team@group.calendar.google.com", "Team", Role::Writer);
        google.add_calendar(
            "holidays@group.v.calendar.google.com",
            "Holidays",
            Role::Reader,
        );
        google.add_calendar("busy@example.test", "Busy", Role::FreeBusyReader);
        google.add_list("Tasks");
    }
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Google,
            both: true,
        },
    );
    let reply = ask(
        &mut world,
        |ticket| WebEvent::ConnSetup {
            ticket,
            slot: Slot::Cal,
            ask: Box::new(nota_core::connect::SetupAsk::Change),
            epoch: common::conn::epoch(),
        },
        30_000,
    );
    assert_eq!(reply, Some(WebReply::Saved));
    let view = world.app.conn_setup().expect("the offer");
    let nota_core::connect::SetupStage::Offered(offer) = view.stage else {
        panic!("not offered: {view:?}");
    };
    assert_eq!(
        offer.names,
        ["Alice", "Team"],
        "the primary first, only writable ones"
    );
}

#[test]
fn a_pick_that_is_not_in_the_offer_or_repeats_a_list_is_refused() {
    use nota_core::connect::{Pick, SetupAsk};
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    google_mut(&mut world).add_list("Shopping");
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
        |google, cal, _| {
            google.add_event(cal, event_at("Dentist", 2));
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Dentist", "Lunch"]);
    google_mut(&mut world).forget_requests();
    common::dav::edit_event(&mut world, "Lunch", "2025-10-08", |row| {
        row.place = "Cafe".to_owned();
    });
    sync_now(&mut world);
    let seen: Vec<(nota_core::connect::conv::Verb, Route)> = google_of(&world)
        .api_requests()
        .iter()
        .map(|s| (s.verb, s.route))
        .collect();
    use nota_core::connect::conv::Verb;
    let write = seen
        .iter()
        .position(|r| *r == (Verb::Patch, Route::Event))
        .expect("an update");
    let read = seen
        .iter()
        .position(|r| *r == (Verb::Get, Route::Events))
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
    google_mut(&mut world).set_down(Fault::Status(503));
    world.run_for(nota_sim::ms(100_000));
    sync_now(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.last_read(), first, "a read that failed is no read");
    assert!(state.problem.is_none());
    google_mut(&mut world).set_up();
    world.run_for(nota_sim::ms(100_000));
    sync_now(&mut world);
    let again = world.app.conn_state(Slot::Cal).unwrap().last_read();
    assert!(again > first, "{again:?} after {first:?}");
}

#[test]
fn a_page_session_reads_on_sync_now_and_by_no_timer() {
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    page(&mut world);
    let reads = routes(&world, Route::Events);
    assert_eq!(reads, 1, "one read when web mode starts");
    world.run_for(nota_sim::ms(60_000));
    assert_eq!(routes(&world, Route::Events), reads, "no timer reads");
    sync_now(&mut world);
    assert!(routes(&world, Route::Events) > reads, "Sync now reads");
    assert_eq!(world.tls.now(), 0);
}

#[test]
fn a_change_made_in_web_mode_goes_out_after_the_delay() {
    use nota_core::connect::conv::Verb;
    let (mut world, _, _) = signed([], |_, _, _| {}, First::Send);
    page(&mut world);
    let posts = |world: &World| {
        google_of(world)
            .of(Route::Events)
            .iter()
            .filter(|s| s.verb == Verb::Post)
            .count()
    };
    let sent = posts(&world);
    world
        .commit(event_op(7, "Standup", "2025-10-09", "09:00", 30))
        .expect("an event");
    world.run_for(nota_sim::ms(5_000));
    assert_eq!(posts(&world), sent, "not at once");
    world.run_for(nota_core::params::P_CONN_WEB_DELAY.saturating_add(nota_sim::ms(30_000)));
    assert_eq!(posts(&world), sent + 1);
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
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    google_mut(&mut world).forget_requests();
    for title in ["Team lunch", "Team lunch, two", "Team lunch, three"] {
        let current = event_titles(&world).remove(0);
        common::dav::edit_event(&mut world, &current, "2025-10-08", |row| {
            row.title = title.to_owned();
        });
    }
    sync_now(&mut world);
    assert_eq!(google_of(&world).of(Route::Event).len(), 1, "one update");
    assert_eq!(server_events(&world, &cal), ["Team lunch, three"]);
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
        (Fault::Status(500), 1),
        (Fault::unavailable(None), 1),
        (Fault::too_many(2), 2),
        (Fault::rate_limited(), 1),
        (Fault::user_rate_limited(), 1),
    ] {
        let (mut world, cal, list) = milk_world();
        google_mut(&mut world).script(Target::Api, vec![fault.clone(); fails]);
        page(&mut world);
        assert_eq!(server_tasks(&world, &list), ["Buy milk"], "{fault:?}");
        assert_eq!(server_events(&world, &cal), ["Lunch"], "{fault:?}");

        // always: the tries are used up and the connection waits, with its changes
        let (mut world, cal, list) = milk_world();
        google_mut(&mut world).forget_requests();
        google_mut(&mut world).set_down(fault.clone());
        page(&mut world);
        let tries = api(&world);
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
        google_mut(&mut world).set_up();
        world.run_for(nota_sim::ms(100_000));
        sync_long(&mut world);
        assert_eq!(server_tasks(&world, &list), ["Buy milk"], "{fault:?}");
        assert_eq!(server_events(&world, &cal), ["Lunch"], "{fault:?}");
    }
}

#[test]
fn a_calendar_that_is_gone_stops_it_and_only_it() {
    let (mut world, cal, list) = milk_world();
    google_mut(&mut world).remove_calendar(&cal);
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
    let to_cal = google_of(&world).api_requests()[seen..]
        .iter()
        .filter(|s| s.decoded_path().contains(&cal))
        .count();
    assert_eq!(to_cal, 0, "no request while it has a problem");
}

#[test]
fn a_calendar_that_may_not_be_written_is_a_permission_problem() {
    let (mut world, cal, _) = milk_world();
    google_mut(&mut world).set_role(&cal, Role::Reader);
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Permission));
    assert!(server_events(&world, &cal).is_empty());
}

#[test]
fn an_item_the_other_side_refuses_is_marked_and_the_others_carry_on() {
    let long = "x".repeat(1_100);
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

#[test]
fn an_event_google_refuses_is_marked_and_the_others_carry_on() {
    let (mut world, cal, _) = milk_world();
    google_mut(&mut world).script(
        Target::VerbRoute(nota_core::connect::conv::Verb::Post, Route::Events),
        [Fault::Error {
            status: 403,
            reason: "forbiddenForNonOrganizer".to_owned(),
        }],
    );
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert!(state.problem.is_none(), "{:?}", state.problem);
    assert_eq!(state.not_synced(), 1);
    assert!(server_events(&world, &cal).is_empty());
    assert!(task_named(&world, "Buy milk").unwrap().link.is_some());
}

// --- the access token ------------------------------------------------------------------------------------------

#[test]
fn google_keeps_its_refresh_token_so_nothing_is_written_per_session() {
    let (mut world, _, _) = milk_world();
    let before = world.secret_writes;
    let first = world.conn_secrets[0].as_ref().map(|s| s.expose().clone());
    page(&mut world);
    let renewals = tokens(&world);
    assert!(renewals >= 1, "the sessions renewed the access token");
    assert_eq!(world.secret_writes, before, "no new refresh token came");
    assert_eq!(
        world.conn_secrets[0].as_ref().map(|s| s.expose().clone()),
        first
    );
    assert!(world.conn_secrets[1].is_none(), "the owner's secret only");
    sync_long(&mut world);
    assert!(tokens(&world) > renewals);
    assert_eq!(world.secret_writes, before);
    for slot in Slot::ALL {
        assert!(world.app.conn_state(slot).unwrap().problem.is_none());
    }
}

#[test]
fn a_rotated_refresh_token_is_stored_once_per_session_for_both_rows() {
    let (mut world, _, _) = milk_world();
    google_mut(&mut world).set_rotation(Rotation::Strict);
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
    sync_long(&mut world);
    assert_eq!(world.secret_writes, before + 2);
    for slot in Slot::ALL {
        assert!(world.app.conn_state(slot).unwrap().problem.is_none());
    }
}

#[test]
fn a_401_in_a_session_renews_the_access_and_repeats_the_request() {
    let (mut world, cal, list) = milk_world();
    // the access token serves three requests, then Google refuses it
    google_mut(&mut world).set_access_requests(Some(3));
    google_mut(&mut world).forget_requests();
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Lunch"]);
    let refused = google_of(&world)
        .api_requests()
        .iter()
        .filter(|s| s.status == Some(401))
        .count();
    assert_eq!(refused, 1, "one request was refused");
    assert_eq!(
        google_of(&world).of(Route::Token).len(),
        2,
        "the session's own renewal and one after the 401"
    );
    for slot in Slot::ALL {
        let state = world.app.conn_state(slot).unwrap();
        assert!(state.problem.is_none(), "{slot:?}: {:?}", state.problem);
        assert!(state.last_read().is_some());
    }
    // the refused request was a create without a key: it waits for a read of its list, and goes out in the turn after it
    assert!(server_tasks(&world, &list).is_empty());
    sync_long(&mut world);
    sync_long(&mut world);
    assert_eq!(server_tasks(&world, &list), ["Buy milk"], "once");
    assert!(task_named(&world, "Buy milk").unwrap().link.is_some());
}

#[test]
fn a_second_401_after_a_renewal_is_the_problem_sign_in_revoked() {
    let (mut world, _, _) = milk_world();
    google_mut(&mut world).script(Target::Route(Route::Events), vec![Fault::Status(401); 8]);
    google_mut(&mut world).forget_requests();
    page(&mut world);
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Revoked));
}

#[test]
fn a_401_inside_a_turn_renews_again_and_a_rotating_provider_keeps_the_turns_own_token() {
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |_, _, _| {},
        First::Send,
    );
    google_mut(&mut world).set_rotation(Rotation::Strict);
    google_mut(&mut world).set_access_requests(Some(1));
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Lunch"]);
    for slot in Slot::ALL {
        let state = world.app.conn_state(slot).unwrap();
        assert!(state.problem.is_none(), "{slot:?}: {:?}", state.problem);
    }
    assert!(google_of(&world).token_requests().len() >= 3);
}

// --- a revoked sign-in ----------------------------------------------------------------------------------------------

/// Google for the Calendar row, a CalDAV server for the Tasks row, the device transcribes: the Calendar row signed in and
/// chosen, Lunch waiting on the device.
fn revoked_world() -> World {
    use common::dav::{server, task_state};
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
    google_mut(&mut world).add_calendar(CAL, "Calendar", Role::Owner);
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Google,
            both: false,
        },
    );
    let epoch = world.app.connection(Slot::Cal).unwrap().epoch;
    let mut state = ConnState::new(Kind::Google, epoch, UnixSecs::new(MONDAY));
    state.first = Some(First::Send);
    state.cal = Some(Chosen {
        id: CAL.to_owned(),
        name: "Calendar".to_owned(),
    });
    persist(world, [(Slot::Cal, state)])
}

#[test]
fn a_revoked_sign_in_stops_google_and_only_google_and_its_changes_go_out_after_a_new_connect() {
    use common::dav::{dav, summaries};
    let mut world = revoked_world();
    google_mut(&mut world).revoke_grants();
    google_mut(&mut world).forget_requests();
    let writes = world.secret_writes;

    // a session: a recording is transcribed, the connections take their turn
    common::conn::session(&mut world);
    assert!(
        common::transcript_of(&world, 1).is_some(),
        "the transcription finished"
    );
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy milk"],
        "the CalDAV connection finished"
    );
    assert!(world.app.conn_state(Slot::Task).unwrap().problem.is_none());
    assert!(world
        .app
        .conn_state(Slot::Task)
        .unwrap()
        .last_read()
        .is_some());

    common::outlet::web_on_home(&mut world);

    // sign-in expired, on the page's rows and on `SENDING ›` (both are the card)
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Revoked));
    let [cal, task] = world.app.conn_cards();
    assert_eq!(
        cal.status.line,
        Line::Problem {
            cause: Problem::Revoked,
            waiting: 1
        },
        "the event waits"
    );
    assert!(matches!(task.status.line, Line::Connected { .. }));

    // only the renewal that was refused went to Google
    assert_eq!(api(&world), 0, "no request to the APIs");
    assert_eq!(tokens(&world), 1, "one refused renewal");
    assert_eq!(world.secret_writes, writes, "nothing was rotated");

    // it makes no more requests, in the next session either, and what waits keeps waiting
    let seen = dav(&world).requests().len();
    sync_long(&mut world);
    assert_eq!(tokens(&world), 1);
    assert_eq!(api(&world), 0);
    assert!(
        dav(&world).requests().len() > seen,
        "the other row reads again"
    );
    assert!(agenda_of(&world).events().all(|e| e.link.is_none()));
    assert!(server_events(&world, CAL).is_empty());

    // the user disconnects and connects again: the change goes out
    assert_eq!(disconnect(&mut world, Slot::Cal), Some(WebReply::Saved));
    assert!(world.app.connection(Slot::Cal).is_none());
    google_mut(&mut world).restore_grants();
    sign_in(
        &mut world,
        Connect {
            slot: Slot::Cal,
            kind: Kind::Google,
            both: false,
        },
    );
    choose(&mut world, Slot::Cal, "Calendar", First::Send);
    sync_long(&mut world);
    assert_eq!(server_events(&world, CAL), ["Lunch"]);
    assert!(world.app.conn_state(Slot::Cal).unwrap().problem.is_none());
    assert!(agenda_of(&world).events().all(|e| e.link.is_some()));
}

#[test]
fn the_token_endpoint_may_say_the_grant_is_gone_in_any_of_its_words() {
    for fault in [
        Fault::oauth("invalid_grant", "Token has been expired or revoked."),
        Fault::oauth("invalid_grant", "Bad Request"),
        Fault::oauth("invalid_client", "The OAuth client was not found."),
    ] {
        let (mut world, _, list) = milk_world();
        google_mut(&mut world).script(Target::Token, vec![fault.clone(); 6]);
        google_mut(&mut world).forget_requests();
        page(&mut world);
        for slot in Slot::ALL {
            let state = world.app.conn_state(slot).unwrap();
            assert_eq!(
                state.problem.map(|p| p.class),
                Some(Problem::Revoked),
                "{fault:?} {slot:?}: both rows of one sign-in"
            );
        }
        assert_eq!(api(&world), 0, "{fault:?}");
        assert!(server_tasks(&world, &list).is_empty());
    }
}

#[test]
fn a_disconnect_takes_the_sign_in_back_at_google_and_the_row_goes() {
    let (mut world, _, _) = milk_world();
    page(&mut world);
    google_mut(&mut world).forget_requests();
    for slot in [Slot::Task, Slot::Cal] {
        assert_eq!(
            disconnect(&mut world, slot),
            Some(WebReply::Saved),
            "{slot:?}"
        );
    }
    assert_eq!(
        google_of(&world).of(Route::Revoke).len(),
        1,
        "the owner's refresh token, once"
    );
    assert_eq!(google_of(&world).live_refresh_tokens(), 0);
    assert!(world.app.connection(Slot::Cal).is_none());
    assert!(world.conn_secrets.iter().all(Option::is_none));
}

// --- the window and Calendar's slice ----------------------------------------------------------------

#[test]
fn the_window_slides_with_the_days_and_the_slice_is_read_without_updated_min() {
    let (world, _, _) = signed(
        [],
        |google, cal, _| {
            google.add_event(cal, event_at("Near", 10));
            google.add_event(cal, event_at("Edge", 95));
            google.add_event(cal, event_at("Far", 150));
        },
        First::Send,
    );
    let mut world = world;
    page(&mut world);
    assert_eq!(
        event_titles(&world),
        ["Near"],
        "Edge and Far are beyond the window"
    );
    let first = world
        .app
        .conn_state(Slot::Cal)
        .unwrap()
        .window
        .expect("the window");
    let reads = google_of(&world).of(Route::Events);
    assert!(reads[0].query_get("updatedMin").is_none(), "a first read");
    assert!(reads[0].query_get("timeMin").is_some());
    assert!(reads[0].query_get("singleEvents").as_deref() == Some("true"));

    // six days later the window reaches Edge: the changes since the last read, then the days that entered
    let mut world = later(&world, 6 * DAY);
    google_mut(&mut world).forget_requests();
    page(&mut world);
    assert_eq!(event_titles(&world), ["Edge", "Near"]);
    let reads = google_of(&world).of(Route::Events);
    assert_eq!(reads.len(), 2, "the changes, and the slice of the new days");
    assert!(reads[0].query_get("updatedMin").is_some());
    assert!(reads[1].query_get("updatedMin").is_none());
    let moved = world.app.conn_state(Slot::Cal).unwrap().window.unwrap();
    assert_eq!(moved.from.days() - first.from.days(), 6, "the window slid");
    assert_eq!(moved.to.days() - first.to.days(), 6);

    // eight days on: nothing doubles
    let mut world = later(&world, 14 * DAY);
    page(&mut world);
    assert_eq!(event_titles(&world), ["Edge", "Near"], "nothing doubles");
    assert_eq!(agenda_of(&world).events().count(), 2);
}

#[test]
fn an_event_that_ended_before_the_window_goes_from_the_device_and_stays_on_the_other_side() {
    let (world, cal, _) = signed(
        [],
        |google, cal, _| {
            google.add_event(cal, event_at("Past", 1));
            google.add_event(cal, event_at("Future", 30));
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

// --- Calendar's own ids and Tasks' pending creates -------------------------------------------------------------------

/// The requests an uncut session makes.
fn requests_of(make: &dyn Fn() -> World, run: fn(&mut World)) -> usize {
    let mut world = make();
    google_mut(&mut world).forget_requests();
    run(&mut world);
    google_of(&world).requests().len()
}

/// The answer to the `n`-th request is lost after the server acted (`Fault::Lost`); with `dead`, every later request of the
/// session fails too (the power went), and two more sessions run after the server is back.
fn lost_at(make: &dyn Fn() -> World, run: fn(&mut World), n: usize, dead: bool) -> World {
    use nota_core::transcribe::answer::NetKind;
    let mut world = make();
    google_mut(&mut world).forget_requests();
    let faults: Vec<Fault> = (0..=n)
        .map(|i| if i == n { Fault::Lost } else { Fault::Ok })
        .collect();
    google_mut(&mut world).script(Target::Any, faults);
    if dead {
        google_mut(&mut world).set_down(Fault::Fail(NetKind::Timeout));
    }
    run(&mut world);
    assert!(
        google_of(&world)
            .requests()
            .iter()
            .any(|r| r.failed == Some(NetKind::Lost)),
        "the answer to request {n} was lost: the fault was injected"
    );
    google_mut(&mut world).set_up();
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
        let (world, cal, list) = signed(
            [
                task_op(1, "Buy milk", None),
                event_op(1, "Lunch", "2025-10-08", "12:00", 60),
            ],
            |google, cal, list| {
                google.add_event(cal, event_at("Dentist", 2));
                google.add_task(list, Task::new("Pay rent"));
            },
            First::Send,
        );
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
        assert_eq!(
            agenda_of(world).pending_creates().len(),
            0,
            "{at}: no row is left"
        );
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
                event_op(2, "Dentist", "2025-10-09", "10:00", 60),
            ],
            |_, _, _| {},
            First::Send,
        );
        page(&mut world);
        common::dav::edit_task(&mut world, "Buy milk", |row| {
            row.body.title = "Buy oat milk".to_owned();
        });
        common::dav::page_delete_task(&mut world, "Call Anna");
        common::dav::edit_event(&mut world, "Lunch", "2025-10-08", |row| {
            row.title = "Team lunch".to_owned();
        });
        common::dav::page_delete_event(&mut world, "Dentist", "2025-10-09");
        world.commit(task_op(3, "Pay rent", None)).expect("a task");
        world.run_for(nota_sim::ms(2_000));
        world
            .commit(event_op(3, "Standup", "2025-10-10", "09:00", 30))
            .expect("an event");
        world.run_for(nota_sim::ms(2_000));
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
        assert_eq!(
            server_events(world, &cal),
            ["Standup", "Team lunch"],
            "{at}"
        );
        assert_eq!(task_titles(world), ["Buy oat milk", "Pay rent"], "{at}");
        assert_eq!(event_titles(world), ["Standup", "Team lunch"], "{at}");
        assert!(agenda_of(world).tasks().all(|t| t.link.is_some()), "{at}");
        assert!(agenda_of(world).events().all(|e| e.link.is_some()), "{at}");
        assert_eq!(agenda_of(world).pending_creates().len(), 0, "{at}");
    });
}

#[test]
fn a_calendar_create_carries_our_id_and_a_second_one_finds_the_first() {
    use nota_core::connect::conv::Verb;
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |_, _, _| {},
        First::Send,
    );
    google_mut(&mut world).script(Target::VerbRoute(Verb::Post, Route::Events), [Fault::Lost]);
    page(&mut world);
    let gets = google_of(&world)
        .of(Route::Event)
        .into_iter()
        .filter(|s| s.verb == Verb::Get)
        .count();
    assert_eq!(gets, 1, "the 409 read the event by its id");
    assert!(
        agenda_of(&world).events().all(|e| e.link.is_some()),
        "and linked it in the same session"
    );
    sync_long(&mut world);
    let posts: Vec<_> = google_of(&world)
        .of(Route::Events)
        .into_iter()
        .filter(|s| s.verb == Verb::Post)
        .collect();
    assert!(posts.len() >= 2, "the create was sent again");
    let keys: Vec<String> = posts
        .iter()
        .filter_map(|s| s.json())
        .filter_map(|j| j["id"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(keys.len(), posts.len());
    assert!(
        keys.windows(2).all(|w| w[0] == w[1]),
        "the same id each time: {keys:?}"
    );
    assert!(
        keys[0].len() >= 5
            && keys[0]
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='v').contains(&c)),
        "an id Google accepts: {}",
        keys[0]
    );
    assert_eq!(server_events(&world, &cal), ["Lunch"], "one event");
    assert!(
        agenda_of(&world).events().all(|e| e.link.is_some()),
        "409 read the event and linked it"
    );
}

#[test]
fn a_create_that_arrived_is_found_by_its_id_also_when_the_other_user_changed_it_meanwhile() {
    use nota_core::connect::conv::Verb;
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |_, _, _| {},
        First::Send,
    );
    // the create gets there, its answer is lost and the one retry fails; the other user changes the event; the device finds it
    // by its id in the next read
    google_mut(&mut world).script(
        Target::VerbRoute(Verb::Post, Route::Events),
        [
            Fault::Lost,
            Fault::Fail(nota_core::transcribe::answer::NetKind::Timeout),
        ],
    );
    page(&mut world);
    let id = google_of(&world).event_ids(&cal).remove(0);
    google_mut(&mut world).advance(600);
    google_mut(&mut world).edit_event(&cal, &id, |e| e.summary = "Somebody else".to_owned());
    sync_long(&mut world);
    sync_long(&mut world);
    let server = server_events(&world, &cal);
    assert_eq!(server.len(), 1, "one event: {server:?}");
    assert_eq!(event_titles(&world), server, "the same on both sides");
    assert!(agenda_of(&world).events().all(|e| e.link.is_some()));
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert!(state.problem.is_none(), "{:?}", state.problem);
    assert_eq!(state.not_synced(), 0);
}

#[test]
fn a_task_create_has_no_key_and_a_lost_answer_is_found_by_its_list_and_title() {
    use nota_core::connect::conv::Verb;
    let (mut world, _, list) = signed([task_op(1, "Buy milk", None)], |_, _, _| {}, First::Send);
    google_mut(&mut world).script(Target::VerbRoute(Verb::Post, Route::Tasks), [Fault::Lost]);
    page(&mut world);
    sync_long(&mut world);
    let posts = google_of(&world)
        .of(Route::Tasks)
        .into_iter()
        .filter(|s| s.verb == Verb::Post)
        .count();
    assert_eq!(
        posts, 1,
        "a create is never sent twice in a conversation, nor after a read finds it"
    );
    assert_eq!(server_tasks(&world, &list), ["Buy milk"], "one task");
    assert!(task_named(&world, "Buy milk").unwrap().link.is_some());
    assert_eq!(agenda_of(&world).pending_creates().len(), 0);
}

#[test]
fn a_task_create_that_never_arrived_goes_again_after_a_read_that_did_not_find_it() {
    use nota_core::connect::conv::Verb;
    let (mut world, _, list) = signed([task_op(1, "Buy milk", None)], |_, _, _| {}, First::Send);
    google_mut(&mut world).script(
        Target::VerbRoute(Verb::Post, Route::Tasks),
        [Fault::Fail(nota_core::transcribe::answer::NetKind::Timeout)],
    );
    page(&mut world);
    sync_long(&mut world);
    sync_long(&mut world);
    let posts = google_of(&world)
        .of(Route::Tasks)
        .into_iter()
        .filter(|s| s.verb == Verb::Post)
        .count();
    assert_eq!(
        posts, 2,
        "the failed one and, after a read, the one that got there"
    );
    assert_eq!(server_tasks(&world, &list), ["Buy milk"]);
    assert!(task_named(&world, "Buy milk").unwrap().link.is_some());
}

#[test]
fn a_refused_pending_row_does_not_stop_the_push() {
    use nota_core::agenda::journal::Op;
    use nota_core::params::P_CAPACITY;
    // the table of pending creates is full (every task but one has a row, held for a read): the one more create has no row, and
    // goes out all the same
    let full = P_CAPACITY.tasks;
    // the same seeds give the same epochs: learn the Tasks row's before the agenda that holds the rows is written
    let seed = 77_000;
    let (probe, _, _) = signed_seeded("UTC", [], |_, _, _| {}, First::Send, seed);
    let epoch = probe.app.connection(Slot::Task).expect("a row").epoch;
    let mut ops: Vec<Op> = (1..full)
        .map(|n| task_op(n, &format!("Task {n:04}"), None))
        .collect();
    ops.push(task_op(full, "Newest", None));
    ops.extend((1..full).map(|n| Op::ConnPending {
        c: Slot::Task.number(),
        e: epoch,
        task: n,
    }));
    let (world, _, list) = signed_seeded("UTC", ops, |_, _, _| {}, First::Send, seed);
    // a row that has read before: a turn sends first and reads then, so the held creates stay held through the push
    let mut state = world.app.conn_state(Slot::Task).unwrap().clone();
    state.first = None;
    state.read_done(UnixSecs::new(MONDAY));
    let mut world = persist(world, [(Slot::Task, state)]);
    assert_eq!(
        agenda_of(&world).pending_creates().len(),
        (full - 1) as usize
    );
    page(&mut world);
    let first_create = google_of(&world)
        .of(Route::Tasks)
        .into_iter()
        .find(|s| s.verb == nota_core::connect::conv::Verb::Post)
        .and_then(|s| s.json())
        .and_then(|j| j["title"].as_str().map(str::to_owned));
    assert_eq!(
        first_create.as_deref(),
        Some("Newest"),
        "the create without a row went first, the held ones waited for a read"
    );
    // the read released the held ones: they go out in the sessions that follow, each once
    sync_long(&mut world);
    let mut server = server_tasks(&world, &list);
    let sent = server.len();
    assert!(sent > 1, "the held creates went after the read");
    server.dedup();
    assert_eq!(server.len(), sent, "no title twice");
}

// --- a power cut during a first sync ---------------------------------------------------------------------------------

#[test]
fn a_power_cut_at_any_event_of_a_first_sync_doubles_nothing_and_loses_nothing() {
    let make = || {
        signed(
            [
                task_op(1, "Buy milk", None),
                event_op(1, "Lunch", "2025-10-08", "12:00", 60),
            ],
            |google, cal, list| {
                google.add_event(cal, event_at("Dentist", 2));
                google.add_task(list, Task::new("Pay rent"));
            },
            First::Send,
        )
    };
    let limit = |world: &World| world.now().saturating_add(nota_sim::ms(150_000));
    // how many events the session takes
    let (mut probe, _, _) = make();
    common::outlet::web_on_home(&mut probe);
    let end = limit(&probe);
    let mut total = 0;
    while probe.step(end) {
        total += 1;
    }
    assert!(total > 30, "{total} events");
    let stride = (total / 400).max(1);
    for k in (0..total).step_by(stride) {
        let (mut world, cal, list) = make();
        common::outlet::web_on_home(&mut world);
        let end = limit(&world);
        for _ in 0..k {
            if !world.step(end) {
                break;
            }
        }
        let mut world = world.reboot(nota_storage::Persistence::Synced);
        world.net.in_range = vec![nota_sim::home()];
        world.store_latency = nota_sim::ms(100);
        world.start();
        world.run_for(nota_sim::ms(3_000));
        page(&mut world);
        sync_long(&mut world);
        sync_long(&mut world);
        let at = format!("cut at {k} of {total}");
        assert_eq!(server_events(&world, &cal), ["Dentist", "Lunch"], "{at}");
        assert_eq!(
            server_tasks(&world, &list),
            ["Buy milk", "Pay rent"],
            "{at}"
        );
        assert_eq!(event_titles(&world), ["Dentist", "Lunch"], "{at}");
        assert_eq!(task_titles(&world), ["Buy milk", "Pay rent"], "{at}");
        assert!(agenda_of(&world).tasks().all(|t| t.link.is_some()), "{at}");
        assert!(agenda_of(&world).events().all(|e| e.link.is_some()), "{at}");
        for slot in Slot::ALL {
            let state = world.app.conn_state(slot).unwrap();
            assert!(state.problem.is_none(), "{at}: {:?}", state.problem);
        }
    }
}
