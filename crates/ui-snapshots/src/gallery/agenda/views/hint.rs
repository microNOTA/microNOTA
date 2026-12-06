// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The hint of the next row under a long list: the 16 px under the sixth 27 px
//! row (`ROWS_TOP` 22 + 6 × 27 = 184, to the screen's edge) show the top part of the next row in
//! a pattern, never readable text and never the cursor's place: the row's words as blocks of DOTS
//! (the user's pick over HATCH, a dither and a band the row's width). The lists' own drawers draw
//! it (`shell::next_row_hint`); these goldens are the sheet's pictures from them.

use nota_core::nav::Rail;
use nota_core::tz::UTC;
use nota_core::view::{ListHeader, MemosKind, MemosView};
use nota_core::Theme;
use nota_ui::screens::{memos::memos, project_list::project_list, question_list::question_list};
use nota_ui::{Scene, EN};

use super::super::{chrome, fill};
use super::Fallible;
use crate::{model, Dates, Fixture};

fn memo_list() -> Fallible<Scene> {
    let header = ListHeader {
        battery: chrome().battery,
        web: None,
        glyph: Default::default(),
    };
    let model = model(12, 9, Dates::Known)?;
    let view = MemosView::from_model(MemosKind::Normal, &model, header, Rail::Expanded, UTC);
    Ok(memos(&view, &EN))
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let projects = project_list(&fill::projects_view(9, 0, Rail::Expanded)?, &EN);
    let questions = question_list(&fill::questions_view(9, 2, Rail::Expanded)?, &EN);
    let out = vec![
        ("hint_memos", memo_list()?, Theme::NORMAL),
        ("hint_memos_inverted", memo_list()?, Theme::INVERTED),
        ("hint_projects", projects, Theme::NORMAL),
        ("hint_questions", questions, Theme::NORMAL),
    ];
    Ok(out
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&format!("views_{name}"), scene, theme))
        .collect())
}
