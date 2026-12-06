// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The import's preview and the pages after it: what the merge would do (counts added, updated and
//! left out, the left out titles), the offer to download the current data first, the box for the
//! file's settings, and, once applied, the secrets the file never held. Server-rendered; every word
//! of the file (a title) goes through [`Html::text`].
//!
//! The preview shows counts added/updated/left out, the left-out titles, Download the current data first, and
//! the settings box ticked only for a restore.

use nota_core::data::import::{Mode, Which};

use super::{layout, layout_more, strings, Readouts, Section};
use crate::backend::Kept;
use crate::html::Html;

/// The left out titles listed; the rest is counted.
const SHOWN_MAX: usize = 50;

/// `GET /data/import/preview`: the plan kept, with the form that applies it.
pub fn preview(kept: &Kept, readouts: &Readouts) -> Html {
    let plan = &kept.plan;
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::IMPORT_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::import_mode(plan.mode()))
        .raw("</p><ul class=\"changes\">");
    for (label, counts) in [
        (strings::IMPORT_ADDED, plan.added()),
        (strings::IMPORT_UPDATED, plan.updated()),
    ] {
        line(&mut main, label, &strings::import_counts(&counts));
    }
    line(
        &mut main,
        strings::IMPORT_SKIPPED,
        &plan.skipped_len().to_string(),
    );
    main.raw("</ul>");
    if plan.questions_left_out() > 0 {
        main.raw("<p class=\"note\">")
            .text(&strings::import_questions_left_out(
                plan.questions_left_out(),
            ))
            .raw("</p>");
    }
    skipped(&mut main, kept);
    let settings = plan.settings();
    let has_settings = !settings.changes.is_empty() || settings.outlet.is_some();
    if !plan.changes_agenda() && !has_settings {
        main.raw("<p>")
            .text(strings::IMPORT_NOTHING)
            .raw("</p><p><a class=\"button\" href=\"/data\">")
            .text(strings::CANCEL)
            .raw("</a></p></section>");
        return layout_more(
            Some(Section::Settings),
            strings::IMPORT_TITLE,
            None,
            readouts,
            &main,
        );
    }
    main.raw("<p class=\"note\">")
        .text(strings::IMPORT_DOWNLOAD_NOTE)
        .raw("</p><p><a class=\"button\" href=\"/data/export\" download>")
        .text(strings::IMPORT_DOWNLOAD_FIRST)
        .raw("</a></p><form method=\"post\" action=\"/data/import/apply\" class=\"fields\">")
        .raw("<input type=\"hidden\" name=\"")
        .text(strings::F_IMPORT_PLAN)
        .raw("\" value=\"")
        .text(&kept.number.to_string())
        .raw("\">");
    if has_settings {
        // ticked for a restore (a device with nothing to lose), not for a merge
        let ticked = plan.mode() == Mode::Restore;
        main.raw("<label class=\"chk\"><input type=\"checkbox\" name=\"")
            .text(strings::F_IMPORT_SETTINGS)
            .raw("\" value=\"1\"");
        if ticked {
            main.raw(" checked");
        }
        main.raw("><span>")
            .text(strings::IMPORT_SETTINGS)
            .raw("</span></label><p class=\"hint\">")
            .text(strings::IMPORT_SETTINGS_NOTE)
            .raw("</p>");
    }
    main.raw("<div class=\"actions\"><button type=\"submit\">")
        .text(strings::IMPORT_APPLY)
        .raw("</button> <a class=\"button\" href=\"/data\">")
        .text(strings::CANCEL)
        .raw("</a></div></form></section>");
    layout_more(
        Some(Section::Settings),
        strings::IMPORT_TITLE,
        None,
        readouts,
        &main,
    )
}

fn line(main: &mut Html, label: &str, value: &str) {
    main.raw("<li><span class=\"lbl\">")
        .text(label)
        .raw("</span> ")
        .text(value)
        .raw("</li>");
}

/// The titles of the items left out, with the reason, up to [`SHOWN_MAX`].
fn skipped(main: &mut Html, kept: &Kept) {
    let total = kept.plan.skipped_len();
    if total == 0 {
        return;
    }
    main.raw("<h2>")
        .text(strings::IMPORT_SKIPPED_TITLE)
        .raw("</h2><ul class=\"changes\">");
    for item in kept.plan.skipped().take(SHOWN_MAX) {
        let kind = match item.which {
            Which::Task => strings::IMPORT_KIND_TASK,
            Which::Event => strings::IMPORT_KIND_EVENT,
        };
        main.raw("<li><span class=\"lbl\">")
            .text(kind)
            .raw("</span> ")
            .text(&item.title)
            .raw(" <span class=\"hint\">")
            .text(strings::import_why(item.why))
            .raw("</span></li>");
    }
    if total > SHOWN_MAX {
        main.raw("<li>")
            .text(&strings::import_more(total - SHOWN_MAX))
            .raw("</li>");
    }
    main.raw("</ul>");
}

/// What the apply refused: the plan is stale, too old or not the one held.
pub fn changed(readouts: &Readouts) -> Html {
    notice(strings::IMPORT_CHANGED, true, readouts)
}

/// The card refused the record, or the device did not answer: nothing changed.
pub fn not_saved(readouts: &Readouts) -> Html {
    notice(strings::IMPORT_NOT_SAVED, false, readouts)
}

/// The agenda is still being read from the card.
pub fn busy(readouts: &Readouts) -> Html {
    notice(strings::IMPORT_BUSY, false, readouts)
}

fn notice(words: &str, again: bool, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::IMPORT_TITLE)
        .raw("</h1><section class=\"card\"><p role=\"alert\">")
        .text(words)
        .raw("</p><p><a class=\"button\" href=\"/data#import\">")
        .text(if again {
            strings::IMPORT_AGAIN
        } else {
            strings::BACK_TO_DATA
        })
        .raw("</a></p></section>");
    layout(
        Some(Section::Settings),
        strings::IMPORT_TITLE,
        None,
        readouts,
        &main,
    )
}

/// After the apply: what is on the device, and the secrets it has to be told again.
pub fn done(settings: bool, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::IMPORT_DONE_TITLE)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::IMPORT_DONE)
        .raw("</p>");
    if settings {
        main.raw("<p>")
            .text(strings::IMPORT_DONE_SETTINGS)
            .raw("</p>");
    }
    main.raw("<h2>")
        .text(strings::IMPORT_ASK_TITLE)
        .raw("</h2><p>")
        .text(strings::IMPORT_ASK_NOTE)
        .raw("</p><ul>");
    for (href, words) in strings::IMPORT_ASK {
        main.raw("<li><a href=\"")
            .raw(href)
            .raw("\">")
            .text(words)
            .raw("</a></li>");
    }
    main.raw("</ul></section>");
    layout(
        Some(Section::Settings),
        strings::IMPORT_DONE_TITLE,
        None,
        readouts,
        &main,
    )
}
