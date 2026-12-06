// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `settings` object of a data file as the device's own `SettingsChange`s: each value that is present is held to the
//! values the page and the buttons offer, an unknown or missing one is left alone, and there is
//! no change for a secret to travel in (no key, token, password, address or network).

use serde::Deserialize;

use super::ImportError;
use crate::data::export::{draw_word, rail_word, shortcut_word, OutletChoices};
use crate::date::Clock;
use crate::nav::{RailMode, Shortcut};
use crate::outlet::derive::Switches;
use crate::outlet::wire::text::parse_utc;
use crate::outlet::wire::EventKind;
use crate::params::MicroUsd;
use crate::params::{
    P_EVT_LEN_STEPS, P_FULL_REFRESH_STEPS, P_HOLD_STEPS, P_MORNING_STEPS, P_SLEEP_STEPS,
};
use crate::settings::{DrawMode, Reminders, SettingsChange, ZoneName};
use crate::time::Millis;
use crate::usage::PriceField;
use crate::usage::Prices;
use crate::vocab::{VocabEdit, Vocabulary};
use crate::volume::VolumeLevel;

#[derive(Default, Deserialize)]
#[serde(default)]
struct DefaultsIn {
    event_minutes: Option<u64>,
    morning: Option<String>,
}

#[derive(Deserialize)]
struct RemindersIn {
    on: bool,
    since: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OutletIn {
    kinds: Option<Vec<String>>,
    transcripts: Option<bool>,
    audio: Option<bool>,
    pull: Option<bool>,
}

#[derive(Deserialize)]
struct PricesIn {
    tx: u32,
    #[serde(rename = "in")]
    input: u32,
    out: u32,
}

/// The `settings` object as read; every key may be missing, and a key this firmware does not know
/// is ignored (a later minor version may add some).
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct SettingsIn {
    zone: Option<String>,
    volume: Option<u8>,
    hold_ms: Option<u64>,
    sleep_s: Option<u64>,
    invert: Option<bool>,
    refresh: Option<u8>,
    rail: Option<String>,
    shortcuts: Option<Vec<String>>,
    defaults: Option<DefaultsIn>,
    reminders: Option<RemindersIn>,
    saver: Option<bool>,
    draw: Option<String>,
    transcribe: Option<bool>,
    organise: Option<bool>,
    outlet: Option<OutletIn>,
    prices: Option<PricesIn>,
    vocab: Option<Vec<String>>,
}

/// The settings of a file that passed: what to apply if the user takes them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportSettings {
    /// Device settings and the prices, as the page and the buttons make them. Never a secret.
    pub changes: Vec<SettingsChange>,
    /// The outlet's kinds, transcripts, audio and pull; the address and the switch are not in a
    /// file, so the caller makes the form from the one it holds.
    pub outlet: Option<OutletChoices>,
}

fn find<T: Copy>(all: &[T], word: &str, of: fn(T) -> &'static str) -> Option<T> {
    all.iter().copied().find(|item| of(*item) == word)
}

fn offered(steps: &[Millis], value: u64) -> Option<Millis> {
    steps.iter().copied().find(|step| step.get() == value)
}

fn price(field: PriceField, micro: u32) -> Option<MicroUsd> {
    (1..=field.max().get())
        .contains(&micro)
        .then(|| MicroUsd::new(micro))
}

fn outlet_choices(outlet: OutletIn) -> Option<OutletChoices> {
    let mut switches = Switches::NONE;
    for word in outlet.kinds? {
        let kind = EventKind::ALL.into_iter().find(|k| k.as_str() == word)?;
        switches = switches.with(kind, true);
    }
    Some(OutletChoices {
        switches,
        transcripts: outlet.transcripts?,
        audio: outlet.audio?,
        pull: outlet.pull?,
    })
}

/// Holds every present value to what the device offers; the first that it does not is the error.
pub(super) fn check(input: SettingsIn) -> Result<ImportSettings, ImportError> {
    let mut changes = Vec::new();
    let bad = |name: &'static str| ImportError::Setting(name);
    let mut put = |change: SettingsChange| changes.push(change);

    if let Some(zone) = input.zone {
        put(SettingsChange::SetZone(
            ZoneName::parse(&zone).map_err(|_| bad("zone"))?,
        ));
    }
    if let Some(percent) = input.volume {
        let level = VolumeLevel::from_percent(percent).ok_or(bad("volume"))?;
        put(SettingsChange::Volume(level));
    }
    if let Some(ms) = input.hold_ms {
        put(SettingsChange::Hold(
            offered(P_HOLD_STEPS, ms).ok_or(bad("hold_ms"))?,
        ));
    }
    if let Some(secs) = input.sleep_s {
        let ms = secs.checked_mul(1000).ok_or(bad("sleep_s"))?;
        put(SettingsChange::Sleep(
            offered(P_SLEEP_STEPS, ms).ok_or(bad("sleep_s"))?,
        ));
    }
    if let Some(on) = input.invert {
        put(SettingsChange::Invert(on));
    }
    if let Some(updates) = input.refresh {
        if !P_FULL_REFRESH_STEPS.contains(&updates) {
            return Err(bad("refresh"));
        }
        put(SettingsChange::Refresh(updates));
    }
    if let Some(word) = input.rail {
        let rail = find(&[RailMode::Auto, RailMode::Slim], &word, rail_word);
        put(SettingsChange::Rail(rail.ok_or(bad("rail"))?));
    }
    if let Some(words) = input.shortcuts {
        let [a, b] = words.as_slice() else {
            return Err(bad("shortcuts"));
        };
        let target = |word: &str| find(&Shortcut::ALL, word, shortcut_word).ok_or(bad("shortcuts"));
        put(SettingsChange::ShortcutA(target(a)?));
        put(SettingsChange::ShortcutB(target(b)?));
    }
    if let Some(defaults) = input.defaults {
        if let Some(minutes) = defaults.event_minutes {
            let ms = minutes.checked_mul(60_000).ok_or(bad("defaults"))?;
            let len = P_EVT_LEN_STEPS.iter().copied().find(|s| s.get() == ms);
            put(SettingsChange::EventLen(len.ok_or(bad("defaults"))?));
        }
        if let Some(morning) = defaults.morning {
            let clock = Clock::parse(&morning).filter(|c| P_MORNING_STEPS.contains(c));
            put(SettingsChange::Morning(clock.ok_or(bad("defaults"))?));
        }
    }
    if let Some(reminders) = input.reminders {
        let value = match (reminders.on, reminders.since) {
            (false, _) => Reminders::Off,
            (true, None) => Reminders::Always,
            (true, Some(since)) => Reminders::Since(parse_utc(&since).ok_or(bad("reminders"))?),
        };
        put(SettingsChange::Reminders(value));
    }
    if let Some(on) = input.saver {
        put(SettingsChange::BatterySaver(on));
    }
    if let Some(word) = input.draw {
        let mode = find(&DrawMode::ALL, &word, draw_word);
        put(SettingsChange::Draw(mode.ok_or(bad("draw"))?));
    }
    if let Some(on) = input.transcribe {
        put(SettingsChange::Transcribe(on));
    }
    if let Some(on) = input.organise {
        put(SettingsChange::Organise(on));
    }
    if let Some(p) = input.prices {
        let one = |field, micro| price(field, micro).ok_or(bad("prices"));
        put(SettingsChange::Prices(Prices {
            tx: one(PriceField::Transcription, p.tx)?,
            input: one(PriceField::Input, p.input)?,
            output: one(PriceField::Output, p.out)?,
        }));
    }
    if let Some(words) = input.vocab {
        let list = words.into_iter().try_fold(Vocabulary::new(), |list, word| {
            list.edited(&VocabEdit::Add(word))
        });
        put(SettingsChange::Vocab(list.map_err(|_| bad("vocab"))?));
    }
    let outlet = input
        .outlet
        .map(|outlet| outlet_choices(outlet).ok_or(bad("outlet")))
        .transpose()?;
    Ok(ImportSettings { changes, outlet })
}
