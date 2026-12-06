// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The address the browser ended on, pasted into the page when the step from the forwarding page to the device did not
//! happen: [`pasted`] reads the `state` and the `code` (or the provider's `error`) from it. The address itself is not
//! checked beyond its query: the device accepts only a state it made, and the state carries the way back.

use super::super::signin::Back;
use crate::params::K_CONN_SECRET_MAX;
use crate::settings::Secret;
use crate::text::pct;

/// The longest pasted address the page reads (a code, a state and a few more parameters fit in a third of it).
pub const PASTE_MAX: usize = 2048;
/// The longest `state`: the 22 characters, a dot and a `.local` name or an address, with room.
const STATE_MAX: usize = 128;
/// The longest `error` word before it is cut for safety by the classifier.
const ERROR_MAX: usize = 128;

/// What was found in a pasted address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasted {
    pub state: String,
    pub back: Back,
}

/// Why an address is not one a sign-in came back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteError {
    /// Empty, or longer than [`PASTE_MAX`].
    Size,
    /// No query, a parameter that is not percent-coded text, or one named twice.
    Query,
    /// No `state`, or one that is too long.
    State,
    /// Neither a `code` nor an `error`, or both, or one that is empty or too long.
    Answer,
}

/// The `state` and `code` or `error` of a pasted address: `https://…/connect/?code=…&state=…`, the same with `http://` and
/// the device's name, or just the query (with or without its `?`). Everything from a `#` on is dropped; a `+` is a plus.
pub fn pasted(text: &str) -> Result<Pasted, PasteError> {
    let text = text.trim();
    if text.is_empty() || text.len() > PASTE_MAX {
        return Err(PasteError::Size);
    }
    let text = text.split('#').next().unwrap_or("");
    let query = match text.split_once('?') {
        Some((_, query)) => query,
        None if text.contains('=') => text,
        None => return Err(PasteError::Query),
    };
    let (mut state, mut code, mut error) = (None, None, None);
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let slot = match name {
            "state" => &mut state,
            "code" => &mut code,
            "error" => &mut error,
            _ => continue,
        };
        let max = match name {
            "code" => K_CONN_SECRET_MAX,
            "state" => STATE_MAX,
            _ => ERROR_MAX,
        };
        let value = pct::decode(value, max).map_err(|_| PasteError::Query)?;
        if slot.replace(value).is_some() {
            return Err(PasteError::Query);
        }
    }
    let state = state
        .filter(|state| !state.is_empty())
        .ok_or(PasteError::State)?;
    let back = match (code, error) {
        (Some(code), None) if !code.is_empty() => Back::Code(Secret::new(code)),
        (None, Some(error)) if !error.is_empty() => Back::Error(error),
        _ => return Err(PasteError::Answer),
    };
    Ok(Pasted { state, back })
}
