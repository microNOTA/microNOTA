// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! AES-128-XTS of a run of up to eight sectors with ONE call of the chip's DMA engine. The accelerator's DMA offers CBC and CFB, not ECB, and a call per block costs 2.9 µs a byte; XTS is
//! ECB between two XORs with the tweaks, and ECB is recovered from the two modes the engine has:
//! * **encryption** through CFB-128 *decryption*: with IV = X₀ and input X₁ … Xₙ₋₁, 0 the output is Oᵢ = Xᵢ₊₁ ⊕ E(Xᵢ), so
//!   E(Xᵢ) = Oᵢ ⊕ Xᵢ₊₁;
//! * **decryption** through CBC decryption with IV = 0: Oᵢ = D(Yᵢ) ⊕ Yᵢ₋₁, so D(Yᵢ) = Oᵢ ⊕ Yᵢ₋₁.
//!
//! The tweaks (one block each, the sector number through the tweak key) are four to eight single-block calls. The result is
//! [`super::Xts`]'s, byte for byte; [`known_answer`] checks a run against a value made with OpenSSL, and the device runs it
//! before it mounts. The caller gives a scratch buffer as large as the run; on the device both buffers are internal DMA RAM.

use super::{CardKeys, CardSecret, SECTOR_SIZE};
use crate::agenda::journal::Crc32;

const BLOCK: usize = 16;
/// Sectors per call: the 4 KiB internal buffer of the disk driver.
pub const RUN_SECTORS: usize = 8;
/// Bytes per call.
pub const RUN_BYTES: usize = RUN_SECTORS * SECTOR_SIZE;

/// An AES call of the chip refused, with its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortError(pub i32);

/// What the chip's AES offers [`DmaXts`]: one key, a block, and the two DMA modes.
pub trait BulkPort {
    /// The cipher for `key`.
    fn new(key: &[u8; 16]) -> Self;
    /// Encrypts one block in place.
    ///
    /// # Errors
    /// [`PortError`] when the chip refuses.
    fn encrypt_block(&self, block: &mut [u8; 16]) -> Result<(), PortError>;
    /// CFB-128 decryption of `input` into `output` (distinct buffers of the same length, a multiple of 16) from `iv`.
    ///
    /// # Errors
    /// [`PortError`] when the chip refuses.
    fn cfb128_decrypt(
        &self,
        iv: &[u8; 16],
        input: &[u8],
        output: &mut [u8],
    ) -> Result<(), PortError>;
    /// CBC decryption of `input` into `output` (distinct buffers of the same length, a multiple of 16) from `iv`.
    ///
    /// # Errors
    /// [`PortError`] when the chip refuses.
    fn cbc_decrypt(&self, iv: &[u8; 16], input: &[u8], output: &mut [u8]) -> Result<(), PortError>;
}

/// Why a run was not processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaError {
    /// Not 1 to [`RUN_SECTORS`] whole sectors, or a scratch buffer shorter than the run.
    Length,
    /// The chip refused a call.
    Port(PortError),
}

impl From<PortError> for DmaError {
    fn from(e: PortError) -> Self {
        DmaError::Port(e)
    }
}

/// The sector cipher of one card over the DMA engine.
pub struct DmaXts<P: BulkPort> {
    data: P,
    tweak: P,
}

impl<P: BulkPort> DmaXts<P> {
    /// The cipher for a card's keys.
    #[must_use]
    pub fn new(keys: &CardKeys) -> Self {
        DmaXts {
            data: P::new(keys.data_key()),
            tweak: P::new(keys.tweak_key()),
        }
    }

    /// Encrypts the sectors of `data` in place; `first` is the first one's number (its tweak).
    ///
    /// # Errors
    /// [`DmaError::Length`] unless `data` is 1 to [`RUN_SECTORS`] sectors and `scratch` is at least as long; [`DmaError::Port`].
    pub fn encrypt_run(
        &self,
        first: u64,
        data: &mut [u8],
        scratch: &mut [u8],
    ) -> Result<(), DmaError> {
        self.run(first, data, scratch, true)
    }

    /// Decrypts the sectors of `data` in place; the rest as [`DmaXts::encrypt_run`].
    ///
    /// # Errors
    /// As [`DmaXts::encrypt_run`].
    pub fn decrypt_run(
        &self,
        first: u64,
        data: &mut [u8],
        scratch: &mut [u8],
    ) -> Result<(), DmaError> {
        self.run(first, data, scratch, false)
    }

    fn run(
        &self,
        first: u64,
        data: &mut [u8],
        scratch: &mut [u8],
        encrypt: bool,
    ) -> Result<(), DmaError> {
        let len = data.len();
        if len == 0 || len % SECTOR_SIZE != 0 || len > RUN_BYTES || scratch.len() < len {
            return Err(DmaError::Length);
        }
        let mut tweaks = [0u128; RUN_SECTORS];
        for (n, t) in (first..).zip(tweaks.iter_mut().take(len / SECTOR_SIZE)) {
            let mut block = [0u8; BLOCK];
            block[..8].copy_from_slice(&n.to_le_bytes());
            self.tweak.encrypt_block(&mut block)?;
            *t = u128::from_le_bytes(block);
        }
        xor_tweaks(data, &tweaks);
        let scratch = &mut scratch[..len];
        let done = if encrypt {
            self.ecb_encrypt(data, scratch)
        } else {
            self.ecb_decrypt(data, scratch)
        };
        xor_tweaks(data, &tweaks);
        done.map_err(DmaError::Port)
    }

    /// `data` ← E(`data`) block by block, through CFB-128 decryption (see the module).
    fn ecb_encrypt(&self, data: &mut [u8], scratch: &mut [u8]) -> Result<(), PortError> {
        let len = data.len();
        let mut iv = [0u8; BLOCK];
        iv.copy_from_slice(&data[..BLOCK]);
        scratch[..len - BLOCK].copy_from_slice(&data[BLOCK..]);
        scratch[len - BLOCK..].fill(0);
        self.data.cfb128_decrypt(&iv, scratch, data)?;
        for (d, s) in data
            .chunks_exact_mut(BLOCK)
            .zip(scratch.chunks_exact(BLOCK))
        {
            store(d, load(d) ^ load(s));
        }
        Ok(())
    }

    /// `data` ← D(`data`) block by block, through CBC decryption (see the module).
    fn ecb_decrypt(&self, data: &mut [u8], scratch: &mut [u8]) -> Result<(), PortError> {
        self.data.cbc_decrypt(&[0; BLOCK], data, scratch)?;
        for i in (1..data.len() / BLOCK).rev() {
            let previous = load(&data[(i - 1) * BLOCK..i * BLOCK]);
            let out = load(&scratch[i * BLOCK..(i + 1) * BLOCK]);
            store(&mut data[i * BLOCK..(i + 1) * BLOCK], out ^ previous);
        }
        data[..BLOCK].copy_from_slice(&scratch[..BLOCK]);
        Ok(())
    }
}

/// The known answer: the pattern `(i * 7 + 3) & 0xff` over [`RUN_BYTES`] bytes at sectors [`KNOWN_FIRST`] and on, under the keys
/// of the secret `00 01 … 0f`, made with Python's `cryptography` (OpenSSL's AES-XTS): the ciphertext's CRC-32 and first 8 bytes.
pub const KNOWN_FIRST: u64 = 12_345;
const KNOWN_CRC: u32 = 0xe83b_8e04;
const KNOWN_HEAD: [u8; 8] = [0x77, 0x87, 0x59, 0x6b, 0xa7, 0x4b, 0x47, 0x9e];

/// Runs the known answer through `P`: encrypts the pattern in `data`, compares, decrypts it back. `data` must be [`RUN_BYTES`]
/// long and `scratch` at least as long. `false` when anything differs, a call fails or a buffer is the wrong size.
pub fn known_answer<P: BulkPort>(data: &mut [u8], scratch: &mut [u8]) -> bool {
    if data.len() != RUN_BYTES {
        return false;
    }
    let pattern = |i: usize| (i.wrapping_mul(7).wrapping_add(3) & 0xff) as u8;
    for (i, b) in data.iter_mut().enumerate() {
        *b = pattern(i);
    }
    let secret = CardSecret::from_bytes(std::array::from_fn(|i| i as u8));
    let cipher = DmaXts::<P>::new(&secret.keys());
    let encrypted = cipher.encrypt_run(KNOWN_FIRST, data, scratch).is_ok()
        && Crc32::of(data) == KNOWN_CRC
        && data[..8] == KNOWN_HEAD;
    let back = cipher.decrypt_run(KNOWN_FIRST, data, scratch).is_ok()
        && data.iter().enumerate().all(|(i, &b)| b == pattern(i));
    encrypted && back
}

fn load(chunk: &[u8]) -> u128 {
    let mut bytes = [0u8; BLOCK];
    bytes.copy_from_slice(&chunk[..BLOCK]);
    u128::from_le_bytes(bytes)
}

fn store(chunk: &mut [u8], value: u128) {
    chunk[..BLOCK].copy_from_slice(&value.to_le_bytes());
}

/// Multiplication by x in GF(2¹²⁸), IEEE 1619's byte order (little-endian blocks), as in `super::xts`.
fn double(t: u128) -> u128 {
    (t << 1) ^ ((t >> 127) * 0x87)
}

fn xor_tweaks(data: &mut [u8], tweaks: &[u128; RUN_SECTORS]) {
    for (sector, t) in data.chunks_exact_mut(SECTOR_SIZE).zip(tweaks) {
        let mut t = *t;
        for chunk in sector.chunks_exact_mut(BLOCK) {
            store(chunk, load(chunk) ^ t);
            t = double(t);
        }
    }
}
