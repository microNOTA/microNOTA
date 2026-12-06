// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rows the device and transcription sections share: one form
//! per row, the hidden field carrying the next value of the row's list (the device's A short steps
//! the same way), the whole value a submit button with the device's drawing.

use nota_core::settings::{UiRow, UiSettings};
use nota_core::time::Millis;

use crate::html::Html;
use crate::pages::strings;

/// The value the row's list steps to (the device's rule, `UiSettings::step`).
pub(super) fn next_of(ui: &UiSettings, row: UiRow) -> Millis {
    let next = ui.with(&ui.step(row));
    match row {
        UiRow::Hold => next.hold,
        _ => next.sleep,
    }
}

/// A stepper of a list's length with the current value's cell filled.
pub(super) fn stepper_of<T: Copy + PartialEq>(steps: &[T], current: T) -> Drawing {
    let at = steps
        .iter()
        .position(|&s| s == current)
        .map_or(0, |i| i + 1);
    Drawing::Stepper(at as u8, steps.len() as u8)
}

/// The device's drawing next to a value: a stepper with `on` of `cells` filled, or
/// the toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Drawing {
    Stepper(u8, u8),
    Toggle(bool),
}

fn drawing(main: &mut Html, drawing: Drawing) {
    match drawing {
        Drawing::Stepper(on, cells) => {
            main.raw("<span class=\"stepper\" aria-hidden=\"true\">");
            for cell in 0..cells {
                main.raw(if cell < on {
                    "<i class=\"on\"></i>"
                } else {
                    "<i></i>"
                });
            }
            main.raw("</span>");
        }
        Drawing::Toggle(on) => {
            main.raw(if on {
                "<span class=\"toggle on\" aria-hidden=\"true\"></span>"
            } else {
                "<span class=\"toggle\" aria-hidden=\"true\"></span>"
            });
        }
    }
}

/// One real device row: `field_open` is the hidden input up to its value.
pub(super) fn setting_row(
    main: &mut Html,
    key: &str,
    field_open: &'static str,
    next: &str,
    shown: &str,
    draw: impl Into<Option<Drawing>>,
) {
    row_form(
        main,
        "<form class=\"row srow\" method=\"post\" action=\"/settings/device\">",
        key,
        field_open,
        next,
        shown,
        draw,
    );
}

/// A row that posts its next value to its own form (`form_open`: the device block's, the
/// transcription toggle).
pub(super) fn row_form(
    main: &mut Html,
    form_open: &'static str,
    key: &str,
    field_open: &'static str,
    next: &str,
    shown: &str,
    draw: impl Into<Option<Drawing>>,
) {
    main.raw(form_open)
        .raw(field_open)
        .text(next)
        .raw("\"><span class=\"k lbl\">")
        .text(key)
        .raw("</span><button type=\"submit\" class=\"v lbl\" aria-label=\"")
        .text(strings::NEXT_VALUE)
        .text(key)
        .raw("\"><span>")
        .text(shown)
        .raw("</span>");
    if let Some(draw) = draw.into() {
        drawing(main, draw);
    }
    main.raw("</button></form>");
}
