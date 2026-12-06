// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window, the clean-up and the capacity rule.

use super::super::window::{room, today, trim, window, Incoming, Span};
use super::super::{waiting, waiting_at, ConnState, Epoch, Kind, Link, Slot, Subject, Window};
use super::{caldav, epoch};
use crate::agenda::arena::TextRef;
use crate::agenda::journal::{EndRow, EventRow, Op, SourceRow};
use crate::agenda::model::{
    Agenda, End, Event, EventId, ProjectId, Source, Task, TaskBody, TaskId, When,
};
use crate::date::{CivilDate, Clock};
use crate::time::UnixSecs;

fn d(y: u16, m: u8, day: u8) -> CivilDate {
    CivilDate::new(y, m, day).unwrap()
}

fn ts(t: i64) -> UnixSecs {
    UnixSecs::new(t)
}

/// 2026-11-15 12:00 in Berlin (11:00 UTC).
const NOW: i64 = 1_794_740_400;
const TODAY: (u16, u8, u8) = (2026, 11, 15);
const SYNCED: i64 = 1_000;

fn today_date() -> CivilDate {
    d(TODAY.0, TODAY.1, TODAY.2)
}

fn days_from_today(n: i64) -> CivilDate {
    today_date().add_days(n).unwrap()
}

fn the_window() -> Window {
    Window::around(today_date()).unwrap()
}

// --- the window -----------------------------------------------------------------------------

#[test]
fn the_window_is_seven_days_back_and_ninety_ahead_in_the_devices_zone() {
    let w = window(ts(NOW), "Europe/Berlin").unwrap();
    assert_eq!((w.from, w.to), (d(2026, 11, 8), d(2027, 2, 13)));
}

#[test]
fn the_zone_decides_which_day_it_is() {
    // 11:00 UTC on the 15th is noon in Berlin and already midnight of the 16th in Auckland
    assert_eq!(today(ts(NOW), "Europe/Berlin"), Some(d(2026, 11, 15)));
    assert_eq!(today(ts(NOW), "Pacific/Auckland"), Some(d(2026, 11, 16)));
    assert_eq!(
        window(ts(NOW), "Pacific/Auckland").unwrap().from,
        d(2026, 11, 9)
    );
    assert_eq!(
        today(ts(NOW + 13 * 3_600), "Europe/Berlin"),
        Some(d(2026, 11, 16))
    );
    assert!(window(ts(NOW), "Nowhere/Land").is_none());
}

#[test]
fn an_event_belongs_if_it_ends_on_or_after_the_first_day_and_starts_on_or_before_the_last() {
    let w = the_window();
    let one = |day: CivilDate| Span::new(day, day);
    assert!(w.holds(one(w.from)), "ends on the first day");
    assert!(
        !w.holds(one(w.from.add_days(-1).unwrap())),
        "ended the day before"
    );
    assert!(w.holds(one(w.to)), "starts on the last day");
    assert!(
        !w.holds(one(w.to.add_days(1).unwrap())),
        "starts the day after"
    );
    let long = Span::new(w.from.add_days(-30).unwrap(), w.from);
    assert!(w.holds(long), "a long one that reaches in");
    let across = Span::new(w.from.add_days(-30).unwrap(), w.to.add_days(30).unwrap());
    assert!(w.holds(across), "one that covers it all");
}

#[test]
fn the_days_that_enter_the_window_are_the_far_end_the_next_one_adds() {
    let a = Window::around(d(2026, 11, 15)).unwrap();
    let b = Window::around(d(2026, 11, 18)).unwrap();
    let entered = a.entered(&b).unwrap();
    assert_eq!(
        (entered.from, entered.to),
        (a.to.add_days(1).unwrap(), b.to)
    );
    assert!(a.entered(&a).is_none(), "the same day brings nothing");
    assert!(b.entered(&a).is_none(), "going back brings nothing");
    let far = Window::around(d(2027, 3, 1)).unwrap();
    assert_eq!(
        a.entered(&far).unwrap().from,
        far.from,
        "a gap is not asked for"
    );
}

// --- the days an event covers ---------------------------------------------------------------

fn row(start: Option<&str>, time: Option<&str>, end: EndRow) -> EventRow {
    EventRow {
        id: 1,
        title: "x".to_owned(),
        start_date: start.map(str::to_owned),
        start_time: time.map(str::to_owned),
        zone: Some("Europe/Berlin".to_owned()),
        end,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
        date_phrase: String::new(),
        date_origin: crate::agenda::journal::OriginRow::Unknown,
        source: SourceRow::Page,
        created: 0,
        changed: 0,
        remote_id: String::new(),
        link: None,
    }
}

#[test]
fn a_span_follows_the_end_the_device_holds() {
    let span = |r: EventRow| Span::of_row(&r).map(|s| (s.first, s.last));
    let day = d(2026, 11, 20);
    assert_eq!(
        span(row(Some("2026-11-20"), Some("09:00"), EndRow::Point)),
        Some((day, day))
    );
    assert_eq!(
        span(row(
            Some("2026-11-20"),
            None,
            EndRow::Until {
                date: "2026-11-22".to_owned(),
                time: None
            }
        )),
        Some((day, d(2026, 11, 22)))
    );
    assert_eq!(
        span(row(Some("2026-11-20"), Some("22:00"), EndRow::Length(180))),
        Some((day, d(2026, 11, 21))),
        "a length that crosses midnight"
    );
    assert_eq!(
        span(row(Some("2026-11-20"), Some("09:00"), EndRow::Length(180))),
        Some((day, day))
    );
    assert_eq!(
        span(row(Some("2026-11-20"), None, EndRow::Length(2 * 1440))),
        Some((day, d(2026, 11, 22))),
        "a whole-day event counts the length in days"
    );
    assert_eq!(span(row(None, None, EndRow::Point)), None, "undated");
    assert_eq!(span(row(Some("junk"), None, EndRow::Point)), None);
}

#[test]
fn a_span_of_the_other_sides_item_takes_the_exclusive_end_of_a_whole_day() {
    use crate::connect::conv::{RemoteFields, When as Remote};
    let fields = |start: Remote, end: Option<Remote>| RemoteFields {
        start: Some(start),
        end,
        ..RemoteFields::default()
    };
    let day = |dd| Remote::day(d(2026, 11, dd));
    let s = |f: &RemoteFields| Span::of_remote(f).map(|s| (s.first, s.last));
    assert_eq!(
        s(&fields(day(20), Some(day(21)))),
        Some((d(2026, 11, 20), d(2026, 11, 20)))
    );
    assert_eq!(
        s(&fields(day(20), Some(day(23)))),
        Some((d(2026, 11, 20), d(2026, 11, 22)))
    );
    assert_eq!(
        s(&fields(day(20), None)),
        Some((d(2026, 11, 20), d(2026, 11, 20)))
    );
    let timed = |dd, h| Remote {
        date: d(2026, 11, dd),
        time: Clock::new(h, 0),
        zone: None,
    };
    assert_eq!(
        s(&fields(timed(20, 9), Some(timed(21, 1)))),
        Some((d(2026, 11, 20), d(2026, 11, 21)))
    );
    assert!(s(&RemoteFields::default()).is_none());
}

#[test]
fn the_distance_is_the_days_to_the_nearest_day_of_the_event() {
    let today = today_date();
    let span = |a: i64, b: i64| Span::new(days_from_today(a), days_from_today(b));
    assert_eq!(span(0, 0).distance(today), 0);
    assert_eq!(span(-2, 3).distance(today), 0, "it covers today");
    assert_eq!(span(5, 9).distance(today), 5);
    assert_eq!(span(-9, -4).distance(today), 4);
}

// --- the agenda -----------------------------------------------------------------------------

struct Rig {
    agenda: Agenda,
}

impl Rig {
    fn new() -> Rig {
        Rig {
            agenda: Agenda::new(),
        }
    }

    fn event(&mut self, offset: i64, end: End) -> EventId {
        let title = self.agenda.add_text("Meeting").unwrap();
        let zone = self.agenda.intern_zone("Europe/Berlin").unwrap();
        let date = days_from_today(offset);
        self.agenda
            .add_event(|id| {
                let mut e = Event::new(id, title, Source::Page, ts(SYNCED));
                e.start = Some(When {
                    date,
                    clock: Clock::new(9, 0),
                    zone,
                });
                e.end = end;
                e
            })
            .unwrap()
    }

    fn link(&mut self, slot: Slot, epoch: Epoch, ds: i64, id: &str, occ: &str) -> Link {
        Link {
            slot,
            epoch,
            id: self.agenda.add_text(id).unwrap(),
            version: self.agenda.add_text("v1").unwrap(),
            ds: ts(ds),
            href: TextRef::EMPTY,
            occ: self.agenda.add_text(occ).unwrap(),
        }
    }

    /// A linked event the device has not changed since the sync.
    fn linked(&mut self, offset: i64) -> EventId {
        self.linked_with(offset, End::Point, "")
    }

    fn linked_with(&mut self, offset: i64, end: End, occ: &str) -> EventId {
        let id = self.event(offset, end);
        let link = self.link(Slot::Cal, epoch(), SYNCED, "r", occ);
        assert!(self.agenda.set_link(Subject::Event(id), Some(link)));
        id
    }

    fn touch(&mut self, id: EventId) {
        self.agenda.event_mut(id).unwrap().changed = ts(SYNCED + 5);
    }

    fn task(&mut self, done_at: Option<i64>, linked: bool) -> TaskId {
        let title = self.agenda.add_text("Task").unwrap();
        let id = self
            .agenda
            .add_task(|id| {
                let mut t = Task::new(
                    id,
                    TaskBody::new(title, ProjectId::INBOX),
                    Source::Page,
                    ts(SYNCED),
                );
                t.done = done_at.is_some();
                t.done_at = done_at.map(ts);
                t
            })
            .unwrap();
        if linked {
            let link = self.link(Slot::Task, epoch(), SYNCED, "r", "");
            assert!(self.agenda.set_link(Subject::Task(id), Some(link)));
        }
        id
    }
}

fn trimmed(op: Option<Op>) -> Vec<u32> {
    match op {
        Some(Op::ConnTrim { c, events }) => {
            assert_eq!(c, Slot::Cal.number());
            events
        }
        Some(_) => panic!("not a trim"),
        None => Vec::new(),
    }
}

// --- the clean-up ---------------------------------------------------------------------------

#[test]
fn a_linked_unchanged_event_that_ended_before_the_window_goes() {
    let mut rig = Rig::new();
    let old = rig.linked(-8);
    let edge = rig.linked(-7);
    let ongoing = rig.linked_with(-20, End::Length(30 * 1440), "");
    let future = rig.linked(40);
    let ids = trimmed(trim(&rig.agenda, epoch(), &the_window()));
    assert_eq!(ids, vec![old.get()]);
    assert!(!ids.contains(&edge.get()), "ending on the first day stays");
    assert!(
        !ids.contains(&ongoing.get()),
        "a long one that reaches in stays"
    );
    assert!(!ids.contains(&future.get()));
}

#[test]
fn a_multi_day_event_goes_by_its_last_day() {
    let mut rig = Rig::new();
    let ended = rig.linked_with(
        -12,
        End::Until {
            date: days_from_today(-9),
            clock: None,
        },
        "",
    );
    let reaching = rig.linked_with(
        -12,
        End::Until {
            date: days_from_today(-7),
            clock: None,
        },
        "",
    );
    assert_eq!(
        trimmed(trim(&rig.agenda, epoch(), &the_window())),
        vec![ended.get()]
    );
    assert!(rig.agenda.event(reaching).is_some());
}

#[test]
fn what_the_device_made_or_changed_never_goes() {
    let mut rig = Rig::new();
    let own = rig.event(-30, End::Point);
    let changed = rig.linked(-30);
    rig.touch(changed);
    let other_epoch = {
        let id = rig.event(-30, End::Point);
        let link = rig.link(Slot::Cal, Epoch::new(0x1234_5678).unwrap(), SYNCED, "r", "");
        assert!(rig.agenda.set_link(Subject::Event(id), Some(link)));
        id
    };
    let undated = {
        let title = rig.agenda.add_text("x").unwrap();
        rig.agenda
            .add_event(|id| Event::new(id, title, Source::Page, ts(SYNCED)))
            .unwrap()
    };
    let _ = (own, other_epoch, undated);
    assert!(trim(&rig.agenda, epoch(), &the_window()).is_none());
}

#[test]
fn an_occurrence_is_trimmed_on_its_own() {
    let mut rig = Rig::new();
    let past = rig.linked_with(-30, End::Point, "2026-10-16");
    let next = rig.linked_with(-23, End::Point, "2026-10-23");
    let soon = rig.linked_with(2, End::Point, "2026-11-17");
    assert_eq!(
        trimmed(trim(&rig.agenda, epoch(), &the_window())),
        vec![past.get(), next.get()]
    );
    assert!(rig.agenda.event(soon).is_some());
}

#[test]
fn tasks_are_never_trimmed() {
    let mut rig = Rig::new();
    rig.task(Some(1), true);
    assert!(trim(&rig.agenda, epoch(), &the_window()).is_none());
}

// --- the capacity ---------------------------------------------------------------------------

fn event_incoming(offset: i64) -> Incoming {
    Incoming::Event(Span::new(days_from_today(offset), days_from_today(offset)))
}

#[test]
fn a_nearer_event_takes_the_place_of_the_farthest_linked_unchanged_one() {
    let mut rig = Rig::new();
    let _near = rig.linked(3);
    let far = rig.linked(60);
    let _mid = rig.linked(20);
    let op = room(&rig.agenda, epoch(), event_incoming(10), today_date());
    assert_eq!(trimmed(op), vec![far.get()]);
}

#[test]
fn an_event_that_is_not_nearer_gives_nothing_up() {
    let mut rig = Rig::new();
    rig.linked(20);
    rig.linked(40);
    assert!(
        room(&rig.agenda, epoch(), event_incoming(40), today_date()).is_none(),
        "as far"
    );
    assert!(
        room(&rig.agenda, epoch(), event_incoming(70), today_date()).is_none(),
        "farther"
    );
}

#[test]
fn the_devices_own_events_never_give_their_place() {
    let mut rig = Rig::new();
    rig.event(80, End::Point); // made on the device
    let changed = rig.linked(60);
    rig.touch(changed); // changed since the sync
    assert!(room(&rig.agenda, epoch(), event_incoming(1), today_date()).is_none());
}

#[test]
fn a_past_event_counts_by_how_long_ago_it_ended() {
    let mut rig = Rig::new();
    let past = rig.linked(-6);
    let ahead = rig.linked(3);
    let op = room(&rig.agenda, epoch(), event_incoming(1), today_date());
    assert_eq!(
        trimmed(op),
        vec![past.get()],
        "6 days back is farther than 3 ahead"
    );
    let _ = ahead;
}

#[test]
fn an_open_task_takes_the_place_of_the_done_task_done_longest_ago() {
    let mut rig = Rig::new();
    let _open = rig.task(None, true);
    let recent = rig.task(Some(NOW - 100), true);
    let oldest = rig.task(Some(NOW - 5_000), true);
    let _ = recent;
    let op = room(
        &rig.agenda,
        epoch(),
        Incoming::Task { done: false },
        today_date(),
    );
    assert!(matches!(op, Some(Op::TaskDelete { id }) if id == oldest.get()));
}

#[test]
fn a_done_task_never_takes_a_place_and_the_devices_tasks_keep_theirs() {
    let mut rig = Rig::new();
    rig.task(Some(NOW - 5_000), false); // made on the device
    let changed = rig.task(Some(NOW - 5_000), true);
    rig.agenda.task_mut(changed).unwrap().changed = ts(SYNCED + 5);
    assert!(room(
        &rig.agenda,
        epoch(),
        Incoming::Task { done: false },
        today_date()
    )
    .is_none());
    rig.task(Some(NOW - 9_000), true);
    assert!(room(
        &rig.agenda,
        epoch(),
        Incoming::Task { done: true },
        today_date()
    )
    .is_none());
}

#[test]
fn the_incoming_item_is_read_from_the_record() {
    let op = Op::EventSet {
        event: row(Some("2026-11-20"), Some("09:00"), EndRow::Point),
    };
    assert!(matches!(Incoming::of_op(&op), Some(Incoming::Event(_))));
    assert!(Incoming::of_op(&Op::TaskDelete { id: 1 }).is_none());
}

// --- what goes out and what is counted -------------------------------------------------------

#[test]
fn an_event_made_on_the_device_goes_out_whatever_its_date() {
    let mut rig = Rig::new();
    let far = rig.event(400, End::Point);
    let past = rig.event(-400, End::Point);
    let state = ConnState::new(Kind::CalDav, epoch(), ts(SYNCED));
    let w = waiting(&rig.agenda, &state, &caldav(), Slot::Cal);
    assert_eq!(
        w.creates,
        vec![Subject::Event(far), Subject::Event(past)],
        "outside the window both ways"
    );
}

#[test]
fn done_tasks_older_than_the_limit_are_not_a_create_when_the_clock_is_known() {
    let mut rig = Rig::new();
    let old = rig.task(Some(NOW - 8 * 86_400), false);
    let fresh = rig.task(Some(NOW - 6 * 86_400), false);
    let open = rig.task(None, false);
    let mut state = ConnState::new(Kind::CalDav, epoch(), ts(SYNCED));
    state.lists = vec![crate::connect::ListChoice {
        id: "inbox".to_owned(),
        name: "Inbox".to_owned(),
        project: ProjectId::INBOX.get(),
        default: true,
        cursor: None,
    }];
    let settings = caldav();
    let without = waiting(&rig.agenda, &state, &settings, Slot::Task);
    assert_eq!(without.creates.len(), 3, "no clock: every task");
    let with = waiting_at(&rig.agenda, &state, &settings, Slot::Task, ts(NOW));
    assert_eq!(
        with.creates,
        vec![Subject::Task(fresh), Subject::Task(open)],
        "{old:?} is too old"
    );
    assert_eq!(with.count(), 2, "and it is not counted");
}

#[test]
fn the_full_count_adds_up_over_a_read_and_starts_over_with_the_next() {
    let mut state = ConnState::new(Kind::CalDav, epoch(), ts(SYNCED));
    state.begin_read(the_window());
    state.add_full(3);
    state.add_full(2);
    assert_eq!(state.full, 5);
    assert_eq!(state.window, Some(the_window()));
    state.begin_read(the_window());
    assert_eq!(state.full, 0);
    state.add_full(u32::MAX);
    state.add_full(1);
    assert_eq!(state.full, u32::MAX, "saturates");
}

#[test]
fn a_full_device_still_sends_its_own_changes() {
    let mut rig = Rig::new();
    let made = rig.event(3, End::Point);
    let changed = rig.linked(5);
    rig.touch(changed);
    let mut state = ConnState::new(Kind::CalDav, epoch(), ts(SYNCED));
    state.begin_read(the_window());
    state.add_full(40);
    let w = waiting(&rig.agenda, &state, &caldav(), Slot::Cal);
    assert_eq!(w.creates, vec![Subject::Event(made)]);
    assert_eq!(w.updates, vec![Subject::Event(changed)]);
}
