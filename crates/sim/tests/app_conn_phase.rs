// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The connectors' phase in the session, end to end in virtual time: the real `App`, the sim's store and `tx`
//! (`world/conn.rs`) and the generic `FakeRemote`.

mod common;

use common::conn::{
    device, device_with, epoch, fields, linked, remote_titles, session, state, stored, titles,
    EDITED, SYNCED,
};
use common::org::{agenda_of, task_named, task_op};
use nota_core::agenda::model::TaskId;
use nota_core::connect::push;
use nota_core::connect::{Kind, Reason, Slot, Subject};
use nota_core::outlet::undo::What;
use nota_core::time::UnixSecs;
use nota_sim::connect::{Call, Said};
use nota_sim::World;

fn tasks(ops: Vec<nota_core::agenda::journal::Op>, kind: Kind, read: Option<i64>) -> World {
    device(ops, [None, Some((kind, Some(state(kind, read))))])
}

fn link_of(world: &World, title: &str) -> Option<(String, String)> {
    let agenda = agenda_of(world);
    let link = task_named(world, title)?.link?;
    Some((
        agenda.text(link.id).to_owned(),
        agenda.text(link.version).to_owned(),
    ))
}

#[test]
fn a_first_sync_reads_then_sends_and_links() {
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None), task_op(2, "Call Anna", None)],
        Kind::CalDav,
        None,
    );
    world.remotes[1].add(fields("Pay rent"));
    session(&mut world);
    assert_eq!(titles(&world), ["Buy milk", "Call Anna", "Pay rent"]);
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Buy milk", "Call Anna", "Pay rent"]
    );
    assert_eq!(
        world.remotes[1].applied().len(),
        2,
        "two creates, once each"
    );
    for title in ["Buy milk", "Call Anna", "Pay rent"] {
        assert!(link_of(&world, title).is_some(), "{title} is linked");
    }
    let stored = stored(&mut world, Slot::Task, Kind::CalDav).expect("a state");
    assert!(stored.last_read().is_some(), "the read time is recorded");
    assert_eq!(world.tls.peak(), 1, "one client at a time");
    assert_eq!(world.tls.beside_conn(), 0);
    assert_eq!(world.tls.now(), 0, "and none left");
}

#[test]
fn a_normal_turn_sends_first_and_reads_after() {
    let mut world = tasks(
        vec![
            linked(1, "Water plants", "r1", "v1", EDITED),
            linked(2, "Old news", "r2", "v1", SYNCED - 10),
            task_op(3, "Brand new", None),
        ],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].add(fields("Water plants"));
    world.remotes[1].add(fields("Old news"));
    world.remotes[1].add(fields("From the other side"));
    session(&mut world);
    let calls: Vec<_> = world.remotes[1]
        .requests()
        .iter()
        .map(|s| s.order.call())
        .collect();
    assert_eq!(calls[0], nota_sim::connect::Call::Push, "{calls:?}");
    assert!(calls.contains(&nota_sim::connect::Call::Read));
    assert!(remote_titles(&world, Slot::Task).contains(&"Brand new".to_owned()));
    assert!(titles(&world).contains(&"From the other side".to_owned()));
}

#[test]
fn the_later_change_wins_on_both_sides_and_the_outlet_hears_of_it() {
    let mut world = device_with(
        vec![linked(1, "Call Anna at ten", "r1", "v1", EDITED)],
        [
            None,
            Some((Kind::CalDav, Some(state(Kind::CalDav, Some(SYNCED))))),
        ],
        true,
    );
    let id = world.remotes[1].add(fields("Call Anna")).id;
    world.remotes[1].set_utc(UnixSecs::new(EDITED + 300));
    world.remotes[1].edit(&id, |f| f.title = "Call Anna at eleven".to_owned());
    session(&mut world);
    assert_eq!(
        titles(&world),
        ["Call Anna at eleven"],
        "the other side's version on the device"
    );
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Call Anna at eleven"],
        "and still there"
    );
    let changes = world.app.outlet_changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].what, What::Changed);
    assert!(!changes[0].lost);
    let sent = common::outlet::deliveries(&world);
    assert!(
        sent.iter().any(|r| r.contains("\"source\":\"connector\"")),
        "an outlet event with source connector in the same session"
    );
}

// --- a power cut at every step ---------------------------------------------------------------------------------

/// Cuts the power after each event of the connector's conversation (and a little around it), starts again and runs one more
/// session, and says that the end state is the one of an uncut run.
fn nothing_lost_nothing_doubled(make: impl Fn() -> World, check: impl Fn(&mut World, usize)) {
    let (steps, first, last) = common::conn::span_of_phase(make());
    assert!(
        last > first,
        "the conversation ran: {first}..{last} of {steps}"
    );
    let mut cuts = 0;
    for k in first.saturating_sub(3)..=(last + 12).min(steps) {
        let Some(mut back) = common::conn::cut_and_run_again(make(), k) else {
            break;
        };
        check(&mut back, k);
        assert_eq!(
            back.tls.beside_conn(),
            0,
            "cut {k}: no second TLS client beside the connection"
        );
        cuts += 1;
    }
    assert!(cuts > 20, "{cuts} cuts");
}

fn first_sync_world() -> World {
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None), task_op(2, "Call Anna", None)],
        Kind::CalDav,
        None,
    );
    world.remotes[1].add(fields("Pay rent"));
    world
}

#[test]
fn a_cut_at_every_step_of_a_first_sync_loses_nothing_and_doubles_nothing() {
    nothing_lost_nothing_doubled(first_sync_world, |back, k| {
        assert_eq!(
            titles(back),
            ["Buy milk", "Call Anna", "Pay rent"],
            "cut {k}"
        );
        assert_eq!(
            remote_titles(back, Slot::Task),
            ["Buy milk", "Call Anna", "Pay rent"],
            "cut {k}"
        );
        let creates = back.remotes[1].applied().len();
        assert_eq!(
            creates, 2,
            "cut {k}: each of the two creates went through once"
        );
        for title in ["Buy milk", "Call Anna", "Pay rent"] {
            assert!(link_of(back, title).is_some(), "cut {k}: {title} is linked");
        }
    });
}

#[test]
fn a_create_whose_answer_is_lost_is_found_again_by_its_key() {
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].script(Call::Push, [Said::Dropped]);
    session(&mut world);
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Buy milk"],
        "once on the other side"
    );
    assert_eq!(titles(&world), ["Buy milk"], "once on the device");
    assert_eq!(world.remotes[1].applied().len(), 1);
    assert!(
        link_of(&world, "Buy milk").is_some(),
        "found again by its key and linked"
    );
    let pushes = world.remotes[1].pushes().len();
    assert_eq!(
        pushes, 2,
        "the answer was lost, the create went again and was refused"
    );
}

#[test]
fn a_problem_stops_the_connection_and_a_try_again_does_not() {
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].set_down(Some(Said::Problem(nota_core::connect::Problem::Password)));
    session(&mut world);
    let state = stored(&mut world, Slot::Task, Kind::CalDav).expect("a state");
    assert!(state.is_stopped(), "the problem is stored");
    let asked = world.remotes[1].requests().len();
    assert_eq!(asked, 1, "one request, then the connection stops");
    session(&mut world);
    assert_eq!(
        world.remotes[1].requests().len(),
        asked,
        "a stopped connection makes no request"
    );

    let mut other = tasks(
        vec![task_op(1, "Buy milk", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    other.remotes[1].set_down(Some(Said::TryAgain));
    session(&mut other);
    let state = stored(&mut other, Slot::Task, Kind::CalDav).expect("a state");
    assert!(!state.is_stopped());
    assert_eq!(
        state.last_read(),
        Some(UnixSecs::new(SYNCED)),
        "a failed read is no read"
    );
    assert!(other.remotes[1].requests().len() <= 3, "P_CONN_TRIES");
}

#[test]
fn a_refused_item_is_noted_and_not_sent_again_in_the_turn() {
    let mut world = tasks(
        vec![task_op(1, "Fine", None), task_op(2, "Refused", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].reject(
        &push::create_key(epoch(), Subject::Task(TaskId::new(2).unwrap())),
        Reason::TooLong,
    );
    session(&mut world);
    assert_eq!(remote_titles(&world, Slot::Task), ["Fine"]);
    let state = stored(&mut world, Slot::Task, Kind::CalDav).expect("a state");
    assert_eq!(state.not_synced(), 1);
    assert_eq!(state.refused[0].item, "t2");
    assert_eq!(world.remotes[1].pushes().len(), 1, "once");
    assert!(
        state.last_read().is_some_and(|at| at.get() > SYNCED),
        "the read goes on"
    );
}

fn mixed_world() -> World {
    use nota_core::agenda::journal::Op;
    let mut world = tasks(
        vec![
            linked(1, "Water plants today", "r1", "v1", EDITED),
            linked(2, "Read the paper", "r2", "v2", SYNCED - 5),
            linked(3, "Old errand", "r3", "v3", SYNCED - 5),
            task_op(4, "Brand new", None),
            Op::TaskDelete { id: 3 },
        ],
        Kind::CalDav,
        Some(SYNCED),
    );
    let remote = &mut world.remotes[1];
    remote.add(fields("Water plants"));
    remote.add(fields("Read the paper"));
    remote.add(fields("Old errand"));
    remote.set_utc(UnixSecs::new(EDITED + 600));
    remote.edit("r2", |f| f.title = "Read the paper and the post".to_owned());
    remote.add(fields("From the other side"));
    world
}

fn converged(back: &World, k: usize) {
    let want = [
        "Brand new",
        "From the other side",
        "Read the paper and the post",
        "Water plants today",
    ];
    assert_eq!(titles(back), want, "cut {k}");
    assert_eq!(remote_titles(back, Slot::Task), want, "cut {k}");
    for title in want {
        assert!(link_of(back, title).is_some(), "cut {k}: {title} is linked");
    }
    let state = back.app.conn_state(Slot::Task).expect("a state");
    assert_eq!(state.not_synced(), 0, "cut {k}");
}

#[test]
fn a_normal_turn_sends_creates_updates_and_deletes_and_reads_the_rest() {
    let mut world = mixed_world();
    session(&mut world);
    converged(&world, 0);
    let applied = world.remotes[1].applied().len();
    assert_eq!(applied, 3, "an update, a delete and a create");
    assert_eq!(world.tls.peak(), 1);
}

#[test]
fn a_cut_at_every_step_of_a_normal_turn_loses_nothing_and_doubles_nothing() {
    nothing_lost_nothing_doubled(mixed_world, |back, k| {
        converged(back, k);
        assert_eq!(
            back.remotes[1].applied().len(),
            3,
            "cut {k}: each put went through once"
        );
    });
}

#[test]
fn a_thousand_events_come_over_sessions_and_none_is_half_applied() {
    use common::conn::{event_in, event_titles};
    use nota_core::params::P_CONN_APPLY_MAX;
    let mut world = device(
        vec![],
        [Some((Kind::CalDav, Some(state(Kind::CalDav, None)))), None],
    );
    for n in 0..1_000 {
        world.remotes[0].add(event_in(n));
    }
    let mut have = 0;
    let mut sessions = 0;
    while have < 1_000 && sessions < 12 {
        session(&mut world);
        sessions += 1;
        let agenda = agenda_of(&world);
        let mut titles = event_titles(&world);
        for event in agenda.events() {
            assert!(
                !event.is_undated(),
                "a whole event: {}",
                agenda.text(event.title)
            );
            let link = event.link.expect("a linked event");
            let id = agenda.text(link.id);
            let remote = world.remotes[0].fields(id).expect("on the other side");
            assert_eq!(
                agenda.text(event.title),
                remote.title,
                "the other side's version, whole"
            );
        }
        let now = titles.len();
        titles.dedup();
        assert_eq!(titles.len(), now, "nothing twice");
        assert!(
            now >= have && now <= have + P_CONN_APPLY_MAX,
            "{have} -> {now} in one session"
        );
        have = now;
    }
    assert_eq!(have, 1_000, "after {sessions} sessions");
    let undo = world
        .card()
        .contents(nota_core::card_path!("OUT/UNDO.JSL"))
        .expect("the change history");
    let lines = undo.iter().filter(|b| **b == b'\n').count();
    assert!(
        lines <= nota_core::params::K_OUT_UNDO && undo.len() <= 256 * 1024,
        "{lines} lines, {} B",
        undo.len()
    );
    assert!(
        sessions >= 1_000 / P_CONN_APPLY_MAX,
        "spread over sessions: {sessions}"
    );
    assert_eq!(world.tls.peak(), 1);
}

fn calendar_world() -> World {
    use common::conn::event_in;
    let mut world = device(
        vec![],
        [Some((Kind::CalDav, Some(state(Kind::CalDav, None)))), None],
    );
    for n in 0..45 {
        world.remotes[0].add(event_in(n));
    }
    world
}

#[test]
fn a_cut_at_every_step_of_applying_a_read_loses_nothing_and_doubles_nothing() {
    use common::conn::event_titles;
    nothing_lost_nothing_doubled(calendar_world, |back, k| {
        let titles = event_titles(back);
        assert_eq!(titles.len(), 45, "cut {k}");
        let mut once = titles.clone();
        once.dedup();
        assert_eq!(once.len(), 45, "cut {k}: nothing twice");
        let agenda = agenda_of(back);
        assert!(
            agenda.events().all(|e| e.link.is_some()),
            "cut {k}: every event is linked"
        );
        let state = back.app.conn_state(Slot::Cal).expect("a state");
        assert!(state.last_read().is_some(), "cut {k}");
    });
}

// --- a kind that reads each list on its own: a task moved to another list --------------------------------------------

#[cfg(feature = "google-connector")]
fn moved_world() -> World {
    use nota_core::agenda::journal::{LinkSetRow, Op, SubjectRow};
    use nota_core::connect::ListChoice;
    let mut st = state(Kind::Google, Some(SYNCED));
    st.lists = vec![
        ListChoice {
            id: "l1".to_owned(),
            name: "Tasks".to_owned(),
            project: 1,
            default: true,
            cursor: None,
        },
        ListChoice {
            id: "l2".to_owned(),
            name: "Work".to_owned(),
            project: 2,
            default: false,
            cursor: None,
        },
    ];
    let list = |project, id: &str| LinkSetRow {
        subject: SubjectRow::Project(project),
        id: id.to_owned(),
        v: String::new(),
        ds: SYNCED,
        h: String::new(),
        o: String::new(),
    };
    let ops = vec![
        common::org::project_op(2, "Work"),
        Op::LinkSet {
            c: Slot::Task.number(),
            e: epoch(),
            rows: vec![list(1, "l1"), list(2, "l2")],
        },
        linked(1, "Report", "r1", "v1", SYNCED - 5),
    ];
    let mut world = device(ops, [None, Some((Kind::Google, Some(st)))]);
    let remote = &mut world.remotes[1];
    assert_eq!(remote.add_list("Tasks"), "l1");
    assert_eq!(remote.add_list("Work"), "l2");
    let mut report = fields("Report");
    report.list = Some("l1".to_owned());
    remote.add(report);
    remote.move_item("r1", "l2").expect("moved");
    world
}

#[cfg(feature = "google-connector")]
fn moved(back: &World, k: usize) {
    assert_eq!(titles(back), ["Report"], "cut {k}: once");
    let task = task_named(back, "Report").expect("the task");
    assert_eq!(task.body.project.get(), 2, "cut {k}: in Work");
    let agenda = agenda_of(back);
    let link = task.link.expect("linked");
    assert_eq!(agenda.text(link.id), "r2", "cut {k}: to the new item");
}

#[cfg(feature = "google-connector")]
#[test]
fn a_task_moved_to_another_list_is_the_same_task_on_the_device() {
    let mut world = moved_world();
    session(&mut world);
    moved(&world, 0);
    let reads: Vec<_> = world.remotes[1]
        .reads()
        .iter()
        .map(|s| format!("{:?}", s.order))
        .collect();
    assert_eq!(reads.len(), 2, "one read per chosen list: {reads:?}");
    let changes = world.app.outlet_changes();
    assert!(
        changes.iter().any(|c| c.what == What::Changed),
        "the move is in the history: {changes:?}"
    );
}

#[cfg(feature = "google-connector")]
#[test]
fn a_cut_at_every_step_of_a_move_loses_nothing_and_doubles_nothing() {
    nothing_lost_nothing_doubled(moved_world, |back, k| moved(back, k));
}

// --- the rest of the plan's rules ---------------------------------------------------------------------------------

#[test]
fn the_undo_brings_the_device_version_back_and_it_goes_out_again() {
    use nota_core::web::{Ticket, WebEvent, WebReply};
    let mut world = tasks(
        vec![linked(1, "Call Anna at ten", "r1", "v1", EDITED)],
        Kind::CalDav,
        Some(SYNCED),
    );
    let id = world.remotes[1].add(fields("Call Anna")).id;
    world.remotes[1].set_utc(UnixSecs::new(EDITED + 300));
    world.remotes[1].edit(&id, |f| f.title = "Call Anna at eleven".to_owned());
    session(&mut world);
    let n = world.app.outlet_changes()[0].n;
    let ticket = Ticket::new(900);
    world.request(WebEvent::OutletUndo {
        ticket,
        n,
        anyway: false,
    });
    world.run_for(nota_sim::ms(3_000));
    assert_eq!(world.reply_to(ticket), Some(WebReply::Saved));
    assert_eq!(
        titles(&world),
        ["Call Anna at ten"],
        "the device's version is back"
    );
    session(&mut world);
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Call Anna at ten"],
        "and it went to the other side"
    );
}

#[test]
fn a_device_without_connections_asks_for_nothing() {
    use nota_core::app::Effect;
    let mut world = device(vec![task_op(1, "Buy milk", None)], [None, None]);
    session(&mut world);
    let asked = world.asked();
    assert!(
        !asked.iter().any(|e| format!("{e:?}").contains("Conn")),
        "no order, no card access for a connection"
    );
    assert!(!asked.iter().any(|e| matches!(
        e,
        Effect::Tx(nota_core::transcribe::session::TxCmd::Conn(_))
    )));
}

#[test]
fn a_remote_delete_is_followed_and_a_device_delete_goes_out() {
    use nota_core::agenda::journal::Op;
    let mut world = tasks(
        vec![
            linked(1, "Gone remotely", "r1", "v1", SYNCED - 5),
            linked(2, "Deleted here", "r2", "v2", SYNCED - 5),
            Op::TaskDelete { id: 2 },
        ],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].add(fields("Gone remotely"));
    world.remotes[1].add(fields("Deleted here"));
    world.remotes[1].remove("r1");
    session(&mut world);
    assert!(titles(&world).is_empty(), "{:?}", titles(&world));
    assert!(
        remote_titles(&world, Slot::Task).is_empty(),
        "{:?}",
        remote_titles(&world, Slot::Task)
    );
    let changes = world.app.outlet_changes();
    assert!(
        changes.iter().any(|c| c.what == What::Deleted),
        "the follow-up has its line: {changes:?}"
    );
    assert_eq!(
        agenda_of(&world).gone().len(),
        0,
        "the tombstone is confirmed"
    );
}

#[test]
fn a_project_gets_its_list_and_then_its_tasks_go_there() {
    let mut world = tasks(
        vec![
            common::org::project_op(2, "Errands"),
            common::org::task_in_op(1, "Buy stamps", 2),
        ],
        Kind::CalDav,
        Some(SYNCED),
    );
    session(&mut world);
    let lists = world.remotes[1].lists();
    assert_eq!(lists.len(), 1, "one list was made for the project");
    assert_eq!(lists[0].name, "Errands");
    let id = lists[0].id.clone();
    assert_eq!(
        world.remotes[1].items_in(&id).len(),
        1,
        "and the task is in it"
    );
    let state = world.app.conn_state(Slot::Task).expect("a state");
    assert!(
        state.lists.iter().any(|l| l.id == id && l.project == 2),
        "the choice was added"
    );
    let agenda = agenda_of(&world);
    assert!(agenda
        .project(nota_core::agenda::model::ProjectId::new(2).unwrap())
        .unwrap()
        .link
        .is_some());
}

#[test]
fn both_rows_take_their_turns_one_after_the_other_with_one_client() {
    use common::conn::event_in;
    let mut world = device(
        vec![task_op(1, "Buy milk", None)],
        [
            Some((Kind::CalDav, Some(state(Kind::CalDav, None)))),
            Some((Kind::CalDav, Some(state(Kind::CalDav, None)))),
        ],
    );
    world.remotes[0].add(event_in(0));
    session(&mut world);
    assert_eq!(world.remotes[0].reads().len(), 1);
    assert_eq!(remote_titles(&world, Slot::Task), ["Buy milk"]);
    assert_eq!(common::conn::event_titles(&world), ["Event 0000"]);
    assert_eq!(world.tls.peak(), 1);
    assert_eq!(world.tls.beside_conn(), 0);
}

#[test]
fn a_calendar_that_did_not_fit_is_read_again_from_the_start() {
    let mut st = state(Kind::CalDav, Some(SYNCED));
    st.full = 3;
    st.cursor = Some(nota_core::connect::ReadCursor {
        token: Some("c1".to_owned()),
        page: None,
        since: None,
    });
    let mut world = device(vec![], [Some((Kind::CalDav, Some(st))), None]);
    world.remotes[0].add(common::conn::event_in(0));
    session(&mut world);
    let ask = format!("{:?}", world.remotes[0].reads()[0].order);
    assert!(
        ask.contains("cursor: None"),
        "while items were refused as full the next read starts over: {ask}"
    );
    let state = world.app.conn_state(Slot::Cal).expect("a state");
    assert_eq!(state.full, 0, "and the count starts over");
    assert!(state.window.is_some(), "the read's window is kept");
}

#[test]
fn the_reminder_switches_follow_the_settings_at_boot_and_when_a_row_changes() {
    let mut world = device(vec![], [None, None]);
    assert!(!world.app.remind().on(Slot::Task) && !world.app.remind().on(Slot::Cal));
    let mut on = common::conn::settings(Kind::CalDav);
    on.remind = true;
    world.set_connection(Slot::Task, Some(on.clone()));
    assert!(
        world.app.remind().on(Slot::Task),
        "the switch of the Tasks row"
    );
    assert!(!world.app.remind().on(Slot::Cal));
    let back = world.reboot(nota_storage::Persistence::Synced);
    let mut back = back;
    back.start();
    back.run_for(nota_sim::ms(2_000));
    assert!(
        back.app.remind().on(Slot::Task),
        "kept over a boot, as the NVS keeps it"
    );
    on.remind = false;
    back.set_connection(Slot::Task, Some(on));
    assert!(
        !back.app.remind().on(Slot::Task),
        "and off again when the switch flips"
    );
    back.set_connection(Slot::Task, None);
    assert!(back.app.connection(Slot::Task).is_none());
}

#[test]
fn the_connectors_client_is_never_open_beside_the_organisers_or_the_outlets() {
    use common::outlet::{form, script_memo, TOKEN};
    let mut card: nota_storage::MemVfs = nota_sim::card_with(&[]);
    common::org::seed(&mut card, vec![task_op(1, "Buy milk", None)]);
    nota_storage::conn::save(&mut card, Slot::Task, &state(Kind::CalDav, Some(SYNCED))).unwrap();
    let mut world = common::org::unstarted_zoned_device(card, common::org::MONDAY, "UTC");
    world
        .settings
        .clone()
        .with_organise(true)
        .with_outlet(&form())
        .with_outlet_token(TOKEN);
    world.conn_settings[1] = Some(common::conn::settings(Kind::CalDav));
    world.start();
    world.run_for(nota_sim::ms(3_000));
    script_memo(&mut world, 1, "Buy bread");
    common::record(&mut world, 3);
    world.run_for(nota_sim::ms(240_000));
    assert!(
        titles(&world).contains(&"Buy bread".to_owned()),
        "organised"
    );
    assert!(
        remote_titles(&world, Slot::Task).contains(&"Buy bread".to_owned()),
        "and sent"
    );
    assert_eq!(world.tls.beside_conn(), 0);
    assert_eq!(world.tls.beside_outlet(), 0);
    assert_eq!(world.tls.now(), 0);
    assert!(
        !common::outlet::deliveries(&world).is_empty(),
        "the outlet followed in the same session"
    );
}

#[test]
fn a_capture_in_web_mode_drops_the_request_in_flight_and_nothing_is_doubled() {
    use nota_core::app::Effect;
    use nota_core::transcribe::session::TxCmd;
    use nota_sim::ms;
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].think_time = ms(20_000);
    common::outlet::web_on_home(&mut world);
    // the waiting create starts the session at web mode's start; its push is out for 20 s
    for _ in 0..200 {
        if !world.remotes[1].requests().is_empty() {
            break;
        }
        world.run_for(ms(500));
    }
    assert_eq!(world.remotes[1].requests().len(), 1, "the push is out");
    let before = world.asked().len();
    common::start_recording(&mut world);
    assert!(
        world.asked()[before..]
            .iter()
            .any(|e| matches!(e, Effect::Tx(TxCmd::Hold))),
        "the request is dropped, not waited for"
    );
    assert_eq!(world.tls.now(), 0, "and its connection with it");
    world.run_for(ms(10_000));
    assert_eq!(
        world.remotes[1].requests().len(),
        1,
        "nothing is asked during the capture"
    );
    common::stop_recording(&mut world);
    world.remotes[1].think_time = ms(400);
    world.run_for(ms(240_000));
    assert_eq!(
        remote_titles(&world, Slot::Task),
        ["Buy milk"],
        "once on the other side"
    );
    assert_eq!(world.remotes[1].applied().len(), 1);
    assert!(
        link_of(&world, "Buy milk").is_some(),
        "found again by its key"
    );
    assert_eq!(world.tls.beside_conn(), 0);
}

#[test]
fn the_budget_ends_a_turn_at_a_batch_boundary_and_the_rest_comes_next_time() {
    use common::conn::event_titles;
    use nota_sim::ms;
    let mut world = calendar_world();
    world.remotes[0].think_time = ms(70_000);
    session(&mut world);
    let first = event_titles(&world).len();
    assert_eq!(
        first, 20,
        "one whole batch, then the budget (P_CONN_BUDGET) is over"
    );
    let state = world.app.conn_state(Slot::Cal).expect("a state");
    assert!(
        state.last_read().is_none(),
        "a read that did not end is no read"
    );
    assert!(state.cursor.is_some(), "but its position is kept");
    world.remotes[0].think_time = ms(400);
    session(&mut world);
    assert_eq!(event_titles(&world).len(), 45, "the rest, once each");
    let state = world.app.conn_state(Slot::Cal).expect("a state");
    assert!(state.last_read().is_some());
}

#[test]
fn a_batch_the_card_refuses_leaves_the_cursor_and_the_read_time_alone() {
    use nota_sim::ms;
    let mut world = calendar_world();
    common::conn::recorded(&mut world);
    let limit = world.now().saturating_add(ms(240_000));
    let started = |w: &World| {
        w.card()
            .contents(nota_storage::agenda::JOURNAL_PATH)
            .is_some_and(|bytes| String::from_utf8_lossy(&bytes).contains("\"src\":\"connector\""))
    };
    while !started(&world) {
        assert!(world.step(limit), "the batch began");
    }
    world.remove_card();
    world.run_for(ms(240_000));
    let state = world.app.conn_state(Slot::Cal).expect("a state");
    assert!(
        state.cursor.is_none(),
        "the position moves only after a whole batch"
    );
    assert!(state.last_read().is_none(), "and no read time is recorded");
}

#[cfg(feature = "google-connector")]
#[test]
fn a_read_that_stops_before_its_last_list_still_settles_the_deletes_it_held() {
    let mut world = moved_world();
    world.remotes[1].remove("r2");
    world.remotes[1].script(
        Call::Read,
        [Said::Ok, Said::TryAgain, Said::TryAgain, Said::TryAgain],
    );
    session(&mut world);
    assert!(
        titles(&world).is_empty(),
        "the other side's delete is followed, not given up with the failed read: {:?}",
        titles(&world)
    );
    let state = world.app.conn_state(Slot::Task).expect("a state");
    assert!(
        state.last_read().is_none_or(|at| at.get() == SYNCED),
        "and the read did not end"
    );
}

#[cfg(feature = "google-connector")]
#[test]
fn a_read_that_fails_once_is_made_again_whole_and_counts_when_it_ends() {
    use common::conn::event_titles;
    let mut world = calendar_world();
    world.remotes[0].script(Call::Read, [Said::TryAgain]);
    session(&mut world);
    assert_eq!(
        world.remotes[0].reads().len(),
        2,
        "the failed request and its retry"
    );
    assert_eq!(event_titles(&world).len(), 45, "once each");
    let state = world.app.conn_state(Slot::Cal).expect("a state");
    assert!(state.last_read().is_some(), "the read ended");

    let mut tasks = moved_world();
    tasks.remotes[1].script(Call::Read, [Said::Ok, Said::TryAgain]);
    session(&mut tasks);
    assert_eq!(
        tasks.remotes[1].reads().len(),
        3,
        "the second list is asked for again"
    );
    assert_eq!(titles(&tasks), ["Report"]);
    moved(&tasks, 0);
}

#[test]
fn a_project_renamed_on_the_device_renames_its_list() {
    use nota_core::agenda::journal::{LinkSetRow, Op, SubjectRow};
    use nota_core::connect::ListChoice;
    let mut st = state(Kind::CalDav, Some(SYNCED));
    st.lists.push(ListChoice {
        id: "l2".to_owned(),
        name: "Work".to_owned(),
        project: 2,
        default: false,
        cursor: None,
    });
    let ops = vec![
        common::org::project_op(2, "Work 2"),
        Op::LinkSet {
            c: Slot::Task.number(),
            e: epoch(),
            rows: vec![LinkSetRow {
                subject: SubjectRow::Project(2),
                id: "l2".to_owned(),
                v: String::new(),
                ds: SYNCED - 100,
                h: String::new(),
                o: String::new(),
            }],
        },
    ];
    let mut world = device(ops, [None, Some((Kind::CalDav, Some(st)))]);
    assert_eq!(world.remotes[1].add_list("Tasks"), "l1");
    assert_eq!(world.remotes[1].add_list("Work"), "l2");
    session(&mut world);
    let names: Vec<_> = world.remotes[1]
        .lists()
        .into_iter()
        .map(|l| l.name)
        .collect();
    assert_eq!(names, ["Tasks", "Work 2"], "the list follows the project");
    let state = world.app.conn_state(Slot::Task).expect("a state");
    assert!(
        state
            .lists
            .iter()
            .any(|l| l.id == "l2" && l.name == "Work 2"),
        "and the choice remembers the name"
    );
    assert_eq!(
        nota_core::connect::waiting(
            agenda_of(&world),
            state,
            world.app.connection(Slot::Task).unwrap(),
            Slot::Task
        )
        .count(),
        0,
        "nothing waits any more"
    );
}
