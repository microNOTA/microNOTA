// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two buttons: GPIO interrupt, task notification, the `input` thread.
//!
//! Both pins have an any-edge interrupt whose handler only notifies the `input` thread. The thread
//! sleeps on that notification (no timer, no polling), reads both levels, stamps the
//! time and hands every changed level to the sink. It decides nothing: debouncing and the
//! short/long/chord classification are `nota_core::gesture::Classifier`, run by the `app`.

use std::io;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::gpio::{
    Gpio0, Gpio18, Input as InputMode, InputPin, InterruptType, PinDriver, Pull,
};
use esp_idf_svc::hal::task::notification::Notification;
use esp_idf_svc::hal::task::thread::ThreadSpawnConfiguration;
use esp_idf_svc::sys::{self, EspError};
use nota_core::gesture::Classifier;
use nota_core::{Button, Clock, Level, Millis};

use crate::clock::UptimeClock;
use crate::wdt::BusyGuard;

const THREAD_NAME: &std::ffi::CStr = c"input";
const THREAD_PRIORITY: u8 = 12;
const THREAD_STACK: usize = 3 * 1024;

/// A changed raw level of one button, with the time it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelEvent {
    pub at: Millis,
    pub button: Button,
    pub level: Level,
}

/// Why the input thread could not be started.
#[derive(Debug)]
pub enum InputError {
    Gpio(EspError),
    Thread(io::Error),
}

impl core::fmt::Display for InputError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            InputError::Gpio(e) => write!(f, "button pin error: {e}"),
            InputError::Thread(e) => write!(f, "input thread not started: {e}"),
        }
    }
}

impl std::error::Error for InputError {}

impl From<EspError> for InputError {
    fn from(e: EspError) -> Self {
        InputError::Gpio(e)
    }
}

/// What the input thread has done so far (for logs and tests; read with relaxed atomics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputStats {
    /// Times the thread woke up because of an edge.
    pub wakeups: u32,
    /// Level events handed to the sink.
    pub events: u32,
    /// Interrupts that could not be re-armed after an edge.
    pub rearm_errors: u32,
    /// Least free stack the thread has had, in bytes (`u32::MAX` before its first wake-up).
    pub stack_min_free: u32,
}

#[derive(Default)]
struct Counters {
    wakeups: AtomicU32,
    events: AtomicU32,
    rearm_errors: AtomicU32,
    stack_min_free: AtomicU32,
}

/// The running `input` thread. It lives for the rest of the boot.
pub struct Input {
    initial: [Level; 2],
    counters: Arc<Counters>,
}

impl Input {
    /// Starts the thread on core 0 (priority 12, 3 KiB). `sink` is called in that thread for every
    /// changed level, in order; it must not block for long (the watchdog guards it).
    ///
    /// `b` and `a` are in the order of `Button::ALL`.
    ///
    /// The thread arms both interrupts first and then reads the levels it starts from
    /// ([`Input::initial`]); a button that is already down is not reported as a press.
    pub fn spawn<F>(b: Gpio0<'static>, a: Gpio18<'static>, sink: F) -> Result<Input, InputError>
    where
        F: FnMut(LevelEvent) + Send + 'static,
    {
        let counters = Arc::new(Counters::default());
        counters.stack_min_free.store(u32::MAX, Ordering::Relaxed);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread_counters = Arc::clone(&counters);
        let configured = ThreadSpawnConfiguration {
            name: Some(THREAD_NAME),
            stack_size: THREAD_STACK,
            priority: THREAD_PRIORITY,
            pin_to_core: Some(Core::Core0),
            ..Default::default()
        }
        .set();
        let spawned = configured.map_err(InputError::Gpio).and_then(|()| {
            thread::Builder::new()
                .name("input".to_string())
                .stack_size(THREAD_STACK)
                .spawn(move || run(b, a, sink, &ready_tx, &thread_counters))
                .map_err(InputError::Thread)
        });
        // The configuration applies to every later spawn, so it is restored in any case.
        let restored = ThreadSpawnConfiguration::default().set();
        spawned?;
        restored?;
        let initial = ready_rx
            .recv()
            .map_err(|_| InputError::Thread(io::ErrorKind::BrokenPipe.into()))??;
        Ok(Input { initial, counters })
    }

    /// The levels the thread started from: `[B, A]`.
    pub fn initial(&self, button: Button) -> Level {
        self.initial[index(button)]
    }

    /// Marks every button that was down when the thread started (the wake press) as consumed: its
    /// release produces no gesture. The classifier must see every event
    /// of this `Input` from the first one on.
    pub fn seed_boot_presses(&self, classifier: &mut Classifier) {
        for button in Button::ALL {
            if self.initial(button).is_pressed() {
                classifier.seed_consumed(button);
            }
        }
    }

    pub fn stats(&self) -> InputStats {
        InputStats {
            wakeups: self.counters.wakeups.load(Ordering::Relaxed),
            events: self.counters.events.load(Ordering::Relaxed),
            rearm_errors: self.counters.rearm_errors.load(Ordering::Relaxed),
            stack_min_free: self.counters.stack_min_free.load(Ordering::Relaxed),
        }
    }
}

const fn index(button: Button) -> usize {
    match button {
        Button::B => 0,
        Button::A => 1,
    }
}

fn level_of(pin: &PinDriver<'static, InputMode>) -> Level {
    if pin.is_low() {
        Level::Pressed
    } else {
        Level::Released
    }
}

fn armed_pin<P>(
    pin: P,
    notification: &Notification,
) -> Result<PinDriver<'static, InputMode>, EspError>
where
    P: InputPin + 'static,
{
    let mut driver = PinDriver::input(pin, Pull::Floating)?;
    driver.set_interrupt_type(InterruptType::AnyEdge)?;
    let notifier = notification.notifier();
    // SAFETY: the callback runs in interrupt context and only notifies the task that created
    // `notification` (the input thread), which owns this driver and never ends, so the notifier
    // does not outlive its task; it calls no blocking or allocating API.
    unsafe {
        driver.subscribe(move || {
            let _ = notifier.notify_and_yield(NonZeroU32::MIN);
        })?;
    }
    driver.enable_interrupt()?;
    Ok(driver)
}

/// Thread body. No logging or formatting in here: problems are counted and read through
/// [`Input::stats`].
fn run<F>(
    b: Gpio0<'static>,
    a: Gpio18<'static>,
    mut sink: F,
    ready: &mpsc::SyncSender<Result<[Level; 2], EspError>>,
    counters: &Counters,
) where
    F: FnMut(LevelEvent),
{
    let notification = Notification::new();
    let mut pins = match armed_pin(b, &notification).and_then(|b| {
        let a = armed_pin(a, &notification)?;
        Ok([b, a])
    }) {
        Ok(pins) => pins,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let clock = UptimeClock;
    let mut last = [level_of(&pins[0]), level_of(&pins[1])];
    if ready.send(Ok(last)).is_err() {
        return;
    }
    loop {
        notification.wait_any();
        let guard = BusyGuard::new().ok();
        // The driver disables an interrupt after each edge; re-arming first and reading the
        // levels afterwards means an edge in between is seen either way.
        for pin in &mut pins {
            if pin.enable_interrupt().is_err() {
                counters.rearm_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let at = clock.now();
        for (button, pin) in Button::ALL.into_iter().zip(&pins) {
            let level = level_of(pin);
            if level != last[index(button)] {
                last[index(button)] = level;
                sink(LevelEvent { at, button, level });
                counters.events.fetch_add(1, Ordering::Relaxed);
            }
        }
        counters.wakeups.fetch_add(1, Ordering::Relaxed);
        counters
            .stack_min_free
            .fetch_min(stack_min_free(), Ordering::Relaxed);
        drop(guard);
    }
}

fn stack_min_free() -> u32 {
    // SAFETY: a null handle means the calling task, which exists.
    unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) }
}
