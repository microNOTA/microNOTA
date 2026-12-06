// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Percent-coding of hrefs: [`decode`] (bounded, UTF-8, no control character), [`eq_decoded`] (two hrefs are the same
//! resource when their decodings are; no allocation) and [`encode_path`] / [`encode_segment`] (everything but the unreserved characters of RFC 3986, upper-case hex).
//!
//! A `+` is a plus (this is a path, not a form). The decoded href of a link is `K_CONN_LINK_MAX` bounded by the caller's `max`.

use std::fmt;

#[cfg(test)]
mod tests;

/// Why a decoding failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A `%` not followed by two hex digits, or a control character (raw or decoded, `%00` and `%0A` included).
    BadEscape,
    /// The decoded bytes are not UTF-8.
    BadUtf8,
    /// The decoded text is longer than the caller's `max`.
    TooLong,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadEscape => "bad percent escape",
            Self::BadUtf8 => "percent-decoded text is not UTF-8",
            Self::TooLong => "percent-decoded text is too long",
        })
    }
}

impl std::error::Error for Error {}

/// The bytes of `s` with `%XX` decoded, one at a time.
struct Decoded<'a>(&'a [u8]);

impl Iterator for Decoded<'_> {
    type Item = Result<u8, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (&first, rest) = self.0.split_first()?;
        if first != b'%' {
            self.0 = rest;
            return Some(Ok(first));
        }
        let hex = |at: usize| rest.get(at).and_then(|&b| char::from(b).to_digit(16));
        let (Some(high), Some(low)) = (hex(0), hex(1)) else {
            self.0 = &[];
            return Some(Err(Error::BadEscape));
        };
        self.0 = &rest[2..];
        Some(Ok((high * 16 + low) as u8))
    }
}

fn is_control(b: u8) -> bool {
    b < 0x20 || b == 0x7f
}

/// `s` with its escapes decoded, at most `max` bytes.
pub fn decode(s: &str, max: usize) -> Result<String, Error> {
    let mut bytes = Vec::with_capacity(s.len().min(max));
    for b in Decoded(s.as_bytes()) {
        let b = b?;
        if is_control(b) {
            return Err(Error::BadEscape);
        }
        if bytes.len() == max {
            return Err(Error::TooLong);
        }
        bytes.push(b);
    }
    String::from_utf8(bytes).map_err(|_| Error::BadUtf8)
}

/// Whether two hrefs name the same resource: equal after decoding. A bad escape is never equal.
pub fn eq_decoded(a: &str, b: &str) -> bool {
    let mut a = Decoded(a.as_bytes());
    let mut b = Decoded(b.as_bytes());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(Ok(x)), Some(Ok(y))) if x == y => {}
            _ => return false,
        }
    }
}

fn encode(s: &str, keep: impl Fn(u8) -> bool, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in s.as_bytes() {
        if keep(b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
}

fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

/// Appends `s` as a path: `/` stays, every other byte but the unreserved ones is escaped.
pub fn encode_path(s: &str, out: &mut String) {
    encode(s, |b| unreserved(b) || b == b'/', out);
}

/// Appends `s` as one path segment (a file name): `/` is escaped too.
pub fn encode_segment(s: &str, out: &mut String) {
    encode(s, unreserved, out);
}
