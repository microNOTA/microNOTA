// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! When a connector session starts, end to end in virtual time: the stale read at a button wake, the wakes and the
//! places that start none (an alarm wake, a low battery, the saver, no network, the cool-down), web mode's read at its
//! start, its short delay and **Sync now**, and the rule that no timer reads while the page is open. The real `App`,
//! the sim's store and `tx` (`world/conn.rs`) and the generic `FakeRemote`.

mod common;

use common::conn::{device, fields, linked, state, SYNCED};
use common::org::{reminded, reminder_utc, task_named, task_op, MONDAY};
use common::outlet::web_on_home;
use common::starts;
use nota_core::agenda::edit::Edit;
use nota_core::agenda::journal::Op;
use nota_core::app::Effect;
use nota_core::connect::Kind;
use nota_core::params::{P_CONN_STALE, P_CONN_WEB_DELAY, P_REMIND_LATE, P_SLEEP_LIST};
use nota_core::time::{Millis, UnixSecs};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{home, ms, Radio, World};
use nota_storage::Persistence;

const HOUR: i64 = 3_600;

const TITLES: [&str; 4] = ["Water plants", "Call Anna", "Buy stamps", "Pay rent"];

/// A device with a Tasks row on CalDAV whose state says it was read at `SYNCED`; the RTC memory says `rtc`; `ops` in the
/// agenda; the other side holds the four tasks of [`quiet`]. Started, settled.
fn tasks(ops: Vec<Op>, rtc: Option<i64>) -> World {
    let mut world = device(
        ops,
        [
            None,
            Some((Kind::CalDav, Some(state(Kind::CalDav, Some(SYNCED))))),
        ],
    );
    for title in TITLES {
        world.remotes[1].add(fields(title));
    }
    world.conn_read = [None, rtc.map(UnixSecs::new)];
    world
}

/// Nothing waits: four tasks, linked and unchanged since the last read.
fn quiet() -> Vec<Op> {
    (1..)
        .zip(TITLES)
        .map(|(n, title)| linked(n, title, &format!("r{n}"), "v1", SYNCED - 10))
        .collect()
}

/// The page marks task `n` done: a change on the device to an item the connection holds.
fn finish(world: &mut World, n: u32) {
    let task = task_named(world, TITLES[n as usize - 1]).expect("the task");
    world.request(WebEvent::Edit {
        ticket: Ticket::new(100 + n),
        edit: Box::new(Edit::TaskDone {
            id: task.id,
            seen: task.changed,
            done: true,
        }),
    });
}

/// The wake `after` seconds later (A held to the chord): the RTC memory and the card are carried over.
fn woken(world: &World, after: i64) -> World {
    let mut next = world.wake(Persistence::Synced);
    next.utc_at_boot = Some(UnixSecs::new(MONDAY + after));
    next.net.in_range = vec![home()];
    next.start();
    next
}

fn reads(world: &World) -> usize {
    world.remotes[1].reads().len()
}

fn asked_to_read(world: &World) -> usize {
    world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::ConnRead(..)))
        .count()
}

// --- the stale read at a button wake ----------------------------------------------------------------------

#[test]
fn a_button_wake_with_a_stale_read_starts_a_session_that_reads_and_records_the_time() {
    let asleep = tasks(quiet(), Some(MONDAY - 5 * HOUR));
    let before = reads(&asleep);
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 1, "a session for the stale read");
    assert!(reads(&next) > before, "and it read");
    let at = next.conn_read[1].expect("the RTC memory has the read time");
    assert!(at.get() >= MONDAY + 60, "{at:?}");
    assert_eq!(asked_to_read(&next), 1);
    assert_eq!(next.net.radio(), Radio::Off, "Wi-Fi is off afterwards");
    assert_eq!(next.tls.now(), 0);
}

#[test]
fn a_second_button_wake_right_after_starts_no_session() {
    let asleep = tasks(quiet(), Some(MONDAY - 5 * HOUR));
    let mut first = woken(&asleep, 60);
    first.run_for(ms(120_000));
    let done = reads(&first);

    let mut second = woken(&first, 300);
    second.run_for(ms(300_000));
    assert_eq!(starts(&second), 0, "the read is fresh and nothing waits");
    assert_eq!(second.net.radio(), Radio::Off);
    assert_eq!(reads(&second), done, "no request at all");
}

#[test]
fn a_read_just_under_the_stale_age_is_fresh_and_one_at_it_is_stale() {
    let secs = i64::try_from(P_CONN_STALE.get() / 1000).expect("seconds");
    let fresh = tasks(quiet(), Some(MONDAY + 60 - (secs - 1)));
    let mut next = woken(&fresh, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 0, "P_CONN_STALE less a second");

    let stale = tasks(quiet(), Some(MONDAY + 60 - secs));
    let mut next = woken(&stale, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 1, "P_CONN_STALE exactly");
}

#[test]
fn a_developer_builds_shorter_stale_time_applies_and_a_longer_one_does_not() {
    let wake = |stale: Millis, read_ago: i64| {
        let asleep = tasks(quiet(), Some(MONDAY + 60 - read_ago));
        let mut next = asleep.wake(Persistence::Synced);
        next.utc_at_boot = Some(UnixSecs::new(MONDAY + 60));
        next.net.in_range = vec![home()];
        next.app.set_conn_stale(stale);
        next.start();
        next.run_for(ms(120_000));
        starts(&next)
    };
    let ten = Millis::new(600_000);
    assert_eq!(wake(ten, 9 * 60), 0, "nine minutes is fresh for ten");
    assert_eq!(wake(ten, 10 * 60), 1, "ten minutes is stale for ten");
    let longer = Millis::new(P_CONN_STALE.get() + 3_600_000);
    assert_eq!(
        wake(longer, 4 * HOUR + 1_800),
        1,
        "a longer time is ignored"
    );
    assert_eq!(wake(longer, 3 * HOUR), 0, "and the parameter holds");
}

#[test]
fn a_caldav_read_carries_its_collection_the_window_and_the_links_the_device_holds() {
    use nota_core::connect::caldav::Known;
    use nota_core::connect::phase::ConnOrder;
    use nota_core::transcribe::session::TxCmd;

    let ops: Vec<Op> = quiet()
        .into_iter()
        .zip(1..)
        .map(|(op, n)| {
            let Op::TaskSet { mut task } = op else {
                panic!("a task op");
            };
            task.link.as_mut().expect("linked").h = format!("/c/r{n}.ics");
            Op::TaskSet { task }
        })
        .collect();
    let asleep = tasks(ops, Some(MONDAY - 5 * HOUR));
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    let asks: Vec<_> = next
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Tx(TxCmd::Conn(ConnOrder::Read { ask, .. })) => Some(ask),
            _ => None,
        })
        .collect();
    let spot = asks[0]
        .spot
        .as_ref()
        .expect("a CalDAV read names its collection");
    assert_eq!(
        spot.collection, "L-default",
        "the default list of the Tasks row"
    );
    assert_eq!(spot.window, None, "tasks have no window");
    assert_eq!(spot.links.len(), 4);
    let known = spot.links.links("/c/r3.ics");
    assert_eq!(
        (known.len(), known[0].id.as_str(), known[0].version.as_str()),
        (1, "r3", "v1")
    );
    assert!(spot.links.links("/c/other.ics").is_empty());
}

#[test]
fn a_caldav_calendar_read_names_the_days_that_entered_the_window_since_the_last_one() {
    use nota_core::connect::phase::ConnOrder;
    use nota_core::connect::window::{today, window};
    use nota_core::connect::Chosen;
    use nota_core::transcribe::session::TxCmd;

    let now = UnixSecs::new(MONDAY + 60);
    let new = window(now, "UTC").expect("a window");
    let old = window(UnixSecs::new(MONDAY + 60 - 7 * 24 * HOUR), "UTC").expect("an older one");
    let mut row = state(Kind::CalDav, Some(SYNCED));
    row.cal = Some(Chosen {
        id: "/cal/".to_owned(),
        name: "Calendar".to_owned(),
    });
    row.begin_read(old);
    let mut asleep = device(quiet(), [Some((Kind::CalDav, Some(row))), None]);
    asleep.conn_read = [Some(UnixSecs::new(MONDAY - 5 * HOUR)), None];
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    let ask = next
        .asked()
        .into_iter()
        .find_map(|e| match e {
            Effect::Tx(TxCmd::Conn(ConnOrder::Read { ask, .. })) => Some(ask),
            _ => None,
        })
        .expect("a read");
    let spot = ask.spot.expect("a spot");
    assert_eq!(spot.collection, "/cal/");
    assert_eq!(spot.window, Some(new));
    let entered = spot.entered.expect("the window moved forward");
    assert_eq!(entered.to, new.to);
    assert_eq!(entered.from, old.to.add_days(1).unwrap());
    assert!(today(now, "UTC").is_some());
}

#[test]
fn a_power_up_leaves_no_read_time_and_the_first_button_wake_reads() {
    let asleep = tasks(quiet(), None);
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 1, "zero in the RTC memory reads as stale");
}

#[test]
fn changes_waiting_start_a_session_at_a_wake_with_a_fresh_read() {
    let ops = vec![task_op(1, "Brand new", None)];
    let asleep = tasks(ops, Some(MONDAY - HOUR));
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 1, "waiting changes are a reason");
    assert!(!next.remotes[1].pushes().is_empty(), "and they went out");
}

#[test]
fn a_connection_that_is_not_ready_makes_no_session() {
    let mut asleep = device(quiet(), [None, None]);
    asleep.conn_read = [None, None];
    let mut next = woken(&asleep, 60);
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 0, "nothing is set up");
}

// --- never at an alarm wake, and the transcription session's conditions ---------------------------------------------------------

#[test]
fn an_alarm_wake_with_a_stale_read_and_changes_waiting_starts_no_session() {
    let ops = vec![
        reminded(
            task_op(1, "Call the dentist", None),
            vec![reminder_utc("2025-10-06", "09:10")],
        ),
        task_op(2, "Brand new", None),
    ];
    let mut asleep = tasks(ops, Some(MONDAY - 9 * HOUR));
    asleep.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(asleep.alarm, Some(UnixSecs::new(MONDAY + 600)));
    let before = reads(&asleep);

    let mut next = asleep.wake_alarm(Persistence::Synced, UnixSecs::new(MONDAY + 601));
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(600_000));
    assert_eq!(starts(&next), 0, "no session for a connector");
    assert_eq!(next.net.radio(), Radio::Off);
    assert_eq!(reads(&next), before, "no request");
}

#[test]
fn an_ordinary_alarm_wake_with_changes_waiting_starts_no_session_for_the_connector_either() {
    let ops = vec![
        reminded(
            task_op(1, "Call the dentist", None),
            vec![reminder_utc("2025-10-06", "09:10")],
        ),
        task_op(2, "Brand new", None),
    ];
    let mut asleep = tasks(ops, Some(MONDAY - 9 * HOUR));
    asleep.run_for(ms(2 * P_SLEEP_LIST.get()));
    let before = reads(&asleep);
    // the alarm rang long ago and the reminder is past the late limit: the wake is an ordinary one
    let late = i64::try_from(P_REMIND_LATE.get() / 1000).expect("seconds");
    let mut next = asleep.wake_alarm(Persistence::Synced, UnixSecs::new(MONDAY + 600 + late + 60));
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(2_000));
    assert_eq!(
        next.app.screen(),
        nota_core::app::Screen::Home,
        "the control: an ordinary wake, not the alert and not the early match"
    );
    next.run_for(ms(600_000));
    assert_eq!(starts(&next), 0, "not at an alarm wake");
    assert_eq!(reads(&next), before);
}

#[test]
fn an_alarm_wake_that_finds_nothing_due_sleeps_at_once_without_the_radio() {
    let ops = vec![reminded(
        task_op(1, "Call the dentist", None),
        vec![reminder_utc("2025-10-06", "09:10")],
    )];
    let mut asleep = tasks(ops, Some(MONDAY - 9 * HOUR));
    asleep.run_for(ms(2 * P_SLEEP_LIST.get()));
    let mut next = asleep.wake_alarm(Persistence::Synced, UnixSecs::new(MONDAY + 300));
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(120_000));
    assert_eq!(starts(&next), 0);
    assert_eq!(next.net.radio(), Radio::Off);
}

#[test]
fn a_wake_that_records_waits_for_the_recording_and_asks_no_stale_read() {
    let asleep = tasks(quiet(), Some(MONDAY - 9 * HOUR));
    let mut next = asleep.wake_to_record(Persistence::Synced);
    next.utc_at_boot = Some(UnixSecs::new(MONDAY + 60));
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(20_000));
    assert_eq!(starts(&next), 0, "the capture runs: no session meanwhile");
}

#[test]
fn a_low_battery_or_the_saver_with_a_stale_read_starts_no_session() {
    let asleep = tasks(quiet(), Some(MONDAY - 5 * HOUR));
    let mut low = woken(&asleep, 60);
    low.battery.set_pin_mv(1_800);
    low.run_for(ms(120_000));
    assert_eq!(starts(&low), 0, "12 % is under P_TX_BAT_MIN");
    assert_eq!(low.net.radio(), Radio::Off);

    let mut saver = woken(&asleep, 60);
    saver.battery.set_pin_mv(1_840);
    saver.run_for(ms(120_000));
    assert_eq!(starts(&saver), 0, "battery saver at its level");
}

#[test]
fn a_healthy_battery_does_start_one() {
    let asleep = tasks(quiet(), Some(MONDAY - 5 * HOUR));
    let mut next = woken(&asleep, 60);
    next.battery.set_pin_mv(1_925);
    next.run_for(ms(120_000));
    assert_eq!(
        starts(&next),
        1,
        "the control: a healthy battery does start one"
    );
}

#[test]
fn a_chord_wake_without_a_network_or_in_the_cooldown_starts_no_session() {
    let asleep = tasks(quiet(), Some(MONDAY - 5 * HOUR));
    let mut away = woken(&asleep, 60);
    away.net.in_range = Vec::new();
    away.run_for(ms(120_000));
    assert_eq!(
        away.remotes[1].requests().len(),
        reads(&asleep),
        "no network"
    );

    let mut cooling = asleep.wake(Persistence::Synced);
    cooling.utc_at_boot = Some(UnixSecs::new(MONDAY + 60));
    cooling.tx_cooldown = Some(UnixSecs::new(MONDAY + 3_600));
    cooling.net.in_range = vec![home()];
    cooling.start();
    cooling.run_for(ms(120_000));
    assert_eq!(starts(&cooling), 0, "the cool-down after a failed join");
}

// --- web mode ---------------------------------------------------------------------------------------------------------

/// Web mode on the home network from a device whose connection was read an hour ago.
fn on_the_page(ops: Vec<Op>) -> World {
    let mut world = tasks(ops, Some(MONDAY - HOUR));
    world.net.in_range = vec![home()];
    web_on_home(&mut world);
    world.run_for(ms(30_000));
    world
}

#[test]
fn each_ready_connection_reads_once_when_web_mode_starts_and_none_by_timer_after() {
    let mut world = on_the_page(quiet());
    assert_eq!(reads(&world), 1, "one read at the start");
    assert_eq!(starts(&world), 0, "on web mode's own station");
    let ticks = world.remotes[1].requests().len();
    world.run_for(ms(4 * 3_600_000));
    assert_eq!(
        world.remotes[1].requests().len(),
        ticks,
        "no timer reads while the page is open"
    );
    assert_eq!(world.app.conn_delay_deadline(), None, "and no timer exists");
}

#[test]
fn a_change_on_the_device_arms_the_delay_and_a_session_pushes_and_reads_at_its_end() {
    let mut world = on_the_page(quiet());
    let (pushes, before) = (world.remotes[1].pushes().len(), reads(&world));
    finish(&mut world, 1);
    world.run_for(ms(1_000));
    let due = world.app.conn_delay_deadline().expect("the delay is armed");
    let armed = world.now();
    assert!(due > armed && due <= armed.saturating_add(P_CONN_WEB_DELAY));
    world.run_for(ms(due
        .saturating_since(world.now())
        .get()
        .saturating_sub(1)));
    assert_eq!(world.remotes[1].pushes().len(), pushes, "not before");
    world.run_for(ms(30_000));
    assert!(world.remotes[1].pushes().len() > pushes, "pushed after it");
    assert!(reads(&world) > before, "and read");
    assert_eq!(world.app.conn_delay_deadline(), None, "the timer is gone");
    assert_eq!(starts(&world), 0, "web mode's own station");
}

#[test]
fn further_changes_re_arm_the_delay_up_to_twice_and_no_further() {
    let mut world = on_the_page(quiet());
    finish(&mut world, 1);
    world.run_for(ms(500));
    let first = world.app.conn_delay_deadline().expect("armed");
    world.run_for(ms(P_CONN_WEB_DELAY.get() / 2));
    finish(&mut world, 2);
    world.run_for(ms(500));
    let second = world.app.conn_delay_deadline().expect("armed again");
    assert!(second > first, "the second change re-arms it");
    world.run_for(ms(P_CONN_WEB_DELAY.get() / 2));
    finish(&mut world, 3);
    world.run_for(ms(500));
    let third = world.app.conn_delay_deadline().expect("armed again");
    assert!(third > second);
    world.run_for(ms(P_CONN_WEB_DELAY.get() / 2));
    finish(&mut world, 4);
    world.run_for(ms(500));
    let capped = world.app.conn_delay_deadline().expect("armed");
    assert_eq!(
        capped,
        first.saturating_add(P_CONN_WEB_DELAY),
        "never past twice the delay from the first change"
    );
}

#[test]
fn sync_now_reads_every_ready_connection_and_the_page_is_told() {
    let mut world = on_the_page(quiet());
    let before = reads(&world);
    world.request(WebEvent::ConnSyncNow {
        ticket: Ticket::new(7),
    });
    world.run_for(ms(30_000));
    assert!(reads(&world) > before, "a read");
    assert_eq!(world.reply_to(Ticket::new(7)), Some(WebReply::Saved));
    assert_eq!(starts(&world), 0, "on web mode's station");
}

#[test]
fn sync_now_is_refused_without_the_home_network() {
    let asleep = tasks(quiet(), Some(MONDAY - HOUR));
    let mut next = woken(&asleep, 60);
    next.run_for(ms(10_000));
    next.request(WebEvent::ConnSyncNow {
        ticket: Ticket::new(9),
    });
    next.run_for(ms(100));
    assert_eq!(next.reply_to(Ticket::new(9)), Some(WebReply::Failed));
}

#[test]
fn leaving_web_mode_forgets_the_delay() {
    let mut world = on_the_page(quiet());
    finish(&mut world, 1);
    world.run_for(ms(500));
    assert!(world.app.conn_delay_deadline().is_some());
    common::stop_web(&mut world);
    world.run_for(ms(1_000));
    assert_eq!(world.app.conn_delay_deadline(), None);
}
