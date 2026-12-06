// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the journal: the codec, every operation, the fold and the property that
//! the fold of random operation sequences is the live agenda.

mod capacity;
mod codec;
mod day;
mod delete;
mod fixture;
mod golden;
mod image;
mod import;
mod links;
mod ops;
mod parse;
mod prop;
mod result;
mod series;
mod several;
mod source;
mod sub;
mod tombs;
mod zone;
