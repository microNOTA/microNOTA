// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The firmware runtime: the threads, the channels between them and their start
//! order.
//!
//! ```text
//!  GPIO ─► input ──Event::Level──┐
//!  store ──Event::Store──────────┤► event channel (32) ► app ──Render──► ui mailbox (latest wins)
//!  ui ────Event::Display─────────┤                         │  ├─StoreCmd──► store
//!  stream ─Event::Audio──────────┤                         │  ├─AudioCmd──► audio (core 1) ◄─pool─► stream
//!  audio ──Event::Audio──────────┤                         │  └─StartCapture─► stream
//!  net ───────Event::Net─────────┤                         └──Net(…)─► net (while the radio runs)
//!  web workers ─Event::Web───────┘                                          └─ web server
//! ```
//!
//! Every sender other than `input` and `audio` uses `send`, because the application drains the
//! channel at once; `input` uses `try_send` and counts what it could not deliver (its thread
//! must never wait), `audio` uses it for the one event it sends while it records, and the web
//! workers use it too (a full channel answers the page with a failure). The `audio`
//! thread (core 1) and the `stream` thread serve the capture and the playback.

use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::gpio::{Gpio0, Gpio18};
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use esp_idf_svc::sys::EspError;
use nota_audio::LevelMeter;
use nota_core::app::BootInfo;
use nota_core::boot::ClockDecision;
use nota_core::params::{K_ORG_HOST, K_TX_HOST};
use nota_core::time::Millis;
use nota_core::tz::TzRule;
use nota_core::{Button, Event, Settings, VolumeLevel};
use nota_platform::buttons::{Input, InputError};
use nota_platform::settings::PlatformSettings;
use nota_platform::wifi::Radio;

use crate::audio;
use crate::boot::Boot;
use crate::executor::{self, Parts};
use crate::net::Net;
use crate::org::Org;
use crate::probe::Probes;
use crate::store;
use crate::stream::{self, PlaySlot, Slot};
use crate::tx::Tx;
use crate::ui::{self, FrameRecord, PanelPins, UiError};
use crate::upd::Upd;
use crate::web::Web;

/// Capacity of the event channel.
const EVENT_CHANNEL: usize = 32;

/// Why the runtime could not be started.
#[derive(Debug)]
pub enum RuntimeError {
    Config(EspError),
    Thread(io::Error),
    Ui(UiError),
    Input(InputError),
}

impl core::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            RuntimeError::Config(e) => write!(f, "thread configuration failed: {e}"),
            RuntimeError::Thread(e) => write!(f, "thread not started: {e}"),
            RuntimeError::Ui(e) => write!(f, "{e}"),
            RuntimeError::Input(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RuntimeError {}

/// Starts a thread on core 0 with this name, priority and stack size.
pub fn spawn_thread<F>(
    name: &'static std::ffi::CStr,
    priority: u8,
    stack_size: usize,
    body: F,
) -> Result<(), RuntimeError>
where
    F: FnOnce() + Send + 'static,
{
    spawn_on(Core::Core0, name, priority, stack_size, body)
}

/// Starts a thread on `core`. The spawn configuration applies to every later spawn, so it is
/// restored in any case.
pub fn spawn_on<F>(
    core: Core,
    name: &'static std::ffi::CStr,
    priority: u8,
    stack_size: usize,
    body: F,
) -> Result<(), RuntimeError>
where
    F: FnOnce() + Send + 'static,
{
    spawn_with(core, name, priority, stack_size, false, body)
}

/// [`spawn_thread`] with the stack in PSRAM instead of internal RAM.
/// For a thread that never writes to flash: its stack is out of reach while the cache is
/// off, so a flash or NVS write on it would crash.
pub fn spawn_psram_thread<F>(
    name: &'static std::ffi::CStr,
    priority: u8,
    stack_size: usize,
    body: F,
) -> Result<(), RuntimeError>
where
    F: FnOnce() + Send + 'static,
{
    spawn_with(Core::Core0, name, priority, stack_size, true, body)
}

/// [`spawn_psram_thread`] on `core` (the update's short jobs run on core 1 like the `tx` thread: a radio-heavy thread on core 0 starved `ui`).
pub fn spawn_psram_on<F>(
    core: Core,
    name: &'static std::ffi::CStr,
    priority: u8,
    stack_size: usize,
    body: F,
) -> Result<(), RuntimeError>
where
    F: FnOnce() + Send + 'static,
{
    spawn_with(core, name, priority, stack_size, true, body)
}

fn spawn_with<F>(
    core: Core,
    name: &'static std::ffi::CStr,
    priority: u8,
    stack_size: usize,
    stack_in_psram: bool,
    body: F,
) -> Result<(), RuntimeError>
where
    F: FnOnce() + Send + 'static,
{
    let mut config = ThreadSpawnConfiguration {
        name: Some(name),
        stack_size,
        priority,
        pin_to_core: Some(core),
        ..Default::default()
    };
    if stack_in_psram {
        config.stack_alloc_caps = MallocCap::Spiram | MallocCap::Cap8bit;
    }
    let configured = config.set();
    let spawned = configured.map_err(RuntimeError::Config).and_then(|()| {
        thread::Builder::new()
            .name(name.to_string_lossy().into_owned())
            .stack_size(stack_size)
            .spawn(body)
            .map(drop)
            .map_err(RuntimeError::Thread)
    });
    let restored = ThreadSpawnConfiguration::default().set();
    spawned?;
    restored.map_err(RuntimeError::Config)
}

/// What `main` hands over after the boot sequence.
pub struct Start {
    pub boot: Boot,
    pub settings: PlatformSettings,
    pub radio: Radio,
    pub ntp_servers: Vec<String>,
    /// The service address of a developer build (the LAN fake's); `None`: `K_TX_HOST`.
    pub tx_url: Option<String>,
    /// A developer build's shorter `P_CONN_STALE` (`main` passes it in a `fake-service` build only).
    pub conn_stale: Option<Millis>,
    /// A developer build's stand-in for the forwarding page (`main` passes it in a `fake-service` build only).
    pub conn_forwarding: Option<String>,
    pub tz: TzRule,
    /// `false` shows the "unsupported hardware" screen.
    pub supported: bool,
    pub panel: PanelPins,
    pub b: Gpio0<'static>,
    pub a: Gpio18<'static>,
}

/// Creates the channels and starts the threads: `ui`, `store`, `input`, `audio`, `stream`, then
/// `app`, which starts the application. Returns when they are running; they never end.
pub fn start(start: Start) -> Result<(), RuntimeError> {
    let Start {
        boot,
        mut settings,
        radio,
        ntp_servers,
        tx_url,
        conn_stale,
        conn_forwarding,
        tz,
        supported,
        panel,
        b,
        a,
    } = start;
    let (events, inbox) = mpsc::sync_channel(EVENT_CHANNEL);

    let ui = ui::spawn(panel, events.clone(), observe_frame).map_err(RuntimeError::Ui)?;
    let slot = Slot::default();
    let play_slot = PlaySlot::default();
    // the store thread reads the card key through a second handle on the open partition
    let (store, unmounted) = store::spawn(
        events.clone(),
        Arc::clone(&slot),
        Arc::clone(&play_slot),
        settings.sibling(),
    )?;

    let dropped_edges = Arc::new(AtomicU32::new(0));
    let edges = events.clone();
    let counter = Arc::clone(&dropped_edges);
    let input = Input::spawn(b, a, move |edge| {
        if edges
            .try_send(Event::Level(edge.button, edge.level))
            .is_err()
        {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    })
    .map_err(RuntimeError::Input)?;

    let volume = VolumeLevel::from_stored(settings.volume().ok().flatten());
    let meter = LevelMeter::new();
    let audio = audio::spawn(
        Arc::clone(&boot.bus),
        volume,
        events.clone(),
        meter.clone(),
        boot.early,
    )?;
    let stream = stream::spawn(events.clone(), audio.clone(), slot, play_slot)?;

    let info = BootInfo {
        clock: boot.report.clock.decision.state(),
        sync_allowed: boot.report.clock.decision == ClockDecision::SyncDue,
        networks: settings.networks().unwrap_or_default(),
        // The wake gate decided it; setup mode starts only when somebody powered the
        // device on.
        wake: boot.wake,
        tz,
        volume,
        ui_settings: settings.ui_settings().unwrap_or_default(),
        // The wake press, both buttons after a chord: their release does nothing.
        // Only the ones still down now, or the classifier would wait for a release that never
        // comes.
        wake_press: [Button::A, Button::B]
            .into_iter()
            .filter(|&button| input.initial(button).is_pressed())
            .collect(),
        supported,
    };
    log::info!(
        "runtime: clock {:?}, sync allowed {}, set up {}, wake {:?}, volume level {:?}, wake press {:?}, supported {}",
        info.clock,
        info.sync_allowed,
        !info.networks.is_empty(),
        info.wake,
        info.volume,
        info.wake_press,
        info.supported
    );
    let web = Web::new(store.clone(), events.clone());
    let upd = Upd::new(events.clone());
    let probe = Probes::new(events.clone());
    let net = Net::new(
        radio,
        events.clone(),
        Arc::clone(&boot.bus),
        ntp_servers,
        web.clone(),
    );
    // Until the first setup is reached the USB console answers the Improv protocol.
    let improv_open =
        crate::improv::spawn(&settings, net.clone(), web.clone()).unwrap_or_else(|e| {
            log::error!("{e}");
            false
        });
    // A product build waits for a computer once the console is free of it: not in the wake of the first setup.
    let drive = if improv_open {
        None
    } else {
        crate::drive::spawn(events.clone())
    };
    // The LAN fake of a developer build answers both services.
    let org = Org::new(
        events.clone(),
        tx_url
            .clone()
            .unwrap_or_else(|| format!("https://{K_ORG_HOST}")),
    );
    let tx = Tx::new(
        events.clone(),
        store.clone(),
        tx_url.unwrap_or_else(|| format!("https://{K_TX_HOST}")),
    );
    executor::spawn(
        Parts {
            boot: info,
            events,
            ui,
            store,
            unmounted,
            audio,
            stream,
            settings,
            battery: boot.battery,
            net,
            tx,
            org,
            upd,
            probe,
            web,
            drive,
            conn_stale,
            conn_forwarding,
            bus: boot.bus,
            power: boot.power,
            dropped_edges,
            meter,
        },
        inbox,
    )
}

/// Called by the `ui` thread after every scene: the facts of the frame, for the trace.
fn observe_frame(record: &FrameRecord) {
    trace!(
        "            ui: scene {} [{}] ({:?}) {:?}, render_us {}, present {} ms, scans {} planner_us {}, crc {:08X?}, stack never below {} B free",
        record.taken,
        record.label,
        record.tone,
        record.outcome,
        record.render.as_micros(),
        record.present.as_millis(),
        record.scans,
        record.planner.as_micros(),
        record.crc,
        record.stack_min_free
    );
    #[cfg(feature = "fieldlog")]
    note_frame(record);
}

/// The field log gets the frame's facts: its view, the render and present times, full or partial.
#[cfg(feature = "fieldlog")]
fn note_frame(record: &FrameRecord) {
    use crate::ui::Outcome;
    use nota_core::fieldlog::Thread;
    use nota_core::ports::RefreshMode;
    use nota_platform::fieldlog;
    let full = matches!(
        record.outcome,
        Outcome::Presented {
            used: RefreshMode::Full,
            ..
        }
    );
    let micros = |d: std::time::Duration| u32::try_from(d.as_micros()).unwrap_or(u32::MAX);
    let millis = |d: std::time::Duration| u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
    if let Outcome::Presented { used, .. } = record.outcome {
        fieldlog::refresh(used, millis(record.present));
    }
    if !record.label.is_empty() {
        fieldlog::frame(
            &record.label,
            micros(record.render),
            millis(record.present),
            full,
        );
    }
    if record.taken == 1 {
        fieldlog::first_frame(
            micros(record.render),
            millis(record.present),
            millis(record.wave),
        );
    }
    fieldlog::stack(Thread::Ui, record.stack_min_free);
}
