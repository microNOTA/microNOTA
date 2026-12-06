// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading a written object back: the components of an object with their properties and alarms as plain data, and the check that an object says what an `Ours` holds.

use super::super::value::{self, When};
use super::super::write::{Alarm, End, Kind, Ours, Time};
use super::super::*;
use super::ITEM_MAX;
use crate::connect::apply::fold::{caldav_priority_from, caldav_priority_to};
use crate::data::ics;

pub(in super::super) struct Prop {
    pub name: String,
    pub value: String,
    pub value_param: Option<String>,
    pub tzid: Option<String>,
}

pub(in super::super) struct Item {
    pub comp: Comp,
    pub props: Vec<Prop>,
    pub alarms: Vec<Vec<Prop>>,
}

impl Item {
    pub fn all(&self, name: &str) -> Vec<&Prop> {
        self.props
            .iter()
            .filter(|p| p.name.eq_ignore_ascii_case(name))
            .collect()
    }

    pub fn one(&self, name: &str) -> Option<&Prop> {
        let all = self.all(name);
        assert!(all.len() <= 1, "{name} twice");
        all.first().copied()
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.one(name)
            .map(|p| value::unescape(&p.value).into_owned())
    }

    pub fn when(&self, name: &str) -> Option<When<'_>> {
        let p = self.one(name)?;
        When::parse(&p.value, p.value_param.as_deref(), p.tzid.as_deref())
    }
}

/// The `VEVENT`s and `VTODO`s of an object, in order, and the zones it defines.
pub(in super::super) fn items(bytes: &[u8]) -> (Vec<Item>, Zones) {
    let mut found: Vec<Item> = Vec::new();
    let mut alarm: Option<Vec<Prop>> = None;
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |e: Event<'_>| {
        match e {
            Event::Begin { comp, .. } => match comp {
                Comp::Event | Comp::Todo => found.push(Item {
                    comp,
                    props: Vec::new(),
                    alarms: Vec::new(),
                }),
                Comp::Alarm => alarm = Some(Vec::new()),
                _ => {}
            },
            Event::End {
                comp: Comp::Alarm, ..
            } => {
                if let (Some(a), Some(i)) = (alarm.take(), found.last_mut()) {
                    i.alarms.push(a);
                }
            }
            Event::End { .. } => {}
            Event::Property(p) => {
                let prop = Prop {
                    name: p.name().to_owned(),
                    value: p.value().to_owned(),
                    value_param: p.param("VALUE").map(str::to_owned),
                    tzid: p.param("TZID").map(str::to_owned),
                };
                match p.parent() {
                    Comp::Alarm => alarm.as_mut().expect("alarm").push(prop),
                    Comp::Event | Comp::Todo => found.last_mut().expect("item").props.push(prop),
                    _ => {}
                }
            }
        }
        Ok(())
    };
    reader.feed(bytes, sink).expect("readable");
    reader.finish(sink).expect("complete");
    (found, reader.zones().clone())
}

/// The marked alarms of an item as the device's `Alarm`s.
fn alarms_of(item: &Item, zones: &Zones) -> Vec<Alarm> {
    let mut out = Vec::new();
    for a in &item.alarms {
        if !a.iter().any(|p| p.name == write::MARKER) {
            continue;
        }
        let t = a.iter().find(|p| p.name == "TRIGGER").expect("trigger");
        out.push(
            write::alarm_of(&t.value, t.value_param.as_deref(), None, zones)
                .expect("a trigger of ours"),
        );
    }
    out
}

fn normalized(text: &str) -> String {
    value::unescape(&ics::text(text)).into_owned()
}

fn nonempty(text: &str) -> Option<String> {
    let n = normalized(text);
    (!n.is_empty()).then_some(n)
}

/// Asserts that `item` of `bytes` says what `ours` holds, every owned field of its kind.
pub(in super::super) fn assert_says(item: &Item, zones: &Zones, ours: &Ours<'_>) {
    assert_eq!(item.text("SUMMARY"), Some(normalized(ours.title)));
    assert_eq!(
        item.text("DESCRIPTION").filter(|t| !t.is_empty()),
        nonempty(ours.notes)
    );
    let tags: Vec<String> = item
        .all("CATEGORIES")
        .iter()
        .flat_map(|p| value::list(&p.value).map(|t| value::unescape(t).into_owned()))
        .collect();
    let want: Vec<String> = ours.tags.iter().filter_map(|t| nonempty(t)).collect();
    assert_eq!(tags, want);
    let time_is = |name: &str, want: Option<Time>| match (item.when(name), want) {
        (None, None) => {}
        (Some(w), Some(t)) => assert!(t.equals(&w, zones), "{name}: {w:?} is not {t:?}"),
        (a, b) => panic!("{name}: {a:?} against {b:?}"),
    };
    assert_eq!(
        alarms_of(item, zones).len(),
        item.alarms
            .iter()
            .filter(|a| a.iter().any(|p| p.name == write::MARKER))
            .count()
    );
    let mut got = alarms_of(item, zones);
    let mut asked = ours.alarms.to_vec();
    let key = |a: &Alarm| format!("{a:?}");
    got.sort_by_key(key);
    asked.sort_by_key(key);
    assert_eq!(got, asked);
    match ours.kind {
        Kind::Event => {
            assert_eq!(item.comp, Comp::Event);
            assert_eq!(
                item.text("LOCATION").filter(|t| !t.is_empty()),
                nonempty(ours.place)
            );
            time_is("DTSTART", ours.start);
            match ours.end {
                End::None => {
                    assert!(item.one("DTEND").is_none() && item.one("DURATION").is_none());
                }
                End::At(t) => {
                    time_is("DTEND", Some(t));
                    assert!(item.one("DURATION").is_none());
                }
                End::Length(m) => {
                    assert!(item.one("DTEND").is_none());
                    let d = item.one("DURATION").expect("duration");
                    assert_eq!(value::parse_duration(&d.value), Some(i64::from(m) * 60));
                }
            }
        }
        Kind::Todo => {
            assert_eq!(item.comp, Comp::Todo);
            time_is("DUE", ours.due);
            let wire = item.one("PRIORITY").and_then(|p| p.value.parse().ok());
            assert_eq!(
                caldav_priority_from(wire),
                caldav_priority_from(caldav_priority_to(ours.priority))
            );
            let status = item.text("STATUS");
            assert_eq!(status.as_deref() == Some("COMPLETED"), ours.done);
            match (ours.done, ours.done_at) {
                (true, Some(at)) => {
                    let w = item.when("COMPLETED").expect("completed");
                    assert_eq!(w.instant(zones, &crate::tz::UTC), Some(at));
                }
                (false, _) => assert!(item.one("COMPLETED").is_none()),
                _ => {}
            }
        }
    }
}

/// The master of `bytes` (the first item without a `RECURRENCE-ID`).
pub(in super::super) fn master(bytes: &str) -> (Item, Zones) {
    let (mut all, zones) = items(bytes.as_bytes());
    let at = all
        .iter()
        .position(|i| i.one("RECURRENCE-ID").is_none())
        .expect("a master");
    (all.swap_remove(at), zones)
}
