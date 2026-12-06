// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda design sheet: the workbench, Tasks, the Calendar's day, the event detail, Projects,
//! Questions, a question, the Reminder, Home's strip and band, Standby's line, the Menu with
//! `05 Clarify` and the three dialogs. The `ag_*` goldens are the reference the screens were built
//! to; every fixture calls the real drawers (`nota_ui::screens`) over view models
//! (`nota_core::view`) and the shell's vocabulary, and the shared drawing helpers live in
//! `nota_ui::screens::rows`.

use nota_core::date::CivilDate;
use nota_core::nav::Rail;
use nota_core::transcribe::session::Glyph;
use nota_core::view::Chrome;
use nota_core::BatteryReading;

use crate::{need, Fallible, Fixture};

mod calendar;
mod fill;
mod lists;
mod question;
mod reminder;
mod review;
mod views;
mod wake;
mod workbench;

/// The chrome of every sheet: the battery at 80 %, the expanded rail, no glyph.
fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

/// The chrome of a screen whose labels give B no gesture: the slim rail from its first frame
/// (the one such a screen has on the device).
fn slim_chrome() -> Chrome {
    Chrome {
        rail: Rail::Slim,
        ..chrome()
    }
}

fn date(month: u8, day: u8) -> Fallible<CivilDate> {
    need(CivilDate::new(2026, month, day), "date")
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut all = workbench::fixtures()?;
    all.extend(lists::fixtures()?);
    all.extend(calendar::fixtures()?);
    all.extend(question::fixtures()?);
    all.extend(reminder::fixtures()?);
    all.extend(wake::fixtures()?);
    all.extend(review::fixtures()?);
    all.extend(fill::fixtures()?);
    all.extend(views::fixtures()?);
    Ok(all)
}
