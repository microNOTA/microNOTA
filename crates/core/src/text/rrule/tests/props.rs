// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Properties: the expander against an independent day-by-day oracle (RFC 5545's rule read as "which days belong"), the invariants of any answer, and no panic on any rule or any damaged object.

use proptest::prelude::*;

use super::*;
use crate::text::testing::mutated;
use crate::tz::{civil_from_days, weekday_of_days};

#[derive(Debug, Clone)]
struct Spec {
    freq: u8,
    interval: i64,
    by_day: Vec<(i8, u8)>,
    by_month_day: Vec<i8>,
    by_month: Vec<u8>,
    wkst: u8,
    tail: Tail,
}

#[derive(Debug, Clone)]
enum Tail {
    Forever,
    Count(i64),
    Until(i64),
}

const WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

impl Spec {
    fn text(&self) -> String {
        let freq = ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"][usize::from(self.freq)];
        let mut out = format!(
            "FREQ={freq};INTERVAL={};WKST={}",
            self.interval,
            WEEKDAYS[usize::from(self.wkst)]
        );
        if !self.by_day.is_empty() {
            let items: Vec<String> = self
                .by_day
                .iter()
                .map(|(ord, w)| {
                    let ord = if *ord == 0 {
                        String::new()
                    } else {
                        ord.to_string()
                    };
                    format!("{ord}{}", WEEKDAYS[usize::from(*w)])
                })
                .collect();
            out += &format!(";BYDAY={}", items.join(","));
        }
        if !self.by_month_day.is_empty() {
            let items: Vec<String> = self.by_month_day.iter().map(i8::to_string).collect();
            out += &format!(";BYMONTHDAY={}", items.join(","));
        }
        if !self.by_month.is_empty() {
            let items: Vec<String> = self.by_month.iter().map(u8::to_string).collect();
            out += &format!(";BYMONTH={}", items.join(","));
        }
        match self.tail {
            Tail::Forever => {}
            Tail::Count(n) => out += &format!(";COUNT={n}"),
            Tail::Until(days) => {
                let (y, m, d) = civil_from_days(days);
                out += &format!(";UNTIL={y:04}{m:02}{d:02}");
            }
        }
        out
    }
}

fn spec() -> impl Strategy<Value = Spec> {
    let by_day = proptest::collection::vec(
        (
            prop_oneof![4 => Just(0i8), 1 => 1..=5i8, 1 => -5..=-1i8],
            0..7u8,
        ),
        0..4,
    );
    let tail = prop_oneof![
        2 => Just(Tail::Forever),
        2 => (1..40i64).prop_map(Tail::Count),
        1 => (19_700..21_000i64).prop_map(Tail::Until),
    ];
    (
        0..4u8,
        1..5i64,
        by_day,
        proptest::collection::vec(prop_oneof![1..=31i8, -31..=-1i8], 0..3),
        proptest::collection::vec(1..=12u8, 0..3),
        0..7u8,
        tail,
    )
        .prop_map(
            |(freq, interval, mut by_day, by_month_day, by_month, wkst, tail)| {
                // what the table of RFC 5545 allows: no ordinal on daily or weekly, none beside BYMONTHDAY, no BYMONTHDAY on weekly
                let ordinals = matches!(freq, 2 | 3) && by_month_day.is_empty();
                if !ordinals {
                    by_day.iter_mut().for_each(|d| d.0 = 0);
                }
                let by_month_day = if freq == 1 { Vec::new() } else { by_month_day };
                Spec {
                    freq,
                    interval,
                    by_day,
                    by_month_day,
                    by_month,
                    wkst,
                    tail,
                }
            },
        )
}

fn wd(day: i64) -> u8 {
    u8::try_from((day + 3).rem_euclid(7)).unwrap()
}

fn month_length(y: i64, m: u8) -> i64 {
    i64::from(crate::time::days_in_month(u16::try_from(y).unwrap(), m).unwrap())
}

/// Whether `day` belongs to the series that starts on `start`, by what the rule says of a day and not by how a period is expanded.
fn member(r: &Spec, start: i64, day: i64) -> bool {
    let ((y, m, dom), (y0, m0, dom0)) = (civil_from_days(day), civil_from_days(start));
    let week = |d: i64| (d - i64::from((wd(d) + 7 - r.wkst) % 7)).div_euclid(7);
    let aligned = match r.freq {
        0 => day - start,
        1 => week(day) - week(start),
        2 => (y * 12 + i64::from(m)) - (y0 * 12 + i64::from(m0)),
        _ => y - y0,
    };
    if aligned % r.interval != 0 || (!r.by_month.is_empty() && !r.by_month.contains(&m)) {
        return false;
    }
    let len = month_length(y, m);
    let dom_i = i64::from(dom);
    if !r.by_month_day.is_empty()
        && !r.by_month_day.iter().any(|v| {
            let v = i64::from(*v);
            v == dom_i || v + len + 1 == dom_i
        })
    {
        return false;
    }
    if r.by_day.is_empty() && r.by_month_day.is_empty() {
        return match r.freq {
            0 => true,
            1 => wd(day) == wd(start),
            2 => dom == dom0,
            _ => (!r.by_month.is_empty() || m == m0) && dom == dom0,
        };
    }
    if r.by_day.is_empty() {
        return true;
    }
    let in_month = r.freq == 2 || !r.by_month.is_empty();
    let (index, last) = if in_month {
        (dom_i, len)
    } else {
        let first = days_from_civil(y, 1, 1);
        let year_len = days_from_civil(y + 1, 1, 1) - first;
        (day - first + 1, year_len)
    };
    r.by_day.iter().any(|(ord, w)| {
        let ord = i64::from(*ord);
        *w == wd(day)
            && (ord == 0
                || (ord > 0 && (index - 1) / 7 + 1 == ord)
                || (ord < 0 && (last - index) / 7 + 1 == -ord))
    })
}

fn oracle(r: &Spec, start: i64, to: i64) -> Vec<i64> {
    let (mut out, mut counted) = (Vec::new(), 0);
    for day in start..=to {
        if day != start && !member(r, start, day) {
            continue;
        }
        if matches!(r.tail, Tail::Until(until) if day > until) {
            break;
        }
        counted += 1;
        if matches!(r.tail, Tail::Count(n) if counted > n) {
            break;
        }
        out.push(day);
    }
    out
}

fn text_of(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}{m:02}{d:02}")
}

proptest! {
    #[test]
    fn the_expander_agrees_with_the_day_by_day_oracle(
        spec in spec(),
        start in 19_358..20_800i64,
        span in 1..900i64,
        lead in 0..900i64,
    ) {
        let (from, to) = (start + lead.min(span), start + span);
        let case = Case::new(&text_of(start)).rule(&spec.text());
        let got = case.run(&text_of(from), &text_of(to)).unwrap();
        let want: Vec<String> = oracle(&spec, start, to)
            .into_iter()
            .filter(|d| *d >= from)
            .map(text_of)
            .collect();
        let cut = want.len() > MAX_OCCURRENCES;
        prop_assert_eq!(got.repeat, if cut { Repeat::Cut } else { Repeat::Whole }, "{}", spec.text());
        prop_assert_eq!(dates(&got), want[..want.len().min(MAX_OCCURRENCES)].to_vec(), "{} from {}", spec.text(), start);
    }

    #[test]
    fn a_timed_zoned_series_has_the_same_days_as_the_all_day_one(
        spec in spec(),
        start in 19_358..20_800i64,
        span in 1..400i64,
    ) {
        let rule = spec.text();
        let (from, to) = (text_of(start), text_of(start + span));
        let all_day = Case::new(&text_of(start)).rule(&rule);
        let all_day = all_day.run(&from, &to).unwrap();
        let timed = Case::new(&format!("{}T093000", text_of(start))).tz("Europe/Berlin").rule(&rule);
        let timed = timed.run(&from, &to).unwrap();
        prop_assert_eq!(dates(&timed), dates(&all_day), "{}", rule);
    }
}

fn check_answer(got: &Expanded, from: i64, to: i64) -> Result<(), TestCaseError> {
    prop_assert!(got.occurrences.len() <= MAX_OCCURRENCES);
    let keys: Vec<_> = got
        .occurrences
        .iter()
        .map(|o| (o.at, o.id.clone()))
        .collect();
    prop_assert!(keys.windows(2).all(|w| w[0] <= w[1]), "sorted");
    for occ in &got.occurrences {
        prop_assert!(day_of(occ.start.local()) <= to, "starts inside: {}", occ.id);
        prop_assert!(day_of(occ.end.local()) >= from, "ends inside: {}", occ.id);
        prop_assert!(occ.at.get() >= -DAY * 400, "{}", occ.id);
    }
    Ok(())
}

fn junk_rule() -> impl Strategy<Value = String> {
    prop_oneof![
        r"FREQ=(DAILY|WEEKLY|MONTHLY|YEARLY);[A-Z0-9=;,+-]{0,60}",
        r"[A-Z0-9=;,+\-]{0,80}",
        r"FREQ=(DAILY|WEEKLY|MONTHLY|YEARLY)(;(INTERVAL|COUNT|BYDAY|BYMONTHDAY|BYMONTH|BYSETPOS|UNTIL|WKST)=[-+0-9A-Z,]{0,12}){0,6}",
    ]
}

proptest! {
    #[test]
    fn any_rule_gives_a_sorted_bounded_answer_inside_the_window(
        rule in junk_rule(),
        form in 0..4usize,
        start in 19_358..20_800i64,
        span in 0..1500i64,
        lead in 0..1500i64,
    ) {
        let text = text_of(start);
        let value = [text.clone(), format!("{text}T093000"), format!("{text}T093000Z"), format!("{text}T023000")][form].clone();
        let mut case = Case::new(&value).rule(&rule);
        if form == 3 {
            case = case.tz("Europe/Berlin");
        }
        let (from, to) = (start + lead.min(span), start + span);
        let got = case.run(&text_of(from), &text_of(to)).unwrap();
        check_answer(&got, from, to)?;
    }

    #[test]
    fn any_damaged_object_is_read_or_refused_never_a_panic(
        edits in proptest::collection::vec((any::<usize>(), any::<u8>(), any::<u8>()), 0..6),
        which in 0..3usize,
    ) {
        let names = ["gen-se-001", "gen-se-002", "gen-se-003"];
        let base = series::fixture(names[which]);
        let bytes = mutated(&base, &edits);
        let mut reader = crate::text::ical::Reader::new(crate::params::K_CONN_ITEM_MAX);
        let mut series = Series::new();
        let sink = &mut |e: crate::text::ical::Event<'_>| {
            series.event(&e);
            Ok(())
        };
        let read = reader.feed(&bytes, sink).and_then(|()| reader.finish(sink));
        let zones = reader.zones().clone();
        if read.is_ok() {
            let bounds = Bounds::new(day("20261101"), day("20270301"));
            if let Ok(got) = series.expand(&zones, &zone("Europe/Berlin"), bounds) {
                check_answer(&got, day("20261101").days(), day("20270301").days())?;
            }
        }
    }
}

#[test]
fn the_weekday_helper_agrees_with_the_calendar() {
    for day in [0, 1, 19_000, 20_000, 40_000] {
        assert_eq!(
            usize::from(wd(day)),
            CivilDate::from_days(day).unwrap().weekday().index()
        );
        assert_eq!((weekday_of_days(day) + 6) % 7, wd(day));
    }
}
