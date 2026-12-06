// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the remote item plan: the table of cases, the conflicts, the fields and the keep rule.

mod deletes;
mod fields;
mod first;
mod keep;
mod occurrences;
mod pending;
mod plan;
mod prop;
mod record;

use super::{Env, Held, Made, Plan, Row};
use crate::agenda::journal::{
    BodyRow, EndRow, EventRow, LinkRow, OriginRow, ReminderRow, ReminderSpecRow, ReminderStateRow,
    SourceRow, TaskRow,
};
use crate::connect::conv::{RemoteFields, RemoteItem, RemoteRef, When};
use crate::connect::{Epoch, Kind, Slot};
use crate::date::{CivilDate, Clock};
use crate::time::UnixSecs;

/// The device's clock in the tests, 2026-11-15 10:00 UTC.
pub(super) const NOW: i64 = 1_794_045_600;
/// The time of the last sync of an item in the tests, an hour earlier.
pub(super) const SYNCED: i64 = NOW - 3_600;

pub(super) fn epoch() -> Epoch {
    Epoch::new(0x3f9a_1c22).unwrap()
}

pub(super) fn env(slot: Slot, kind: Kind) -> Env<'static> {
    Env {
        slot,
        kind,
        epoch: epoch(),
        zone: "Europe/Berlin",
        now: UnixSecs::new(NOW),
        project: None,
        first: false,
    }
}

pub(super) fn tasks(kind: Kind) -> Env<'static> {
    env(Slot::Task, kind)
}

pub(super) fn events(kind: Kind) -> Env<'static> {
    env(Slot::Cal, kind)
}

pub(super) fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

pub(super) fn at(h: u8, m: u8) -> Option<Clock> {
    Clock::new(h, m)
}

pub(super) fn when(d: CivilDate, time: Option<Clock>, zone: Option<&str>) -> When {
    When {
        date: d,
        time,
        zone: zone.map(str::to_owned),
    }
}

pub(super) fn link(slot: Slot, id: &str, v: &str, ds: i64) -> LinkRow {
    LinkRow {
        c: slot.number(),
        e: epoch(),
        id: id.to_owned(),
        v: v.to_owned(),
        ds,
        h: String::new(),
        o: String::new(),
    }
}

/// A task of the device, synced an hour ago and not changed since.
pub(super) fn task_row(title: &str) -> TaskRow {
    TaskRow {
        id: 7,
        body: BodyRow {
            title: title.to_owned(),
            description: String::new(),
            project_id: 1,
            labels: Vec::new(),
            priority: 0,
            due_date: None,
            due_time: None,
            zone: None,
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: Vec::new(),
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Page,
        created: SYNCED - 100,
        changed: SYNCED,
        remote_id: String::new(),
        link: Some(link(Slot::Task, "t-1", "v1", SYNCED)),
    }
}

pub(super) fn event_row(title: &str) -> EventRow {
    EventRow {
        id: 3,
        title: title.to_owned(),
        start_date: Some("2026-12-01".to_owned()),
        start_time: Some("09:00".to_owned()),
        zone: Some("Europe/Berlin".to_owned()),
        end: EndRow::Until {
            date: "2026-12-01".to_owned(),
            time: Some("10:00".to_owned()),
        },
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source: SourceRow::Page,
        created: SYNCED - 100,
        changed: SYNCED,
        remote_id: String::new(),
        link: Some(link(Slot::Cal, "e-1", "v1", SYNCED)),
    }
}

pub(super) fn before(minutes: u32) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::Before(minutes),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

pub(super) fn remote_task(id: &str, v: &str, title: &str) -> RemoteItem {
    RemoteItem::new(
        RemoteRef::new(id, v),
        RemoteFields {
            title: title.to_owned(),
            ..RemoteFields::default()
        },
    )
}

pub(super) fn remote_event(id: &str, v: &str, title: &str) -> RemoteItem {
    let mut item = remote_task(id, v, title);
    item.fields.start = Some(when(date(2026, 12, 1), at(9, 0), Some("Europe/Berlin")));
    item.fields.end = Some(when(date(2026, 12, 1), at(10, 0), Some("Europe/Berlin")));
    item
}

pub(super) fn held_task<'a>(row: &'a TaskRow) -> Held<'a> {
    Held::Task { row, tags: &[] }
}

pub(super) fn task_of(plan: &Plan) -> &TaskRow {
    match plan.made().map(|m: &Made| &m.row) {
        Some(Row::Task(t)) => t,
        _ => panic!("no task in {plan:?}"),
    }
}

pub(super) fn event_of(plan: &Plan) -> &EventRow {
    match plan.made().map(|m: &Made| &m.row) {
        Some(Row::Event(e)) => e,
        _ => panic!("no event in {plan:?}"),
    }
}
