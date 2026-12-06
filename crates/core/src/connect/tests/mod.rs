// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the connection model.

mod disconnect;
mod lists;
mod push;
mod remind;
mod run;
mod scope;
mod secret;
mod settings;
mod setup;
mod slot;
mod state;
mod status;
mod window;

use super::{ConnSettings, Epoch, Kind};

pub(super) fn epoch() -> Epoch {
    Epoch::new(0x3f9a_1c22).unwrap()
}

pub(super) fn caldav() -> ConnSettings {
    let mut s = ConnSettings::new(Kind::CalDav, epoch());
    s.url = "https://dav.example.net/remote.php/dav".to_owned();
    s.user = "greg".to_owned();
    s.label = "greg@dav.example.net".to_owned();
    s.remind = true;
    s
}
