// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The name on the home network: `nota.local`.
//!
//! [`Mdns`] announces the host name `P_HOSTNAME`, the instance "microNOTA" and an
//! `_http._tcp` service on the web page's port. The component probes the name first; if another
//! device already has it, the component renames its own to `nota-2` by itself, and
//! [`Mdns::settle`] then takes the fallback name (`nota-3f2a`) instead. Dropping
//! the value stops the responder; the caller drops it before it stops the radio.

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use esp_idf_svc::mdns::EspMdns;
use esp_idf_svc::sys::{self, EspError};
use nota_core::params::P_HOSTNAME;
use nota_core::web::fallback_host_name;

/// The instance name that browsers list.
const INSTANCE: &str = "microNOTA";
/// Three probes 250 ms apart, after a random start of up to 250 ms, plus margin.
const PROBE_WAIT: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(50);
/// `MDNS_NAME_BUF_LEN` of the component.
const NAME_BUF: usize = 64;

#[derive(Debug)]
pub enum MdnsError {
    Esp(EspError),
    /// The responder reported a name that is not text.
    Name,
}

impl fmt::Display for MdnsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MdnsError::Esp(e) => write!(f, "mDNS call failed: {e}"),
            MdnsError::Name => f.write_str("mDNS reported an unreadable name"),
        }
    }
}

impl From<EspError> for MdnsError {
    fn from(e: EspError) -> MdnsError {
        MdnsError::Esp(e)
    }
}

pub struct Mdns {
    inner: EspMdns,
    /// The host name last asked for, without `.local`.
    name: String,
    fallback: String,
}

impl Mdns {
    /// Starts announcing `nota.local` for the HTTP service on `port`. The name is probed in the
    /// background: call [`Mdns::settle`] to learn whether it was free. `mac` is the station MAC
    /// (the fallback name's four characters).
    pub fn start(mac: [u8; 6], port: u16) -> Result<Mdns, MdnsError> {
        let mut inner = EspMdns::take()?;
        inner.set_hostname(P_HOSTNAME)?;
        inner.set_instance_name(INSTANCE)?;
        inner.add_service(None, "_http", "_tcp", port, &[])?;
        Ok(Mdns {
            inner,
            name: P_HOSTNAME.to_string(),
            fallback: fallback_host_name(mac),
        })
    }

    /// The host name in use, without `.local`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Waits until the name has been probed (at most about 3 s). `Some(name)` when `nota` was
    /// taken by another device and the fallback name is in use now (report it as
    /// `NetEvent::MdnsName`), `None` when `nota.local` is ours.
    pub fn settle(&mut self) -> Result<Option<String>, MdnsError> {
        if self.wait_for_rename()?.is_none() {
            return Ok(None);
        }
        self.inner.set_hostname(&self.fallback)?;
        self.name = self.fallback.clone();
        // A fallback that is taken as well is renamed by the component once more: report that.
        if let Some(renamed) = self.wait_for_rename()? {
            self.name = renamed;
        }
        Ok(Some(self.name.clone()))
    }

    /// The component's own name once it differs from the one asked for, or `None` when the probe
    /// time passed without a change.
    fn wait_for_rename(&self) -> Result<Option<String>, MdnsError> {
        let end = Instant::now() + PROBE_WAIT;
        loop {
            let current = hostname()?;
            if current != self.name {
                return Ok(Some(current));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            thread::sleep(POLL);
        }
    }
}

fn hostname() -> Result<String, MdnsError> {
    let mut buf = [0u8; NAME_BUF];
    // SAFETY: `buf` holds `MDNS_NAME_BUF_LEN` bytes, the most the call writes (with the final
    // NUL); the call only reads the responder's state.
    sys::esp!(unsafe { sys::mdns_hostname_get(buf.as_mut_ptr().cast()) })?;
    let text = buf.split(|&c| c == 0).next().unwrap_or_default();
    String::from_utf8(text.to_vec()).map_err(|_| MdnsError::Name)
}
