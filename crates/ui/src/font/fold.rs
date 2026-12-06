// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fold table: a character a face does not draw is first
//! replaced by a close ASCII one (`é` → `e`, `’` → `'`, a no-break space → a space) and only then
//! by `?`. [`Table::glyph_or_fallback`](super::Table::glyph_or_fallback) applies it, so measuring
//! and drawing see the same character and a folded line wraps as it draws.
//!
//! Only one-to-one folds are listed (`æ`, `œ`, `þ` have none and draw as `?`); every character the
//! `text` glyph set of `tools/fontgen.py` draws (`äöüÄÖÜß`, the quotes, dashes, `€`, `°`) is left
//! out, a face's own glyph wins. Latin-1 and Latin Extended-A letters fold to their base letter.

/// The ASCII character close to `c`, if the table has one; never for an ASCII character.
pub fn fold(c: char) -> Option<char> {
    FOLDS
        .binary_search_by_key(&c, |(from, _)| *from)
        .ok()
        .map(|i| FOLDS[i].1)
}

/// Sorted by the first character (a test keeps it so).
const FOLDS: &[(char, char)] = &[
    ('\u{a0}', ' '),
    ('\u{a1}', '!'),
    ('\u{b4}', '\''),
    ('\u{b5}', 'u'),
    ('\u{bf}', '?'),
    ('\u{c0}', 'A'),
    ('\u{c1}', 'A'),
    ('\u{c2}', 'A'),
    ('\u{c3}', 'A'),
    ('\u{c5}', 'A'),
    ('\u{c7}', 'C'),
    ('\u{c8}', 'E'),
    ('\u{c9}', 'E'),
    ('\u{ca}', 'E'),
    ('\u{cb}', 'E'),
    ('\u{cc}', 'I'),
    ('\u{cd}', 'I'),
    ('\u{ce}', 'I'),
    ('\u{cf}', 'I'),
    ('\u{d0}', 'D'),
    ('\u{d1}', 'N'),
    ('\u{d2}', 'O'),
    ('\u{d3}', 'O'),
    ('\u{d4}', 'O'),
    ('\u{d5}', 'O'),
    ('\u{d7}', 'x'),
    ('\u{d8}', 'O'),
    ('\u{d9}', 'U'),
    ('\u{da}', 'U'),
    ('\u{db}', 'U'),
    ('\u{dd}', 'Y'),
    ('\u{e0}', 'a'),
    ('\u{e1}', 'a'),
    ('\u{e2}', 'a'),
    ('\u{e3}', 'a'),
    ('\u{e5}', 'a'),
    ('\u{e7}', 'c'),
    ('\u{e8}', 'e'),
    ('\u{e9}', 'e'),
    ('\u{ea}', 'e'),
    ('\u{eb}', 'e'),
    ('\u{ec}', 'i'),
    ('\u{ed}', 'i'),
    ('\u{ee}', 'i'),
    ('\u{ef}', 'i'),
    ('\u{f0}', 'd'),
    ('\u{f1}', 'n'),
    ('\u{f2}', 'o'),
    ('\u{f3}', 'o'),
    ('\u{f4}', 'o'),
    ('\u{f5}', 'o'),
    ('\u{f7}', '/'),
    ('\u{f8}', 'o'),
    ('\u{f9}', 'u'),
    ('\u{fa}', 'u'),
    ('\u{fb}', 'u'),
    ('\u{fd}', 'y'),
    ('\u{ff}', 'y'),
    ('\u{100}', 'A'),
    ('\u{101}', 'a'),
    ('\u{102}', 'A'),
    ('\u{103}', 'a'),
    ('\u{104}', 'A'),
    ('\u{105}', 'a'),
    ('\u{106}', 'C'),
    ('\u{107}', 'c'),
    ('\u{108}', 'C'),
    ('\u{109}', 'c'),
    ('\u{10a}', 'C'),
    ('\u{10b}', 'c'),
    ('\u{10c}', 'C'),
    ('\u{10d}', 'c'),
    ('\u{10e}', 'D'),
    ('\u{10f}', 'd'),
    ('\u{110}', 'D'),
    ('\u{111}', 'd'),
    ('\u{112}', 'E'),
    ('\u{113}', 'e'),
    ('\u{114}', 'E'),
    ('\u{115}', 'e'),
    ('\u{116}', 'E'),
    ('\u{117}', 'e'),
    ('\u{118}', 'E'),
    ('\u{119}', 'e'),
    ('\u{11a}', 'E'),
    ('\u{11b}', 'e'),
    ('\u{11c}', 'G'),
    ('\u{11d}', 'g'),
    ('\u{11e}', 'G'),
    ('\u{11f}', 'g'),
    ('\u{120}', 'G'),
    ('\u{121}', 'g'),
    ('\u{122}', 'G'),
    ('\u{123}', 'g'),
    ('\u{124}', 'H'),
    ('\u{125}', 'h'),
    ('\u{126}', 'H'),
    ('\u{127}', 'h'),
    ('\u{128}', 'I'),
    ('\u{129}', 'i'),
    ('\u{12a}', 'I'),
    ('\u{12b}', 'i'),
    ('\u{12c}', 'I'),
    ('\u{12d}', 'i'),
    ('\u{12e}', 'I'),
    ('\u{12f}', 'i'),
    ('\u{130}', 'I'),
    ('\u{131}', 'i'),
    ('\u{134}', 'J'),
    ('\u{135}', 'j'),
    ('\u{136}', 'K'),
    ('\u{137}', 'k'),
    ('\u{139}', 'L'),
    ('\u{13a}', 'l'),
    ('\u{13b}', 'L'),
    ('\u{13c}', 'l'),
    ('\u{13d}', 'L'),
    ('\u{13e}', 'l'),
    ('\u{141}', 'L'),
    ('\u{142}', 'l'),
    ('\u{143}', 'N'),
    ('\u{144}', 'n'),
    ('\u{145}', 'N'),
    ('\u{146}', 'n'),
    ('\u{147}', 'N'),
    ('\u{148}', 'n'),
    ('\u{14c}', 'O'),
    ('\u{14d}', 'o'),
    ('\u{14e}', 'O'),
    ('\u{14f}', 'o'),
    ('\u{150}', 'O'),
    ('\u{151}', 'o'),
    ('\u{154}', 'R'),
    ('\u{155}', 'r'),
    ('\u{156}', 'R'),
    ('\u{157}', 'r'),
    ('\u{158}', 'R'),
    ('\u{159}', 'r'),
    ('\u{15a}', 'S'),
    ('\u{15b}', 's'),
    ('\u{15c}', 'S'),
    ('\u{15d}', 's'),
    ('\u{15e}', 'S'),
    ('\u{15f}', 's'),
    ('\u{160}', 'S'),
    ('\u{161}', 's'),
    ('\u{162}', 'T'),
    ('\u{163}', 't'),
    ('\u{164}', 'T'),
    ('\u{165}', 't'),
    ('\u{168}', 'U'),
    ('\u{169}', 'u'),
    ('\u{16a}', 'U'),
    ('\u{16b}', 'u'),
    ('\u{16c}', 'U'),
    ('\u{16d}', 'u'),
    ('\u{16e}', 'U'),
    ('\u{16f}', 'u'),
    ('\u{170}', 'U'),
    ('\u{171}', 'u'),
    ('\u{172}', 'U'),
    ('\u{173}', 'u'),
    ('\u{174}', 'W'),
    ('\u{175}', 'w'),
    ('\u{176}', 'Y'),
    ('\u{177}', 'y'),
    ('\u{178}', 'Y'),
    ('\u{179}', 'Z'),
    ('\u{17a}', 'z'),
    ('\u{17b}', 'Z'),
    ('\u{17c}', 'z'),
    ('\u{17d}', 'Z'),
    ('\u{17e}', 'z'),
    ('\u{2bc}', '\''),
    ('\u{2002}', ' '),
    ('\u{2003}', ' '),
    ('\u{2009}', ' '),
    ('\u{2010}', '-'),
    ('\u{2011}', '-'),
    ('\u{2012}', '-'),
    ('\u{2015}', '-'),
    ('\u{201b}', '\''),
    ('\u{201f}', '"'),
    ('\u{2022}', '*'),
    ('\u{202f}', ' '),
    ('\u{2032}', '\''),
    ('\u{2033}', '"'),
    ('\u{2039}', '<'),
    ('\u{203a}', '>'),
    ('\u{2212}', '-'),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_without_duplicates_and_folds_to_printable_ascii() {
        assert!(FOLDS.windows(2).all(|w| w[0].0 < w[1].0));
        for (from, to) in FOLDS {
            assert!(!from.is_ascii(), "{from:?}");
            assert!(to.is_ascii_graphic() || *to == ' ', "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn the_listed_examples_fold() {
        assert_eq!(fold('\u{e9}'), Some('e'));
        assert_eq!(fold('\u{c9}'), Some('E'));
        assert_eq!(fold('\u{f1}'), Some('n'));
        assert_eq!(fold('\u{142}'), Some('l'));
        assert_eq!(fold('\u{a0}'), Some(' '));
        assert_eq!(fold('\u{2212}'), Some('-'));
        assert_eq!(fold('\u{2022}'), Some('*'));
    }

    #[test]
    fn what_the_text_faces_draw_is_not_folded() {
        for c in "äöüÄÖÜß‘’‚“”„«»–—€°".chars() {
            assert_eq!(fold(c), None, "{c:?}");
        }
        assert_eq!(fold('a'), None);
        assert_eq!(fold('\u{1f600}'), None);
        assert_eq!(fold('\u{e6}'), None);
    }
}
