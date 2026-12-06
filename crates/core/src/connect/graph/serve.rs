// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Graph for the `tx` thread's driver: what a row needs to run its conversations ([`Setup`]), the conversations of an order
//! ([`push`], [`read`], [`lists`]) and the shapes the driver reads them through. The firmware's carrier and the sim's
//! `FakeGraph` run exactly this; nothing here sends a byte or holds a token (the access token stays with the carrier,
//! `Auth::Bearer`).
//!
//! * The **Calendar row** pushes events into the calendar the user chose, reads that calendar through its windowed delta and
//!   lists the calendars the user may write to.
//! * The **Tasks row** pushes tasks and lists into the To Do lists the user chose (a task goes to the list its fields and its
//!   link name), reads one list's tasks through its delta (the order names the list) and lists the To Do lists.
//! * Signing in, refreshing and revoking are the token calls' (they carry no conversation of this module).
//!
//! A new row's arm goes in the three functions below (and in the firmware's `Targets` and the sim's `Rows`, which are two
//! copies of the same arms).

use super::calendar::{Calendars, Read, ReadSpec, Write};
use super::todo;
use super::wire::Api;
use crate::connect::conv::{Conversation, Hosts};
use crate::connect::phase::{Puts, ReadAsk};
use crate::connect::run::{Listing, ReadEnd, Reading};
use crate::connect::window::window;
use crate::connect::{ConnSettings, ConnState, Epoch, Kind, ReadCursor, Seen, Slot};
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::tzdb;

/// What a Microsoft row needs besides the order: the device's zone and clock, the epoch of the connection, and from the
/// row's state the calendar chosen and the margin the last read left.
#[derive(Clone)]
pub struct Setup {
    pub slot: Slot,
    pub api: Api,
    pub epoch: Epoch,
    pub zone_name: String,
    pub zone: TzRule,
    pub calendar: Option<String>,
    pub margin: Vec<String>,
    pub now: UnixSecs,
}

impl Setup {
    /// `None` for a row that is not Microsoft's or a zone the table does not know (a device without a zone is not ready).
    pub fn new(
        slot: Slot,
        settings: &ConnSettings,
        state: &ConnState,
        zone_name: &str,
        now: UnixSecs,
    ) -> Option<Setup> {
        if settings.kind != Kind::Microsoft {
            return None;
        }
        Some(Setup {
            slot,
            api: Api::new()?,
            epoch: settings.epoch,
            zone_name: zone_name.to_owned(),
            zone: tzdb::lookup(zone_name)?,
            calendar: state.cal.as_ref().map(|c| c.id.clone()),
            margin: state.margin.clone(),
            now,
        })
    }

    /// The hosts of the row, for the driver's check before every send.
    pub fn hosts(settings: &ConnSettings) -> Option<Hosts> {
        Hosts::of(settings, None).ok()
    }
}

/// The conversation of a push.
pub fn push(setup: &Setup, puts: Puts) -> Option<Box<dyn Conversation>> {
    match setup.slot {
        Slot::Cal => {
            let write = Write::new(
                setup.api.clone(),
                setup.calendar.clone(),
                puts,
                &setup.zone_name,
            )?;
            Some(Box::new(write))
        }
        Slot::Task => {
            let write = todo::Write::new(setup.api.clone(), puts, &setup.zone_name)?;
            Some(Box::new(write))
        }
    }
}

/// The conversation of a read; `None` when the order names nothing to read (no calendar chosen, no list).
pub fn read(setup: &Setup, ask: &ReadAsk) -> Option<Box<dyn Reading>> {
    match setup.slot {
        Slot::Cal => {
            let read = Read::new(ReadSpec {
                api: setup.api.clone(),
                calendar: setup.calendar.clone()?,
                cursor: ask.cursor.clone(),
                epoch: setup.epoch,
                zone: setup.zone,
                window: window(setup.now, &setup.zone_name)?,
                margin: setup.margin.clone(),
            })
            .ok()?;
            Some(Box::new(read))
        }
        Slot::Task => {
            let read = todo::Read::new(todo::ReadSpec {
                api: setup.api.clone(),
                list: ask.list.clone()?,
                cursor: ask.cursor.clone(),
                epoch: setup.epoch,
            })
            .ok()?;
            Some(Box::new(read))
        }
    }
}

/// The calendars (Calendar row) or the To Do lists (Tasks row) the account offers.
pub fn lists(setup: &Setup) -> Option<Box<dyn Listing>> {
    match setup.slot {
        Slot::Cal => Some(Box::new(Calendars::new(setup.api.clone())?)),
        Slot::Task => Some(Box::new(todo::Lists::new(setup.api.clone())?)),
    }
}

impl Reading for Read {
    fn resume(&self) -> Option<ReadCursor> {
        Read::resume(self)
    }

    fn finished(&mut self) -> ReadEnd {
        ReadEnd {
            cursor: self.cursor(),
            full: self.full(),
            margin: Some(self.margin()),
        }
    }

    fn take_listed(&mut self) -> Vec<Seen> {
        Vec::new()
    }
}

impl Reading for todo::Read {
    fn resume(&self) -> Option<ReadCursor> {
        todo::Read::resume(self)
    }

    fn finished(&mut self) -> ReadEnd {
        ReadEnd {
            cursor: self.cursor(),
            full: self.full(),
            margin: None,
        }
    }

    fn take_listed(&mut self) -> Vec<Seen> {
        Vec::new()
    }
}
