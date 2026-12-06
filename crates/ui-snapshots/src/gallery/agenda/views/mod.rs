// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo-views sheet: the memo screen's transcript and
//! summary cards, Tasks' four views, the rail's next-view words, Home's now mark and fixed strip,
//! the month's gaps, the list hint, the hello screen, the tutorial's chord card and Standby's
//! footer, the Recording screen without `MARK`, and `Clarify`, drawn by the real drawers.

use crate::Fixture;

use super::Fallible;

mod cards;
mod hello;
mod hint;
mod home;
mod month;
mod tasks;

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut all = cards::fixtures()?;
    all.extend(tasks::fixtures()?);
    all.extend(home::fixtures()?);
    all.extend(month::fixtures()?);
    all.extend(hint::fixtures()?);
    all.extend(hello::fixtures()?);
    Ok(all)
}
