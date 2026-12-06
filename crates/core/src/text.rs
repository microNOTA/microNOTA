// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Titles cut at a word: `clip_words`, `word_ends`, `kept`.
//!
//! One rule for every generated name the device shortens (the memo title, project names, and the
//! clips of task, event and memo titles in the index, on screens and in the undo log); the
//! screens' pixel cut (`nota_ui::font::fit_words`) walks the same boundaries.
//!
//! Beside them the connectors' bounded scanners: [`xml`] (WebDAV answers), [`pct`] (hrefs), [`ical`] (the objects inside them),
//! and [`b64url`] (the sign-in's challenge, state and token segments).

use crate::transcribe::preview::ELLIPSIS;

pub mod b64url;
pub mod ical;
pub mod pct;
pub mod rrule;
#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
pub mod xml;

/// The byte offsets at which a title may be cut, in ascending order: before a space, and after a
/// `-` or `/` (so `Instagram-Klon` can end at `Instagram-`). Never 0.
pub fn word_ends(s: &str) -> impl DoubleEndedIterator<Item = usize> + '_ {
    s.char_indices().filter_map(|(at, c)| match c {
        ' ' if at > 0 => Some(at),
        '-' | '/' => Some(at + c.len_utf8()),
        _ => None,
    })
}

/// What a cut at `end` (from [`word_ends`]) keeps: the spaces and the commas, semicolons and colons
/// before it are dropped, so no ellipsis follows a comma.
pub fn kept(s: &str, end: usize) -> &str {
    s[..end].trim_end_matches([' ', ',', ';', ':'])
}

/// `s` if it has at most `max` characters, else its longest prefix that ends at a word (see
/// [`word_ends`], [`kept`]) and the ellipsis, within `max`. A prefix shorter than half of `max`
/// is no word to keep: the text is cut inside its word at `max - 1`, and the ellipsis follows.
pub fn clip_words(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let Some(room) = max.checked_sub(1) else {
        return String::new();
    };
    let at_word = word_ends(s)
        .rev()
        .map(|end| kept(s, end))
        .find(|prefix| !prefix.is_empty() && prefix.chars().count() <= room)
        .filter(|prefix| prefix.chars().count() * 2 >= max);
    let mut cut = match at_word {
        Some(prefix) => prefix.to_string(),
        None => s
            .chars()
            .take(room)
            .collect::<String>()
            .trim_end()
            .to_string(),
    };
    cut.push(ELLIPSIS);
    cut
}
