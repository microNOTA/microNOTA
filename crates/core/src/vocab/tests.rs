// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn add(list: &Vocabulary, word: &str) -> Result<Vocabulary, VocabRefused> {
    list.edited(&VocabEdit::Add(word.to_string()))
}

fn of(words: &[&str]) -> Vocabulary {
    words.iter().fold(Vocabulary::new(), |list, w| {
        add(&list, w).expect("a word that fits")
    })
}

#[test]
fn a_word_is_trimmed_and_appended() {
    let list = add(&of(&["Nota"]), "  Graz \n").unwrap();
    assert_eq!(list.words(), ["Nota", "Graz"]);
}

#[test]
fn names_with_spaces_and_accents_are_words() {
    let list = of(&["Mary Jane", "Müller", "Łódź"]);
    assert_eq!(list.len(), 3);
}

#[test]
fn an_empty_word_is_refused() {
    assert_eq!(add(&Vocabulary::new(), " \t "), Err(VocabRefused::Empty));
}

#[test]
fn a_word_of_the_longest_length_fits_and_one_more_does_not() {
    let fits = "ä".repeat(P_VOCAB_WORD_MAX);
    assert!(add(&Vocabulary::new(), &fits).is_ok());
    let long = "ä".repeat(P_VOCAB_WORD_MAX + 1);
    assert_eq!(add(&Vocabulary::new(), &long), Err(VocabRefused::TooLong));
}

#[test]
fn the_count_limit_is_the_parameter() {
    let mut list = Vocabulary::new();
    for n in 0..P_VOCAB_MAX {
        list = add(&list, &format!("w{n}")).unwrap();
    }
    assert_eq!(add(&list, "one more"), Err(VocabRefused::TooMany));
    assert_eq!(list.len(), P_VOCAB_MAX);
}

#[test]
fn the_stored_bytes_are_bounded_too() {
    // 30 words of 32 four-byte characters would be 3 870 bytes: the byte limit stops first.
    let mut list = Vocabulary::new();
    let mut refused = None;
    for n in 0..P_VOCAB_MAX {
        let word = format!("{n:02}{}", "𝔄".repeat(P_VOCAB_WORD_MAX - 2));
        match add(&list, &word) {
            Ok(next) => list = next,
            Err(why) => {
                refused = Some(why);
                break;
            }
        }
    }
    assert_eq!(refused, Some(VocabRefused::TooMany));
    assert!(list.stored().len() <= K_VOCAB_BYTES);
    assert!(list.len() < P_VOCAB_MAX);
}

#[test]
fn control_and_separator_characters_are_unprintable() {
    for bad in [
        "a\nb",
        "a\tb",
        "a\u{0}b",
        "a\u{7f}b",
        "a\u{2028}b",
        "a\u{2029}b",
        "\u{feff}a",
        "a\u{85}b",
    ] {
        assert_eq!(
            add(&Vocabulary::new(), bad),
            Err(VocabRefused::Unprintable),
            "{bad:?}"
        );
    }
}

#[test]
fn a_duplicate_apart_from_case_is_refused() {
    let list = of(&["Nota", "ÄRGER"]);
    assert_eq!(add(&list, "nota"), Err(VocabRefused::Duplicate));
    assert_eq!(add(&list, " NOTA "), Err(VocabRefused::Duplicate));
    assert_eq!(add(&list, "ärger"), Err(VocabRefused::Duplicate));
    assert!(add(&list, "Nota 2").is_ok());
}

#[test]
fn a_refused_edit_changes_nothing() {
    let list = of(&["Nota"]);
    assert!(add(&list, "nota").is_err());
    assert_eq!(list.words(), ["Nota"]);
}

#[test]
fn remove_takes_the_word_apart_from_case_and_keeps_the_order() {
    let list = of(&["a", "B", "c"]);
    let next = list.edited(&VocabEdit::Remove("b".into())).unwrap();
    assert_eq!(next.words(), ["a", "c"]);
    assert_eq!(
        list.edited(&VocabEdit::Remove("zzz".into())),
        Err(VocabRefused::Missing)
    );
}

#[test]
fn stored_text_round_trips_and_an_empty_list_is_the_empty_text() {
    let list = of(&["Mary Jane", "Müller", "Nota"]);
    assert_eq!(list.stored(), "Mary Jane\nMüller\nNota");
    assert_eq!(Vocabulary::from_stored(&list.stored()), list);
    assert_eq!(Vocabulary::new().stored(), "");
    assert!(Vocabulary::from_stored("").is_empty());
}

#[test]
fn damaged_stored_text_reads_as_less() {
    let list = Vocabulary::from_stored("a\n\nA\n b \nc\n\u{0}x\n");
    assert_eq!(list.words(), ["a", "b", "c"]);
    let many: String = (0..P_VOCAB_MAX + 10).map(|n| format!("w{n}\n")).collect();
    assert_eq!(Vocabulary::from_stored(&many).len(), P_VOCAB_MAX);
    let big = "x".repeat(K_VOCAB_BYTES * 2);
    assert!(Vocabulary::from_stored(&big).is_empty());
}

#[test]
fn debug_names_no_word() {
    let list = of(&["Secret Name"]);
    let shown = format!("{list:?} {:?}", VocabEdit::Add("Secret Name".into()));
    assert!(!shown.contains("Secret"), "{shown}");
    assert!(shown.contains("1 words"));
}
