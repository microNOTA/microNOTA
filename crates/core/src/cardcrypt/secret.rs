// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card secret and its two forms: the recovery code a person writes down and the
//! keys the sectors are encrypted with.
//!
//! The code is the 128 secret bits as 26 Crockford base32 symbols (130 bits, the last two zero) and one check symbol, 27 in
//! all, written in groups of 4 with `-`. The check is a CRC-5 (x^5 + x^2 + 1, start value 31) over the 130 bits, so any single
//! mistyped symbol, check symbol included, is refused. Reading accepts lower case, `O` for 0 and `I`/`L` for 1, and skips `-`
//! and white space (Crockford's rules); no error carries the text it refused.

use crate::auth::hash::{ct_eq, hmac_sha256};
use std::fmt;

/// Crockford's alphabet: no I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const SECRET_LEN: usize = 16;
const DATA_SYMBOLS: usize = 26;
/// Symbols of a recovery code, the check symbol included.
pub const RECOVERY_SYMBOLS: usize = DATA_SYMBOLS + 1;
const GROUP: usize = 4;

const KEYS_LABEL: &[u8] = b"nota-card-xts-1";
const CHECK_LABEL: &[u8] = b"nota-card-check";

/// Why a typed recovery code was refused (never carries the text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryError {
    /// Not 27 symbols once separators are skipped.
    Length,
    /// A character outside the alphabet.
    Symbol,
    /// The two spare bits of the 26th symbol are not zero.
    Padding,
    /// The check symbol does not match: a typo.
    Check,
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RecoveryError::Length => "recovery code has the wrong length",
            RecoveryError::Symbol => "recovery code has a character it cannot contain",
            RecoveryError::Padding | RecoveryError::Check => "recovery code does not check",
        })
    }
}

impl std::error::Error for RecoveryError {}

/// The 128-bit secret of one encrypted card; its only home is the encrypted settings.
#[derive(Clone)]
pub struct CardSecret([u8; SECRET_LEN]);

impl CardSecret {
    /// The secret from 16 random bytes the caller drew.
    #[must_use]
    pub fn from_bytes(bytes: [u8; SECRET_LEN]) -> Self {
        CardSecret(bytes)
    }

    /// The raw bytes, for the encrypted settings and nowhere else.
    #[must_use]
    pub fn expose(&self) -> &[u8; SECRET_LEN] {
        &self.0
    }

    /// The recovery code, `XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXX`: shown once on the page, never logged.
    #[must_use]
    pub fn recovery_text(&self) -> String {
        let symbols = self.symbols();
        let mut out = String::with_capacity(RECOVERY_SYMBOLS + RECOVERY_SYMBOLS / GROUP);
        for (i, s) in symbols.iter().enumerate() {
            if i > 0 && i % GROUP == 0 {
                out.push('-');
            }
            out.push(char::from(ALPHABET[usize::from(*s)]));
        }
        out
    }

    /// The secret from a typed code.
    ///
    /// # Errors
    /// `RecoveryError` for a wrong length, a foreign character, nonzero spare bits or a failed check.
    pub fn from_recovery_text(text: &str) -> Result<Self, RecoveryError> {
        let symbols = read_symbols(text)?;
        let (data, check) = symbols.split_at(DATA_SYMBOLS);
        if data[DATA_SYMBOLS - 1] & 0b11 != 0 {
            return Err(RecoveryError::Padding);
        }
        if check_symbol(data) != check[0] {
            return Err(RecoveryError::Check);
        }
        let mut bytes = [0u8; SECRET_LEN];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = (0..8).fold(0u8, |acc, b| (acc << 1) | bit_at(data, i * 8 + b));
        }
        Ok(CardSecret(bytes))
    }

    /// Whether `typed` is the last `n` symbols of the code (the page's "type the last characters back"),
    /// separators and case ignored. `n` is capped at the code's length; a foreign character is a mismatch.
    #[must_use]
    pub fn tail_matches(&self, typed: &str, n: usize) -> bool {
        let Ok(typed) = read_symbol_run(typed) else {
            return false;
        };
        let all = self.symbols();
        let n = n.min(RECOVERY_SYMBOLS);
        n > 0 && ct_eq(&typed, &all[RECOVERY_SYMBOLS - n..])
    }

    /// The 16-byte key check of the header: `HMAC-SHA256(secret, "nota-card-check")[..16]`.
    #[must_use]
    pub fn key_check(&self) -> [u8; 16] {
        let mac = hmac_sha256(&self.0, CHECK_LABEL);
        let mut out = [0u8; 16];
        out.copy_from_slice(&mac[..16]);
        out
    }

    /// The sector keys: `HMAC-SHA256(secret, "nota-card-xts-1")` split into the data key and the tweak key.
    #[must_use]
    pub fn keys(&self) -> CardKeys {
        let mac = hmac_sha256(&self.0, KEYS_LABEL);
        let mut keys = CardKeys {
            data: [0; 16],
            tweak: [0; 16],
        };
        keys.data.copy_from_slice(&mac[..16]);
        keys.tweak.copy_from_slice(&mac[16..]);
        keys
    }

    fn symbols(&self) -> [u8; RECOVERY_SYMBOLS] {
        let mut out = [0u8; RECOVERY_SYMBOLS];
        for (i, s) in out.iter_mut().take(DATA_SYMBOLS).enumerate() {
            *s = (0..5).fold(0u8, |acc, b| {
                let at = i * 5 + b;
                (acc << 1) | if at < 128 { bit_of(&self.0, at) } else { 0 }
            });
        }
        out[DATA_SYMBOLS] = check_symbol(&out[..DATA_SYMBOLS]);
        out
    }
}

impl PartialEq for CardSecret {
    fn eq(&self, other: &Self) -> bool {
        ct_eq(&self.0, &other.0)
    }
}

impl Eq for CardSecret {}

impl fmt::Debug for CardSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CardSecret(..)")
    }
}

impl Drop for CardSecret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// The two AES-128 keys of XTS, derived from a [`CardSecret`].
#[derive(Clone)]
pub struct CardKeys {
    /// Encrypts the sector's data blocks.
    pub(crate) data: [u8; 16],
    /// Encrypts the sector number into the first tweak.
    pub(crate) tweak: [u8; 16],
}

impl CardKeys {
    /// The data key.
    #[must_use]
    pub fn data_key(&self) -> &[u8; 16] {
        &self.data
    }

    /// The tweak key.
    #[must_use]
    pub fn tweak_key(&self) -> &[u8; 16] {
        &self.tweak
    }
}

impl fmt::Debug for CardKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CardKeys(..)")
    }
}

impl Drop for CardKeys {
    fn drop(&mut self) {
        wipe(&mut self.data);
        wipe(&mut self.tweak);
    }
}

fn wipe(bytes: &mut [u8; 16]) {
    *bytes = [0; 16];
    std::hint::black_box(&bytes);
}

fn bit_of(bytes: &[u8], at: usize) -> u8 {
    (bytes[at / 8] >> (7 - at % 8)) & 1
}

/// Bit `at` of a run of 5-bit symbols.
fn bit_at(symbols: &[u8], at: usize) -> u8 {
    (symbols[at / 5] >> (4 - at % 5)) & 1
}

/// CRC-5 (x^5 + x^2 + 1, start 31, no final xor) of the symbols' bits, as one symbol value.
fn check_symbol(symbols: &[u8]) -> u8 {
    let mut crc = 0b11111u8;
    for s in symbols {
        for b in (0..5).rev() {
            let top = ((crc >> 4) & 1) ^ ((s >> b) & 1);
            crc = (crc << 1) & 0b11111;
            if top == 1 {
                crc ^= 0b00101;
            }
        }
    }
    crc
}

fn symbol_value(c: char) -> Option<Option<u8>> {
    let up = c.to_ascii_uppercase();
    let up = match up {
        'O' => '0',
        'I' | 'L' => '1',
        other => other,
    };
    match up {
        '-' => Some(None),
        c if c.is_whitespace() => Some(None),
        _ => {
            let at = ALPHABET.iter().position(|a| char::from(*a) == up)?;
            Some(Some(at as u8))
        }
    }
}

/// The symbol values of `text` (separators skipped), any count.
fn read_symbol_run(text: &str) -> Result<Vec<u8>, RecoveryError> {
    let mut out = Vec::new();
    for c in text.chars() {
        match symbol_value(c) {
            None => return Err(RecoveryError::Symbol),
            Some(None) => {}
            Some(Some(v)) => {
                if out.len() > RECOVERY_SYMBOLS {
                    return Err(RecoveryError::Length);
                }
                out.push(v);
            }
        }
    }
    Ok(out)
}

fn read_symbols(text: &str) -> Result<[u8; RECOVERY_SYMBOLS], RecoveryError> {
    let run = read_symbol_run(text)?;
    run.try_into().map_err(|_| RecoveryError::Length)
}
