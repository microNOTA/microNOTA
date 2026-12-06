// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recording screen: at 0 s with an empty band, filling at 9 s, full and
//! scrolled at 59 s and at the 59:59 cap, a quiet room, a loud one, a
//! four-digit memo number, and inverted.

use nota_core::params::K_BAND_BARS;
use nota_core::view::{Band, RecordingView};
use nota_core::Theme;
use nota_ui::screens::recording::recording;
use nota_ui::EN;

use nota_core::transcribe::session::GlyphState;

use super::tx;
use crate::{id, Fallible, Fixture};

/// Speech-like bar heights: phrases with pauses between them.
const SPEECH: [u8; 24] = [
    4, 18, 31, 26, 38, 22, 9, 2, 1, 14, 27, 40, 33, 17, 24, 11, 3, 2, 21, 35, 29, 12, 6, 19,
];

/// The band after `bars` windows of `heights` (repeated).
pub(super) fn band(heights: &[u8], bars: usize) -> Band {
    let mut band = Band::EMPTY;
    for i in 0..bars {
        band.push(heights[i % heights.len()]);
    }
    band
}

pub(super) fn view(number: u32, elapsed_secs: u64, band: Band) -> Fallible<RecordingView> {
    Ok(RecordingView {
        id: id(number)?,
        elapsed_secs,
        band,
        glyph: Default::default(),
    })
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let views = [
        ("rec_start", view(48, 0, Band::EMPTY)?, Theme::NORMAL),
        ("rec_filling", view(48, 9, band(&SPEECH, 9))?, Theme::NORMAL),
        ("rec_full", view(48, 59, band(&SPEECH, 59))?, Theme::NORMAL),
        (
            "rec_cap",
            view(48, 3599, band(&SPEECH, 3599))?,
            Theme::NORMAL,
        ),
        (
            "rec_quiet",
            view(48, 25, band(&[1, 2, 1, 1, 2], 25))?,
            Theme::NORMAL,
        ),
        (
            "rec_loud",
            view(48, 25, band(&[40, 38, 40, 36], K_BAND_BARS))?,
            Theme::NORMAL,
        ),
        (
            "rec_number_1027",
            view(1027, 75, band(&SPEECH, 75))?,
            Theme::NORMAL,
        ),
        (
            "rec_full_inverted",
            view(48, 59, band(&SPEECH, 59))?,
            Theme::INVERTED,
        ),
        (
            "rec_tx_working_99",
            RecordingView {
                glyph: tx(GlyphState::Working, 99),
                ..view(48, 25, band(&SPEECH, 25))?
            },
            Theme::NORMAL,
        ),
    ];
    Ok(views
        .into_iter()
        .map(|(name, view, theme)| Fixture::themed(name, recording(&view, &EN), theme))
        .collect())
}
