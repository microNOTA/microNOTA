// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::params::{P_PRICE_IN, P_PRICE_OUT, P_PRICE_TX};

const TX: PriceField = PriceField::Transcription;
const IN: PriceField = PriceField::Input;

fn micro(n: u32) -> MicroUsd {
    MicroUsd::new(n)
}

#[test]
fn a_price_is_read_in_dollars_to_the_millionth() {
    for (text, expected) in [
        ("0.0045", 4_500),
        ("0.10", 100_000),
        (".5", 500_000),
        ("5.", 5_000_000),
        ("0.000001", 1),
        ("3", 3_000_000),
        ("  0.50 ", 500_000),
        ("0007.25", 7_250_000),
    ] {
        assert_eq!(parse_price(IN, text), Ok(micro(expected)), "{text:?}");
    }
}

#[test]
fn a_price_that_is_not_a_plain_number_is_refused_with_its_reason() {
    assert_eq!(parse_price(IN, ""), Err(PriceError::Empty));
    assert_eq!(parse_price(IN, "   "), Err(PriceError::Empty));
    for text in [
        "-1", "+1", "1e3", "0,10", "$0.10", "abc", ".", "1.2.3", "0.1 0", "٣",
    ] {
        assert_eq!(
            parse_price(IN, text),
            Err(PriceError::NotANumber),
            "{text:?}"
        );
    }
    assert_eq!(
        parse_price(IN, "0.0000001"),
        Err(PriceError::TooManyDecimals)
    );
    assert_eq!(parse_price(IN, "0.000000"), Err(PriceError::Zero));
    assert_eq!(parse_price(IN, "0"), Err(PriceError::Zero));
    assert_eq!(parse_price(IN, "000.0"), Err(PriceError::Zero));
}

#[test]
fn the_bounds_are_inclusive_and_per_field() {
    assert_eq!(parse_price(TX, "10"), Ok(PRICE_TX_MAX));
    assert_eq!(parse_price(TX, "10.00"), Ok(PRICE_TX_MAX));
    assert_eq!(
        parse_price(TX, "10.000001"),
        Err(PriceError::TooHigh { max: PRICE_TX_MAX })
    );
    assert_eq!(
        parse_price(TX, "11"),
        Err(PriceError::TooHigh { max: PRICE_TX_MAX })
    );
    // the same figure is fine for tokens
    assert_eq!(parse_price(IN, "11"), Ok(micro(11_000_000)));
    assert_eq!(parse_price(IN, "1000"), Ok(PRICE_TOKENS_MAX));
    assert_eq!(
        parse_price(PriceField::Output, "1000.000001"),
        Err(PriceError::TooHigh {
            max: PRICE_TOKENS_MAX
        })
    );
    // nothing overflows on the way
    for text in [
        "4294.967296",
        "99999999999999999999999",
        "18446744073709.551616",
    ] {
        assert_eq!(
            parse_price(IN, text),
            Err(PriceError::TooHigh {
                max: PRICE_TOKENS_MAX
            }),
            "{text}"
        );
    }
}

#[test]
fn the_bounds_fit_the_stored_word_and_hold_the_reference() {
    for field in PriceField::ALL {
        assert!(field.reference().get() <= field.max().get());
        assert!(field.reference().get() > 0);
    }
}

#[test]
fn a_price_shows_with_the_places_it_needs_and_reads_back() {
    for (value, text) in [
        (4_500, "0.0045"),
        (100_000, "0.10"),
        (500_000, "0.50"),
        (1, "0.000001"),
        (12_000_000, "12.00"),
        (1_234_560, "1.23456"),
        (PRICE_TOKENS_MAX.get(), "1000.00"),
    ] {
        assert_eq!(price_text(micro(value)), text);
        assert_eq!(parse_price(IN, text), Ok(micro(value)), "{text}");
    }
}

#[test]
fn the_messages_say_what_is_allowed() {
    assert!(PriceError::Empty.to_string().contains("0.0045"));
    assert!(PriceError::NotANumber.to_string().contains("decimal point"));
    assert!(PriceError::TooManyDecimals
        .to_string()
        .contains("6 decimal"));
    assert!(PriceError::Zero.to_string().contains("greater than 0"));
    let high = PriceError::TooHigh { max: PRICE_TX_MAX };
    assert!(high.to_string().contains("at most 10.00"), "{high}");
}

#[test]
fn absent_keys_are_the_reference_prices() {
    assert_eq!(StoredPrices::default().read(), Prices::REFERENCE);
    assert_eq!(Prices::REFERENCE.tx, P_PRICE_TX);
    assert_eq!(Prices::REFERENCE.input, P_PRICE_IN);
    assert_eq!(Prices::REFERENCE.output, P_PRICE_OUT);
}

#[test]
fn a_stored_price_is_used_and_each_key_stands_alone() {
    let stored = StoredPrices {
        tx: None,
        input: Some(200_000),
        output: None,
    };
    let prices = stored.read();
    assert_eq!(prices.input, micro(200_000));
    assert_eq!(prices.tx, P_PRICE_TX);
    assert_eq!(prices.output, P_PRICE_OUT);
}

#[test]
fn a_stored_price_outside_its_bounds_reads_as_the_reference() {
    let stored = StoredPrices {
        tx: Some(0),
        input: Some(PRICE_TOKENS_MAX.get() + 1),
        output: Some(u32::MAX),
    };
    assert_eq!(stored.read(), Prices::REFERENCE);
    let top = StoredPrices {
        tx: Some(PRICE_TX_MAX.get()),
        input: Some(PRICE_TOKENS_MAX.get()),
        output: Some(1),
    };
    assert_eq!(top.read().tx, PRICE_TX_MAX);
    assert_eq!(top.read().input, PRICE_TOKENS_MAX);
    assert_eq!(top.read().output, micro(1));
    // and a limit a later firmware lowers does not make an old figure count
    assert_eq!(
        StoredPrices {
            tx: Some(PRICE_TX_MAX.get() + 1),
            ..StoredPrices::default()
        }
        .read()
        .tx,
        P_PRICE_TX
    );
}

#[test]
fn a_price_equal_to_the_reference_is_stored_as_no_key() {
    assert_eq!(
        StoredPrices::of(&Prices::REFERENCE),
        StoredPrices::default()
    );
    let changed = Prices {
        tx: micro(6_000),
        input: P_PRICE_IN,
        output: micro(750_000),
    };
    let stored = StoredPrices::of(&changed);
    assert_eq!(
        stored,
        StoredPrices {
            tx: Some(6_000),
            input: None,
            output: Some(750_000)
        }
    );
    assert_eq!(stored.read(), changed);
}

#[test]
fn what_is_saved_is_what_is_read() {
    for prices in [
        Prices::REFERENCE,
        Prices {
            tx: micro(1),
            input: PRICE_TOKENS_MAX,
            output: micro(3),
        },
        Prices {
            tx: PRICE_TX_MAX,
            input: micro(100_001),
            output: P_PRICE_OUT,
        },
    ] {
        assert_eq!(StoredPrices::of(&prices).read(), prices);
    }
}
