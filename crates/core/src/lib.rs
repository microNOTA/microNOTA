// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! Domain types and every rule of microNOTA; no I/O, no dependencies.

pub mod about;
pub mod agenda;
pub mod app;
pub mod auth;
pub mod battery;
pub mod boot;
pub mod cardcrypt;
pub mod chip;
pub mod config;
pub mod connect;
pub mod crash;
pub mod data;
pub mod date;
pub mod fieldlog;
pub mod format;
pub mod frame;
pub mod gesture;
pub mod hardware;
pub mod improv;
pub mod ink;
pub mod list;
pub mod lock;
pub mod marquee;
pub mod nav;
pub mod normalise;
pub mod organise;
pub mod outlet;
pub mod packed;
pub mod paging;
pub mod params;
pub mod pause;
pub mod ports;
pub mod recording;
pub mod refresh;
pub mod rtc;
#[cfg(feature = "placeholders")]
pub mod sample;
pub mod settings;
pub mod setup;
pub mod sleep;
pub mod sorted;
pub mod stats;
pub mod telemetry;
pub mod text;
pub mod theme;
pub mod time;
pub mod timesync;
pub mod transcribe;
pub mod tries;
pub mod tz;
pub mod tzdb;
pub mod update;
pub mod usage;
pub mod usbdrive;
pub mod view;
pub mod vocab;
pub mod volume;
pub mod wake;
pub mod wav;
pub mod web;

pub use app::{App, BootInfo, Effect, Event};
pub use battery::{shown_percent, BatteryReading};
pub use config::{BuildConfig, ConfigError, LogLevel};
pub use frame::Frame;
pub use gesture::{Button, Level};
pub use hardware::{HardwareFacts, Unsupported};
pub use list::{ListModel, Select, Window};
pub use nav::{Label, Labels, Rail, RailMode, Screen, Shortcut};
pub use params::ToneKind;
pub use ports::{
    BatterySensor, Clock, Panel, PanelError, Power, RefreshMode, Rtc, RtcError, RtcReading,
    SensorError, Settings, SettingsError, SleepOutcome, TimeSync, TimeSyncError, WakeReason,
};
pub use recording::{CaptureEnd, Meta, RecordingId};
pub use refresh::{RefreshState, Tone};
pub use sleep::SleepReason;
pub use theme::Theme;
pub use time::{ClockState, LocalTime, Millis, UnixSecs, Weekday};
pub use view::{
    Band, DialogView, HomeStats, HomeView, JoiningView, ListHeader, MemoCount, MemoDetailView,
    MemoRow, MemosKind, MemosView, NextEvent, PlayState, RecordingView, SetupPage, SetupView,
    StandbyView, Subject, ToastKind, ToastView, ViewModel, WebReadyView,
};
pub use volume::VolumeLevel;
pub use wake::{classify_wake, ResetKind, SleepWakeSource};
