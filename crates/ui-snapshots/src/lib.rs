// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The named fixtures of the snapshot tests: scenes drawn through
//! `nota_ui::draw::Renderer` with the fixture's theme, the component and screen gallery (`gallery`)
//! and the screens (`screens`).
//!
//! `tests/snapshots.rs` compares every frame with `golden/<name>.png`; the names are unique.
//! `desk` is the desktop runner's engine: a sim `World`, the real renderer and a BMP over HTTP;
//! `desk_agenda` is the sample agenda of its `sample` fixture.

#![forbid(unsafe_code)]

pub mod desk;
mod desk_agenda;
mod gallery;
mod screens;

use std::error::Error;

use nota_core::time::{LocalTime, UnixSecs};
use nota_core::tz::{unix_from_civil, UTC};
use nota_core::view::Subject;
use nota_core::{ListModel, Meta, RecordingId, Select, Theme};
use nota_ui::Scene;

/// One named screen.
pub struct Fixture {
    pub name: String,
    pub scene: Scene,
    /// Applied by the renderer, as the `INVERT` setting does.
    pub theme: Theme,
}

impl Fixture {
    pub fn themed(name: &str, scene: Scene, theme: Theme) -> Self {
        Self {
            name: name.to_string(),
            scene,
            theme,
        }
    }
}

pub(crate) type Fallible<T> = Result<T, Box<dyn Error>>;

pub(crate) fn need<T>(value: Option<T>, what: &str) -> Fallible<T> {
    value.ok_or_else(|| format!("invalid fixture: {what}").into())
}

pub(crate) fn at(day: u8, hour: u8, minute: u8) -> Fallible<UnixSecs> {
    let local = need(LocalTime::new(2026, 10, day, hour, minute, 0), "time")?;
    Ok(unix_from_civil(&local))
}

fn narrow(value: u32) -> Fallible<u8> {
    Ok(u8::try_from(value)?)
}

pub(crate) fn id(n: u32) -> Fallible<RecordingId> {
    need(RecordingId::new(n), "id")
}

/// The bytes of a WAV file with `secs` seconds of audio: the 44-byte header plus 16 kHz mono PCM.
pub(crate) fn file_size(secs: u64) -> u64 {
    44 + 32_000 * secs
}

/// How a fixture's recordings are named and dated.
#[derive(Clone, Copy)]
pub(crate) enum Dates {
    Known,
    Unknown,
    /// The metadata has not been read yet.
    Loading,
}

/// A model with the ids `1..=total`, the one numbered `selected` selected, and metadata (lengths
/// that differ from row to row, dates that fall on different days) for the rows near it.
pub(crate) fn model(total: u32, selected: u32, dates: Dates) -> Fallible<ListModel> {
    let mut model = ListModel::new();
    model.load(
        (1..=total).filter_map(RecordingId::new),
        Select::Id(id(selected)?),
    );
    if matches!(dates, Dates::Loading) {
        return Ok(model);
    }
    for n in 1..=total {
        let recorded_at = match dates {
            Dates::Known => Some(at(
                narrow(1 + n % 28)?,
                narrow(n % 24)?,
                narrow(7 * n % 60)?,
            )?),
            _ => None,
        };
        let secs = 13 + u64::from(n) * 47 % 5000;
        model.insert_meta(need(
            Meta::new(id(n)?, file_size(secs), recorded_at),
            "meta",
        )?);
    }
    Ok(model)
}

pub(crate) fn subject(known_date: bool) -> Fallible<Subject> {
    Ok(Subject {
        id: id(42)?,
        recorded_at: if known_date {
            Some(at(17, 14, 32)?)
        } else {
            None
        },
        tz: UTC,
    })
}

/// The MAC of the fixtures' device: hotspot `NOTA-3F2A`, fallback name `nota-3f2a`.
pub(crate) const MAC: [u8; 6] = [0x24, 0x58, 0x7c, 0x10, 0x3f, 0x2a];

/// A home network name of a common router.
pub(crate) const HOME: &str = "FRITZ!Box 7590 XY";

/// The longest network name (32 bytes).
pub(crate) const LONGEST: &str = "Thirty-two bytes of network name";

/// Every fixture, in a fixed order; the names are unique and are the golden file names.
pub fn fixtures() -> Result<Vec<Fixture>, Box<dyn Error>> {
    let mut all = gallery::fixtures();
    all.extend(gallery::transcription::fixtures()?);
    all.extend(gallery::agenda::fixtures()?);
    all.extend(gallery::settings_sheet::fixtures()?);
    all.extend(gallery::sending::fixtures()?);
    all.extend(gallery::connections::fixtures()?);
    all.extend(gallery::card_drive::fixtures()?);
    all.extend(gallery::lock::fixtures()?);
    all.extend(gallery::update::fixtures()?);
    all.extend(gallery::set_aside::fixtures()?);
    all.extend(gallery::day_rule::fixtures()?);
    all.extend(gallery::subprojects::fixtures()?);
    all.extend(gallery::walk::fixtures()?);
    all.extend(screens::fixtures()?);
    Ok(all)
}
