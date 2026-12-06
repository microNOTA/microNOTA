// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The password, the API tokens and the web session's gate, pure (time and randomness
//! passed in). `hash` holds the hashing; the rules on top of it are `password`
//! (`PasswordHash`), `token` (`make_token`, `Tokens`), `lockout`
//! (`Lockout`) and `session` (`Sessions`); `stored` (the
//! rules of the `pwh` and `apitok` keys) and `state` (`Auth`, the RAM copy; `random_array`, the one
//! way random bytes are drawn). Nothing here prints a secret
//! : the `Debug` of every type that holds one says `<hidden>` or counts.

pub mod hash;
pub mod lockout;
pub mod password;
pub mod session;
pub mod state;
pub mod stored;
pub mod token;

pub use lockout::{Locked, Lockout};
pub use password::{check_password, check_rule, PasswordError, PasswordHash};
pub use session::{Sessions, COOKIE_BYTES};
pub use state::{random_array, Auth, AuthError};
pub use token::{is_token, make_token, token_hash, ApiToken, Scope, TokenError, Tokens};

/// Lowercase hex of `bytes` (a login cookie).
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    out
}

/// The bytes of a lowercase hex string of exactly `N * 2` digits; anything else is `None`.
pub(crate) fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != N * 2 {
        return None;
    }
    let nibble = |d: u8| match d {
        b'0'..=b'9' => Some(d - b'0'),
        b'a'..=b'f' => Some(d - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; N];
    for (byte, pair) in out.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_refuses_the_rest() {
        let bytes = [0x00, 0x0f, 0xa5, 0xff];
        let text = hex(&bytes);
        assert_eq!(text, "000fa5ff");
        assert_eq!(unhex::<4>(&text), Some(bytes));
        assert_eq!(unhex::<4>("000FA5FF"), None, "uppercase is not ours");
        assert_eq!(unhex::<4>("000fa5f"), None);
        assert_eq!(unhex::<4>("000fa5ff0"), None);
        assert_eq!(unhex::<4>("000fa5fg"), None);
    }
}
