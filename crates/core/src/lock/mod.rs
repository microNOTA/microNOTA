// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device lock: `input` turns button edges into pattern symbols and PIN digits; `policy` holds
//! the rules (refusals, the counter, waits, wipe, stored hashes), `setup` the flow of the `LOCK` row (options, the pattern and the PIN
//! twice, the current secret before a change).

pub mod input;
pub mod policy;
pub mod setup;
