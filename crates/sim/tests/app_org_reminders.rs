// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Reminders end to end in virtual time: the real `App`, store and `nota_storage::agenda` on an
//! in-memory card, the clock chip's alarm as `World::alarm` and `World::wake_alarm`. The re-arm
//! wake and the idle audit are here too.

mod common;

use common::org::{
    agenda_of, date, org_device, record_and_organise, reminded, reminder_utc, seed, task_named,
    task_op, unstarted_org_device, unstarted_zoned_device, MONDAY,
};
use common::{
    assert_gapless_counter, chord_short, id, long, open_settings, recording_bytes, samples_of,
    short, start_recording, stop_recording,
};
use nota_core::agenda::journal::{Op, ReminderRow};
use nota_core::agenda::model::{ItemRef, ReminderSpec, ReminderState};
use nota_core::app::{AgendaStore, AudioCmd, Effect, Payload, Screen, SleepReason, StoreCmd};
use nota_core::organise::schema::{Round1, TaskDraft};
use nota_core::params::{ToneKind, K_ALARM_REACH, P_REMIND_LATE, P_REMIND_SNOOZE, P_SLEEP_LIST};
use nota_core::settings::{Reminders, UiSettings};
use nota_core::{Button, Millis, UnixSecs};
use nota_sim::model::draft::{self, reminder_at};
use nota_sim::{card_with, ms, World};
use nota_storage::agenda::JOURNAL_PATH;
use nota_storage::{MemVfs, Persistence};

const DENTIST: &str = "Call the dentist";

/// Recordings 1 to 3 and one open task with these reminders.
fn card_with_reminders(reminders: Vec<ReminderRow>) -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, [reminded(task_op(1, DENTIST, None), reminders)]);
    card
}

/// The state of the dentist task's reminder `index`.
fn reminder_state(world: &World, index: usize) -> ReminderState {
    let task = task_named(world, DENTIST).expect("the task");
    agenda_of(world).reminders(task.body.reminders)[index].state
}

/// The times at which the reminder bell rang.
fn bells(world: &World) -> Vec<Millis> {
    world
        .tones
        .iter()
        .filter(|(_, kind)| *kind == ToneKind::Reminder)
        .map(|(at, _)| *at)
        .collect()
}

/// The alarms the application handed to the clock chip, in order.
fn alarms(world: &World) -> Vec<Option<UnixSecs>> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::SetAlarm(at) => Some(at),
            _ => None,
        })
        .collect()
}

fn utc(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

/// The device after the boot with the reminder at `MONDAY + 600`, left alone until it sleeps: the
/// alarm is in the chip, the sleep was the idle one.
fn asleep_with_the_reminder() -> World {
    let card = card_with_reminders(vec![reminder_utc("2025-10-06", "09:10")]);
    let mut world = org_device(card, MONDAY, true, false);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(world.sleeps[0].1, SleepReason::Idle);
    assert_eq!(world.alarm, Some(utc(MONDAY + 600)));
    world
}

/// The clock chip's alarm wakes the device with the clock reading `at`; the first second is over.
fn woken_by_the_alarm(asleep: &World, at: i64) -> World {
    let mut world = asleep.wake_alarm(Persistence::Synced, utc(at));
    world.start();
    world.run_for(ms(1_500));
    world
}

#[test]
fn the_alarm_wakes_the_device_with_one_tone_and_the_reminder_screen_as_the_first_frame() {
    let asleep = asleep_with_the_reminder();
    let woken = woken_by_the_alarm(&asleep, MONDAY + 601);

    assert_eq!(woken.app.screen(), Screen::Reminder { event: false });
    let shown = woken.app.reminder_shown().expect("a reminder is shown");
    assert_eq!(shown.at, utc(MONDAY + 600));
    let task = task_named(&woken, DENTIST).unwrap();
    assert_eq!(shown.item, ItemRef::Task(task.id));
    let bell = bells(&woken);
    assert_eq!(bell.len(), 1, "one tone");
    assert!(bell[0] < ms(60_000), "within one minute");

    let asked = woken.asked();
    let tone = Effect::Audio(AudioCmd::Tone(ToneKind::Reminder));
    let first_frame = asked.iter().position(|e| *e == Effect::Render).unwrap();
    assert!(
        asked.iter().position(|e| *e == tone).unwrap() < first_frame,
        "the tone comes with the first picture"
    );
    assert_eq!(
        asked.iter().filter(|e| **e == Effect::Render).count(),
        1,
        "and the alert is that picture"
    );
    assert!(woken.sleeps.is_empty(), "it stays on screen");
}

#[test]
fn later_brings_the_reminder_back_after_the_snooze_and_done_ends_it() {
    let asleep = asleep_with_the_reminder();
    let mut woken = woken_by_the_alarm(&asleep, MONDAY + 601);

    short(&mut woken, Button::A);
    assert_eq!(woken.app.screen(), Screen::Home, "LATER");
    let ReminderState::Snoozed(until) = reminder_state(&woken, 0) else {
        panic!("{:?}", reminder_state(&woken, 0));
    };
    let snooze = (until.get() - (MONDAY + 601)) as u64;
    let want = P_REMIND_SNOOZE.get() / 1000;
    assert!(
        (want..want + 10).contains(&snooze),
        "P_REMIND_SNOOZE from the answer: {snooze} s"
    );
    woken.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(woken.sleeps.len(), 1, "the device sleeps again");
    assert_eq!(woken.alarm, Some(until), "with the snooze as its alarm");
    assert_eq!(bells(&woken).len(), 1, "no second tone by itself");

    let mut again = woken_by_the_alarm(&woken, until.get() + 1);
    assert_eq!(again.app.screen(), Screen::Reminder { event: false });
    assert_eq!(bells(&again).len(), 1);
    long(&mut again, Button::B);
    assert!(task_named(&again, DENTIST).unwrap().done, "B long is DONE");
    assert_eq!(again.app.screen(), Screen::Home);
    again.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(again.sleeps.len(), 1);
    assert_eq!(again.alarm, None, "a done task's reminders never alert");
}

#[test]
fn a_reminder_left_unanswered_sleeps_after_the_list_time_and_does_not_ring_again() {
    let asleep = asleep_with_the_reminder();
    let mut woken = woken_by_the_alarm(&asleep, MONDAY + 601);
    let rang = bells(&woken)[0];

    woken.run_for(ms(P_SLEEP_LIST.get() + 5_000));
    assert_eq!(woken.sleeps.len(), 1, "one sleep, no other wake");
    let (slept, reason) = woken.sleeps[0];
    assert_eq!(reason, SleepReason::Idle);
    let waited = slept.get() - rang.get();
    assert!(
        (P_SLEEP_LIST.get()..P_SLEEP_LIST.get() + 2_000).contains(&waited),
        "P_SLEEP_LIST on the alert: {waited} ms"
    );
    assert_eq!(woken.app.screen(), Screen::Standby);
    assert_eq!(bells(&woken).len(), 1, "it does not ring again by itself");
    assert_eq!(reminder_state(&woken, 0), ReminderState::Alerted);
    assert_eq!(woken.alarm, None, "nothing left to wake for");
}

#[test]
fn a_reminder_due_during_a_recording_waits_for_the_end_of_the_capture() {
    // due 60 s after the clock reads MONDAY; the recording starts about 3 s after the boot
    let card = card_with_reminders(vec![reminder_utc("2025-10-06", "09:01")]);
    let mut world = org_device(card, MONDAY, true, false);
    let journal = world.card().contents(JOURNAL_PATH);

    start_recording(&mut world);
    world.run_for(ms(30_000));
    assert_eq!(reminder_state(&world, 0), ReminderState::Pending, "not yet");
    world.run_for(ms(40_000));
    assert!(world.now() > ms(70_000), "the reminder's time has passed");
    assert_eq!(world.app.screen(), Screen::Recording);
    assert!(bells(&world).is_empty(), "no tone");
    assert_eq!(
        world.card().contents(JOURNAL_PATH),
        journal,
        "and no card write of ours"
    );
    assert_eq!(reminder_state(&world, 0), ReminderState::Pending);

    world.run_for(ms(10_000));
    stop_recording(&mut world);
    let report = world.last_capture.expect("the capture ended");
    assert_eq!(report.overruns, 0);
    let samples = samples_of(world.card(), 4);
    assert!(samples.len() >= 75 * 16_000, "all of it: {}", samples.len());
    assert_gapless_counter(&samples, report.warm_samples);

    assert_eq!(world.app.screen(), Screen::Reminder { event: false });
    assert_eq!(bells(&world).len(), 1, "now");
    let first = |kind| world.tones.iter().position(|(_, k)| *k == kind).unwrap();
    assert!(
        first(ToneKind::Saved) < first(ToneKind::Reminder),
        "the recording's own tone first"
    );
    world.press(Button::A, ms(700));
    world.run_for(ms(1_500));
    assert_eq!(reminder_state(&world, 0), ReminderState::Dismissed);
}

/// The cell was out when the reminder (at `MONDAY + 600`) came; power returns `late` seconds
/// after it. A fresh boot, nothing of the clock chip's alarm or the RTC memory carried over.
fn power_returns(late: u64) -> World {
    let asleep = asleep_with_the_reminder();
    let mut world = asleep.reboot(Persistence::Synced);
    world.utc_at_boot = Some(utc(MONDAY + 600 + late as i64));
    world.start();
    world.run_for(ms(2_000));
    world
}

#[test]
fn a_reminder_missed_by_less_than_the_late_limit_alerts_at_boot() {
    for late in [3_600, P_REMIND_LATE.get() / 1000 - 60] {
        let world = power_returns(late);
        assert_eq!(
            world.app.screen(),
            Screen::Reminder { event: false },
            "{late} s late"
        );
        assert_eq!(bells(&world).len(), 1);
        assert_eq!(world.app.reminder_shown().unwrap().at, utc(MONDAY + 600));
    }
}

#[test]
fn a_reminder_missed_by_more_is_marked_missed_without_a_tone() {
    let mut world = power_returns(P_REMIND_LATE.get() / 1000 + 60);
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(bells(&world).is_empty(), "no tone");
    assert_eq!(reminder_state(&world, 0), ReminderState::Missed);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.alarm, None, "nothing to wake for");

    let mut back = world.reboot(Persistence::Synced);
    back.utc_at_boot = Some(utc(MONDAY + 3 * 86_400));
    back.start();
    back.run_for(ms(2_000));
    assert_eq!(reminder_state(&back, 0), ReminderState::Missed, "kept");
    assert!(bells(&back).is_empty(), "and never alerted later");
}

// --- the re-arm wake --------------------------------------------------------------

#[test]
fn a_reminder_beyond_the_alarm_reach_wakes_the_device_early_and_it_sleeps_again_unseen() {
    let far = reminder_utc("2025-11-15", "09:00");
    let mut world = org_device(card_with_reminders(vec![far]), MONDAY, true, false);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    let real = utc(1_763_197_200);
    let reach = (K_ALARM_REACH.get() / 1000) as i64;
    assert_eq!(world.alarm, Some(real), "the real instant, however far");
    assert!(real.get() - MONDAY > reach);

    // the register matches month-blind: the same day of another month comes early
    let mut early = world.wake_alarm(Persistence::Synced, utc(MONDAY + reach));
    early.start();
    early.run_for(ms(1_500));
    assert_eq!(early.sleeps.len(), 1);
    assert_eq!(early.sleeps[0].1, SleepReason::Rearm, "set again, asleep");
    assert!(early.frames.is_empty(), "no picture");
    assert!(bells(&early).is_empty(), "no tone");
    assert_eq!(early.alarm, Some(real));
    assert_eq!(early.app.screen(), Screen::Standby);
    assert!(
        early
            .asked()
            .iter()
            .all(|e| !matches!(e, Effect::Net(_) | Effect::Tx(_) | Effect::Org(_))),
        "no session for a silent wake"
    );
}

/// 2026-10-24 10:00 UTC, a Saturday: 12:00 in Berlin, a day before the clocks go back.
const BERLIN_SATURDAY: i64 = 1_792_836_000;
/// 2026-10-25 08:00 UTC: 09:00 winter time.
const BERLIN_SUNDAY_NINE: i64 = 1_792_915_200;

#[test]
fn a_reminder_for_tomorrow_at_nine_is_set_in_the_time_the_day_will_have() {
    let mut world = unstarted_zoned_device(MemVfs::new(), BERLIN_SATURDAY, "Europe/Berlin");
    world.model.script(
        id(1),
        1,
        [Round1 {
            tasks: vec![TaskDraft {
                reminders: vec![reminder_at("2026-10-25", "09:00")],
                ..draft::task(DENTIST)
            }],
            ..draft::round1("Dentist")
        }],
    );
    world.start();
    world.run_for(ms(1_500));
    record_and_organise(
        &mut world,
        1,
        "Remind me tomorrow at nine to call the dentist",
    );

    let sent = &world.model.requests()[0];
    assert!(sent.contains("Recorded: Sat 2026-10-24 12:0"), "local time");
    let task = task_named(&world, DENTIST).expect("organised");
    let ReminderSpec::At {
        date: day, clock, ..
    } = agenda_of(&world).reminders(task.body.reminders)[0].spec
    else {
        panic!("a reminder at a time");
    };
    assert_eq!(
        (day, clock.to_string()),
        (date(2026, 10, 25), "09:00".into())
    );
    assert_eq!(
        world.alarm,
        Some(utc(BERLIN_SUNDAY_NINE)),
        "winter time on the target day, 08:00 UTC"
    );

    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    let woken = woken_by_the_alarm(&world, BERLIN_SUNDAY_NINE + 1);
    assert_eq!(woken.app.screen(), Screen::Reminder { event: false });
    assert_eq!(
        woken.app.reminder_shown().unwrap().at,
        utc(BERLIN_SUNDAY_NINE),
        "09:00 local"
    );
}

// --- the idle audit ---------------------------------------------------------------

/// An untouched device until it slept, and everything it asked for with the alarms and the index
/// text blanked (the index lists the reminders, so its size differs).
fn idle_run(card: MemVfs) -> (World, Vec<Effect>) {
    idle_run_of(org_device(card, MONDAY, true, false))
}

fn idle_run_of(mut world: World) -> (World, Vec<Effect>) {
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
    let blanked = world
        .asked()
        .into_iter()
        .map(|e| match e {
            Effect::SetAlarm(_) => Effect::SetAlarm(None),
            Effect::Store(StoreCmd::Agenda(AgendaStore::WriteIndex(_))) => Effect::Store(
                StoreCmd::Agenda(AgendaStore::WriteIndex(Payload::new(String::new()))),
            ),
            other => other,
        })
        .collect();
    (world, blanked)
}

#[test]
fn the_idle_audit_a_reminder_adds_one_alarm_and_one_deadline_and_nothing_else() {
    let (plain, plain_asked) = idle_run(card_with_reminders(vec![]));
    let (with, with_asked) = idle_run(card_with_reminders(vec![reminder_utc(
        "2025-10-06",
        "10:00",
    )]));

    assert_eq!(with_asked, plain_asked, "not one effect more");
    assert_eq!(with.sleeps.len(), plain.sleeps.len());
    assert_eq!(alarms(&plain).iter().flatten().count(), 0, "none set");
    let set: Vec<UnixSecs> = alarms(&with).into_iter().flatten().collect();
    assert!(!set.is_empty());
    assert!(
        set.iter().all(|&at| at == utc(MONDAY + 3_600)),
        "one instant, however often it is handed over: {set:?}"
    );
    assert_eq!(with.alarm, Some(utc(MONDAY + 3_600)));
    assert_eq!(plain.alarm, None);

    assert_eq!(plain.app.next_deadline(), None, "nothing armed without one");
    let deadline = with.app.next_deadline().expect("the one-shot deadline");
    assert!(
        (3_599_000..=3_601_000).contains(&deadline.get()),
        "at the reminder's time: {deadline:?}"
    );
}

/// The same device with `REMINDERS` stored off, booted from the flash.
fn off_device(card: MemVfs) -> World {
    let mut world = unstarted_org_device(card, MONDAY, true, false);
    let off = UiSettings {
        reminders: Reminders::Off,
        ..world.app.ui_settings()
    };
    world.settings = world.settings.clone().with_ui(&off);
    let mut world = world.reboot(Persistence::Synced);
    world.start();
    world.run_for(ms(1_500));
    world
}

#[test]
fn the_idle_audit_with_reminders_off_is_that_of_a_device_with_no_reminder_at_all() {
    let (plain, plain_asked) = idle_run(card_with_reminders(vec![]));
    let card = card_with_reminders(vec![reminder_utc("2025-10-06", "10:00")]);
    let (off, off_asked) = idle_run_of(off_device(card));

    // `SetAlarm(None)` goes out as soon as the setting is known, before the agenda is loaded
    let without_alarms = |asked: Vec<Effect>| -> Vec<Effect> {
        asked
            .into_iter()
            .filter(|e| !matches!(e, Effect::SetAlarm(_)))
            .collect()
    };
    assert_eq!(
        without_alarms(off_asked),
        without_alarms(plain_asked),
        "not one effect more or less"
    );
    assert_eq!(off.sleeps.len(), plain.sleeps.len());
    assert_eq!(alarms(&off).iter().flatten().count(), 0);
    assert_eq!(off.alarm, None);
    assert_eq!(off.app.next_deadline(), None, "no awake deadline either");
}

#[test]
fn a_done_task_arms_nothing() {
    let mut done = reminded(
        task_op(1, DENTIST, None),
        vec![reminder_utc("2025-10-06", "10:00")],
    );
    if let Op::TaskSet { task } = &mut done {
        task.done = true;
    }
    let mut card = card_with(&[(1, recording_bytes(30))]);
    seed(&mut card, [done]);
    let (world, _) = idle_run(card);
    assert_eq!(world.alarm, None);
    assert_eq!(world.app.next_deadline(), None);
}

// --- REMINDERS off and on ---------------------------------

/// `REMINDERS` is the tenth row of the top level: nine B shorts from `WIFI`.
fn press_reminders_row(world: &mut World) {
    open_settings(world);
    for _ in 0..9 {
        short(world, Button::B);
    }
    long(world, Button::B);
}

#[test]
fn off_the_device_does_not_wake_for_a_reminder_and_on_again_nothing_is_alerted_or_missed() {
    // 09:05 today (alerted, or missed once it is old enough), and 09:00 in two days
    let card = card_with_reminders(vec![
        reminder_utc("2025-10-06", "09:05"),
        reminder_utc("2025-10-08", "09:00"),
    ]);
    let mut world = org_device(card, MONDAY, true, false);
    assert_eq!(
        world.alarm,
        Some(utc(MONDAY + 300)),
        "on: the next reminder"
    );

    press_reminders_row(&mut world);
    assert_eq!(world.app.ui_settings().reminders, Reminders::Off);
    assert_eq!(world.alarm, None, "the chip's alarm is cleared at once");
    chord_short(&mut world);
    world.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(world.sleeps.len(), 1);
    assert_eq!(
        world.alarm, None,
        "asleep with no alarm: nothing wakes at 09:05"
    );
    assert_eq!(world.settings.stored_ui().reminders, Some(0), "`rem` = 0");

    // the device is started when 09:05 is long past (older than `P_REMIND_LATE`): nothing rings,
    // nothing is shown and nothing is marked missed
    let mut woken = world.reboot(Persistence::Synced);
    let later = MONDAY + 300 + (P_REMIND_LATE.get() / 1000) as i64 + 600;
    woken.utc_at_boot = Some(utc(later));
    woken.start();
    woken.run_for(ms(2_500));
    assert_eq!(woken.app.screen(), Screen::Home);
    assert!(bells(&woken).is_empty());
    assert!(woken.app.reminder_shown().is_none());
    for index in 0..2 {
        assert_eq!(
            reminder_state(&woken, index),
            ReminderState::Pending,
            "{index}"
        );
    }

    // on again: the one that passed and the old one are neither alerted nor missed
    press_reminders_row(&mut woken);
    let Reminders::Since(since) = woken.app.ui_settings().reminders else {
        panic!(
            "on since now: {:?} {:?}",
            woken.app.ui_settings().reminders,
            woken.app.screen()
        );
    };
    assert!(
        since.get() >= later && since.get() < later + 40,
        "{since:?}"
    );
    assert!(bells(&woken).is_empty());
    for index in 0..2 {
        assert_eq!(
            reminder_state(&woken, index),
            ReminderState::Pending,
            "{index}"
        );
    }
    assert_eq!(
        woken.alarm,
        Some(utc(MONDAY + 172_800)),
        "the next future one"
    );
    chord_short(&mut woken);
    assert_eq!(
        woken.settings.stored_ui().reminders,
        Some(since.get() as u32),
        "`rem` = now, written when Settings is left"
    );
    woken.run_for(ms(2 * P_SLEEP_LIST.get()));
    assert_eq!(woken.sleeps.len(), 1);
    assert_eq!(
        woken.alarm,
        Some(utc(MONDAY + 172_800)),
        "set at the next sleep"
    );
}
