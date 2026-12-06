// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Access section: the page password and the
//! API tokens (the MCP server uses the tokens). No password applies in setup mode:
//! the section has nothing to offer there.

use super::Refused;
use crate::backend::SettingsView;
use crate::html::Html;
use crate::pages::password;

pub(super) fn section(
    main: &mut Html,
    auth: &password::View,
    view: &SettingsView,
    refused: Option<Refused<'_>>,
) {
    if view.setup {
        return;
    }
    let refusal = match refused {
        Some(Refused::Password(refusal)) => Some(refusal),
        _ => None,
    };
    password::group(main, auth, &view.tz(), refusal);
}
