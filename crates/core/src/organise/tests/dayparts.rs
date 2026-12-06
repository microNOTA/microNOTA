// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The next occurrence, the parts of the day and the weekend: calendar arithmetic on the
//! recording's local date and time, and with `date::to_utc` the instants on the days Berlin's clock
//! changes.

use crate::date::{self, CivilDate, Clock, LocalDateTime};
use crate::organise::dayparts::{day_part_time, next_occurrence, weekend, DayPart, Defaults};
use crate::params::{P_AFTERNOON, P_EVENING, P_EVT_LEN, P_MIDDAY, P_MORNING};
use crate::time::{Millis, UnixSecs, Weekday};
use crate::tz::{self, TzRule};

fn d(year: u16, month: u8, day: u8) -> CivilDate {
    CivilDate::new(year, month, day).unwrap()
}

fn c(hour: u8, minute: u8) -> Clock {
    Clock::new(hour, minute).unwrap()
}

fn at(date: CivilDate, hour: u8, minute: u8) -> LocalDateTime {
    LocalDateTime {
        date,
        clock: c(hour, minute),
    }
}

fn berlin() -> TzRule {
    tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap()
}

/// The instant of a Berlin wall time, as `to_utc` has it.
fn utc(date: CivilDate, hour: u8, minute: u8) -> UnixSecs {
    date::to_utc(date, Some(c(hour, minute)), &berlin())
}

#[test]
fn a_time_later_than_the_recording_is_the_recordings_day() {
    let today = d(2026, 10, 29);
    assert_eq!(next_occurrence(c(17, 0), at(today, 15, 0)), Some(today));
    assert_eq!(next_occurrence(c(17, 0), at(today, 16, 59)), Some(today));
}

#[test]
fn a_time_equal_to_the_recording_is_the_next_day() {
    let today = d(2026, 10, 29);
    assert_eq!(
        next_occurrence(c(17, 0), at(today, 17, 0)),
        Some(d(2026, 10, 30))
    );
}

#[test]
fn a_time_before_the_recording_is_the_next_day() {
    let today = d(2026, 10, 29);
    assert_eq!(
        next_occurrence(c(17, 0), at(today, 17, 1)),
        Some(d(2026, 10, 30))
    );
    assert_eq!(
        next_occurrence(c(17, 0), at(today, 18, 0)),
        Some(d(2026, 10, 30))
    );
}

#[test]
fn um_17_uhr_at_15_and_at_18() {
    let today = d(2026, 10, 29);
    let first = next_occurrence(c(17, 0), at(today, 15, 0)).unwrap();
    let second = next_occurrence(c(17, 0), at(today, 18, 0)).unwrap();
    assert_eq!((first, second), (today, d(2026, 10, 30)));
    // The instants, by the day's own offset (CET after the clock change of the 25th).
    assert_eq!(utc(first, 17, 0), utc(today, 17, 0));
    assert_eq!(utc(second, 17, 0).get() - utc(first, 17, 0).get(), 86_400);
}

#[test]
fn a_time_across_midnight_is_the_next_day() {
    let today = d(2026, 10, 29);
    assert_eq!(
        next_occurrence(c(0, 30), at(today, 23, 50)),
        Some(d(2026, 10, 30))
    );
    assert_eq!(next_occurrence(c(0, 30), at(today, 0, 10)), Some(today));
    assert_eq!(next_occurrence(c(23, 59), at(today, 0, 0)), Some(today));
    assert_eq!(
        next_occurrence(c(0, 0), at(today, 0, 0)),
        Some(d(2026, 10, 30))
    );
}

#[test]
fn the_next_day_crosses_a_month_and_a_year() {
    assert_eq!(
        next_occurrence(c(8, 0), at(d(2026, 12, 31), 23, 0)),
        Some(d(2027, 1, 1))
    );
    assert_eq!(
        next_occurrence(c(8, 0), at(d(2028, 2, 28), 23, 0)),
        Some(d(2028, 2, 29))
    );
}

#[test]
fn there_is_no_next_day_past_the_last_date() {
    let last = d(9999, 12, 31);
    assert_eq!(next_occurrence(c(8, 0), at(last, 9, 0)), None);
    assert_eq!(next_occurrence(c(8, 0), at(last, 7, 0)), Some(last));
    assert_eq!(weekend(at(last, 12, 0), &Defaults::default()), None);
}

#[test]
fn a_time_in_the_spring_forward_gap_lands_after_the_gap() {
    // 2026-03-29: Berlin jumps from 02:00 to 03:00. Said on the evening before, "um halb drei"
    // is the 29th, which has no 02:30: `to_utc` moves it forward by the gap.
    let date = next_occurrence(c(2, 30), at(d(2026, 3, 28), 23, 30)).unwrap();
    assert_eq!(date, d(2026, 3, 29));
    assert_eq!(utc(date, 2, 30), utc(date, 3, 30));
    assert_eq!(
        utc(date, 3, 30).get(),
        date.days() * 86_400 + 90 * 60,
        "03:30 CEST is 01:30 UTC"
    );
    // Said at 01:30 on the day itself it is the same day, still the gap.
    let same_day = next_occurrence(c(2, 30), at(d(2026, 3, 29), 1, 30)).unwrap();
    assert_eq!(same_day, d(2026, 3, 29));
    assert_eq!(utc(same_day, 2, 30), utc(date, 3, 30));
}

#[test]
fn a_time_in_the_fall_back_overlap_is_the_earlier_instant() {
    // 2026-10-25: 03:00 CEST turns back to 02:00 CET, so 02:30 happens twice; the earlier is CEST.
    let date = next_occurrence(c(2, 30), at(d(2026, 10, 24), 22, 0)).unwrap();
    assert_eq!(date, d(2026, 10, 25));
    let first_pass = UnixSecs::new(date.days() * 86_400 + 30 * 60); // 02:30 CEST is 00:30 UTC
    assert_eq!(utc(date, 2, 30), first_pass);
    assert_eq!(
        utc(date, 3, 0).get() - first_pass.get(),
        5400,
        "03:00 CET is 90 minutes later"
    );
}

#[test]
fn every_part_of_the_day_has_its_time() {
    let defaults = Defaults::default();
    assert_eq!(day_part_time(DayPart::Morning, &defaults), c(9, 0));
    assert_eq!(day_part_time(DayPart::Midday, &defaults), c(12, 0));
    assert_eq!(day_part_time(DayPart::Afternoon, &defaults), c(15, 0));
    assert_eq!(day_part_time(DayPart::Evening, &defaults), c(19, 0));
    assert_eq!(DayPart::ALL.len(), 4);
}

#[test]
fn the_morning_follows_the_setting_and_the_others_do_not() {
    let defaults = Defaults {
        morning: c(7, 0),
        ..Defaults::default()
    };
    assert_eq!(day_part_time(DayPart::Morning, &defaults), c(7, 0));
    assert_eq!(day_part_time(DayPart::Midday, &defaults), P_MIDDAY);
    assert_eq!(day_part_time(DayPart::Afternoon, &defaults), P_AFTERNOON);
    assert_eq!(day_part_time(DayPart::Evening, &defaults), P_EVENING);
}

#[test]
fn the_defaults_are_the_parameters() {
    let defaults = Defaults::default();
    assert_eq!(defaults.event_len, P_EVT_LEN);
    assert_eq!(defaults.event_len, Millis::from_secs(3600));
    assert_eq!(defaults.morning, P_MORNING);
}

#[test]
fn a_part_of_the_day_without_a_day_is_the_next_such_time() {
    // "Heute Abend" has a day; "am Abend" does not: 19:00 after the recording, else tomorrow.
    let defaults = Defaults::default();
    let evening = day_part_time(DayPart::Evening, &defaults);
    let today = d(2026, 10, 29);
    assert_eq!(next_occurrence(evening, at(today, 14, 0)), Some(today));
    assert_eq!(
        next_occurrence(evening, at(today, 19, 0)),
        Some(d(2026, 10, 30))
    );
    let morning = day_part_time(DayPart::Morning, &defaults);
    assert_eq!(
        next_occurrence(morning, at(today, 14, 0)),
        Some(d(2026, 10, 30))
    );
}

#[test]
fn the_weekend_said_on_each_weekday_is_the_coming_saturday() {
    let saturday = d(2026, 10, 31);
    for (date, weekday) in [
        (d(2026, 10, 26), Weekday::Mon),
        (d(2026, 10, 27), Weekday::Tue),
        (d(2026, 10, 28), Weekday::Wed),
        (d(2026, 10, 29), Weekday::Thu),
        (d(2026, 10, 30), Weekday::Fri),
    ] {
        assert_eq!(date.weekday(), weekday);
        for (hour, minute) in [(0, 0), (8, 59), (9, 0), (23, 59)] {
            assert_eq!(
                weekend(at(date, hour, minute), &Defaults::default()),
                Some(saturday),
                "{weekday:?} {hour}:{minute:02}"
            );
        }
    }
}

#[test]
fn the_weekend_said_on_saturday_before_the_morning_is_that_day() {
    let saturday = d(2026, 10, 31);
    assert_eq!(saturday.weekday(), Weekday::Sat);
    let defaults = Defaults::default();
    assert_eq!(weekend(at(saturday, 0, 0), &defaults), Some(saturday));
    assert_eq!(weekend(at(saturday, 8, 59), &defaults), Some(saturday));
}

#[test]
fn the_weekend_said_on_saturday_from_the_morning_on_is_next_weeks() {
    let saturday = d(2026, 10, 31);
    let defaults = Defaults::default();
    assert_eq!(weekend(at(saturday, 9, 0), &defaults), Some(d(2026, 11, 7)));
    assert_eq!(weekend(at(saturday, 9, 1), &defaults), Some(d(2026, 11, 7)));
    assert_eq!(
        weekend(at(saturday, 23, 59), &defaults),
        Some(d(2026, 11, 7))
    );
}

#[test]
fn the_weekend_said_on_sunday_is_next_weeks_saturday() {
    let sunday = d(2026, 11, 1);
    assert_eq!(sunday.weekday(), Weekday::Sun);
    for (hour, minute) in [(0, 0), (8, 0), (9, 0), (20, 0)] {
        assert_eq!(
            weekend(at(sunday, hour, minute), &Defaults::default()),
            Some(d(2026, 11, 7))
        );
    }
}

#[test]
fn the_weekends_cut_off_is_the_morning_setting() {
    let saturday = d(2026, 10, 31);
    let early = Defaults {
        morning: c(7, 0),
        ..Defaults::default()
    };
    let late = Defaults {
        morning: c(10, 0),
        ..Defaults::default()
    };
    assert_eq!(weekend(at(saturday, 8, 0), &early), Some(d(2026, 11, 7)));
    assert_eq!(weekend(at(saturday, 6, 59), &early), Some(saturday));
    assert_eq!(weekend(at(saturday, 9, 30), &late), Some(saturday));
    assert_eq!(weekend(at(saturday, 10, 0), &late), Some(d(2026, 11, 7)));
}

#[test]
fn on_a_thursday_tomorrow_saturday_midday_and_the_weekend() {
    let thursday = d(2026, 10, 29);
    assert_eq!(thursday.weekday(), Weekday::Thu);
    let recorded = at(thursday, 11, 0);
    let defaults = Defaults::default();

    // "Remind me tomorrow": Friday at the morning default.
    let friday = thursday.add_days(1).unwrap();
    assert_eq!(friday.weekday(), Weekday::Fri);
    assert_eq!(day_part_time(DayPart::Morning, &defaults), c(9, 0));
    assert_eq!(
        utc(friday, 9, 0),
        date::to_utc(friday, Some(defaults.morning), &berlin())
    );

    // "Lunch with Ben on Saturday at Mittag": Saturday 12:00, lasting the event length.
    let saturday = d(2026, 10, 31);
    let lunch = day_part_time(DayPart::Midday, &defaults);
    let start = utc(saturday, lunch.hour(), lunch.minute());
    let end = start.get() + (defaults.event_len.get() / 1000) as i64;
    assert_eq!(end - start.get(), 3600);

    // "Meet Clara at the weekend": the same Saturday.
    assert_eq!(weekend(recorded, &defaults), Some(saturday));
}
