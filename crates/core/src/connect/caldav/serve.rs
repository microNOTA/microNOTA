// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! CalDAV for the `tx` thread's driver: what a row needs to run its conversations ([`Setup`]), the conversations of an order
//! ([`push`], [`read`], [`lists`]) and the shapes the driver reads them through (`Reading` for [`Read`], `Listing` for the
//! discovery). The firmware's carrier and the sim's `FakeDav` run exactly this; nothing here sends a byte or holds a secret
//! (the password stays with the carrier, `Auth::Basic`).
//!
//! * A **push** is [`Write`] with the row's [`Layout`]: the Calendar row's collection takes the events, a task goes into the
//!   list its put names, a list is made in the calendar home (the parent of a collection the row knows).
//! * A **read** is [`Read`] of one collection: the order's [`Spot`] names it, the days and the links the device holds there.
//! * **Lists** are a [`Discovery`] from the row's address, offered as [`RemoteList`]s (the page's own discovery, with its
//!   confirmed host and words, drives `Discovery` itself).
//! * Nothing is fetched by address on its own (the read's multiget is part of it) and CalDAV has no sign-in to renew or take
//!   back: those orders have no conversation.

use super::{Cause, Discovery, Found, Layout, Read, ReadSpec, Want, Write};
use crate::connect::conv::{Answer, Conversation, Failure, Flow, Head, Host, Hosts, Step};
use crate::connect::lists::RemoteList;
use crate::connect::phase::{Puts, ReadAsk};
use crate::connect::run::{Fault, Listing, ReadEnd, Reading};
use crate::connect::{ConnSettings, ConnState, Epoch, Problem, ReadCursor, Seen, Slot};
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::tzdb;

/// What a CalDAV row needs besides the order: its server, the device's zone and clock, and where things live.
#[derive(Clone)]
pub struct Setup {
    pub slot: Slot,
    pub host: Host,
    /// The address as stored (`https://host[:port]/path`), where a discovery starts.
    pub address: String,
    pub epoch: Epoch,
    pub zone_name: String,
    pub zone: TzRule,
    pub layout: Layout,
    pub now: UnixSecs,
}

impl Setup {
    /// `None` for a row whose address has no host or a zone the table does not know (a device without a zone is not ready).
    pub fn new(
        slot: Slot,
        settings: &ConnSettings,
        layout: Layout,
        zone_name: &str,
        now: UnixSecs,
    ) -> Option<Setup> {
        Some(Setup {
            slot,
            host: Host::of_url(&settings.url)?,
            address: settings.url.clone(),
            epoch: settings.epoch,
            zone_name: zone_name.to_owned(),
            zone: tzdb::lookup(zone_name)?,
            layout,
            now,
        })
    }

    /// The hosts of the row, for the driver's check before every send.
    pub fn hosts(settings: &ConnSettings) -> Option<Hosts> {
        Hosts::of(settings, None).ok()
    }
}

/// Where the row's items live, from its state: the Calendar row's collection takes the events, and the calendar home
/// (the parent of any collection the row knows) is where a list is made.
pub fn layout_of(slot: Slot, state: &ConnState) -> Layout {
    let known = state
        .cal
        .as_ref()
        .map(|c| c.id.as_str())
        .or_else(|| state.lists.first().map(|l| l.id.as_str()));
    Layout {
        events: (slot == Slot::Cal)
            .then(|| state.cal.as_ref().map(|c| c.id.clone()))
            .flatten(),
        home: known.and_then(Layout::home_of),
    }
}

/// The conversation of a push.
pub fn push(setup: &Setup, puts: Puts) -> Box<dyn Conversation> {
    Box::new(Write::new(
        setup.host.clone(),
        setup.layout.clone(),
        puts,
        &setup.zone_name,
        setup.now,
    ))
}

/// The conversation of a read; `None` when the order names no collection or the request cannot be made.
pub fn read(setup: &Setup, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
    let spot = ask.spot.as_ref()?;
    let read = Read::new(ReadSpec {
        host: setup.host.clone(),
        collection: spot.collection.clone(),
        want: Want::of(setup.slot),
        cursor: ask.cursor.clone(),
        epoch: setup.epoch,
        zone: setup.zone,
        window: spot.window,
        entered: spot.entered,
        known: Box::new(spot.links.clone()),
    })
    .ok()?;
    Some(Box::new(read))
}

/// The calendars (Calendar row) or task lists (Tasks row) the account offers.
pub fn lists(setup: &Setup) -> Option<Box<dyn Listing>> {
    let found = Discovery::new(&setup.address, Want::of(setup.slot), None).ok()?;
    Some(Box::new(Lists(found)))
}

impl Reading for Read {
    fn resume(&self) -> Option<ReadCursor> {
        Read::resume(self)
    }

    fn finished(&mut self) -> ReadEnd {
        ReadEnd {
            cursor: self.cursor(),
            full: self.full(),
            margin: None,
        }
    }

    fn take_listed(&mut self) -> Vec<Seen> {
        Read::take_listed(self)
    }
}

/// A [`Discovery`] as a [`Listing`].
struct Lists(Discovery);

impl Answer for Lists {
    fn head(&mut self, head: &Head) -> Flow {
        self.0.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.0.piece(bytes)
    }
}

impl Conversation for Lists {
    fn step(&mut self) -> Step {
        self.0.step()
    }

    fn end(&mut self) {
        self.0.end();
    }

    fn failed(&mut self, failure: Failure) {
        self.0.failed(failure);
    }
}

impl Listing for Lists {
    fn lists(&mut self) -> Result<Vec<RemoteList>, Fault> {
        match self.0.result() {
            Ok(Found::Collections { list, .. }) => Ok(list
                .into_iter()
                .map(|c| RemoteList {
                    id: c.id,
                    name: c.name,
                    changed: None,
                })
                .collect()),
            // another host is the page's to confirm; the driver's order never follows it
            Ok(Found::Moved(_)) => Err(Fault::problem(Problem::Server)),
            Err(Cause::Unreachable) => Err(Fault::TRY_AGAIN),
            Err(Cause::Certificate) => Err(Fault::problem(Problem::Certificate)),
            Err(Cause::Login) => Err(Fault::problem(Problem::Password)),
            Err(Cause::NoCollection) => Err(Fault::problem(Problem::Gone)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::tests::{caldav, epoch};
    use crate::connect::{Chosen, ListChoice};
    use crate::time::UnixSecs;

    fn state() -> ConnState {
        ConnState::new(crate::connect::Kind::CalDav, epoch(), UnixSecs::new(1))
    }

    #[test]
    fn events_go_to_the_calendar_row_s_collection_and_lists_are_made_in_its_home() {
        let mut s = state();
        s.cal = Some(Chosen {
            id: "/dav/cal/work/".to_owned(),
            name: "Work".to_owned(),
        });
        let layout = layout_of(Slot::Cal, &s);
        assert_eq!(layout.events.as_deref(), Some("/dav/cal/work/"));
        assert_eq!(layout.home.as_deref(), Some("/dav/cal/"));
        // the Tasks row has no events and finds the home from its lists
        let mut t = state();
        t.lists.push(ListChoice {
            id: "/dav/cal/todo/".to_owned(),
            name: "Todo".to_owned(),
            project: 1,
            default: true,
            cursor: None,
        });
        let layout = layout_of(Slot::Task, &t);
        assert_eq!(layout.events, None);
        assert_eq!(layout.home.as_deref(), Some("/dav/cal/"));
        // nothing chosen yet: nowhere
        assert_eq!(layout_of(Slot::Task, &state()), Layout::default());
    }

    #[test]
    fn a_setup_needs_a_host_and_a_zone_the_table_knows() {
        let settings = caldav();
        let make = |zone: &str| {
            Setup::new(
                Slot::Cal,
                &settings,
                Layout::default(),
                zone,
                UnixSecs::new(1),
            )
        };
        assert!(make("Europe/Berlin").is_some());
        assert!(make("Mars/Base").is_none());
        let mut bad = caldav();
        bad.url = "not an address".to_owned();
        assert!(Setup::new(Slot::Cal, &bad, Layout::default(), "UTC", UnixSecs::new(1)).is_none());
        let setup = make("UTC").unwrap();
        assert_eq!(setup.host.name(), "dav.example.net");
        assert!(Setup::hosts(&settings).unwrap().allows(&setup.host));
    }
}
