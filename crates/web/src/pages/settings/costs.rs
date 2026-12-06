// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Data and costs section: the
//! export and import card, the link to the statistics and the prices.

use nota_core::usage::Prices;

use super::Refused;
use crate::html::Html;
use crate::pages::{data, prices, stats};

pub(super) fn section(main: &mut Html, prices: &Prices, refused: Option<Refused<'_>>) {
    data::card(main);
    stats::card(main);
    let refusal = match refused {
        Some(Refused::Prices(refusal)) => Some(refusal),
        _ => None,
    };
    prices::group(main, prices, refusal);
}
