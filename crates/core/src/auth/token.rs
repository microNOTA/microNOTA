// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! API tokens (the `apitok` key): `nota_` and 32
//! base32 characters (160 random bits), kept only as SHA-256, at most `P_API_TOKENS` of them.
//!
//! `make_token`, `token_hash` and `Tokens` (at most `P_API_TOKENS`; the `apitok` bytes).

use std::fmt;

use super::hash::{ct_eq, sha256, DIGEST_LEN};
use crate::params::{K_API_TOKEN_BITS, P_API_TOKENS};

/// What every token starts with, so a leaked one is recognisable.
pub const PREFIX: &str = "nota_";
/// Random bytes behind a token.
pub const TOKEN_BYTES: usize = (K_API_TOKEN_BITS / 8) as usize;
/// Characters after the prefix: five bits each.
const BODY_CHARS: usize = (K_API_TOKEN_BITS / 5) as usize;
/// The longest name of a token, in bytes.
pub const NAME_MAX: usize = 24;
/// The stored layout's version byte of a set with no write token (bytes as before scopes existed).
pub const APITOK_VERSION: u8 = 1;
/// The stored layout's version byte of a set with a write token: every entry ends with its scope byte.
pub const APITOK_VERSION_SCOPED: u8 = 2;
/// One stored entry: name length, name padded to [`NAME_MAX`], hash, `made` and `used` (u32 little endian).
const ENTRY_LEN: usize = 1 + NAME_MAX + DIGEST_LEN + 4 + 4;
/// An entry of version 2: the entry above and the scope byte.
const ENTRY_LEN_SCOPED: usize = ENTRY_LEN + 1;
/// The stored bytes at most: `v`, the count and the entries.
pub const APITOK_MAX_LEN: usize = 2 + P_API_TOKENS * ENTRY_LEN_SCOPED;

const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

const _: () = assert!(K_API_TOKEN_BITS % 40 == 0, "base32 without padding");
const _: () = assert!(APITOK_MAX_LEN <= 240);

/// A new token from `TOKEN_BYTES` random bytes: `nota_` and their base32, lowercase, no padding.
/// It is shown once and then only its hash is kept.
pub fn make_token(random: [u8; TOKEN_BYTES]) -> String {
    let mut out = String::with_capacity(PREFIX.len() + BODY_CHARS);
    out.push_str(PREFIX);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for byte in random {
        acc = acc << 8 | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[(acc >> bits & 31) as usize]));
        }
        acc &= (1 << bits) - 1;
    }
    out
}

/// Whether `text` has the shape of a token (`nota_` and 32 characters of the alphabet).
pub fn is_token(text: &str) -> bool {
    text.strip_prefix(PREFIX)
        .is_some_and(|body| body.len() == BODY_CHARS && body.bytes().all(|c| ALPHABET.contains(&c)))
}

/// SHA-256 of the token's text, what is stored (high-entropy tokens need no stretching).
pub fn token_hash(token: &str) -> [u8; DIGEST_LEN] {
    sha256(token.as_bytes())
}

/// What a token may do: `Read` the device's data, or also `Write` its agenda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Read,
    Write,
}

impl Scope {
    pub const fn name(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
        }
    }

    pub fn of_name(word: &str) -> Option<Scope> {
        match word {
            "read" => Some(Scope::Read),
            "write" => Some(Scope::Write),
            _ => None,
        }
    }

    const fn byte(self) -> u8 {
        match self {
            Scope::Read => 0,
            Scope::Write => 1,
        }
    }

    fn from_byte(byte: u8) -> Option<Scope> {
        match byte {
            0 => Some(Scope::Read),
            1 => Some(Scope::Write),
            _ => None,
        }
    }
}

/// Why a token could not be made or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// `P_API_TOKENS` exist already.
    Full,
    /// The name is empty or only spaces.
    NameEmpty,
    /// The name is longer than [`NAME_MAX`] bytes or holds a control character.
    NameInvalid,
    /// A token of that name exists.
    NameTaken,
}

/// One stored token: its name, hash and the stamps of making and last use (UTC seconds, `0` = never used).
#[derive(Clone, PartialEq, Eq)]
pub struct ApiToken {
    name: String,
    hash: [u8; DIGEST_LEN],
    made: u32,
    used: u32,
    scope: Scope,
}

impl ApiToken {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn made(&self) -> u32 {
        self.made
    }
    /// The last use, `0` when the token was never used.
    pub fn used(&self) -> u32 {
        self.used
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ApiToken({:?}, <hidden>)", self.name)
    }
}

/// The tokens, at most `P_API_TOKENS`, in the order they were made.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Tokens {
    list: Vec<ApiToken>,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Tokens({} <hidden>)", self.list.len())
    }
}

impl Tokens {
    pub fn new() -> Tokens {
        Tokens::default()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn list(&self) -> &[ApiToken] {
        &self.list
    }

    /// Stores the hash of a new token under `name` (trimmed), made at `now` (UTC seconds stamp).
    pub fn add(&mut self, name: &str, hash: [u8; DIGEST_LEN], now: u32) -> Result<(), TokenError> {
        self.add_scoped(name, hash, now, Scope::Read)
    }

    /// [`Tokens::add`] with the token's scope.
    pub fn add_scoped(
        &mut self,
        name: &str,
        hash: [u8; DIGEST_LEN],
        now: u32,
        scope: Scope,
    ) -> Result<(), TokenError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(TokenError::NameEmpty);
        }
        if name.len() > NAME_MAX || name.chars().any(char::is_control) {
            return Err(TokenError::NameInvalid);
        }
        if self.list.len() >= P_API_TOKENS {
            return Err(TokenError::Full);
        }
        if self.list.iter().any(|t| t.name == name) {
            return Err(TokenError::NameTaken);
        }
        self.list.push(ApiToken {
            name: name.to_owned(),
            hash,
            made: now,
            used: 0,
            scope,
        });
        Ok(())
    }

    /// Revokes the token at `index`; it is refused from the next request on.
    pub fn revoke(&mut self, index: usize) -> bool {
        if index >= self.list.len() {
            return false;
        }
        self.list.remove(index);
        true
    }

    /// Revokes every token (the password was removed or reset).
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// The index of the token that `text` is, comparing every stored hash in constant time. A text
    /// that is not shaped like a token matches nothing.
    pub fn find(&self, text: &str) -> Option<usize> {
        if !is_token(text) {
            return None;
        }
        let hash = token_hash(text);
        let mut found = None;
        for (i, t) in self.list.iter().enumerate() {
            if ct_eq(&t.hash, &hash) {
                found = Some(i);
            }
        }
        found
    }

    /// The scope of the token at `index`, `Read` for a place that is not there.
    pub fn scope_at(&self, index: usize) -> Scope {
        self.list.get(index).map_or(Scope::Read, |t| t.scope)
    }

    /// Notes a use of the token at `index` (kept in RAM, written once at web mode's end).
    pub fn touch(&mut self, index: usize, now: u32) {
        if let Some(t) = self.list.get_mut(index) {
            t.used = now;
        }
    }

    /// The stored bytes: `{v, count, count × {name len, name padded, hash 32, made u32 le, used u32 le}}`;
    /// a set with a write token is version 2 and each entry ends with its scope byte, any other set is
    /// version 1 (the bytes of a firmware without scopes, which reads it).
    pub fn encode(&self) -> Vec<u8> {
        let scoped = self.list.iter().any(|t| t.scope == Scope::Write);
        let mut out = Vec::with_capacity(2 + self.list.len() * ENTRY_LEN_SCOPED);
        out.push(if scoped {
            APITOK_VERSION_SCOPED
        } else {
            APITOK_VERSION
        });
        out.push(self.list.len() as u8);
        for t in &self.list {
            let mut name = [0u8; NAME_MAX];
            name[..t.name.len()].copy_from_slice(t.name.as_bytes());
            out.push(t.name.len() as u8);
            out.extend_from_slice(&name);
            out.extend_from_slice(&t.hash);
            out.extend_from_slice(&t.made.to_le_bytes());
            out.extend_from_slice(&t.used.to_le_bytes());
            if scoped {
                out.push(t.scope.byte());
            }
        }
        out
    }

    /// Reads the stored bytes (version 1 or 2); another version, a length that does not fit the count,
    /// more than `P_API_TOKENS` entries, a bad name or a bad scope is `None`.
    pub fn decode(bytes: &[u8]) -> Option<Tokens> {
        let (&v, rest) = bytes.split_first()?;
        let (&count, rest) = rest.split_first()?;
        let count = usize::from(count);
        let entry_len = match v {
            APITOK_VERSION => ENTRY_LEN,
            APITOK_VERSION_SCOPED => ENTRY_LEN_SCOPED,
            _ => return None,
        };
        if count > P_API_TOKENS || rest.len() != count * entry_len {
            return None;
        }
        let mut list = Vec::with_capacity(count);
        for entry in rest.chunks_exact(entry_len) {
            let len = usize::from(entry[0]);
            let name = std::str::from_utf8(entry[1..1 + len.min(NAME_MAX)].as_ref()).ok()?;
            if len > NAME_MAX || name.is_empty() || name.chars().any(char::is_control) {
                return None;
            }
            let tail = &entry[1 + NAME_MAX..];
            let scope = match tail.get(DIGEST_LEN + 8) {
                Some(&byte) => Scope::from_byte(byte)?,
                None => Scope::Read,
            };
            list.push(ApiToken {
                name: name.to_owned(),
                hash: tail[..DIGEST_LEN].try_into().ok()?,
                made: u32::from_le_bytes(tail[DIGEST_LEN..DIGEST_LEN + 4].try_into().ok()?),
                used: u32::from_le_bytes(tail[DIGEST_LEN + 4..DIGEST_LEN + 8].try_into().ok()?),
                scope,
            });
        }
        Some(Tokens { list })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(n: u8) -> String {
        make_token([n; TOKEN_BYTES])
    }

    #[test]
    fn a_token_is_nota_and_32_base32_characters() {
        let t = make_token([0; TOKEN_BYTES]);
        assert_eq!(t, format!("nota_{}", "a".repeat(32)));
        let t = make_token([0xff; TOKEN_BYTES]);
        assert_eq!(t, format!("nota_{}", "7".repeat(32)));
        assert_eq!(t.len(), 5 + 32);
    }

    #[test]
    fn base32_matches_the_rfc_4648_vector() {
        // RFC 4648 §10: "foobar" -> MZXW6YTBOI; ten bytes keep the check without padding.
        let mut random = [0u8; TOKEN_BYTES];
        random[..5].copy_from_slice(b"fooba");
        let t = make_token(random);
        assert!(t.starts_with("nota_mzxw6ytb"), "{t}");
        let mut random = [0u8; TOKEN_BYTES];
        random[..5].copy_from_slice(&[0xff, 0x00, 0xff, 0x00, 0xff]);
        // 11111 11100 00000 01111 11110 00000 00111 11111 = 7 4 a p 6 a h 7
        assert!(make_token(random).starts_with("nota_74ap6ah7"));
    }

    #[test]
    fn every_bit_changes_the_token() {
        let base = make_token([0x55; TOKEN_BYTES]);
        for byte in 0..TOKEN_BYTES {
            for bit in 0..8 {
                let mut r = [0x55u8; TOKEN_BYTES];
                r[byte] ^= 1 << bit;
                assert_ne!(make_token(r), base, "byte {byte} bit {bit}");
            }
        }
    }

    #[test]
    fn the_shape_is_checked_strictly() {
        assert!(is_token(&token(9)));
        assert!(!is_token(""));
        assert!(!is_token("nota_"));
        assert!(!is_token(&token(9)[..36]));
        assert!(!is_token(&format!("{}a", token(9))));
        assert!(!is_token(&token(9).to_uppercase()));
        assert!(
            !is_token(&format!("nota_{}", "1".repeat(32))),
            "1 is not base32"
        );
        assert!(!is_token(&format!("Nota_{}", "a".repeat(32))));
        assert!(!is_token(&format!("{} ", token(9))));
    }

    #[test]
    fn the_hash_is_sha256_of_the_text() {
        let t = token(1);
        assert_eq!(token_hash(&t), sha256(t.as_bytes()));
        assert_ne!(token_hash(&t), token_hash(&token(2)));
    }

    #[test]
    fn add_find_touch_and_revoke() {
        let mut tokens = Tokens::new();
        assert!(tokens.is_empty());
        tokens.add("n8n", token_hash(&token(1)), 100).unwrap();
        tokens.add("  script ", token_hash(&token(2)), 200).unwrap();
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens.list()[1].name(), "script");
        assert_eq!(tokens.list()[0].made(), 100);
        assert_eq!(tokens.list()[0].used(), 0);
        assert_eq!(tokens.find(&token(1)), Some(0));
        assert_eq!(tokens.find(&token(2)), Some(1));
        assert_eq!(tokens.find(&token(3)), None);
        assert_eq!(tokens.find("garbage"), None);
        tokens.touch(1, 300);
        assert_eq!(tokens.list()[1].used(), 300);
        tokens.touch(5, 400);
        assert!(tokens.revoke(0));
        assert!(!tokens.revoke(1));
        assert_eq!(tokens.find(&token(1)), None, "revoked at once");
        assert_eq!(tokens.find(&token(2)), Some(0));
        tokens.clear();
        assert!(tokens.is_empty());
        assert_eq!(tokens.find(&token(2)), None);
    }

    #[test]
    fn at_most_p_api_tokens_exist() {
        let mut tokens = Tokens::new();
        for i in 0..P_API_TOKENS {
            tokens
                .add(&format!("t{i}"), token_hash(&token(i as u8)), 1)
                .unwrap();
        }
        assert_eq!(
            tokens.add("one more", token_hash(&token(99)), 1),
            Err(TokenError::Full)
        );
        assert!(tokens.revoke(0));
        assert_eq!(tokens.add("one more", token_hash(&token(99)), 1), Ok(()));
    }

    #[test]
    fn names_are_judged_at_their_edges() {
        let mut tokens = Tokens::new();
        let h = token_hash(&token(1));
        assert_eq!(tokens.add("", h, 1), Err(TokenError::NameEmpty));
        assert_eq!(tokens.add("   ", h, 1), Err(TokenError::NameEmpty));
        assert_eq!(
            tokens.add(&"x".repeat(25), h, 1),
            Err(TokenError::NameInvalid)
        );
        assert_eq!(tokens.add("tab\there", h, 1), Err(TokenError::NameInvalid));
        assert_eq!(tokens.add(&"x".repeat(24), h, 1), Ok(()));
        assert_eq!(
            tokens.add(&"x".repeat(24), h, 1),
            Err(TokenError::NameTaken)
        );
        assert_eq!(
            tokens.add(" xxxxxxxxxxxxxxxxxxxxxxxx ", h, 1),
            Err(TokenError::NameTaken)
        );
        assert_eq!(tokens.len(), 1);
    }

    #[test]
    fn the_stored_bytes_round_trip() {
        let mut tokens = Tokens::new();
        assert_eq!(Tokens::decode(&tokens.encode()), Some(Tokens::new()));
        tokens.add("n8n", token_hash(&token(1)), 100).unwrap();
        tokens
            .add(&"é".repeat(12), token_hash(&token(2)), 200)
            .unwrap();
        tokens.add("c", token_hash(&token(3)), 300).unwrap();
        tokens.touch(2, 999);
        let bytes = tokens.encode();
        assert_eq!(bytes.len(), 2 + 3 * ENTRY_LEN);
        assert!(bytes.len() <= APITOK_MAX_LEN && bytes.len() <= 240);
        let back = Tokens::decode(&bytes).unwrap();
        assert_eq!(back, tokens);
        assert_eq!(back.find(&token(2)), Some(1));
        assert_eq!(back.list()[2].used(), 999);
    }

    #[test]
    fn damaged_bytes_are_not_read() {
        let mut tokens = Tokens::new();
        tokens.add("n8n", token_hash(&token(1)), 100).unwrap();
        let bytes = tokens.encode();
        assert!(Tokens::decode(&[]).is_none());
        assert!(Tokens::decode(&bytes[..bytes.len() - 1]).is_none());
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Tokens::decode(&longer).is_none());
        let mut v = bytes.clone();
        v[0] += 1;
        assert!(Tokens::decode(&v).is_none());
        let mut count = bytes.clone();
        count[1] = (P_API_TOKENS + 1) as u8;
        assert!(Tokens::decode(&count).is_none());
        let mut name_len = bytes.clone();
        name_len[2] = (NAME_MAX + 1) as u8;
        assert!(Tokens::decode(&name_len).is_none());
        name_len[2] = 0;
        assert!(Tokens::decode(&name_len).is_none());
        let mut utf8 = bytes;
        utf8[3] = 0xff;
        assert!(Tokens::decode(&utf8).is_none());
    }

    #[test]
    fn debug_hides_the_hashes() {
        let mut tokens = Tokens::new();
        tokens.add("n8n", token_hash(&token(1)), 100).unwrap();
        assert_eq!(format!("{tokens:?}"), "Tokens(1 <hidden>)");
        assert_eq!(
            format!("{:?}", tokens.list()[0]),
            "ApiToken(\"n8n\", <hidden>)"
        );
    }

    #[test]
    fn a_set_without_a_write_token_keeps_the_old_bytes_and_a_write_token_is_version_2() {
        let mut tokens = Tokens::new();
        tokens.add("one", token_hash(&token(1)), 5).unwrap();
        let old = tokens.encode();
        assert_eq!(old[0], APITOK_VERSION);
        assert_eq!(old.len(), 2 + ENTRY_LEN);
        assert_eq!(Tokens::decode(&old).unwrap().scope_at(0), Scope::Read);
        tokens
            .add_scoped("two", token_hash(&token(2)), 6, Scope::Write)
            .unwrap();
        let new = tokens.encode();
        assert_eq!(new[0], APITOK_VERSION_SCOPED);
        assert_eq!(new.len(), 2 + 2 * ENTRY_LEN_SCOPED);
        let back = Tokens::decode(&new).unwrap();
        assert_eq!(
            (back.scope_at(0), back.scope_at(1)),
            (Scope::Read, Scope::Write)
        );
        assert!(Tokens::decode(&[2, 1]).is_none());
        let mut bad = new.clone();
        *bad.last_mut().unwrap() = 7;
        assert!(Tokens::decode(&bad).is_none());
    }
}
