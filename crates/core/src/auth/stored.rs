// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two secret NVS keys of the page password and the API tokens (`pwh`, `apitok`):
//! what the settings storage reads and writes, pure so the
//! host tests cover the rules of an absent or damaged key. Both keys are read into a zeroed buffer
//! that the adapter wipes, like `txkey`; nothing here prints a byte.
//!
//! `password_read` (a damaged `pwh` is `Damaged`), `tokens_from`, `tokens_blob`, `pwh_len_ok` and
//! `apitok_len_ok` are the rules of the secret keys `pwh` and `apitok`.

use super::password::{PasswordHash, PWH_LEN};
#[cfg(test)]
use super::token::Scope;
use super::token::{Tokens, APITOK_MAX_LEN};

/// Whether a stored `pwh` of `len` bytes can be a password hash; another length is damage and is
/// not even read.
pub const fn pwh_len_ok(len: usize) -> bool {
    len == PWH_LEN
}

/// Whether a stored `apitok` of `len` bytes can be the tokens (a read buffer of this size always fits).
pub const fn apitok_len_ok(len: usize) -> bool {
    len <= APITOK_MAX_LEN
}

/// A `pwh` that is there but cannot be a password hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// The password from the bytes of `pwh`: an absent key is no password. A key that is there and
/// cannot be decoded is **not** "no password": the page would be open to everyone on the network
/// for a password that was set, so the caller fails closed.
pub fn password_read(stored: Option<&[u8]>) -> Result<Option<PasswordHash>, Damaged> {
    match stored {
        None => Ok(None),
        Some(bytes) => PasswordHash::decode(bytes).map(Some).ok_or(Damaged),
    }
}

/// The tokens from the bytes of `apitok`: an absent or damaged key is no tokens (every request
/// with a bearer token is refused until the user makes one again).
pub fn tokens_from(stored: Option<&[u8]>) -> Tokens {
    stored.and_then(Tokens::decode).unwrap_or_default()
}

/// The bytes to store for `tokens`; an empty set stores nothing (the key is removed).
pub fn tokens_blob(tokens: &Tokens) -> Option<Vec<u8>> {
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::hash::sha256;

    fn hash() -> PasswordHash {
        PasswordHash::new("correct horse", [3; 16], 2).unwrap()
    }

    fn tokens() -> Tokens {
        let mut tokens = Tokens::new();
        tokens.add("laptop", sha256(b"a"), 100).unwrap();
        tokens.add("phone", sha256(b"b"), 200).unwrap();
        tokens
    }

    #[test]
    fn an_absent_pwh_is_no_password_and_a_damaged_one_is_not() {
        assert_eq!(password_read(None), Ok(None));
        let bytes = hash().encode();
        assert_eq!(password_read(Some(&bytes)), Ok(Some(hash())));
        assert_eq!(password_read(Some(&bytes[..PWH_LEN - 1])), Err(Damaged));
        let mut long = bytes.to_vec();
        long.push(0);
        assert_eq!(password_read(Some(&long)), Err(Damaged));
        assert_eq!(password_read(Some(&[])), Err(Damaged));
        let mut other_version = bytes;
        other_version[0] ^= 1;
        assert_eq!(password_read(Some(&other_version)), Err(Damaged));
    }

    #[test]
    fn the_length_gate_matches_what_decode_accepts() {
        assert!(pwh_len_ok(PWH_LEN));
        assert!(!pwh_len_ok(PWH_LEN - 1));
        assert!(!pwh_len_ok(PWH_LEN + 1));
        assert!(apitok_len_ok(APITOK_MAX_LEN));
        assert!(!apitok_len_ok(APITOK_MAX_LEN + 1));
        assert_eq!(tokens().encode().len(), 2 + 2 * 65);
        assert!(apitok_len_ok(tokens().encode().len()));
    }

    #[test]
    fn tokens_round_trip_and_an_empty_set_stores_nothing() {
        let blob = tokens_blob(&tokens()).expect("two tokens are stored");
        assert_eq!(tokens_from(Some(&blob)), tokens());
        assert_eq!(tokens_blob(&Tokens::new()), None);
        assert!(tokens_from(None).is_empty());
    }

    #[test]
    fn a_damaged_apitok_is_no_tokens() {
        let mut blob = tokens_blob(&tokens()).unwrap();
        blob.pop();
        assert!(tokens_from(Some(&blob)).is_empty());
        let mut counted_wrong = tokens_blob(&tokens()).unwrap();
        counted_wrong[1] = 3;
        assert!(tokens_from(Some(&counted_wrong)).is_empty());
    }

    #[test]
    fn the_largest_set_fits_the_gate() {
        let mut full = Tokens::new();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            let scope = if i == 0 { Scope::Write } else { Scope::Read };
            full.add_scoped(name, sha256(&[i as u8]), 1, scope).unwrap();
        }
        let blob = tokens_blob(&full).unwrap();
        assert_eq!(blob.len(), APITOK_MAX_LEN);
        assert!(apitok_len_ok(blob.len()));
        assert_eq!(tokens_from(Some(&blob)), full);
    }
}
