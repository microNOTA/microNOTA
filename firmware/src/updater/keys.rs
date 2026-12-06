// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The key digests B trusts, built in: the same `trusted_keys.rs` that `build.rs` writes for A (project, backup
//! and, with `dev-console` only, the development key). `settings::Store::trusted` builds the check's list from them.

mod generated {
    include!(concat!(env!("OUT_DIR"), "/trusted_keys.rs"));
}

pub use generated::BUILT_IN;
