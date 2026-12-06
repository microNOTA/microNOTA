// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Calendar's week and month views share: the frame with the view's own labels (the chord's word included), the status line of
//! the cursor's date, today's bar and a LABEL text.

use nota_core::format::weekday_name;
use nota_core::nav::{self, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::time::Weekday;
use nota_core::view::{Chrome, DateCell};

use crate::font::Face;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// Today's bar along the top of its cell.
pub(super) const TODAY_H: i32 = 2;

/// The scene with the header (`context` at its right) and the rail of the Calendar, whose labels
/// are `state`'s: the shorts walk the dates, B long opens the day, and the chord's entry names the
/// view it leads to.
pub(super) fn frame(
    state: &LabelState,
    chrome: &Chrome,
    context: &str,
    strings: &Strings,
) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Calendar, state);
    let right = HeaderRight {
        context,
        icon: chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&chrome.battery),
        todo: false,
        glyph: chrome.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, chrome.rail, &right, strings));
    scene
}

/// The status line: the cursor's date and its count.
pub(super) fn status(rail: nav::Rail, cell: &DateCell, strings: &Strings) -> Item {
    shell::status_line(rail, &strings.fmt_cal_status(cell.date, cell.count))
}

/// Today's mark: a 2 px ink bar along the top of its cell, above the cursor's inverted area.
pub(super) fn today_bar(x: i32, y: i32, w: i32) -> Item {
    Item::Rect {
        x: x + 1,
        y,
        w: w - 2,
        h: TODAY_H,
        paint: Paint::Ink,
        outline: false,
    }
}

/// A LABEL line in a column.
pub(super) fn text(x: i32, y: i32, w: i32, align: Align, s: &str) -> Item {
    Item::line(x, y, w, align, Face::Label, s, false)
}

/// The weekday's letter above a column: `M`, `T`, …
pub(super) fn letter(day: Weekday) -> String {
    weekday_name(day).chars().take(1).collect()
}
