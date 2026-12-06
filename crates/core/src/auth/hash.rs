// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The three primitives of the password and the tokens, as thin
//! wrappers over RustCrypto's `sha2`, `hmac` and `pbkdf2`.
//! The same pure-Rust code runs on the host and the board.
//!
//! `sha256`, `hmac_sha256`, `pbkdf2_sha256` and `ct_eq` over `sha2`, `hmac` and `pbkdf2`.

use hmac::digest::common::KeySizeUser;
use hmac::digest::{FixedOutput, InvalidLength, Key, Output, OutputSizeUser, Update};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::pause;

/// Length of a SHA-256 digest, of an HMAC-SHA-256 tag and of a derived password hash.
pub const DIGEST_LEN: usize = 32;

/// SHA-256 of `data` (FIPS 180-4). A token is stored as this hash.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; DIGEST_LEN] {
    Sha256::digest(data).into()
}

/// HMAC-SHA-256 (RFC 2104, RFC 4231) of `data` under `key`; any key length is valid.
#[must_use]
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; DIGEST_LEN] {
    let mut mac = hmac_new(key);
    Mac::update(&mut mac, data);
    mac.finalize().into_bytes().into()
}

#[allow(clippy::expect_used)]
fn hmac_new(key: &[u8]) -> Hmac<Sha256> {
    // HMAC hashes or pads a key of any length, so this cannot fail (the crate's own PBKDF2 relies on it too).
    Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length")
}

/// PBKDF2-HMAC-SHA-256 (RFC 8018, RFC 7914 §11) of `password` with `salt` and `iter` iterations,
/// one 32-byte block. `iter` 0 is computed as 1. Every iteration passes
/// [`pause::point`], so a pass of seconds on the board lets the idle task run (the firmware's
/// check of the device lock runs here on a worker).
#[must_use]
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iter: u32) -> [u8; DIGEST_LEN] {
    // Hmac::new_from_slice takes a key of any length, so the Err cannot happen; zeros would only be wrong, never a panic.
    pbkdf2::pbkdf2_array::<Yielding, DIGEST_LEN>(password, salt, iter.max(1))
        .unwrap_or([0; DIGEST_LEN])
}

/// HMAC-SHA-256 whose every finished tag is a [`pause::point`]: the PRF `pbkdf2` loops over.
#[derive(Clone)]
struct Yielding(Hmac<Sha256>);

impl KeySizeUser for Yielding {
    type KeySize = <Hmac<Sha256> as KeySizeUser>::KeySize;
}

impl KeyInit for Yielding {
    fn new(key: &Key<Self>) -> Self {
        Yielding(Hmac::<Sha256>::new(key))
    }

    fn new_from_slice(key: &[u8]) -> Result<Self, InvalidLength> {
        Hmac::<Sha256>::new_from_slice(key).map(Yielding)
    }
}

impl Update for Yielding {
    fn update(&mut self, data: &[u8]) {
        Update::update(&mut self.0, data);
    }
}

impl OutputSizeUser for Yielding {
    type OutputSize = <Hmac<Sha256> as OutputSizeUser>::OutputSize;
}

impl FixedOutput for Yielding {
    fn finalize_into(self, out: &mut Output<Self>) {
        pause::point();
        FixedOutput::finalize_into(self.0, out);
    }
}

/// Equality of two secrets without an early exit on the first differing byte. The
/// lengths are not secret: slices of different length are unequal at once.
#[must_use]
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_of_the_fips_180_4_examples() {
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        let million_a = vec![b'a'; 1_000_000];
        assert_eq!(
            hex(&sha256(&million_a)),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn hmac_sha256_of_rfc_4231_cases_1_to_4() {
        // Case 1
        assert_eq!(
            hex(&hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // Case 2
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Case 3
        assert_eq!(
            hex(&hmac_sha256(&[0xaa; 20], &[0xdd; 50])),
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe"
        );
        // Case 4
        let key: Vec<u8> = (1..=25).collect();
        assert_eq!(
            hex(&hmac_sha256(&key, &[0xcd; 50])),
            "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b"
        );
    }

    #[test]
    fn hmac_sha256_takes_a_key_longer_than_a_block() {
        // RFC 4231 case 6: a 131-byte key
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn pbkdf2_sha256_of_rfc_7914_section_11() {
        // dkLen 64 in the RFC; the first block is the first 32 bytes.
        assert_eq!(
            hex(&pbkdf2_sha256(b"passwd", b"salt", 1)),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"
        );
        assert_eq!(
            hex(&pbkdf2_sha256(b"Password", b"NaCl", 80_000)),
            "4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56"
        );
    }

    #[test]
    fn pbkdf2_sha256_of_the_k_auth_iter_vector() {
        // Computed by Python: hashlib.pbkdf2_hmac('sha256', b'password', b'salt', 10000)
        assert_eq!(
            hex(&pbkdf2_sha256(b"password", b"salt", 10_000)),
            "5ec02b91a4b59c6f59dd5fbe4ca649ece4fa8568cdb8ba36cf41426e8805522b"
        );
    }

    #[test]
    fn pbkdf2_sha256_zero_iterations_is_one() {
        assert_eq!(
            pbkdf2_sha256(b"password", b"salt", 0),
            pbkdf2_sha256(b"password", b"salt", 1)
        );
    }

    #[test]
    fn ct_eq_compares_every_byte_and_the_length() {
        assert!(ct_eq(b"", b""));
        assert!(ct_eq(&[7u8; 32], &[7u8; 32]));
        let mut other = [7u8; 32];
        for i in 0..32 {
            other[i] ^= 1;
            assert!(!ct_eq(&[7u8; 32], &other), "byte {i}");
            other[i] ^= 1;
        }
        assert!(!ct_eq(&[7u8; 32], &[7u8; 31]));
        assert!(!ct_eq(b"", b"\0"));
    }
}
