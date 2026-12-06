// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gallery: the shell, the components, the icons and the type scale as sheets rendered through
//! `draw::Renderer`, then the design sheets of single features (`transcription`, `settings_sheet`,
//! `sending`, `connections`, `card_drive`, `lock`, `update`, `set_aside`, `walk`, `day_rule`,
//! `subprojects`). The first ones are not screens; they are the first golden set of the renderer.

use crate::Fixture;

pub(crate) mod agenda;
pub(crate) mod card_drive;
mod components;
pub(crate) mod connections;
pub(crate) mod day_rule;
pub(crate) mod lock;
pub(crate) mod sending;
pub(crate) mod set_aside;
pub(crate) mod settings_sheet;
mod shell;
pub(crate) mod subprojects;
pub(crate) mod transcription;
mod type_scale;
pub(crate) mod update;
pub(crate) mod walk;

pub fn fixtures() -> Vec<Fixture> {
    let mut all = shell::fixtures();
    all.extend(components::fixtures());
    all.extend(type_scale::fixtures());
    all
}
