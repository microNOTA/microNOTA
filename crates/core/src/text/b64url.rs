// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Base64url without padding (RFC 4648 §5): [`encode`] / [`encode_into`] for the PKCE challenge and the sign-in state,
//! [`decode`] (bounded, strict alphabet, no padding) for a token's segments.
//!
//! Nothing here is secret-aware: a caller that encodes a secret makes its own exactly sized buffer ([`encoded_len`]).

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The characters [`encode`] makes of `n` bytes.
pub const fn encoded_len(n: usize) -> usize {
    n / 3 * 4
        + match n % 3 {
            0 => 0,
            1 => 2,
            _ => 3,
        }
}

/// Appends the unpadded base64url of `bytes` to `out`.
pub fn encode_into(bytes: &[u8], out: &mut String) {
    for group in bytes.chunks(3) {
        let word = group
            .iter()
            .enumerate()
            .fold(0u32, |word, (i, b)| word | u32::from(*b) << (16 - 8 * i));
        for i in 0..=group.len() {
            out.push(char::from(ALPHABET[(word >> (18 - 6 * i) & 63) as usize]));
        }
    }
}

pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(encoded_len(bytes.len()));
    encode_into(bytes, &mut out);
    out
}

fn sextet(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// The bytes of an unpadded base64url text of at most `max` decoded bytes. `None` for a character outside the alphabet
/// (`+`, `/` and `=` included), a length no encoder makes (one more than a multiple of 4), a last character with bits
/// the encoder never sets, or a result over `max`.
pub fn decode(text: &str, max: usize) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 == 1 || bytes.len() / 4 * 3 > max.saturating_add(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 2);
    for group in bytes.chunks(4) {
        let mut word = 0u32;
        for (i, c) in group.iter().enumerate() {
            word |= sextet(*c)? << (18 - 6 * i);
        }
        let n = group.len() - 1;
        // The unused low bits of a short group are what a canonical encoder leaves at zero.
        if word & ((1 << (24 - 8 * n)) - 1) != 0 {
            return None;
        }
        for i in 0..n {
            out.push((word >> (16 - 8 * i)) as u8);
        }
    }
    (out.len() <= max).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_4648_vectors_without_padding() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(encode(plain.as_bytes()), coded);
            assert_eq!(decode(coded, 16).unwrap(), plain.as_bytes());
        }
    }

    #[test]
    fn the_url_alphabet_has_minus_and_underscore() {
        assert_eq!(encode(&[0xfb, 0xff, 0xbf]), "-_-_");
        assert_eq!(decode("-_-_", 3).unwrap(), [0xfb, 0xff, 0xbf]);
        assert_eq!(decode("+/+/", 3), None);
    }

    #[test]
    fn a_text_no_encoder_makes_is_refused() {
        assert_eq!(decode("Zg==", 8), None, "padding");
        assert_eq!(decode("Z", 8), None, "one character is no byte");
        assert_eq!(decode("Zh", 8), None, "stray low bits");
        assert_eq!(decode("Zm9", 8), None, "stray low bits");
        assert_eq!(decode("Zm 9", 8), None);
        assert_eq!(decode("Zm9é", 8), None);
    }

    #[test]
    fn the_bound_is_on_the_decoded_bytes() {
        assert_eq!(decode("Zm9vYmFy", 6).unwrap().len(), 6);
        assert_eq!(decode("Zm9vYmFy", 5), None);
        assert_eq!(decode("Zm9vYmE", 4), None);
        assert_eq!(decode("Zm9vYmE", 5).unwrap(), b"fooba");
    }

    #[test]
    fn every_length_round_trips() {
        let data: Vec<u8> = (0..=255u8).collect();
        for n in 0..data.len() {
            let coded = encode(&data[..n]);
            assert_eq!(coded.len(), encoded_len(n));
            assert_eq!(decode(&coded, n).unwrap(), &data[..n]);
        }
    }
}
