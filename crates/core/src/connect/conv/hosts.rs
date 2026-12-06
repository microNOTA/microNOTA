// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hosts a connection may talk to: the provider's sign-in and API hosts, or the user's
//! CalDAV server and the one discovery host the user confirmed. A request to any other host is refused before it is sent.

use super::super::{endpoints, ConnSettings, Kind};
use super::request::{Host, Request};

/// The request was meant for a host the connection does not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostRefused;

/// Why a connection has no host to talk to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostsError {
    /// A CalDAV row whose address is not an `https` address with a host name.
    Address,
}

/// The hosts of one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosts {
    allowed: Vec<Host>,
}

impl Hosts {
    /// The provider's hosts for Microsoft and Google; for CalDAV the host and port of the row's address, and the host the
    /// user confirmed after discovery (`K_CONN_REDIRECTS`) if there is one.
    pub fn of(settings: &ConnSettings, confirmed: Option<&Host>) -> Result<Hosts, HostsError> {
        match Hosts::provider(settings.kind) {
            Some(hosts) => Ok(hosts),
            None => {
                let own = Host::of_url(&settings.url).ok_or(HostsError::Address)?;
                Ok(Hosts {
                    allowed: std::iter::once(own).chain(confirmed.cloned()).collect(),
                })
            }
        }
    }

    /// The hosts of a sign-in provider, for the requests made before a row exists (the code redeemed); `None` for CalDAV.
    /// Microsoft: sign-in and refresh, then Graph (events, To Do). Google: token, refresh and revoke, then Calendar and Tasks.
    pub fn provider(kind: Kind) -> Option<Hosts> {
        let allowed = match kind {
            Kind::Microsoft => [endpoints::microsoft_login(), endpoints::microsoft_graph()]
                .into_iter()
                .flatten()
                .collect(),
            Kind::Google => endpoints::google_hosts(),
            Kind::CalDav => return None,
        };
        Some(Hosts { allowed })
    }

    pub fn allows(&self, host: &Host) -> bool {
        self.allowed.contains(host)
    }

    /// The check that comes before every send.
    pub fn check(&self, request: &Request) -> Result<(), HostRefused> {
        if self.allows(&request.host) {
            Ok(())
        } else {
            Err(HostRefused)
        }
    }
}
