// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The screens: each one a pure function from its view to a [`crate::Scene`]
//! of the new vocabulary, drawn inside the shell's content box (`shell::content_box`) with the
//! chrome from `shell::frame`. Standby and the unsupported-hardware screen have no chrome; the
//! toast and the dialog are overlays over the screen they were shown on.

use std::ops::Range;

use crate::components;
use crate::font::Face;
use crate::qr;
use crate::scene::Item;
use crate::shell::Rect;

pub mod about;
mod cal;
pub mod card;
pub mod card_format;
pub mod costs;
pub mod day;
pub mod dialog;
pub mod download;
pub mod drive;
pub mod event;
pub mod hello;
pub mod home;
pub mod lock;
pub mod memo_card;
pub mod memo_detail;
pub mod memos;
pub mod menu;
pub mod month;
pub mod project_list;
pub mod question;
pub mod question_list;
pub mod recording;
pub mod reminder;
pub mod resetting;
pub mod rows;
pub mod settings;
pub mod setup;
pub mod standby;
pub mod task_list;
pub mod toast;
pub mod tutorial;
pub mod undated;
pub mod unsupported;
pub mod update;
pub mod updater;
pub mod web;
pub mod week;
pub mod workbench;

/// The rows of a list of `len` the page holding `cursor` shows, `per_page` to a page. The Menu
/// and Settings turn pages instead of scrolling, so a cursor move inside a page redraws only
/// the two rows it leaves and enters.
pub(crate) fn page(cursor: usize, len: usize, per_page: usize) -> Range<usize> {
    let first = cursor.min(len.saturating_sub(1)) / per_page * per_page;
    first..(first + per_page).min(len)
}

/// The line top that puts the capitals of `face` on the baseline `baseline` (the first pixel
/// row below them), so texts of two faces on one line share it.
pub(crate) fn line_on_baseline(face: Face, baseline: i32) -> i32 {
    let (top, cap) = components::cap_box(face);
    baseline - cap - top
}

/// The QR code of `text` centred in `area`, at the largest module size from `min_px` to
/// [`qr::MAX_MODULE_PX`] whose square, quiet zone included, fits the area; `None` when even
/// `min_px` does not fit and the screen shows the text instead. The quiet zone
/// is paper the area keeps free, so it may reach into the content box's padding.
pub(crate) fn code_in(text: &str, area: Rect, min_px: i32) -> Option<Item> {
    let code = qr::encode(text).ok()?;
    let side = |px| Item::modules_side(code.size(), px, qr::QUIET_MODULES);
    let room = area.w.min(area.h);
    let module_px = (min_px..=qr::MAX_MODULE_PX)
        .rev()
        .find(|&px| side(px) <= room)?;
    let side = side(module_px);
    Some(Item::Modules {
        x: area.x + (area.w - side) / 2,
        y: area.y + (area.h - side) / 2,
        module_px,
        quiet: qr::QUIET_MODULES,
        code,
    })
}
