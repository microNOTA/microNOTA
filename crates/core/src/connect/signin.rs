// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page and the application say to each other about a sign-in: [`Seeds`], the random
//! bits the page's worker draws for a Connect; [`Back`], what the browser brought back; [`Redeem`], the accepted code with
//! its verifier, for the redeem on the `tx` thread; [`SignView`] and [`SignRefusal`], what the Connections group shows
//! while a sign-in is under way or after it was refused.
//!
//! The values that are secrets (the seeds, the code, the verifier) print nothing and are zeroed on drop.

use std::fmt;

use super::oauth::{Connect, ErrorWord, Pkce, TokenAnswer};
use crate::params::{K_SIGN_STATE, K_SIGN_VERIFIER};
use crate::settings::Secret;

/// The random 64-bit words one Connect uses: the state's, then the verifier's.
const COUNT: usize = K_SIGN_STATE.div_ceil(8) + K_SIGN_VERIFIER.div_ceil(8);

/// The random bits a Connect is made of, drawn from the hardware generator by the page's worker and carried to the `app`
/// thread (which has no generator of its own). `Debug` prints nothing; the words are zeroed on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Seeds([u64; COUNT]);

impl Seeds {
    pub const COUNT: usize = COUNT;

    pub const fn new(words: [u64; COUNT]) -> Seeds {
        Seeds(words)
    }

    /// The identity of the connection this Connect makes, from the state's two words (public once the address is built).
    pub fn epoch(&self) -> super::Epoch {
        super::Epoch::drawn(self.0[0] ^ self.0[1].rotate_left(29))
    }

    /// A source for `SignState::begin`: the words in order. A Connect never asks for more than [`Seeds::COUNT`]
    /// (a test holds it to that); a source that ran dry would repeat the last word and the test would fail.
    pub fn source(&self) -> impl FnMut() -> u64 + '_ {
        let mut next = 0;
        move || {
            let word = self.0[next.min(COUNT - 1)];
            next += 1;
            word
        }
    }
}

impl Drop for Seeds {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

impl fmt::Debug for Seeds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Seeds(***)")
    }
}

/// What the browser brought back to the device: the code, or the provider's `error` word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Back {
    Code(Secret<String>),
    Error(String),
}

/// An accepted code and what the redeem needs with it. Not `Clone`: the verifier is used once.
pub struct Redeem {
    pub connect: Connect,
    pub code: Secret<String>,
    pub verifier: Pkce,
}

impl fmt::Debug for Redeem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Redeem({:?}, ***)", self.connect)
    }
}

/// Why a sign-in was refused, in the classes the page has words for ([`TokenAnswer`]'s, without the grant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignRefusal {
    /// The user said no, or consent is needed.
    Consent,
    /// An administrator's approval is needed.
    Admin,
    /// The provider does not know this client id (or the secret is wrong).
    InvalidClient,
    /// The code was not good any more.
    InvalidGrant,
    /// Another word of the provider's (cut to safe characters).
    Other(ErrorWord),
}

impl SignRefusal {
    /// The class of an answer; `None` for a grant.
    pub fn of(answer: &TokenAnswer) -> Option<SignRefusal> {
        Some(match answer {
            TokenAnswer::Ok(_) => return None,
            TokenAnswer::Consent => SignRefusal::Consent,
            TokenAnswer::Admin => SignRefusal::Admin,
            TokenAnswer::InvalidClient => SignRefusal::InvalidClient,
            TokenAnswer::InvalidGrant => SignRefusal::InvalidGrant,
            TokenAnswer::Other(word) => SignRefusal::Other(word.clone()),
        })
    }

    /// What the `error` the browser brought back means.
    pub fn of_error(word: &str) -> SignRefusal {
        SignRefusal::of(&TokenAnswer::of_error(word, None)).unwrap_or(SignRefusal::Consent)
    }
}

/// What the page shows of the sign-in under way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignView {
    /// Nothing is under way.
    Idle,
    /// The browser was sent to the provider and the device waits for it to come back.
    Waiting(Connect),
    /// The code was accepted; the device redeems it.
    Redeeming(Connect),
    /// The provider refused (the browser's `error`, or the token endpoint's answer).
    Refused { connect: Connect, why: SignRefusal },
}

impl SignView {
    pub fn connect(&self) -> Option<Connect> {
        match self {
            SignView::Idle => None,
            SignView::Waiting(connect)
            | SignView::Redeeming(connect)
            | SignView::Refused { connect, .. } => Some(*connect),
        }
    }
}
