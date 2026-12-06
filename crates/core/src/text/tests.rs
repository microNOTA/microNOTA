// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::clip_words;
use crate::params::P_ORG_TITLE_MAX;

const ELLIPSIS: char = '\u{2026}';

fn clipped(s: &str) -> String {
    clip_words(s, P_ORG_TITLE_MAX)
}

#[test]
fn a_text_that_fits_stays_as_it_is() {
    assert_eq!(clipped("Plan the week"), "Plan the week");
    let exact = "word ".repeat(8);
    let exact = exact.trim_end();
    assert_eq!(exact.chars().count(), P_ORG_TITLE_MAX - 1);
    assert_eq!(clipped(exact), exact);
    let full = format!("{exact}!");
    assert_eq!(full.chars().count(), P_ORG_TITLE_MAX);
    assert_eq!(clipped(&full), full);
    assert_eq!(clip_words("", 5), "");
}

#[test]
fn the_two_titles_of_the_field_report_end_at_a_word() {
    // The card holds them cut mid-word at 40, "…Weboberfläch" and "…konsoli"
    assert_eq!(
        clipped("Verarbeitungsstatus auf der Weboberfläche anzeigen"),
        "Verarbeitungsstatus auf der\u{2026}"
    );
    assert_eq!(
        clipped("Lambert antworten und Unterlagen konsolidieren"),
        "Lambert antworten und Unterlagen\u{2026}"
    );
}

#[test]
fn a_title_of_52_characters_ends_at_a_word_with_an_ellipsis_within_the_limit() {
    let title = "Home Assistant Schalter und Flurlampe sauber anlegen";
    assert_eq!(title.chars().count(), 52);
    let shown = clipped(title);
    assert_eq!(shown, "Home Assistant Schalter und Flurlampe\u{2026}");
    assert!(shown.chars().count() <= P_ORG_TITLE_MAX);
    assert!(shown.ends_with(ELLIPSIS));
}

#[test]
fn a_single_word_of_52_characters_is_cut_inside_it() {
    let word = "a".repeat(52);
    let shown = clipped(&word);
    assert_eq!(
        shown,
        format!("{}{ELLIPSIS}", "a".repeat(P_ORG_TITLE_MAX - 1))
    );
}

#[test]
fn a_german_compound_is_cut_inside_it_where_no_boundary_is_near() {
    let compound = "Donaudampfschifffahrtsgesellschaftskapitänsmützenhersteller";
    let shown = clipped(compound);
    assert_eq!(shown.chars().count(), P_ORG_TITLE_MAX);
    assert!(shown.starts_with("Donaudampfschifffahrts"));
    assert!(shown.ends_with(ELLIPSIS));
    // a boundary in the first half only: the word is cut and not the title down to two letters
    let early = "Hi Donaudampfschifffahrtsgesellschaftskapitänsmütze";
    let shown = clipped(early);
    assert_eq!(shown.chars().count(), P_ORG_TITLE_MAX);
    assert!(shown.starts_with("Hi Donaudampf"), "{shown}");
}

#[test]
fn a_hyphen_and_a_slash_are_boundaries_and_stay_before_the_ellipsis() {
    assert_eq!(
        clipped("Instagram-Klon-Entwicklung-Planung-Tattoo-App-Neu"),
        "Instagram-Klon-Entwicklung-Planung-\u{2026}"
    );
    assert_eq!(
        clipped("Wohnung/Vermieter/Unterlagen/Nebenkosten/Abrechnung"),
        "Wohnung/Vermieter/Unterlagen/\u{2026}"
    );
}

#[test]
fn a_comma_before_the_cut_is_dropped_with_the_space() {
    assert_eq!(
        clip_words("Sprint review prep, dentist", 20),
        "Sprint review prep\u{2026}"
    );
    assert_eq!(
        clip_words("Dentist, check-in and more", 14),
        "Dentist\u{2026}"
    );
}

#[test]
fn spaces_before_the_cut_are_dropped_and_characters_are_counted_not_bytes() {
    assert_eq!(clip_words("aaaa  bbbbbbbb", 8), "aaaa\u{2026}");
    assert_eq!(clip_words("äöü äöü äöü äöü", 9), "äöü äöü\u{2026}");
}

#[test]
fn a_clipped_text_never_exceeds_the_limit_and_clipping_again_changes_nothing() {
    let samples = [
        "Kaffee kochen und danach die Wohnung aufräumen und lüften",
        "Tattoo-Planungs-App für den Instagram-Klon von Anna",
        "ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ ÄÖÜ",
        "    leading spaces and a long tail that does not fit in forty",
        "/////////////////////////////////////////////////////////",
    ];
    for max in [0, 1, 2, 5, 12, 24, 40] {
        for sample in samples {
            let once = clip_words(sample, max);
            assert!(once.chars().count() <= max, "{max}: {once:?}");
            assert_eq!(clip_words(&once, max), once, "{max}: {sample:?}");
        }
    }
}
