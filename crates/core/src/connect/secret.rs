// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A connection secret that cannot be printed or serialized: the CalDAV app password, a
//! refresh token, the client secret.
//!
//! [`Secret`] has no `Debug`, `Display` or `Serialize`, so a type that holds one cannot derive them either: the
//! compiler is the guard (doc tests below). Its bytes are zeroed when it is dropped, as far as safe code can.

use crate::params::K_CONN_SECRET_MAX;
use crate::settings::{Secret as Wrapped, Wipe};

/// Why a text is not a secret. Never carries the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretError {
    Empty,
    /// Longer than `K_CONN_SECRET_MAX`.
    TooLong,
    /// A control character, which a header or a line could not carry.
    Control,
}

/// A secret text of 1 to `K_CONN_SECRET_MAX` bytes without control characters. Reached only through
/// [`Secret::expose`]; copies made through `expose` and `clone` are the holder's to drop soon.
///
/// It prints nothing and serializes nothing:
///
/// ```compile_fail,E0277
/// fn needs_debug<T: std::fmt::Debug>(_: &T) {}
/// let secret = nota_core::connect::Secret::from_text("hunter2").unwrap();
/// needs_debug(&secret);
/// ```
///
/// ```compile_fail,E0277
/// fn needs_display<T: std::fmt::Display>(_: &T) {}
/// let secret = nota_core::connect::Secret::from_text("hunter2").unwrap();
/// needs_display(&secret);
/// ```
///
/// ```compile_fail,E0277
/// fn needs_serialize<T: serde::Serialize>(_: &T) {}
/// let secret = nota_core::connect::Secret::from_text("hunter2").unwrap();
/// needs_serialize(&secret);
/// ```
///
/// The helpers themselves accept an ordinary type (so the failures above are the secret's):
///
/// ```
/// fn needs_all<T: std::fmt::Debug + std::fmt::Display + serde::Serialize>(_: &T) {}
/// needs_all(&"text");
/// ```
#[derive(Clone)]
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn from_text(text: &str) -> Result<Secret, SecretError> {
        Secret::check(text.as_bytes())?;
        Ok(Secret(text.as_bytes().to_vec()))
    }

    /// From stored bytes (the NVS blob); a refused vector is wiped before it is dropped. Not UTF-8 is `Control`.
    pub fn from_vec(mut bytes: Vec<u8>) -> Result<Secret, SecretError> {
        match Secret::check(&bytes) {
            Ok(()) => Ok(Secret(bytes)),
            Err(e) => {
                bytes.wipe();
                Err(e)
            }
        }
    }

    fn check(bytes: &[u8]) -> Result<(), SecretError> {
        if bytes.is_empty() {
            return Err(SecretError::Empty);
        }
        if bytes.len() > K_CONN_SECRET_MAX {
            return Err(SecretError::TooLong);
        }
        match std::str::from_utf8(bytes) {
            Ok(text) if !text.chars().any(char::is_control) => Ok(()),
            _ => Err(SecretError::Control),
        }
    }

    /// The text, for the request that needs it and nowhere else.
    pub fn expose(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `Basic ` and the standard base64 of `user:password` (RFC 7617), made in one exactly sized buffer that is zeroed when it
/// drops; the joined `user:password` is zeroed before this returns. Nothing grows, so no copy of the password is left behind.
pub fn basic_authorization(user: &str, password: &Secret) -> Wrapped<String> {
    let mut plain = Vec::with_capacity(user.len() + 1 + password.len());
    plain.extend_from_slice(user.as_bytes());
    plain.push(b':');
    plain.extend_from_slice(password.expose().as_bytes());
    let mut value = String::with_capacity(6 + plain.len().div_ceil(3) * 4);
    value.push_str("Basic ");
    for group in plain.chunks(3) {
        let word = group
            .iter()
            .enumerate()
            .fold(0u32, |word, (i, b)| word | u32::from(*b) << (16 - 8 * i));
        for i in 0..=group.len() {
            value.push(char::from(BASE64[(word >> (18 - 6 * i) & 63) as usize]));
        }
        for _ in group.len()..3 {
            value.push('=');
        }
    }
    plain.wipe();
    Wrapped::new(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basic(user: &str, password: &str) -> String {
        let secret = Secret::from_text(password).unwrap();
        basic_authorization(user, &secret).expose().clone()
    }

    #[test]
    fn basic_is_the_rfc_7617_example() {
        assert_eq!(
            basic("Aladdin", "open sesame"),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
    }

    #[test]
    fn basic_pads_each_remainder() {
        // "a:b" is 3 bytes, "ab:c" 4, "abc:d" 5
        assert_eq!(basic("a", "b"), "Basic YTpi");
        assert_eq!(basic("ab", "c"), "Basic YWI6Yw==");
        assert_eq!(basic("abc", "d"), "Basic YWJjOmQ=");
    }

    #[test]
    fn basic_carries_non_ascii_and_fills_its_buffer_exactly() {
        let value = basic_authorization("zoë", &Secret::from_text("pässword").unwrap());
        let text = value.expose();
        assert_eq!(text.len(), text.capacity());
        assert_eq!(text, "Basic em/Dqzpww6Rzc3dvcmQ=");
    }
}
