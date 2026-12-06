// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake's password and tokens: the real [`AuthCell`] over the fake's own `change`,
//! with random bits from a counter so a test is repeatable. The hash uses [`FAKE_ITER`] rounds
//! (a debug build does the real count slowly); nothing here proves the real cost.
//!
//! The fake's `load_auth`, `auth_writes` and `take_unsaved_tokens`.

use std::sync::{Mutex, MutexGuard, PoisonError};

use nota_core::auth::{ApiToken, AuthError, PasswordHash, Scope, Tokens};
use nota_core::time::{Millis, UnixSecs};

use super::FakeBackend;
use crate::backend::{AuthCell, WebBackend, Writes};

/// The rounds of the fake's password hash.
pub const FAKE_ITER: u32 = 4;

#[derive(Debug, Default)]
pub(super) struct AuthFake {
    cell: AuthCell,
    seed: Mutex<u64>,
}

impl AuthFake {
    fn next_random(&self) -> u64 {
        let mut seed: MutexGuard<'_, u64> =
            self.seed.lock().unwrap_or_else(PoisonError::into_inner);
        *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

impl FakeBackend {
    fn with_writes<T>(&self, f: impl FnOnce(&mut Writes<'_>) -> T) -> T {
        let persist = |change| self.change(change);
        let mut random = || self.auth.next_random();
        f(&mut Writes {
            persist: &persist,
            random: &mut random,
        })
    }

    fn now_stamp(&self) -> u32 {
        self.state().clock.map_or(0, UnixSecs::to_stamp)
    }

    /// A device that booted with this password and these tokens set (web mode's start loads them).
    pub fn load_auth(&self, password: Option<PasswordHash>, tokens: Tokens) {
        self.auth.cell.load(password, tokens);
    }

    /// A device whose password could not be read when web mode started (the gate stays closed).
    pub fn load_auth_unreadable(&self) {
        self.auth.cell.load_unreadable();
    }

    /// Password and token writes the fake's `change` took.
    pub fn auth_writes(&self) -> u32 {
        self.state().auth_writes
    }

    /// The tokens to store at web mode's end (see [`AuthCell::take_unsaved`]).
    pub fn take_unsaved_tokens(&self) -> Option<Tokens> {
        self.auth.cell.take_unsaved()
    }

    pub(super) fn auth_password_set(&self) -> bool {
        self.auth.cell.password_set()
    }

    pub(super) fn auth_check_password(&self, password: &str) -> bool {
        self.auth.cell.check_password(password)
    }

    pub(super) fn auth_set_password(&self, password: &str) -> Result<(), AuthError> {
        self.with_writes(|w| self.auth.cell.set_password(password, FAKE_ITER, w))
    }

    pub(super) fn auth_remove_password(&self) -> Result<(), AuthError> {
        self.with_writes(|w| self.auth.cell.remove_password(w))
    }

    pub(super) fn auth_tokens(&self) -> Vec<ApiToken> {
        self.auth.cell.tokens()
    }

    pub(super) fn auth_add_token(&self, name: &str) -> Result<String, AuthError> {
        let now = self.now_stamp();
        self.with_writes(|w| self.auth.cell.add_token(name, now, w))
    }

    pub(super) fn auth_add_token_scoped(
        &self,
        name: &str,
        scope: Scope,
    ) -> Result<String, AuthError> {
        let now = self.now_stamp();
        self.with_writes(|w| self.auth.cell.add_token_scoped(name, now, scope, w))
    }

    pub(super) fn auth_revoke_token(&self, name: &str) -> Result<(), AuthError> {
        self.with_writes(|w| self.auth.cell.revoke_token(name, w))
    }

    pub(super) fn auth_unreadable(&self) -> bool {
        self.auth.cell.unreadable()
    }

    pub(super) fn auth_open_session(&self, now: Millis) -> String {
        let mut random = || self.auth.next_random();
        self.auth.cell.open_session(&mut random, now)
    }

    pub(super) fn auth_session_open(&self, cookie: &str) -> bool {
        self.auth.cell.session_open(cookie)
    }

    pub(super) fn auth_close_session(&self, cookie: &str) {
        self.auth.cell.close_session(cookie);
    }

    pub(super) fn auth_check_token(&self, text: &str) -> bool {
        let now = self.now_stamp();
        self.auth.cell.check_token(text, now)
    }

    pub(super) fn auth_token_scope(&self, text: &str) -> Option<Scope> {
        let now = self.now_stamp();
        self.auth.cell.token_scope(text, now)
    }
}
