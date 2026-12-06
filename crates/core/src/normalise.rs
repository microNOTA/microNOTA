// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one name normaliser.
//!
//! Projects and tags are matched by [`key`], never by comparing the spelled names: case, accents,
//! runs of spaces, `-` and `_` do not make a name a different one (`Küche-Umbau` is `kuche umbau`).

/// The match key of a project or tag name: lowercase, Latin accents folded by one table (Latin-1
/// and Latin Extended-A), every run of whitespace, `-` and `_` one space, no space at either end.
/// Characters outside those blocks (Greek, Cyrillic, CJK, emoji) are kept, only lowercased.
pub fn key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut gap = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_whitespace() || c == '-' || c == '_' {
            gap = !out.is_empty();
            continue;
        }
        let folded = fold(c);
        if folded.is_empty() {
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        out.push_str(folded.as_str());
    }
    out
}

/// A 64-bit number of the match key of `name`, the same on every run and device: a set of names
/// that must not hold a name twice can hold this instead of the keys, one number each and no small
/// block of memory per name. Two different keys that share a number are taken for
/// one name: with 64 bits and at most 300 names that is a chance below one in 10^14.
pub fn key_hash(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key(name).hash(&mut hasher);
    hasher.finish()
}

/// A folded character: at most two letters (`ß` is `ss`), or nothing for a combining mark.
struct Folded {
    text: [u8; 4],
    len: usize,
}

impl Folded {
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.text[..self.len]).unwrap_or_default()
    }
}

fn fold(c: char) -> Folded {
    let mut folded = Folded {
        text: [0; 4],
        len: 0,
    };
    match fold_table(c) {
        Some(letters) => {
            folded.text[..letters.len()].copy_from_slice(letters.as_bytes());
            folded.len = letters.len();
        }
        None if ('\u{300}'..='\u{36f}').contains(&c) => {}
        None => folded.len = c.encode_utf8(&mut folded.text).len(),
    }
    folded
}

/// The lowercase letters of Latin-1 Supplement and Latin Extended-A as plain ASCII.
fn fold_table(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĳ' => "ij",
        'ĵ' => "j",
        'ķ' | 'ĸ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' | 'ŋ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ſ' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' => "t",
        'þ' => "th",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_examples_of_the_spec_fold_alike() {
        assert_eq!(key("Küche-Umbau"), "kuche umbau");
        assert_eq!(key("Straße"), "strasse");
        assert_eq!(key("Küche Umbau"), key("kuche_umbau"));
        assert_eq!(key("KÜCHE   UMBAU"), key("Küche-Umbau"));
    }

    #[test]
    fn german_french_and_nordic_names_fold_to_ascii() {
        for (name, expected) in [
            ("Ärger", "arger"),
            ("Öffnungszeiten", "offnungszeiten"),
            ("Übung", "ubung"),
            ("Café", "cafe"),
            ("Crème brûlée", "creme brulee"),
            ("Mañana", "manana"),
            ("Åre", "are"),
            ("Ærø", "aero"),
            ("Œuvre", "oeuvre"),
            ("Łódź", "lodz"),
            ("Dvořák", "dvorak"),
            ("Þór", "thor"),
            ("Škoda", "skoda"),
            ("İstanbul", "istanbul"),
        ] {
            assert_eq!(key(name), expected, "{name}");
        }
    }

    #[test]
    fn runs_of_separators_become_one_space_and_the_ends_are_trimmed() {
        assert_eq!(key("  Haus -- Garten  "), "haus garten");
        assert_eq!(key("a_-_ b"), "a b");
        assert_eq!(key("a\t\u{a0}b"), "a b");
        assert_eq!(key("-_ -"), "");
        assert_eq!(key(""), "");
        assert_eq!(key("_Work"), "work");
    }

    #[test]
    fn a_decomposed_accent_equals_the_composed_one() {
        assert_eq!(key("Ku\u{308}che"), key("Küche"));
        assert_eq!(key("Cafe\u{301}"), "cafe");
    }

    #[test]
    fn characters_outside_the_table_are_kept_and_lowercased() {
        assert_eq!(key("Работа"), "работа");
        assert_eq!(key("買い物"), "買い物");
        assert_eq!(key("Q3 plan!"), "q3 plan!");
    }

    #[test]
    fn every_letter_of_latin_1_and_extended_a_ends_up_plain() {
        for code in 0xC0..=0x17F_u32 {
            let c = char::from_u32(code).unwrap();
            if c == '\u{d7}' || c == '\u{f7}' {
                continue;
            }
            let folded = key(&c.to_string());
            assert!(
                !folded.is_empty() && folded.is_ascii(),
                "U+{code:04X} {c} -> {folded:?}"
            );
        }
    }

    #[test]
    fn the_key_of_a_key_is_itself() {
        for name in ["Küche-Umbau", "Straße", "  a__b ", "ŉ", "Ǆ", "ĲĲ"] {
            let once = key(name);
            assert_eq!(key(&once), once, "{name}");
        }
    }
}
