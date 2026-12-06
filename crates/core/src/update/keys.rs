// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A secure boot v2 public key as a PEM text gives it: `key_digest` reads the `.pub.pem`
//! of `tools/release/keys/` (RSA-3072, e 65537) and returns the SHA-256 over the key fields secure boot burns into eFuse and
//! `update::image::SigBlock::key_digest` computes from a block, so `firmware/build.rs` can build the trusted digests into A.
//! The fields are `n` (384 bytes), `e` (4), `R² mod n` with `R = 2^3072` (384) and `-n⁻¹ mod 2^32` (4), all little-endian
//! (`image::KEY_FIELDS_LEN` = 776 B). [`OwnerKey`] is the owner's key as the page takes it and NVS `key.owner` keeps it (the fields),
//! with the fingerprint the page and `ABOUT` show. The reader is strict and hand-written (no new crate): exactly the 422-byte
//! `SubjectPublicKeyInfo` of an RSA-3072 key with e 65537 inside one `PUBLIC KEY` block. Public data only; **a private key is refused
//! by name** (`KeyError::Private`, found anywhere in the text) and its text is never kept or echoed.

use super::image::KEY_FIELDS_LEN;

const MODULUS_BYTES: usize = 384;
const WORDS: usize = MODULUS_BYTES / 4;
/// `SubjectPublicKeyInfo` up to the modulus: SEQUENCE, rsaEncryption and NULL, BIT STRING, RSAPublicKey, INTEGER n (a leading zero).
const SPKI_HEAD: [u8; 33] = [
    0x30, 0x82, 0x01, 0xA2, 0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01,
    0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x8F, 0x00, 0x30, 0x82, 0x01, 0x8A, 0x02, 0x82, 0x01, 0x81,
    0x00,
];
/// INTEGER e = 65537.
const SPKI_TAIL: [u8; 5] = [0x02, 0x03, 0x01, 0x00, 0x01];

/// Why a key file is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// The text holds a private key (any `PRIVATE KEY` line): refused whatever else it holds.
    Private,
    /// Not a PEM `PUBLIC KEY` block, or its base64 is damaged.
    Pem,
    /// Not the DER of an RSA-3072 public key with e 65537 (a private key or another size ends here too).
    Der,
    /// The modulus is even or has its top bit clear, so no secure boot key.
    Modulus,
}

/// The key digest of the PEM `text`.
pub fn key_digest(text: &str) -> Result<[u8; 32], KeyError> {
    OwnerKey::parse(text).map(|key| key.digest())
}

/// The owner's public key as the 776 key fields a signature block stores (`n`, `e`, `R²`, `m'`).
#[derive(Clone, PartialEq, Eq)]
pub struct OwnerKey(Box<[u8; KEY_FIELDS_LEN]>);

/// A public key: shows the fingerprint's first bytes, never the 776.
impl std::fmt::Debug for OwnerKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OwnerKey({:02x}{:02x}..)", self.0[0], self.0[1])
    }
}

impl OwnerKey {
    /// Reads the PEM `text`: one `PUBLIC KEY` block of an RSA-3072 key with e 65537 and a modulus secure boot can use.
    pub fn parse(text: &str) -> Result<OwnerKey, KeyError> {
        if text.lines().any(|line| line.contains("PRIVATE KEY")) {
            return Err(KeyError::Private);
        }
        let n_be = modulus(&der_of(text)?)?;
        let mut n = [0u32; WORDS];
        for (word, chunk) in n.iter_mut().zip(n_be.rchunks_exact(4)) {
            *word = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        if n[0] & 1 == 0 || n[WORDS - 1] >> 31 == 0 {
            return Err(KeyError::Modulus);
        }
        let mut fields = Box::new([0u8; KEY_FIELDS_LEN]);
        let parts = [
            words_le(&n),
            65_537u32.to_le_bytes().to_vec(),
            words_le(&r_squared(&n)),
            m_prime(n[0]).to_le_bytes().to_vec(),
        ];
        let mut at = 0;
        for part in parts {
            fields[at..at + part.len()].copy_from_slice(&part);
            at += part.len();
        }
        debug_assert_eq!(at, KEY_FIELDS_LEN);
        Ok(OwnerKey(fields))
    }

    /// The fields as `key.owner` keeps them.
    pub fn fields(&self) -> &[u8; KEY_FIELDS_LEN] {
        &self.0
    }

    /// A stored key: the fields must be what [`OwnerKey::parse`] makes of a key (the exponent, `R²` and `m'` recomputed), else none.
    pub fn from_fields(fields: &[u8]) -> Option<OwnerKey> {
        let fields: &[u8; KEY_FIELDS_LEN] = fields.try_into().ok()?;
        let key = OwnerKey::parse(&OwnerKey(Box::new(*fields)).pem()).ok()?;
        (key.0.as_ref() == fields).then_some(key)
    }

    /// The SHA-256 secure boot burns into an eFuse key block and `image::key_fields_digest` computes.
    pub fn digest(&self) -> [u8; 32] {
        super::image::key_fields_digest(&self.0)
    }

    /// The key as a PEM `PUBLIC KEY` block (64 characters a line): what the page carries from the question to the confirmation.
    pub fn pem(&self) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut n_be = [0u8; MODULUS_BYTES];
        for (to, from) in n_be.iter_mut().zip(self.0[..MODULUS_BYTES].iter().rev()) {
            *to = *from;
        }
        let mut der = SPKI_HEAD.to_vec();
        der.extend_from_slice(&n_be);
        der.extend_from_slice(&SPKI_TAIL);
        let mut base64 = String::new();
        for chunk in der.chunks(3) {
            let mut group = [0u8; 3];
            group[..chunk.len()].copy_from_slice(chunk);
            let bits = u32::from_be_bytes([0, group[0], group[1], group[2]]);
            for i in 0..=chunk.len() {
                base64.push(char::from(ALPHABET[(bits >> (18 - 6 * i) & 63) as usize]));
            }
            base64.push_str(&"=".repeat(3 - chunk.len()));
        }
        let mut text = String::from("-----BEGIN PUBLIC KEY-----\n");
        for line in base64.as_bytes().chunks(64) {
            text.push_str(&String::from_utf8_lossy(line));
            text.push('\n');
        }
        text.push_str("-----END PUBLIC KEY-----\n");
        text
    }
}

fn words_le(words: &[u32; WORDS]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn der_of(text: &str) -> Result<Vec<u8>, KeyError> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("-----BEGIN PUBLIC KEY-----") {
        return Err(KeyError::Pem);
    }
    let mut der = Vec::new();
    let mut bits = 0u32;
    let mut held = 0u32;
    let mut ended = false;
    for line in lines {
        if ended {
            return Err(KeyError::Pem);
        }
        if line == "-----END PUBLIC KEY-----" {
            ended = true;
            continue;
        }
        for byte in line.bytes().take_while(|b| *b != b'=') {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(KeyError::Pem),
            };
            held = (held << 6) | u32::from(value);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                der.push((held >> bits) as u8);
                held &= (1 << bits) - 1;
            }
        }
    }
    if ended {
        Ok(der)
    } else {
        Err(KeyError::Pem)
    }
}

fn modulus(der: &[u8]) -> Result<[u8; MODULUS_BYTES], KeyError> {
    if der.len() != SPKI_HEAD.len() + MODULUS_BYTES + SPKI_TAIL.len()
        || der[..SPKI_HEAD.len()] != SPKI_HEAD
        || der[SPKI_HEAD.len() + MODULUS_BYTES..] != SPKI_TAIL
    {
        return Err(KeyError::Der);
    }
    let mut n = [0u8; MODULUS_BYTES];
    n.copy_from_slice(&der[SPKI_HEAD.len()..SPKI_HEAD.len() + MODULUS_BYTES]);
    Ok(n)
}

/// `2^6144 mod n` by doubling 1 for 6 144 times (`n` has its top bit set, so a doubling can carry out of the top word).
fn r_squared(n: &[u32; WORDS]) -> [u32; WORDS] {
    let mut x = [0u32; WORDS];
    x[0] = 1;
    for _ in 0..2 * WORDS * 32 {
        let mut carry = 0u32;
        for word in x.iter_mut() {
            let next = *word >> 31;
            *word = (*word << 1) | carry;
            carry = next;
        }
        if carry == 1 || !less(&x, n) {
            subtract(&mut x, n);
        }
    }
    x
}

fn less(a: &[u32; WORDS], b: &[u32; WORDS]) -> bool {
    for i in (0..WORDS).rev() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
    }
    false
}

/// `a -= b` modulo `2^3072` (the borrow out of the top word is the carry `r_squared` already took).
fn subtract(a: &mut [u32; WORDS], b: &[u32; WORDS]) {
    let mut borrow = false;
    for (x, y) in a.iter_mut().zip(b) {
        let (d, b1) = x.overflowing_sub(*y);
        let (d, b2) = d.overflowing_sub(u32::from(borrow));
        *x = d;
        borrow = b1 || b2;
    }
}

/// `-n⁻¹ mod 2^32` for an odd `n0` (Newton's iteration doubles the correct bits each round).
fn m_prime(n0: u32) -> u32 {
    let mut inverse = n0;
    for _ in 0..5 {
        inverse = inverse.wrapping_mul(2u32.wrapping_sub(n0.wrapping_mul(inverse)));
    }
    inverse.wrapping_neg()
}
