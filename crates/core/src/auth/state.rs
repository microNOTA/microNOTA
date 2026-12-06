// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The password and the tokens as web mode holds them in RAM: loaded from the settings when web mode
//! starts, changed by plans that the caller persists before it commits them, and the tokens'
//! *last used* times kept here and handed back once at web mode's end (no flash write per
//! request). Pure: time and random bytes are passed in. Nothing here prints a secret.
//!
//! `Auth` keeps the password and tokens in RAM (`plan_token`, `plan_revoke`, `commit_*`, `check_token`,
//! `take_unsaved`); `AuthError`; `random_array` is the one way random bytes are drawn. The settings side:
//! `Settings::{password, set_password, remove_password, api_tokens, set_api_tokens}` and
//! `SettingsChange::{SetPassword, RemovePassword, ApiTokens}`.
//!
//! A change is planned (`plan_token`, `plan_revoke`, a `PasswordHash::new`), written through the
//! settings and committed only after the write answered `Saved`.

use super::password::{PasswordError, PasswordHash};
use super::token::{make_token, token_hash, ApiToken, Scope, TokenError, Tokens, TOKEN_BYTES};

/// Why a password or token change did not happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    /// The password is under the `P_AUTH_MIN` rule.
    Password(PasswordError),
    /// The token could not be made (full, name).
    Token(TokenError),
    /// Tokens are made only while a password is set.
    NoPassword,
    /// No token has that name.
    NoSuchToken,
    /// The device could not store it (the settings write failed or timed out); nothing changed.
    Failed,
}

/// `N` bytes from a source of 64 random bits (`sysinfo::random_u64` on the board, a counter in a
/// test): the salt, a cookie or a token's bits are drawn this way and nowhere else.
pub fn random_array<const N: usize>(next: &mut dyn FnMut() -> u64) -> [u8; N] {
    let mut out = [0u8; N];
    for chunk in out.chunks_mut(8) {
        let word = next().to_le_bytes();
        chunk.copy_from_slice(&word[..chunk.len()]);
    }
    out
}

/// The password hash and the tokens in RAM, with whether any token's *used* time is not stored yet.
#[derive(Debug, Default)]
pub struct Auth {
    password: Option<PasswordHash>,
    tokens: Tokens,
    unsaved: bool,
}

impl Auth {
    /// What the settings hold at the start of web mode.
    pub fn new(password: Option<PasswordHash>, tokens: Tokens) -> Auth {
        Auth {
            password,
            tokens,
            unsaved: false,
        }
    }

    pub fn password_set(&self) -> bool {
        self.password.is_some()
    }

    /// A copy of the hash, so the caller can run the slow check without holding a lock.
    pub fn password(&self) -> Option<PasswordHash> {
        self.password.clone()
    }

    pub fn tokens(&self) -> &Tokens {
        &self.tokens
    }

    /// The tokens after making one named `name` at `now`, and its text (shown once, then only the
    /// hash is kept). Nothing changes here: [`Auth::commit_tokens`] follows the write.
    pub fn plan_token(
        &self,
        name: &str,
        random: [u8; TOKEN_BYTES],
        now: u32,
    ) -> Result<(String, Tokens), AuthError> {
        self.plan_token_scoped(name, random, now, Scope::Read)
    }

    /// [`Auth::plan_token`] for a token with `scope`.
    pub fn plan_token_scoped(
        &self,
        name: &str,
        random: [u8; TOKEN_BYTES],
        now: u32,
        scope: Scope,
    ) -> Result<(String, Tokens), AuthError> {
        if self.password.is_none() {
            return Err(AuthError::NoPassword);
        }
        let text = make_token(random);
        let mut next = self.tokens.clone();
        next.add_scoped(name, token_hash(&text), now, scope)
            .map_err(AuthError::Token)?;
        Ok((text, next))
    }

    /// The tokens without the one named `name` (the name is trimmed as when it was made).
    pub fn plan_revoke(&self, name: &str) -> Result<Tokens, AuthError> {
        let name = name.trim();
        let at = self
            .tokens
            .list()
            .iter()
            .position(|t| t.name() == name)
            .ok_or(AuthError::NoSuchToken)?;
        let mut next = self.tokens.clone();
        next.revoke(at);
        Ok(next)
    }

    /// The write of `password` succeeded.
    pub fn commit_password(&mut self, password: PasswordHash) {
        self.password = Some(password);
    }

    /// The write that removed the password succeeded; its tokens went with it.
    pub fn commit_removed(&mut self) {
        self.password = None;
        self.tokens.clear();
        self.unsaved = false;
    }

    /// The write of `tokens` succeeded (the times in them are stored too).
    pub fn commit_tokens(&mut self, tokens: Tokens) {
        self.tokens = tokens;
        self.unsaved = false;
    }

    /// Whether `text` is a token; a match notes its use at `now` in RAM only. `now` 0 (no clock)
    /// notes nothing new.
    pub fn check_token(&mut self, text: &str, now: u32) -> bool {
        self.token_scope(text, now).is_some()
    }

    /// [`Auth::check_token`] that also says what the token may do.
    pub fn token_scope(&mut self, text: &str, now: u32) -> Option<Scope> {
        let at = self.tokens.find(text)?;
        if self.tokens.list().get(at).map(ApiToken::used) != Some(now) {
            self.tokens.touch(at, now);
            self.unsaved = true;
        }
        Some(self.tokens.scope_at(at))
    }

    /// The tokens to store at web mode's end if a use was noted since they were last stored; the
    /// same call again returns `None` until another use.
    pub fn take_unsaved(&mut self) -> Option<Tokens> {
        if !std::mem::take(&mut self.unsaved) {
            return None;
        }
        Some(self.tokens.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::P_API_TOKENS;

    fn hash() -> PasswordHash {
        PasswordHash::new("correct horse", [1; 16], 2).unwrap()
    }

    fn with_password() -> Auth {
        Auth::new(Some(hash()), Tokens::new())
    }

    fn made(auth: &mut Auth, name: &str, seed: u8) -> String {
        let (text, next) = auth.plan_token(name, [seed; TOKEN_BYTES], 50).unwrap();
        auth.commit_tokens(next);
        text
    }

    #[test]
    fn random_bytes_come_from_the_source_in_order_and_cut_at_the_length() {
        let mut n = 0u64;
        let mut next = || {
            n += 1;
            n
        };
        let a: [u8; 16] = random_array(&mut next);
        assert_eq!(&a[..8], &1u64.to_le_bytes());
        assert_eq!(&a[8..], &2u64.to_le_bytes());
        let b: [u8; 20] = random_array(&mut next);
        assert_eq!(&b[..8], &3u64.to_le_bytes());
        assert_eq!(&b[16..], &5u64.to_le_bytes()[..4], "the last word is cut");
        let none: [u8; 0] = random_array(&mut next);
        assert_eq!(none.len(), 0);
        assert_eq!(n, 5, "no word is drawn beyond what the length needs");
    }

    #[test]
    fn a_token_needs_a_password_and_a_name_that_is_free() {
        let none = Auth::default();
        assert_eq!(
            none.plan_token("laptop", [1; TOKEN_BYTES], 1).unwrap_err(),
            AuthError::NoPassword
        );
        let mut auth = with_password();
        made(&mut auth, "laptop", 1);
        assert_eq!(
            auth.plan_token("laptop", [2; TOKEN_BYTES], 1).unwrap_err(),
            AuthError::Token(TokenError::NameTaken)
        );
        assert_eq!(
            auth.plan_token("  ", [2; TOKEN_BYTES], 1).unwrap_err(),
            AuthError::Token(TokenError::NameEmpty)
        );
    }

    #[test]
    fn a_plan_changes_nothing_until_it_is_committed() {
        let mut auth = with_password();
        let (text, next) = auth.plan_token("laptop", [9; TOKEN_BYTES], 7).unwrap();
        assert!(auth.tokens().is_empty());
        assert!(!auth.check_token(&text, 8));
        auth.commit_tokens(next);
        assert_eq!(auth.tokens().len(), 1);
        assert!(auth.check_token(&text, 8));
    }

    #[test]
    fn at_most_p_api_tokens_can_be_made() {
        let mut auth = with_password();
        for i in 0..P_API_TOKENS {
            made(&mut auth, &format!("t{i}"), i as u8);
        }
        assert_eq!(
            auth.plan_token("extra", [99; TOKEN_BYTES], 1).unwrap_err(),
            AuthError::Token(TokenError::Full)
        );
    }

    #[test]
    fn a_revoked_token_is_refused_and_the_others_stay() {
        let mut auth = with_password();
        let a = made(&mut auth, "a", 1);
        let b = made(&mut auth, "b", 2);
        let next = auth.plan_revoke(" a ").unwrap();
        auth.commit_tokens(next);
        assert!(!auth.check_token(&a, 5));
        assert!(auth.check_token(&b, 5));
        assert_eq!(auth.plan_revoke("a").unwrap_err(), AuthError::NoSuchToken);
    }

    #[test]
    fn a_use_is_noted_once_and_handed_back_once() {
        let mut auth = with_password();
        let text = made(&mut auth, "laptop", 4);
        assert_eq!(auth.take_unsaved(), None, "making a token stored its times");
        assert!(auth.check_token(&text, 1_000));
        assert!(
            auth.check_token(&text, 1_000),
            "the same second is no new use"
        );
        let unsaved = auth.take_unsaved().expect("a use is not stored yet");
        assert_eq!(unsaved.list()[0].used(), 1_000);
        assert_eq!(auth.take_unsaved(), None);
        assert!(auth.check_token(&text, 2_000));
        assert_eq!(auth.take_unsaved().unwrap().list()[0].used(), 2_000);
    }

    #[test]
    fn a_wrong_text_notes_nothing() {
        let mut auth = with_password();
        made(&mut auth, "laptop", 4);
        assert!(!auth.check_token("nota_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 9));
        assert!(!auth.check_token("", 9));
        assert_eq!(auth.take_unsaved(), None);
    }

    #[test]
    fn a_stored_set_with_a_stored_commit_leaves_nothing_unsaved() {
        let mut auth = with_password();
        let text = made(&mut auth, "laptop", 4);
        assert!(auth.check_token(&text, 77));
        let mut stored = auth.tokens().clone();
        stored.touch(0, 88);
        auth.commit_tokens(stored);
        assert_eq!(
            auth.take_unsaved(),
            None,
            "a write stores the used times too"
        );
    }

    #[test]
    fn removing_the_password_takes_the_tokens_with_it() {
        let mut auth = with_password();
        let text = made(&mut auth, "laptop", 4);
        assert!(auth.check_token(&text, 9));
        auth.commit_removed();
        assert!(!auth.password_set());
        assert!(auth.tokens().is_empty());
        assert!(!auth.check_token(&text, 9));
        assert_eq!(auth.take_unsaved(), None);
    }

    #[test]
    fn the_debug_text_holds_no_secret() {
        let mut auth = with_password();
        let text = made(&mut auth, "laptop", 4);
        let shown = format!("{auth:?}");
        assert!(shown.contains("<hidden>"));
        assert!(!shown.contains(&text));
        assert!(!shown.contains("laptop"));
    }
}
