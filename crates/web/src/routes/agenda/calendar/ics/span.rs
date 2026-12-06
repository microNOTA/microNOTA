// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The week's or month's calendar file: every event of
//! the span as `VEVENT`s, one `VTIMEZONE` for each zone the timed events are told in. The
//! file is written one event at a time as the transfer asks for bytes, so it is never held whole;
//! the events themselves are read once before the first byte (an error cannot come mid-stream).
//!
//! `GET /calendar.ics?week=|month=`: `SpanFile` is a `Producer` that writes `begin`, one `timezone`
//! per zone, then one `event` per refill, then `finish`; `WebBackend::calendar_events(from, to)`,
//! `EventDetail::in_range`, `IsoWeek::span` and `YearMonth::span`; the week and month pages link it
//! (**Week as .ics**, **Month as .ics**) only for a span with events.
//!
//! An event is told in its own zone (`zone_of`).

use std::io;
use std::ops::RangeInclusive;
use std::vec::IntoIter;

use nota_core::data::ics::{self, Item, Zone};
use nota_core::settings::ZoneName;

use crate::backend::EventDetail;
use crate::http::Producer;

pub(super) struct SpanFile {
    pending: String,
    sent: usize,
    events: IntoIter<EventDetail>,
    host: String,
    device: Option<ZoneName>,
    finished: bool,
}

impl SpanFile {
    /// The file of `events` (dated ones; an undated event is left out like in the single file).
    pub(super) fn new(
        events: Vec<EventDetail>,
        host: String,
        device: Option<ZoneName>,
    ) -> SpanFile {
        let events: Vec<EventDetail> = events
            .into_iter()
            .filter(|event| event.ics().dated())
            .collect();
        let mut pending = String::new();
        ics::begin(&mut pending);
        for (zone, years) in zones_of(&events, device) {
            ics::timezone(&mut pending, zone, years);
        }
        SpanFile {
            pending,
            sent: 0,
            events: events.into_iter(),
            host,
            device,
            finished: false,
        }
    }

    /// The next piece of the file into `pending`; `false` at the end.
    fn refill(&mut self) -> bool {
        self.pending.clear();
        self.sent = 0;
        if let Some(detail) = self.events.next() {
            let item = detail.ics();
            let zone = ics::zone_of(&item, self.device);
            ics::event(&mut self.pending, &item, &self.host, zone);
            return true;
        }
        if self.finished {
            return false;
        }
        self.finished = true;
        ics::finish(&mut self.pending);
        true
    }
}

/// The zones of the timed events in the order they first appear, each with the years its
/// `VTIMEZONE` must be right for (the union of its events').
fn zones_of(events: &[EventDetail], device: Option<ZoneName>) -> Vec<(Zone, RangeInclusive<i64>)> {
    let mut zones: Vec<(Zone, RangeInclusive<i64>)> = Vec::new();
    for event in events {
        let item: Item<'_> = event.ics();
        if !item.timed() {
            continue;
        }
        let zone = ics::zone_of(&item, device);
        let years = ics::years(&item);
        match zones.iter_mut().find(|(known, _)| *known == zone) {
            Some((_, held)) => {
                *held = *held.start().min(years.start())..=*held.end().max(years.end());
            }
            None => zones.push((zone, years)),
        }
    }
    zones
}

impl Producer for SpanFile {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut at = 0;
        while at < buf.len() {
            if self.sent == self.pending.len() && !self.refill() {
                break;
            }
            let bytes = &self.pending.as_bytes()[self.sent..];
            let take = bytes.len().min(buf.len() - at);
            buf[at..at + take].copy_from_slice(&bytes[..take]);
            self.sent += take;
            at += take;
        }
        Ok(at)
    }
}

#[cfg(test)]
mod tests;
