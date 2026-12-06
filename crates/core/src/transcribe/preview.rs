// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first lines of a transcript for the memo detail.
//!
//! The wrapping asks the caller how wide a text is (`measure`, the UI passes its font), so the
//! rule is tested here without a font. The text flows: line breaks and blank lines between
//! paragraphs count as spaces, because three lines are too few to waste on them.

use std::collections::VecDeque;
use std::fmt;

/// The start of a transcript as the store read it (`K_TX_PREVIEW_BYTES`, whole characters).
/// `Debug` shows the size only: a view or an event that carries it prints no transcript.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Excerpt(String);

impl Excerpt {
    pub fn new(text: impl Into<String>) -> Excerpt {
        Excerpt(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Excerpt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Excerpt(<{} bytes>)", self.0.len())
    }
}

/// Ends the last line when more of the text follows.
pub const ELLIPSIS: char = '\u{2026}';

/// `text` wrapped at its spaces into at most `lines` lines that each measure at most `width`.
/// A word wider than a line is broken where the line is full. When text is left over, the last
/// line is shortened until it and an ellipsis fit and ends with [`ELLIPSIS`]; text that fits
/// exactly gets none. An empty text, no lines, or a width too small for one character (for the
/// ellipsis, when one is due) gives no line.
pub fn preview(text: &str, lines: usize, width: i32, measure: impl Fn(&str) -> i32) -> Vec<String> {
    let mut words: VecDeque<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    while out.len() < lines {
        let Some(line) = take_line(&mut words, width, &measure) else {
            break;
        };
        out.push(line);
    }
    if !words.is_empty() {
        if let Some(last) = out.last_mut() {
            *last = with_ellipsis(last, width, &measure);
        }
        if out.last().is_some_and(String::is_empty) {
            out.pop();
        }
    }
    out
}

/// One line from the front of `words`; `None` if no word is left or not even one character of
/// the next fits. A word that does not fit alone leaves its rest at the front.
fn take_line(
    words: &mut VecDeque<&str>,
    width: i32,
    measure: &impl Fn(&str) -> i32,
) -> Option<String> {
    let first = words.pop_front()?;
    let (head, rest) = split_to_fit(first, width, measure);
    if head.is_empty() {
        words.push_front(first);
        return None;
    }
    if !rest.is_empty() {
        words.push_front(rest);
        return Some(head.to_string());
    }
    let mut line = head.to_string();
    while let Some(next) = words.front() {
        let candidate = format!("{line} {next}");
        if measure(&candidate) > width {
            break;
        }
        line = candidate;
        words.pop_front();
    }
    Some(line)
}

/// The longest prefix of `word` that fits (all of it if it does), and the rest.
fn split_to_fit<'a>(
    word: &'a str,
    width: i32,
    measure: &impl Fn(&str) -> i32,
) -> (&'a str, &'a str) {
    if measure(word) <= width {
        return (word, "");
    }
    let mut cut = 0;
    for (index, c) in word.char_indices() {
        let end = index + c.len_utf8();
        if measure(&word[..end]) > width {
            break;
        }
        cut = end;
    }
    word.split_at(cut)
}

/// `line` with trailing characters taken off until it and the ellipsis fit.
fn with_ellipsis(line: &str, width: i32, measure: &impl Fn(&str) -> i32) -> String {
    let mut kept: Vec<char> = line.chars().collect();
    loop {
        let mut shortened: String = kept.iter().collect();
        shortened.truncate(shortened.trim_end().len());
        shortened.push(ELLIPSIS);
        if measure(&shortened) <= width {
            return shortened;
        }
        if kept.pop().is_none() {
            return String::new();
        }
    }
}
