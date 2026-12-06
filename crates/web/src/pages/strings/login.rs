// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the login: the form, the wait after
//! too many wrong passwords and the closed page. Part of [`super`] (re-exported there): the literal
//! test of `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table.

/// The form's field names: the page writes them and the route reads them.
pub const F_PASSWORD: &str = "password";
pub const F_NEXT: &str = "next";

pub const LOGIN_TITLE: &str = "Log in";
pub const LOGIN_LEDE: &str = "This device asks for its page password.";
pub const LOGIN_LABEL: &str = "Password";
pub const LOGIN_SUBMIT: &str = "Log in";
pub const LOGIN_WRONG: &str = "That password is not right.";
pub const LOGIN_FAILED: &str = "The login could not be started. Try again.";
pub const CLOSED_TITLE: &str = "Page closed";
pub const CLOSED_TEXT: &str = "The page password could not be read, so the page stays closed. Close web mode on the device and open it again. If it stays closed, RESET on the device clears the password.";

/// The wait after too many wrong passwords: until a time of day when the clock is set, else the
/// minutes left (rounded up).
pub fn login_locked(until: Option<&str>, minutes: u64) -> String {
    match until {
        Some(time) => format!("Too many wrong passwords. Try again after {time}."),
        None if minutes <= 1 => "Too many wrong passwords. Try again in a minute.".to_string(),
        None => format!("Too many wrong passwords. Try again in {minutes} minutes."),
    }
}
