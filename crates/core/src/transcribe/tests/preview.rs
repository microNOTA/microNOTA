// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The preview of a transcript: wrapping by the caller's measure, the ellipsis, long words.

use proptest::prelude::*;

use crate::transcribe::preview::{preview, ELLIPSIS};

/// Every character is 6 px wide, so a width of 6 n fits n characters.
fn fixed(text: &str) -> i32 {
    text.chars().count() as i32 * 6
}

/// A proportional font: narrow `i l., ' ' !`, wide `m w M W`, the ellipsis wider than a letter.
fn proportional(text: &str) -> i32 {
    text.chars()
        .map(|c| match c {
            'i' | 'l' | '.' | ',' | ' ' | '!' | '\'' => 3,
            'm' | 'w' | 'M' | 'W' => 9,
            ELLIPSIS => 8,
            _ => 6,
        })
        .sum()
}

/// `count` lines of `chars` characters of the fixed-width font.
fn lines(text: &str, count: usize, chars: i32) -> Vec<String> {
    preview(text, count, chars * 6, fixed)
}

#[test]
fn a_short_text_is_one_line_without_an_ellipsis() {
    assert_eq!(lines("Hello world", 3, 30), ["Hello world"]);
}

#[test]
fn words_move_to_the_next_line_when_they_do_not_fit() {
    assert_eq!(
        lines("one two three four five", 3, 9),
        ["one two", "three", "four five"]
    );
}

#[test]
fn a_text_that_fits_exactly_gets_no_ellipsis() {
    assert_eq!(lines("aaa bbb ccc", 2, 7), ["aaa bbb", "ccc"]);
    assert_eq!(
        lines("aaaaaaa bbbbbbb ccccccc", 3, 7),
        ["aaaaaaa", "bbbbbbb", "ccccccc"]
    );
}

#[test]
fn text_left_over_ends_the_last_line_with_an_ellipsis_that_fits() {
    assert_eq!(
        lines("aaaaaaa bbbbbbb ccccccc ddd", 3, 7),
        ["aaaaaaa", "bbbbbbb", "cccccc\u{2026}"]
    );
    assert_eq!(
        lines("one two three four five six", 2, 12),
        ["one two", "three four\u{2026}"]
    );
}

#[test]
fn the_ellipsis_takes_a_free_place_and_otherwise_a_letter() {
    assert_eq!(
        lines("one two three four", 1, 14),
        ["one two three\u{2026}"]
    );
    assert_eq!(lines("one two three four", 1, 13), ["one two thre\u{2026}"]);
}

#[test]
fn a_space_before_the_ellipsis_is_dropped() {
    assert_eq!(lines("abc d efg", 1, 5), ["abc\u{2026}"]);
}

#[test]
fn a_word_wider_than_a_line_is_broken_where_the_line_is_full() {
    assert_eq!(
        lines("abcdefghijklmnopqrstuvwxy z", 3, 10),
        ["abcdefghij", "klmnopqrst", "uvwxy z"]
    );
    let long = "x".repeat(50);
    assert_eq!(
        lines(&long, 3, 10),
        ["xxxxxxxxxx", "xxxxxxxxxx", "xxxxxxxxx\u{2026}"]
    );
}

#[test]
fn umlauts_count_as_one_character_and_are_never_cut_in_two() {
    assert_eq!(
        lines("Grüße aus Köln über Ärger", 2, 11),
        ["Grüße aus", "Köln über\u{2026}"]
    );
    assert_eq!(lines("ÄÖÜÄÖÜÄÖÜ", 2, 4), ["ÄÖÜÄ", "ÖÜÄ\u{2026}"]);
}

#[test]
fn blank_lines_between_paragraphs_flow_like_spaces() {
    assert_eq!(
        lines("One.\n\nTwo three.\r\n\r\n\tFour", 3, 30),
        ["One. Two three. Four"]
    );
}

#[test]
fn nothing_to_show_gives_no_line() {
    assert!(lines("", 3, 10).is_empty());
    assert!(lines("  \n\n \t", 3, 10).is_empty());
    assert!(lines("text", 0, 10).is_empty());
    assert!(
        preview("text", 3, 5, fixed).is_empty(),
        "less than one character"
    );
    assert!(preview("text", 3, 0, fixed).is_empty());
    assert!(preview("text", 3, -4, fixed).is_empty());
}

#[test]
fn a_line_that_has_room_for_the_ellipsis_alone_shows_it() {
    assert_eq!(lines("abc def", 1, 1), ["\u{2026}"]);
}

#[test]
fn a_font_where_the_ellipsis_is_wider_than_every_letter_is_measured_not_assumed() {
    assert_eq!(
        preview("mmmmm iiiii", 2, 40, proportional),
        ["mmmm", "m iiiii"]
    );
    assert_eq!(preview("wwww www", 1, 36, proportional), ["www\u{2026}"]);
    assert!(preview("abc def", 1, 6, proportional).is_empty());
}

fn words() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        (
            proptest::string::string_regex("[abcdilmwüÄ.,!]{1,14}").expect("regex"),
            prop_oneof![Just(" "), Just("  "), Just("\n"), Just("\n\n"), Just("\t")],
        ),
        0..30,
    )
    .prop_map(|parts| parts.into_iter().map(|(w, s)| format!("{w}{s}")).collect())
}

fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != ELLIPSIS)
        .collect()
}

proptest! {
    /// Lines fit, show the start of the text in order, and an ellipsis marks exactly the cut text.
    #[test]
    fn the_lines_fit_and_show_the_start_of_the_text(
        text in words(),
        count in 1usize..6,
        width in 30i32..200,
    ) {
        let got = preview(&text, count, width, proportional);
        let full = letters(&text);
        prop_assert!(got.len() <= count);
        prop_assert_eq!(got.is_empty(), full.is_empty());
        for line in &got {
            prop_assert!(proportional(line) <= width, "{line:?} is wider than {width}");
            prop_assert!(!line.is_empty() && line.trim() == line, "{line:?}");
        }
        let shown: String = got.iter().map(|line| letters(line)).collect();
        prop_assert!(full.starts_with(&shown));
        let cut = shown != full;
        prop_assert_eq!(got.last().is_some_and(|line| line.ends_with(ELLIPSIS)), cut);
        prop_assert_eq!(got.iter().filter(|line| line.contains(ELLIPSIS)).count(), usize::from(cut));
    }

    #[test]
    fn any_measure_ends_without_panic(
        text in ".{0,100}",
        count in 0usize..5,
        width in -5i32..100,
    ) {
        let got = preview(&text, count, width, fixed);
        prop_assert!(got.len() <= count);
    }
}
