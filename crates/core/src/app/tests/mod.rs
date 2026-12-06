// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the application state machine, driven with virtual time. The gestures: A short up, B short down,
//! B long acts, A long back; the short chord is HOME, the long chord SETTINGS.

use super::*;
use crate::gesture::{Button, Level};
use crate::recording::{Meta, RecordingId};
use crate::time::UnixSecs;
use crate::tz::UTC;
use crate::view::ViewModel;

mod agenda;
mod agenda_views;
mod answer;
mod battery;
mod boot;
mod conn_hidden;
#[cfg(all(feature = "microsoft-connector", feature = "google-connector"))]
mod conn_sign;
mod conn_start;
mod connect;
mod existing;
mod export;
mod hello;
mod navigation;
mod org;
mod org_status;
mod outlet;
mod outlet_phase;
mod outlet_status;
mod summary;
mod tx;
mod tx_views;
mod vocab;

/// The hints of a rig with no vocabulary and no project: the product's names.
pub(super) fn product_hints() -> crate::transcribe::session::TxCmd {
    use crate::transcribe::session::{HintKinds, Hints, TxCmd};
    TxCmd::Hints(Hints(
        vec!["microNOTA".into(), "Nota".into()],
        HintKinds {
            product: 2,
            ..HintKinds::default()
        },
    ))
}

pub(super) fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

pub(super) fn at(ms: u64) -> Millis {
    Millis::new(ms)
}

/// The saved home networks of a device that is set up.
pub(super) fn home() -> Networks {
    let mut networks = Networks::new();
    let input = crate::settings::NetworkInput::parse("Home", "12345678").expect("valid network");
    networks.save(input).expect("room for one");
    networks
}

/// A power-on of a device that is set up, with the clock set.
pub(super) fn boot() -> BootInfo {
    BootInfo {
        clock: ClockState::Set,
        sync_allowed: false,
        networks: home(),
        wake: Wake::PowerOn,
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        // The tutorial of the first boot has its own tests (`tutorial.rs`).
        ui_settings: UiSettings {
            tutorial_seen: true,
            ..UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    }
}

pub(super) fn meta(n: u32) -> Meta {
    Meta::new(
        id(n),
        44 + 32_000 * 20,
        Some(UnixSecs::new(1_760_000_000 + i64::from(n))),
    )
    .unwrap()
}

/// An app and a virtual clock: events are delivered at the time they are given, and every
/// deadline that falls in between is delivered as a `Tick`.
pub(super) struct Rig {
    pub app: App,
    pub now: Millis,
    pub effects: Vec<Effect>,
}

impl Rig {
    pub fn new(boot: BootInfo) -> Rig {
        Rig {
            app: App::new(boot),
            now: Millis::ZERO,
            effects: Vec::new(),
        }
    }

    /// Runs every deadline up to and including `t`.
    pub fn advance_to(&mut self, t: u64) {
        while let Some(deadline) = self.app.next_deadline() {
            if deadline.get() > t {
                break;
            }
            self.now = deadline.max(self.now);
            let fx = self.app.handle(self.now, Event::Tick);
            self.effects.extend(fx);
        }
        self.now = at(t).max(self.now);
    }

    /// Delivers an event at `t` and returns the effects it caused (also kept in `effects`).
    pub fn send(&mut self, t: u64, event: Event) -> Vec<Effect> {
        self.advance_to(t);
        let fx = self.app.handle(self.now, event);
        self.effects.extend(fx.clone());
        fx
    }

    pub fn start(&mut self, t: u64) -> Vec<Effect> {
        self.advance_to(t);
        let fx = self.app.start(self.now);
        self.effects.extend(fx.clone());
        fx
    }

    pub fn store(&mut self, t: u64, event: StoreEvent) -> Vec<Effect> {
        self.send(t, Event::Store(event))
    }

    pub fn audio(&mut self, t: u64, event: AudioEvent) -> Vec<Effect> {
        self.send(t, Event::Audio(event))
    }

    /// A press from `down` to `up` (ms); a long press fires on its own at `P_HOLD`. The clock runs
    /// on 100 ms after the release; effects of the press and of the time after it are returned.
    pub fn press(&mut self, button: Button, down: u64, up: u64) -> Vec<Effect> {
        let before = self.effects.len();
        self.send(down, Event::Level(button, Level::Pressed));
        self.send(up, Event::Level(button, Level::Released));
        self.advance_to(up + 100);
        self.effects[before..].to_vec()
    }

    /// A short press at `t`; it acts at its release, the clock runs on 150 ms.
    pub fn short(&mut self, button: Button, t: u64) -> Vec<Effect> {
        let before = self.effects.len();
        self.send(t, Event::Level(button, Level::Pressed));
        self.send(t + 100, Event::Level(button, Level::Released));
        self.advance_to(t + 250);
        self.effects[before..].to_vec()
    }

    /// A long press at `t`, released 200 ms after `P_HOLD`.
    pub fn long(&mut self, button: Button, t: u64) -> Vec<Effect> {
        let hold = crate::params::P_HOLD.get();
        let before = self.effects.len();
        self.send(t, Event::Level(button, Level::Pressed));
        self.advance_to(t + hold + 200);
        self.send(t + hold + 200, Event::Level(button, Level::Released));
        self.advance_to(t + hold + 300);
        self.effects[before..].to_vec()
    }

    /// A long press at `t` that acts at `t + P_HOLD` and is released 50 ms later; the clock
    /// stops at the release, so the next event may follow closely.
    pub fn hold(&mut self, button: Button, t: u64) -> Vec<Effect> {
        let hold = crate::params::P_HOLD.get();
        let before = self.effects.len();
        self.send(t, Event::Level(button, Level::Pressed));
        self.send(t + hold + 50, Event::Level(button, Level::Released));
        self.effects[before..].to_vec()
    }

    /// Both buttons together (A first), short.
    pub fn chord_short(&mut self, t: u64) -> Vec<Effect> {
        let before = self.effects.len();
        self.send(t, Event::Level(Button::A, Level::Pressed));
        self.send(t + 20, Event::Level(Button::B, Level::Pressed));
        self.send(t + 120, Event::Level(Button::A, Level::Released));
        self.send(t + 130, Event::Level(Button::B, Level::Released));
        self.advance_to(t + 300);
        self.effects[before..].to_vec()
    }

    /// Both buttons held to the long chord.
    pub fn chord_long(&mut self, t: u64) -> Vec<Effect> {
        let hold = crate::params::P_HOLD.get();
        let before = self.effects.len();
        self.send(t, Event::Level(Button::A, Level::Pressed));
        self.send(t + 20, Event::Level(Button::B, Level::Pressed));
        self.advance_to(t + hold + 100);
        self.send(t + hold + 200, Event::Level(Button::A, Level::Released));
        self.send(t + hold + 210, Event::Level(Button::B, Level::Released));
        self.advance_to(t + hold + 300);
        self.effects[before..].to_vec()
    }

    /// Boots to a loaded list of `n` recordings (numbers `n` down to 1), selection on the newest,
    /// the first window's metadata delivered, entered at `t`: Home shows.
    pub fn with_list(n: u32, t: u64) -> Rig {
        let mut rig = Rig::new(boot());
        rig.start(0);
        rig.load(t, n);
        rig
    }

    /// As [`Rig::with_list`] and on the Memos screen, opened through the Menu.
    pub fn on_memos(n: u32, t: u64) -> Rig {
        let mut rig = Rig::with_list(n, t);
        rig.long(Button::B, t + 100);
        assert_eq!(rig.app.screen(), Screen::Menu);
        rig.long(Button::B, t + 1_000);
        assert_eq!(rig.app.screen(), Screen::Memos);
        rig
    }

    pub fn load(&mut self, t: u64, n: u32) {
        let ids: Vec<_> = (1..=n).rev().map(id).collect();
        self.store(t, StoreEvent::ListLoaded { ids });
        self.deliver_meta(t);
        self.frame_done(t);
    }

    /// The panel is done with the frame the list load drew: the agenda's load goes out.
    pub fn frame_done(&mut self, t: u64) -> Vec<Effect> {
        self.send(t, Event::Display(DisplayEvent::Done))
    }

    /// Answers the last `Fetch` the app asked for.
    pub fn deliver_meta(&mut self, t: u64) -> Vec<Effect> {
        let asked = self.effects.iter().rev().find_map(|e| match e {
            Effect::Store(StoreCmd::Fetch(ids)) => Some(ids.clone()),
            _ => None,
        });
        match asked {
            Some(ids) => self.store(
                t,
                StoreEvent::MetaLoaded {
                    found: ids.iter().map(|i| meta(i.number())).collect(),
                    unusable: Vec::new(),
                },
            ),
            None => Vec::new(),
        }
    }

    pub fn selected(&self) -> Option<u32> {
        self.app.list().selected_id().map(RecordingId::number)
    }

    pub fn renders(fx: &[Effect]) -> usize {
        fx.iter().filter(|e| **e == Effect::Render).count()
    }

    pub fn view(&self) -> ViewModel {
        self.app.view()
    }
}

pub(super) fn has(fx: &[Effect], wanted: &Effect) -> bool {
    fx.contains(wanted)
}
mod adopt;
mod card;
mod card_switch;
mod costs;
mod device;
mod dialog;
mod edit;
mod install;
mod low_battery;
mod memo_card;
mod playback;
mod rail;
mod record;
mod reminder;
mod saver;
mod sections;
mod sending;
mod settings;
mod sleep;
mod timesync;
mod toast;
mod tutorial;
mod unreadable;
