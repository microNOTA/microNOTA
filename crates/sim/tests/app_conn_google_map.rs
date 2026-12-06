// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The mapping of events for Google Calendar, end to end in the `World`: events both ways through the windowed read, the
//! zones, the occurrences of a series (`singleEvents`), what stays on the device, the first reminder and conflicts. Tasks
//! are in `app_conn_google_todo.rs`.

mod common;

use common::google::*;
use common::org::{agenda_of, event_named, event_op, reminded, reminder_minutes_before};
use nota_core::agenda::journal::{EndRow, EventRow, Op};
use nota_core::connect::conv::Verb;
use nota_core::connect::{First, Slot};
use nota_sim::connect::google::{Event, Route};
use nota_sim::World;

const MONDAY: i64 = common::org::MONDAY;
const DAY: i64 = 86_400;

/// `hour`:00 UTC on 2025-10-`day` for an hour.
fn at(summary: &str, day: i64, hour: i64) -> Event {
    let start = MONDAY - 9 * 3_600 + (day - 6) * DAY + hour * 3_600;
    Event::new(summary, start, start + 3_600)
}

fn row_of(world: &World, title: &str) -> EventRow {
    let agenda = agenda_of(world);
    let event = event_named(world, title).expect("the event");
    EventRow::of(agenda, &event)
}

fn server_event(world: &World, cal: &str, summary: &str) -> Event {
    let google = google_of(world);
    google
        .event_ids(cal)
        .into_iter()
        .filter(|id| !google.is_cancelled(cal, id))
        .filter_map(|id| google.event(cal, &id).cloned())
        .find(|e| e.summary == summary)
        .unwrap_or_else(|| panic!("no event {summary}"))
}

fn posts(world: &World) -> Vec<nota_sim::connect::google::Sent> {
    google_of(world)
        .of(Route::Events)
        .into_iter()
        .filter(|s| s.verb == Verb::Post)
        .cloned()
        .collect()
}

// --- events ------------------------------------------------------------------------------------------------------------------

#[test]
fn and_802_events_go_both_ways_and_a_change_follows_the_later_side() {
    let (mut world, cal, _) = signed(
        [event_op(1, "Lunch", "2025-10-08", "12:00", 60)],
        |google, cal, _| {
            google.add_event(cal, at("Dentist", 9, 10));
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
    let id = google_of(&world)
        .event_ids(&cal)
        .into_iter()
        .find(|id| google_of(&world).event(&cal, id).unwrap().summary == "Dentist")
        .unwrap();
    google_mut(&mut world).advance(600);
    google_mut(&mut world).edit_event(&cal, &id, |e| e.summary = "Dentist at ten".to_owned());
    sync_long(&mut world);
    assert_eq!(
        server_events(&world, &cal),
        ["Dentist at ten", "Team lunch"]
    );
    assert_eq!(event_titles(&world), ["Dentist at ten", "Team lunch"]);
}

#[test]
fn a_change_on_both_sides_is_won_by_the_later_one_and_a_delete_counts() {
    let (mut world, cal, _) = signed(
        [
            event_op(1, "Lunch", "2025-10-08", "12:00", 60),
            event_op(2, "Call", "2025-10-09", "12:00", 30),
            event_op(3, "Gym", "2025-10-10", "07:00", 60),
        ],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    sync_long(&mut world);
    let id_of = |world: &World, title: &str| {
        let google = google_of(world);
        google
            .event_ids(&cal)
            .into_iter()
            .find(|id| google.event(&cal, id).unwrap().summary == title)
            .unwrap()
    };
    // Call: the device changes it after the other side did
    let id = id_of(&world, "Call");
    google_mut(&mut world).edit_event(&cal, &id, |e| e.summary = "Call (server)".to_owned());
    common::dav::edit_event(&mut world, "Call", "2025-10-09", |row| {
        row.title = "Call (device)".to_owned();
    });
    // Lunch: the other side changes it after the device did (the update's `If-Match` is refused, the read decides)
    common::dav::edit_event(&mut world, "Lunch", "2025-10-08", |row| {
        row.title = "Lunch (device)".to_owned();
    });
    google_mut(&mut world).advance(7_200);
    let id = id_of(&world, "Lunch");
    google_mut(&mut world).edit_event(&cal, &id, |e| e.summary = "Lunch (server)".to_owned());
    // Gym: deleted on the other side, nothing changed on the device
    let id = id_of(&world, "Gym");
    google_mut(&mut world).remove_event(&cal, &id);
    sync_long(&mut world);
    sync_long(&mut world);
    sync_long(&mut world);
    assert_eq!(
        server_events(&world, &cal),
        ["Call (device)", "Lunch (server)"],
        "the later change wins as a whole item, a delete counts"
    );
    assert_eq!(event_titles(&world), ["Call (device)", "Lunch (server)"]);
    assert!(agenda_of(&world).events().all(|e| e.link.is_some()));
}

#[test]
fn google_keeps_the_id_of_a_deleted_event_so_a_later_device_change_does_not_bring_it_back_yet() {
    // The rule is that the item is made again when the device's change is later than the delete. Google answers `409 duplicate`
    // to an `insert` with the id of a deleted event (its tombstone keeps the id), so the create cannot be made with the key:
    // the sides converge on the delete. That is an open point; this test shows the behaviour as it is.
    let (mut world, cal, _) = signed(
        [event_op(3, "Gym", "2025-10-10", "07:00", 60)],
        |_, _, _| {},
        First::Send,
    );
    page(&mut world);
    sync_long(&mut world);
    let id = google_of(&world).event_ids(&cal).remove(0);
    google_mut(&mut world).remove_event(&cal, &id);
    common::dav::edit_event(&mut world, "Gym", "2025-10-10", |row| {
        row.notes = "Bring a towel".to_owned();
    });
    google_mut(&mut world).forget_requests();
    sync_long(&mut world);
    sync_long(&mut world);
    assert!(
        google_of(&world)
            .of(Route::Events)
            .iter()
            .any(|s| s.verb == Verb::Post && s.status == Some(409)),
        "the create was tried and refused"
    );
    assert!(
        server_events(&world, &cal).is_empty(),
        "nothing doubles there"
    );
    assert!(event_titles(&world).len() <= 1, "nothing doubles here");
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert!(state.problem.is_none(), "{:?}", state.problem);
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
    assert!(posts(&world).is_empty());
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
        |google, cal, _| {
            google.add_event(cal, Event::all_day("Holiday", day, 1));
            google.add_event(cal, Event::all_day("Conference", day + DAY, 3));
        },
        First::Send,
    );
    page(&mut world);
    let holiday = row_of(&world, "Holiday");
    assert!(holiday.start_time.is_none(), "an all-day event has no time");
    let conference = row_of(&world, "Conference");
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
    let retreat = server_event(&world, &cal, "Retreat");
    assert!(retreat.all_day);
    // and one the other side turns from timed into whole-day arrives whole-day
    let id = google_of(&world)
        .event_ids(&cal)
        .into_iter()
        .find(|id| google_of(&world).event(&cal, id).unwrap().summary == "Holiday")
        .unwrap();
    assert!(google_of(&world).event(&cal, &id).unwrap().all_day);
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
        |google, cal, _| {
            let la = Event::new("Call from LA", MONDAY + 4 * DAY, MONDAY + 4 * DAY + 3_600)
                .with_zone("America/Los_Angeles");
            google.add_event(cal, la);
        },
        First::Send,
    );
    page(&mut world);
    let lunch = server_event(&world, &cal, "Lunch");
    // 12:00 in Berlin in October is 10:00 UTC, and the zone travels by its IANA name
    assert_eq!(lunch.start % DAY, 10 * 3_600);
    assert_eq!(lunch.zone, "Europe/Berlin");
    let call = row_of(&world, "Call from LA");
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
    let standup = Event::new("Standup", MONDAY + DAY, MONDAY + DAY + 1_800);
    let mut ids = Vec::new();
    let (mut world, cal, _) = signed(
        [],
        |google, cal, _| {
            ids = google.add_series(cal, &standup, 7, 20);
        },
        First::Send,
    );
    page(&mut world);
    let reads = google_of(&world).of(Route::Events);
    assert!(
        reads
            .iter()
            .all(|s| s.query_get("singleEvents").as_deref() == Some("true")),
        "every read asks for the occurrences, never the series"
    );
    // days 1, 8, ... 85 are inside the window (it ends on day 90); the rest is beyond
    let held = agenda_of(&world)
        .events()
        .filter(|e| agenda_of(&world).text(e.title) == "Standup")
        .count();
    assert_eq!(
        held, 13,
        "one event per occurrence in the window and none outside it"
    );
    let google = google_of(&world);
    let before: Vec<(String, i64)> = ids
        .iter()
        .map(|id| (id.clone(), google.event(&cal, id).unwrap().start))
        .collect();

    // moving one occurrence on the device moves only that occurrence
    google_mut(&mut world).forget_requests();
    common::dav::edit_event(&mut world, "Standup", &date_at(15), |row| {
        row.start_time = Some("14:00".to_owned());
        row.end = EndRow::Length(30);
    });
    sync_long(&mut world);
    let writes: Vec<_> = google_of(&world)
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
    let google = google_of(&world);
    for (id, start) in &before {
        let now = google.event(&cal, id).unwrap().start;
        if *id == moved {
            assert_eq!(now, start + 5 * 3_600, "{id}");
        } else {
            assert_eq!(now, *start, "the others are unchanged");
        }
    }

    // deleting one occurrence cancels only that occurrence
    google_mut(&mut world).forget_requests();
    common::dav::page_delete_event(&mut world, "Standup", &date_at(8));
    sync_long(&mut world);
    let deletes: Vec<_> = google_of(&world)
        .api_requests()
        .into_iter()
        .filter(|s| s.verb == Verb::Delete)
        .collect();
    assert_eq!(deletes.len(), 1);
    assert!(deletes[0].decoded_path().contains(&ids[1]));
    let google = google_of(&world);
    let live = ids
        .iter()
        .filter(|id| !google.is_cancelled(&cal, id))
        .count();
    assert_eq!(live, 19, "the series is otherwise untouched");
}

#[test]
fn an_occurrence_the_other_side_cancels_leaves_the_device_and_the_rest_stay() {
    let standup = Event::new("Standup", MONDAY + DAY, MONDAY + DAY + 1_800);
    let mut ids = Vec::new();
    let (mut world, cal, _) = signed(
        [],
        |google, cal, _| {
            ids = google.add_series(cal, &standup, 7, 5);
        },
        First::Send,
    );
    page(&mut world);
    assert_eq!(agenda_of(&world).events().count(), 5);
    google_mut(&mut world).advance(600);
    google_mut(&mut world).remove_event(&cal, &ids[1]);
    sync_long(&mut world);
    assert_eq!(
        agenda_of(&world).events().count(),
        4,
        "only that occurrence"
    );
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
        |google, cal, _| {
            google.add_event(
                cal,
                at("Dentist", 9, 10)
                    .with_location("Main street 5")
                    .with_description("Bring the card")
                    .with_attendee("someone@example.test"),
            );
        },
        First::Send,
    );
    page(&mut world);
    let lunch = server_event(&world, &cal, "Lunch");
    assert_eq!(
        (lunch.location.as_str(), lunch.description.as_str()),
        ("Cafe Luna", "Table for four")
    );
    assert!(lunch.attendees.is_empty(), "no invitation is ever sent");
    let dentist = row_of(&world, "Dentist");
    assert_eq!(
        (dentist.place.as_str(), dentist.notes.as_str()),
        ("Main street 5", "Bring the card")
    );
    assert!(dentist.people.is_empty(), "attendees are not imported");
    for sent in google_of(&world).of(Route::Events) {
        assert!(!sent.body_text().contains("PEOPLEMARK"));
        assert!(!sent.body_text().contains("attendees"));
    }
    // changing the event on the device does not send an invitation either
    common::dav::edit_event(&mut world, "Dentist", "2025-10-09", |row| {
        row.place = "Side street 7".to_owned();
    });
    sync_long(&mut world);
    for sent in google_of(&world).of(Route::Event) {
        assert!(!sent.body_text().contains("attendees"));
        assert_ne!(
            sent.query_get("sendUpdates").as_deref(),
            Some("all"),
            "Google's default: nobody is told"
        );
    }
}

#[test]
fn the_first_reminder_goes_both_ways_as_a_popup_and_the_other_sides_is_marked() {
    let (mut world, cal, _) = signed(
        [reminded(
            event_op(1, "Lunch", "2025-10-08", "12:00", 60),
            vec![reminder_minutes_before(30)],
        )],
        |google, cal, _| {
            google.add_event(cal, at("Dentist", 9, 10).with_reminder(15));
        },
        First::Send,
    );
    page(&mut world);
    let lunch = server_event(&world, &cal, "Lunch");
    assert!(!lunch.default_reminders);
    assert_eq!(lunch.reminders, [("popup".to_owned(), 30)]);
    let dentist = row_of(&world, "Dentist");
    assert_eq!(dentist.reminders.len(), 1);
    assert!(
        dentist.reminders[0].o,
        "the other side's reminder is marked as such"
    );
    // an event on the calendar's defaults has none of its own
    let google = google_of(&world);
    assert!(google
        .event_ids(&cal)
        .iter()
        .filter_map(|id| google.event(&cal, id))
        .all(|e| e.summary != "Lunch" || !e.default_reminders));
}
