// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Card section and its questions: the card's state (on, off, or being formatted), the switch, what the lock-down, the device lock and card encryption each protect, the question
//! before a turn-on or turn-off (the erase, the USB drive first), the recovery code **shown once** with the form that types its end back, the card for opening a card another device
//! encrypted, and the words of every refusal. The code is a parameter of [`code`] and of nothing else: no section, notice or later page reads it. Server-rendered, no script, no new
//! style. Every word is in `strings/card_crypt.rs`.

use nota_core::cardcrypt::{CardRefusal, Code, Unreadable};

use crate::backend::CardView;
use crate::html::Html;
use crate::pages::{layout, strings, Readouts, Section};

pub(super) fn section(main: &mut Html, card: Option<CardView>) {
    let Some(card) = card else {
        main.raw("<section class=\"card\" id=\"card\"><h2>")
            .text(strings::CARD_TITLE)
            .raw("</h2><p>")
            .text(strings::CARD_UNAVAILABLE)
            .raw("</p></section>");
        return;
    };
    state(main, card);
    if card.working.is_none() && card.unreadable == Some(Unreadable::AnotherDevice) {
        adopt(main, card.encrypted);
    }
    protects(main);
}

fn state(main: &mut Html, card: CardView) {
    let line = match (card.working, card.encrypted) {
        (Some(format), _) => strings::card_working(format),
        (None, true) => strings::CARD_STATE_ON,
        (None, false) => strings::CARD_STATE_OFF,
    };
    main.raw("<section class=\"card\" id=\"card\"><h2>")
        .text(strings::CARD_TITLE)
        .raw("</h2><p><strong>")
        .text(strings::CARD_STATE_TITLE)
        .raw(":</strong> ")
        .text(line)
        .raw("</p>");
    if card.working.is_none() {
        let (href, word) = if card.encrypted {
            ("/settings/card/off", strings::CARD_TURN_OFF)
        } else {
            ("/settings/card/on", strings::CARD_TURN_ON)
        };
        main.raw("<p class=\"note\">")
            .text(strings::CARD_SWITCH_NOTE)
            .raw("</p><div class=\"actions\"><a class=\"button danger\" href=\"")
            .raw(href)
            .raw("\">")
            .text(word)
            .raw("</a></div>");
    }
    main.raw("</section>");
}

fn protects(main: &mut Html) {
    main.raw("<section class=\"card\" id=\"card-protects\"><h2>")
        .text(strings::CARD_PROTECTS_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::card_protects_note())
        .raw("</p><dl class=\"facts\">");
    for (name, lines) in strings::card_protects() {
        main.raw("<dt>")
            .text(name)
            .raw("</dt><dd>")
            .text(lines)
            .raw("</dd>");
    }
    main.raw("</dl></section>");
}

fn page(title: &str, main: &Html, readouts: &Readouts) -> Html {
    layout(Some(Section::Settings), title, None, readouts, main)
}

fn cancel_link(main: &mut Html) {
    main.raw("<a class=\"button\" href=\"/settings/card\">")
        .text(strings::CANCEL)
        .raw("</a>");
}

fn drive(main: &mut Html) {
    main.raw("<h2>")
        .text(strings::CARD_DRIVE_TITLE)
        .raw("</h2><p>")
        .text(strings::CARD_DRIVE_NOTE)
        .raw("</p>");
}

/// `GET /settings/card/on`: the question before the recovery code is made.
pub fn turn_on(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CARD_ON_TITLE)
        .raw("</h1><section class=\"card\"><p><strong>")
        .text(strings::CARD_ON_ERASES)
        .raw("</strong></p>");
    drive(&mut main);
    main.raw("<p>")
        .text(strings::CARD_ON_NEXT)
        .raw("</p><form method=\"post\" action=\"/settings/card/on\" class=\"fields\"><input type=\"hidden\" name=\"")
        .text(strings::F_CARD_CONFIRM)
        .raw("\" value=\"1\"><button type=\"submit\">")
        .text(strings::CARD_ON_YES)
        .raw("</button> ");
    cancel_link(&mut main);
    main.raw("</form></section>");
    page(strings::CARD_ON_TITLE, &main, readouts)
}

/// `GET /settings/card/off`: the question before the card is formatted plain.
pub fn turn_off(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CARD_OFF_TITLE)
        .raw("</h1><section class=\"card\"><p><strong>")
        .text(strings::CARD_OFF_ERASES)
        .raw("</strong></p>");
    drive(&mut main);
    main.raw("<form method=\"post\" action=\"/settings/card/off\" class=\"fields\"><input type=\"hidden\" name=\"")
        .text(strings::F_CARD_CONFIRM)
        .raw("\" value=\"1\"><button type=\"submit\" class=\"danger\">")
        .text(strings::CARD_OFF_YES)
        .raw("</button> ");
    cancel_link(&mut main);
    main.raw("</form></section>");
    page(strings::CARD_OFF_TITLE, &main, readouts)
}

/// The form that types the end of the code back, and the way out: a post to `/settings/card/cancel` drops the waiting code.
fn type_back(main: &mut Html) {
    main.raw("<form method=\"post\" action=\"/settings/card/confirm\" class=\"fields\"><label>")
        .text(strings::CARD_CODE_TYPE)
        .raw("<input name=\"")
        .text(strings::F_CARD_TAIL)
        .raw("\" required maxlength=\"40\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\"></label><p class=\"hint\">")
        .text(&strings::card_code_tail())
        .raw("</p><button type=\"submit\" class=\"danger\">")
        .text(strings::CARD_CODE_YES)
        .raw("</button></form><form method=\"post\" action=\"/settings/card/cancel\"><button type=\"submit\">")
        .text(strings::CANCEL)
        .raw("</button></form>");
}

/// The one page that shows the recovery code: the answer to the turn-on's post, never a redirect and never a page a
/// browser keeps (`routes::page` sends `no-store`).
pub fn code(code: &Code, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CARD_CODE_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::CARD_CODE_NOTE)
        .raw("</p><p><code class=\"tok\" id=\"card-code\">")
        .text(&code.0)
        .raw("</code></p>");
    type_back(&mut main);
    main.raw("</section>");
    page(strings::CARD_CODE_TITLE, &main, readouts)
}

/// The typed end did not match: the code is not shown again (the page does not have it), only the way on.
pub fn mismatch(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CARD_MISMATCH_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::CARD_MISMATCH_NOTE)
        .raw("</p>");
    type_back(&mut main);
    main.raw("</section>");
    page(strings::CARD_MISMATCH_TITLE, &main, readouts)
}

/// The device does not go on: its reason in words, and nothing changed.
pub fn refused(why: CardRefusal, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CARD_REFUSED_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::card_refusal(why))
        .raw("</p><a class=\"button\" href=\"/settings/card\">")
        .text(strings::CARD_BACK)
        .raw("</a></section>");
    page(strings::CARD_REFUSED_TITLE, &main, readouts)
}

/// The code field and its button: a post to `/settings/card/adopt`. The field never carries a value, so no page repeats a typed code.
fn adopt_form(main: &mut Html) {
    main.raw("<form method=\"post\" action=\"/settings/card/adopt\" class=\"fields\"><label>")
        .text(strings::CARD_ADOPT_TYPE)
        .raw("<input name=\"")
        .text(strings::F_CARD_CODE)
        .raw("\" required maxlength=\"64\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\"></label><p class=\"hint\">")
        .text(strings::CARD_ADOPT_HINT)
        .raw("</p><button type=\"submit\">")
        .text(strings::CARD_ADOPT_YES)
        .raw("</button></form>");
}

/// The section's card for a card another device encrypted; with encryption on it says that the device's own key is replaced.
fn adopt(main: &mut Html, encrypted: bool) {
    main.raw("<section class=\"card\" id=\"card-adopt\"><h2>")
        .text(strings::CARD_ADOPT_TITLE)
        .raw("</h2><p>")
        .text(strings::CARD_ADOPT_NOTE)
        .raw("</p>");
    if encrypted {
        main.raw("<p><strong>")
            .text(strings::CARD_ADOPT_REPLACES)
            .raw("</strong></p>");
    }
    adopt_form(main);
    main.raw("</section>");
}

fn adopt_failed(title: &str, note: &str, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(title)
        .raw("</h1><section class=\"card\"><p>")
        .text(note)
        .raw("</p>");
    adopt_form(&mut main);
    main.raw("<a class=\"button\" href=\"/settings/card\">")
        .text(strings::CARD_BACK)
        .raw("</a></section>");
    page(title, &main, readouts)
}

/// What was typed is no recovery code: the form again, with nothing in it.
pub fn bad_code(readouts: &Readouts) -> Html {
    adopt_failed(
        strings::CARD_BAD_CODE_TITLE,
        strings::CARD_BAD_CODE_NOTE,
        readouts,
    )
}

/// A recovery code, but not this card's: the form again, with nothing in it.
pub fn wrong_code(readouts: &Readouts) -> Html {
    adopt_failed(
        strings::CARD_WRONG_CODE_TITLE,
        strings::CARD_WRONG_CODE_NOTE,
        readouts,
    )
}
