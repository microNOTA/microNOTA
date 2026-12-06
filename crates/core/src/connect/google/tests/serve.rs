// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the driver is given: the row's setup, the three arms and the shapes a read is told through.

use super::*;
use crate::connect::google::{lists, push, read as serve_read, Setup};
use crate::connect::phase::{Puts, ReadAsk};
use crate::connect::{Chosen, ConnState, Slot};

fn settings(kind: Kind) -> ConnSettings {
    ConnSettings::new(kind, epoch())
}

fn state(calendar: Option<&str>) -> ConnState {
    let mut state = ConnState::new(Kind::Google, epoch(), UnixSecs::new(NOW));
    state.cal = calendar.map(|id| Chosen {
        id: id.to_owned(),
        name: "Team".to_owned(),
    });
    state
}

fn setup(slot: Slot, calendar: Option<&str>) -> Setup {
    Setup::new(
        slot,
        &settings(Kind::Google),
        &state(calendar),
        "Europe/Berlin",
        UnixSecs::new(NOW),
    )
    .unwrap()
}

#[test]
fn a_setup_is_googles_alone_and_needs_a_zone_the_table_knows() {
    for kind in [Kind::Microsoft, Kind::CalDav] {
        assert!(Setup::new(
            Slot::Cal,
            &settings(kind),
            &state(None),
            "Europe/Berlin",
            UnixSecs::new(NOW)
        )
        .is_none());
    }
    assert!(Setup::new(
        Slot::Cal,
        &settings(Kind::Google),
        &state(None),
        "Mars/Olympus_Mons",
        UnixSecs::new(NOW)
    )
    .is_none());
    let hosts = Setup::hosts(&settings(Kind::Google)).unwrap();
    assert!(hosts.allows(setup(Slot::Cal, None).api.host()));
}

#[test]
fn the_calendar_row_has_all_three_arms_and_reads_nothing_until_a_calendar_is_chosen() {
    let cal = setup(Slot::Cal, Some(CAL));
    assert!(push(&cal, Puts::new()).is_some());
    assert!(serve_read(&cal, &ReadAsk::default()).is_some());
    assert!(lists(&cal).is_some());
    // a calendar row that chose no calendar reads nothing
    assert!(serve_read(&setup(Slot::Cal, None), &ReadAsk::default()).is_none());
}

#[test]
fn a_read_by_the_order_of_a_setup_asks_for_the_days_of_the_clock_and_ends_with_the_cursor_of_it() {
    let cal = setup(Slot::Cal, Some(CAL));
    let mut reading = serve_read(&cal, &ReadAsk::default()).unwrap();
    let mut net = Google::new().on(Verb::Get, CAL_PATH, page(&events_of(1), None));
    let hosts = hosts();
    loop {
        match reading.step() {
            Step::Send(request) => exchange(&mut *reading, &hosts, &mut net, &request),
            Step::Items(_) => {}
            Step::Done => break,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        net.sent[0].param("timeMin").as_deref(),
        Some("2026-11-11T23:00:00Z")
    );
    let end = reading.finished();
    assert!(!end.full);
    assert_eq!(
        end.cursor.map(|c| (c.token, c.since)),
        Some((Some("2027-02-17".to_owned()), Some(NOW)))
    );
}

fn events_of(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            event(
                &format!("e{i:03}"),
                "Event",
                "2026-11-25T09:00:00+01:00",
                "2026-11-25T10:00:00+01:00",
            )
        })
        .collect()
}
