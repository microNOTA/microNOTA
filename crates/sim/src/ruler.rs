// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A stand-in for the UI's measure of the cursor's row (`nota_ui::cut`): the sim does not depend on the drawers, so it measures the cursor row's
//! title with a fixed pitch against a fixed area. Whether a real title is cut at a real width is
//! the UI's test; what the sim checks is what the `App` does with a cut.

use nota_core::marquee::Cut;
use nota_core::view::{Bench, Panel, ViewModel};

/// Pixels of one character.
pub const PITCH: i32 = 6;
/// The width of a title's area: titles of more than `AREA / PITCH` (20) characters are cut.
pub const AREA: i32 = 120;

/// The title of the cursor's row of `view`, if the screen has one (through a toast, as the UI's
/// scene composes it).
pub fn cursor_title(view: &ViewModel) -> Option<&str> {
    match view {
        ViewModel::Memos(v) => v.rows.get(v.cursor?).map(|r| r.title.as_str()),
        ViewModel::TaskList(v) => {
            let at = v.window.cursor?.checked_sub(v.window.first)?;
            v.rows.get(at).map(|r| r.title.as_str())
        }
        ViewModel::ProjectList(v) => {
            let at = v.window.cursor?.checked_sub(v.window.first)?;
            v.rows.get(at).map(|r| r.title.as_str())
        }
        ViewModel::QuestionList(v) => {
            let at = v.window.cursor?.checked_sub(v.window.first)?;
            v.rows.get(at)?.text.as_deref()
        }
        ViewModel::Workbench(v) => {
            let Bench::List(_, at) = v.bench else {
                return None;
            };
            match &v.panel {
                Panel::Tasks(rows) => rows.get(at).map(|r| r.title.as_str()),
                Panel::Events(rows) => rows.get(at).map(|r| r.title.as_str()),
                Panel::Changes(rows) => rows.get(at).map(|r| r.title.as_str()),
                Panel::Summary(_) | Panel::Preview(_) => None,
            }
        }
        ViewModel::Toast { under, .. } | ViewModel::Scrolled { under, .. } => cursor_title(under),
        _ => None,
    }
}

/// The cut of the cursor's row: `None` when the title is no wider than `AREA`.
pub fn ruler(view: &ViewModel) -> Option<Cut> {
    let text = i32::try_from(cursor_title(view)?.chars().count()).ok()? * PITCH;
    (text > AREA).then_some(Cut { area: AREA, text })
}
