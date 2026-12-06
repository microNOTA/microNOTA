// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in's parts of the Connections group and the back page: the client ids with the two guides (the exact redirect
//! address and the permissions), what the group says while a sign-in waits, redeems or was refused, with the field to paste the
//! address the browser ended on, and the fixed back page the forwarding page lands on.
//!
//! **No page echoes a secret**: Google's client secret has a write-only field that is always empty, and the back page is one
//! constant: its script reads the code from the address in the browser and posts it to the device, so no source this server
//! sends ever holds one. Every form works without a script except the back page.
//!
//! `apps`, `status` and `guide` are called by `conn.rs`; the routes are `routes/connect.rs` and `routes/conn.rs`; the texts
//! are `pages/strings/conn_sign.rs`.

use nota_core::connect::oauth::{Connect, Scopes, FORWARDING_PAGE};
use nota_core::connect::{ClientIds, Kind, SignRefusal, SignView, CLIENT_ID_MAX, TENANT_MAX};
use nota_core::params::P_CONN_PASS_MAX;

use super::strings;
use crate::html::Html;

/// `GET /connect/back`: nothing of the device, nothing of the query.
pub fn back_page() -> Html {
    let mut page = Html::new();
    page.raw("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"referrer\" content=\"no-referrer\"><title>")
        .text(strings::BACK_TITLE)
        .raw("</title></head><body><p id=\"w\">")
        .text(strings::BACK_WORKING)
        .raw("</p><p id=\"x\" hidden>")
        .text(strings::BACK_NOTHING)
        .raw("</p><noscript><p>")
        .text(strings::BACK_NO_SCRIPT)
        .raw("</p></noscript><form id=\"f\" method=\"post\" action=\"/connect/finish\"><input type=\"hidden\" name=\"")
        .text(strings::F_SIGN_CODE)
        .raw("\"><input type=\"hidden\" name=\"")
        .text(strings::F_SIGN_STATE)
        .raw("\"><input type=\"hidden\" name=\"")
        .text(strings::F_SIGN_ERROR)
        .raw("\"></form><script>")
        .raw(strings::BACK_SCRIPT)
        .raw("</script></body></html>");
    page
}

/// What the group says of a sign-in under way: waiting (with the field for the pasted address), redeeming, or refused.
pub fn status(main: &mut Html, view: &SignView) {
    match view {
        SignView::Idle => {}
        SignView::Waiting(connect) => waiting(main, *connect),
        SignView::Redeeming(connect) => {
            main.raw("<p class=\"progress\" role=\"status\"><strong>")
                .text(&sign_for(*connect))
                .raw("</strong> ")
                .text(strings::SIGN_REDEEMING)
                .raw("</p>");
        }
        SignView::Refused { connect, why } => {
            main.raw("<p class=\"error\" role=\"alert\"><strong>")
                .text(strings::SIGN_REFUSED_TITLE)
                .raw("</strong> ")
                .text(&sign_for(*connect))
                .raw(". ")
                .text(strings::sign_refusal(why));
            if let SignRefusal::Other(word) = why {
                main.raw(" ").text(word.as_str());
            }
            main.raw("</p>");
        }
    }
}

fn sign_for(connect: Connect) -> String {
    strings::sign_for(connect.slot, connect.kind, connect.both)
}

fn waiting(main: &mut Html, connect: Connect) {
    main.raw("<div class=\"card\"><p class=\"progress\" role=\"status\"><strong>")
        .text(&sign_for(connect))
        .raw("</strong> ")
        .text(strings::SIGN_WAITING)
        .raw("</p><h4>")
        .text(strings::SIGN_PASTE_TITLE)
        .raw("</h4><p class=\"hint\">")
        .text(strings::SIGN_PASTE_HINT)
        .raw("</p><form method=\"post\" action=\"/connect/paste\" class=\"fields\"><label for=\"sg-paste\">")
        .text(strings::SIGN_PASTE_LABEL)
        .raw("</label><input id=\"sg-paste\" name=\"")
        .text(strings::F_SIGN_ADDRESS)
        .raw("\" type=\"text\" maxlength=\"2048\" required autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\"><button type=\"submit\">")
        .text(strings::SIGN_PASTE_BUTTON)
        .raw("</button></form></div>");
}

/// The client ids, one form per provider with its guide.
pub fn apps(main: &mut Html, ids: &ClientIds) {
    main.raw("<h3>")
        .text(strings::SIGN_APPS_TITLE)
        .raw("</h3><p class=\"note\">")
        .text(strings::SIGN_APPS_NOTE)
        .raw("</p>");
    for kind in [Kind::Google, Kind::Microsoft] {
        app(main, kind, ids);
        guide(main, kind);
    }
}

fn app(main: &mut Html, kind: Kind, ids: &ClientIds) {
    let word = kind.word();
    main.raw("<form method=\"post\" action=\"/settings/conn/")
        .text(word)
        .raw("\" class=\"fields\"><h4>")
        .text(strings::conn_kind(kind))
        .raw("</h4><label for=\"sg-")
        .text(word)
        .raw("-id\">")
        .text(strings::SIGN_CLIENT_ID)
        .raw("</label><input id=\"sg-")
        .text(word)
        .raw("-id\" name=\"")
        .text(strings::F_SIGN_CLIENT)
        .raw("\" type=\"text\" maxlength=\"")
        .display(CLIENT_ID_MAX)
        .raw("\" autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"")
        .text(ids.get(kind).unwrap_or(""))
        .raw("\"><p class=\"hint\">")
        .text(if ids.get(kind).is_some() {
            strings::SIGN_CLIENT_ID_HINT
        } else {
            strings::SIGN_NOT_SET
        })
        .raw("</p>");
    match kind {
        Kind::Microsoft => tenant(main, ids),
        _ => secret(main, ids),
    }
    main.raw("<button type=\"submit\">")
        .text(strings::SIGN_SAVE)
        .raw("</button></form>");
}

fn tenant(main: &mut Html, ids: &ClientIds) {
    main.raw("<label for=\"sg-microsoft-tenant\">")
        .text(strings::SIGN_TENANT)
        .raw("</label><input id=\"sg-microsoft-tenant\" name=\"")
        .text(strings::F_SIGN_TENANT)
        .raw("\" type=\"text\" maxlength=\"")
        .display(TENANT_MAX)
        .raw("\" autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\" value=\"")
        .text(ids.tenant())
        .raw("\"><p class=\"hint\">")
        .text(strings::SIGN_TENANT_HINT)
        .raw("</p>");
}

fn secret(main: &mut Html, ids: &ClientIds) {
    main.raw("<label for=\"sg-google-secret\">")
        .text(strings::SIGN_SECRET)
        .raw("</label><input id=\"sg-google-secret\" name=\"")
        .text(strings::F_SIGN_SECRET)
        .raw("\" type=\"password\" maxlength=\"")
        .display(P_CONN_PASS_MAX)
        .raw("\" autocomplete=\"off\" autocapitalize=\"none\" spellcheck=\"false\"><p class=\"hint\">")
        .text(strings::SIGN_SECRET_HINT);
    if ids.google_secret() {
        main.raw(" ").text(strings::SIGN_SECRET_STORED);
    }
    main.raw("</p>");
}

/// The short guide of a provider: how to make the client, the exact redirect address and the permissions.
pub fn guide(main: &mut Html, kind: Kind) {
    let (title, text) = match kind {
        Kind::Google => (strings::SIGN_GUIDE_GOOGLE_TITLE, strings::SIGN_GUIDE_GOOGLE),
        Kind::Microsoft => (
            strings::SIGN_GUIDE_MICROSOFT_TITLE,
            strings::SIGN_GUIDE_MICROSOFT,
        ),
        Kind::CalDav => return,
    };
    main.raw("<details><summary>")
        .text(title)
        .raw("</summary><p>")
        .text(text)
        .raw("</p><p>")
        .text(strings::SIGN_GUIDE_REDIRECT)
        .raw(" <code>")
        .text(FORWARDING_PAGE)
        .raw("</code></p><p>")
        .text(strings::SIGN_GUIDE_SCOPES)
        .raw(" <code>")
        .text(&Scopes::Both.of(kind).unwrap_or_default())
        .raw("</code></p></details>");
}
