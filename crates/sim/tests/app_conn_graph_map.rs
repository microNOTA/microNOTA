// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The mapping for Microsoft, end to end in the `World`: events and tasks both ways through the windowed delta and To
//! Do's, the zones, the occurrences of a series, what stays on the device, conflicts, deletes, the first read that links
//! and what Disconnect leaves.

mod common;

use common::graph::*;
use common::org::{agenda_of, event_named, event_op};
use nota_core::agenda::journal::{EndRow, Op};
use nota_core::connect::First;
use nota_sim::connect::graph::{Event, Route};
use nota_sim::World;

const MONDAY: i64 = common::org::MONDAY;
const DAY: i64 = 86_400;

/// `hour`:00 UTC on 2025-10-`day` for an hour.
fn at(subject: &str, day: i64, hour: i64) -> Event {
    let start = MONDAY - 9 * 3_600 + (day - 6) * DAY + hour * 3_600;
    Event::new(subject, start, start + 3_600)
}

fn event_op_row(world: &World, title: &str) -> nota_core::agenda::journal::EventRow {
    let agenda = agenda_of(world);
    let event = event_named(world, title).expect("the event");
    nota_core::agenda::journal::EventRow::of(agenda, &event)
}

// --- events ------------------------------------------------------------------------------------------------------------------

#[test]
fn and_802_events_go_both_ways_and_a_change_follows_the_later_side() {
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |graph, cal, _| {
            graph.add_event(cal, at("Dentist", 9, 10));
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Dentist", "Lunch"]);
    assert_eq!(event_titles(&world), ["Dentist", "Lunch"]);

    // the device changes Lunch, the other side renames Dentist
    common::dav::edit_event(&mut world, "Lunch", "2025-10-08", |row| {
        row.title = "Team lunch".to_owned();
    });
    let id = graph_of(&world)
        .event_ids(&cal)
        .into_iter()
        .find(|id| graph_of(&world).event(&cal, id).unwrap().subject == "Dentist")
        .unwrap();
    graph_mut(&mut world).set_now(MONDAY + 600);
    graph_mut(&mut world).edit_event(&cal, &id, |e| e.subject = "Dentist at ten".to_owned());
    sync_long(&mut world);
    assert_eq!(
        server_events(&world, &cal),
        ["Dentist at ten", "Team lunch"]
    );
    assert_eq!(event_titles(&world), ["Dentist at ten", "Team lunch"]);
}

#[test]
fn an_undated_event_is_not_sent_and_goes_out_once_it_has_a_date() {
    let Op::EventSet { mut event } = event_op(1, "Plan the trip", "2025-10-08", "12:00", 60) else {
        panic!("an event");
    };
    event.start_date = None;
    event.start_time = None;
    event.zone = None;
    event.end = EndRow::Point;
    let (mut world, cal, _) = signed([Op::EventSet { event }], |_, _, _| {}, First::Send);
    page(&mut world);
    assert!(server_events(&world, &cal).is_empty());
    assert_eq!(graph_of(&world).of(Route::Events).len(), 0);
    common::dav::edit_event_undated(&mut world, "Plan the trip", |row| {
        row.start_date = Some("2025-10-09".to_owned());
        row.start_time = Some("09:00".to_owned());
        row.zone = Some("UTC".to_owned());
    });
    sync_long(&mut world);
    assert_eq!(server_events(&world, &cal), ["Plan the trip"]);
}

#[test]
fn an_event_made_on_the_device_goes_out_whatever_its_date() {
    let (mut world, cal, _) = signed(
        [
            event_op(1, "Next year", "2026-10-08", "12:00", 60),
            event_op(2, "Long ago", "2024-01-08", "12:00", 60),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    assert_eq!(server_events(&world, &cal), ["Long ago", "Next year"]);
}

#[test]
fn all_day_and_several_day_events_keep_their_kind_both_ways() {
    let day = (MONDAY / DAY) * DAY + 3 * DAY;
    let (mut world, cal, _) = signed(
        [event_op(1, "Retreat", "2025-10-14", "09:00", 60)],
        |graph, cal, _| {
            graph.add_event(cal, Event::all_day("Holiday", day, 1));
            graph.add_event(cal, Event::all_day("Conference", day + DAY, 3));
        },
        First::Send,
    );
    page(&mut world);
    let holiday = event_op_row(&world, "Holiday");
    assert!(holiday.start_time.is_none(), "an all-day event has no time");
    let conference = event_op_row(&world, "Conference");
    assert!(conference.start_time.is_none());
    assert!(
        matches!(&conference.end, EndRow::Until { .. } | EndRow::Length(_)),
        "{:?}",
        conference.end
    );
    // an all-day event made on the device is all-day on the other side
    common::dav::edit_event(&mut world, "Retreat", "2025-10-14", |row| {
        row.start_time = None;
        row.end = EndRow::Point;
    });
    sync_long(&mut world);
    let graph = graph_of(&world);
    let retreat = graph
        .event_ids(&cal)
        .into_iter()
        .filter_map(|id| graph.event(&cal, &id).cloned())
        .find(|e| e.subject == "Retreat")
        .expect("Retreat");
    assert!(retreat.all_day);
}

#[test]
fn times_keep_their_meaning_across_zones() {
    let (mut world, cal, _) = signed_in(
        "Europe/Berlin",
        [Op::EventSet {
            event: {
                let Op::EventSet { mut event } = event_op(1, "Lunch", "2025-10-08", "12:00", 60)
                else {
                    panic!("an event");
                };
                event.zone = Some("Europe/Berlin".to_owned());
                event
            },
        }],
        |graph, cal, _| {
            let la = Event::new("Call from LA", MONDAY + 4 * DAY, MONDAY + 4 * DAY + 3_600)
                .with_zone("Pacific Standard Time");
            graph.add_event(cal, la);
        },
        First::Send,
    );
    page(&mut world);
    let lunch = graph_of(&world)
        .event_ids(&cal)
        .into_iter()
        .filter_map(|id| graph_of(&world).event(&cal, &id).cloned())
        .find(|e| e.subject == "Lunch")
        .expect("Lunch");
    // 12:00 in Berlin in October is 10:00 UTC, and the zone travels by its Windows name
    assert_eq!(lunch.start % DAY, 10 * 3_600);
    assert_eq!(lunch.zone, "W. Europe Standard Time");
    let call = event_op_row(&world, "Call from LA");
    assert_eq!(call.zone.as_deref(), Some("America/Los_Angeles"));
}

fn date_at(offset: i64) -> String {
    nota_core::date::CivilDate::new(2025, 10, 6)
        .unwrap()
        .add_days(offset)
        .unwrap()
        .to_string()
}

#[test]
fn a_series_comes_in_as_its_occurrences_in_the_window_and_one_moves_alone() {
    use nota_core::connect::conv::Verb;
    let standup = Event::new("Standup", MONDAY + DAY, MONDAY + DAY + 1_800);
    let mut ids = Vec::new();
    let (mut world, cal, _) = signed(
        [],
        |graph, cal, _| {
            ids = graph.add_series(cal, &standup, 7, 20);
        },
        First::Send,
    );
    page(&mut world);
    // days 1, 8, ... 85 are inside the window (it ends on day 90); 92 is in the margin; the rest is beyond
    let held = agenda_of(&world)
        .events()
        .filter(|e| agenda_of(&world).text(e.title) == "Standup")
        .count();
    assert_eq!(
        held, 13,
        "one event per occurrence in the window and none outside it"
    );
    let before: Vec<(String, i64)> = ids
        .iter()
        .map(|id| (id.clone(), graph_of(&world).event(&cal, id).unwrap().start))
        .collect();

    // moving one occurrence on the device moves only that occurrence
    graph_mut(&mut world).forget_requests();
    common::dav::edit_event(&mut world, "Standup", &date_at(15), |row| {
        row.start_time = Some("14:00".to_owned());
        row.end = EndRow::Length(30);
    });
    sync_long(&mut world);
    let writes: Vec<_> = graph_of(&world)
        .api_requests()
        .into_iter()
        .filter(|s| s.verb == Verb::Patch)
        .collect();
    assert_eq!(writes.len(), 1, "one occurrence is written");
    let moved = ids[2].clone();
    assert!(
        writes[0].decoded_path().contains(&moved),
        "{}",
        writes[0].decoded_path()
    );
    let after: Vec<(String, i64)> = ids
        .iter()
        .map(|id| (id.clone(), graph_of(&world).event(&cal, id).unwrap().start))
        .collect();
    for (b, a) in before.iter().zip(&after) {
        if b.0 == moved {
            assert_eq!(a.1, b.1 + 5 * 3_600, "{b:?} {a:?}");
        } else {
            assert_eq!(a, b, "the others are unchanged");
        }
    }
    assert!(graph_of(&world).event(&cal, &moved).unwrap().exception);

    // deleting one occurrence cancels only that occurrence
    graph_mut(&mut world).forget_requests();
    common::dav::page_delete_event(&mut world, "Standup", &date_at(8));
    sync_long(&mut world);
    let deletes: Vec<_> = graph_of(&world)
        .api_requests()
        .into_iter()
        .filter(|s| s.verb == Verb::Delete)
        .collect();
    assert_eq!(deletes.len(), 1);
    assert!(deletes[0].decoded_path().contains(&ids[1]));
    assert_eq!(graph_of(&world).event_ids(&cal).len(), 19);
}

#[test]
fn place_and_notes_go_both_ways_and_people_stay_on_the_device() {
    let Op::EventSet { mut event } = event_op(1, "Lunch", "2025-10-08", "12:00", 60) else {
        panic!("an event");
    };
    event.place = "Cafe Luna".to_owned();
    event.notes = "Table for four".to_owned();
    event.people = vec!["PEOPLEMARK-33fa".to_owned()];
    let (mut world, cal, _) = signed(
        [Op::EventSet { event }],
        |graph, cal, _| {
            graph.add_event(
                cal,
                at("Dentist", 9, 10)
                    .with_place("Main street 5")
                    .with_notes("Bring the card", false)
                    .with_attendee("someone@example.test"),
            );
        },
        First::Send,
    );
    page(&mut world);
    let lunch = graph_of(&world)
        .event_ids(&cal)
        .into_iter()
        .filter_map(|id| graph_of(&world).event(&cal, &id).cloned())
        .find(|e| e.subject == "Lunch")
        .unwrap();
    assert_eq!(
        (lunch.place.as_str(), lunch.notes.as_str()),
        ("Cafe Luna", "Table for four")
    );
    assert!(lunch.attendees.is_empty(), "no invitation is ever sent");
    let dentist = event_op_row(&world, "Dentist");
    assert_eq!(
        (dentist.place.as_str(), dentist.notes.as_str()),
        ("Main street 5", "Bring the card")
    );
    assert!(dentist.people.is_empty(), "attendees are not imported");
    for sent in graph_of(&world).of(Route::Events) {
        assert!(!sent.body_text().contains("PEOPLEMARK"));
        assert!(!sent.body_text().contains("attendees"));
    }
}
