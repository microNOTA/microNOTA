// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Data page: what the data file holds and the
//! button that downloads it, and the card on the Settings page that leads here. Server-rendered:
//! the button is a link and needs no script. Export everything and Import data
//! follow it.

use super::{layout_more, strings, Readouts, Section};
use crate::backend::ArchiveSize;
use crate::html::Html;

/// `GET /data`. `size` is the archive's weight from the list (`None`: the list cannot be read).
pub fn page(readouts: &Readouts, size: Option<&ArchiveSize>) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::DATA_TITLE)
        .raw("</h1><p class=\"lede\">")
        .text(strings::DATA_LEDE)
        .raw("</p><section class=\"card\" id=\"export\"><h2>")
        .text(strings::DATA_EXPORT_TITLE)
        .raw("</h2><p>")
        .text(strings::DATA_EXPORT_NOTE)
        .raw("</p><p class=\"note\">")
        .text(strings::DATA_EXPORT_SECRETS)
        .raw("</p><p class=\"hint\">")
        .text(strings::DATA_EXPORT_WAIT)
        .raw("</p><div class=\"actions\"><a class=\"button\" href=\"/data/export\" download>")
        .text(strings::DATA_EXPORT_BUTTON)
        .raw("</a></div></section>");
    everything(&mut main, size);
    import_box(&mut main);
    layout_more(
        Some(Section::Settings),
        strings::DATA_TITLE,
        None,
        readouts,
        &main,
    )
}

/// Export everything: the size first, then what the archive holds, how to bring the
/// recordings back and the button.
fn everything(main: &mut Html, size: Option<&ArchiveSize>) {
    main.raw("<section class=\"card\" id=\"everything\"><h2>")
        .text(strings::DATA_ALL_TITLE)
        .raw("</h2><p class=\"size\">")
        .text(&strings::data_all_size(size))
        .raw("</p><p>")
        .text(strings::DATA_ALL_NOTE)
        .raw("</p><h3>")
        .text(strings::DATA_RESTORE_TITLE)
        .raw("</h3><p class=\"note\">")
        .text(strings::DATA_RESTORE_NOTE)
        .raw("</p><p class=\"hint\">")
        .text(strings::DATA_ALL_WAIT)
        .raw("</p><div class=\"actions\"><a class=\"button\" href=\"/data/export.tar\" download>")
        .text(strings::DATA_ALL_BUTTON)
        .raw("</a></div></section>");
}

/// Import data: the form is shown by `more.js`, which sends the file as JSON (the
/// request is read in pieces and is no form body), so without the script there is only a note.
fn import_box(main: &mut Html) {
    main.raw("<section class=\"card\" id=\"import\"><h2>")
        .text(strings::DATA_IMPORT_TITLE)
        .raw("</h2><p>")
        .text(strings::DATA_IMPORT_NOTE)
        .raw("</p><p class=\"note\">")
        .text(strings::DATA_IMPORT_SECRETS)
        .raw("</p><form data-import hidden><label for=\"import-file\">")
        .text(strings::DATA_IMPORT_FILE)
        .raw("</label><input id=\"import-file\" type=\"file\" accept=\".json,application/json\" required>")
        .raw("<div class=\"actions\"><button type=\"submit\">")
        .text(strings::DATA_IMPORT_BUTTON)
        .raw("</button></div></form><p class=\"note\" data-import-result role=\"status\" hidden data-wait=\"")
        .text(strings::DATA_IMPORT_WAIT)
        .raw("\" data-failed=\"")
        .text(strings::DATA_IMPORT_FAILED)
        .raw("\"></p><noscript><p class=\"note\">")
        .text(strings::DATA_IMPORT_SCRIPT)
        .raw("</p></noscript></section>");
}

/// The card on the Settings page: a link to the page.
pub fn card(main: &mut Html) {
    main.raw("<section class=\"card\" id=\"data\"><h2>")
        .text(strings::DATA_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::DATA_CARD_NOTE)
        .raw("</p><div class=\"actions\"><a class=\"button\" href=\"/data\">")
        .text(strings::DATA_CARD_OPEN)
        .raw("</a></div></section>");
}
