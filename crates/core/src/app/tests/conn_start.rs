// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors on the transcription wake trigger: an alarm wake that turns out to be an ordinary one releases the trigger, and
//! that must not start a session for changes that wait, however long the changes have been known. The sim never makes the
//! case (the release comes in the event that loads the agenda, before the count), so the events are delivered here in the
//! order that makes it: a record in flight holds the look at the agenda back until after the count.

use super::reminder::{add_task, at_day, loaded, net, zone, NOON};
use super::*;
use crate::agenda::journal::{Op, Record};
use crate::agenda::model::Agenda;
use crate::connect::{ConnEvent, ConnSettings, ConnState, Epoch, Kind, ListChoice, Slot};
use crate::settings::ZoneName;

/// A connection that was set up and read in the past, with its default list.
fn read_state(epoch: Epoch) -> ConnState {
    let mut state = ConnState::new(Kind::CalDav, epoch, UnixSecs::new(0));
    state.lists.push(ListChoice {
        id: "L-default".to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    });
    state.read_done(UnixSecs::new(NOON - 3_000));
    state
}

/// An alarm wake of a device whose Tasks row is connected. The agenda holds one task with a missed reminder (so the wake
/// is an ordinary one) that was never sent, and a record is in flight when the agenda arrives. Returns the rig and the
/// effects of the event that ends the wait.
fn alarm_wake() -> (Rig, Vec<Effect>) {
    let mut info = boot();
    info.wake = Wake::Alarm;
    let mut rig = Rig::new(info);
    rig.app.set_utc(Some(UnixSecs::new(NOON)));
    rig.app
        .set_zone_name(Some(ZoneName::parse("UTC").expect("a zone")));
    let epoch = Epoch::new(0x3f9a_1c22).expect("an epoch");
    let mut settings = ConnSettings::new(Kind::CalDav, epoch);
    settings.url = "https://dav.example.com/".to_owned();
    settings.user = "me".to_owned();
    rig.app.set_connections([None, Some(settings)]);
    rig.start(0);
    rig.store(300, StoreEvent::Index(None));
    rig.store(
        350,
        StoreEvent::Conn(ConnEvent::Loaded {
            slot: Slot::Task,
            state: Ok(Box::new(read_state(epoch))),
        }),
    );
    rig.store(400, StoreEvent::ListLoaded { ids: vec![id(1)] });
    rig.app.agenda_books.appends.push_back(Record {
        seq: 1,
        at: NOON,
        src: None,
        cmd: None,
        op: Op::TaskDelete { id: 99 },
    });
    let mut agenda = Agenda::new();
    let z = zone(&mut agenda);
    add_task(&mut agenda, &[at_day(20, z)], None);
    rig.store(500, loaded(agenda));
    assert_eq!(
        rig.app.conn_work().slot(Slot::Task).waiting,
        1,
        "the control: the change is counted while the wake is still held"
    );
    assert_eq!(rig.app.screen(), Screen::Boot, "and the wake is held");
    let fx = rig.store(
        600,
        StoreEvent::Appended {
            seq: 1,
            journal_len: 10,
        },
    );
    (rig, fx)
}

#[test]
fn an_ordinary_alarm_wake_released_after_the_count_starts_no_session_for_the_changes_that_wait() {
    let (rig, fx) = alarm_wake();
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "the control: the wake was released and the trigger ran: {fx:?}"
    );
    assert!(
        !net(&fx),
        "no session for a connector at an alarm wake: {fx:?}"
    );
}
