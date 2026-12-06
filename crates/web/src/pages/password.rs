// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Password and API group of the settings page, the question of a removal and the page that
//! shows a new token once. Server-rendered: every form works without a script (`/a/more.js` only
//! shows the copy button). No password, hash or token text is in any value or message here but the
//! new token on its one answer page.
//!
//! The Password and API group of Settings: `password::{View, Refusal, group, confirm_remove, token_made}` and
//! `settings::Groups`.

use nota_core::auth::{ApiToken, AuthError};
use nota_core::params::P_API_TOKENS;
use nota_core::time::UnixSecs;
use nota_core::tz::TzRule;

use super::{form_error, layout, layout_more, strings, Readouts, Section};
use crate::html::Html;

/// What the group shows of the password and the tokens: no hash, no token text.
#[derive(Debug, Clone, Default)]
pub struct View {
    pub password_set: bool,
    pub tokens: Vec<ApiToken>,
}

/// A request the group refused, shown again with its reason; what was typed as a password never is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal<'a> {
    /// The current password was missing or wrong.
    Current,
    /// The two new passwords differ.
    Mismatch,
    /// The password form failed on the device's rules (`AuthError`).
    Password(AuthError),
    /// A token that could not be made, with the name as typed.
    Token { name: &'a str, reason: AuthError },
}

impl Refusal<'_> {
    pub(super) fn words(self) -> String {
        match self {
            Refusal::Current => strings::PW_WRONG_CURRENT.to_string(),
            Refusal::Mismatch => strings::PW_MISMATCH.to_string(),
            Refusal::Password(reason) | Refusal::Token { reason, .. } => {
                strings::auth_reason(reason)
            }
        }
    }
}

/// The group.
pub fn group(main: &mut Html, view: &View, tz: &TzRule, refusal: Option<Refusal<'_>>) {
    main.raw("<section class=\"card\" id=\"password\"><h2>")
        .text(strings::PW_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::PW_NOTE)
        .raw("</p><p><strong>")
        .text(if view.password_set {
            strings::PW_IS_SET
        } else {
            strings::PW_NOT_SET
        })
        .raw("</strong></p>");
    if let Some(r @ (Refusal::Current | Refusal::Mismatch | Refusal::Password(_))) = refusal {
        form_error(main, &strings::pw_not_saved(r.words()));
    }
    password_form(main, view);
    if view.password_set {
        main.raw(
            "<div class=\"actions\"><a class=\"button danger\" href=\"/settings/password/remove\">",
        )
        .text(strings::PW_REMOVE)
        .raw("</a><form method=\"post\" action=\"/logout\"><button type=\"submit\">")
        .text(strings::PW_LOGOUT)
        .raw("</button></form></div>");
    }
    tokens(main, view, tz, refusal);
    main.raw("</section>");
}

fn password_form(main: &mut Html, view: &View) {
    main.raw("<form method=\"post\" action=\"/settings/password\" class=\"fields\">");
    if view.password_set {
        password_field(
            main,
            strings::ID_PW_CURRENT,
            strings::F_PW_CURRENT,
            strings::PW_LABEL_CURRENT,
            strings::AUTOCOMPLETE_CURRENT,
        );
    }
    password_field(
        main,
        strings::ID_PW_NEW,
        strings::F_PW_NEW,
        strings::PW_LABEL_NEW,
        strings::AUTOCOMPLETE_NEW,
    );
    password_field(
        main,
        strings::ID_PW_AGAIN,
        strings::F_PW_AGAIN,
        strings::PW_LABEL_AGAIN,
        strings::AUTOCOMPLETE_NEW,
    );
    main.raw("<p class=\"hint\">").text(&strings::pw_hint_min());
    if view.password_set {
        main.raw(" ").text(strings::PW_CHANGE_NOTE);
    }
    main.raw("</p><button type=\"submit\">")
        .text(if view.password_set {
            strings::PW_CHANGE
        } else {
            strings::PW_SAVE
        })
        .raw("</button></form>");
}

pub(super) fn password_field(
    main: &mut Html,
    id: &str,
    name: &str,
    label: &str,
    autocomplete: &str,
) {
    main.raw("<label for=\"")
        .text(id)
        .raw("\">")
        .text(label)
        .raw("</label><input id=\"")
        .text(id)
        .raw("\" name=\"")
        .text(name)
        .raw("\" type=\"password\" required autocomplete=\"")
        .text(autocomplete)
        .raw("\">");
}

/// The tokens: the list, revoke, and the form that makes one (only with a password and room).
fn tokens(main: &mut Html, view: &View, tz: &TzRule, refusal: Option<Refusal<'_>>) {
    main.raw("<h3>").text(strings::TOKENS_TITLE).raw("</h3>");
    let typed = match refusal {
        Some(Refusal::Token { name, reason }) => {
            form_error(main, &strings::pw_not_saved(strings::auth_reason(reason)));
            name
        }
        _ => "",
    };
    if !view.password_set {
        main.raw("<p>")
            .text(strings::TOKENS_NEED_PASSWORD)
            .raw("</p>");
        return;
    }
    if view.tokens.is_empty() {
        main.raw("<p>").text(strings::TOKENS_NONE).raw("</p>");
    } else {
        main.raw("<ul class=\"networks\">");
        for token in &view.tokens {
            token_row(main, token, tz);
        }
        main.raw("</ul>");
    }
    if view.tokens.len() >= P_API_TOKENS {
        main.raw("<p class=\"note\">")
            .text(strings::TOKENS_FULL)
            .raw("</p>");
        return;
    }
    main.raw("<form method=\"post\" action=\"/settings/tokens\" class=\"fields\">")
        .raw("<label for=\"token-name\">")
        .text(strings::TOKEN_LABEL_NAME)
        .raw("</label><input id=\"token-name\" name=\"")
        .text(strings::F_TOKEN_NAME)
        .raw("\" maxlength=\"")
        .display(nota_core::auth::token::NAME_MAX)
        .raw("\" required autocomplete=\"off\" spellcheck=\"false\" aria-describedby=\"token-name-hint\" value=\"")
        .text(typed)
        .raw("\"><p class=\"hint\" id=\"token-name-hint\">")
        .text(strings::TOKEN_HINT_NAME)
        .raw("</p><p class=\"hint\">")
        .text(strings::TOKEN_HINT_SCOPE)
        .raw("</p><button type=\"submit\" name=\"")
        .text(strings::F_TOKEN_SCOPE)
        .raw("\" value=\"")
        .text(strings::SCOPE_READ)
        .raw("\">")
        .text(strings::TOKEN_MAKE)
        .raw("</button> <button type=\"submit\" class=\"danger\" name=\"")
        .text(strings::F_TOKEN_SCOPE)
        .raw("\" value=\"")
        .text(strings::SCOPE_WRITE)
        .raw("\">")
        .text(strings::TOKEN_MAKE_WRITE)
        .raw("</button></form>");
}

fn token_row(main: &mut Html, token: &ApiToken, tz: &TzRule) {
    let local = |stamp: u32| UnixSecs::from_stamp(stamp).and_then(|at| tz.local_from_utc(at));
    main.raw("<li><span class=\"tokinfo\"><strong>")
        .text(token.name())
        .raw("</strong>");
    if token.scope() == nota_core::auth::Scope::Write {
        main.raw("<span class=\"meta\">")
            .text(strings::TOKEN_IS_WRITE)
            .raw("</span>");
    }
    main.raw("<span class=\"meta\">")
        .text(&strings::token_line(
            local(token.made()).as_ref(),
            local(token.used()).as_ref(),
        ))
        .raw("</span></span><form method=\"post\" action=\"/settings/tokens/revoke\"><input type=\"hidden\" name=\"")
        .text(strings::F_TOKEN_NAME)
        .raw("\" value=\"")
        .text(token.name())
        .raw("\"><button type=\"submit\" class=\"danger\">")
        .text(strings::TOKEN_REVOKE)
        .raw("</button></form></li>");
}

/// The question of a removal: what it also revokes, and a post that removes.
pub fn confirm_remove(tokens: usize, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::PW_REMOVE_TITLE)
        .raw("</h1><section class=\"card\">");
    if let Some(sentence) = strings::pw_remove_tokens(tokens) {
        main.raw("<p><strong>").text(&sentence).raw("</strong></p>");
    }
    main.raw("<p>")
        .text(strings::PW_REMOVE_NOTE)
        .raw("</p><form method=\"post\" action=\"/settings/password/remove\">")
        .raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::PW_REMOVE_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/access#password\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::PW_REMOVE_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The question before a write token is made: what it allows, and a post that makes it.
pub fn confirm_write_token(name: &str, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::TOKEN_WRITE_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::TOKEN_WRITE_NOTE)
        .raw("</p><form method=\"post\" action=\"/settings/tokens\"><input type=\"hidden\" name=\"")
        .text(strings::F_TOKEN_NAME)
        .raw("\" value=\"")
        .text(name)
        .raw("\"><input type=\"hidden\" name=\"")
        .text(strings::F_TOKEN_SCOPE)
        .raw("\" value=\"")
        .text(strings::SCOPE_WRITE)
        .raw("\"><input type=\"hidden\" name=\"")
        .text(strings::F_TOKEN_CONFIRM)
        .raw("\" value=\"1\"><button type=\"submit\" class=\"danger\">")
        .text(strings::TOKEN_WRITE_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/access#password\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::TOKEN_WRITE_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The one page that shows a new token; `more.js` adds a copy button.
pub fn token_made(token: &str, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::TOKEN_MADE_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::TOKEN_MADE_NOTE)
        .raw("</p><p><code class=\"tok\" id=\"new-token\">")
        .text(token)
        .raw("</code></p><div class=\"actions\"><button type=\"button\" class=\"button\" hidden data-copy=\"new-token\" data-done=\"")
        .text(strings::TOKEN_COPIED)
        .raw("\">")
        .text(strings::TOKEN_COPY)
        .raw("</button><a class=\"button\" href=\"/settings/access#password\">")
        .text(strings::TOKEN_MADE_BACK)
        .raw("</a></div></section>");
    layout_more(
        Some(Section::Settings),
        strings::TOKEN_MADE_TITLE,
        None,
        readouts,
        &main,
    )
}
