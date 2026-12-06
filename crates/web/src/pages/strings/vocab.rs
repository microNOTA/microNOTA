// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the vocabulary list on the page: the card in the
//! Transcription section, its one field, a remove per word and the refusals.
//! Part of [`super`] (re-exported there): the literal test of `pages/mod.rs` reads the files of
//! `pages/` and leaves this directory to the string table.

use nota_core::params::{K_VOCAB_BYTES, P_VOCAB_MAX, P_VOCAB_WORD_MAX};
use nota_core::vocab::VocabRefused;

/// The message codes of the redirects (the notices are in `pages/mod.rs`).
pub const MSG_VOCAB_ADDED: &str = "vocab-added";
pub const MSG_VOCAB_REMOVED: &str = "vocab-removed";
pub const NOTICE_VOCAB_ADDED: &str = "The word was added to your list.";
pub const NOTICE_VOCAB_REMOVED: &str = "The word is no longer in your list.";

/// The form's field name: the page writes it and the routes read it.
pub const F_VOCAB_WORD: &str = "word";

pub const VOCAB_TITLE: &str = "Your words and names";
pub const VOCAB_NOTE: &str = "Words and names the transcription and the notes should spell the way you write them: places, products, people if you want. They go to the transcription and organising services with a recording, and they are part of the data file.";
pub const VOCAB_EMPTY: &str = "No words yet.";
pub const VOCAB_LABEL: &str = "Add a word or name";
pub const VOCAB_ADD: &str = "Add";
pub const VOCAB_REMOVE: &str = "Remove";

/// How full the list is.
pub fn vocab_count(words: usize) -> String {
    format!("{words} of {P_VOCAB_MAX} words")
}

/// The remove button's name for a screen reader.
pub fn vocab_remove_label(word: &str) -> String {
    format!("{VOCAB_REMOVE} {word}")
}

/// The hint under the field.
pub fn vocab_hint() -> String {
    format!("At most {P_VOCAB_WORD_MAX} characters. Capital letters are kept; two words that differ only in them count as one.")
}

/// `Not saved: the list holds at most 30 words.`
pub fn vocab_not_saved(reason: VocabRefused) -> String {
    let why = match reason {
        VocabRefused::Empty => "type a word or name first".to_string(),
        VocabRefused::TooLong => format!("a word has at most {P_VOCAB_WORD_MAX} characters"),
        VocabRefused::TooMany => {
            format!("the list holds at most {P_VOCAB_MAX} words, and {K_VOCAB_BYTES} bytes in all")
        }
        VocabRefused::Unprintable => "the word has a character that cannot be shown".to_string(),
        VocabRefused::Duplicate => "the list has this word already".to_string(),
        VocabRefused::Missing => "the word is not in the list".to_string(),
    };
    format!("Not saved: {why}.")
}
