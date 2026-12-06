// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Advanced section: the draw mode,
//! read-only, and the block that ends the page, a link to the first question of the reset.

use nota_core::settings::DrawMode;

use crate::html::Html;
use crate::pages::strings;

pub(super) fn section(main: &mut Html, draw: DrawMode) {
    main.raw("<section class=\"card\" id=\"draw\"><p><span class=\"lbl\">")
        .text(strings::ROW_DRAW_MODE)
        .raw("</span> <strong>")
        .text(strings::draw_word(draw))
        .raw("</strong> <span class=\"hint\">")
        .text(strings::DRAW_MODE_NOTE)
        .raw("</span></p></section>");
    reset_block(main);
}

/// The block that ends the page: a link to the first question.
fn reset_block(main: &mut Html) {
    main.raw("<section class=\"card\" id=\"reset\"><h2>")
        .text(strings::RESET_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::RESET_NOTE)
        .raw("</p><div class=\"actions\"><a class=\"button danger\" href=\"/settings/reset\">")
        .text(strings::RESET_OPEN)
        .raw("</a></div></section>");
}
