// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The screens as fixtures: one module per screen, each listing its states, rendered through
//! `draw::Renderer`.

use nota_core::time::LocalTime;
use nota_core::transcribe::session::{Glyph, GlyphState};
use nota_core::BatteryReading;

use crate::{Fallible, Fixture};

mod device;
mod dialog;
#[cfg(feature = "fieldlog")]
mod field;
mod home;
mod memo_detail;
mod memos;
mod menu;
mod recording;
mod settings;
mod standby;
mod toast;
mod tutorial;
mod web;

const fn at(month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
    match LocalTime::new(2026, month, day, hour, minute, 0) {
        Some(t) => t,
        None => unreachable!(),
    }
}

/// The sample week's Thursday afternoon (`nota_core::sample::TODAY`), the usual clock.
const fn now() -> LocalTime {
    at(10, 22, 14, 32)
}

/// `Wed 30 Sep`: the widest first date line with a descender (`30 May` is as wide at DISPLAY;
/// both are 6 characters).
const fn widest_date() -> LocalTime {
    at(9, 30, 23, 59)
}

/// A reading of `percent`, or none for a percent the type refuses.
fn battery(percent: u8) -> BatteryReading {
    BatteryReading::new(3900, percent).unwrap_or_else(BatteryReading::none)
}

/// The transcription glyph in `state` with `count` next to it.
const fn tx(state: GlyphState, count: u32) -> Glyph {
    Glyph { state, count }
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut all = home::fixtures();
    all.extend(standby::fixtures());
    #[cfg(feature = "fieldlog")]
    all.extend(field::fixtures());
    all.extend(menu::fixtures());
    all.extend(settings::fixtures()?);
    all.extend(device::fixtures());
    all.extend(memos::fixtures()?);
    all.extend(memo_detail::fixtures()?);
    all.extend(recording::fixtures()?);
    all.extend(dialog::fixtures()?);
    all.extend(toast::fixtures()?);
    all.extend(web::fixtures()?);
    all.extend(tutorial::fixtures());
    all.push(Fixture::themed(
        "resetting",
        nota_ui::resetting_scene(None),
        nota_core::Theme::NORMAL,
    ));
    all.push(Fixture::themed(
        "resetting_count",
        nota_ui::resetting_scene(Some(2_500)),
        nota_core::Theme::NORMAL,
    ));
    all.push(Fixture::themed(
        "unsupported",
        nota_ui::screens::unsupported::unsupported(&nota_ui::EN),
        nota_core::Theme::NORMAL,
    ));
    all.push(Fixture::themed(
        "download_going",
        nota_ui::screens::download::download(&nota_ui::EN),
        nota_core::Theme::NORMAL,
    ));
    Ok(all)
}
