// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reminders in the application: the alarm, the alert and its answers as journal records,
//! the alarm wake and its silent re-arm.

use super::playback::playing;
use super::tx::{on, queued_entry};
use super::*;
use crate::agenda::journal::{
    apply, ChangeKindRow, ChangeRow, FieldsRow, ItemRow, MemoRow, Op, Outcome, Record,
    ReminderStateRow, Src, WhenRow,
};
use crate::agenda::model::{
    Agenda, Event as AgendaEvent, ItemRef, ProjectId, Reminder, ReminderSpec, ReminderState,
    Source, Sym, Task, TaskBody, TaskId, When,
};
use crate::connect::Remind;
use crate::date::{CivilDate, Clock};
use crate::params::{ToneKind, P_REMIND_SNOOZE, P_SLEEP_LIST};
use crate::recording::CaptureEnd;
use crate::settings::{Reminders, SettingsChange};
use crate::view::PlayState;

/// 2026-10-27 12:00:00 UTC.
pub(super) const NOON: i64 = 1_793_102_400;

fn day(d: u8) -> CivilDate {
    CivilDate::new(2026, 10, d).expect("a date")
}

fn at_noon_plus(minutes: u8, zone: Sym) -> ReminderSpec {
    ReminderSpec::At {
        date: day(27),
        clock: Clock::new(12, minutes).expect("a time"),
        zone,
    }
}

pub(super) fn at_day(d: u8, zone: Sym) -> ReminderSpec {
    ReminderSpec::At {
        date: day(d),
        clock: Clock::new(9, 0).expect("a time"),
        zone,
    }
}

pub(super) fn add_task(agenda: &mut Agenda, specs: &[ReminderSpec], due: Option<When>) -> TaskId {
    let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
    let list = agenda.add_reminders(&reminders).expect("room");
    let title = agenda.add_text("Call the dentist").expect("room");
    let mut body = TaskBody::new(title, ProjectId::INBOX);
    body.due = due;
    body.reminders = list;
    agenda
        .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(100)))
        .expect("room")
}

fn add_event(agenda: &mut Agenda, specs: &[ReminderSpec]) -> crate::agenda::model::EventId {
    let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
    let list = agenda.add_reminders(&reminders).expect("room");
    let title = agenda.add_text("Dentist").expect("room");
    agenda
        .add_event(|id| {
            let mut event = AgendaEvent::new(id, title, Source::Page, UnixSecs::new(100));
            event.reminders = list;
            event
        })
        .expect("room")
}

pub(super) fn zone(agenda: &mut Agenda) -> Sym {
    agenda.intern_zone("UTC").expect("room")
}

pub(super) fn loaded(agenda: Agenda) -> StoreEvent {
    StoreEvent::AgendaLoaded {
        agenda: LoadedAgenda::new(agenda),
        seq: 0,
        journal_len: 0,
    }
}

fn state(rig: &Rig, item: ItemRef, index: usize) -> ReminderState {
    let agenda = rig.app.agenda().expect("loaded");
    let list = match item {
        ItemRef::Task(id) => agenda.task(id).expect("task").body.reminders,
        ItemRef::Event(id) => agenda.event(id).expect("event").reminders,
    };
    agenda.reminders(list)[index].state
}

/// A device at rest on Home: the time `before` seconds before `NOON` was told at 1 000 ms, the
/// agenda loaded at 1 100 ms.
fn awake(agenda: Agenda, before: i64) -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(UnixSecs::new(NOON - before)));
    rig.store(1_100, loaded(agenda));
    rig
}

fn alarms(fx: &[Effect]) -> Vec<Option<UnixSecs>> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::SetAlarm(at) => Some(*at),
            _ => None,
        })
        .collect()
}

fn tones(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| **e == Effect::Audio(AudioCmd::Tone(ToneKind::Reminder)))
        .count()
}

fn appends(fx: &[Effect]) -> Vec<Record> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(AgendaStore::Append(record))) => {
                Some((**record).clone())
            }
            _ => None,
        })
        .collect()
}

fn ops(fx: &[Effect]) -> Vec<Op> {
    appends(fx).into_iter().map(|r| r.op).collect()
}

fn reminder_op(item: ItemRow, state: ReminderStateRow) -> Op {
    Op::Reminder {
        item,
        index: 0,
        state,
    }
}

/// Acknowledges the record in flight (the card has it) until none is; returns every effect.
fn ack_all(rig: &mut Rig, mut t: u64) -> Vec<Effect> {
    let mut all = Vec::new();
    loop {
        let seq = rig.app.agenda_books.appends.front().map(|r| r.seq);
        let Some(seq) = seq else {
            return all;
        };
        t += 5;
        all.extend(rig.store(
            t,
            StoreEvent::Appended {
                seq,
                journal_len: 100,
            },
        ));
    }
}

fn has_sleep(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::EnterDeepSleep(_)))
}

/// A reminder on a task that comes due 5 s after the time was told: the awake deadline fires at
/// 6 000 ms and the alert is on show.
fn alerting() -> (Rig, TaskId) {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake(agenda, 5);
    rig.advance_to(6_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    (rig, task)
}

// --- battery saver (reminders keep working) --------------------------------------

#[test]
fn battery_saver_leaves_the_alarm_and_the_alert_alone() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = Rig::with_list(3, 1_000);
    let mut level = crate::battery::shown::ShownLevel::new();
    level.rest(10);
    rig.app.set_shown_level(level);
    rig.app.set_utc(Some(UnixSecs::new(NOON - 5)));
    let fx = rig.store(1_100, loaded(agenda));
    assert!(rig.app.ui_settings().battery_saver);
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(NOON))], "the alarm is set");
    rig.advance_to(6_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert_eq!(tones(&rig.effects), 1, "and it rings");
}

// --- the alarm -------------------------------------------------------------------------------

#[test]
fn the_alarm_of_a_boot_is_the_next_reminder_once_and_the_awake_deadline_is_the_same_instant() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(
        &mut agenda,
        &[at_noon_plus(30, z), at_noon_plus(10, z)],
        None,
    );
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    let fx = rig.store(1_100, loaded(agenda));
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(NOON + 600))]);
    assert_eq!(
        rig.app.reminder.deadline(),
        Some(at(1_000 + 600_000)),
        "counted from the draw that told the time"
    );
    let fx = rig.send(1_200, Event::Display(DisplayEvent::Done));
    assert!(alarms(&fx).is_empty(), "the same alarm is not sent again");
}

#[test]
fn without_a_reminder_the_alarm_is_none_once_and_nothing_is_armed() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    let fx = rig.store(1_100, loaded(Agenda::new()));
    assert_eq!(alarms(&fx), [None]);
    assert_eq!(rig.app.reminder.deadline(), None);
    let fx = rig.send(2_000, Event::Display(DisplayEvent::Done));
    assert!(alarms(&fx).is_empty());
    assert_eq!(rig.app.alarm(at(2_000)), Some(None));
}

#[test]
fn while_the_clock_is_not_set_no_alarm_is_set() {
    let mut info = boot();
    info.clock = ClockState::NotSet;
    let mut rig = Rig::new(info);
    rig.start(0);
    let fx = rig.store(300, StoreEvent::ListLoaded { ids: Vec::new() });
    assert_eq!(alarms(&fx), [None]);
    assert_eq!(rig.app.alarm(at(300)), Some(None));
}

#[test]
fn a_clock_that_is_set_later_gives_the_alarm_once_a_draw_has_told_the_time() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(20, z)], None);
    let mut info = boot();
    info.clock = ClockState::NotSet;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.store(300, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.frame_done(350);
    let fx = rig.store(400, loaded(agenda));
    assert!(alarms(&fx).is_empty(), "already sent as none: {fx:?}");
    rig.app.clock = ClockState::Set;
    let fx = rig.send(500, Event::Display(DisplayEvent::Done));
    assert!(alarms(&fx).is_empty(), "the time is not known yet");
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    let fx = rig.send(600, Event::Display(DisplayEvent::Done));
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(NOON + 1_200))]);
}

#[test]
fn the_alarm_is_taken_from_the_index_before_the_agenda_is_here() {
    use crate::agenda::index::Index;
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(40, z)], None);
    let index = Index::build(&agenda, UnixSecs::new(NOON), &UTC).expect("a date");
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.start(0);
    let fx = rig.store(300, StoreEvent::Index(Some(index)));
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(NOON + 2_400))]);
    let fx = rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    assert!(alarms(&fx).is_empty());
}

#[test]
fn every_sleep_hands_over_the_alarm_before_the_frame() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(45, z)], None);
    let mut rig = awake(agenda, 0);
    let before = rig.effects.len();
    rig.advance_to(1_000 + 20_000 + 100);
    let fx = rig.effects[before..].to_vec();
    let alarm = fx
        .iter()
        .position(|e| matches!(e, Effect::SetAlarm(_)))
        .expect("the alarm");
    let render = fx.iter().position(|e| *e == Effect::Render).expect("frame");
    let sleep = fx
        .iter()
        .position(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .expect("sleep");
    assert!(alarm < render && render < sleep, "{fx:?}");
    assert_eq!(
        fx[alarm],
        Effect::SetAlarm(Some(UnixSecs::new(NOON + 2_700)))
    );
}

#[test]
fn a_zone_change_moves_the_alarm_and_keeps_the_local_time() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_day(28, z)], None);
    let mut rig = awake(agenda, 0);
    let first = NOON + 21 * 3600;
    assert_eq!(rig.app.alarm(at(1_100)), Some(Some(UnixSecs::new(first))));
    let name = crate::settings::ZoneName::parse("Europe/Berlin").expect("a zone");
    rig.send(
        2_000,
        Event::Web(crate::web::WebEvent::Settings {
            ticket: crate::web::Ticket::new(3),
            change: crate::settings::SettingsChange::SetZone(name),
        }),
    );
    let fx = rig.send(2_010, Event::SettingsWritten(Ok(())));
    // 09:00 in Berlin (UTC+1 on the 28th) is 08:00 UTC
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(first - 3600))]);
}

// --- the alert and the answers ---------------------------------------------------------------

#[test]
fn a_reminder_that_is_due_rings_once_shows_the_screen_and_is_marked_alerted() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake(agenda, 5);
    let before = rig.effects.len();
    rig.advance_to(6_000);
    let fx = rig.effects[before..].to_vec();
    assert_eq!(tones(&fx), 1);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert!(fx.contains(&Effect::Render));
    let tone = fx
        .iter()
        .position(|e| matches!(e, Effect::Audio(AudioCmd::Tone(_))))
        .expect("tone");
    let render = fx.iter().position(|e| *e == Effect::Render).expect("frame");
    assert!(tone < render);
    assert_eq!(
        ops(&fx),
        [reminder_op(
            ItemRow::Task(task.get()),
            ReminderStateRow::Alerted
        )]
    );
    ack_all(&mut rig, 6_000);
    assert_eq!(state(&rig, ItemRef::Task(task), 0), ReminderState::Alerted);
    let shown = rig.app.reminder_shown().expect("on show");
    assert_eq!((shown.position, shown.total), (1, 1));
    assert_eq!(rig.app.reminder.deadline(), None, "no reminder left");
}

#[test]
fn several_due_ones_show_one_after_the_other_with_one_tone() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let event = add_event(&mut agenda, &[at_noon_plus(0, z)]);
    let mut rig = awake(agenda, 5);
    let before = rig.effects.len();
    rig.advance_to(6_000);
    assert_eq!(tones(&rig.effects[before..]), 1);
    let shown = rig.app.reminder_shown().expect("first");
    assert_eq!(
        (shown.item, shown.position, shown.total),
        (ItemRef::Task(task), 1, 2)
    );
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.short(Button::A, 7_000);
    assert_eq!(tones(&rig.effects[before..]), 0, "no second tone");
    let shown = rig.app.reminder_shown().expect("second");
    assert_eq!(
        (shown.item, shown.position, shown.total),
        (ItemRef::Event(event), 2, 2)
    );
    assert_eq!(rig.app.screen(), Screen::Reminder { event: true });
    rig.short(Button::A, 8_000);
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn later_snoozes_for_the_snooze_time_and_the_alarm_follows_it() {
    let (mut rig, task) = alerting();
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.short(Button::A, 7_000);
    let fx = ack_all(&mut rig, 7_300);
    let sent = ops(&rig.effects[before..]);
    assert_eq!(
        appends(&rig.effects[before..])[0].src,
        Some(Src::Device),
        "the device's own change"
    );
    let Some(Op::Reminder {
        state: ReminderStateRow::Snoozed(until),
        ..
    }) = sent.first().cloned()
    else {
        panic!("a snooze record: {sent:?}");
    };
    let expected = NOON + (P_REMIND_SNOOZE.get() / 1000) as i64;
    assert!((until - expected).abs() <= 2, "{until} against {expected}");
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(
        state(&rig, ItemRef::Task(task), 0),
        ReminderState::Snoozed(UnixSecs::new(until))
    );
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(until))]);
}

#[test]
fn a_snoozed_reminder_alerts_again_when_the_snooze_ends() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake(agenda, 5);
    rig.app.ui.sleep = Millis::from_secs(1_000_000);
    rig.advance_to(6_000);
    ack_all(&mut rig, 6_000);
    rig.short(Button::A, 7_000);
    ack_all(&mut rig, 7_300);
    assert_eq!(rig.app.screen(), Screen::Home);
    let snooze = P_REMIND_SNOOZE.get();
    let before = rig.effects.len();
    rig.advance_to(7_000 + snooze - 1_000);
    assert_eq!(rig.app.screen(), Screen::Home, "not before");
    rig.advance_to(7_000 + snooze + 3_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert_eq!(tones(&rig.effects[before..]), 1);
}

#[test]
fn done_marks_a_task_done_and_ok_on_an_event_only_ends_the_reminder() {
    let (mut rig, task) = alerting();
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.long(Button::B, 7_000);
    let sent = ops(&rig.effects[before..]);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        appends(&rig.effects[before..])[0].src,
        Some(Src::Device),
        "done from the alert is the device's"
    );
    assert!(
        matches!(&sent[0], Op::TaskDone { id, done: true, done_at: Some(_) } if *id == task.get()),
        "{sent:?}"
    );
    ack_all(&mut rig, 7_500);
    assert!(
        rig.app
            .agenda()
            .expect("loaded")
            .task(task)
            .expect("task")
            .done
    );

    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let event = add_event(&mut agenda, &[at_noon_plus(0, z)]);
    let mut rig = awake(agenda, 5);
    rig.advance_to(6_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: true });
    assert_eq!(rig.app.labels().b[1], Some(crate::nav::Label::Ok));
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.long(Button::B, 7_000);
    assert_eq!(
        ops(&rig.effects[before..]),
        [reminder_op(
            ItemRow::Event(event.get()),
            ReminderStateRow::Dismissed
        )]
    );
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn a_long_a_dismisses() {
    let (mut rig, task) = alerting();
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.long(Button::A, 7_000);
    assert_eq!(
        ops(&rig.effects[before..]),
        [reminder_op(
            ItemRow::Task(task.get()),
            ReminderStateRow::Dismissed
        )]
    );
    ack_all(&mut rig, 8_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(
        state(&rig, ItemRef::Task(task), 0),
        ReminderState::Dismissed
    );
}

#[test]
fn b_short_and_the_chords_are_ignored_on_the_reminder() {
    let (mut rig, _) = alerting();
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.short(Button::B, 7_000);
    rig.chord_short(8_000);
    rig.chord_long(9_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert!(ops(&rig.effects[before..]).is_empty());
}

#[test]
fn a_press_that_began_before_the_alert_does_not_answer_it() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake(agenda, 5);
    rig.send(5_900, Event::Level(Button::A, Level::Pressed));
    rig.advance_to(6_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    rig.send(6_050, Event::Level(Button::A, Level::Released));
    rig.advance_to(6_400);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
}

#[test]
fn unanswered_it_sleeps_after_the_list_time_and_does_not_ring_again() {
    let (mut rig, task) = alerting();
    ack_all(&mut rig, 6_000);
    let before = rig.effects.len();
    rig.advance_to(6_000 + P_SLEEP_LIST.get() + 100);
    let fx = rig.effects[before..].to_vec();
    assert!(has_sleep(&fx), "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::Standby);
    assert_eq!(tones(&fx), 0);
    assert_eq!(state(&rig, ItemRef::Task(task), 0), ReminderState::Alerted);
    assert!(rig.app.reminder_shown().is_none());
}

#[test]
fn the_sleep_waits_for_a_reminder_record_that_is_on_its_way() {
    let (mut rig, _) = alerting();
    let before = rig.effects.len();
    rig.advance_to(6_000 + P_SLEEP_LIST.get() + 100);
    assert!(
        !has_sleep(&rig.effects[before..]),
        "the append is not acknowledged"
    );
    ack_all(&mut rig, 6_000 + P_SLEEP_LIST.get() + 100);
    rig.advance_to(6_000 + 2 * P_SLEEP_LIST.get());
    assert!(has_sleep(&rig.effects[before..]));
}

#[test]
fn records_wait_for_the_one_in_flight_and_a_refused_one_is_dropped() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    add_event(&mut agenda, &[at_noon_plus(0, z)]);
    let mut rig = awake(agenda, 5);
    rig.advance_to(6_000);
    // two `Alerted` records: one in flight, one waiting
    assert_eq!(appends(&rig.effects).len(), 1);
    ack_all(&mut rig, 6_000);
    assert_eq!(appends(&rig.effects).len(), 2);
    assert_eq!(rig.app.agenda_seq(), 2);
    // the task goes away while its reminder is on show
    rig.app.reminder.alerts.front_mut().expect("shown").index = 9;
    let before = rig.effects.len();
    rig.short(Button::A, 7_000);
    assert!(ops(&rig.effects[before..]).is_empty(), "refused, dropped");
    assert!(rig.app.reminder.ops.is_empty());
}

#[test]
fn a_reminder_found_late_but_within_the_window_alerts_and_an_older_one_is_missed_silently() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let recent = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let old = add_task(&mut agenda, &[at_day(25, z)], None);
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_utc(Some(UnixSecs::new(NOON + 3 * 3600)));
    let before = rig.effects.len();
    rig.store(1_100, loaded(agenda));
    let fx = rig.effects[before..].to_vec();
    assert_eq!(tones(&fx), 1, "the recent one alerts");
    let sent = ops(&fx);
    assert_eq!(
        sent,
        [reminder_op(
            ItemRow::Task(old.get()),
            ReminderStateRow::Missed
        )]
    );
    ack_all(&mut rig, 1_100);
    let sent = ops(&rig.effects[before..]);
    assert!(sent.contains(&reminder_op(
        ItemRow::Task(recent.get()),
        ReminderStateRow::Alerted
    )));
    assert_eq!(state(&rig, ItemRef::Task(old), 0), ReminderState::Missed);
}

#[test]
fn a_done_task_never_alerts() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    agenda.task_mut(task).expect("task").done = true;
    let mut rig = awake(agenda, 5);
    rig.advance_to(8_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.alarm(at(8_000)), Some(None));
}

// --- during a capture and a playback ---------------------------------------------------------

#[test]
fn during_a_capture_nothing_alerts_until_it_is_over() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake(agenda, 5);
    rig.long(Button::A, 1_500);
    rig.store(
        2_350,
        StoreEvent::CaptureReady {
            id: id(4),
            started_at: Some(UnixSecs::new(NOON)),
            free_bytes: 1 << 30,
        },
    );
    rig.audio(2_450, AudioEvent::CaptureStarted);
    assert_eq!(rig.app.screen(), Screen::Recording);
    let before = rig.effects.len();
    rig.advance_to(7_000);
    assert_eq!(rig.app.screen(), Screen::Recording);
    assert_eq!(tones(&rig.effects[before..]), 0, "no tone during a capture");
    assert!(ops(&rig.effects[before..]).is_empty());
    rig.audio(
        7_100,
        AudioEvent::CaptureFinished {
            id: id(4),
            samples: 10,
            end: CaptureEnd::User,
            kept: false,
        },
    );
    rig.advance_to(8_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert_eq!(tones(&rig.effects[before..]), 1);
}

#[test]
fn during_a_playback_it_pauses_for_the_tone_and_stays_paused_after_the_answer() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = playing();
    rig.app.set_utc(Some(UnixSecs::new(NOON - 5)));
    rig.store(3_800, loaded(agenda));
    let before = rig.effects.len();
    rig.advance_to(3_800 + 5_000);
    let fx = rig.effects[before..].to_vec();
    let pause = fx
        .iter()
        .position(|e| *e == Effect::Audio(AudioCmd::Pause))
        .expect("paused first");
    let tone = fx
        .iter()
        .position(|e| matches!(e, Effect::Audio(AudioCmd::Tone(_))))
        .expect("tone");
    assert!(pause < tone, "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    ack_all(&mut rig, 9_000);
    rig.short(Button::A, 10_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert_eq!(rig.app.play_state(), PlayState::Paused);
}

// --- the alarm wake --------------------------------------------------------------------------

fn alarm_wake(agenda: Agenda, queued: bool) -> (Rig, Vec<Effect>) {
    alarm_wake_with(agenda, queued, Reminders::Always)
}

fn alarm_wake_with(agenda: Agenda, queued: bool, reminders: Reminders) -> (Rig, Vec<Effect>) {
    let mut info = boot();
    info.ui_settings.reminders = reminders;
    info.wake = Wake::Alarm;
    let mut rig = Rig::new(info);
    rig.app.set_organise(false);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.start(0);
    rig.store(300, StoreEvent::Index(None));
    if queued {
        rig.store(310, StoreEvent::TxStates(vec![queued_entry(2)]));
    }
    let fx = rig.store(
        400,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(!fx.contains(&Effect::Render), "no frame before the verdict");
    assert_eq!(rig.app.screen(), Screen::Boot);
    assert!(fx.contains(&Effect::Store(StoreCmd::Agenda(AgendaStore::Load))));
    let before = rig.effects.len();
    rig.store(500, loaded(agenda));
    let fx = rig.effects[before..].to_vec();
    (rig, fx)
}

pub(super) fn net(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Net(_)))
}

#[test]
fn an_alarm_wake_with_nothing_due_sets_the_alarm_again_and_sleeps_with_no_tone_and_no_frame() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_day(30, z)], None);
    let (rig, fx) = alarm_wake(agenda, true);
    let next = NOON + 3 * 86_400 - 3 * 3600;
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(next))]);
    assert!(!fx.contains(&Effect::Render), "{fx:?}");
    assert_eq!(tones(&fx), 0);
    assert_eq!(
        fx.last(),
        Some(&Effect::EnterDeepSleep(SleepReason::Rearm)),
        "{fx:?}"
    );
    assert!(!net(&fx), "no session for a silent wake");
    assert!(appends(&fx).is_empty());
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn an_alarm_wake_with_a_reminder_due_shows_the_alert_as_the_first_frame() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let (mut rig, fx) = alarm_wake(agenda, true);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert_eq!(tones(&fx), 1);
    assert_eq!(fx.iter().filter(|e| **e == Effect::Render).count(), 1);
    assert!(net(&fx), "the wake trigger follows: {fx:?}");
    assert!(!has_sleep(&fx));
    ack_all(&mut rig, 500);
    rig.short(Button::A, 2_000);
    assert_eq!(rig.app.screen(), Screen::Home, "back to Home as any wake");
}

#[test]
fn an_alarm_wake_with_only_a_missed_reminder_is_an_ordinary_wake() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_day(20, z)], None);
    let (rig, fx) = alarm_wake(agenda, true);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(tones(&fx), 0);
    assert!(fx.contains(&Effect::Render));
    assert!(net(&fx));
    assert_eq!(appends(&fx).len(), 1, "the mark");
}

#[test]
fn an_alarm_wake_whose_agenda_cannot_be_read_is_an_ordinary_wake() {
    let mut info = boot();
    info.wake = Wake::Alarm;
    let mut rig = Rig::new(info);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.start(0);
    rig.store(300, StoreEvent::Index(None));
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    assert_eq!(rig.app.screen(), Screen::Boot);
    let fx = rig.store(500, StoreEvent::AgendaFailed(AgendaFailure::Load));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(fx.contains(&Effect::Render));
}

#[test]
fn an_alarm_wake_without_a_known_time_is_an_ordinary_wake() {
    let mut info = boot();
    info.wake = Wake::Alarm;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.store(300, StoreEvent::Index(None));
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    let fx = rig.store(500, loaded(Agenda::new()));
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(fx.contains(&Effect::Render));
}

// --- a moved item ----------------------------------------------------------------------------

#[test]
fn a_reschedule_moves_the_relative_reminders_back_to_pending_in_the_journal_apply() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let due = When {
        date: day(27),
        clock: Some(Clock::new(15, 0).expect("a time")),
        zone: z,
    };
    let task = add_task(
        &mut agenda,
        &[ReminderSpec::Before(30), at_day(26, z), at_noon_plus(5, z)],
        Some(due),
    );
    let item = ItemRef::Task(task);
    let list = agenda.task(task).expect("task").body.reminders;
    for i in 0..3 {
        crate::agenda::reminder::set_state(&mut agenda, item, i, ReminderState::Alerted)
            .expect("there");
    }
    let when = |d: &str| WhenRow {
        date: d.to_owned(),
        time: Some("15:00".to_owned()),
        zone: "UTC".to_owned(),
    };
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: NOON,
        op: Op::Commit {
            memo: MemoRow {
                memo: 7,
                title: "Memo".to_owned(),
                summary: vec![],
                labels: vec![],
                people: vec![],
                projects: vec![],
                tasks: vec![],
                events: vec![],
                changes: vec![1],
                notes: vec![],
                model: "test-model".to_owned(),
                schema: 2,
                at: NOON,
                usage: None,
            },
            outcome: Outcome {
                changes: vec![ChangeRow {
                    id: 1,
                    memo: 7,
                    kind: ChangeKindRow::RescheduleTask,
                    item: ItemRow::Task(task.get()),
                    title: String::new(),
                    phrase: String::new(),
                    before: FieldsRow::Due(Some(when("2026-10-27"))),
                    after: FieldsRow::Due(Some(when("2026-10-28"))),
                    at: NOON,
                    stamp: NOON,
                    undone: false,
                    more: Vec::new(),
                }],
                ..Outcome::default()
            },
        },
    };
    apply(&mut agenda, &record).expect("applies");
    let states: Vec<_> = agenda.reminders(list).iter().map(|r| r.state).collect();
    assert_eq!(
        states,
        [
            ReminderState::Pending,
            ReminderState::Alerted,
            ReminderState::Pending
        ],
        "the relative one and the one on the old due day follow the item, the one \
         of another day stays"
    );
    let specs: Vec<_> = agenda.reminders(list).iter().map(|r| r.spec).collect();
    assert_eq!(specs[1], at_day(26, z));
    assert_eq!(
        specs[2],
        ReminderSpec::At {
            date: day(28),
            clock: Clock::new(12, 5).expect("a time"),
            zone: z
        }
    );
}

// --- REMINDERS on or off ------------------------------------

/// [`awake`] with `REMINDERS` as the flash holds it at the boot.
fn awake_with(agenda: Agenda, before: i64, reminders: Reminders) -> Rig {
    let mut info = boot();
    info.ui_settings.reminders = reminders;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(1_000, 3);
    rig.app.set_utc(Some(UnixSecs::new(NOON - before)));
    rig.store(1_100, loaded(agenda));
    rig
}

fn at_clock(d: u8, hour: u8, minute: u8, zone: Sym) -> ReminderSpec {
    ReminderSpec::At {
        date: day(d),
        clock: Clock::new(hour, minute).expect("a time"),
        zone,
    }
}

/// `REMINDERS` row of Settings, pressed by the buttons: the chord opens Settings, nine B shorts
/// reach the row, B long flips it. Returns the effects of the B long.
fn press_reminders_row(rig: &mut Rig, t: u64) -> Vec<Effect> {
    rig.chord_long(t);
    assert!(rig.app.screen().is_settings());
    for i in 0..9 {
        rig.short(Button::B, t + 1_000 + i * 600);
    }
    let rows = crate::settings::tree::rows(
        crate::settings::tree::SettingsLevel::Top,
        &rig.app.ui,
        rig.app.settings_present(),
    );
    assert_eq!(
        rows[rig.app.path().current().cursor],
        crate::view::SettingKey::Reminders
    );
    rig.long(Button::B, t + 6_000)
}

#[test]
fn off_no_alarm_is_set_and_nothing_wakes_or_rings_when_a_reminder_comes() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(10, z)], None);
    let mut rig = Rig::new({
        let mut info = boot();
        info.ui_settings.reminders = Reminders::Off;
        info
    });
    rig.start(0);
    rig.load(1_000, 3);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.store(1_100, loaded(agenda));
    assert_eq!(alarms(&rig.effects), [None], "no alarm, once");
    assert_eq!(rig.app.alarm(at(1_100)), Some(None));
    assert_eq!(rig.app.reminder.deadline(), None, "nor an awake deadline");
    // the reminder's moment passes while the device is awake: no tone, no screen, no record
    let before = rig.effects.len();
    rig.advance_to(1_000 + 11 * 60_000);
    let fx = rig.effects[before..].to_vec();
    assert_eq!(tones(&fx), 0);
    assert!(appends(&fx).is_empty());
    assert!(!matches!(rig.app.screen(), Screen::Reminder { .. }));
    assert!(
        !alarms(&rig.effects).iter().any(Option::is_some),
        "not even at the sleep: {:?}",
        alarms(&rig.effects)
    );
    // the reminder is still stored, still pending: shown on its item and on the page
    assert_eq!(state(&rig, ItemRef::Task(task), 0), ReminderState::Pending);
    let agenda = rig.app.agenda().expect("loaded");
    let list = agenda.task(task).expect("task").body.reminders;
    assert_eq!(agenda.reminders(list).len(), 1);
}

#[test]
fn off_every_sleep_hands_over_no_alarm_and_the_index_gives_none() {
    use crate::agenda::index::Index;
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_noon_plus(40, z)], None);
    let index = Index::build(&agenda, UnixSecs::new(NOON), &UTC).expect("a date");
    let mut info = boot();
    info.ui_settings.reminders = Reminders::Off;
    let mut rig = Rig::new(info);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.start(0);
    let fx = rig.store(300, StoreEvent::Index(Some(index)));
    assert_eq!(alarms(&fx), [None], "the index's reminder is not an alarm");
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.store(500, loaded(agenda));
    rig.advance_to(10_000);
    let fx = rig.send(20_000, Event::Tick);
    assert!(!alarms(&fx).iter().any(Option::is_some), "{fx:?}");
    rig.advance_to(1_000_000);
    assert_eq!(rig.app.alarm(at(1_000_000)), Some(None));
}

#[test]
fn off_an_alarm_wake_with_a_reminder_due_alerts_nothing_and_sleeps_silently() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let (rig, fx) = alarm_wake_with(agenda, true, Reminders::Off);
    assert_eq!(tones(&fx), 0);
    assert!(appends(&fx).is_empty(), "alerted and missed nothing");
    assert_eq!(alarms(&fx), [None]);
    assert_eq!(fx.last(), Some(&Effect::EnterDeepSleep(SleepReason::Rearm)));
    assert!(!fx.contains(&Effect::Render));
    assert_eq!(state(&rig, ItemRef::Task(task), 0), ReminderState::Pending);
}

#[test]
fn off_nothing_is_found_missed_either() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_day(20, z)], None);
    let (rig, fx) = alarm_wake_with(agenda, true, Reminders::Off);
    assert!(appends(&fx).is_empty(), "no missed mark");
    assert_eq!(rig.app.screen(), Screen::Standby);
}

#[test]
fn turned_off_the_alarm_is_taken_back_and_the_reminder_does_not_ring() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let task = add_task(&mut agenda, &[at_noon_plus(30, z)], None);
    let mut rig = awake(agenda, 0);
    assert_eq!(
        rig.app.alarm(at(1_100)),
        Some(Some(UnixSecs::new(NOON + 1_800)))
    );
    let fx = press_reminders_row(&mut rig, 2_000);
    assert_eq!(rig.app.ui_settings().reminders, Reminders::Off);
    assert_eq!(
        alarms(&fx),
        [None],
        "the clock chip's alarm is cleared at once"
    );
    assert_eq!(rig.app.reminder.deadline(), None);
    let before = rig.effects.len();
    rig.advance_to(1_000 + 31 * 60_000);
    assert_eq!(tones(&rig.effects[before..]), 0);
    assert_eq!(state(&rig, ItemRef::Task(task), 0), ReminderState::Pending);
}

#[test]
fn turned_on_again_nothing_from_the_time_it_was_off_is_alerted_or_missed_and_the_next_one_is_the_alarm(
) {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    // 11:50 would alert, two days ago would be missed, 12:10 is still to come
    let would_alert = add_task(&mut agenda, &[at_clock(27, 11, 50, z)], None);
    let would_miss = add_task(&mut agenda, &[at_day(25, z)], None);
    let next = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake_with(agenda, 12, Reminders::Off);
    assert_eq!(rig.app.alarm(at(1_100)), Some(None));
    let before = rig.effects.len();
    let fx = press_reminders_row(&mut rig, 2_000);
    let since = rig.app.ui_settings().reminders;
    let Reminders::Since(turned_on) = since else {
        panic!("on since now, not {since:?}");
    };
    assert!(
        turned_on.get() >= NOON - 12 && turned_on.get() < NOON,
        "{turned_on:?}"
    );
    assert_eq!(
        crate::settings::SettingsChange::Reminders(since).stored_ui(),
        Some(crate::settings::StoredUi::Reminders(turned_on.get() as u32)),
        "`rem = now`"
    );
    ack_all(&mut rig, 9_000);
    let all = rig.effects[before..].to_vec();
    assert_eq!(tones(&all), 0, "nothing alerted");
    assert!(
        ops(&all).is_empty(),
        "nothing marked alerted or missed: {all:?}"
    );
    assert!(rig.app.screen().is_settings());
    assert_eq!(
        alarms(&fx),
        [Some(UnixSecs::new(NOON))],
        "the next future one"
    );
    assert_eq!(
        state(&rig, ItemRef::Task(would_alert), 0),
        ReminderState::Pending
    );
    assert_eq!(
        state(&rig, ItemRef::Task(would_miss), 0),
        ReminderState::Pending
    );
    // and it rings when its moment comes
    rig.advance_to(1_000 + 13_000);
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    assert_eq!(tones(&rig.effects[before..]), 1);
    let _ = next;
}

#[test]
fn a_reminder_due_after_the_moment_it_was_turned_on_is_alerted_one_before_it_is_not() {
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let before_it = add_task(&mut agenda, &[at_clock(27, 11, 59, z)], None);
    let after_it = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
    let mut rig = awake_with(agenda, 0, Reminders::Since(UnixSecs::new(NOON)));
    assert_eq!(rig.app.screen(), Screen::Reminder { event: false });
    ack_all(&mut rig, 1_200);
    let sent = ops(&rig.effects);
    assert_eq!(
        sent,
        [reminder_op(
            ItemRow::Task(after_it.get()),
            ReminderStateRow::Alerted
        )]
    );
    assert_eq!(
        state(&rig, ItemRef::Task(before_it), 0),
        ReminderState::Pending
    );
}

#[test]
fn an_unset_clock_turns_reminders_on_since_the_start_of_time() {
    let mut rig = Rig::new({
        let mut info = boot();
        info.clock = ClockState::NotSet;
        info.ui_settings.reminders = Reminders::Off;
        info
    });
    rig.start(0);
    rig.load(1_000, 3);
    press_reminders_row(&mut rig, 2_000);
    assert_eq!(
        rig.app.ui_settings().reminders,
        Reminders::Since(UnixSecs::new(1))
    );
    let _ = SettingsChange::Reminders(Reminders::Off);
}

// --- reminders from the other side -------------------------------

/// Marks the reminders of `item`'s list as the other side's and links the item through `slot`.
fn from_the_other_side(agenda: &mut Agenda, item: ItemRef, slot: crate::connect::Slot) {
    let text = agenda.add_text("remote").expect("room");
    let link = crate::connect::Link {
        slot,
        epoch: crate::connect::Epoch::new(1).expect("an epoch"),
        id: text,
        version: text,
        ds: UnixSecs::new(0),
        href: text,
        occ: text,
    };
    let list = match item {
        ItemRef::Task(id) => {
            let task = agenda.task_mut(id).expect("task");
            task.link = Some(link);
            task.body.reminders
        }
        ItemRef::Event(id) => {
            let event = agenda.event_mut(id).expect("event");
            event.link = Some(link);
            event.reminders
        }
    };
    for reminder in agenda.reminders_mut(list) {
        reminder.other = true;
    }
}

fn flip(rig: &mut Rig, t: u64, remind: Remind) -> Vec<Effect> {
    let mut fx = Vec::new();
    rig.app.set_remind(at(t), remind, &mut fx);
    rig.effects.extend(fx.clone());
    fx
}

#[test]
fn a_switch_sets_or_clears_the_one_alarm_without_a_read() {
    let mut agenda = Agenda::new();
    let event = add_event(&mut agenda, &[ReminderSpec::Before(15)]);
    let start = When {
        date: day(27),
        clock: Some(Clock::new(13, 0).expect("a time")),
        zone: zone(&mut agenda),
    };
    agenda.event_mut(event).expect("event").start = Some(start);
    from_the_other_side(
        &mut agenda,
        ItemRef::Event(event),
        crate::connect::Slot::Cal,
    );
    let mut rig = awake(agenda, 0);
    assert_eq!(rig.app.remind(), Remind::OFF);
    assert_eq!(rig.app.alarm(at(1_100)), Some(None), "off: no alarm for it");
    assert!(rig.app.reminder.deadline().is_none());

    let fx = flip(&mut rig, 2_000, Remind::new(false, true));
    assert!(
        fx.is_empty(),
        "the Tasks switch is not this event's: {fx:?}"
    );

    let fx = flip(&mut rig, 2_100, Remind::new(true, false));
    let next = UnixSecs::new(NOON + 3_600 - 15 * 60);
    assert_eq!(
        fx,
        [Effect::SetAlarm(Some(next))],
        "one alarm, nothing else"
    );
    assert_eq!(rig.app.alarm(at(2_200)), Some(Some(next)));
    assert!(
        rig.app.reminder.deadline().is_some(),
        "the awake deadline is the same instant"
    );

    let fx = flip(&mut rig, 2_300, Remind::OFF);
    assert_eq!(fx, [Effect::SetAlarm(None)]);
    assert!(rig.app.reminder.deadline().is_none());
    assert!(
        flip(&mut rig, 2_400, Remind::OFF).is_empty(),
        "unchanged: nothing"
    );
}

#[test]
fn a_reminder_of_the_other_side_rings_only_with_its_switch_on() {
    let ring = |remind: Option<Remind>| {
        let mut agenda = Agenda::new();
        let z = zone(&mut agenda);
        let task = add_task(&mut agenda, &[at_noon_plus(0, z)], None);
        from_the_other_side(&mut agenda, ItemRef::Task(task), crate::connect::Slot::Task);
        let mut rig = awake(agenda, 5);
        if let Some(remind) = remind {
            flip(&mut rig, 1_200, remind);
        }
        let before = rig.effects.len();
        rig.advance_to(6_000);
        let fx = rig.effects[before..].to_vec();
        (tones(&fx), ops(&fx).len(), rig.app.screen())
    };
    assert_eq!(
        ring(None),
        (0, 0, Screen::Home),
        "off: no tone, no record, no screen"
    );
    assert_eq!(
        ring(Some(Remind::new(true, false))).0,
        0,
        "the Calendar's switch is not its"
    );
    let (tones, records, screen) = ring(Some(Remind::new(false, true)));
    assert_eq!((tones, records), (1, 1));
    assert_eq!(screen, Screen::Reminder { event: false });
}

#[test]
fn the_index_filters_the_other_side_s_reminders_by_the_switches() {
    use crate::agenda::index::Index;
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    let theirs = add_task(&mut agenda, &[at_noon_plus(20, z)], None);
    from_the_other_side(
        &mut agenda,
        ItemRef::Task(theirs),
        crate::connect::Slot::Task,
    );
    add_task(&mut agenda, &[at_noon_plus(40, z)], None);
    let index = Index::build(&agenda, UnixSecs::new(NOON), &UTC).expect("a date");
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.start(0);
    let fx = rig.store(300, StoreEvent::Index(Some(index)));
    assert_eq!(
        alarms(&fx),
        [Some(UnixSecs::new(NOON + 2_400))],
        "the device's own"
    );
    let fx = flip(&mut rig, 400, Remind::new(false, true));
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(NOON + 1_200))]);
    let fx = flip(&mut rig, 500, Remind::OFF);
    assert_eq!(alarms(&fx), [Some(UnixSecs::new(NOON + 2_400))]);
}
