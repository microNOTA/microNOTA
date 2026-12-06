// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary card of the Transcription section:
//! one field to add a word or name, the list with a remove button per word, and the reason of a
//! refused word with the text as typed. Server-rendered: every form works without a script. The
//! list is the user's own words, not a secret, so the page shows it.

use nota_core::params::P_VOCAB_WORD_MAX;
use nota_core::vocab::Vocabulary;

use super::Refused;
use crate::html::Html;
use crate::pages::{form_error, strings};

/// The card.
pub(super) fn card(main: &mut Html, vocab: &Vocabulary, refused: Option<Refused<'_>>) {
    main.raw("<section class=\"card\" id=\"vocab\"><h2>")
        .text(strings::VOCAB_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::VOCAB_NOTE)
        .raw("</p>");
    list(main, vocab);
    main.raw("<form method=\"post\" action=\"/settings/vocab\" class=\"fields\">");
    let typed = match refused {
        Some(Refused::Vocab { typed, reason }) => {
            form_error(main, &strings::vocab_not_saved(reason));
            typed
        }
        _ => "",
    };
    main.raw("<label for=\"vocab-word\">")
        .text(strings::VOCAB_LABEL)
        .raw("</label><input id=\"vocab-word\" name=\"")
        .text(strings::F_VOCAB_WORD)
        .raw("\" type=\"text\" maxlength=\"")
        .display(P_VOCAB_WORD_MAX * 2)
        .raw("\" required autocomplete=\"off\" spellcheck=\"false\" aria-describedby=\"vocab-hint\" value=\"")
        .text(typed)
        .raw("\"><p class=\"hint\" id=\"vocab-hint\">")
        .text(&strings::vocab_hint())
        .raw("</p><button type=\"submit\">")
        .text(strings::VOCAB_ADD)
        .raw("</button></form></section>");
}

/// The words in their order, each with its remove button; the count beside the heading's note.
fn list(main: &mut Html, vocab: &Vocabulary) {
    main.raw("<p><span class=\"lbl\">")
        .text(&strings::vocab_count(vocab.len()))
        .raw("</span></p>");
    if vocab.is_empty() {
        main.raw("<p class=\"note\">")
            .text(strings::VOCAB_EMPTY)
            .raw("</p>");
        return;
    }
    main.raw("<ul class=\"words\">");
    for word in vocab.words() {
        main.raw(
            "<li><form method=\"post\" action=\"/settings/vocab/remove\"><span class=\"word\">",
        )
        .text(word)
        .raw("</span> <input type=\"hidden\" name=\"")
        .text(strings::F_VOCAB_WORD)
        .raw("\" value=\"")
        .text(word)
        .raw("\"><button type=\"submit\" aria-label=\"")
        .text(&strings::vocab_remove_label(word))
        .raw("\">")
        .text(strings::VOCAB_REMOVE)
        .raw("</button></form></li>");
    }
    main.raw("</ul>");
}
