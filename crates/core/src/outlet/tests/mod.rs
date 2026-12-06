// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the published format: the field table and the schema
//! files generated from it (`schema`), the checker of the schema subset they use (`validate`),
//! the rule that a format version only grows (`compat`) and the examples and the encoder's output
//! checked against the files (`conforms`).

mod compat;
mod conforms;
pub(in crate::outlet) mod schema;
pub(in crate::outlet) mod validate;
