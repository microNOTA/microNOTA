// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page password (the `pwh` key): the
//! length rule, the salted PBKDF2 hash, its stored bytes and the constant-time check.
//!
//! `PasswordHash` is the 53-byte `pwh`; `check_rule` and `check_password`.

use std::fmt;

use super::hash::{ct_eq, pbkdf2_sha256, DIGEST_LEN};
use crate::params::{K_AUTH_SALT, P_AUTH_MIN};

/// The stored layout's version byte; a blob with another one is not read (the user sets a new password).
pub const PWH_VERSION: u8 = 1;

/// Length of the stored blob: `v` (1) + `iter` (4, little endian) + salt (16) + hash (32). The fields add up to 53 bytes;
/// the key's capacity may stay larger.
pub const PWH_LEN: usize = 1 + 4 + K_AUTH_SALT + DIGEST_LEN;

/// Why a password is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordError {
    /// Fewer than `P_AUTH_MIN` characters.
    TooShort,
}

/// The `P_AUTH_MIN` rule: at least that many characters (not bytes). Nothing else is required.
pub fn check_rule(password: &str) -> Result<(), PasswordError> {
    if password.chars().count() < P_AUTH_MIN {
        return Err(PasswordError::TooShort);
    }
    Ok(())
}

/// A salted PBKDF2-HMAC-SHA-256 hash of the page password. `iter` is stored with it, so a later
/// change of `K_AUTH_ITER` keeps old hashes readable.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHash {
    v: u8,
    iter: u32,
    salt: [u8; K_AUTH_SALT],
    hash: [u8; DIGEST_LEN],
}

impl PasswordHash {
    /// Hashes `password` with the caller's random `salt` and `iter` rounds (`iter` 0 is made 1, as
    /// the hash does); a password under the rule is refused.
    pub fn new(
        password: &str,
        salt: [u8; K_AUTH_SALT],
        iter: u32,
    ) -> Result<PasswordHash, PasswordError> {
        check_rule(password)?;
        let iter = iter.max(1);
        Ok(PasswordHash {
            v: PWH_VERSION,
            iter,
            salt,
            hash: pbkdf2_sha256(password.as_bytes(), &salt, iter),
        })
    }

    /// The iteration count the hash was made with.
    pub fn iter(&self) -> u32 {
        self.iter
    }

    /// The stored bytes: `{v, iter u32 le, salt 16, hash 32}`.
    pub fn encode(&self) -> [u8; PWH_LEN] {
        let mut out = [0u8; PWH_LEN];
        out[0] = self.v;
        out[1..5].copy_from_slice(&self.iter.to_le_bytes());
        out[5..5 + K_AUTH_SALT].copy_from_slice(&self.salt);
        out[5 + K_AUTH_SALT..].copy_from_slice(&self.hash);
        out
    }

    /// Reads the stored bytes; a wrong length, another version or zero rounds is `None` (absent
    /// key and damaged key both mean "no password" to the caller, who must tell them apart).
    pub fn decode(bytes: &[u8]) -> Option<PasswordHash> {
        if bytes.len() != PWH_LEN || bytes[0] != PWH_VERSION {
            return None;
        }
        let iter = u32::from_le_bytes(bytes[1..5].try_into().ok()?);
        if iter == 0 {
            return None;
        }
        Some(PasswordHash {
            v: bytes[0],
            iter,
            salt: bytes[5..5 + K_AUTH_SALT].try_into().ok()?,
            hash: bytes[5 + K_AUTH_SALT..].try_into().ok()?,
        })
    }
}

impl fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasswordHash(<hidden>)")
    }
}

/// Whether `password` is the one `stored` was made from, compared in constant time. The length
/// rule is not applied: an older, shorter password still logs in.
pub fn check_password(stored: &PasswordHash, password: &str) -> bool {
    let derived = pbkdf2_sha256(password.as_bytes(), &stored.salt, stored.iter);
    ct_eq(&derived, &stored.hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: [u8; K_AUTH_SALT] = [7; K_AUTH_SALT];

    fn make(password: &str) -> PasswordHash {
        PasswordHash::new(password, SALT, 3).unwrap()
    }

    #[test]
    fn the_rule_counts_characters_at_its_edge() {
        assert_eq!(check_rule("1234567"), Err(PasswordError::TooShort));
        assert_eq!(check_rule(""), Err(PasswordError::TooShort));
        assert_eq!(check_rule("12345678"), Ok(()));
        // eight characters, sixteen bytes
        assert_eq!(check_rule("äöüßäöüß"), Ok(()));
        // seven characters, fourteen bytes
        assert_eq!(check_rule("äöüßäöü"), Err(PasswordError::TooShort));
        assert_eq!(check_rule("        "), Ok(()), "only the length is judged");
    }

    #[test]
    fn a_short_password_is_not_hashed() {
        assert_eq!(
            PasswordHash::new("short", SALT, 3).unwrap_err(),
            PasswordError::TooShort
        );
    }

    #[test]
    fn the_right_password_passes_and_every_other_fails() {
        let stored = make("correct horse");
        assert!(check_password(&stored, "correct horse"));
        assert!(!check_password(&stored, "correct horsf"));
        assert!(!check_password(&stored, "correct hors"));
        assert!(!check_password(&stored, "correct horse "));
        assert!(!check_password(&stored, "Correct horse"));
        assert!(!check_password(&stored, ""));
    }

    #[test]
    fn the_hash_is_pbkdf2_of_the_password_with_the_salt_and_rounds() {
        let stored = make("correct horse");
        let bytes = stored.encode();
        assert_eq!(
            &bytes[5 + K_AUTH_SALT..],
            &pbkdf2_sha256(b"correct horse", &SALT, 3)[..]
        );
        assert_ne!(
            &bytes[5 + K_AUTH_SALT..],
            &pbkdf2_sha256(b"correct horse", &SALT, 4)[..]
        );
        let other_salt = PasswordHash::new("correct horse", [8; K_AUTH_SALT], 3).unwrap();
        assert_ne!(stored.encode(), other_salt.encode());
    }

    #[test]
    fn zero_rounds_are_one() {
        let stored = PasswordHash::new("correct horse", SALT, 0).unwrap();
        assert_eq!(stored.iter(), 1);
        assert!(check_password(&stored, "correct horse"));
    }

    #[test]
    fn the_stored_bytes_round_trip() {
        let stored = make("correct horse");
        let bytes = stored.encode();
        assert_eq!(bytes.len(), PWH_LEN);
        assert_eq!(PWH_LEN, 53);
        assert_eq!(bytes[0], PWH_VERSION);
        assert_eq!(&bytes[1..5], &3u32.to_le_bytes());
        assert_eq!(&bytes[5..21], &SALT);
        let back = PasswordHash::decode(&bytes).unwrap();
        assert_eq!(back, stored);
        assert!(check_password(&back, "correct horse"));
        assert!(!check_password(&back, "correct horsf"));
    }

    #[test]
    fn damaged_bytes_are_not_read() {
        let bytes = make("correct horse").encode();
        assert!(PasswordHash::decode(&[]).is_none());
        assert!(PasswordHash::decode(&bytes[..PWH_LEN - 1]).is_none());
        let mut long = bytes.to_vec();
        long.push(0);
        assert!(PasswordHash::decode(&long).is_none());
        let mut other_version = bytes;
        other_version[0] = PWH_VERSION + 1;
        assert!(PasswordHash::decode(&other_version).is_none());
        let mut no_rounds = bytes;
        no_rounds[1..5].copy_from_slice(&0u32.to_le_bytes());
        assert!(PasswordHash::decode(&no_rounds).is_none());
    }

    #[test]
    fn a_hash_with_other_rounds_stays_readable() {
        let old = PasswordHash::new("correct horse", SALT, 17).unwrap();
        let back = PasswordHash::decode(&old.encode()).unwrap();
        assert_eq!(back.iter(), 17);
        assert!(check_password(&back, "correct horse"));
    }

    #[test]
    fn debug_hides_everything() {
        let text = format!("{:?}", make("correct horse"));
        assert_eq!(text, "PasswordHash(<hidden>)");
    }
}
