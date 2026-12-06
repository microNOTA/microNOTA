// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page password and the API tokens behind [`crate::backend::WebBackend`]. [`AuthCell`] is the
//! one implementation both backends use (the firmware's and the fake): the hash and the tokens in
//! RAM for the web workers, changed only after the settings write has answered `Saved`.
//!
//! The login sessions are here too: a password change or removal ends every one of
//! them in the same step that commits it, so no route has to remember to. A password that could
//! not be read at web mode's start is its own state (`unreadable`), which the gate answers by
//! closing the page (fail closed).
//!
//! Writers take turns (`writer`), and hold their turn while the write waits for its answer, so two
//! workers cannot store from the same base; readers only take `state` for a moment. The password
//! check, which is slow by design, runs on a copy of the hash outside both locks.
//! Nothing here holds or prints a password, a token or a hash outside a call.
//!
//! `AuthCell` holds the password and the tokens for the web workers, written through
//! `Writes{persist, random}` and committed after `Saved`; the `WebBackend` methods are
//! `password_set`, `check_password`, `set_password`, `remove_password`, `api_tokens`, `add_token`,
//! `revoke_token`, `check_token`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use nota_core::auth::{
    check_password, random_array, ApiToken, Auth, AuthError, PasswordHash, Scope, Sessions, Tokens,
    COOKIE_BYTES,
};
use nota_core::settings::SettingsChange;
use nota_core::time::Millis;
use nota_core::web::WebReply;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The writes of one call: how a change reaches the settings (the firmware sends a ticketed
/// event to the application; the fake applies it), and where random bits come from.
pub struct Writes<'a> {
    pub persist: &'a dyn Fn(SettingsChange) -> WebReply,
    pub random: &'a mut dyn FnMut() -> u64,
}

impl Writes<'_> {
    fn store(&self, change: SettingsChange) -> Result<(), AuthError> {
        match (self.persist)(change) {
            WebReply::Saved => Ok(()),
            _ => Err(AuthError::Failed),
        }
    }
}

/// The password hash and the tokens as web mode holds them.
#[derive(Debug, Default)]
pub struct AuthCell {
    state: Mutex<Auth>,
    writer: Mutex<()>,
    sessions: Mutex<Sessions>,
    unreadable: AtomicBool,
}

impl AuthCell {
    pub fn new() -> AuthCell {
        AuthCell::default()
    }

    /// Web mode starts: what the settings hold now replaces what was in RAM.
    pub fn load(&self, password: Option<PasswordHash>, tokens: Tokens) {
        let _turn = lock(&self.writer);
        *lock(&self.state) = Auth::new(password, tokens);
        lock(&self.sessions).clear();
        self.unreadable.store(false, Ordering::SeqCst);
    }

    /// Web mode starts and the password could not be read: no password, no tokens and no
    /// session, and [`AuthCell::unreadable`] says why the page must stay closed.
    pub fn load_unreadable(&self) {
        let _turn = lock(&self.writer);
        *lock(&self.state) = Auth::default();
        lock(&self.sessions).clear();
        self.unreadable.store(true, Ordering::SeqCst);
    }

    /// Whether the stored password could not be read when web mode started.
    pub fn unreadable(&self) -> bool {
        self.unreadable.load(Ordering::SeqCst)
    }

    /// Opens a login session from the caller's random bits at `now` (monotonic) and returns the
    /// cookie value.
    pub fn open_session(&self, next_random: &mut dyn FnMut() -> u64, now: Millis) -> String {
        let bits: [u8; COOKIE_BYTES] = random_array(next_random);
        lock(&self.sessions).open(bits, now)
    }

    /// Whether `cookie` is an open session.
    pub fn session_open(&self, cookie: &str) -> bool {
        lock(&self.sessions).is_open(cookie)
    }

    /// Ends one session (a logout).
    pub fn close_session(&self, cookie: &str) {
        lock(&self.sessions).close(cookie);
    }

    pub fn password_set(&self) -> bool {
        lock(&self.state).password_set()
    }

    /// Whether `password` is the page password; `false` when none is set. No lockout here: the gate
    /// counts the failures.
    pub fn check_password(&self, password: &str) -> bool {
        let hash = lock(&self.state).password();
        hash.is_some_and(|hash| check_password(&hash, password))
    }

    /// Sets or changes the password: the rule, a new salt, `iter` rounds, one write. The caller
    /// has checked the current password when there is one.
    pub fn set_password(
        &self,
        password: &str,
        iter: u32,
        writes: &mut Writes<'_>,
    ) -> Result<(), AuthError> {
        let _turn = lock(&self.writer);
        let salt = random_array(&mut *writes.random);
        let hash = PasswordHash::new(password, salt, iter).map_err(AuthError::Password)?;
        writes.store(SettingsChange::SetPassword(hash.clone()))?;
        lock(&self.state).commit_password(hash);
        lock(&self.sessions).clear();
        Ok(())
    }

    /// Removes the password and every token with it, in one write.
    pub fn remove_password(&self, writes: &Writes<'_>) -> Result<(), AuthError> {
        let _turn = lock(&self.writer);
        writes.store(SettingsChange::RemovePassword)?;
        lock(&self.state).commit_removed();
        lock(&self.sessions).clear();
        Ok(())
    }

    /// The tokens by name, with when they were made and last used.
    pub fn tokens(&self) -> Vec<ApiToken> {
        lock(&self.state).tokens().list().to_vec()
    }

    /// Makes a token named `name` at `now` (UTC seconds, 0 without a clock) and returns its text,
    /// which exists nowhere else: only its hash is stored.
    pub fn add_token(
        &self,
        name: &str,
        now: u32,
        writes: &mut Writes<'_>,
    ) -> Result<String, AuthError> {
        self.add_token_scoped(name, now, Scope::Read, writes)
    }

    /// [`AuthCell::add_token`] for a token with `scope`.
    pub fn add_token_scoped(
        &self,
        name: &str,
        now: u32,
        scope: Scope,
        writes: &mut Writes<'_>,
    ) -> Result<String, AuthError> {
        let _turn = lock(&self.writer);
        let random = random_array(&mut *writes.random);
        let (text, next) = lock(&self.state).plan_token_scoped(name, random, now, scope)?;
        writes.store(SettingsChange::ApiTokens(next.clone()))?;
        lock(&self.state).commit_tokens(next);
        Ok(text)
    }

    /// Revokes the token named `name`; the next request with it is refused.
    pub fn revoke_token(&self, name: &str, writes: &Writes<'_>) -> Result<(), AuthError> {
        let _turn = lock(&self.writer);
        let next = lock(&self.state).plan_revoke(name)?;
        writes.store(SettingsChange::ApiTokens(next.clone()))?;
        lock(&self.state).commit_tokens(next);
        Ok(())
    }

    /// Whether `text` is a token; a match notes the use at `now` in RAM only.
    pub fn check_token(&self, text: &str, now: u32) -> bool {
        lock(&self.state).check_token(text, now)
    }

    /// [`AuthCell::check_token`] that also says what the token may do.
    pub fn token_scope(&self, text: &str, now: u32) -> Option<Scope> {
        lock(&self.state).token_scope(text, now)
    }

    /// The tokens to store when web mode ends, if a use was noted since they were last stored.
    pub fn take_unsaved(&self) -> Option<Tokens> {
        lock(&self.state).take_unsaved()
    }
}

#[cfg(test)]
mod tests;
