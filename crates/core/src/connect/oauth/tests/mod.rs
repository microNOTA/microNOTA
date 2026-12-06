// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the sign-in.

mod answer;
mod paste;
mod pkce;
mod state;
mod token;
mod url;

/// A source of 64 random bits that counts up from `seed`: a different value at every draw.
pub(super) fn counting(seed: u64) -> impl FnMut() -> u64 {
    let mut n = seed;
    move || {
        n = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
        n
    }
}
