// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The field-test build's `FIELD` mark: Standby and Settings' top header
//! with `FIELD` and `FIELD+`, plain and inverted, crowded (low battery with `SAVER`, the
//! transcription glyph), the slim rail, and a deeper level that carries no mark. They exist, and are
//! compared, only in a run with the feature `fieldlog`, whose other fixtures draw the mark too.

use nota_core::nav::Rail;
use nota_core::transcribe::session::GlyphState;
use nota_core::view::{SettingsLevel, StandbyView};
use nota_core::Theme;
use nota_ui::screens::settings::settings_marked;
use nota_ui::screens::standby::standby_marked;
use nota_ui::strings::{FIELD_CONTENT_WORD, FIELD_WORD};
use nota_ui::EN;

use super::settings::{state, top, view};
use super::standby::view as standby_view;
use super::tx;
use crate::Fixture;

const WORDS: [(&str, &str); 2] = [("field", FIELD_WORD), ("field_plus", FIELD_CONTENT_WORD)];

pub fn fixtures() -> Vec<Fixture> {
    let crowded = StandbyView {
        battery_pct: Some(10),
        saver: true,
        ..standby_view()
    };
    let mut busy = top(&state(), 0, Rail::Expanded);
    busy.glyph = tx(GlyphState::Working, 12);
    let slim = top(&state(), 0, Rail::Slim);
    let deeper = view(&state(), SettingsLevel::Display, 0, Rail::Expanded);
    let mut all = Vec::new();
    for (name, word) in WORDS {
        let mut add = |suffix: &str, scene, theme| {
            all.push(Fixture::themed(&format!("{name}_{suffix}"), scene, theme));
        };
        let standby = |view: &StandbyView| standby_marked(view, &EN, word);
        add("standby", standby(&standby_view()), Theme::NORMAL);
        add(
            "standby_inverted",
            standby(&standby_view()),
            Theme::INVERTED,
        );
        add("standby_crowded", standby(&crowded), Theme::NORMAL);
        let page = |view| settings_marked(view, &EN, word);
        let top_view = top(&state(), 0, Rail::Expanded);
        add("settings", page(&top_view), Theme::NORMAL);
        add("settings_inverted", page(&top_view), Theme::INVERTED);
        add("settings_tx_working", page(&busy), Theme::NORMAL);
        add("settings_slim", page(&slim), Theme::NORMAL);
        add("settings_display_unmarked", page(&deeper), Theme::NORMAL);
    }
    all
}
