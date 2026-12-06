// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The PKCE verifier and its S256 challenge (RFC 7636).

use std::fmt;

use crate::auth::hash::sha256;
use crate::auth::random_array;
use crate::params::K_SIGN_VERIFIER;
use crate::settings::Secret as Wrapped;
use crate::text::b64url;

/// One Connect's verifier: `K_SIGN_VERIFIER` random bytes as 43 base64url characters. It is kept in a wrapper that prints
/// nothing and is zeroed on drop, and leaves the device only in the token request; the browser sees [`Pkce::challenge`].
pub struct Pkce {
    verifier: Wrapped<String>,
}

impl Pkce {
    /// A new verifier from the caller's source of 64 random bits.
    pub fn new(random: &mut dyn FnMut() -> u64) -> Pkce {
        Pkce::from_bytes(random_array::<K_SIGN_VERIFIER>(random))
    }

    pub fn from_bytes(bytes: [u8; K_SIGN_VERIFIER]) -> Pkce {
        Pkce {
            verifier: Wrapped::new(b64url::encode(&bytes)),
        }
    }

    /// The verifier, for the token request and nowhere else.
    pub fn verifier(&self) -> &str {
        self.verifier.expose()
    }

    /// `base64url(sha256(verifier))`: the `code_challenge` for `code_challenge_method=S256`.
    pub fn challenge(&self) -> String {
        b64url::encode(&sha256(self.verifier().as_bytes()))
    }
}

impl fmt::Debug for Pkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pkce(***)")
    }
}
