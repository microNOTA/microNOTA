// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The signing keys card in the Updates section, and the owner's key pages: the lock state, each trusted key with its whole fingerprint,
//! and on an open device the way to add the owner's own key (a pasted public PEM, its fingerprint shown, a confirmation) and to remove
//! it. Only public data is written: a pasted text is never repeated, so a private key that was pasted by mistake does not come back in
//! the answer. Server-rendered, no script, no new style.

use nota_core::about::{full_fingerprint, AboutFacts};
use nota_core::update::keys::{KeyError, OwnerKey};

use crate::html::Html;
use crate::pages::{layout, strings, Notice, Readouts, Section};

/// Whether the owner's key can be added or removed here: the chip was read and has no secure boot (a locked chip's keys are its eFuses).
pub fn editable(about: &AboutFacts) -> bool {
    about.chip.as_ref().is_some_and(|chip| !chip.secure_boot)
}

pub(super) fn card(main: &mut Html, about: Option<&AboutFacts>) {
    main.raw("<section class=\"card\" id=\"update-keys\"><h2>")
        .text(strings::KEYS_TITLE)
        .raw("</h2>");
    let Some(about) = about else {
        main.raw("<p>")
            .text(strings::KEYS_UNAVAILABLE)
            .raw("</p></section>");
        return;
    };
    main.raw("<p class=\"note\">")
        .text(strings::KEYS_LEDE)
        .raw("</p><dl class=\"facts\"><dt>")
        .text(strings::KEYS_STATE)
        .raw("</dt><dd>")
        .text(strings::keys_lock(about.lock()))
        .raw("</dd>");
    for key in &about.keys {
        main.raw("<dt>")
            .text(&strings::key_name(key.name))
            .raw("</dt><dd><code>")
            .text(&full_fingerprint(&key.digest))
            .raw("</code></dd>");
    }
    main.raw("</dl>");
    if about.keys.is_empty() {
        main.raw("<p>").text(strings::KEYS_NONE).raw("</p>");
    }
    if editable(about) {
        main.raw("<p class=\"note\">")
            .text(strings::KEYS_OWN_NOTE)
            .raw("</p><p class=\"actions\"><a class=\"button\" href=\"/settings/update/key\">")
            .text(strings::KEYS_ADD)
            .raw("</a>");
        if about.owner().is_some() {
            main.raw(" <a class=\"button\" href=\"/settings/update/key/remove\">")
                .text(strings::KEYS_REMOVE)
                .raw("</a>");
        }
        main.raw("</p>");
    } else {
        main.raw("<p class=\"note\">")
            .text(if about.chip.is_some() {
                strings::KEYS_LOCKED_NOTE
            } else {
                strings::KEYS_UNREAD_NOTE
            })
            .raw("</p>");
    }
    main.raw("</section>");
}

fn page(title: &str, main: &Html, readouts: &Readouts, notice: Option<Notice>) -> Html {
    layout(Some(Section::Settings), title, notice, readouts, main)
}

fn back(main: &mut Html) {
    main.raw("<a class=\"button\" href=\"/settings/update\">")
        .text(strings::OWN_KEY_BACK)
        .raw("</a>");
}

/// `GET /settings/update/key`, and the answer to a text that was refused (`refused`; the text itself is not shown again).
pub fn add(refused: Option<KeyError>, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OWN_KEY_ADD_TITLE)
        .raw("</h1>");
    if let Some(error) = refused {
        main.raw("<section class=\"card\"><h2>")
            .text(strings::OWN_KEY_REFUSED_TITLE)
            .raw("</h2><p class=\"error\">")
            .text(strings::key_refusal(error))
            .raw("</p></section>");
    }
    main.raw("<section class=\"card\"><p>")
        .text(strings::OWN_KEY_ADD_LEDE)
        .raw("</p><form method=\"post\" action=\"/settings/update/key\" class=\"fields\"><label>")
        .text(strings::OWN_KEY_ADD_FIELD)
        .raw("<textarea name=\"")
        .text(strings::F_KEY_PEM)
        .raw("\" rows=\"8\" spellcheck=\"false\" autocomplete=\"off\" required></textarea></label><p class=\"note\">")
        .text(strings::OWN_KEY_ADD_NEVER)
        .raw("</p><button type=\"submit\">")
        .text(strings::OWN_KEY_ADD_SHOW)
        .raw("</button> ");
    back(&mut main);
    main.raw("</form></section>");
    page(strings::OWN_KEY_ADD_TITLE, &main, readouts, None)
}

/// The question after a good text: the fingerprint and what the key will do. `already` is the name the key has among the trusted ones
/// (nothing to add); `replaces` that the owner has another key stored.
pub fn confirm(
    key: &OwnerKey,
    already: Option<nota_core::about::KeyName>,
    replaces: bool,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::OWN_KEY_CONFIRM_TITLE)
        .raw("</h1><section class=\"card\"><p><strong>")
        .text(strings::OWN_KEY_FINGERPRINT)
        .raw("</strong></p><p><code>")
        .text(&full_fingerprint(&key.digest()))
        .raw("</code></p>");
    if let Some(name) = already {
        main.raw("<p>")
            .text(&strings::key_already(name))
            .raw("</p><p>");
        back(&mut main);
        main.raw("</p></section>");
        return page(strings::OWN_KEY_CONFIRM_TITLE, &main, readouts, None);
    }
    main.raw("<p class=\"note\">")
        .text(strings::OWN_KEY_CONFIRM_CHECK)
        .raw("</p><p>")
        .text(strings::OWN_KEY_CONFIRM_EFFECT)
        .raw("</p>");
    if replaces {
        main.raw("<p>").text(strings::OWN_KEY_REPLACES).raw("</p>");
    }
    main.raw("<form method=\"post\" action=\"/settings/update/key\" class=\"fields\"><input type=\"hidden\" name=\"")
        .text(strings::F_KEY_PEM)
        .raw("\" value=\"")
        .text(&key.pem())
        .raw("\"><input type=\"hidden\" name=\"")
        .text(strings::F_KEY_CONFIRM)
        .raw("\" value=\"1\"><button type=\"submit\">")
        .text(strings::OWN_KEY_CONFIRM_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/update\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    page(strings::OWN_KEY_CONFIRM_TITLE, &main, readouts, None)
}

/// `GET /settings/update/key/remove`: the question before the owner's key goes.
pub fn remove(digest: &[u8; 32], readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>").text(strings::OWN_KEY_REMOVE_TITLE).raw("</h1><section class=\"card\"><p><strong>")
        .text(strings::OWN_KEY_FINGERPRINT)
        .raw("</strong></p><p><code>")
        .text(&full_fingerprint(digest))
        .raw("</code></p><p>")
        .text(strings::OWN_KEY_REMOVE_EFFECT)
        .raw("</p><form method=\"post\" action=\"/settings/update/key/remove\" class=\"fields\"><input type=\"hidden\" name=\"")
        .text(strings::F_KEY_CONFIRM)
        .raw("\" value=\"1\"><button type=\"submit\" class=\"danger\">")
        .text(strings::OWN_KEY_REMOVE_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/update\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    page(strings::OWN_KEY_REMOVE_TITLE, &main, readouts, None)
}
