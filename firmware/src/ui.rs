// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `ui` thread: the
//! renderer, the panel driver and the previous frame live here, and nothing else touches them.
//!
//! The `app` hands scenes over through a latest-wins mailbox and never waits; a scene comes with
//! the theme, the `REFRESH` count, the `DRAW MODE` and what the application changed beyond the pixels (Home
//! entered, the Standby frame), which adds up when a frame replaces an unseen one. For every scene the thread takes
//! it skips the work when it equals the last one shown (scene first, then the pixels), otherwise
//! renders it through `nota_ui::draw::Renderer`, lets `core::refresh` choose full or partial from
//! the effective tone and the changes, presents it with the rows that changed as the partial's
//! window (the panel driver blocks on the BUSY interrupt, no polling) and answers
//! `Event::Display(Done)`. Between two scenes the thread sleeps on the mailbox's condvar: no
//! timer, no wake-up. One exception: after a fast update the
//! panel's session stays open and the wait has a deadline, `P_DRAW_HOLD` after the update; at
//! the deadline, or when the sleep sequence asks (`UiHandle::end_hold`), the analog supply and
//! the rail go off. The deadline is the thread's own wait, not a timer of the system, and no
//! wake source: nothing runs while the device sleeps.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::gpio::{Gpio11, Gpio12, Gpio13, Gpio8};
use esp_idf_svc::hal::spi::SPI2;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use esp_idf_svc::sys::EspError;
use nota_core::app::DisplayEvent;
use nota_core::params::P_DRAW_HOLD;
use nota_core::ports::{Panel, PanelError, RefreshMode};
use nota_core::refresh::{self, Change, RefreshState, Tone};
use nota_core::settings::DrawMode;
use nota_core::theme::{effective_tone, Theme};
use nota_core::{Event, Frame};
use nota_platform::panel::{PanelInitError, PlatformPanel};
use nota_platform::power::log_timestamp_ms;
use nota_platform::sysinfo;
use nota_platform::wdt::BusyGuard;
use nota_ui::draw::Renderer;
use nota_ui::png::frame_crc32;
use nota_ui::{Mailbox, Scene};

/// How long a prepared panel waits for the first scene: a card read takes 0.25 s with 1000
/// recordings; the rail is on meanwhile, so the wait is bounded.
const PREPARED_HOLD: Duration = Duration::from_millis(1500);
const THREAD_NAME: &std::ffi::CStr = c"ui";
const THREAD_PRIORITY: u8 = 3;
/// On the device: with frames on the heap the thread never had less than
/// 11.6 KB of 16 KiB free (4.7 KB used); moving frames by value overflowed 12 KiB.
pub const THREAD_STACK: usize = 12 * 1024;

/// The peripherals of the panel (the driver is created inside the thread: it is `!Send`).
pub struct PanelPins {
    pub spi: SPI2<'static>,
    pub sclk: Gpio12<'static>,
    pub mosi: Gpio13<'static>,
    pub cs: Gpio11<'static>,
    pub busy: Gpio8<'static>,
}

/// Why the thread could not be started.
#[derive(Debug)]
pub enum UiError {
    Config(EspError),
    Thread(io::Error),
    Panel(PanelInitError),
}

impl core::fmt::Display for UiError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            UiError::Config(e) => write!(f, "thread configuration failed: {e}"),
            UiError::Thread(e) => write!(f, "ui thread not started: {e}"),
            UiError::Panel(e) => write!(f, "panel not created: {e}"),
        }
    }
}

impl std::error::Error for UiError {}

/// What happened to one scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Same scene or same pixels as the last frame shown: the panel was not touched.
    Skipped,
    /// Shown. `requested` is the planner's choice, `used` what the panel did (a first frame is
    /// always full).
    Presented {
        requested: RefreshMode,
        used: RefreshMode,
    },
    /// The panel failed; the next frame is a full refresh.
    PanelFailed(PanelError),
    /// The renderer failed; the panel was not touched.
    RenderFailed,
}

/// The facts about one scene, for logs and checks.
#[derive(Debug, Clone)]
pub struct FrameRecord {
    /// 1 for the first scene the thread took.
    pub taken: u32,
    /// The screen the scene shows (empty unless the `trace` feature is on).
    pub label: String,
    pub tone: Tone,
    pub outcome: Outcome,
    /// CRC32 of the frame (of the last frame for a scene that was skipped before rendering).
    pub crc: Option<u32>,
    pub render: Duration,
    pub present: Duration,
    /// The controller's own update inside `present` (the waveform); zero without a present. For a
    /// fast update the time of its scans.
    pub wave: Duration,
    /// Scans of a fast update (0 for the other kinds) and the drive planner's time in it.
    pub scans: u32,
    pub planner: Duration,
    /// `PlatformPanel::presents()` after this scene.
    pub presents: u32,
    /// The thread's least free stack so far, in bytes.
    pub stack_min_free: u32,
}

/// A scene on its way to the thread.
struct Post {
    scene: Scene,
    theme: Theme,
    /// What the application changed beyond the pixels since the frame before this one.
    change: Change,
    /// The `REFRESH` setting: partial updates between full refreshes.
    full_every: u8,
    /// The `DRAW MODE` setting.
    draw: DrawMode,
    /// The screen's name for the trace (empty unless the `trace` feature is on).
    label: String,
}

impl Post {
    /// A frame that replaces an unseen one keeps what the unseen one asked for: a full refresh
    /// for a new screen is not lost because a newer frame of that screen came first.
    fn merge(old: Post, new: Post) -> Post {
        Post {
            change: old.change.or(new.change),
            ..new
        }
    }
}

/// Scenes handed over and scenes the thread is done with, so that the sleep sequence can tell
/// when the frame with the sleep mark is on the panel.
#[derive(Default)]
struct Progress {
    posted: AtomicU32,
    finished: AtomicU32,
    /// The panel's fast session is open (the rail is on): set before a scene counts as finished,
    /// cleared when the session ends.
    held: AtomicBool,
    /// The sleep sequence wants the session ended as soon as the thread is idle; every new scene
    /// takes it back.
    close: AtomicBool,
}

/// The `app`'s side of the thread: hand scenes over.
#[derive(Clone)]
pub struct UiHandle {
    mailbox: Arc<Mailbox<Post>>,
    progress: Arc<Progress>,
}

impl UiHandle {
    /// Never blocks. A scene that the thread has not taken yet is dropped; the answer says so.
    pub fn show(
        &self,
        scene: Scene,
        theme: Theme,
        change: Change,
        full_every: u8,
        draw: DrawMode,
        label: String,
    ) -> bool {
        self.progress.posted.fetch_add(1, Ordering::AcqRel);
        self.progress.close.store(false, Ordering::Release);
        let post = Post {
            scene,
            theme,
            change,
            full_every,
            draw,
            label,
        };
        self.mailbox.post_merged(post, Post::merge)
    }

    /// `true` when every scene handed over was shown, skipped or replaced by a newer one: the
    /// panel is idle and shows the last scene. The thread's `Event::Display(Done)` follows.
    pub fn is_settled(&self) -> bool {
        let finished = self.progress.finished.load(Ordering::Acquire);
        let replaced = self.mailbox.replaced();
        self.progress
            .posted
            .load(Ordering::Acquire)
            .wrapping_sub(finished)
            .wrapping_sub(replaced)
            == 0
    }

    /// Whether the panel's fast session is still open: the rail is on until the
    /// thread has ended it.
    pub fn is_held(&self) -> bool {
        self.progress.held.load(Ordering::Acquire)
    }

    /// Asks the thread to end the panel's fast session as soon as it is idle (the sleep sequence:
    /// the product never sleeps with the analog supply on). A later scene takes the request back.
    pub fn end_hold(&self) {
        self.progress.close.store(true, Ordering::Release);
        self.mailbox.poke();
    }

    /// Scenes dropped unseen so far.
    pub fn replaced(&self) -> u32 {
        self.mailbox.replaced()
    }
}

/// Starts the thread on core 0 (priority 3, 12 KiB). `observer` is called in that thread after
/// every scene, before `Event::Display(Done)` is sent; it must not block.
pub fn spawn<O>(
    pins: PanelPins,
    events: SyncSender<Event>,
    observer: O,
) -> Result<UiHandle, UiError>
where
    O: FnMut(&FrameRecord) + Send + 'static,
{
    let mailbox = Arc::new(Mailbox::new());
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let thread_mailbox = Arc::clone(&mailbox);
    let progress = Arc::new(Progress::default());
    let thread_progress = Arc::clone(&progress);
    let configured = ThreadSpawnConfiguration {
        name: Some(THREAD_NAME),
        stack_size: THREAD_STACK,
        priority: THREAD_PRIORITY,
        pin_to_core: Some(Core::Core0),
        // The stack lives in PSRAM; this thread never writes to flash.
        stack_alloc_caps: MallocCap::Spiram | MallocCap::Cap8bit,
        ..Default::default()
    }
    .set();
    let spawned = configured.map_err(UiError::Config).and_then(|()| {
        thread::Builder::new()
            .name("ui".to_string())
            .stack_size(THREAD_STACK)
            .spawn(move || {
                run(
                    &thread_mailbox,
                    &thread_progress,
                    pins,
                    &events,
                    observer,
                    &ready_tx,
                );
            })
            .map_err(UiError::Thread)
    });
    // The configuration applies to every later spawn, so it is restored in any case.
    let restored = ThreadSpawnConfiguration::default().set();
    spawned?;
    restored.map_err(UiError::Config)?;
    ready_rx
        .recv()
        .map_err(|_| UiError::Thread(io::ErrorKind::BrokenPipe.into()))??;
    Ok(UiHandle { mailbox, progress })
}

/// The scene on the panel, the theme it was drawn with and the CRC32 of its frame.
struct Shown {
    scene: Scene,
    theme: Theme,
    crc: u32,
}

/// Frames are 5 000 B: both live on the heap from the start and are swapped, never copied or
/// returned by value (the thread's stack is 12 to 16 KiB).
struct Ui {
    renderer: Renderer,
    panel: PlatformPanel<'static>,
    state: RefreshState,
    last: Option<Shown>,
    /// What the panel shows (meaningful while `last` is `Some`).
    shown: Box<Frame>,
    /// Where the next scene is rendered.
    work: Box<Frame>,
}

fn run<O: FnMut(&FrameRecord)>(
    mailbox: &Mailbox<Post>,
    progress: &Progress,
    pins: PanelPins,
    events: &SyncSender<Event>,
    mut observer: O,
    ready: &std::sync::mpsc::SyncSender<Result<(), UiError>>,
) {
    let mut ui = match Ui::new(pins) {
        Ok(ui) => ui,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    #[cfg(feature = "fieldlog")]
    nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::Ui);
    let mut next = ui.wait_prepared(mailbox);
    let mut taken = 0u32;
    loop {
        let post = next
            .take()
            .unwrap_or_else(|| ui.wait_post(mailbox, progress));
        taken += 1;
        let guard = BusyGuard::new().ok();
        let record = ui.show(post, taken);
        drop(guard);
        progress.held.store(ui.panel.is_held(), Ordering::Release);
        progress.finished.fetch_add(1, Ordering::AcqRel);
        if taken == 1 {
            log::info!(
                "ui: first scene {:?} done at {} ms after reset (render {} ms, present {} ms)",
                record.outcome,
                log_timestamp_ms(),
                record.render.as_millis(),
                record.present.as_millis()
            );
        }
        observer(&record);
        if events.try_send(Event::Display(DisplayEvent::Done)).is_err() {
            log::error!("display done event not delivered");
        }
    }
}

impl Ui {
    /// The first scene of a boot is a full refresh, and the card is read while the panel is being
    /// set up: the rail, the reset and the init take about 80 ms that the first frame then saves.
    /// If no scene arrives within [`PREPARED_HOLD`] the panel is powered
    /// down again and the thread waits as usual.
    fn wait_prepared(&mut self, mailbox: &Mailbox<Post>) -> Option<Post> {
        let started = Instant::now();
        if let Err(e) = self.panel.prepare() {
            log::error!("panel not prepared: {e}");
            return None;
        }
        log::info!(
            "ui: panel prepared at {} ms after reset",
            log_timestamp_ms()
        );
        #[cfg(feature = "fieldlog")]
        nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::Prepared);
        let post = mailbox.wait_timeout(PREPARED_HOLD);
        if post.is_none() {
            log::warn!(
                "ui: no scene after {} ms, panel powered down",
                started.elapsed().as_millis()
            );
            self.panel.release();
        }
        post
    }

    /// The next scene. While a fast session is open the wait ends at `P_DRAW_HOLD` after the last
    /// update, or when the sleep sequence asks, and the session ends (analog supply and rail off);
    /// otherwise the wait has no limit.
    fn wait_post(&mut self, mailbox: &Mailbox<Post>, progress: &Progress) -> Post {
        let hold = Duration::from_millis(P_DRAW_HOLD.get());
        loop {
            let Some(idle) = self.panel.held_for() else {
                progress.held.store(false, Ordering::Release);
                return mailbox.wait();
            };
            let left = hold.saturating_sub(idle);
            if left.is_zero() || progress.close.load(Ordering::Acquire) {
                self.end_hold(progress);
            } else if let Some(post) = mailbox.wait_timeout(left) {
                return post;
            }
        }
    }

    fn end_hold(&mut self, progress: &Progress) {
        let started = Instant::now();
        if let Err(e) = self.panel.settle() {
            log::error!("panel session not ended: {e}");
        }
        progress.held.store(false, Ordering::Release);
        log::debug!(
            "ui: fast session ended after {} ms",
            started.elapsed().as_millis()
        );
    }

    fn new(pins: PanelPins) -> Result<Ui, UiError> {
        let panel = PlatformPanel::new(pins.spi, pins.sclk, pins.mosi, pins.cs, pins.busy)
            .map_err(UiError::Panel)?;
        Ok(Ui {
            renderer: Renderer::new(Theme::NORMAL),
            panel,
            state: RefreshState::new(),
            last: None,
            shown: Box::new(Frame::white()),
            work: Box::new(Frame::white()),
        })
    }

    fn show(&mut self, mut post: Post, taken: u32) -> FrameRecord {
        let mut record = FrameRecord {
            taken,
            label: std::mem::take(&mut post.label),
            tone: effective_tone(post.scene.tone, post.theme),
            outcome: Outcome::Skipped,
            crc: None,
            render: Duration::ZERO,
            present: Duration::ZERO,
            wave: Duration::ZERO,
            scans: 0,
            planner: Duration::ZERO,
            presents: self.panel.presents(),
            stack_min_free: 0,
        };
        self.update(post, &mut record);
        self.panel.release();
        record.presents = self.panel.presents();
        record.stack_min_free = sysinfo::current_task().stack_min_free;
        record
    }

    fn update(&mut self, post: Post, record: &mut FrameRecord) {
        let Post {
            scene,
            theme,
            change,
            full_every,
            draw,
            label: _,
        } = post;
        if let Some(last) = &self.last {
            if last.scene == scene && last.theme == theme {
                record.crc = Some(last.crc);
                return;
            }
        }
        self.renderer.set_theme(theme);
        let started = Instant::now();
        if let Err(e) = self.renderer.render_into(&scene, &mut self.work) {
            log::error!("scene not rendered: {e}");
            record.outcome = Outcome::RenderFailed;
            return;
        }
        record.render = started.elapsed();
        let crc = frame_crc32(&self.work);
        record.crc = Some(crc);
        let tone = effective_tone(scene.tone, theme);
        if self.last.is_some() && *self.shown == *self.work {
            self.last = Some(Shown { scene, theme, crc });
            return;
        }
        let requested = refresh::plan_drawn(&self.state, tone, change, full_every, draw);
        let started = Instant::now();
        let result = self.panel.present(&self.work, requested, None);
        record.present = started.elapsed();
        let report = self.panel.last_report();
        record.wave = report.map_or(Duration::ZERO, |report| report.update);
        record.scans = report.map_or(0, |report| report.scans);
        record.planner = report.map_or(Duration::ZERO, |report| report.planner);
        match result {
            Ok(()) => {
                let used = self
                    .panel
                    .last_report()
                    .map_or(requested, |report| report.used);
                self.state.shown(used, tone);
                std::mem::swap(&mut self.shown, &mut self.work);
                self.last = Some(Shown { scene, theme, crc });
                record.outcome = Outcome::Presented { requested, used };
            }
            Err(e) => {
                log::error!("panel refresh failed: {e}");
                self.state.invalidate();
                self.last = None;
                record.outcome = Outcome::PanelFailed(e);
            }
        }
    }
}
