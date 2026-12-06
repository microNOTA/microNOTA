// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's CalDAV set-up as a job for a thread of its own:
//! a [`Probe`] runs [`Discovery`] over a carrier with the password the user typed (or, for a connected row
//! that looks again, the row's own), retries a request that may clear by itself up to `P_CONN_TRIES` and answers
//! [`Probed`]: the collections, another host for the user to confirm, or the cause. Nothing is stored here; the credentials
//! are forgotten on the carrier before the answer. `Debug` prints sizes only.

use std::fmt;

use super::{Cause, Discovery, Found, Want};
use crate::connect::conv::{exchange, Class, Conversation, Host, Hosts, Step};
use crate::connect::run::Carrier;
use crate::connect::{ConnSettings, Epoch, Kind, Secret, Slot};
use crate::params::P_CONN_TRIES;
use crate::pause;
use crate::settings::Secret as Typed;

/// One look at a server.
#[derive(Clone, PartialEq, Eq)]
pub struct Probe {
    pub slot: Slot,
    /// `https` address; after a confirmed move the new host's.
    pub address: String,
    pub user: String,
    /// The typed app password; `None` for a connected row (the executor reads the row's own).
    pub password: Option<Typed<String>>,
    /// The other host the user agreed to.
    pub confirmed: Option<Host>,
}

impl fmt::Debug for Probe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Probe({}, {} B, {} B, typed {}, confirmed {})",
            self.slot.number(),
            self.address.len(),
            self.user.len(),
            self.password.is_some(),
            self.confirmed.is_some()
        )
    }
}

/// How a look ended.
#[derive(Clone, PartialEq, Eq)]
pub struct Probed {
    pub slot: Slot,
    pub result: Result<Found, Cause>,
}

impl fmt::Debug for Probed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.result {
            Ok(Found::Collections { list, .. }) => {
                write!(
                    f,
                    "Probed({}, {} collections)",
                    self.slot.number(),
                    list.len()
                )
            }
            Ok(Found::Moved(_)) => write!(f, "Probed({}, moved)", self.slot.number()),
            Err(cause) => write!(f, "Probed({}, {cause:?})", self.slot.number()),
        }
    }
}

impl Probe {
    /// Runs the look; `own` is the connected row's password when none was typed.
    pub fn run(&self, net: &mut dyn Carrier, own: Option<&Secret>) -> Probed {
        Probed {
            slot: self.slot,
            result: self.discover(net, own),
        }
    }

    fn discover(&self, net: &mut dyn Carrier, own: Option<&Secret>) -> Result<Found, Cause> {
        let typed = self
            .password
            .as_ref()
            .and_then(|p| Secret::from_text(p.expose()).ok());
        let secret = typed.as_ref().or(own).ok_or(Cause::Login)?;
        let mut settings = ConnSettings::new(Kind::CalDav, Epoch::drawn(0));
        settings.url.clone_from(&self.address);
        let hosts =
            Hosts::of(&settings, self.confirmed.as_ref()).map_err(|_| Cause::Unreachable)?;
        let mut discovery =
            Discovery::new(&self.address, Want::of(self.slot), self.confirmed.as_ref())
                .map_err(|_| Cause::Unreachable)?;
        net.set_basic(&self.user, secret);
        let result = drive(&mut discovery, &hosts, net);
        net.forget();
        net.close();
        result
    }
}

/// Sends until `Done` or a problem; a request that may clear by itself is asked again, `P_CONN_TRIES` times in all.
fn drive(discovery: &mut Discovery, hosts: &Hosts, net: &mut dyn Carrier) -> Result<Found, Cause> {
    let mut tries = 0;
    loop {
        pause::point();
        match discovery.step() {
            Step::Send(request) => exchange(discovery, hosts, net, &request),
            Step::Failed(Class::TryAgain { .. }) => {
                tries += 1;
                if tries >= P_CONN_TRIES {
                    break;
                }
            }
            Step::Done | Step::Failed(_) => break,
            _ => return Err(Cause::Unreachable),
        }
    }
    discovery.result()
}
