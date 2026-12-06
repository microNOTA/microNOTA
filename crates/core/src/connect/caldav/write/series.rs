// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An occurrence's id as a [`Time`] the splice can write: the id is the original start in the series' own form
//! (`20261207T100000`, `…Z` or `20261207`), so a zoned series needs the zone its master's `DTSTART` names.
//!
//! A floating series, a zone the tz table does not know and an id with seconds cannot be told to the other side exactly:
//! each is refused as [`Reason::Repeat`] (the occurrence stays on the device, marked not synced).

use crate::connect::Reason;
use crate::data::ics::Zone;
use crate::date::Clock;
use crate::params::K_CONN_ITEM_MAX;
use crate::text::ical::write::Time;
use crate::text::ical::{parse_local, Comp, Event, Form, Reader, Reject};

/// The occurrence `id` of the series in `stored`, as a time to hand to the splice.
pub(super) fn occurrence(stored: &[u8], id: &str) -> Result<Time, Reason> {
    let (local, form) = parse_local(id).ok_or(Reason::Malformed)?;
    let date = local.date().ok_or(Reason::Malformed)?;
    if form == Form::Date {
        return Ok(Time::day(date));
    }
    if local.second != 0 {
        return Err(Reason::Repeat);
    }
    let clock = Clock::new(local.hour, local.minute).ok_or(Reason::Malformed)?;
    if form == Form::Utc {
        return Ok(Time::at(date, clock, Zone::Utc));
    }
    let zone = master_zone(stored).ok_or(Reason::Repeat)?;
    Ok(Time::at(date, clock, zone))
}

/// What the master's `DTSTART` is told in, when that is a zone of the tz table.
fn master_zone(stored: &[u8]) -> Option<Zone> {
    let mut found = Master::default();
    let mut reader = Reader::new(K_CONN_ITEM_MAX);
    {
        let mut sink = |event: Event<'_>| found.event(event);
        for piece in stored.chunks(4096) {
            reader.feed(piece, &mut sink).ok()?;
            crate::pause::point();
        }
        reader.finish(&mut sink).ok()?;
    }
    Zone::named(found.zone?.as_deref()?)
}

/// The `TZID` of the `DTSTART` of the first event without a `RECURRENCE-ID` (`Some(None)`: it has none).
#[derive(Default)]
struct Master {
    open: bool,
    start: Option<Option<String>>,
    overridden: bool,
    zone: Option<Option<String>>,
}

impl Master {
    fn event(&mut self, event: Event<'_>) -> Result<(), Reject> {
        match event {
            Event::Begin {
                comp: Comp::Event, ..
            } => {
                *self = Master {
                    open: true,
                    zone: self.zone.take(),
                    ..Master::default()
                }
            }
            Event::End {
                comp: Comp::Event, ..
            } if self.open => {
                self.open = false;
                if !self.overridden && self.zone.is_none() {
                    self.zone = self.start.take();
                }
            }
            Event::Property(p) if self.open && p.parent() == Comp::Event => {
                if p.is("DTSTART") && self.start.is_none() {
                    self.start = Some(p.param("TZID").map(str::to_owned));
                } else if p.is("RECURRENCE-ID") {
                    self.overridden = true;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
