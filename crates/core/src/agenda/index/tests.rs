// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The index: what it counts, the window, staleness, the three views, the file and the cost at
//! `P_CAPACITY`.

use std::time::Instant;

use super::*;
use crate::agenda::arena::TextRef;
use crate::agenda::model::{
    ChangeKind, EventId, MemoRecord, Origin, Pending, ProjectId, Question, Reminder, ReminderSpec,
    ReminderState, Source, Sym, Task, TaskBody, TaskId, When,
};
use crate::agenda::tests::capacity::filled;
use crate::tz;
use crate::tzdb;

fn berlin() -> TzRule {
    tzdb::lookup("Europe/Berlin").unwrap()
}

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn clock(h: u8, m: u8) -> Clock {
    Clock::new(h, m).unwrap()
}

fn utc(y: u16, m: u8, d: u8, h: u8, min: u8) -> UnixSecs {
    tz::unix_from_civil(&crate::time::LocalTime::new(y, m, d, h, min, 0).unwrap())
}

/// Tuesday 2026-10-20, 10:00 in Berlin (summer time, no transition near).
fn now() -> UnixSecs {
    utc(2026, 10, 20, 8, 0)
}

/// A local moment of the Berlin day `d` at `h:m`, as the zone's UTC instant.
fn at(d: CivilDate, h: u8, m: u8) -> Moment {
    Moment::at(
        crate::date::to_utc(d, Some(clock(h, m)), &berlin()),
        &berlin(),
    )
    .unwrap()
}

fn moment() -> Moment {
    Moment::at(now(), &berlin()).unwrap()
}

fn recording(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

struct Fixture {
    agenda: Agenda,
    zone: Sym,
}

impl Fixture {
    fn new() -> Fixture {
        let mut agenda = Agenda::new();
        let zone = agenda.intern_zone("Europe/Berlin").unwrap();
        Fixture { agenda, zone }
    }

    fn when(&self, date: CivilDate, clock: Option<Clock>) -> When {
        When {
            date,
            clock,
            zone: self.zone,
        }
    }

    fn task(&mut self, title: &str, due: Option<When>, specs: &[ReminderSpec]) -> TaskId {
        let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
        let mut body = TaskBody::new(self.agenda.add_text(title).unwrap(), ProjectId::INBOX);
        body.due = due;
        body.reminders = self.agenda.add_reminders(&reminders).unwrap();
        self.agenda
            .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(100)))
            .unwrap()
    }

    fn done_task(&mut self, title: &str, due: Option<When>, specs: &[ReminderSpec]) -> TaskId {
        let id = self.task(title, due, specs);
        self.agenda.task_mut(id).unwrap().done = true;
        id
    }

    fn event(
        &mut self,
        title: &str,
        start: Option<When>,
        end: End,
        specs: &[ReminderSpec],
    ) -> EventId {
        let reminders: Vec<Reminder> = specs.iter().copied().map(Reminder::new).collect();
        let title = self.agenda.add_text(title).unwrap();
        let list = self.agenda.add_reminders(&reminders).unwrap();
        self.agenda
            .add_event(|id| {
                let mut e = Event::new(id, title, Source::Page, UnixSecs::new(100));
                e.start = start;
                e.end = end;
                e.reminders = list;
                e
            })
            .unwrap()
    }

    fn memo(&mut self, n: u32, title: &str) {
        let record = MemoRecord {
            memo: recording(n),
            title: self.agenda.add_text(title).unwrap(),
            summary: Default::default(),
            tags: Default::default(),
            people: Default::default(),
            projects: Default::default(),
            tasks: Default::default(),
            events: Default::default(),
            changes: Default::default(),
            notes: Default::default(),
            model: self.agenda.intern_model("test-model").unwrap(),
            schema: 1,
            at: UnixSecs::new(100),
            usage: None,
        };
        self.agenda.add_memo(record).unwrap();
    }

    fn question(&mut self, answer: Option<u32>) {
        self.agenda
            .add_question(|id| Question {
                id,
                memo: recording(1),
                text: TextRef::EMPTY,
                pending: Pending::Change {
                    kind: ChangeKind::Done,
                    phrase: TextRef::EMPTY,
                    new_date: None,
                    new_clock: None,
                    origin: Origin::Unknown,
                },
                candidates: Default::default(),
                answer: answer.map(recording),
                asked: UnixSecs::new(100),
                moment: None,
            })
            .unwrap();
    }

    fn at(&self, d: CivilDate, h: u8, m: u8, zone: Sym) -> ReminderSpec {
        ReminderSpec::At {
            date: d,
            clock: clock(h, m),
            zone,
        }
    }

    fn build(&self) -> Index {
        Index::build(&self.agenda, now(), &berlin()).unwrap()
    }
}

/// Today's tasks and events, one of each kind that must and must not count.
fn busy() -> Fixture {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let day = |n: i64| today.add_days(n).unwrap();
    let w = |f: &Fixture, d, c| f.when(d, c);
    let due = [(-1, true), (0, true), (1, true), (40, true), (0, false)];
    for (n, open) in due {
        let when = Some(w(&f, day(n), None));
        if open {
            f.task("open", when, &[]);
        } else {
            f.done_task("done", when, &[]);
        }
    }
    f.task("no date", None, &[]);
    let nine = Some(w(&f, today, Some(clock(9, 0))));
    f.event("ended", nine, End::Length(30), &[]);
    let two = Some(w(&f, today, Some(clock(14, 0))));
    f.event("point", two, End::Point, &[]);
    let all_day = Some(w(&f, today, None));
    f.event("all day", all_day, End::Point, &[]);
    let tomorrow = Some(w(&f, day(1), Some(clock(8, 0))));
    f.event("tomorrow", tomorrow, End::Point, &[]);
    f.event("undated", None, End::Point, &[]);
    f.agenda.add_project("Work", "", UnixSecs::new(1)).unwrap();
    let old = f.agenda.add_project("Old", "", UnixSecs::new(1)).unwrap();
    f.agenda
        .archive_project(old, true, UnixSecs::new(2))
        .unwrap();
    f.question(None);
    f
}

#[test]
fn home_counts_open_tasks_due_today_or_overdue_and_todays_events_not_yet_ended() {
    let index = busy().build();
    assert_eq!(
        index.home(&moment()),
        Some(Home {
            tasks: 2,
            events: 2
        })
    );
}

#[test]
fn an_event_has_not_ended_until_its_own_minute_has_passed() {
    let index = busy().build();
    let today = date(2026, 10, 20);
    // A point in the day lasts its minute; an event of 30 minutes at 09:00 ends at 09:30.
    assert_eq!(index.home(&at(today, 9, 29)).unwrap().events, 3);
    assert_eq!(index.home(&at(today, 9, 30)).unwrap().events, 2);
    assert_eq!(index.home(&at(today, 14, 0)).unwrap().events, 2);
    assert_eq!(index.home(&at(today, 14, 1)).unwrap().events, 1);
    assert_eq!(
        index.home(&at(today, 23, 59)).unwrap().events,
        1,
        "an all-day event lasts to the end of the day"
    );
}

#[test]
fn the_menu_counts_open_tasks_todays_events_and_the_projects_that_are_not_archived() {
    let index = busy().build();
    assert_eq!(
        index.menu(&moment()),
        Some(Menu {
            tasks: 5,
            events: 3,
            projects: 2,
            questions: 1
        })
    );
}

#[test]
fn events_are_placed_by_their_start_end_and_length() {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let yesterday = date(2026, 10, 19);
    let tomorrow = date(2026, 10, 21);
    let w = |f: &Fixture, d, c| Some(f.when(d, c));
    let started = w(&f, yesterday, None);
    f.event(
        "yesterday to tomorrow",
        started,
        End::Until {
            date: tomorrow,
            clock: None,
        },
        &[],
    );
    let late = w(&f, today, Some(clock(23, 0)));
    f.event("past midnight", late, End::Length(120), &[]);
    let until = w(&f, today, Some(clock(22, 0)));
    f.event(
        "to the next morning",
        until,
        End::Until {
            date: tomorrow,
            clock: Some(clock(6, 30)),
        },
        &[],
    );
    let backwards = w(&f, today, Some(clock(12, 0)));
    f.event(
        "ends before it starts",
        backwards,
        End::Until {
            date: yesterday,
            clock: Some(clock(1, 0)),
        },
        &[],
    );
    let index = f.build();
    let on_day = |d, h, m| {
        let menu = index.menu(&at(d, h, m)).unwrap();
        let home = index.home(&at(d, h, m)).unwrap();
        (menu.events, home.events)
    };
    assert_eq!(on_day(today, 10, 0), (4, 4));
    assert_eq!(on_day(today, 23, 30), (4, 3), "the noon one is over");
    assert_eq!(on_day(tomorrow, 0, 30), (3, 3), "two spill over midnight");
    assert_eq!(
        on_day(tomorrow, 7, 0),
        (3, 1),
        "the Menu counts the day's events, Home those not over: 01:00 and 06:30 have passed"
    );
    assert_eq!(index.events[0].title, "yesterday to tomorrow");
    assert_eq!(index.events[0].clock(), None);
    assert_eq!(index.events[1].clock(), Some(clock(12, 0)));
    assert_eq!(index.events[1].end, index.events[1].start() + 1);
}

#[test]
fn an_undated_event_and_an_event_beyond_the_window_are_not_in_it() {
    let mut f = Fixture::new();
    let far = Some(f.when(date(2026, 11, 20), None));
    f.event("far", far, End::Point, &[]);
    f.event("undated", None, End::Point, &[]);
    let edge = Some(f.when(date(2026, 11, 3), Some(clock(0, 0))));
    f.event("the last day", edge, End::Point, &[]);
    let past = Some(f.when(date(2026, 10, 19), Some(clock(8, 0))));
    f.event("yesterday", past, End::Length(60), &[]);
    let index = f.build();
    let titles: Vec<&str> = index.events.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["the last day"]);
}

#[test]
fn a_later_day_inside_the_window_is_counted_from_what_the_index_holds() {
    let index = busy().build();
    let built = date(2026, 10, 20);
    assert!(!index.is_stale(built));
    let two_days_on = date(2026, 10, 22);
    assert!(index.is_stale(two_days_on));
    // The task due yesterday and the one due today are overdue; the one due tomorrow too.
    let home = index.home(&at(two_days_on, 8, 0)).unwrap();
    assert_eq!(
        home,
        Home {
            tasks: 3,
            events: 0
        }
    );
    let menu = index.menu(&at(two_days_on, 8, 0)).unwrap();
    assert_eq!(menu.events, 0, "the events of the 20th are over");
}

#[test]
fn outside_the_window_the_index_answers_nothing() {
    let index = busy().build();
    // The window is the built day and the 14 after it.
    assert!(index.home(&at(date(2026, 11, 3), 8, 0)).is_some());
    for d in [date(2026, 11, 4), date(2026, 10, 19)] {
        assert_eq!(index.home(&at(d, 8, 0)), None);
        assert_eq!(index.menu(&at(d, 8, 0)), None);
        assert_eq!(index.standby(&at(d, 8, 0), Remind::OFF), None);
    }
    assert!(index
        .standby(&at(date(2026, 11, 3), 8, 0), Remind::OFF)
        .is_none());
    assert!(index
        .standby(&at(date(2026, 11, 2), 8, 0), Remind::OFF)
        .is_some());
}

#[test]
fn the_day_is_the_local_day_of_the_zone() {
    let f = busy();
    let late = utc(2026, 10, 20, 22, 30);
    let berlin_index = Index::build(&f.agenda, late, &berlin()).unwrap();
    assert_eq!(berlin_index.day(), date(2026, 10, 21));
    let utc_index = Index::build(&f.agenda, late, &tz::UTC).unwrap();
    assert_eq!(utc_index.day(), date(2026, 10, 20));
    assert!(Index::build(&f.agenda, UnixSecs::new(i64::MAX / 2), &tz::UTC).is_none());
}

#[test]
fn standby_prefers_the_next_reminder_then_an_event_then_nothing_and_never_names_questions() {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let zone = f.zone;
    assert_eq!(
        f.build().standby(&moment(), Remind::OFF),
        Some(Standby::Nothing)
    );

    f.question(None);
    f.question(None);
    assert_eq!(
        f.build().standby(&moment(), Remind::OFF),
        Some(Standby::Nothing),
        "waiting questions are the Menu's alone"
    );

    let next_week = Some(f.when(date(2026, 10, 27), Some(clock(9, 0))));
    f.event("too far", next_week, End::Point, &[]);
    assert_eq!(
        f.build().standby(&moment(), Remind::OFF),
        Some(Standby::Nothing)
    );

    let tomorrow = Some(f.when(date(2026, 10, 21), Some(clock(8, 15))));
    f.event("tomorrow", tomorrow, End::Point, &[]);
    assert_eq!(
        f.build().standby(&moment(), Remind::OFF),
        Some(Standby::Event {
            day: date(2026, 10, 21),
            clock: Some(clock(8, 15)),
            title: "tomorrow"
        })
    );

    let this_evening = Some(f.when(today, Some(clock(19, 0))));
    f.event("this evening", this_evening, End::Length(60), &[]);
    let line = f.build();
    assert_eq!(
        line.standby(&moment(), Remind::OFF),
        Some(Standby::Event {
            day: today,
            clock: Some(clock(19, 0)),
            title: "this evening"
        })
    );
    // At 20:30 the evening is over: tomorrow's comes next.
    assert!(matches!(
        line.standby(&at(today, 20, 30), Remind::OFF),
        Some(Standby::Event {
            title: "tomorrow",
            ..
        })
    ));

    let spec = f.at(today, 14, 0, zone);
    f.task("Call dentist", None, &[spec]);
    let line = f.build();
    assert_eq!(
        line.standby(&moment(), Remind::OFF),
        Some(Standby::Reminder {
            at: crate::date::to_utc(today, Some(clock(14, 0)), &berlin()),
            title: "Call dentist"
        })
    );
    assert!(
        matches!(
            line.standby(&at(today, 14, 0), Remind::OFF),
            Some(Standby::Event { .. })
        ),
        "a reminder whose moment has come is the reminder screen's, not Standby's"
    );
}

#[test]
fn a_whole_day_event_of_today_is_standbys_event_all_day() {
    let mut f = Fixture::new();
    let all_day = Some(f.when(date(2026, 10, 20), None));
    f.event("Conference", all_day, End::Point, &[]);
    assert_eq!(
        f.build().standby(&moment(), Remind::OFF),
        Some(Standby::Event {
            day: date(2026, 10, 20),
            clock: None,
            title: "Conference"
        })
    );
}

#[test]
fn the_next_reminders_are_the_open_items_pending_or_snoozed_in_order_and_capped() {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let zone = f.zone;
    let tomorrow = date(2026, 10, 21);

    let before = f.at(today, 9, 0, zone);
    f.task("passed already", None, &[before]);
    let done = f.at(today, 11, 0, zone);
    f.done_task("done task", None, &[done]);
    let due = Some(f.when(today, Some(clock(15, 0))));
    f.task("relative", due, &[ReminderSpec::Before(30)]);
    let ev = Some(f.when(tomorrow, Some(clock(9, 0))));
    f.event("event", ev, End::Point, &[ReminderSpec::Before(60)]);
    let long = "x".repeat(60);
    let spec = f.at(today, 12, 0, zone);
    let snoozed = f.task(&long, None, &[spec]);
    let list = f.agenda.task(snoozed).unwrap().body.reminders;
    f.agenda.reminders_mut(list)[0].state = ReminderState::Snoozed(utc(2026, 10, 20, 13, 0));
    for h in [18, 19, 20, 21] {
        let spec = f.at(today, h, 0, zone);
        f.task(&format!("evening {h}"), None, &[spec]);
    }
    let dismissed = f.at(today, 16, 0, zone);
    let gone = f.task("dismissed", None, &[dismissed]);
    let list = f.agenda.task(gone).unwrap().body.reminders;
    f.agenda.reminders_mut(list)[0].state = ReminderState::Dismissed;

    let index = f.build();
    let seen: Vec<(i64, &str)> = index
        .reminders()
        .iter()
        .map(|r| (r.at, r.title.as_str()))
        .collect();
    let local = |h, m| crate::date::to_utc(today, Some(clock(h, m)), &berlin()).get();
    assert_eq!(seen.len(), NEXT_REMINDERS);
    assert_eq!(seen[0], (local(14, 30), "relative"));
    let long = format!("{}\u{2026}", "x".repeat(39));
    assert_eq!(seen[1], (utc(2026, 10, 20, 13, 0).get(), &*long));
    assert_eq!(seen[2], (local(18, 0), "evening 18"));
    assert_eq!(seen[3], (local(19, 0), "evening 19"));
    assert_eq!(seen[4], (local(20, 0), "evening 20"));
}

#[test]
fn a_moved_zone_moves_the_reminder_instants() {
    let mut f = Fixture::new();
    let zone = f.zone;
    let spec = f.at(date(2026, 10, 20), 14, 0, zone);
    f.task("Call", None, &[spec]);
    let in_berlin = Index::build(&f.agenda, now(), &berlin()).unwrap();
    let in_utc = Index::build(&f.agenda, now(), &tz::UTC).unwrap();
    assert_eq!(in_berlin.reminders()[0].at, utc(2026, 10, 20, 12, 0).get());
    assert_eq!(in_utc.reminders()[0].at, utc(2026, 10, 20, 14, 0).get());
}

#[test]
fn a_memo_title_over_the_limit_ends_at_a_word_in_the_index() {
    // titles stored by the first version are cut mid-word at 40 and stay as they are; a longer one is cut at a word
    let mut f = Fixture::new();
    f.memo(1, "Verarbeitungsstatus auf der Weboberfläche anzeigen");
    f.memo(2, "Verarbeitungsstatus auf der Weboberfläch");
    let index = f.build();
    assert_eq!(
        index.memos()[0].title,
        "Verarbeitungsstatus auf der\u{2026}"
    );
    assert_eq!(
        index.memos()[1].title,
        "Verarbeitungsstatus auf der Weboberfläch"
    );
}

#[test]
fn the_memo_list_carries_generated_titles_and_hides_the_answers_of_waiting_questions() {
    let mut f = Fixture::new();
    f.memo(3, "Plan the week");
    f.memo(1, "");
    f.memo(7, &"y".repeat(P_ORG_TITLE_MAX + 20));
    f.question(Some(9));
    f.question(Some(4));
    f.question(None);
    let index = f.build();
    let memos: Vec<(u32, usize)> = index
        .memos()
        .iter()
        .map(|m| (m.memo, m.title.chars().count()))
        .collect();
    assert_eq!(memos, [(1, 0), (3, 13), (7, P_ORG_TITLE_MAX)]);
    assert_eq!(index.memos()[1].title, "Plan the week");
    assert!(index.is_hidden(recording(9)));
    assert!(index.is_hidden(recording(4)));
    assert!(!index.is_hidden(recording(3)));
    // the list asks for a title by memo; none is not an empty title
    assert_eq!(index.memo_title(recording(3)), Some("Plan the week"));
    assert_eq!(
        index.memo_title(recording(1)),
        None,
        "a result without a title"
    );
    assert_eq!(index.memo_title(recording(2)), None, "no result");
}

#[test]
fn the_file_reads_back_as_the_index_that_wrote_it() {
    let mut f = busy();
    f.memo(2, "A title with \"quotes\" and ünïcode");
    f.question(Some(5));
    let zone = f.zone;
    let spec = f.at(date(2026, 10, 20), 17, 0, zone);
    f.task("Water the plants", None, &[spec]);
    let index = f.build();
    let text = index.encode().unwrap();
    assert_eq!(Index::decode(&text), Ok(index.clone()));
    assert!(text.contains("\"2026-10-20\""), "{text}");
}

#[test]
fn a_file_that_is_not_this_index_is_refused_so_it_is_rebuilt() {
    let index = busy().build();
    let text = index.encode().unwrap();
    assert_eq!(Index::decode(""), Err(Error::Syntax));
    assert_eq!(Index::decode("{}"), Err(Error::Syntax));
    assert_eq!(Index::decode(&text[..text.len() / 2]), Err(Error::Syntax));
    let current = format!("\"schema\":{SCHEMA}");
    let other = text.replacen(&current, &format!("\"schema\":{}", SCHEMA + 1), 1);
    assert_eq!(Index::decode(&other), Err(Error::Schema));
    let old_schema = text.replacen(&current, "\"schema\":1", 1);
    assert_eq!(
        Index::decode(&old_schema),
        Err(Error::Schema),
        "its day counts changed meaning"
    );
    let bad_day = text.replacen("\"2026-10-20\"", "\"2026-13-40\"", 1);
    assert_eq!(Index::decode(&bad_day), Err(Error::Syntax));

    let damaged = |edit: &dyn Fn(&mut Index)| {
        let mut copy = index.clone();
        edit(&mut copy);
        Index::decode(&copy.encode().unwrap())
    };
    assert_eq!(damaged(&|_| {}), Ok(index.clone()));
    assert_eq!(damaged(&|i| i.hidden = vec![3, 2]), Err(Error::Damaged));
    assert_eq!(
        damaged(&|i| i.events[0].minute = Some(1500)),
        Err(Error::Damaged)
    );
    assert_eq!(damaged(&|i| i.events[0].end = 0), Err(Error::Damaged));
    assert_eq!(damaged(&|i| i.events.reverse()), Err(Error::Damaged));
    assert_eq!(damaged(&|i| i.due.reverse()), Err(Error::Damaged));
    let line = |at| ReminderLine {
        at,
        title: String::new(),
        o: 0,
    };
    assert_eq!(
        damaged(&|i| i.reminders = vec![line(2), line(1)]),
        Err(Error::Damaged)
    );
    assert_eq!(
        damaged(&|i| i.reminders = (0..=NEXT_REMINDERS as i64).map(line).collect()),
        Err(Error::Damaged)
    );
}

#[test]
fn debug_prints_no_word_of_a_memo() {
    let mut f = Fixture::new();
    f.memo(1, "the surprise party");
    f.task("secret plan", None, &[]);
    let zone = f.zone;
    let spec = f.at(date(2026, 10, 20), 17, 0, zone);
    f.task("hidden errand", None, &[spec]);
    let index = f.build();
    let shown = format!("{index:?} {:?}", index.memos().first().map(|m| m.memo));
    for word in ["surprise", "secret", "errand"] {
        assert!(!shown.contains(word), "{shown}");
    }
}

#[test]
fn the_index_of_a_full_agenda_builds_fast_and_agrees_with_a_plain_count() {
    let (agenda, _, _) = filled();
    let now = utc(2026, 11, 25, 8, 0);
    let rule = berlin();
    let mut best = std::time::Duration::MAX;
    let mut index = None;
    for _ in 0..7 {
        let started = Instant::now();
        let built = Index::build(&agenda, now, &rule).unwrap();
        best = best.min(started.elapsed());
        index = Some(built);
    }
    let index = index.unwrap();

    let today = date(2026, 11, 25);
    let due_today_or_before = agenda
        .tasks()
        .filter(|t| !t.done && t.body.due.is_some_and(|w| w.date <= today))
        .count() as u32;
    assert!(due_today_or_before > 0);
    let moment = Moment::at(now, &rule).unwrap();
    let home = index.home(&moment).unwrap();
    assert_eq!(home.tasks, due_today_or_before);
    let menu = index.menu(&moment).unwrap();
    assert_eq!(menu.tasks as usize, agenda.tasks().len());
    assert_eq!(index.memos().len(), agenda.memos().len());
    assert!(
        index.events.len() < agenda.events().len(),
        "only the window"
    );
    assert!(!index.events.is_empty());
    assert_eq!(index.projects as usize, agenda.projects().len());

    let text = index.encode().unwrap();
    let started = Instant::now();
    let read = Index::decode(&text).unwrap();
    let decoded = started.elapsed();
    assert_eq!(read, index);
    eprintln!(
        "Index::build at P_CAPACITY: best of 7 {best:?}; {} bytes, decoded in {decoded:?} \
         (host, opt-level of this profile); {} memo lines, {} event lines",
        text.len(),
        index.memos().len(),
        index.events.len()
    );
}

#[test]
fn the_timeline_is_todays_timed_events_cut_at_the_day_and_ordered() {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let yesterday = date(2026, 10, 19);
    let tomorrow = date(2026, 10, 21);
    let w = |f: &Fixture, d, c| Some(f.when(d, c));
    let span = |start: u16, end: u16| Span { start, end };
    let all_day = w(&f, yesterday, None);
    let until = End::Until {
        date: tomorrow,
        clock: None,
    };
    f.event("all day, three days", all_day, until, &[]);
    let today_all_day = w(&f, today, None);
    f.event("all day", today_all_day, End::Point, &[]);
    let late = w(&f, today, Some(clock(23, 0)));
    f.event("past midnight", late, End::Length(120), &[]);
    let overnight = w(&f, yesterday, Some(clock(22, 0)));
    let until_two = End::Until {
        date: today,
        clock: Some(clock(2, 0)),
    };
    f.event("from last night", overnight, until_two, &[]);
    let nine = w(&f, today, Some(clock(9, 0)));
    f.event("nine to ten", nine, End::Length(60), &[]);
    f.event("nine to half past", nine, End::Length(30), &[]);
    let two = w(&f, today, Some(clock(14, 0)));
    f.event("point", two, End::Point, &[]);
    let next_day = w(&f, tomorrow, Some(clock(0, 30)));
    f.event("tomorrow", next_day, End::Length(30), &[]);
    let index = f.build();

    assert_eq!(
        index.timeline(&moment()),
        [
            span(0, 120),
            span(540, 570),
            span(540, 600),
            span(840, 841),
            span(1380, 1440)
        ],
        "past ones too, a point lasts its minute, cut at both edges, no all-day event"
    );
    assert_eq!(
        index.timeline(&at(tomorrow, 8, 0)),
        [span(0, 60), span(30, 60)],
        "tomorrow: the spill of the late event and its own"
    );
    assert!(index.timeline(&at(date(2026, 12, 1), 8, 0)).is_empty());
    assert!(index.timeline(&at(date(2026, 10, 1), 8, 0)).is_empty());
}

#[test]
fn a_day_without_a_timed_event_has_an_empty_timeline() {
    let mut f = Fixture::new();
    let all_day = Some(f.when(date(2026, 10, 20), None));
    f.event("all day", all_day, End::Point, &[]);
    assert!(f.build().timeline(&moment()).is_empty());
}

#[test]
fn the_timeline_of_p_capacity_events_today_costs_next_to_nothing() {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let events = crate::params::P_CAPACITY.events;
    for n in 0..events {
        let minute = (n * 37) % 1440;
        let start = Some(f.when(today, Some(clock((minute / 60) as u8, (minute % 60) as u8))));
        f.event("busy", start, End::Length(15 + n % 90), &[]);
    }
    let index = f.build();
    let now = moment();
    let mut best = std::time::Duration::MAX;
    let mut spans = Vec::new();
    for _ in 0..7 {
        let started = Instant::now();
        spans = index.timeline(&now);
        best = best.min(started.elapsed());
    }
    assert_eq!(spans.len(), events as usize);
    assert!(spans
        .windows(2)
        .all(|p| (p[0].start, p[0].end) <= (p[1].start, p[1].end)));
    assert!(spans.iter().all(|s| s.start < s.end && s.end <= 1440));
    let started = Instant::now();
    let home = index.home(&now);
    let counted = started.elapsed();
    assert!(home.is_some());
    eprintln!(
        "Index::timeline with {events} events today: best of 7 {best:?}; Index::home \
         over the same events {counted:?} (host, opt-level of this profile)"
    );
}

#[test]
fn an_event_is_in_a_range_of_days_by_the_calendars_rule() {
    let mut f = Fixture::new();
    let (d20, d22) = (date(2026, 10, 20), date(2026, 10, 22));
    let timed = f.event(
        "Timed",
        Some(f.when(d20, Some(clock(23, 0)))),
        End::Length(120),
        &[],
    );
    let all_day = f.event(
        "Span",
        Some(f.when(d20, None)),
        End::Until {
            date: d22,
            clock: None,
        },
        &[],
    );
    let undated = f.event("Undated", None, End::Point, &[]);
    let in_range = |id: EventId, from: Option<CivilDate>, to: Option<CivilDate>| {
        event_between(f.agenda.event(id).unwrap(), from, to)
    };
    let d = |n: u8| Some(date(2026, 10, n));
    // Begins on the 20th at 23:00 and runs into the 21st.
    assert!(in_range(timed, d(21), d(21)));
    assert!(in_range(timed, d(20), d(20)));
    assert!(!in_range(timed, d(22), None));
    assert!(!in_range(timed, None, d(19)));
    // An all-day span covers its last day whole.
    assert!(in_range(all_day, d(22), d(25)));
    assert!(!in_range(all_day, d(23), None));
    // Open bounds take everything dated; only fully open bounds take the undated.
    assert!(in_range(all_day, None, None));
    assert!(in_range(undated, None, None));
    assert!(!in_range(undated, d(1), None));
    assert!(!in_range(undated, None, d(30)));
    assert_eq!(event_begins(f.agenda.event(undated).unwrap()), None);
    assert!(
        event_begins(f.agenda.event(timed).unwrap())
            > event_begins(f.agenda.event(all_day).unwrap())
    );
}

/// An event today at 15:00 whose only reminder is the other side's (`other`), linked through `slot`, and a task
/// with a reminder of the device's own at 17:00.
fn other_side() -> Fixture {
    let mut f = Fixture::new();
    let today = date(2026, 10, 20);
    let text = f.agenda.add_text("x").unwrap();
    let link = crate::connect::Link {
        slot: crate::connect::Slot::Cal,
        epoch: crate::connect::Epoch::new(1).unwrap(),
        id: text,
        version: text,
        ds: UnixSecs::new(0),
        href: text,
        occ: text,
    };
    let reminders = [Reminder {
        other: true,
        ..Reminder::new(ReminderSpec::Before(15))
    }];
    let list = f.agenda.add_reminders(&reminders).unwrap();
    let title = f.agenda.add_text("Dentist").unwrap();
    let start = Some(f.when(today, Some(clock(15, 0))));
    f.agenda
        .add_event(|id| {
            let mut e = Event::new(id, title, Source::Page, UnixSecs::new(100));
            e.start = start;
            e.reminders = list;
            e.link = Some(link);
            e
        })
        .unwrap();
    let own = f.at(today, 17, 0, f.zone);
    f.task("own", None, &[own]);
    f
}

#[test]
fn the_index_keeps_the_other_side_s_reminders_marked_and_filters_when_read() {
    let f = other_side();
    let index = f.build();
    let lines = index.reminders();
    assert_eq!(
        lines
            .iter()
            .map(|l| (l.title.as_str(), l.o))
            .collect::<Vec<_>>(),
        [("Dentist", 1), ("own", 0)]
    );
    assert!(!lines[0].rings(Remind::OFF) && lines[0].rings(Remind::new(true, false)));
    assert!(!lines[0].rings(Remind::new(false, true)));
    assert!(lines[1].rings(Remind::OFF));
    // Standby names the device's own while the switch is off, the other side's once it is on.
    let title = |remind| match index.standby(&moment(), remind) {
        Some(Standby::Reminder { title, .. }) => title.to_owned(),
        other => panic!("{other:?}"),
    };
    assert_eq!(title(Remind::OFF), "own");
    assert_eq!(title(Remind::new(true, false)), "Dentist");
}

#[test]
fn the_file_marks_only_the_other_side_s_lines_and_reads_an_older_file() {
    let index = other_side().build();
    let text = index.encode().unwrap();
    assert_eq!(text.matches("\"o\":1").count(), 1, "{text}");
    assert_eq!(
        text.matches("\"o\"").count(),
        1,
        "the device's line has none"
    );
    assert_eq!(Index::decode(&text), Ok(index));
    let plain = Fixture::new().build();
    let old = plain.encode().unwrap().replace(
        "\"reminders\":[]",
        "\"reminders\":[{\"at\":5,\"title\":\"t\"}]",
    );
    let read = Index::decode(&old).unwrap();
    assert_eq!(read.reminders().len(), 1);
    assert_eq!(read.reminders()[0].o, 0);
}
