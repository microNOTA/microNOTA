// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the encrypted card's rules: the recovery code, the keys, the header and its classes, XTS against
//! IEEE 1619 and OpenSSL vectors, the secrecy of every type, never a panic on outside bytes, and the small encrypted image the
//! recovery tool's tests read (`image`).

use super::{Aes128Port, CardSecret};
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};

mod adopt;
mod bulk;
mod header;
mod image;
mod layout;
mod prop;
mod recovery;
mod secrecy;
mod setting;
mod turn;
mod unreadable;
mod xts;

/// The port over RustCrypto's software AES: the host's only AES, a dev-dependency.
pub(super) struct SoftAes(aes::Aes128);

impl Aes128Port for SoftAes {
    fn new(key: &[u8; 16]) -> Self {
        SoftAes(aes::Aes128::new(key.into()))
    }

    fn encrypt_block(&self, block: &mut [u8; 16]) {
        self.0.encrypt_block(block.into());
    }

    fn decrypt_block(&self, block: &mut [u8; 16]) {
        self.0.decrypt_block(block.into());
    }
}

/// A secret for the tests: bytes `0, 1, … 15`, whose code is `000G-40R4-0M30-E209-185G-R38E-1W0`.
pub(super) fn test_secret() -> CardSecret {
    CardSecret::from_bytes(std::array::from_fn(|i| i as u8))
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap_or(0))
        .collect()
}
