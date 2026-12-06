// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One Connect's state in RAM: the state value that goes to the provider, the verifier that does not, and the rules for
//! taking them back (single use, `P_SIGN_WAIT`, the address the browser is sent back to).

use std::fmt;

use super::super::{Kind, Slot};
use super::pkce::Pkce;
use super::url::Scopes;
use crate::auth::hash::ct_eq;
use crate::auth::random_array;
use crate::params::{K_SIGN_STATE, P_SIGN_WAIT};
use crate::text::b64url;
use crate::time::Millis;

/// The longest device name the forwarding page accepts, `.local` included.
const NAME_MAX: usize = 63;
const LOCAL: &str = ".local";

/// What one Connect is for: the row it was started from, the provider, and whether the one sign-in serves both rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connect {
    pub slot: Slot,
    pub kind: Kind,
    pub both: bool,
}

impl Connect {
    /// The permissions this sign-in asks for.
    pub const fn scopes(self) -> Scopes {
        match (self.both, self.slot) {
            (true, _) => Scopes::Both,
            (false, Slot::Cal) => Scopes::Calendar,
            (false, Slot::Task) => Scopes::Tasks,
        }
    }
}

/// What the browser is sent away with: the `state` and the S256 `challenge`. Neither is a secret once it is in the address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub state: String,
    pub challenge: String,
}

/// A Connect the browser came back for: what it was for and its verifier, for the token request.
#[derive(Debug)]
pub struct Accepted {
    pub connect: Connect,
    pub verifier: Pkce,
}

/// Why a Connect could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginError {
    /// The device has no address the forwarding page would send the browser to (not a `.local` name or a private address).
    Address,
}

/// Why a returned state is refused. The page says the sign-in expired or did not come from this device either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    /// No Connect waits, or its state is another: nothing is forgotten (a stray request cannot cancel a sign-in).
    Unknown,
    /// The Connect is older than `P_SIGN_WAIT`; it is forgotten.
    Expired,
}

struct Pending {
    connect: Connect,
    state: String,
    pkce: Pkce,
    made: Millis,
}

/// The Connect that waits for the browser: at most one, in RAM, never stored. A new Connect replaces it.
#[derive(Default)]
pub struct SignState {
    pending: Option<Pending>,
}

impl fmt::Debug for SignState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SignState(waiting: {})", self.pending.is_some())
    }
}

impl SignState {
    pub fn new() -> SignState {
        SignState::default()
    }

    /// Makes a new state (`K_SIGN_STATE` random bytes, `.`, the address the browser is sent back to) and a new verifier, and
    /// keeps them from `now`. The address is the request's `Host` when that is a `nota*.local` name or a private IPv4
    /// literal, else `own` (the device's own name or address, which must pass the same rule less the `nota` prefix).
    /// The old Connect, if any, is forgotten.
    pub fn begin(
        &mut self,
        connect: Connect,
        host: Option<&str>,
        own: &str,
        random: &mut dyn FnMut() -> u64,
        now: Millis,
    ) -> Result<Started, BeginError> {
        let address = back_address(host, own).ok_or(BeginError::Address)?;
        let state = format!(
            "{}.{address}",
            b64url::encode(&random_array::<K_SIGN_STATE>(random))
        );
        let pkce = Pkce::new(random);
        let started = Started {
            state: state.clone(),
            challenge: pkce.challenge(),
        };
        self.pending = Some(Pending {
            connect,
            state,
            pkce,
            made: now,
        });
        Ok(started)
    }

    /// Takes the waiting Connect back for `state` (compared in constant time): once. The Connect is forgotten whatever
    /// comes of it; an unknown state forgets nothing, except a Connect that has expired.
    pub fn take(&mut self, state: &str, now: Millis) -> Result<Accepted, StateError> {
        let matches = self
            .pending
            .as_ref()
            .is_some_and(|p| ct_eq(p.state.as_bytes(), state.as_bytes()));
        let expired = self.expire(now);
        match (matches, expired, self.pending.take_if(|_| matches)) {
            (true, true, _) => Err(StateError::Expired),
            (true, false, Some(pending)) => Ok(Accepted {
                connect: pending.connect,
                verifier: pending.pkce,
            }),
            _ => Err(StateError::Unknown),
        }
    }

    /// Forgets a Connect older than `P_SIGN_WAIT`; `true` when one was.
    pub fn expire(&mut self, now: Millis) -> bool {
        let old = self
            .pending
            .as_ref()
            .is_some_and(|p| now.saturating_since(p.made) > P_SIGN_WAIT);
        if old {
            self.pending = None;
        }
        old
    }

    /// Whether a Connect still waits at `now` (the page shows *waiting for the sign-in*).
    pub fn waiting(&self, now: Millis) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| now.saturating_since(p.made) <= P_SIGN_WAIT)
    }

    /// Forgets everything (web mode ends, Disconnect).
    pub fn forget(&mut self) {
        self.pending = None;
    }
}

/// The address the browser is sent back to: `host` (lower-cased) when it is a `nota*.local` name or a private IPv4 literal
/// without a port, else `own` when that is a `.local` name or a private IPv4 literal; else `None`.
pub fn back_address(host: Option<&str>, own: &str) -> Option<String> {
    let host = host.map(str::to_ascii_lowercase);
    host.filter(|h| local_name(h, true) || private_v4(h))
        .or_else(|| {
            Some(own.to_ascii_lowercase()).filter(|o| local_name(o, false) || private_v4(o))
        })
}

/// `<label>.local` of at most 63 characters in all (so the page accepts it under either reading of its limit), the label of
/// `[a-z0-9-]`, not starting or ending with `-`, and starting with `nota` when `prefixed`.
fn local_name(name: &str, prefixed: bool) -> bool {
    let Some(label) = name.strip_suffix(LOCAL) else {
        return false;
    };
    name.len() <= NAME_MAX
        && !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && (!prefixed || label.starts_with("nota"))
}

/// A dotted-decimal IPv4 literal (four octets without leading zeros) in 10/8, 172.16/12 or 192.168/16.
fn private_v4(text: &str) -> bool {
    let octet = |part: &str| {
        let plain = part.bytes().all(|b| b.is_ascii_digit())
            && (1..=3).contains(&part.len())
            && (part == "0" || !part.starts_with('0'));
        if plain {
            part.parse::<u8>().ok()
        } else {
            None
        }
    };
    let octets: Option<Vec<u8>> = text.split('.').map(octet).collect();
    match octets.as_deref() {
        Some([10, _, _, _] | [192, 168, _, _]) => true,
        Some([172, second, _, _]) => (16..=31).contains(second),
        _ => false,
    }
}
