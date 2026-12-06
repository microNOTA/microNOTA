// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Transcription and organising section: the toggles in the device's drawing, when recordings
//! go online, the key's state, a pending service problem with its retry, the write-only key field,
//! remove and check. The key itself is nowhere on it: not in a value, not in a placeholder.

use nota_core::format::fmt_key_state;
use nota_core::params::P_TX_KEY_MAX;
use nota_core::settings::sending::{MOMENTS, NOTHING_STOPS, NOW, SENT_FOR, STOPPED_BY};
use nota_core::settings::KeyState;
use nota_core::transcribe::answer::Problem;
use nota_core::vocab::Vocabulary;

use super::rows::{row_form, Drawing};
use super::Refused;
use crate::backend::{OrgStatus, TxStatus};
use crate::html::Html;
use crate::pages::{form_error, strings};

/// When recordings go online and what stops it now: the words of the device's
/// `SENDING ›` card, from `nota_core::settings::sending`; a reason of two lines is one item.
pub(crate) fn sending(main: &mut Html, tx: &TxStatus) {
    main.raw("<div class=\"sending\" id=\"sending\"><p><span class=\"lbl\">")
        .text(SENT_FOR)
        .raw("</span></p><ul>");
    for moment in MOMENTS {
        main.raw("<li>").text(moment).raw("</li>");
    }
    let heading = if tx.sending.is_empty() {
        NOW
    } else {
        STOPPED_BY
    };
    main.raw("</ul><p><span class=\"lbl\">")
        .text(heading)
        .raw("</span></p><ul>");
    if tx.sending.is_empty() {
        main.raw("<li>").text(NOTHING_STOPS).raw("</li>");
    }
    for stop in tx.sending.iter() {
        main.raw("<li>").text(&stop.lines().join(" ")).raw("</li>");
    }
    main.raw("</ul></div>");
}

/// The section's card.
pub(super) fn section(
    main: &mut Html,
    tx: &TxStatus,
    org: &OrgStatus,
    vocab: &Vocabulary,
    refused: Option<Refused<'_>>,
) {
    main.raw("<section class=\"card\" id=\"transcription\"><h2>")
        .text(strings::TX_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::TX_NOTE)
        .raw("</p><div class=\"rows\">");
    row_form(
        main,
        "<form class=\"row srow\" method=\"post\" action=\"/settings/transcribe\">",
        strings::ROW_TRANSCRIBE,
        "<input type=\"hidden\" name=\"on\" value=\"",
        if tx.on { "0" } else { "1" },
        if tx.on {
            strings::VALUE_ON
        } else {
            strings::VALUE_OFF
        },
        Drawing::Toggle(tx.on),
    );
    row_form(
        main,
        "<form class=\"row srow\" method=\"post\" action=\"/settings/organise\">",
        strings::ROW_ORGANISE,
        "<input type=\"hidden\" name=\"on\" value=\"",
        if org.on { "0" } else { "1" },
        if org.on {
            strings::VALUE_ON
        } else {
            strings::VALUE_OFF
        },
        Drawing::Toggle(org.on),
    );
    main.raw("</div>");
    sending(main, tx);
    main.raw("<p class=\"note\">")
        .text(strings::ORG_NOTE)
        .raw("</p>");
    if org.on && tx.can_queue() && org.not_organised > 0 {
        main.raw("<p class=\"actions\"><a class=\"button\" href=\"/org/all\">")
            .text(&strings::org_all_link(org.not_organised))
            .raw("</a></p>");
    }
    main.raw("<p><span class=\"lbl\">")
        .text(strings::ROW_API_KEY)
        .raw("</span> <strong>")
        .text(fmt_key_state(tx.key))
        .raw("</strong></p>");
    if let Some(problem) = tx.problem {
        main.raw("<p class=\"error\" role=\"alert\">")
            .text(match problem {
                Problem::KeyRejected => strings::PROBLEM_KEY,
                Problem::NoCredit => strings::PROBLEM_CREDIT,
            })
            .raw("</p><form method=\"post\" action=\"/tx/retry\"><button type=\"submit\">")
            .text(strings::RETRY)
            .raw("</button></form>");
    }
    if let Some(Refused::Key { reason }) = refused {
        form_error(main, &strings::not_saved(&reason));
    }
    main.raw("<form method=\"post\" action=\"/settings/key\" class=\"fields\">")
        .raw("<label for=\"tx-key\">")
        .text(strings::KEY_LABEL)
        .raw("</label><input id=\"tx-key\" name=\"key\" type=\"password\" maxlength=\"")
        .display(P_TX_KEY_MAX)
        .raw("\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" aria-describedby=\"tx-key-hint\">")
        .raw("<p class=\"hint\" id=\"tx-key-hint\">")
        .text(strings::KEY_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::SAVE_KEY)
        .raw("</button></form><div class=\"actions\">");
    if tx.key != KeyState::NotSet {
        main.raw(
            "<a class=\"button danger\" href=\"/settings/key/remove?confirm=1\" data-confirm=\"",
        )
        .text(strings::KEY_REMOVE_QUESTION)
        .raw("\">")
        .text(strings::REMOVE_KEY)
        .raw("</a><form method=\"post\" action=\"/settings/key/check\"><button type=\"submit\">")
        .text(strings::CHECK_KEY)
        .raw("</button></form>");
    }
    main.raw("</div><p class=\"note\">")
        .text(strings::CHECK_KEY_NOTE)
        .raw("</p></section>");
    super::vocab::card(main, vocab, refused);
}
