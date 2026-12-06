// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The login cookies: `K_AUTH_SESSIONS` random 128-bit
//! values in RAM with their creation time; the oldest goes when a new one needs room; all of them go
//! when web mode ends or on a logout.
//!
//! `Sessions` are 128-bit cookies; no secret reaches a `Debug`.

use std::fmt;

use super::hash::ct_eq;
use super::{hex, unhex};
use crate::params::K_AUTH_SESSIONS;
use crate::time::Millis;

/// Bytes behind a cookie (128 bits).
pub const COOKIE_BYTES: usize = 16;

/// The open sessions, oldest first.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Sessions {
    list: Vec<([u8; COOKIE_BYTES], Millis)>,
}

impl fmt::Debug for Sessions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sessions({} <hidden>)", self.list.len())
    }
}

impl Sessions {
    pub fn new() -> Sessions {
        Sessions::default()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Opens a session from the caller's 128 random bits at `now` and returns the cookie value
    /// (32 lowercase hex digits). With `K_AUTH_SESSIONS` open, the oldest goes. The same bits
    /// again renew the one session instead of making a second.
    pub fn open(&mut self, random: [u8; COOKIE_BYTES], now: Millis) -> String {
        self.list.retain(|(c, _)| !ct_eq(c, &random));
        while self.list.len() >= K_AUTH_SESSIONS {
            self.list.remove(0);
        }
        self.list.push((random, now));
        hex(&random)
    }

    /// Whether `cookie` is an open session; every entry is compared, in constant time.
    pub fn is_open(&self, cookie: &str) -> bool {
        let Some(bytes) = unhex::<COOKIE_BYTES>(cookie) else {
            return false;
        };
        self.list
            .iter()
            .fold(false, |found, (c, _)| ct_eq(c, &bytes) | found)
    }

    /// When the session of `cookie` was opened.
    pub fn opened_at(&self, cookie: &str) -> Option<Millis> {
        let bytes = unhex::<COOKIE_BYTES>(cookie)?;
        self.list
            .iter()
            .find(|(c, _)| ct_eq(c, &bytes))
            .map(|&(_, at)| at)
    }

    /// Ends one session (a logout); `false` when there was none.
    pub fn close(&mut self, cookie: &str) -> bool {
        let Some(bytes) = unhex::<COOKIE_BYTES>(cookie) else {
            return false;
        };
        let before = self.list.len();
        self.list.retain(|(c, _)| !ct_eq(c, &bytes));
        self.list.len() != before
    }

    /// Ends every session (web mode ended, the password changed, removed or reset).
    pub fn clear(&mut self) {
        self.list.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(n: u8) -> [u8; COOKIE_BYTES] {
        [n; COOKIE_BYTES]
    }

    #[test]
    fn an_opened_cookie_is_open_and_others_are_not() {
        let mut s = Sessions::new();
        assert!(s.is_empty());
        let cookie = s.open(bits(1), Millis::new(10));
        assert_eq!(cookie, "01".repeat(16));
        assert!(s.is_open(&cookie));
        assert_eq!(s.opened_at(&cookie), Some(Millis::new(10)));
        assert!(!s.is_open(&"02".repeat(16)));
        assert!(!s.is_open(""));
        assert!(!s.is_open(&"01".repeat(15)));
        assert!(!s.is_open(&"01".repeat(17)));
        assert!(!s.is_open(&"0g".repeat(16)));
        assert!(!s.is_open(&"01".repeat(16).to_uppercase().replace('0', "O")));
        assert_eq!(s.opened_at("zz"), None);
    }

    #[test]
    fn a_cookie_differing_in_one_bit_is_refused() {
        let mut s = Sessions::new();
        let cookie = s.open(bits(0x55), Millis::new(0));
        for i in 0..COOKIE_BYTES {
            for bit in 0..8 {
                let mut other = bits(0x55);
                other[i] ^= 1 << bit;
                assert!(!s.is_open(&hex(&other)), "byte {i} bit {bit}");
            }
        }
        assert!(s.is_open(&cookie));
    }

    #[test]
    fn the_oldest_goes_when_the_table_is_full() {
        let mut s = Sessions::new();
        let cookies: Vec<String> = (0..K_AUTH_SESSIONS as u8)
            .map(|i| s.open(bits(i + 1), Millis::new(u64::from(i))))
            .collect();
        assert_eq!(s.len(), K_AUTH_SESSIONS);
        assert!(cookies.iter().all(|c| s.is_open(c)));
        let newest = s.open(bits(100), Millis::new(99));
        assert_eq!(s.len(), K_AUTH_SESSIONS);
        assert!(!s.is_open(&cookies[0]), "the oldest went");
        assert!(cookies[1..].iter().all(|c| s.is_open(c)));
        assert!(s.is_open(&newest));
        s.open(bits(101), Millis::new(100));
        assert!(!s.is_open(&cookies[1]));
        assert!(s.is_open(&cookies[2]));
    }

    #[test]
    fn the_same_bits_make_one_session() {
        let mut s = Sessions::new();
        s.open(bits(1), Millis::new(1));
        s.open(bits(2), Millis::new(2));
        let cookie = s.open(bits(1), Millis::new(3));
        assert_eq!(s.len(), 2);
        assert_eq!(s.opened_at(&cookie), Some(Millis::new(3)));
    }

    #[test]
    fn a_logout_ends_one_session() {
        let mut s = Sessions::new();
        let a = s.open(bits(1), Millis::new(1));
        let b = s.open(bits(2), Millis::new(2));
        assert!(s.close(&a));
        assert!(!s.is_open(&a));
        assert!(s.is_open(&b));
        assert!(!s.close(&a));
        assert!(!s.close("not a cookie"));
    }

    #[test]
    fn clear_ends_every_session() {
        let mut s = Sessions::new();
        let a = s.open(bits(1), Millis::new(1));
        let b = s.open(bits(2), Millis::new(2));
        s.clear();
        assert!(s.is_empty());
        assert!(!s.is_open(&a) && !s.is_open(&b));
    }

    #[test]
    fn debug_hides_the_cookies() {
        let mut s = Sessions::new();
        let cookie = s.open(bits(0xab), Millis::new(1));
        let text = format!("{s:?}");
        assert_eq!(text, "Sessions(1 <hidden>)");
        assert!(!text.contains(&cookie));
    }
}
