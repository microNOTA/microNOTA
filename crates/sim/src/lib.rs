// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! Host-only simulation for scenario tests: a virtual clock, scripted
//! buttons and fake ports that record what the code under test did to them. Nothing here reads
//! the wall clock or sleeps, so a scenario of minutes runs in milliseconds.
//!
//! Fakes are cheap to clone and share their state: a test keeps one handle while the other moves
//! into the code under test, and reads or changes the state through it (the pattern of
//! `nota_storage::FaultControl`).

pub mod clock;
pub mod connect;
pub mod fetch;
pub mod input;
pub mod log;
pub mod model;
pub mod net;
pub mod outlet;
pub mod pager;
pub mod ports;
pub mod releases;
pub mod ruler;
pub mod script;
pub mod service;
pub mod sink;
pub mod updater;
pub mod world;

pub use clock::{ms, SimClock};
pub use connect::{FakeRemote, Talk};
pub use input::{Classify, InputRig, Reported};
pub use log::{Log, Logged};
pub use model::{default_round1, FakeModel, Reply as ModelReply, Request as ModelRequest, Said};
pub use net::{home, home_network, network, saved, Radio, SimNet, SimServer};
pub use nota_storage::{agenda, Persistence};
pub use outlet::{
    Answer as OutletAnswer, AudioSeen, Failure, FakeOutlet, Http, Outcome as OutletOutcome,
    Reply as OutletReply, Said as OutletSaid, Seen as OutletSeen, Sent, Slot, TlsClients,
    Transport,
};
pub use ports::{
    PortCall, PortLog, SimBattery, SimPanel, SimPower, SimRtc, SimSettings, SimTimeSync,
};
pub use script::{Script, ScriptEvent};
pub use service::{FakeService, Reply, Seen};
pub use sink::{SimSink, SpeakerState};
pub use world::{card_with, CaptureReport, DriveSim, InstallScript, UpdateJobLog, World};
