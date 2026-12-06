// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The turn-on's pending secret: the code once, the typed-back tail, the bar of the steps.

use super::{hex, test_secret};
use crate::cardcrypt::{bar_segments, CardFormat, Pending, Step, TAIL_SYMBOLS};

const CODE: &str = "000G-40R4-0M30-E209-185G-R38E-1W0";

#[test]
fn the_code_comes_once() {
    let mut pending = Pending::new(test_secret());
    assert_eq!(pending.take_code().as_deref(), Some(CODE));
    assert_eq!(pending.take_code(), None);
    assert_eq!(pending.take_code(), None);
}

#[test]
fn nothing_matches_before_the_code_was_shown() {
    let pending = Pending::new(test_secret());
    assert!(!pending.matches("R38E-1W0"));
    assert!(pending.confirm("R38E-1W0").is_err());
}

#[test]
fn the_tail_is_the_last_seven_symbols() {
    let mut pending = Pending::new(test_secret());
    pending.take_code();
    assert_eq!(TAIL_SYMBOLS, 7);
    for right in ["R38E1W0", "r38e-1w0", " R38E 1W0 ", "R38E-1w0\n"] {
        assert!(pending.matches(right), "{right:?}");
    }
    for wrong in [
        "",
        "1W0",
        "38E-1W0",
        "G-R38E-1W0",
        "R38E-1W1",
        "R38E-1W",
        "R38E-1W0!",
        "E209-185G",
        "0000000",
    ] {
        assert!(!pending.matches(wrong), "{wrong:?}");
    }
}

#[test]
fn a_wrong_tail_gives_the_pending_back_and_a_right_one_the_secret() {
    let mut pending = Pending::new(test_secret());
    pending.take_code();
    let Err(pending) = pending.confirm("R38E-1W1") else {
        panic!("a wrong tail passed");
    };
    let Ok(secret) = pending.confirm("R38E-1W0") else {
        panic!("a right tail was refused");
    };
    assert_eq!(secret, test_secret());
}

#[test]
fn the_pending_prints_nothing_of_the_secret() {
    let mut pending = Pending::new(test_secret());
    pending.take_code();
    let text = format!("{pending:?} {pending:#?}");
    for piece in [
        hex(test_secret().expose()),
        format!("{:?}", test_secret().expose()),
        "R38E".into(),
        "1W0".into(),
    ] {
        assert!(!text.contains(&piece), "{text}");
    }
}

#[test]
fn the_bar_only_goes_forward_and_never_fills() {
    for (kind, steps) in [
        (
            CardFormat::Encrypted,
            &[Step::Erase, Step::Header, Step::Format][..],
        ),
        (CardFormat::Plain, &[Step::Erase, Step::Format][..]),
    ] {
        let bars: Vec<u8> = steps.iter().map(|s| bar_segments(kind, *s)).collect();
        assert!(bars.windows(2).all(|w| w[0] <= w[1]), "{bars:?}");
        assert!(bars.iter().all(|b| (1..10).contains(b)), "{bars:?}");
    }
}
