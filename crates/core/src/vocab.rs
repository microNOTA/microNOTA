// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The user's vocabulary list: words and
//! names the transcription and the organising should spell as written. [`Vocabulary`] is the list in
//! its order, kept in the NVS key `vocab` as one word per line ([`Vocabulary::stored`] /
//! [`Vocabulary::from_stored`]); [`VocabEdit`] is what the page asks, [`Vocabulary::edited`] the one
//! rule both the application and the fake backend apply. At most `P_VOCAB_MAX` words of at most
//! `P_VOCAB_WORD_MAX` characters, printable, no duplicate apart from case, the stored text within
//! `K_VOCAB_BYTES`. The list is not a secret but is never logged: `Debug` shows the count.
//!
//! `Vocabulary::{words, edited, stored, from_stored}`, `VocabEdit::{Add, Remove}`, `VocabRefused`;
//! reached through `WebEvent::Vocab`, `SettingsChange::Vocab`, `Settings::{vocab, set_vocab}` and
//! `App::{vocab, set_vocab}`; `ExportSettings.vocab` carries it.

use std::fmt;

use crate::params::{K_VOCAB_BYTES, P_VOCAB_MAX, P_VOCAB_WORD_MAX};

/// Why a word was refused (the page's words are in `strings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VocabRefused {
    /// Nothing but spaces was typed.
    Empty,
    /// More than `P_VOCAB_WORD_MAX` characters.
    TooLong,
    /// `P_VOCAB_MAX` words are listed, or the stored text would pass `K_VOCAB_BYTES`.
    TooMany,
    /// A control character, a line or paragraph separator or a byte-order mark.
    Unprintable,
    /// The list has this word, apart from case.
    Duplicate,
    /// A remove of a word the list does not have.
    Missing,
}

impl fmt::Display for VocabRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            VocabRefused::Empty => "the word is empty",
            VocabRefused::TooLong => "the word is too long",
            VocabRefused::TooMany => "the list is full",
            VocabRefused::Unprintable => "the word has a character that cannot be shown",
            VocabRefused::Duplicate => "the list has the word already",
            VocabRefused::Missing => "the list does not have the word",
        })
    }
}

/// One change of the list, as the page asks for it.
#[derive(Clone, PartialEq, Eq)]
pub enum VocabEdit {
    /// Appends a word (trimmed).
    Add(String),
    /// Removes the word that equals this one apart from case.
    Remove(String),
}

impl fmt::Debug for VocabEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            VocabEdit::Add(_) => "Add(..)",
            VocabEdit::Remove(_) => "Remove(..)",
        })
    }
}

/// The list in its order; never more than `P_VOCAB_MAX` words and `K_VOCAB_BYTES` stored bytes.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Vocabulary(Vec<String>);

impl fmt::Debug for Vocabulary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Vocabulary({} words)", self.0.len())
    }
}

/// A word as the list keeps it, or why not.
fn clean(word: &str) -> Result<&str, VocabRefused> {
    let word = word.trim();
    if word.is_empty() {
        return Err(VocabRefused::Empty);
    }
    let unprintable = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}');
    if word.chars().any(unprintable) {
        return Err(VocabRefused::Unprintable);
    }
    if word.chars().count() > P_VOCAB_WORD_MAX {
        return Err(VocabRefused::TooLong);
    }
    Ok(word)
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Vocabulary {
    pub const fn new() -> Vocabulary {
        Vocabulary(Vec::new())
    }

    pub fn words(&self) -> &[String] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The bytes `stored` would have.
    fn stored_len(&self) -> usize {
        let words: usize = self.0.iter().map(String::len).sum();
        words + self.0.len().saturating_sub(1)
    }

    /// The list after `edit`, or why the edit is refused. Nothing changes in `self`.
    pub fn edited(&self, edit: &VocabEdit) -> Result<Vocabulary, VocabRefused> {
        match edit {
            VocabEdit::Add(word) => {
                let word = clean(word)?;
                if self.0.iter().any(|w| same(w, word)) {
                    return Err(VocabRefused::Duplicate);
                }
                let mut next = self.clone();
                next.0.push(word.to_string());
                if next.0.len() > P_VOCAB_MAX || next.stored_len() > K_VOCAB_BYTES {
                    return Err(VocabRefused::TooMany);
                }
                Ok(next)
            }
            VocabEdit::Remove(word) => {
                let word = word.trim();
                let at = self.0.iter().position(|w| same(w, word));
                let at = at.ok_or(VocabRefused::Missing)?;
                let mut next = self.clone();
                next.0.remove(at);
                Ok(next)
            }
        }
    }

    /// The NVS value: one word per line.
    pub fn stored(&self) -> String {
        self.0.join("\n")
    }

    /// The list of a stored value. A line that fails the rules is dropped, as is a repeat and
    /// every word past the limits: damage reads as less, never as an error.
    pub fn from_stored(text: &str) -> Vocabulary {
        let mut list = Vocabulary::new();
        for line in text.lines() {
            if let Ok(next) = list.edited(&VocabEdit::Add(line.to_string())) {
                list = next;
            }
        }
        list
    }
}

#[cfg(test)]
mod tests;
