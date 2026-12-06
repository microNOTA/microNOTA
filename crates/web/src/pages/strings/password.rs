// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Password and API group on the page: the paragraph that says what the password
//! does and does not protect, the forms, the token list, the question of a removal and the page
//! that shows a new token once. Part of [`super`] (re-exported there): the literal test of
//! `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table.

use std::fmt::Display;

use nota_core::auth::{AuthError, PasswordError, TokenError};
use nota_core::format::fmt_date_time;
use nota_core::params::{P_API_TOKENS, P_AUTH_MIN};
use nota_core::time::LocalTime;

/// The message codes of the redirects (the notices are in `pages/mod.rs`).
pub const MSG_PASSWORD_SAVED: &str = "password-saved";
pub const MSG_PASSWORD_REMOVED: &str = "password-removed";
pub const MSG_TOKEN_REVOKED: &str = "token-revoked";
pub const MSG_TOKEN_GONE: &str = "token-gone";
pub const NOTICE_PASSWORD_SAVED: &str =
    "The page password was saved. Everyone is logged out, you too: log in with the new password.";
pub const NOTICE_PASSWORD_REMOVED: &str =
    "The page password was removed, and every API token with it.";
pub const NOTICE_TOKEN_REVOKED: &str = "The token was revoked. It is refused from now on.";
pub const NOTICE_TOKEN_GONE: &str = "There is no token of that name.";

/// The form's field names: the page writes them and the route reads them.
pub const F_PW_CURRENT: &str = "current";
pub const F_PW_NEW: &str = "password";
pub const F_PW_AGAIN: &str = "again";
pub const F_TOKEN_NAME: &str = "name";
pub const F_TOKEN_SCOPE: &str = "scope";
pub const F_TOKEN_CONFIRM: &str = "confirm";
pub const SCOPE_READ: &str = "read";
pub const SCOPE_WRITE: &str = "write";
/// The inputs' ids and the `autocomplete` words that make a password manager do the right thing.
pub const ID_PW_CURRENT: &str = "pw-current";
pub const ID_PW_NEW: &str = "pw-new";
pub const ID_PW_AGAIN: &str = "pw-again";
pub const AUTOCOMPLETE_CURRENT: &str = "current-password";
pub const AUTOCOMPLETE_NEW: &str = "new-password";

/// The group.
pub const PW_TITLE: &str = "Password and API";
pub const PW_NOTE: &str = "This page is plain HTTP, so the password and the API tokens cross your home network unencrypted. The password keeps out other people on the network who do not listen to its traffic, from this page and from the API. It does not protect against someone who reads the network's traffic, or against someone who has the device in hand: RESET on the device clears the password and every token.";
pub const PW_IS_SET: &str = "A page password is set.";
pub const PW_NOT_SET: &str = "No page password is set.";
pub const PW_LABEL_CURRENT: &str = "Current password";
pub const PW_LABEL_NEW: &str = "New password";
pub const PW_LABEL_AGAIN: &str = "New password again";
pub const PW_SAVE: &str = "Set password";
pub const PW_CHANGE: &str = "Change password";
pub const PW_CHANGE_NOTE: &str = "Changing the password logs everyone out, you too.";
pub const PW_REMOVE: &str = "Remove password";
pub const PW_LOGOUT: &str = "Log out";

/// The question of a removal.
pub const PW_REMOVE_TITLE: &str = "Remove the page password?";
pub const PW_REMOVE_NOTE: &str =
    "Anyone on this network can then use this page while web mode runs.";
pub const PW_REMOVE_YES: &str = "Remove the password";

/// The tokens.
pub const TOKENS_TITLE: &str = "API tokens";
pub const TOKENS_NEED_PASSWORD: &str = "A token can be made only while a page password is set.";
pub const TOKENS_NONE: &str = "No token has been made.";
pub const TOKENS_FULL: &str = "The most tokens are made: revoke one to make another.";
pub const TOKEN_LABEL_NAME: &str = "Name of the new token";
pub const TOKEN_HINT_NAME: &str =
    "What the token is for, for example the name of the program that uses it.";
pub const TOKEN_MAKE: &str = "Make token";
pub const TOKEN_MAKE_WRITE: &str = "Make write token";
pub const TOKEN_HINT_SCOPE: &str = "A token reads the device's data. A write token can also change and delete its tasks, events, projects, tags and memos.";
pub const TOKEN_IS_WRITE: &str = "can write";

/// The question before a write token is made.
pub const TOKEN_WRITE_TITLE: &str = "Make a token that can write?";
pub const TOKEN_WRITE_NOTE: &str = "Any program that has this token can change and delete the tasks, events, projects, tags and memos of this device, over plain HTTP on your home network. It cannot read or change the password, the keys, the settings or the other tokens. Keep a backup (the data file under Data) and revoke the token here when it is no longer needed.";
pub const TOKEN_WRITE_YES: &str = "Make the write token";
pub const TOKEN_REVOKE: &str = "Revoke";

/// The page that shows a new token.
pub const TOKEN_MADE_TITLE: &str = "New API token";
pub const TOKEN_MADE_NOTE: &str = "Copy it now. It is shown only once and cannot be shown again; if it is lost, revoke it and make another.";
pub const TOKEN_COPY: &str = "Copy";
pub const TOKEN_COPIED: &str = "Copied";
pub const TOKEN_MADE_BACK: &str = "Back to the settings";

/// `Removing the password also revokes 2 API tokens.`; the sentence is left out with no tokens.
pub fn pw_remove_tokens(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("Removing the password also revokes 1 API token.".to_string()),
        n => Some(format!(
            "Removing the password also revokes {n} API tokens."
        )),
    }
}

/// `Not saved: the password needs at least 8 characters.`
pub fn pw_not_saved(reason: impl Display) -> String {
    format!("Not saved: {reason}.")
}

pub fn pw_hint_min() -> String {
    format!("At least {P_AUTH_MIN} characters.")
}

pub const PW_WRONG_CURRENT: &str = "the current password is not right";
pub const PW_MISMATCH: &str = "the two new passwords differ";
pub const PW_NO_CURRENT: &str = "the current password is needed";

/// The words of a refusal; `AuthError` has no `Display` of its own.
pub fn auth_reason(error: AuthError) -> String {
    match error {
        AuthError::Password(PasswordError::TooShort) => {
            format!("the password needs at least {P_AUTH_MIN} characters")
        }
        AuthError::Token(TokenError::Full) => {
            format!("at most {P_API_TOKENS} tokens can exist, revoke one first")
        }
        AuthError::Token(TokenError::NameEmpty) => "the token needs a name".to_string(),
        AuthError::Token(TokenError::NameInvalid) => {
            "the name is too long or has a control character".to_string()
        }
        AuthError::Token(TokenError::NameTaken) => "a token of that name exists".to_string(),
        AuthError::NoPassword => {
            "a token can be made only while a page password is set".to_string()
        }
        AuthError::NoSuchToken => "there is no token of that name".to_string(),
        AuthError::Failed => "the device could not store it".to_string(),
    }
}

/// `Made Thu 22 Oct 14:32, last used never` (the stamps are UTC seconds, `0` = unknown or never).
pub fn token_line(made: Option<&LocalTime>, used: Option<&LocalTime>) -> String {
    let made = made.map_or_else(|| "at an unknown time".to_string(), fmt_date_time);
    let used = used.map_or_else(|| "never".to_string(), fmt_date_time);
    format!("Made {made}, last used {used}")
}
