// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The faces of the type scale as 1-bit bitmap tables.
//!
//! Every [`Face`] is a role (LABEL, BODY, …) backed by a generated [`Table`] in `tables/`
//! (`tools/fontgen.py`; never edited by hand). A table holds the line metrics, a dense glyph
//! index from `first` (printable ASCII) plus the few characters above it in `extra`, and the
//! bitmaps as rows of `ceil(w / 8)` bytes, bit 7 leftmost. Text is measured as the sum of the
//! advances plus the face's tracking between characters; a character the face lacks is first
//! folded to a close ASCII one ([`fold`]) and only then drawn and measured as `?`.

use std::borrow::Cow;

use nota_core::text::{kept, word_ends};

pub mod fold;
pub mod tables;

/// Marks that text was shortened (U+2026); in the `ascii` glyph set of every content face.
pub const ELLIPSIS: char = '\u{2026}';

/// Stands in for a character the face lacks; in every glyph set.
pub const FALLBACK: char = '?';

/// A role of the type scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// The pixel face of all chrome (uppercase labels, metadata, units).
    Label,
    /// Summary bullets and other running text.
    Body,
    /// List row titles.
    Row,
    /// Memo titles, dialog questions, toast messages.
    Title,
    /// Stat numbers and percentages.
    Number,
    /// The date on Home.
    Display,
    /// The date on Standby.
    DisplayXl,
    /// The recording timer, monospaced.
    Timer,
}

impl Face {
    pub const ALL: [Face; 8] = [
        Face::Label,
        Face::Body,
        Face::Row,
        Face::Title,
        Face::Number,
        Face::Display,
        Face::DisplayXl,
        Face::Timer,
    ];

    /// The generated table of the face.
    pub fn table(self) -> &'static Table {
        match self {
            Face::Label => &tables::label::LABEL,
            Face::Body => &tables::body::BODY,
            Face::Row => &tables::row::ROW,
            Face::Title => &tables::title::TITLE,
            Face::Number => &tables::number::NUMBER,
            Face::Display => &tables::display::DISPLAY,
            Face::DisplayXl => &tables::display_xl::DISPLAY_XL,
            Face::Timer => &tables::timer::TIMER,
        }
    }

    pub fn metrics(self) -> Metrics {
        self.table().metrics()
    }
}

/// The line metrics of a face, in pixels. A line box is `line_height` tall; glyphs are placed
/// from its top edge (`Glyph::bearing_y`), the baseline lies `ascent` below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub ascent: i32,
    pub descent: i32,
    pub line_height: i32,
    /// Added to the advance between two characters (negative for the display faces).
    pub tracking: i32,
}

/// One character of a table: the advance, the ink box relative to the pen at the top of the line
/// box, and where its rows start in the table's `bits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub advance: u8,
    pub bearing_x: i8,
    pub bearing_y: i8,
    pub w: u8,
    pub h: u8,
    pub offset: u32,
}

impl Glyph {
    /// A code in the dense index the face has no glyph for.
    pub const MISSING: Glyph = Glyph {
        advance: 0,
        bearing_x: 0,
        bearing_y: 0,
        w: 0,
        h: 0,
        offset: u32::MAX,
    };

    pub const fn new(
        advance: u8,
        bearing_x: i8,
        bearing_y: i8,
        w: u8,
        h: u8,
        offset: u32,
    ) -> Glyph {
        Glyph {
            advance,
            bearing_x,
            bearing_y,
            w,
            h,
            offset,
        }
    }

    pub const fn is_missing(&self) -> bool {
        self.offset == u32::MAX
    }

    /// Bytes per bitmap row.
    pub const fn stride(&self) -> usize {
        (self.w as usize).div_ceil(8)
    }
}

/// A generated face table (`tables/*.rs`).
#[derive(Debug)]
pub struct Table {
    pub ascent: i32,
    pub descent: i32,
    pub line_height: i32,
    pub tracking: i32,
    /// The code of `glyphs[0]`; the index is dense up to the last ASCII code of the set.
    pub first: u32,
    pub glyphs: &'static [Glyph],
    /// Characters above the dense index (the ellipsis, the middle dot), sorted by code.
    pub extra: &'static [(u32, Glyph)],
    pub bits: &'static [u8],
}

impl Table {
    pub const fn metrics(&self) -> Metrics {
        Metrics {
            ascent: self.ascent,
            descent: self.descent,
            line_height: self.line_height,
            tracking: self.tracking,
        }
    }

    /// The glyph of `c`, if the face has one.
    pub fn glyph(&self, c: char) -> Option<&Glyph> {
        let code = c as u32;
        if let Some(i) = code.checked_sub(self.first) {
            if let Some(glyph) = self.glyphs.get(i as usize) {
                return (!glyph.is_missing()).then_some(glyph);
            }
        }
        self.extra
            .binary_search_by_key(&code, |(code, _)| *code)
            .ok()
            .map(|i| &self.extra[i].1)
    }

    /// Whether the face has a glyph for `c`.
    pub fn has_glyph(&self, c: char) -> bool {
        self.glyph(c).is_some()
    }

    /// The glyph `c` is drawn with: its own, then the one of its fold (`é` → `e`),
    /// then the face's `?`. Every table has `?`; a table without it (a hand-edited
    /// one) would draw nothing.
    pub fn glyph_or_fallback(&self, c: char) -> &Glyph {
        self.glyph(c)
            .or_else(|| fold::fold(c).and_then(|folded| self.glyph(folded)))
            .or_else(|| self.glyph(FALLBACK))
            .unwrap_or(&Glyph::MISSING)
    }

    /// The bitmap rows of `glyph`, top to bottom, `glyph.stride()` bytes each, bit 7 leftmost.
    pub fn rows(&self, glyph: &Glyph) -> impl Iterator<Item = &[u8]> {
        let stride = glyph.stride();
        let start = glyph.offset as usize;
        let len = stride * glyph.h as usize;
        self.bits
            .get(start..start + len)
            .unwrap_or_default()
            .chunks(stride.max(1))
            .take(glyph.h as usize)
    }

    /// Whether the pixel `(x, y)` of `glyph`'s ink box is ink.
    pub fn pixel(&self, glyph: &Glyph, x: u8, y: u8) -> bool {
        if x >= glyph.w || y >= glyph.h {
            return false;
        }
        let index = glyph.offset as usize + y as usize * glyph.stride() + x as usize / 8;
        self.bits
            .get(index)
            .is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0)
    }

    /// The width of `text` in pixels: the advances plus the tracking between characters.
    pub fn measure(&self, text: &str) -> i32 {
        let mut width = 0;
        let mut count = 0;
        for c in text.chars() {
            width += i32::from(self.glyph_or_fallback(c).advance);
            count += 1;
        }
        width + self.tracking * (count - 1).max(0)
    }

    /// `text` if it measures at most `width`, else its longest prefix that, followed by an
    /// ellipsis, fits; cut at a `char` boundary. Nothing fits a
    /// width below the ellipsis itself: an empty string.
    pub fn fit<'a>(&self, text: &'a str, width: i32) -> Cow<'a, str> {
        if self.measure(text) <= width {
            return Cow::Borrowed(text);
        }
        let mut kept: Vec<(usize, char)> = text.char_indices().collect();
        loop {
            kept.pop();
            let prefix = kept.last().map_or(0, |(i, c)| i + c.len_utf8());
            let mut cut = String::with_capacity(prefix + ELLIPSIS.len_utf8());
            cut.push_str(&text[..prefix]);
            cut.push(ELLIPSIS);
            if self.measure(&cut) <= width {
                return Cow::Owned(cut);
            }
            if kept.is_empty() {
                return Cow::Owned(String::new());
            }
        }
    }
}

/// The width of `text` in `face`, in pixels.
pub fn measure(face: Face, text: &str) -> i32 {
    face.table().measure(text)
}

/// `text` shortened with an ellipsis so that it measures at most `width` in `face`.
pub fn fit(face: Face, text: &str, width: i32) -> Cow<'_, str> {
    face.table().fit(text, width)
}

/// A title shortened for a row: like [`fit`], but cut at a word.
pub fn fit_words(face: Face, text: &str, width: i32) -> Cow<'_, str> {
    let table = face.table();
    if table.measure(text) <= width {
        return Cow::Borrowed(text);
    }
    let mut cut = String::new();
    let at_word = word_ends(text)
        .rev()
        .map(|end| kept(text, end))
        .find(|prefix| {
            cut.clear();
            cut.push_str(prefix);
            cut.push(ELLIPSIS);
            !prefix.is_empty() && table.measure(&cut) <= width
        });
    match at_word {
        Some(prefix) if table.measure(prefix) * 2 >= width => Cow::Owned(cut),
        _ => table.fit(text, width),
    }
}

/// `text` broken at its spaces into at most `max_lines` lines that each measure at most `width`
/// in `face` (the memo detail's summary bullets). Words that do not fit on
/// the allowed lines are dropped and the last line ends in an ellipsis; a single word wider than
/// a line is cut with an ellipsis on its own. Empty text or no lines gives no line.
pub fn wrap(face: Face, text: &str, width: i32, max_lines: usize) -> Vec<String> {
    let table = face.table();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut lines: Vec<String> = Vec::new();
    let mut from = 0;
    while from < words.len() && lines.len() < max_lines {
        let last_line = lines.len() + 1 == max_lines;
        let mut to = from + 1;
        while to < words.len() && table.measure(&words[from..=to].join(&SPACE.to_string())) <= width
        {
            to += 1;
        }
        let line = if last_line {
            table
                .fit(&words[from..].join(&SPACE.to_string()), width)
                .into_owned()
        } else {
            table
                .fit(&words[from..to].join(&SPACE.to_string()), width)
                .into_owned()
        };
        lines.push(line);
        from = to;
    }
    lines
}

const SPACE: char = ' ';

#[cfg(test)]
mod tests {
    use super::*;

    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const DATE_WORDS: [&str; 4] = ["Clock", "not set", "STANDBY", "14:32 / 100%"];
    const ASCII_FACES: [Face; 4] = [Face::Label, Face::Body, Face::Row, Face::Title];

    fn missing(face: Face, text: &str) -> Vec<char> {
        let table = face.table();
        text.chars().filter(|c| !table.has_glyph(*c)).collect()
    }

    #[test]
    fn the_text_faces_have_every_printable_ascii_glyph_the_ellipsis_and_the_middle_dot() {
        let all: String = (0x20u8..0x7F)
            .map(char::from)
            .chain([ELLIPSIS, '\u{b7}'])
            .collect();
        for face in ASCII_FACES {
            assert_eq!(missing(face, &all), Vec::<char>::new(), "{face:?}");
        }
    }

    #[test]
    fn the_date_faces_have_every_month_and_weekday_name() {
        for face in [Face::Display, Face::DisplayXl] {
            for word in MONTHS.iter().chain(&WEEKDAYS).chain(&DATE_WORDS) {
                assert_eq!(missing(face, word), Vec::<char>::new(), "{face:?} {word}");
            }
        }
        assert_eq!(missing(Face::Number, "0123456789 %/:"), Vec::<char>::new());
    }

    #[test]
    fn the_timer_digits_and_the_colon_share_one_advance() {
        let table = Face::Timer.table();
        let advances: Vec<u8> = "0123456789:"
            .chars()
            .map(|c| table.glyph(c).expect("glyph").advance)
            .collect();
        assert!(advances.iter().all(|a| *a == advances[0]), "{advances:?}");
        assert_eq!(table.tracking, 0);
        assert_eq!(missing(Face::Timer, "59:59 08:36"), Vec::<char>::new());
        assert_eq!(missing(Face::Timer, "x"), vec!['x']);
    }

    #[test]
    fn every_face_has_the_fallback_glyph_and_a_space() {
        for face in Face::ALL {
            assert!(face.table().has_glyph(FALLBACK), "{face:?}");
            let space = face.table().glyph(' ').expect("space");
            assert!(space.advance > 0 && space.w == 0, "{face:?} {space:?}");
        }
    }

    #[test]
    fn a_character_without_a_glyph_is_drawn_and_measured_as_the_fallback() {
        for face in Face::ALL {
            let table = face.table();
            let question = table.glyph(FALLBACK).expect("?");
            assert_eq!(table.glyph_or_fallback('\u{e6}'), question, "{face:?}");
            assert_eq!(table.glyph_or_fallback('\u{1f600}'), question);
            assert_eq!(measure(face, "\u{e6}"), measure(face, "?"));
            assert!(table.glyph('\u{e6}').is_none());
            assert!(table.glyph('\u{0}').is_none());
        }
        assert!(Face::Display.table().glyph('x').is_none());
    }

    /// What the faces that draw user text draw themselves (`tools/fontgen.py` `text`).
    const DRAWN: &str = "äöüÄÖÜß‘’‚“”„«»–—€°";
    const TEXT_FACES: [Face; 4] = [Face::Label, Face::Body, Face::Row, Face::Title];

    #[test]
    fn the_faces_that_draw_user_text_draw_the_german_letters_quotes_dashes_euro_and_degree() {
        for face in TEXT_FACES {
            assert_eq!(missing(face, DRAWN), Vec::<char>::new(), "{face:?}");
            for c in DRAWN.chars() {
                let table = face.table();
                assert_eq!(table.glyph_or_fallback(c), table.glyph(c).expect("glyph"));
            }
        }
    }

    #[test]
    fn a_character_a_face_lacks_is_folded_before_the_fallback() {
        for face in TEXT_FACES {
            let table = face.table();
            let (e, question) = (table.glyph('e').expect("e"), table.glyph('?').expect("?"));
            assert_eq!(table.glyph_or_fallback('\u{e9}'), e, "{face:?}");
            assert_eq!(table.glyph_or_fallback('\u{e6}'), question, "{face:?}");
            assert_eq!(
                measure(face, "caf\u{e9}"),
                measure(face, "cafe"),
                "{face:?}"
            );
            assert_eq!(measure(face, "\u{a0}"), measure(face, " "), "{face:?}");
        }
    }

    #[test]
    fn a_folded_line_wraps_as_it_draws() {
        let (plain, folded) = (
            "Cafe Zoe, Nino and Lukasz wait",
            "Caf\u{e9} Zo\u{eb}, Ni\u{f1}o and \u{141}ukasz wait",
        );
        for face in TEXT_FACES {
            assert_eq!(measure(face, folded), measure(face, plain), "{face:?}");
            for width in [40, 70, 100, 139] {
                let drawn: Vec<usize> = wrap(face, folded, width, 8)
                    .iter()
                    .map(|line| line.chars().count())
                    .collect();
                let unfolded: Vec<usize> = wrap(face, plain, width, 8)
                    .iter()
                    .map(|line| line.chars().count())
                    .collect();
                assert_eq!(drawn, unfolded, "{face:?} at {width}");
            }
        }
    }

    #[test]
    fn every_character_of_the_evaluation_set_is_drawn_or_folded() {
        fn collect(dir: &std::path::Path, seen: &mut std::collections::BTreeSet<char>) {
            for entry in std::fs::read_dir(dir).expect("evalset folder") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    collect(&path, seen);
                } else if path.extension().is_some_and(|e| e == "json") {
                    let text = std::fs::read_to_string(&path).expect("utf-8 json");
                    seen.extend(text.chars().filter(|c| !c.is_ascii()));
                }
            }
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/evalset");
        let mut seen = std::collections::BTreeSet::new();
        for folder in ["cases", "answers"] {
            collect(&dir.join(folder), &mut seen);
        }
        assert!(seen.contains(&'ü'), "the German cases are in the set");
        for face in TEXT_FACES {
            let table = face.table();
            let lost: Vec<char> = seen
                .iter()
                .copied()
                .filter(|c| !table.has_glyph(*c) && fold::fold(*c).is_none())
                .collect();
            assert_eq!(lost, Vec::<char>::new(), "{face:?} would draw these as ?");
        }
    }

    #[test]
    fn metrics_and_glyph_boxes_are_consistent() {
        for face in Face::ALL {
            let table = face.table();
            let metrics = face.metrics();
            assert_eq!(
                metrics.line_height,
                metrics.ascent + metrics.descent,
                "{face:?}"
            );
            assert!(metrics.ascent > 0 && metrics.descent >= 0, "{face:?}");
            assert!(table.first >= 0x20 && table.first + table.glyphs.len() as u32 <= 0x7F);
            assert!(
                table.extra.windows(2).all(|w| w[0].0 < w[1].0),
                "{face:?} extra order"
            );
            for (code, glyph) in table.extra {
                assert!(*code >= 0x80 && !glyph.is_missing(), "{face:?} {code:#x}");
            }
            let present = table
                .glyphs
                .iter()
                .filter(|g| !g.is_missing())
                .chain(table.extra.iter().map(|(_, g)| g));
            for glyph in present {
                let end = glyph.offset as usize + glyph.stride() * glyph.h as usize;
                assert!(end <= table.bits.len(), "{face:?} {glyph:?}");
                assert_eq!(glyph.w == 0, glyph.h == 0, "{face:?} {glyph:?}");
                let bottom = i32::from(glyph.bearing_y) + i32::from(glyph.h);
                assert!(
                    bottom <= metrics.line_height,
                    "{face:?} {glyph:?} below the line box"
                );
            }
        }
    }

    #[test]
    fn the_label_capital_a_is_the_silkscreen_bitmap() {
        let table = Face::Label.table();
        let a = table.glyph('A').expect("A");
        assert_eq!((a.w, a.h, a.advance), (4, 5, 6));
        let rows: Vec<String> = (0..a.h)
            .map(|y| {
                (0..a.w)
                    .map(|x| if table.pixel(a, x, y) { '#' } else { '.' })
                    .collect()
            })
            .collect();
        assert_eq!(rows, [".##.", "#..#", "####", "#..#", "#..#"]);
        let packed: Vec<u8> = table.rows(a).map(|row| row[0]).collect();
        assert_eq!(packed, [0x60, 0x90, 0xF0, 0x90, 0x90]);
        assert!(!table.pixel(a, 4, 0) && !table.pixel(a, 0, 5));
    }

    #[test]
    fn measure_adds_the_tracking_between_characters() {
        let table = Face::Display.table();
        let text = "22 Oct";
        let advances: i32 = text
            .chars()
            .map(|c| i32::from(table.glyph(c).expect("glyph").advance))
            .sum();
        assert_eq!(table.measure(text), advances + 5 * table.tracking);
        assert_eq!(table.measure(""), 0);
        assert_eq!(
            table.measure("2"),
            i32::from(table.glyph('2').expect("2").advance)
        );
        assert!(table.tracking < 0, "the display faces are tracked tight");
        assert_eq!(Face::Label.metrics().tracking, 0);
    }

    #[test]
    fn wrap_breaks_at_spaces_and_every_line_fits() {
        let text = "Drip under the sink since the weekend";
        let lines = wrap(Face::Body, text, 131, 2);
        assert_eq!(lines.len(), 2);
        for line in &lines {
            assert!(measure(Face::Body, line) <= 131, "{line:?}");
        }
        assert_eq!(lines[0], "Drip under the sink");
        assert_eq!(lines[1], "since the weekend");
        assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
    }

    #[test]
    fn wrap_cuts_the_last_allowed_line_with_an_ellipsis_when_text_remains() {
        let text = "Drip under the sink since the weekend and the day after";
        let lines = wrap(Face::Body, text, 131, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with(ELLIPSIS), "{lines:?}");
        assert!(measure(Face::Body, &lines[1]) <= 131);
        let one = wrap(Face::Body, text, 131, 1);
        assert_eq!(one.len(), 1);
        assert!(one[0].ends_with(ELLIPSIS));
        assert_eq!(one[0], fit(Face::Body, text, 131));
    }

    #[test]
    fn wrap_handles_short_text_a_long_word_and_nothing() {
        assert_eq!(wrap(Face::Body, "Short", 131, 2), ["Short"]);
        assert_eq!(wrap(Face::Body, "  two   words ", 131, 2), ["two words"]);
        let long = wrap(Face::Body, "Supercalifragilisticexpialidocious yes", 60, 2);
        assert_eq!(long.len(), 2);
        assert!(long[0].ends_with(ELLIPSIS));
        assert_eq!(long[1], "yes");
        assert!(wrap(Face::Body, "", 131, 2).is_empty());
        assert!(wrap(Face::Body, "x", 131, 0).is_empty());
        for words in 1..40 {
            let text = vec!["word"; words].join(" ");
            for lines in wrap(Face::Row, &text, 60, 3) {
                assert!(measure(Face::Row, &lines) <= 60);
            }
        }
    }

    #[test]
    fn fit_never_exceeds_the_width_and_ends_in_an_ellipsis_when_shortened() {
        let texts = [
            "Dentist, call back Monday",
            "Memo 048",
            "h\u{e9}llo w\u{f6}rld \u{2026} \u{1f600}\u{1f600}\u{4e2d}\u{6587} end",
            "",
            "W",
        ];
        for face in Face::ALL {
            let table = face.table();
            for text in texts {
                for width in (0..=320).step_by(3) {
                    let fitted = table.fit(text, width);
                    assert!(
                        table.measure(&fitted) <= width,
                        "{face:?} {text:?} at {width}: {fitted:?}"
                    );
                    if table.measure(text) <= width {
                        assert!(matches!(fitted, Cow::Borrowed(_)));
                        assert_eq!(fitted, text);
                    } else if !fitted.is_empty() {
                        assert!(fitted.ends_with(ELLIPSIS), "{face:?} {text:?} {fitted:?}");
                        let kept = &fitted[..fitted.len() - ELLIPSIS.len_utf8()];
                        assert!(text.starts_with(kept), "{face:?} {text:?} {fitted:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn fit_keeps_the_longest_prefix_that_fits() {
        let table = Face::Row.table();
        let text = "Groceries and the car";
        let width = table.measure("Groceries and") + table.measure("\u{2026}");
        let fitted = table.fit(text, width);
        assert_eq!(fitted, "Groceries and\u{2026}");
        let fitted = fit(Face::Row, text, width + table.measure(" t"));
        assert_eq!(fitted, "Groceries and t\u{2026}");
    }

    #[test]
    fn fit_words_cuts_a_title_at_a_word_and_a_long_word_inside_it() {
        let table = Face::Row.table();
        let text = "Groceries and the car";
        assert_eq!(fit_words(Face::Row, text, 400), text);
        let width = table.measure("Groceries and\u{2026}") + table.measure(" t");
        assert_eq!(fit_words(Face::Row, text, width), "Groceries and\u{2026}");
        let tail = table.measure("Instagram-Klon-\u{2026}") + 2;
        assert_eq!(
            fit_words(Face::Row, "Instagram-Klon-Entwicklung", tail),
            "Instagram-Klon-\u{2026}"
        );
        let slash = table.measure("Haus/Küche/\u{2026}") + 2;
        assert_eq!(
            fit_words(Face::Row, "Haus/Küche/Umbau", slash),
            "Haus/Küche/\u{2026}"
        );
        let word = "Donaudampfschifffahrtsgesellschaft";
        let width = 100;
        assert_eq!(
            fit_words(Face::Row, word, width),
            fit(Face::Row, word, width)
        );
        // a boundary in the first half of the width only: the word is cut, not the title down to a stub
        let early = "Hi Donaudampfschifffahrtsgesellschaft";
        assert_eq!(
            fit_words(Face::Row, early, width),
            fit(Face::Row, early, width)
        );
        assert_eq!(fit_words(Face::Row, "Anna", 0), "");
        let comma = table.measure("Sprint review prep,\u{2026}") + 1;
        assert_eq!(
            fit_words(Face::Row, "Sprint review prep, dentist", comma),
            "Sprint review prep\u{2026}"
        );
    }
}
