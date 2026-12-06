// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The login page and the closed page:
//! what a visitor sees before the password. No rail, no readouts, no script: the form is a plain
//! `POST /login` and works without one.
//!
//! `layout_bare` and `.bare` in `more.css` give the page its plain layout.

use super::layout::layout_bare;
use super::{form_error, strings};
use crate::html::Html;

/// Why the form is shown again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Wrong,
    /// The sentence that says until when (or for how long) the login waits.
    Locked(String),
    /// The login could not be started (no session could be opened).
    Failed,
}

/// The login form; `next` is where the browser goes after it (a path the route has checked).
pub fn page(next: Option<&str>, refusal: Option<&Refusal>) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::LOGIN_TITLE)
        .raw("</h1><p class=\"lede\">")
        .text(strings::LOGIN_LEDE)
        .raw("</p>");
    match refusal {
        Some(Refusal::Wrong) => form_error(&mut main, strings::LOGIN_WRONG),
        Some(Refusal::Locked(text)) => form_error(&mut main, text),
        Some(Refusal::Failed) => form_error(&mut main, strings::LOGIN_FAILED),
        None => {}
    }
    main.raw("<form method=\"post\" action=\"/login\" class=\"fields\">")
        .raw("<label for=\"login-password\">")
        .text(strings::LOGIN_LABEL)
        .raw("</label><input id=\"login-password\" name=\"")
        .text(strings::F_PASSWORD)
        .raw("\" type=\"password\" required autofocus autocomplete=\"current-password\">");
    if let Some(next) = next {
        main.raw("<input type=\"hidden\" name=\"")
            .text(strings::F_NEXT)
            .raw("\" value=\"")
            .text(next)
            .raw("\">");
    }
    main.raw("<button type=\"submit\">")
        .text(strings::LOGIN_SUBMIT)
        .raw("</button></form>");
    layout_bare(strings::LOGIN_TITLE, &main)
}

/// The page that stays when the stored password could not be read (fail closed).
pub fn closed() -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CLOSED_TITLE)
        .raw("</h1><p>")
        .text(strings::CLOSED_TEXT)
        .raw("</p>");
    layout_bare(strings::CLOSED_TITLE, &main)
}
