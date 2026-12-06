// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! CalDAV sessions end to end in the `World`: when and how a connection works, the answers that stop a connection or only
//! an item, a server without `sync-collection`, and CalDAV's preconditions: the answer to the n-th request lost, and the
//! power cut after every event of a session.

mod common;

use common::conn::{cut_and_run_again, session, span_of_phase, EDITED, SYNCED};
use common::dav::{
    again, body, cal_state, dav, dav_mut, device, edit_task, event_device, server, summaries,
    task_list, task_state, tasks_device, utc,
};
use common::org::{agenda_of, event_op, task_in_op, task_named, task_op};
use nota_core::agenda::journal::Op;
use nota_core::connect::conv::{HeaderName, Verb};
use nota_core::connect::{Problem, Slot};
use nota_core::params::{P_CONN_APPLY_MAX, P_CONN_TRIES};
use nota_core::transcribe::answer::NetKind;
use nota_sim::connect::{sample_event, sample_todo, Fault, Report, Target, Tokens};
use nota_sim::{ms, World};

fn milk_world() -> World {
    let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
    session(&mut world);
    world
}

/// The verbs of the requests so far.
fn verbs(world: &World) -> Vec<Verb> {
    dav(world).requests().iter().map(|r| r.verb).collect()
}

fn count(world: &World, verb: Verb) -> usize {
    dav(world).of(verb).len()
}

// --- when -------------------------------------------------------------------------------------------------------

#[test]
fn a_normal_turn_sends_what_waits_and_then_reads() {
    let mut world = tasks_device(server(), Some(SYNCED), vec![task_op(1, "Buy milk", None)]);
    dav_mut(&mut world).put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
    session(&mut world);
    let verbs = verbs(&world);
    let first_put = verbs
        .iter()
        .position(|v| *v == Verb::Put)
        .expect("a create");
    let first_report = verbs
        .iter()
        .position(|v| *v == Verb::Report)
        .expect("a read");
    assert!(first_put < first_report, "{verbs:?}");
    assert_eq!(task_list(&world), ["Buy milk (1)", "Pay rent (1)"]);
}

#[test]
fn the_read_time_is_recorded_and_a_failed_read_does_not_count() {
    let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
    dav_mut(&mut world).set_down(Fault::Fail(NetKind::Timeout));
    session(&mut world);
    assert!(world
        .app
        .conn_state(Slot::Task)
        .unwrap()
        .last_read()
        .is_none());
    assert!(
        task_named(&world, "Buy milk").unwrap().link.is_none(),
        "and nothing was linked"
    );
    dav_mut(&mut world).set_up();
    again(&mut world);
    let read = world.app.conn_state(Slot::Task).unwrap().last_read();
    assert!(read.is_some(), "recorded once a read ends");
    assert!(task_named(&world, "Buy milk").unwrap().link.is_some());
}

#[test]
fn a_read_applies_at_most_the_limit_and_continues_in_the_next_session() {
    let mut server = server();
    server.set_page(Some(100));
    let total = P_CONN_APPLY_MAX + 120;
    for n in 0..total {
        let day = nota_core::date::CivilDate::new(2025, 10, 7)
            .and_then(|d| d.add_days((n % 80) as i64))
            .unwrap();
        let start = format!(
            "{:04}{:02}{:02}T{:02}0000Z",
            day.year(),
            day.month(),
            day.day(),
            6 + (n / 80) % 12
        );
        server.put(
            "cal",
            &format!("e{n}.ics"),
            &sample_event(&format!("u{n}"), &format!("Event {n:04}"), &start),
        );
    }
    let state = cal_state(&server, None);
    let mut world = common::dav::device_in(vec![], server, Some(state), None, "UTC");
    session(&mut world);
    let first = agenda_of(&world).events().count();
    assert!(first > 0 && first <= P_CONN_APPLY_MAX, "{first}");
    let mut sessions = 1;
    while agenda_of(&world).events().count() < total && sessions < 6 {
        again(&mut world);
        sessions += 1;
    }
    let agenda = agenda_of(&world);
    assert_eq!(
        agenda.events().count(),
        total,
        "all of them in the end, after {sessions} sessions"
    );
    assert!(sessions > 1, "the first session stopped at the limit");
    let mut titles: Vec<&str> = agenda.events().map(|e| agenda.text(e.title)).collect();
    titles.sort_unstable();
    titles.dedup();
    assert_eq!(titles.len(), total, "none twice");
    assert!(agenda.events().all(|e| e.link.is_some()));
    assert!(world
        .app
        .conn_state(Slot::Cal)
        .unwrap()
        .last_read()
        .is_some());
    assert!(
        count(&world, Verb::Report) > 4,
        "pages of 100: the 507 continued the listing"
    );
    match world.store_conn(&nota_core::connect::ConnStore::ReadSeen(Slot::Cal)) {
        nota_core::connect::ConnEvent::SeenRead { lines, .. } => {
            assert!(
                lines.is_empty(),
                "the listing is over: its lines are gone from the card"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_rows_take_turns_over_one_client() {
    let mut world = {
        let server = server();
        let (cal, tasks) = (cal_state(&server, None), task_state(&server, None, true));
        let mut world = common::dav::device(
            vec![
                event_op(1, "Lunch", "2025-10-09", "12:00", 60),
                task_op(1, "Buy milk", None),
            ],
            server,
            Some(cal),
            Some(tasks),
        );
        session(&mut world);
        world
    };
    assert_eq!(summaries(&world, "cal"), ["Lunch"]);
    assert_eq!(summaries(&world, "tasks"), ["Buy milk"]);
    let paths: Vec<bool> = dav(&world)
        .requests()
        .iter()
        .map(|r| r.decoded_path().starts_with(&dav(&world).coll_path("cal")))
        .collect();
    let last_cal = paths.iter().rposition(|c| *c).unwrap();
    let first_task = paths.iter().position(|c| !*c).unwrap();
    assert!(
        last_cal < first_task,
        "one row's requests, then the other's: {paths:?}"
    );
    assert_eq!(world.tls.beside_conn(), 0);
    assert!(world.tls.peak() <= 2);
    let _ = &mut world;
}

#[test]
fn several_edits_of_one_item_go_out_as_its_latest_state() {
    let mut world = milk_world();
    let mut title = "Buy milk".to_owned();
    for next in ["Buy oat milk", "Buy oat milk two", "Buy oat milk three"] {
        edit_task(&mut world, &title, |row| row.body.title = next.to_owned());
        title = next.to_owned();
    }
    let puts = count(&world, Verb::Put);
    again(&mut world);
    assert_eq!(
        count(&world, Verb::Put),
        puts + 1,
        "one write for three edits"
    );
    assert_eq!(summaries(&world, "tasks"), ["Buy oat milk three"]);
}

// --- failures -----------------------------------------------------------------------------------------------------

#[test]
fn a_failure_that_may_clear_is_tried_again_in_the_session_up_to_the_tries() {
    // The pause between two tries is `P_TX_RETRY_WAIT` (30 s) unless the server says how long, and the connection's budget is
    // 60 s: a failure without a `Retry-After` is tried once more in the session, one with a short one up to the tries.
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
        // the server answers after the failures: the same session finishes
        let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
        dav_mut(&mut world).script(Target::Any, vec![fault.clone(); fails]);
        session(&mut world);
        assert!(
            task_named(&world, "Buy milk").unwrap().link.is_some(),
            "{fault:?}"
        );
        assert_eq!(summaries(&world, "tasks"), ["Buy milk"]);

        // always: the tries are used up and the connection waits, with its changes
        let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
        dav_mut(&mut world).set_down(fault.clone());
        session(&mut world);
        let tries = dav(&world).requests().len();
        assert!(
            tries as u32 <= 2 * P_CONN_TRIES,
            "{fault:?}: {tries} requests"
        );
        let state = world.app.conn_state(Slot::Task).unwrap();
        assert!(
            state.problem.is_none(),
            "{fault:?}: nothing that stops the connection"
        );
        assert!(task_named(&world, "Buy milk").unwrap().link.is_none());
        dav_mut(&mut world).set_up();
        again(&mut world);
        assert_eq!(
            summaries(&world, "tasks"),
            ["Buy milk"],
            "{fault:?}: the change was waiting"
        );
    }
}

#[test]
fn an_answer_that_means_the_connection_cannot_work_stops_it_and_only_it() {
    for (fault, problem) in [
        (Fault::Status(401), Problem::Password),
        (Fault::Fail(NetKind::CertVerify), Problem::Certificate),
        (Fault::Status(404), Problem::Gone),
    ] {
        let server = server();
        let (cal, tasks) = (cal_state(&server, None), task_state(&server, None, false));
        let cal_path = server.coll_path("cal");
        let mut world = device(
            vec![
                event_op(1, "Lunch", "2025-10-09", "12:00", 60),
                task_op(1, "Buy milk", None),
            ],
            server,
            Some(cal),
            Some(tasks),
        );
        dav_mut(&mut world).script(Target::Path(cal_path.clone()), vec![fault.clone(); 12]);
        session(&mut world);
        let state = world.app.conn_state(Slot::Cal).unwrap();
        assert_eq!(state.problem.map(|p| p.class), Some(problem), "{fault:?}");
        assert_eq!(
            summaries(&world, "tasks"),
            ["Buy milk"],
            "{fault:?}: the other row carried on"
        );
        assert!(dav(&world).names("cal").is_empty());
        // it makes no more requests, and what waits keeps waiting
        let before = dav(&world).requests().len();
        again(&mut world);
        let to_cal = dav(&world).requests()[before..]
            .iter()
            .filter(|r| r.decoded_path().starts_with(&cal_path))
            .count();
        assert_eq!(to_cal, 0, "{fault:?}: no request while it has a problem");
        assert!(events_waiting(&world));
    }
}

fn events_waiting(world: &World) -> bool {
    agenda_of(world).events().any(|e| e.link.is_none())
}

#[test]
fn a_calendar_that_may_not_be_written_is_a_permission_problem() {
    let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
    dav_mut(&mut world).set_read_only("tasks", true);
    session(&mut world);
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(state.problem.map(|p| p.class), Some(Problem::Permission));
}

#[test]
fn an_item_the_server_refuses_is_marked_and_the_others_carry_on() {
    let mut world = tasks_device(
        server(),
        None,
        vec![task_op(1, "Buy milk", None), task_op(2, "Call Anna", None)],
    );
    dav_mut(&mut world).script(Target::Verb(Verb::Put), [Fault::Status(413)]);
    session(&mut world);
    let state = world.app.conn_state(Slot::Task).unwrap();
    assert_eq!(state.not_synced(), 1);
    assert!(state.problem.is_none());
    assert_eq!(summaries(&world, "tasks").len(), 1, "the other went");
    assert_eq!(
        task_list(&world),
        ["Buy milk (1)", "Call Anna (1)"],
        "and the refused one stays on the device"
    );
    let unsent = task_named(&world, "Buy milk")
        .filter(|t| t.link.is_none())
        .or_else(|| task_named(&world, "Call Anna").filter(|t| t.link.is_none()));
    assert!(unsent.is_some());
}

// --- a server without sync-collection and an expired token -----------------------------------------------------------------

#[test]
fn a_server_without_sync_collection_is_read_by_a_listing_and_deletes_are_found_in_it() {
    let mut server = server();
    server.set_tokens(Tokens::Off);
    server.put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
    server.put("tasks", "anna.ics", &sample_todo("anna", "Call Anna"));
    let mut world = tasks_device(server, None, vec![]);
    session(&mut world);
    assert_eq!(task_list(&world), ["Call Anna (1)", "Pay rent (1)"]);
    assert!(
        count(&world, Verb::Propfind) > 0,
        "a listing of the collection"
    );

    // the other user changes one and deletes one; a device change goes out beside them
    dav_mut(&mut world).put("tasks", "rent.ics", &sample_todo("rent", "Pay the rent"));
    dav_mut(&mut world).remove("tasks", "anna.ics");
    again(&mut world);
    assert_eq!(task_list(&world), ["Pay the rent (1)"]);

    // later sessions go straight to the listing
    let before = dav(&world)
        .of(Verb::Report)
        .iter()
        .filter(|r| r.report() == Some(Report::SyncCollection))
        .count();
    again(&mut world);
    let after = dav(&world)
        .of(Verb::Report)
        .iter()
        .filter(|r| r.report() == Some(Report::SyncCollection))
        .count();
    assert_eq!(before, after, "the report is not asked for again");
}

#[test]
fn a_server_without_sync_collection_serves_the_calendar_too() {
    let mut server = server();
    server.set_tokens(Tokens::Off);
    server.put(
        "cal",
        "a.ics",
        &sample_event("a", "Dentist", "20251008T080000Z"),
    );
    let mut world = event_device(server, vec![]);
    session(&mut world);
    assert_eq!(agenda_of(&world).events().count(), 1);
    dav_mut(&mut world).remove("cal", "a.ics");
    again(&mut world);
    assert_eq!(
        agenda_of(&world).events().count(),
        0,
        "a deletion is seen in the listing"
    );
}

#[test]
fn an_expired_sync_token_is_a_full_listing_again_and_nothing_doubles() {
    let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
    dav_mut(&mut world).put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
    session(&mut world);
    assert_eq!(task_list(&world), ["Buy milk (1)", "Pay rent (1)"]);
    for status in [403, 409] {
        dav_mut(&mut world).set_expiry_status(status);
        dav_mut(&mut world).expire_tokens("tasks");
        dav_mut(&mut world).put(
            "tasks",
            &format!("anna{status}.ics"),
            &sample_todo(&format!("anna{status}"), &format!("Call Anna {status}")),
        );
        again(&mut world);
        assert!(
            world.app.conn_state(Slot::Task).unwrap().problem.is_none(),
            "{status}"
        );
    }
    assert_eq!(task_list(&world).len(), 4);
    assert_eq!(summaries(&world, "tasks").len(), 4);
}

// --- CalDAV's preconditions --------------------------------------------------------------------------------------

/// The requests an uncut session makes.
fn requests_of(make: &dyn Fn() -> World) -> usize {
    let mut world = make();
    session(&mut world);
    dav(&world).requests().len()
}

/// The answer to the `n`-th request is lost after the server acted (`Fault::Lost`); with `dead`, every later request of the
/// session fails too (the power went), and one more session runs after the server is back.
fn lost_at(make: &dyn Fn() -> World, n: usize, dead: bool) -> World {
    let mut world = make();
    let faults: Vec<Fault> = (0..=n)
        .map(|i| if i == n { Fault::Lost } else { Fault::Ok })
        .collect();
    dav_mut(&mut world).script(Target::Any, faults);
    if dead {
        dav_mut(&mut world).set_down(Fault::Fail(NetKind::Timeout));
    }
    session(&mut world);
    assert!(
        dav(&world)
            .requests()
            .iter()
            .any(|r| r.failed == Some(NetKind::Lost)),
        "the answer to request {n} was lost: the fault was injected"
    );
    dav_mut(&mut world).set_up();
    again(&mut world);
    again(&mut world);
    world
}

fn sweep(make: impl Fn() -> World, check: impl Fn(&World, &str)) {
    let total = requests_of(&make);
    assert!(total >= 3, "{total} requests in a session");
    for n in 0..total {
        for dead in [false, true] {
            let world = lost_at(&make, n, dead);
            check(&world, &format!("lost at {n} of {total}, dead {dead}"));
            assert_eq!(world.tls.beside_conn(), 0);
        }
    }
}

fn once(world: &World, id: &str, titles: &[&str], at: &str) {
    assert_eq!(summaries(world, id), titles, "{at}: the server");
    assert_eq!(
        dav(world).names(id).len(),
        titles.len(),
        "{at}: one object each"
    );
}

#[test]
fn a_first_sync_whose_answer_is_lost_at_any_request_doubles_nothing_and_loses_nothing() {
    let make = || {
        let mut server = server();
        server.put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
        tasks_device(
            server,
            None,
            vec![task_op(1, "Buy milk", None), task_in_op(2, "Report", 2)],
        )
    };
    sweep(make, |world, at| {
        once(world, "tasks", &["Buy milk", "Pay rent"], at);
        once(world, "work", &["Report"], at);
        assert_eq!(
            task_list(world),
            ["Buy milk (1)", "Pay rent (1)", "Report (2)"],
            "{at}: the device"
        );
        let agenda = agenda_of(world);
        assert!(agenda.tasks().all(|t| t.link.is_some()), "{at}: all linked");
        assert_eq!(
            world.app.conn_state(Slot::Task).unwrap().not_synced(),
            0,
            "{at}"
        );
    });
}

fn changed_world() -> World {
    let mut world = tasks_device(
        server(),
        None,
        vec![
            task_op(1, "Buy milk", None),
            task_op(2, "Call Anna", None),
            task_op(3, "Water plants", None),
        ],
    );
    session(&mut world);
    // the device changes one, deletes one and makes one; the other user changes the third
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    common::dav::page_delete_task(&mut world, "Call Anna");
    let Op::TaskSet { task } = task_op(4, "Brand new", None) else {
        unreachable!()
    };
    let mut task = task;
    task.created = utc(&world) + 700;
    task.changed = utc(&world) + 700;
    world.commit(Op::TaskSet { task }).expect("accepted");
    world.run_for(ms(2_000));
    let name = dav(&world)
        .names("tasks")
        .into_iter()
        .find(|n| body(&world, "tasks", n).contains("Water plants"))
        .unwrap();
    let data = body(&world, "tasks", &name).replace("Water plants", "Water the plants");
    dav_mut(&mut world).put("tasks", &name, &data);
    dav_mut(&mut world).forget_requests();
    world.run_for(nota_core::params::P_TX_JOIN_COOLDOWN);
    world
}

#[test]
fn a_normal_turn_with_an_update_a_delete_and_a_create_survives_a_lost_answer_at_any_request() {
    let _ = EDITED;
    sweep(changed_world, |world, at| {
        once(
            world,
            "tasks",
            &["Brand new", "Buy oat milk", "Water the plants"],
            at,
        );
        assert_eq!(
            task_list(world),
            ["Brand new (1)", "Buy oat milk (1)", "Water the plants (1)"],
            "{at}: the device"
        );
        assert_eq!(
            world.app.conn_state(Slot::Task).unwrap().not_synced(),
            0,
            "{at}"
        );
    });
}

#[test]
fn a_create_is_a_put_that_may_not_replace_and_a_second_one_finds_the_first() {
    let mut world = tasks_device(server(), Some(SYNCED), vec![task_op(1, "Buy milk", None)]);
    dav_mut(&mut world).script(Target::Verb(Verb::Put), [Fault::Lost]);
    session(&mut world);
    let puts = dav(&world).of(Verb::Put);
    assert!(puts.len() >= 2, "the lost one is sent again");
    for put in &puts {
        assert_eq!(
            put.header(HeaderName::IfNoneMatch),
            Some("*"),
            "a create never replaces"
        );
    }
    assert_eq!(puts[0].status, None, "the first answer was lost");
    assert_eq!(puts[1].status, Some(412), "the object is there");
    assert_eq!(summaries(&world, "tasks"), ["Buy milk"], "once");
    let link = task_named(&world, "Buy milk")
        .unwrap()
        .link
        .expect("and linked by the read");
    assert_eq!(agenda_of(&world).text(link.id), "n3f9a1c22t1");
}

#[test]
fn a_delete_whose_answer_is_lost_is_done_when_the_object_is_not_there() {
    let mut world = milk_world();
    common::dav::page_delete_task(&mut world, "Buy milk");
    dav_mut(&mut world).script(Target::Verb(Verb::Delete), [Fault::Lost]);
    again(&mut world);
    let deletes = dav(&world).of(Verb::Delete);
    assert_eq!(deletes.len(), 2, "sent again");
    assert!(dav(&world).names("tasks").is_empty());
    assert!(
        deletes[0].header(HeaderName::IfMatch).is_some(),
        "with the version it was linked at"
    );
    let _ = (Verb::Get, p_tries());
}

fn p_tries() -> u32 {
    P_CONN_TRIES
}

#[test]
fn a_put_refused_with_a_412_leaves_the_device_to_try_again_and_the_server_as_it_was() {
    let mut world = milk_world();
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    dav_mut(&mut world).script(Target::Verb(Verb::Put), [Fault::Status(412)]);
    again(&mut world);
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy milk"],
        "nothing was written over what the check refused"
    );
    assert_eq!(
        world.app.conn_state(Slot::Task).unwrap().not_synced(),
        1,
        "noted as not synced"
    );
    again(&mut world);
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy oat milk"],
        "and the next session sends it"
    );
    assert_eq!(world.app.conn_state(Slot::Task).unwrap().not_synced(), 0);
}

// --- a power cut after every event of the session ---------------------------------------------------------------------------

fn cut_everywhere(make: impl Fn() -> World, check: impl Fn(&World, usize)) {
    let (steps, first, last) = span_of_phase(make());
    assert!(
        last > first,
        "the conversation ran: {first}..{last} of {steps}"
    );
    let mut cuts = 0;
    for k in first.saturating_sub(3)..=(last + 12).min(steps) {
        let Some(back) = cut_and_run_again(make(), k) else {
            break;
        };
        check(&back, k);
        assert_eq!(back.tls.beside_conn(), 0, "cut {k}");
        cuts += 1;
    }
    assert!(cuts > 15, "{cuts} cuts");
}

#[test]
fn a_power_cut_at_every_event_of_a_caldav_first_sync_loses_nothing_and_doubles_nothing() {
    let make = || {
        let mut server = server();
        server.put("tasks", "rent.ics", &sample_todo("rent", "Pay rent"));
        tasks_device(
            server,
            None,
            vec![task_op(1, "Buy milk", None), task_in_op(2, "Report", 2)],
        )
    };
    cut_everywhere(make, |world, k| {
        once(
            world,
            "tasks",
            &["Buy milk", "Pay rent"],
            &format!("cut {k}"),
        );
        once(world, "work", &["Report"], &format!("cut {k}"));
        assert_eq!(
            task_list(world),
            ["Buy milk (1)", "Pay rent (1)", "Report (2)"],
            "cut {k}"
        );
        assert!(
            agenda_of(world).tasks().all(|t| t.link.is_some()),
            "cut {k}"
        );
    });
}

#[test]
fn a_power_cut_at_every_event_of_applying_a_caldav_read_loses_nothing_and_doubles_nothing() {
    let make = || {
        let mut server = server();
        for n in 0..45 {
            let day = nota_core::date::CivilDate::new(2025, 10, 7)
                .and_then(|d| d.add_days(n % 80))
                .unwrap();
            let start = format!(
                "{:04}{:02}{:02}T080000Z",
                day.year(),
                day.month(),
                day.day()
            );
            server.put(
                "cal",
                &format!("e{n}.ics"),
                &sample_event(&format!("u{n}"), &format!("Event {n:04}"), &start),
            );
        }
        event_device(server, vec![])
    };
    cut_everywhere(make, |world, k| {
        let agenda = agenda_of(world);
        let mut titles: Vec<&str> = agenda.events().map(|e| agenda.text(e.title)).collect();
        assert_eq!(titles.len(), 45, "cut {k}");
        titles.sort_unstable();
        titles.dedup();
        assert_eq!(titles.len(), 45, "cut {k}: none twice");
        assert!(agenda.events().all(|e| e.link.is_some()), "cut {k}");
    });
}

// --- when a session starts ------------------------------------------------------------------------

use common::org::MONDAY;
use common::outlet::web_on_home;
use common::starts;
use nota_core::time::UnixSecs;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::home;
use nota_storage::Persistence;

const HOUR: i64 = 3_600;

/// A synced Tasks row whose read the RTC memory dates `ago` seconds before the scenarios' Monday morning.
fn synced(ago: i64) -> World {
    let mut world = milk_world();
    world.conn_read = [None, Some(UnixSecs::new(MONDAY - ago))];
    world
}

/// The wake `after` seconds into Monday (A held to the chord): the RTC memory, the card and the server are carried over.
fn woken(world: &World, after: i64) -> World {
    let mut next = world.wake(Persistence::Synced);
    next.utc_at_boot = Some(UnixSecs::new(MONDAY + after));
    next.net.in_range = vec![home()];
    next.start();
    next
}

fn reads(world: &World) -> usize {
    dav(world)
        .of(Verb::Report)
        .iter()
        .filter(|r| r.report() == Some(Report::SyncCollection))
        .count()
}

#[test]
fn a_button_wake_with_a_stale_read_starts_a_session_that_reads_and_a_fresh_one_does_not() {
    let asleep = synced(5 * HOUR);
    let before = reads(&asleep);
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 1, "a session for the stale read");
    assert!(reads(&next) > before, "and it read");
    let at = next.conn_read[1].expect("the RTC memory has the read time");
    assert!(at.get() >= MONDAY + 60, "{at:?}");
    assert_eq!(next.tls.now(), 0);

    let done = reads(&next);
    let mut second = woken(&next, 300);
    second.run_for(ms(300_000));
    assert_eq!(starts(&second), 0, "the read is fresh and nothing waits");
    assert_eq!(reads(&second), done, "no request at all");
}

#[test]
fn a_change_waiting_starts_a_session_at_a_wake_with_a_fresh_read() {
    let mut asleep = synced(60);
    let task = task_named(&asleep, "Buy milk").unwrap();
    asleep.request(WebEvent::Edit {
        ticket: Ticket::new(3),
        edit: Box::new(nota_core::agenda::edit::Edit::TaskDone {
            id: task.id,
            seen: task.changed,
            done: true,
        }),
    });
    asleep.run_for(ms(3_000));
    let mut next = woken(&asleep, 120);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 1);
    assert!(body(&next, "tasks", &dav(&next).names("tasks").remove(0)).contains("STATUS:COMPLETED"));
}

#[test]
fn a_connection_with_a_problem_makes_no_session() {
    let mut asleep = synced(5 * HOUR);
    asleep.dav.as_mut().unwrap().refuse_login(true);
    again(&mut asleep);
    assert!(asleep.app.conn_state(Slot::Task).unwrap().problem.is_some());
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 0);
}

fn on_the_page() -> World {
    let mut world = synced(HOUR);
    world.net.in_range = vec![home()];
    web_on_home(&mut world);
    world.run_for(ms(30_000));
    world
}

#[test]
fn web_mode_reads_once_at_its_start_none_by_timer_and_again_on_sync_now() {
    let base = synced(HOUR);
    let (before, sessions) = (reads(&base), starts(&base));
    let mut world = on_the_page();
    let started = reads(&world);
    assert!(started > before, "a read at the start");
    assert_eq!(starts(&world), sessions, "on web mode's own station");
    world.run_for(ms(240_000));
    assert_eq!(
        reads(&world),
        started,
        "no timer reads while the page is open"
    );

    world.request(WebEvent::ConnSyncNow {
        ticket: Ticket::new(7),
    });
    world.run_for(ms(30_000));
    assert!(reads(&world) > started, "Sync now reads");
    assert_eq!(world.reply_to(Ticket::new(7)), Some(WebReply::Saved));
}

#[test]
fn a_change_made_in_web_mode_goes_out_after_the_delay() {
    let mut world = on_the_page();
    let (puts, sessions) = (count(&world, Verb::Put), starts(&world));
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    world.run_for(ms(nota_core::params::P_CONN_WEB_DELAY.get() + 5_000));
    assert!(count(&world, Verb::Put) > puts, "pushed after the delay");
    assert_eq!(summaries(&world, "tasks"), ["Buy oat milk"]);
    assert_eq!(starts(&world), sessions);
}

#[test]
fn a_create_whose_session_died_is_linked_by_its_key_even_when_the_task_was_renamed_meanwhile() {
    let mut world = tasks_device(server(), None, vec![task_op(1, "Buy milk", None)]);
    // the two reads of a first sync, then the create, whose answer is lost, and the power is gone
    dav_mut(&mut world).script(Target::Any, [Fault::Ok, Fault::Ok, Fault::Lost]);
    dav_mut(&mut world).set_down(Fault::Fail(NetKind::Timeout));
    session(&mut world);
    assert_eq!(dav(&world).names("tasks").len(), 1, "the server made it");
    assert!(
        task_named(&world, "Buy milk").unwrap().link.is_none(),
        "the device never heard"
    );
    dav_mut(&mut world).set_up();
    edit_task(&mut world, "Buy milk", |row| {
        row.body.title = "Buy oat milk".to_owned()
    });
    again(&mut world);
    again(&mut world);
    assert_eq!(
        task_list(&world),
        ["Buy oat milk (1)"],
        "one task, linked to the object"
    );
    assert_eq!(
        summaries(&world, "tasks"),
        ["Buy oat milk"],
        "and one object"
    );
}
