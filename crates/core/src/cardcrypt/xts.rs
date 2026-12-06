// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! AES-128-XTS per sector (IEEE 1619-2007) over the [`Aes128Port`] trait: the
//! device gives it the chip's AES, the host tests RustCrypto's `aes`. A unit is a whole number of 16-byte blocks
//! (the card's sectors are 512 bytes), so ciphertext stealing is not implemented. The tweak is the sector's number counted
//! from the first encrypted sector ([`super::Header::volume_sector`]), as a little-endian 128-bit value.

use super::{CardKeys, SECTOR_SIZE};

const BLOCK: usize = 16;

/// One AES-128 key schedule: the whole of what XTS needs from a cipher.
pub trait Aes128Port {
    /// The cipher for `key`.
    fn new(key: &[u8; 16]) -> Self;
    /// Encrypts one block in place.
    fn encrypt_block(&self, block: &mut [u8; 16]);
    /// Decrypts one block in place.
    fn decrypt_block(&self, block: &mut [u8; 16]);
}

/// A unit of the wrong size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XtsError {
    /// Not a nonzero multiple of 16 bytes (`encrypt_sector`) or of 512 (`encrypt_run`).
    Length,
}

/// The sector cipher of one card.
pub struct Xts<C: Aes128Port> {
    data: C,
    tweak: C,
}

impl<C: Aes128Port> Xts<C> {
    /// The cipher for a card's keys.
    #[must_use]
    pub fn new(keys: &CardKeys) -> Self {
        Xts {
            data: C::new(keys.data_key()),
            tweak: C::new(keys.tweak_key()),
        }
    }

    /// Encrypts one unit in place; `number` is the tweak.
    ///
    /// # Errors
    /// [`XtsError::Length`] unless the length is a nonzero multiple of 16.
    pub fn encrypt_sector(&self, number: u64, unit: &mut [u8]) -> Result<(), XtsError> {
        self.apply(number, unit, true)
    }

    /// Decrypts one unit in place; `number` is the tweak.
    ///
    /// # Errors
    /// [`XtsError::Length`] unless the length is a nonzero multiple of 16.
    pub fn decrypt_sector(&self, number: u64, unit: &mut [u8]) -> Result<(), XtsError> {
        self.apply(number, unit, false)
    }

    /// Encrypts consecutive sectors starting at number `first`.
    ///
    /// # Errors
    /// [`XtsError::Length`] unless the length is a nonzero multiple of 512.
    pub fn encrypt_run(&self, first: u64, data: &mut [u8]) -> Result<(), XtsError> {
        self.run(first, data, true)
    }

    /// Decrypts consecutive sectors starting at number `first`.
    ///
    /// # Errors
    /// [`XtsError::Length`] unless the length is a nonzero multiple of 512.
    pub fn decrypt_run(&self, first: u64, data: &mut [u8]) -> Result<(), XtsError> {
        self.run(first, data, false)
    }

    fn run(&self, first: u64, data: &mut [u8], encrypt: bool) -> Result<(), XtsError> {
        if data.is_empty() || data.len() % SECTOR_SIZE != 0 {
            return Err(XtsError::Length);
        }
        for (n, sector) in (first..).zip(data.chunks_exact_mut(SECTOR_SIZE)) {
            self.apply(n, sector, encrypt)?;
        }
        Ok(())
    }

    fn apply(&self, number: u64, unit: &mut [u8], encrypt: bool) -> Result<(), XtsError> {
        if unit.is_empty() || unit.len() % BLOCK != 0 {
            return Err(XtsError::Length);
        }
        let mut t = [0u8; BLOCK];
        t[..8].copy_from_slice(&number.to_le_bytes());
        self.tweak.encrypt_block(&mut t);
        for chunk in unit.chunks_exact_mut(BLOCK) {
            let mut block = [0u8; BLOCK];
            block.copy_from_slice(chunk);
            xor(&mut block, &t);
            if encrypt {
                self.data.encrypt_block(&mut block);
            } else {
                self.data.decrypt_block(&mut block);
            }
            xor(&mut block, &t);
            chunk.copy_from_slice(&block);
            double(&mut t);
        }
        Ok(())
    }
}

fn xor(block: &mut [u8; BLOCK], t: &[u8; BLOCK]) {
    for (b, t) in block.iter_mut().zip(t) {
        *b ^= t;
    }
}

/// Multiplication by x in GF(2^128) modulo x^128 + x^7 + x^2 + x + 1, the byte order of IEEE 1619.
fn double(t: &mut [u8; BLOCK]) {
    let mut carry = 0u8;
    for b in t.iter_mut() {
        let next = *b >> 7;
        *b = (*b << 1) | carry;
        carry = next;
    }
    if carry == 1 {
        t[0] ^= 0x87;
    }
}
