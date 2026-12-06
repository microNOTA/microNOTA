// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Prices group of the settings page: the
//! three prices in US dollars, what each is the price of and its reference, and the reset to the
//! reference prices. Server-rendered: every form works without a script. A refused save shows the
//! form again as typed with the reason (the page tells the bounds in its messages).
//!
//! `prices::{group, read, Typed, Refusal}` and `strings/prices.rs`.

use nota_core::usage::{parse_price, price_text, PriceError, PriceField, Prices};

use super::{form_error, strings};
use crate::html::Html;

/// The form as typed, for the page that shows a refused save again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typed<'a> {
    pub tx: &'a str,
    pub input: &'a str,
    pub output: &'a str,
}

impl Typed<'_> {
    pub fn of(&self, field: PriceField) -> &str {
        match field {
            PriceField::Transcription => self.tx,
            PriceField::Input => self.input,
            PriceField::Output => self.output,
        }
    }
}

/// A save the page refused: the first price that failed, with the form as typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal<'a> {
    pub typed: Typed<'a>,
    pub field: PriceField,
    pub reason: PriceError,
}

/// Reads the three prices of a form; the first that fails is the refusal.
pub fn read<'a>(typed: Typed<'a>) -> Result<Prices, Refusal<'a>> {
    let price = |field| {
        parse_price(field, typed.of(field)).map_err(|reason| Refusal {
            typed,
            field,
            reason,
        })
    };
    Ok(Prices {
        tx: price(PriceField::Transcription)?,
        input: price(PriceField::Input)?,
        output: price(PriceField::Output)?,
    })
}

/// The group.
pub fn group(main: &mut Html, prices: &Prices, refusal: Option<Refusal<'_>>) {
    main.raw("<section class=\"card\" id=\"prices\"><h2>")
        .text(strings::PRICES_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::PRICES_NOTE)
        .raw("</p><p>")
        .text(if *prices == Prices::REFERENCE {
            strings::PRICES_REFERENCE_IS
        } else {
            strings::PRICES_CHANGED
        })
        .raw("</p><form method=\"post\" action=\"/settings/prices\" class=\"fields\">");
    if let Some(Refusal { field, reason, .. }) = refusal {
        form_error(main, &strings::prices_not_saved(field, reason));
    }
    for field in PriceField::ALL {
        let value = match refusal {
            Some(refusal) => refusal.typed.of(field).to_string(),
            None => price_text(field.of(prices)),
        };
        main.raw("<label for=\"")
            .text(strings::price_id(field))
            .raw("\">")
            .text(strings::price_label(field))
            .raw("</label><input id=\"")
            .text(strings::price_id(field))
            .raw("\" name=\"")
            .text(strings::price_field(field))
            .raw("\" class=\"price\" type=\"text\" inputmode=\"decimal\" maxlength=\"12\" required autocomplete=\"off\" spellcheck=\"false\" aria-describedby=\"")
            .text(strings::price_id(field))
            .raw("-hint\" value=\"")
            .text(&value)
            .raw("\"><p class=\"hint\" id=\"")
            .text(strings::price_id(field))
            .raw("-hint\">")
            .text(&strings::price_hint(field))
            .raw("</p>");
    }
    main.raw("<button type=\"submit\">")
        .text(strings::PRICES_SAVE)
        .raw("</button></form>");
    if *prices != Prices::REFERENCE {
        main.raw(
            "<form method=\"post\" action=\"/settings/prices/reset\"><button type=\"submit\">",
        )
        .text(strings::PRICES_RESET)
        .raw("</button></form>");
    }
    main.raw("</section>");
}
