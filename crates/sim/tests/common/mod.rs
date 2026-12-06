// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(dead_code, clippy::panic, clippy::expect_used)] // shared by several test files

//! Helpers of the web-mode scenarios and of the transcription scenarios.

pub mod conn;
pub mod dav;
pub mod field;
pub mod google;
pub mod graph;
pub mod org;
pub mod outlet;

use nota_core::app::{BootInfo, Effect, Screen, Wake};
use nota_core::settings::Networks;
use nota_core::transcribe::session::{GlyphState, TxCmd};
use nota_core::transcribe::state::{derive, MemoState, Stored, StoredState};
use nota_core::tz::UTC;
use nota_core::view::{Bench, Stop, ToastKind, ViewModel};
use nota_core::wav::{parse_header, repair_plan, Plan};
use nota_core::web::{NetCmd, WebIcon};
use nota_core::{Button, ClockState, Millis, RecordingId, VolumeLevel};
use nota_sim::{card_with, home, home_network, ms, Script, World};
use nota_storage::{transcript, Library, MemVfs};

/// The bytes of a recording of `secs` seconds (16 kHz, mono, 16 bit).
pub fn recording_bytes(secs: u64) -> u64 {
    secs * 16_000 * 2
}

pub fn boot(set_up: bool, power_on: bool) -> BootInfo {
    BootInfo {
        clock: ClockState::Set,
        sync_allowed: false,
        networks: if set_up {
            home_network()
        } else {
            Networks::new()
        },
        wake: if power_on { Wake::PowerOn } else { Wake::Reset },
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        // the tutorial of the first boot has its own scenario (app_map)
        ui_settings: nota_core::settings::UiSettings {
            tutorial_seen: true,
            ..nota_core::settings::UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    }
}

/// A device with three recordings of 30 s and the home network in range, booted and on the list.
pub fn device(set_up: bool, power_on: bool) -> World {
    let card = card_with(&[
        (1, recording_bytes(30)),
        (2, recording_bytes(30)),
        (3, recording_bytes(30)),
    ]);
    let mut world = World::new(boot(set_up, power_on), Some(card));
    world.net.in_range = vec![home()];
    world.start();
    world.run_for(ms(1_000));
    world
}

/// Web mode from Home: the short chord there. Goes Home first with the long chord when another
/// screen is on show (the short chord is the next view on the screens with views); on Home while
/// web mode runs, it shows the web screen again.
pub fn combo(world: &mut World) {
    if world.app.screen() != Screen::Home {
        chord_long(world);
    }
    chord_short(world);
    world.run_for(ms(800));
}

/// Settings from wherever: the long chord is HOME first off Home, then SETTINGS.
pub fn open_settings(world: &mut World) {
    if world.app.screen() != Screen::Home {
        chord_long(world);
    }
    chord_long(world);
}

/// Ends web mode from wherever: Settings (the long chord), the cursor to `WEB UI`, B long.
pub fn stop_web(world: &mut World) {
    open_settings(world);
    short(world, Button::B);
    short(world, Button::B);
    long(world, Button::B);
    world.run_for(ms(800));
}

/// A short press (it acts at its release) and a pause.
pub fn short(world: &mut World, button: Button) {
    world.press(button, ms(120));
    world.run_for(ms(700));
}

/// A long press (`P_HOLD` 500 ms) and a pause.
pub fn long(world: &mut World, button: Button) {
    world.press(button, ms(700));
    world.run_for(ms(1_000));
}

/// Where the open workbench's cursor is.
pub fn bench_at(world: &World) -> Bench {
    let places = world.app.bench_places();
    let at = world.app.path().current().cursor;
    places[at.min(places.len() - 1)]
}

/// Walks the workbench's cursor to `target` with the presses a user has: B short along the main
/// stops, B long into a pill's list, B short along its items, A long back out to the pill.
pub fn walk_to(world: &mut World, target: Bench) {
    let here = bench_at(world);
    if matches!(here, Bench::List(..)) && here.pill() != target.pill() {
        long(world, Button::A);
    }
    let want = match target {
        Bench::List(pill, _) => Bench::Main(Stop::Pill(pill)),
        main => main,
    };
    if let Bench::List(..) = bench_at(world) {
        // already in the target's list
    } else {
        for _ in 0..world.app.bench_places().len() {
            if bench_at(world) == want {
                break;
            }
            short(world, Button::B);
        }
        assert_eq!(bench_at(world), want, "{target:?} is not on the walk");
        if let Bench::List(..) = target {
            long(world, Button::B);
        }
    }
    for _ in 0..world.app.bench_places().len() {
        if bench_at(world) == target {
            return;
        }
        short(world, Button::B);
    }
    assert_eq!(bench_at(world), target, "{target:?} is not on the walk");
}

/// A short chord (HOME; web mode on Home) and a pause.
pub fn chord_short(world: &mut World) {
    world.play(
        &Script::new()
            .down(Button::A)
            .wait(ms(20))
            .down(Button::B)
            .wait(ms(100))
            .up(Button::A)
            .up(Button::B),
    );
    world.run_for(ms(700));
}

/// Tasks opens on `TODAY`: four short chords reach `ALL`, the organising groups.
pub fn tasks_to_all(world: &mut World) {
    for _ in 0..4 {
        chord_short(world);
    }
}

/// A long chord (SETTINGS) and a pause.
pub fn chord_long(world: &mut World) {
    world.play(
        &Script::new()
            .down(Button::A)
            .wait(ms(20))
            .down(Button::B)
            .wait(ms(700))
            .up(Button::A)
            .up(Button::B),
    );
    world.run_for(ms(1_000));
}

/// The last frame without the toast over it.
pub fn last_frame(world: &World) -> ViewModel {
    match world.frames.items().pop().expect("a frame") {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

/// The toast on the last frame, if any.
pub fn last_toast(world: &World) -> Option<ToastKind> {
    match world.frames.items().pop().expect("a frame") {
        ViewModel::Toast { toast, .. } => Some(toast.kind),
        _ => None,
    }
}

pub fn net_commands(world: &World) -> Vec<NetCmd> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Net(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

/// The web icon of the last frame, on Home, the memo list or the memo detail.
pub fn list_icon(world: &World) -> Option<WebIcon> {
    match last_frame(world) {
        ViewModel::Home(view) => view.web,
        ViewModel::Memos(view) => view.header.web,
        ViewModel::MemoDetail(view) => view.web,
        other => panic!("no web icon on {other:?}"),
    }
}

/// A device on its home network with the web ready screen up.
pub fn ready() -> World {
    let mut world = device(true, true);
    combo(&mut world);
    world.run_for(ms(4_000));
    assert_eq!(world.app.screen(), Screen::WebReady);
    world
}

/// When the radio was first asked to start (the start of web mode).
pub fn web_started_at(world: &World) -> Millis {
    world
        .effects
        .entries_snapshot()
        .into_iter()
        .find(|e| {
            matches!(
                e.item,
                Effect::Net(NetCmd::StartHome { .. } | NetCmd::StartHotspot { .. })
            )
        })
        .map(|e| e.at)
        .expect("web mode started")
}

/// The toasts the device drew, in order; a toast that was redrawn for its countdown counts once.
pub fn toast_frames(world: &World) -> Vec<ToastKind> {
    let mut kinds: Vec<ToastKind> = Vec::new();
    for frame in world.frames.items() {
        if let ViewModel::Toast { toast, .. } = frame {
            if kinds.last() != Some(&toast.kind) {
                kinds.push(toast.kind);
            }
        }
    }
    kinds
}

/// From Home to the memo list: B long opens the Menu, B long opens its first row.
pub fn open_memos(world: &mut World) {
    long(world, Button::B);
    long(world, Button::B);
}

/// From Home to the detail of the selected memo (stopped).
pub fn open_detail(world: &mut World) {
    open_memos(world);
    long(world, Button::B);
}

/// From Home, where a kept recording that the user stopped leaves the device (there is no
/// Processing screen), to the detail of the new memo, which is the one the list has selected.
pub fn open_new_memo(world: &mut World) {
    assert_eq!(world.app.screen(), Screen::Home);
    open_detail(world);
    world.run_for(ms(1_000));
}

/// On the memo detail: A short wraps the cursor from the playback strip to `DELETE`, B long opens
/// the delete dialog, and a pause past `P_DIALOG_GUARD`.
pub fn ask_delete(world: &mut World) {
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    // the cursor may already be on DELETE (a NO leaves it there)
    if world.app.labels().b[1] != Some(nota_core::nav::Label::Del) {
        short(world, Button::A);
    }
    long(world, Button::B);
}

// --- transcription ----------------------------------------------------------------------

pub const KEY: &str = "sk-proj-Zq3x9ONLINEKEYnotreal";

pub fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

/// Marks the memos `queued` on the card, as a recording kept with `TRANSCRIBE` on does.
pub fn queue_on(card: &mut MemVfs, numbers: &[u32]) {
    for &n in numbers {
        let line = Stored::new(StoredState::Queued, None, "");
        transcript::write_state(card, id(n), &line).expect("a state line");
    }
}

/// A device with `card`, `TRANSCRIBE` on and a key, booted by a power-on; the home network is in
/// reach when `in_range`.
pub fn tx_world(card: MemVfs, in_range: bool) -> World {
    let mut world = World::new(boot(true, true), Some(card));
    if in_range {
        world.net.in_range = vec![home()];
    }
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(false);
    world.start();
    world
}

/// The memo state the card gives after a scan.
pub fn state_of(world: &World, n: u32) -> MemoState {
    let mut lib = Library::new(world.card().clone());
    lib.scan().expect("a scan");
    let entries = transcript::scan(&mut lib).expect("the states");
    entries
        .iter()
        .find(|e| e.id == id(n))
        .map_or(MemoState::NotQueued, |e| {
            derive(&e.state_file, e.has_transcript)
        })
}

pub fn transcript_of(world: &World, n: u32) -> Option<String> {
    world
        .card()
        .contents(&format!("{}/R{n:07}.TXT", nota_core::card_root!()))
        .map(|b| String::from_utf8(b).expect("UTF-8"))
}

pub fn glyph(world: &World) -> GlyphState {
    let cfg = world.app.tx_config();
    world.app.tx().glyph(cfg.transcribe, cfg.problem).state
}

/// The sessions that asked the radio for a station of their own.
pub fn starts(world: &World) -> usize {
    net_commands(world)
        .iter()
        .filter(|c| matches!(c, NetCmd::StartSync { .. }))
        .count()
}

/// The requests the application asked for, `(memo, part)`.
pub fn uploads(world: &World) -> Vec<(u32, u32)> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Tx(TxCmd::Upload { id, part }) => Some((id.number(), part)),
            _ => None,
        })
        .collect()
}

/// Holds A until the recording screen is up.
pub fn start_recording(world: &mut World) {
    world.press(Button::A, ms(700));
    world.run_for(ms(1_300));
    assert_eq!(world.app.screen(), Screen::Recording);
}

pub fn stop_recording(world: &mut World) {
    world.press(Button::A, ms(700));
    world.run_for(ms(1_000));
}

/// A memo of `secs` seconds from Home, kept: Home again, the new memo selected.
pub fn record(world: &mut World, secs: u64) {
    start_recording(world);
    world.run_for(ms(secs * 1_000));
    stop_recording(world);
    assert_eq!(world.app.screen(), Screen::Home);
}

/// The audio of recording `n` as samples; the header is checked on the way.
pub fn samples_of(card: &MemVfs, n: u32) -> Vec<i16> {
    let bytes = card
        .contents(&format!("{}/R{n:07}.WAV", nota_core::card_root!()))
        .unwrap_or_else(|| panic!("recording {n} is not on the card"));
    let info = parse_header(&bytes).expect("a WAV header");
    assert!(info.is_supported_format() && info.is_self_consistent());
    assert_eq!(repair_plan(Some(info), bytes.len() as u64), Plan::Ok);
    bytes[44..]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// The counter starts after the warm-up and never skips or repeats.
pub fn assert_gapless_counter(samples: &[i16], warm: u64) {
    for (k, &s) in samples.iter().enumerate() {
        assert_eq!(s, (warm as usize + k) as u16 as i16, "sample {k}");
    }
}
