// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Signing in to Google and Microsoft, the device's half (pure, no I/O): PKCE, the state of one Connect, the sign-in
//! address, the token requests and what the token endpoint answers.
//!
//! * [`Pkce`]: the verifier (`K_SIGN_VERIFIER` random bytes, never printed, zeroed on drop) and its S256 challenge.
//! * [`SignState`], [`Connect`], [`Started`], [`Accepted`]: [`SignState::begin`] makes the state (`K_SIGN_STATE` random
//!   bytes, `.`, the address the browser is sent back to: [`back_address`]) and the verifier and keeps them in RAM;
//!   [`SignState::take`] gives them back once, for the state that was made and not after `P_SIGN_WAIT`. Randomness is the
//!   caller's `FnMut() -> u64`, the time its `Millis`.
//! * [`authorize_url`], [`Authorize`], [`Scopes`], [`FORWARDING_PAGE`]: the address of the provider's sign-in.
//! * [`redeem_request`], [`refresh_request`], [`Client`]: the token endpoint's requests as [`Request`](super::conv::Request)s
//!   whose secrets are [`Piece::Secret`](super::conv::Piece)s.
//! * [`TokenReader`] collects the answer; [`TokenAnswer`] classifies it (`Ok` with [`Granted`], `Consent`, `Admin`,
//!   `InvalidClient`, `InvalidGrant`, `Other` with the provider's [`ErrorWord`]); [`TokenAnswer::of_error`] does the same for
//!   the `error` the browser brings back; [`label_from_id_token`] reads the account's label.
//! * [`Signing`], [`Tokens`], [`Registration`], [`Redeemed`], [`Revoke`]: the `tx` thread's calls: the code redeemed, the access token
//!   renewed (a renewed refresh token kept for the application), Google's take-back.
//! * [`pasted`], [`Pasted`]: the `state` and the `code` or `error` read from the address a user pastes into the page.

mod answer;
mod call;
mod paste;
mod pkce;
mod state;
mod token;
mod url;

#[cfg(test)]
mod tests;

pub use answer::{label_from_id_token, ErrorWord, Grant, Granted, TokenAnswer, TokenReader};
pub use call::{unwrapped, wrapped, Redeemed, Registration, Revoke, Signing, Tokens};
pub use paste::{pasted, PasteError, Pasted, PASTE_MAX};
pub use pkce::Pkce;
pub use state::{back_address, Accepted, BeginError, Connect, SignState, Started, StateError};
pub use token::{redeem_request, refresh_request, revoke_request, Client, TokenError};
pub use url::{authorize_url, Authorize, Scopes, UrlError, DEFAULT_TENANT, FORWARDING_PAGE};
